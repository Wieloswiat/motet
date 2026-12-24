use std::time::{Duration, SystemTime, UNIX_EPOCH};

use atproto_identity::key::{KeyData, KeyType, generate_key, to_public};
use atproto_identity::model::Document;
use atproto_space::http_signature::sign_credential_use;
use object_store::memory::InMemory;

use super::*;
use crate::keys::{MasterKey, Purpose};
use crate::shard::{Options, Shard, spawn};
use crate::spaces::{self, ProfileInput, world_space};
use crate::world::{self, Status, WorldInfo};

const WORLD: &str = "did:plc:cccccccccccccccccccccccc";
const OWNER: &str = "did:plc:oooooooooooooooooooooooo";
const OTHER: &str = "did:plc:dddddddddddddddddddddddd";

struct Initialize(bool);

impl Op for Initialize {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let world = Did::new(WORLD);
        txn.generate_key(&world, Purpose::Signing).unwrap();
        txn.generate_key(&world, Purpose::Kem).unwrap();
        let info = WorldInfo {
            did: world.clone(),
            owner: Did::new(OWNER),
            handle: "fixture.motet.test".into(),
            epoch: 1,
            status: Status::Active,
            created: "2026-10-26T00:00:00Z".into(),
            document: serde_json::from_value(json!({"id": WORLD}))?,
        };
        if self.0 {
            return world::bootstrap_members_only(txn, &info, ProfileInput::default()).await;
        }
        txn.begin_world(world.clone(), 1).unwrap();
        txn.put(keys::world_info(&world), serde_json::to_vec(&info)?.into());
        crate::repo::genesis(txn, &world).await?;
        spaces::bootstrap(txn, &world, &info.owner, ProfileInput::default()).await
    }
}

struct Directory(KeyData);

#[async_trait::async_trait]
impl IdentityResolver for Directory {
    async fn resolve(&self, did: &str) -> anyhow::Result<Document> {
        anyhow::ensure!(did == OWNER);
        let public = to_public(&self.0)?.to_string();
        Ok(serde_json::from_value(json!({"id": did,
            "verificationMethod":[{"id":"#atproto", "type":"Multikey", "controller":did,
                "publicKeyMultibase":public.strip_prefix("did:key:").unwrap()}],
            "service":[{"id":"#atproto_pds","type":"AtprotoPersonalDataServer",
                "serviceEndpoint":"https://elsewhere.test"}]
        }))?)
    }
}

async fn setup(private: bool) -> (State, Players, KeyData) {
    let shard = Shard::open(
        Arc::new(InMemory::new()),
        "spaces",
        Arc::new(MasterKey::from_bytes(&[23; 32])),
    )
    .await
    .unwrap();
    let shard = spawn(
        shard,
        Options {
            max_batch: 4,
            checkpoint_every: Duration::from_secs(3600),
        },
    );
    shard.run(Initialize(private)).await.unwrap().unwrap();
    let owner = generate_key(KeyType::K256Private).unwrap();
    let resolver: Arc<dyn IdentityResolver> = Arc::new(Directory(owner.clone()));
    let fetcher = motet_net::Fetcher::new(motet_net::Policy::default()).unwrap();
    let players = Players::new(
        "https://players.test".parse().unwrap(),
        fetcher.clone(),
        Arc::clone(&resolver),
    );
    (
        State {
            shard,
            resolver,
            fetcher,
        },
        players,
        owner,
    )
}

fn owner(method: &str) -> Caller {
    Caller::Service {
        did: OWNER.into(),
        lxm: method.into(),
        audience: WORLD.into(),
        jti: Some("owner".into()),
        expires_at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 60,
    }
}

