//! A public World can only close once. The closing receipt freezes writes;
//! only the configured AppView can confirm the final public history is safe.

mod roster;

use std::sync::Arc;
use std::time::Duration;

use atproto_dasl::Cid;
use atproto_lexicon::validation::{ValidateFlags, validate_record};
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_admission::Admission;
use motet_lexicons::at_motet_pilot_closing::Closing;
use motet_lexicons::at_motet_pilot_play_convertworld::{ConvertWorldInput, Head, NSID, Pin, Status};
use motet_lexicons::at_motet_pilot_post::Post;
use motet_lexicons::at_motet_pilot_scene::Scene;
use motet_lexicons::com_atproto_repo_strongref::StrongRef;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use tokio::sync::OwnedRwLockWriteGuard;

use self::roster::Snapshot;
use crate::authorization::{Actor, require_active_world};
use crate::conversion_key::Credential;
use crate::invited::Players;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::SpaceError;
use crate::store::keys;
use crate::world::{self, Activation, Conversion, SceneReadPolicy, StartedClosing};
use crate::{management, membership, pds, publication, repo};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    players: Option<Arc<Players>>,
    credential: Arc<Credential>,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        let players = players.clone();
        let credential = Arc::clone(&credential);
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) || !credential.accepts(&input.headers) {
                return Err(XrpcError::AuthRequired);
            }
            let invalid = || XrpcError::InvalidRequest("invalid conversion request".into());
            let request: ConvertWorldInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.extra.is_empty() {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(error)?;
            let action = match (request.action.as_str(), request.op, request.revision, request.final_cid) {
                ("status", None, None, None) => Action::Status,
                ("start", Some(op), Some(revision), None) if Tid::decode(&op).is_ok() && revision.len() == 43 => {
                    Action::Start { op, revision }
                }
                ("finish", Some(op), None, Some(cid)) if Tid::decode(&op).is_ok() && cid.parse::<Cid>().is_ok() => {
                    Action::Finish { op, cid }
                }
                _ => return Err(invalid()),
            };
            let hosted = if players.is_some() {
                shard
                    .run(CheckRoster(actor.clone()))
                    .await
                    .map_err(|_| XrpcError::Internal)?
                    .map_err(error)?
            } else {
                None
            };
            let convert = Convert { actor, action, hosted };
            let hosted = convert.hosted.as_ref().zip(players.as_deref());
            let reply = if matches!(convert.action, Action::Status) {
                if let Some((roster, players)) = hosted {
                    check_players(roster, players).await?;
                }
                shard.run(convert).await
            } else {
                let checks = hosted.map(|(roster, players)| check_players(roster, players));
                let guard = transition_guard(&credential, checks).await?;
                // The old policy remains visible until commit, even if the owner disconnects.
                tokio::spawn(async move {
                    let reply = shard.run(convert).await;
                    drop(guard);
                    reply
                })
                .await
                .map_err(|_| XrpcError::Internal)?
            };
            let result = reply.map_err(|_| XrpcError::Internal)?.map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

// Drain slow requests before checking hosted accounts. Never hold the lock
// across network calls or queue again on stale verdicts.
async fn transition_guard(
    credential: &Credential,
    checks: Option<impl Future<Output = Result<(), XrpcError>>>,
) -> Result<OwnedRwLockWriteGuard<()>, XrpcError> {
    let drain = Arc::clone(&credential.transition).write_owned();
    let guard = tokio::time::timeout(Duration::from_secs(5), drain)
        .await
        .map_err(|_| error(SpaceError::Conflict))?;
    let Some(checks) = checks else {
        return Ok(guard);
    };
    drop(guard);
    checks.await?;
    Arc::clone(&credential.transition)
        .try_write_owned()
        .map_err(|_| error(SpaceError::Conflict))
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(cause: SpaceError) -> XrpcError {
    match cause {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "conversion not available".into(),
        },
        SpaceError::Conflict | SpaceError::Deleted | SpaceError::NotFound => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "the World or operation is not ready for conversion".into(),
        },
        _ => XrpcError::Internal,
    }
}

async fn owner(txn: &Txn<'_>, actor: &Actor) -> Result<(), SpaceError> {
    let info = require_active_world(txn, &actor.world).await?;
    if info.owner != actor.member || info.document.id != actor.world.as_str() {
        return Err(SpaceError::NotAuthorized);
    }
    let private = world::members_only_scenes(txn, &actor.world).await?;
    membership::Roster::checked(txn, info, private)
        .await?
        .authorize(txn, NSID)
        .await
}

struct CheckRoster(Actor);

