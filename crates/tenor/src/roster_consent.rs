//! An ordinary member, not the owner, decides whether to join the shared
//! roster. Keep only the latest choice, outside the Spaces and the GM audit.

use atproto_record::tid::Tid;
use axum::http::StatusCode;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_play_rosterconsent::{NSID, RosterConsentOutput};
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::group_opensocial_role::Role;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};

use crate::authorization::{Actor, require_active_world};
use crate::membership::Roster;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError, WORLD_MEMBER_ROLE};
use crate::store::keys;
use crate::world;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

const NO_CHOICE: &str = "none";

#[derive(Deserialize)]
struct Request {
    world: String,
    actor: String,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Status {},
    Accept(Pins),
    Revoke(Pins),
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pins {
    op: String,
    revision: String,
    roster_revision: String,
}

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            let invalid = || XrpcError::InvalidRequest("invalid roster consent request".into());
            let request: Request = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() {
                return Err(invalid());
            }
            if let Action::Accept(pins) | Action::Revoke(pins) = &request.action
                && (Tid::decode(&pins.op).is_err()
                    || Tid::decode(&pins.roster_revision).is_err()
                    || (pins.revision != NO_CHOICE && Tid::decode(&pins.revision).is_err()))
            {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(error)?;
            if actor.member.as_str() != request.actor {
                return Err(error(SpaceError::NotAuthorized));
            }
            let result = shard
                .run(Consent {
                    actor,
                    action: request.action,
                })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(cause: SpaceError) -> XrpcError {
    match cause {
        SpaceError::NotAuthorized | SpaceError::Deleted | SpaceError::NotFound => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "roster sharing not available".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "the World or your choice changed".into(),
        },
        _ => XrpcError::Internal,
    }
}

async fn public_roster_revision(txn: &Txn<'_>, actor: &Actor) -> Result<String, SpaceError> {
    let world = &actor.world;
    let info = require_active_world(txn, world).await?;
    if info.owner == actor.member
        || info.document.id != world.as_str()
        || !crate::reader_access::eligible_reader(txn, world, &actor.member).await?
    {
        return Err(SpaceError::NotAuthorized);
    }
    // Check the owner's authority to host the roster, not a read grant to
    // the player. Ordinary members of a public World have no such grant.
    Roster::public(txn, info).await?.authorize(txn, NSID).await?;
    let members = spaces::world_space(world, spaces::MEMBERS)?;
    let row = spaces::record_txn(txn, &members, Membership::NSID, actor.member.as_str())
        .await?
        .ok_or(SpaceError::NotAuthorized)?;
    let member: Membership = spaces::record_value(&row)?;
    let role = spaces::record_txn(txn, &members, Role::NSID, WORLD_MEMBER_ROLE).await?;
    if member.member != actor.member.as_str()
        || member.roles != [WORLD_MEMBER_ROLE]
        || role.map(|row| row.value) != spaces::member_role()?.value
        || !crate::management::current(txn, world).await?.public
    {
        return Err(SpaceError::NotAuthorized);
    }
    spaces::storage::current_state_txn(txn, world, &members)
        .await?
        .rev
        .filter(|rev| Tid::decode(rev).is_ok())
        .ok_or(SpaceError::Conflict)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    revision: String,
    consented: bool,
    pins: Pins,
}

async fn load(txn: &Txn<'_>, key: &[u8]) -> Result<Option<Choice>, SpaceError> {
    let Some(value) = txn.get(key).await? else {
        return Ok(None);
    };
    spaces::decode(&txn.open_application(key, &value)?).map(Some)
}

// Conversion checks membership in this transaction. Membership writes and
// loss of the last role clear the choice, even on a rejoin with the same CID.
pub(crate) async fn accepted(txn: &Txn<'_>, world: &Did, player: &str) -> Result<bool, SpaceError> {
    Ok(load(txn, &keys::roster_consent(world, player))
        .await?
        .is_some_and(|choice| choice.consented))
}

struct Consent {
    actor: Actor,
    action: Action,
}

impl Op for Consent {
    type Output = RosterConsentOutput;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let actor = self.actor;
        actor.consume(txn).await?;
        let roster_revision = public_roster_revision(txn, &actor).await?;
        let key = keys::roster_consent(&actor.world, actor.member.as_str());
        let mut current = load(txn, &key).await?;
        let consented = matches!(self.action, Action::Accept(_));
        if let Action::Accept(pins) | Action::Revoke(pins) = self.action {
            if pins.roster_revision != roster_revision {
                return Err(SpaceError::Conflict);
            }
            if let Some(last) = &current
                && last.pins.op == pins.op
            {
                if last.pins != pins || last.consented != consented {
                    return Err(SpaceError::Conflict);
                }
            } else {
                if consented {
                    world::require_writable(txn, &actor.world).await?;
                }
                let revision = advance(current.as_ref(), &pins.revision)?;
                let choice = Choice {
                    revision,
                    consented,
                    pins,
                };
                let sealed = txn.seal_application(&key, &spaces::encode(&choice)?)?;
                txn.put(key, sealed.into());
                current = Some(choice);
            }
        }
        actor.check_fresh(txn).await?;
        Ok(RosterConsentOutput {
            actor: actor.member.to_string(),
            world: actor.world.to_string(),
            roster_revision,
            consented: current.as_ref().is_some_and(|choice| choice.consented),
            revision: current.map_or_else(|| NO_CHOICE.into(), |choice| choice.revision),
            extra: serde_json::Map::new(),
        })
    }
}

// Revocation also advances the revision. Returning to "none" would let a
// delayed first opt-in overwrite a subsequent withdrawal.
fn advance(current: Option<&Choice>, expected: &str) -> Result<String, SpaceError> {
    let Some(last) = current else {
        return (expected == NO_CHOICE)
            .then(|| Tid::new().encode())
            .ok_or(SpaceError::Conflict);
    };
    if last.revision != expected {
        return Err(SpaceError::Conflict);
    }
    let tid = Tid::decode(expected).map_err(|_| SpaceError::Conflict)?;
    if tid.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
        return Err(SpaceError::Conflict);
    }
    Ok(Tid::next_after(&tid).encode())
}
