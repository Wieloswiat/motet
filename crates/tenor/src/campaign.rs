//! Campaign entries are local to the World shard, even for public Worlds.
//! Keep the two audiences separate: a member list, cursor, or edit conflict
//! must not reveal that a GM note exists.

mod ledger;

use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_campaign::{CampaignInput, CampaignOutput, NSID};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use self::ledger::Ledger;
pub(crate) use self::ledger::{membership_changed, reconcile};
use crate::authorization::Actor;
use crate::gm_roles::{self, Duty};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::{management, member_overview, reader_access, world};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 64 * 1024,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    members_play: bool,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            let invalid = || XrpcError::InvalidRequest("invalid campaign request".into());
            let request: CampaignInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || CampaignInput::has_null(&input.body) || !request.valid() {
                return Err(invalid());
            }
            if request.members_only && !members_play {
                return Err(error(SpaceError::NotAuthorized));
            }
            let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
            let result = shard
                .run(Campaign { actor, request })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "campaign action not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "check the World, entry and links before trying again".into(),
        },
        _ => XrpcError::Internal,
    }
}

struct Campaign {
    actor: Actor,
    request: CampaignInput,
}

struct Duties {
    lore: bool,
    scenes: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Required {
    Member,
    Lore,
    Scenes,
}

impl Duties {
    fn require(&self, required: Required) -> Result<(), SpaceError> {
        let allowed = match required {
            Required::Member => true,
            Required::Lore => self.lore,
            Required::Scenes => self.scenes,
        };
        if !allowed {
            return Err(SpaceError::NotAuthorized);
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    digest: [u8; 32],
    // The target may have been deleted, but retries still need today's grant.
    required: Required,
}

impl Campaign {
    async fn authorize(&self, txn: &Txn<'_>) -> Result<Duties, SpaceError> {
        let actor = &self.actor;
        let world = &actor.world;
        if self.request.members_only {
            member_overview::require_directory(txn, actor).await?;
        } else if !reader_access::eligible_reader(txn, world, &actor.member).await?
            || spaces::access::roles_txn(txn, world, actor.member.as_str())
                .await?
                .is_empty()
        {
            return Err(SpaceError::NotAuthorized);
        }
        let settings = management::current(txn, world).await?;
        if settings.members_only != self.request.members_only || (!settings.members_only && !settings.public) {
            return Err(SpaceError::NotAuthorized);
        }
        let duties = Duties {
            lore: gm_roles::can_rpc(txn, actor, Duty::Lore, NSID).await?,
            scenes: gm_roles::can_rpc(txn, actor, Duty::Scenes, NSID).await?,
        };
        if self.request.audience == "gm" {
            duties.require(Required::Lore)?;
        }
        Ok(duties)
    }

    async fn change(&mut self, txn: &mut Txn<'_>, duties: &Duties, ledger: &mut Ledger) -> Result<(), SpaceError> {
        let Self { actor, request } = self;
        let Some(op) = &request.op else { return Ok(()) };
        world::require_writable(txn, &actor.world).await?;
        let key = keys::campaign_operation(&actor.world, &actor.member, op);
        let digest: [u8; 32] = Sha256::digest(spaces::encode(request)?).into();
        if let Some(raw) = txn.get(&key).await? {
            let receipt: Receipt = spaces::decode(&txn.open_application(&key, &raw)?)?;
            if receipt.digest != digest {
                return Err(SpaceError::Conflict);
            }
            return duties.require(receipt.required);
        }
        let required = ledger.edit(txn, actor, request, duties).await?;
        ledger.save(txn, &actor.world, &request.audience)?;
        // A GM Space reader may not be a Lore editor. Notes and personal
        // choices leave no audit there, not even their identifiers.
        if request.audience == "members" && !matches!(required, Required::Member) {
            actor.audit(txn, NSID, &format!("at://{}", actor.world)).await?;
        }
        ledger::put(txn, key, &Receipt { digest, required })
    }
}

impl Op for Campaign {
    type Output = CampaignOutput;
    type Error = SpaceError;

    async fn run(mut self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        // A token spent on listing would also authorize an edit.
        self.actor.consume(txn).await?;
        let duties = self.authorize(txn).await?;
        let mut ledger = Ledger::load(txn, &self.actor.world, &self.request.audience).await?;
        self.change(txn, &duties, &mut ledger).await?;
        let Self { actor, request } = self;
        let (entries, cursor) = ledger.page(txn, &actor.world, &request).await?;
        Ok(CampaignOutput {
            actor: actor.member.to_string(),
            world: request.world,
            members_only: request.members_only,
            audience: request.audience,
            archived: world::archived(txn, &actor.world).await?,
            lore: duties.lore,
            scenes: duties.scenes,
            entries,
            cursor,
            extra: serde_json::Map::new(),
        })
    }
}

/// The tenor hashes the encoded request for receipts. Adding even a
/// default pin flag to old inputs would turn an exact retry into a conflict.
#[test]
fn existing_journals_keep_their_receipt_bytes() {
    let original = concat!(
        r#"{"action":"create","audience":"members","content":{"body":"On foot","kind":"journal","links":[],"#,
        r#""title":"Journey"},"membersOnly":true,"op":"journey","world":"did:web:world.test"}"#,
    );
    let retry: CampaignInput = spaces::decode(original.as_bytes()).unwrap();
    assert!(retry.valid());
    assert_eq!(spaces::encode(&retry).unwrap().as_ref(), original.as_bytes());
}