impl Op for CheckRoster {
    type Output = Option<Snapshot>;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        self.0.check_unused(txn).await?;
        owner(txn, &self.0).await?;
        if world::converted(txn, &self.0.world).await? {
            return Ok(None);
        }
        Snapshot::check(txn, &self.0).await.map(Some)
    }
}

// Check hosted accounts outside the shard. The final operation compares the
// complete roster and its commit, including a leave and identical rejoin.
async fn check_players(roster: &Snapshot, players: &Players) -> Result<(), XrpcError> {
    for chunk in roster.players.chunks(4) {
        futures::future::try_join_all(chunk.iter().map(|did| players.check(did)))
            .await
            .map_err(|cause| match cause {
                XrpcError::AuthRequired => error(SpaceError::Conflict),
                other => other,
            })?;
    }
    Ok(())
}

enum Action {
    Status,
    Start { op: String, revision: String },
    Finish { op: String, cid: String },
}

struct Convert {
    actor: Actor,
    action: Action,
    hosted: Option<Snapshot>,
}

impl Op for Convert {
    type Output = Status;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Status, SpaceError> {
        self.actor.consume(txn).await?;
        owner(txn, &self.actor).await?;
        let status = Box::pin(self.transition(txn)).await?;
        self.actor.check_fresh(txn).await?;
        Ok(status)
    }
}

impl Convert {
    async fn transition(&self, txn: &mut Txn<'_>) -> Result<Status, SpaceError> {
        let actor = &self.actor;
        let world = &actor.world;
        let mut status = public_status(actor);
        let existing = world::conversion(txn, world).await?;
        if let Some(receipt) = &existing {
            self.check_retry(receipt)?;
        } else if !matches!(world::scene_read_policy(txn, world).await?, SceneReadPolicy::Public) {
            return Err(SpaceError::Conflict);
        }
        if let Some(Conversion {
            activation: Some(active),
            cutoff,
            ..
        }) = existing
        {
            crate::member_overview::require_directory(txn, actor).await?;
            status.phase = "membersOnly".into();
            status.final_cid = Some(active.final_cid);
            return started(status, cutoff);
        }
        world::require_writable(txn, world).await?;
        let roster = Snapshot::check(txn, actor).await?;
        if self.hosted.as_ref().is_some_and(|checked| checked != &roster) {
            return Err(SpaceError::Conflict);
        }
        let mut receipt = if let Some(receipt) = existing {
            if receipt.members_revision != roster.revision {
                return Err(SpaceError::Conflict);
            }
            receipt
        } else {
            let current = management::conversion_ready(txn, world).await?;
            let op = match &self.action {
                Action::Status => {
                    let before = publication::next_sequence(txn)
                        .await
                        .map_err(|_| SpaceError::Conflict)?;
                    frozen(txn, world, before).await?;
                    status.revision = Some(current);
                    return Ok(status);
                }
                Action::Start { op, revision } if *revision == current => op,
                _ => return Err(SpaceError::Conflict),
            };
            let receipt = Conversion {
                world: world.clone(),
                cutoff: StartedClosing::capture(txn, actor, op.clone()).await?,
                settings_revision: current,
                members_revision: roster.revision.clone(),
                activation: None,
            };
            actor
                .audit(txn, &format!("{NSID}.start"), &format!("at://{world}"))
                .await?;
            management::stage_conversion(txn, world).await?;
            receipt.save(txn)?;
            receipt
        };
        let records = frozen(txn, world, receipt.cutoff.publication_before).await?;
        if let Some(records) = records {
            let head = repo::head_txn(txn, world).await?.ok_or(SpaceError::Conflict)?;
            let final_cid = head.cid.to_string();
            if let Action::Finish { cid, .. } = &self.action {
                if cid != &final_cid {
                    return Err(SpaceError::Conflict);
                }
                let roster_since = Box::pin(roster.activate(txn, actor)).await?;
                receipt.activation = Some(Activation {
                    final_cid: final_cid.clone(),
                    roster_since,
                });
                receipt.save(txn)?;
                crate::member_overview::table(txn, actor).await?;
                actor
                    .audit(txn, &format!("{NSID}.finish"), &format!("at://{world}"))
                    .await?;
                status.phase = "membersOnly".into();
            } else {
                status.phase = "frozen".into();
                status.records = Some(records);
            }
            status.final_cid = Some(final_cid);
        } else if matches!(self.action, Action::Finish { .. }) {
            return Err(SpaceError::Conflict);
        } else {
            status.phase = "closing".into();
        }
        started(status, receipt.cutoff)
    }