/// Even the owner cannot bypass acceptance with a direct roster write.
/// The same request remains valid on an unrestricted host.
#[tokio::test]
async fn invitation_required_for_generic_member_creation() {
    let (state, _, _) = setup(true).await;
    let world = Did::new(WORLD);
    let members = world_space(&world, spaces::MEMBERS).unwrap();
    let method = "com.atproto.space.createRecord";
    let collection = "group.opensocial.membership";
    let input = Input {
        body: json!({"repo":WORLD, "space":members.to_string(), "collection":collection, "rkey":OTHER,
            "record":{"$type":collection,"member":OTHER,"roles":[spaces::WORLD_MEMBER_ROLE],
            "createdAt":"2026-10-26T00:00:00Z"}})
        .to_string()
        .into(),
        ..Input::default()
    };
    assert!(matches!(
        write_records(&state, method, owner(method), &input, true).await,
        Err(XrpcError::AuthRequired)
    ));
    let roles = spaces::roles(state.shard.reader(), &world, &Did::new(OTHER))
        .await
        .unwrap();
    assert_eq!(roles, Vec::<String>::new());
    write_records(&state, method, owner(method), &input, false)
        .await
        .unwrap();
}

/// A World signature must not hide a member from a private or remote Space authority.
/// Catches checking only the owner's wildcard read grant.
#[tokio::test]
async fn invitation_mode_restricts_world_delegation_to_local_public_worlds() {
    let method = "com.atproto.space.getDelegationToken";
    for (private, target) in [(true, WORLD), (false, OTHER), (false, WORLD)] {
        let (state, _, _) = setup(private).await;
        let space = world_space(&Did::new(target), spaces::META).unwrap();
        let input = Input {
            params: vec![("space".into(), space.to_string())],
            ..Input::default()
        };
        let delegated = delegation(&state, owner(method), &input, true).await;
        if private || target != WORLD {
            assert!(matches!(delegated, Err(XrpcError::AuthRequired)));
            delegation(&state, owner(method), &input, false).await.unwrap();
        } else {
            delegated.unwrap();
        }
        drop(input);
    }
}

fn owner_credential(space: &SpaceUri, key: &KeyData, holder: &KeyData, notify: &Value) -> Input {
    let delegation = create_delegation_token(OWNER, space, key, DELEGATION_TOKEN_TTL_SECS).unwrap();
    Input {
        body: json!({
            "space": space.to_string(), "credentialKey": to_public(holder).unwrap().to_string(),
            "delegationToken": delegation, "notify": notify
        })
        .to_string()
        .into(),
        ..Input::default()
    }
}

/// Refuse callback registration before confirming a destination or disclosing
/// that a private Space exists, even for a signed delegation.
#[tokio::test]
async fn protected_spaces_refuse_syncer_registration() {
    let (state, players, key) = setup(true).await;
    let space = world_space(&Did::new(WORLD), spaces::MEMBERS).unwrap();
    let holder = generate_key(KeyType::P256Private).unwrap();
    let notify = json!({"endpoint":"https://syncer.test", "token":"registration"});
    let input = owner_credential(&space, &key, &holder, &notify);
    assert!(matches!(
        authorize_sync(&state, &input, Some(&players)).await,
        Err(XrpcError::Protocol {
            name: "SpaceNotFound",
            ..
        })
    ));
}

/// A valid signature and a live owner role cannot replace hosted player status.
/// Catches checking just one of credential mint or use after a player moves away.
#[tokio::test]
async fn off_host_owner_cannot_mint_or_use_a_private_credential() {
    let (state, players, key) = setup(true).await;
    let space = world_space(&Did::new(WORLD), spaces::MEMBERS).unwrap();
    let holder = generate_key(KeyType::P256Private).unwrap();
    let input = owner_credential(&space, &key, &holder, &Value::Null);
    assert!(authorize_sync(&state, &input, Some(&players)).await.is_err());
    let minted = authorize_sync(&state, &input, None).await.unwrap();
    drop(input);
    let body = axum::body::to_bytes(minted.into_body(), 8192).await.unwrap();
    let value: Value = serde_json::from_slice(&body).unwrap();
    let signature = sign_credential_use(value["credential"].as_str().unwrap(), WORLD, &holder).unwrap();
    let mut read = Input {
        params: vec![("space".into(), space.to_string())],
        ..Input::default()
    };
    for (name, value) in signature.iter() {
        read.headers
            .insert(HeaderName::from_static(name), HeaderValue::from_str(value).unwrap());
    }
    list_writers(&state, &read, None).await.unwrap();
    assert!(matches!(
        list_writers(&state, &read, Some(&players)).await,
        Err(XrpcError::AuthRequired)
    ));
    drop(read);
}
