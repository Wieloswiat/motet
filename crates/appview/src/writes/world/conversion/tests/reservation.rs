use std::time::Duration;

use atproto_identity::traits::IdentityResolver;
use axum::http::header;
use chrono::Utc;
use motet_net::{Fetcher, Policy};

use super::*;
use crate::auth::{Server, pds::Grant};
use crate::writes::client::Client;

const APP: &str = "https://app.example.test";
const PDS: &str = "https://pds.example.test";
const TENOR: &str = "https://tenor.example.test";
const HOST: &str = "did:web:tenor.example.test";

struct WorldHost;

#[async_trait::async_trait]
impl IdentityResolver for WorldHost {
    async fn resolve(&self, did: &str) -> anyhow::Result<atproto_identity::model::Document> {
        assert_eq!(did, WORLD);
        Ok(serde_json::from_value(json!({"id":WORLD, "service":[{
            "id":"#motet_tenor", "type":"MotetTenor", "serviceEndpoint":TENOR
        }]}))?)
    }
}

pub(super) struct Browser {
    state: State,
    caller: Caller,
    input: Input,
}

impl Browser {
    pub(super) async fn new(pool: &PgPool) -> Self {
        let keys = tempfile::tempdir().unwrap();
        let signing = keys.path().join("signing");
        let session = keys.path().join("session");
        std::fs::write(&signing, [1; 32]).unwrap();
        std::fs::write(&session, [2; 32]).unwrap();
        let fetcher = Fetcher::new(Policy::default()).unwrap();
        let resolver: Arc<dyn IdentityResolver> = Arc::new(WorldHost);
        let client = Arc::new(Client::new(fetcher.clone(), Arc::clone(&resolver), TENOR, HOST).unwrap());
        let auth = Server::new(
            pool.clone(),
            APP.into(),
            PDS.into(),
            &signing,
            &session,
            fetcher,
            resolver,
        )
        .unwrap()
        .with_private_consent(PDS, HOST)
        .unwrap();
        let grant = Grant {
            did: OWNER.into(),
            handle: "owner.example.test".into(),
            pds: PDS.into(),
            issuer: PDS.into(),
            token_endpoint: format!("{PDS}/token"),
            revocation_endpoint: None,
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_at: Utc::now().timestamp() + 600,
            scope: format!("atproto rpc:{}?aud={WORLD}%23motet_tenor", host::NSID),
            dpop_private_key: vec![1; 32],
        };
        let cookie = auth
            .members_world_seal()
            .create_session(&grant, Utc::now() + chrono::Duration::minutes(10))
            .await
            .unwrap();
        let caller = Caller::AppviewSession {
            did: grant.did,
            handle: grant.handle,
        };
        let mut input = Input::default();
        input.headers.insert(header::ORIGIN, APP.parse().unwrap());
        input.headers.insert(
            header::COOKIE,
            format!("__Host-motet_session={cookie}").parse().unwrap(),
        );
        input.headers.insert("x-motet-account", OWNER.parse().unwrap());
        Self {
            state: State {
                pool: pool.clone(),
                auth,
                client,
            },
            caller,
            input,
        }
    }

    pub(super) async fn reserve(&self, gate: &Gate, form: &ConvertWorldInput, rev: &str) -> Result<(), XrpcError> {
        let owner = Owner {
            state: &self.state,
            session: management::session(&self.state, &self.caller, &self.input, &form.actor)
                .await
                .unwrap(),
            target: self.state.client.world_target(&form.world).await.unwrap(),
            form,
        };
        owner.check().await.unwrap();
        gate.reserve(&owner, rev).await
    }

    async fn deny_during_wait(&self, form: &ConvertWorldInput, change: &'static str) {
        let pool = &self.state.pool;
        let gate = Gate::read(pool, WORLD).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE service.public_post_cutoff IN SHARE MODE")
            .execute(&mut *tx)
            .await
            .unwrap();
        let waiting = async {
            while !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT FROM pg_locks
                 WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
            )
            .fetch_one(&mut *tx)
            .await
            .unwrap()
            {
                tokio::task::yield_now().await;
            }
        };
        // The reservation and the blocked-query observer must run concurrently.
        // Keep the reservation future off the test worker's stack.
        let mut request = Box::pin(self.reserve(&gate, form, form.revision.as_deref().unwrap()));
        tokio::select! {
            result = &mut request => panic!("reservation finished before the cutoff wait: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(10), waiting) => result.unwrap(),
        }
        assert_eq!(sqlx::query(change).execute(&mut *tx).await.unwrap().rows_affected(), 1);
        tx.commit().await.unwrap();
        assert!(matches!(request.await, Err(XrpcError::AuthRequired)));
    }
}

/// Checking only before the cutoff wait can stop public play after sign-out.
/// Ignoring the cookie on a saved login can replace an uncertain Start after a switch.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_stale_owner_cannot_stop_public_play_or_replace_an_unanswered_start() {
    let (pool, _, _) = setup().await;
    let form = command(&confirmed()).unwrap();
    Browser::new(&pool)
        .await
        .deny_during_wait(&form, "UPDATE service.oauth_sessions SET revoked = true")
        .await;
    assert!(!cutoff::is_closed(&pool, WORLD).await.unwrap());

    let browser = Browser::new(&pool).await;
    let revision = form.revision.as_deref().unwrap();
    let gate = Gate::read(&pool, WORLD).await.unwrap();
    browser.reserve(&gate, &form, revision).await.unwrap();
    let mut newer = confirmed();
    newer["op"] = json!(NEXT);
    newer["revision"] = json!(URL_SAFE_NO_PAD.encode([2; 32]));
    browser
        .deny_during_wait(
            &command(&newer).unwrap(),
            "UPDATE service.oauth_sessions SET browser_binding = sha256('switched'::bytea) WHERE NOT revoked",
        )
        .await;
    drop(browser);
    let public = json!({"actor":OWNER,"world":WORLD,"phase":"public","revision":revision});
    assert!(matches!(status(&pool, public).await, Progress::Started("closing", op) if op == OP));
    assert!(cutoff::is_closed(&pool, WORLD).await.unwrap());
}