    fn check_retry(&self, receipt: &Conversion) -> Result<(), SpaceError> {
        let matches = match &self.action {
            Action::Status => true,
            Action::Start { op, revision } => *op == receipt.cutoff.op && *revision == receipt.settings_revision,
            Action::Finish { op, cid } => {
                *op == receipt.cutoff.op
                    && receipt
                        .activation
                        .as_ref()
                        .is_none_or(|active| active.final_cid == *cid)
            }
        };
        if matches && receipt.cutoff.actor == self.actor.member {
            Ok(())
        } else {
            Err(SpaceError::Conflict)
        }
    }
}

fn public_status(actor: &Actor) -> Status {
    Status {
        world: actor.world.to_string(),
        actor: actor.member.to_string(),
        phase: "public".into(),
        revision: None,
        op: None,
        initial: None,
        publication_before: None,
        final_cid: None,
        records: None,
        extra: serde_json::Map::new(),
    }
}

fn started(mut status: Status, receipt: StartedClosing) -> Result<Status, SpaceError> {
    let head = receipt.initial_public_head;
    status.initial = Some(Head {
        cid: head.cid.to_string(),
        data: head.data.to_string(),
        rev: head.rev.to_string(),
        extra: serde_json::Map::new(),
    });
    status.op = Some(receipt.op);
    status.publication_before = Some(
        receipt
            .publication_before
            .try_into()
            .map_err(|_| SpaceError::Conflict)?,
    );
    Ok(status)
}

// Public record indexes and the head commit together. Count queued decisions
// against the same cap *before* accepting a cutoff, not just after the drain.
async fn frozen(txn: &Txn<'_>, world: &Did, before: u64) -> Result<Option<Vec<Pin>>, SpaceError> {
    const MAX_RECORDS: usize = 2048;
    let pending = publication::pending_public(txn, world, before).await?;
    let mut budget = MAX_RECORDS.checked_sub(pending).ok_or(SpaceError::Conflict)?;
    let mut pins = Vec::new();
    for collection in [Admission::NSID, Closing::NSID, Scene::NSID] {
        let prefix = keys::repo_records(world, Some(collection));
        let rows = txn.scan(&prefix, budget + 1).await?;
        budget = budget.checked_sub(rows.len()).ok_or(SpaceError::Conflict)?;
        pins.reserve(rows.len());
        for (key, raw) in rows {
            let rkey = key
                .strip_prefix(prefix.as_slice())
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .ok_or(SpaceError::Conflict)?;
            if collection == Scene::NSID {
                repo::validate_address(collection, rkey).map_err(|_| SpaceError::Conflict)?;
            } else if !matches!(Tid::decode(rkey), Ok(tid) if tid.encode() == rkey) {
                return Err(SpaceError::Conflict);
            }
            let cid = Cid::from_bytes(&raw).map_err(|_| SpaceError::Conflict)?;
            let value = txn.get(&keys::block(world, &raw)).await?.ok_or(SpaceError::Conflict)?;
            if atproto_dasl::cid::compute_cid(&value) != cid {
                return Err(SpaceError::Conflict);
            }
            check_pin(txn, world, collection, &value, cid).await?;
            pins.push(Pin {
                uri: format!("at://{world}/{collection}/{rkey}"),
                cid: cid.to_string(),
                extra: serde_json::Map::new(),
            });
        }
    }
    Ok((pending == 0).then_some(pins))
}

// A signed record can still be unusable. Match the AppView's public history
// checks before making the freeze irreversible, including edits and closings.
async fn check_pin(txn: &Txn<'_>, world: &Did, collection: &str, raw: &[u8], cid: Cid) -> Result<(), SpaceError> {
    let body = atproto_dasl::from_slice_to_json(raw).map_err(|_| SpaceError::Conflict)?;
    let catalog = motet_lexicons::catalog().map_err(|_| SpaceError::Conflict)?;
    if body.get("$type").and_then(serde_json::Value::as_str) != Some(collection)
        || atproto_dasl::compute_cid_from_json(&body).ok() != Some(cid)
        || validate_record(collection, &body, catalog, ValidateFlags::empty()).is_err()
    {
        return Err(SpaceError::Conflict);
    }
    match collection {
        Scene::NSID => {
            let scene: Scene = serde_json::from_value(body).map_err(|_| SpaceError::Conflict)?;
            // PostgreSQL cannot represent NUL even in a JSON string.
            if !matches!(scene.state.as_str(), "open" | "planned" | "closed")
                || scene.title.len() > 1200
                || scene.title.contains('\0')
            {
                return Err(SpaceError::Conflict);
            }
        }
        Admission::NSID => {
            let admission: Admission = serde_json::from_value(body).map_err(|_| SpaceError::Conflict)?;
            check_post(txn, world, &admission.author, &admission.scene, &admission.post.uri).await?;
            if let Some(previous) = &admission.previous_admission {
                let earlier = linked_admission(txn, world, previous).await?;
                if earlier.scene != admission.scene
                    || earlier.place != admission.place
                    || earlier.post.uri != admission.post.uri
                    || Some(earlier.post.cid) != admission.replaces
                {
                    return Err(SpaceError::Conflict);
                }
            }
        }
        Closing::NSID => {
            let closing: Closing = serde_json::from_value(body).map_err(|_| SpaceError::Conflict)?;
            let earlier = linked_admission(txn, world, &closing.admission).await?;
            if earlier.scene != closing.scene || earlier.place != closing.place || earlier.post != closing.post {
                return Err(SpaceError::Conflict);
            }
        }
        _ => return Err(SpaceError::Conflict),
    }
    Ok(())
}

