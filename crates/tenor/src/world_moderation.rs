//! Suspension follows the player across membership changes. It affects play,
//! not reading, duties or an earlier admission decision.

use atproto_lexicon::validation::syntax::{validate_did, validate_record_key};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::at_motet_pilot_play_worldmoderation::NSID;
use motet_rules::world::{Command, Outcome};
use motet_rules::{Did, OperationId};
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::authorization::Actor;
use crate::gm_roles::{self, Duty};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::world;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    world: Did,
    members_only: bool,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Status {},
    Suspend(Edit),
    Reinstate(Edit),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    member: Did,
    revision: String,
    op: String,
}

impl Request {
    fn valid(&self) -> bool {
        validate_did(self.world.as_str()).is_ok()
            && match &self.action {
                Action::Status {} => true,
                Action::Suspend(edit) | Action::Reinstate(edit) => {
                    edit.member != self.world
                        && validate_did(edit.member.as_str()).is_ok()
                        && validate_record_key(edit.member.as_str()).is_ok()
                        && validate_record_key(&edit.op).is_ok()
                        && (1..=512).contains(&edit.revision.len())
                        && !edit.revision.chars().any(char::is_control)
                }
            }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    actor: Did,
    world: Did,
    members_only: bool,
    owner: bool,
    archived: bool,
    members: Vec<Entry>,
}

#[derive(Serialize)]
struct Entry {
    member: Did,
    revision: String,
    suspended: bool,
}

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
            let invalid = || XrpcError::InvalidRequest("invalid World moderation request".into());
            let request: Request = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.valid() {
                return Err(invalid());
            }
            if request.members_only && !members_play {
                return Err(error(SpaceError::NotAuthorized));
            }
            let actor = Actor::from_caller(caller, request.world).map_err(error)?;
            let result = shard
                .run(Moderate {
                    actor,
                    private: request.members_only,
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
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "World moderation not available".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "Check the World and member before trying again.".into(),
        },
        _ => XrpcError::Internal,
    }
}

struct Moderate {
    actor: Actor,
    private: bool,
    action: Action,
}

impl Op for Moderate {
    type Output = Status;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Status, SpaceError> {
        let actor = &self.actor;
        // A status token would otherwise also authorize a later write.
        actor.consume(txn).await?;
        let roster = gm_roles::roster(txn, actor, Some(self.private)).await?;
        if !gm_roles::can_rpc(txn, actor, Duty::Moderation, NSID).await? {
            return Err(SpaceError::NotAuthorized);
        }
        let owner = roster.owner() == &actor.member;
        if owner {
            // Require roster access from the owner's own role, not another grant.
            roster.authorize(txn, NSID).await?;
        }
        let mut entries = gm_roles::entries(txn, &actor.world, &roster).await?;
        let appointment = if owner {
            None
        } else {
            let index = entries
                .iter()
                .position(|row| row.member == actor.member.as_str())
                .ok_or(SpaceError::NotAuthorized)?;
            let current = entries.remove(index);
            entries.retain(|row| row.duties.is_empty());
            Some(current.revision)
        };
        if let Action::Suspend(edit) | Action::Reinstate(edit) = &self.action {
            let target = entries
                .iter()
                .find(|row| row.member == edit.member.as_str())
                .ok_or(SpaceError::Conflict)?;
            self.change(txn, edit, appointment.as_deref(), &target.revision).await?;
        }
        let mut members = Vec::with_capacity(entries.len());
        for entry in entries {
            let member = Did::new(entry.member);
            let (revision, suspended) = self
                .status(txn, &member, appointment.as_deref(), &entry.revision)
                .await?;
            members.push(Entry {
                member,
                revision,
                suspended,
            });
        }
        let archived = world::archived(txn, &actor.world).await?;
        actor.check_fresh(txn).await?;
        Ok(Status {
            archived,
            actor: self.actor.member,
            world: self.actor.world,
            members_only: self.private,
            owner,
            members,
        })
    }
}

impl Moderate {
    // Pin both memberships and the last moderation decision. Using the World's
    // authority revision would also reveal unrelated private scene changes.
    async fn status(
        &self,
        txn: &Txn<'_>,
        member: &Did,
        moderator: Option<&str>,
        target: &str,
    ) -> Result<(String, bool), SpaceError> {
        let actor = &self.actor;
        let rules = txn.world(&actor.world).ok_or(SpaceError::Conflict)?;
        let suspended = rules.is_suspended(member);
        let mut hash = Sha256::new().chain_update(spaces::encode(&(
            &actor.world,
            rules.epoch(),
            self.private,
            &actor.member,
            moderator,
            member,
            target,
            suspended,
        ))?);
        let key = keys::moderation_revision(&actor.world, member);
        if let Some(raw) = txn.get(&key).await? {
            hash.update(txn.open_application(&key, &raw)?);
        }
        Ok((URL_SAFE_NO_PAD.encode(hash.finalize()), suspended))
    }

    async fn change(
        &self,
        txn: &mut Txn<'_>,
        edit: &Edit,
        moderator: Option<&str>,
        target: &str,
    ) -> Result<(), SpaceError> {
        let actor = &self.actor;
        let key = keys::moderation_operation(&actor.world, &actor.member, &edit.op);
        let digest = Sha256::digest(spaces::encode(&(self.private, &self.action))?);
        if let Some(raw) = txn.get(&key).await? {
            if txn.open_application(&key, &raw)? != digest.as_slice() {
                return Err(SpaceError::Conflict);
            }
            return Ok(());
        }
        world::require_writable(txn, &actor.world).await?;
        let (revision, suspended) = self.status(txn, &edit.member, moderator, target).await?;
        if edit.revision != revision {
            return Err(SpaceError::Conflict);
        }
        let member = edit.member.clone();
        let (command, verb) = match &self.action {
            Action::Suspend(_) if !suspended => (Command::Suspend { member }, "suspend"),
            Action::Reinstate(_) if suspended => (Command::Reinstate { member }, "reinstate"),
            _ => return Err(SpaceError::Conflict),
        };
        let id = URL_SAFE_NO_PAD.encode(Sha256::digest(&key));
        let operation = OperationId::new(format!("world-moderation/{id}"));
        let decision = txn
            .command(actor.world.clone(), operation, command)
            .await
            .map_err(|_| SpaceError::Invalid("moderation command failed".into()))?;
        if !matches!(decision, Ok(Outcome::AuthorityChanged { .. })) {
            return Err(SpaceError::Conflict);
        }
        if matches!(self.action, Action::Suspend(_)) {
            crate::scene_tools::member_changed(txn, &actor.world, edit.member.as_str())?;
        }
        // The digest includes the previous revision, so even a full cycle
        // back to the same status invalidates stale forms.
        for row in [key, keys::moderation_revision(&actor.world, &edit.member)] {
            let sealed = txn.seal_application(&row, &digest)?;
            txn.put(row, sealed.into());
        }
        actor
            .audit(txn, &format!("{NSID}.{verb}"), &format!("at://{}", edit.member))
            .await
    }
}