async fn linked_admission(txn: &Txn<'_>, world: &Did, pin: &StrongRef) -> Result<Admission, SpaceError> {
    let Some((repo, Admission::NSID, key)) = pds::split_at_uri(&pin.uri) else {
        return Err(SpaceError::Conflict);
    };
    if repo != world.as_str() || Tid::decode(key).is_err() {
        return Err(SpaceError::Conflict);
    }
    let index = keys::repo_record(world, Admission::NSID, key);
    let raw = txn.get(&index).await?.ok_or(SpaceError::Conflict)?;
    if !Cid::from_bytes(&raw).is_ok_and(|cid| cid.to_string() == pin.cid) {
        return Err(SpaceError::Conflict);
    }
    let value = txn.get(&keys::block(world, &raw)).await?.ok_or(SpaceError::Conflict)?;
    let body = atproto_dasl::from_slice_to_json(&value).map_err(|_| SpaceError::Conflict)?;
    serde_json::from_value(body).map_err(|_| SpaceError::Conflict)
}

async fn check_post(txn: &Txn<'_>, world: &Did, author: &str, scene: &str, uri: &str) -> Result<(), SpaceError> {
    let Some((repo, Post::NSID, key)) = pds::split_at_uri(uri) else {
        return Err(SpaceError::Conflict);
    };
    if repo == world.as_str()
        || author != repo
        || Tid::decode(key).is_err()
        || txn.get(&keys::repo_record(world, Scene::NSID, scene)).await?.is_none()
    {
        return Err(SpaceError::Conflict);
    }
    Ok(())
}

pub(crate) async fn check_pending(
    txn: &Txn<'_>,
    world: &Did,
    admission: &motet_rules::world::Admission,
) -> Result<(), SpaceError> {
    if admission.post.cid.as_str().parse::<Cid>().is_err()
        || i64::try_from(admission.authority_rev).is_err()
        || i64::try_from(admission.place.seq).is_err()
    {
        return Err(SpaceError::Conflict);
    }
    check_post(
        txn,
        world,
        admission.author.as_str(),
        admission.scene.as_str(),
        admission.post.uri.as_str(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::pin::pin;

    use super::{Credential, StatusCode, XrpcError, transition_guard};

    /// Checking before an old request drains would let an account leave
    /// during the wait and still enter the private roster.
    #[tokio::test]
    async fn a_transition_requires_live_accounts_after_earlier_requests_finish() {
        let credential = Credential::new([1; 32]);
        let earlier = credential.transition.read().await;
        let active = Cell::new(true);
        let check = async { active.get().then_some(()).ok_or(XrpcError::AuthRequired) };
        let mut transition = pin!(transition_guard(&credential, Some(check)));
        assert!(futures::poll!(&mut transition).is_pending());
        active.set(false);
        drop(earlier);
        assert!(matches!(transition.await, Err(XrpcError::AuthRequired)));
    }

    /// Readers arriving during a host lookup must not block behind network
    /// I/O. The conversion must not wait on a verdict that can now go stale.
    #[tokio::test]
    async fn renewed_contention_refuses_the_transition_instead_of_waiting_again() {
        let credential = Credential::new([2; 32]);
        let reader = Cell::new(None);
        let check = async {
            reader.set(Some(
                credential.transition.try_read().expect("no lock across host checks"),
            ));
            Ok(())
        };
        let mut transition = pin!(transition_guard(&credential, Some(check)));
        assert!(matches!(
            futures::poll!(&mut transition),
            std::task::Poll::Ready(Err(XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                ..
            }))
        ));
    }
}
