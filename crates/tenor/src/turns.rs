//! Suggested turns stay on the shard. Only the cast order and pace belong
//! in the public scene. A deadline never suspends posting or passes a turn.

use atproto_dasl::Cid;
use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{validate_cid, validate_datetime, validate_did, validate_record_key};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Days, SecondsFormat, Utc};
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_play_sceneturn::{NSID, SceneTurnOutput};
use motet_lexicons::at_motet_pilot_play_setscenecast::NSID as SET_CAST;
use motet_lexicons::at_motet_pilot_scene::Scene;
use motet_rules::world::{Admission, World};
use motet_rules::{Did, SceneId};
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::authorization::{Actor, require_active_world};
use crate::membership::Roster;
use crate::publication::QueueError;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::world::{self, SceneReadPolicy};

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    cast: Vec<Did>,
    state: String,
    turn_days: Option<u8>,
}

/// The signed scene is the source of the order, not a second copy in each
/// shard log entry. The previous CID also locates the order before a cast edit.
#[derive(Deserialize, Serialize)]
struct Queue {
    cid: String,
    generation: u64,
    turn: Option<Turn>,
}

#[derive(Deserialize, Serialize)]
struct Turn {
    player: Did,
    due_at: String,
}

impl Queue {
    fn new(cid: String) -> Self {
        Self {
            cid,
            generation: 0,
            turn: None,
        }
    }

    fn load(raw: &[u8], cid: &str) -> Result<Self, SpaceError> {
        let queue: Self = spaces::decode(raw)?;
        if queue.cid != cid {
            return Err(SpaceError::Conflict);
        }
        Ok(queue)
    }

    fn current(&self) -> Option<&Did> {
        self.turn.as_ref().map(|turn| &turn.player)
    }

    // Even a solo pass at the same instant must invalidate the previous form.
    fn bump(&mut self) -> Result<(), SpaceError> {
        self.generation = self.generation.checked_add(1).ok_or(SpaceError::Conflict)?;
        Ok(())
    }

    fn revision(&self, world: &Did, scene: &SceneId) -> Result<String, SpaceError> {
        let source = (world, scene, &self.cid, self.generation);
        Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(&source)?)))
    }

    fn select(&mut self, player: Option<&Did>, days: u8, now: DateTime<Utc>) -> Result<(), SpaceError> {
        let due = now
            .checked_add_days(Days::new(u64::from(days)))
            .ok_or(SpaceError::Conflict)?;
        self.bump()?;
        self.turn = player.map(|player| Turn {
            player: player.clone(),
            due_at: due.to_rfc3339_opts(SecondsFormat::Millis, true),
        });
        Ok(())
    }

    fn reconcile(&mut self, order: &[Did], eligible: &[&Did], days: u8, now: DateTime<Utc>) -> Result<(), SpaceError> {
        if self.current().is_some_and(|player| eligible.contains(&player)) {
            return Ok(());
        }
        if self.turn.is_some() || !eligible.is_empty() {
            let next = self.current().and_then(|player| successor(order, player, eligible));
            self.select(next.or_else(|| eligible.first().copied()), days, now)?;
        }
        Ok(())
    }

    async fn reconcile_live<'a>(
        &mut self,
        txn: &Txn<'_>,
        world: &Did,
        scene: &SceneId,
        cast: &'a [Did],
        days: u8,
        now: DateTime<Utc>,
    ) -> Result<Vec<&'a Did>, SpaceError> {
        let eligible = eligible(txn, world, scene, cast, now).await?;
        self.reconcile(cast, &eligible, days, now)?;
        Ok(eligible)
    }

    fn pass(&mut self, order: &[Did], eligible: &[&Did], days: u8, now: DateTime<Utc>) -> Result<(), SpaceError> {
        let player = self.current().ok_or(SpaceError::Conflict)?;
        let next = successor(order, player, eligible).ok_or(SpaceError::Conflict)?;
        self.select(Some(next), days, now)
    }
}

fn successor<'a>(order: &'a [Did], player: &Did, eligible: &[&Did]) -> Option<&'a Did> {
    let index = order.iter().position(|did| did == player)?;
    let (before, after) = order.split_at_checked(index + 1)?;
    after.iter().chain(before).find(|did| eligible.contains(did))
}

async fn can_take_turn(
    txn: &Txn<'_>,
    rules: &World,
    world: &Did,
    scene: &SceneId,
    member: &Did,
    now: DateTime<Utc>,
) -> Result<bool, SpaceError> {
    Ok(member != world
        && rules.check_cast(scene, member).is_ok()
        && !spaces::access::roles_txn(txn, world, member.as_str()).await?.is_empty()
        && !crate::away::is_away(txn, world, member, now).await?)
}

// Use the turn's decision time for the whole cast. Otherwise two players
// returning at the same instant could become eligible on different turns.
async fn eligible<'a>(
    txn: &Txn<'_>,
    world: &Did,
    scene: &SceneId,
    cast: &'a [Did],
    now: DateTime<Utc>,
) -> Result<Vec<&'a Did>, SpaceError> {
    let rules = txn.world(world).ok_or(SpaceError::Conflict)?;
    let mut players = Vec::with_capacity(cast.len());
    for member in cast {
        if can_take_turn(txn, rules, world, scene, member, now).await? {
            players.push(member);
        }
    }
    Ok(players)
}

async fn read_block<T: serde::de::DeserializeOwned>(txn: &Txn<'_>, world: &Did, cid: &[u8]) -> Result<T, SpaceError> {
    let block = txn.get(&keys::block(world, cid)).await?.ok_or(SpaceError::Conflict)?;
    atproto_dasl::from_slice(&block).map_err(|_| SpaceError::Conflict)
}

async fn current<T: serde::de::DeserializeOwned>(
    txn: &Txn<'_>,
    world: &Did,
    scene: &SceneId,
) -> Result<(String, T), SpaceError> {
    let index = txn
        .get(&keys::repo_record(world, Scene::NSID, scene.as_str()))
        .await?
        .ok_or(SpaceError::NotFound)?;
    let cid = Cid::from_bytes(&index).map_err(|_| SpaceError::Conflict)?;
    Ok((cid.to_string(), read_block(txn, world, &index).await?))
}

async fn open(txn: &Txn<'_>, world: &Did, scene: &SceneId) -> Result<(String, Schedule), SpaceError> {
    let (cid, record) = current::<Schedule>(txn, world, scene).await?;
    if record.state != "open" {
        return Err(SpaceError::NotFound);
    }
    Ok((cid, record))
}

pub(crate) struct Suggestion {
    pub(crate) cid: String,
    pub(crate) title: String,
    pub(crate) due_at: String,
}

/// The caller checks public World membership and archive status. Read the
/// current signed record, never a title or cast from a previous queue CID.
pub(crate) async fn suggestion(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: &SceneId,
    actor: &Did,
    raw: &[u8],
) -> Result<Option<Suggestion>, SpaceError> {
    let (cid, record) = match current::<Scene>(txn, world, scene).await {
        Ok(pair) => pair,
        Err(SpaceError::NotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(days @ (3 | 7 | 14)) = record.turn_days.and_then(|n| u8::try_from(n).ok()) else {
        return Ok(None);
    };
    if record.state != "open"
        || record.extra.get("$type").and_then(serde_json::Value::as_str) != Some(Scene::NSID)
        || record.extra.contains_key("labels")
        || record.title.trim().is_empty()
        || record.title.len() > 1200
        || record.title.chars().any(char::is_control)
        || record.cast.len() > 100
        || !record.cast.contains(&record.opened_by)
        || record.cast.iter().any(|did| validate_did(did).is_err())
        || record.cast.iter().collect::<std::collections::BTreeSet<_>>().len() != record.cast.len()
    {
        return Ok(None);
    }
    let mut queue = Queue::load(raw, &cid)?;
    let now = Utc::now();
    // Activity needs no assignment choices. Only check the rest of the cast
    // when the queue needs a new player, even if someone else is asking.
    let keep = if let Some(player) = queue.current() {
        let rules = txn.world(world).ok_or(SpaceError::Conflict)?;
        record.cast.iter().any(|did| did == player.as_str())
            && can_take_turn(txn, rules, world, scene, player, now).await?
    } else {
        false
    };
    if !keep {
        let cast: Vec<_> = record.cast.into_iter().map(Did::new).collect();
        let before = queue.generation;
        queue.reconcile_live(txn, world, scene, &cast, days, now).await?;
        if queue.generation != before {
            txn.put(keys::scene_turn(world, scene.as_str()), spaces::encode(&queue)?);
        }
    }
    let Some(turn) = queue.turn.filter(|turn| turn.player == *actor) else {
        return Ok(None);
    };
    validate_datetime(&turn.due_at, ValidateFlags::empty()).map_err(|_| SpaceError::Conflict)?;
    Ok(Some(Suggestion {
        cid,
        title: record.title,
        due_at: turn.due_at,
    }))
}

/// Called for ordered public scenes after the rules and signed repo change.
pub(crate) async fn changed(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: &str,
    cid: &str,
    record: &serde_json::Value,
) -> Result<(), XrpcError> {
    let schedule = Schedule::deserialize(record).map_err(|_| XrpcError::Internal)?;
    update(txn, world, &SceneId::new(scene), cid, &schedule, Utc::now())
        .await
        .map_err(error)
}

async fn update(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: &SceneId,
    cid: &str,
    record: &Schedule,
    now: DateTime<Utc>,
) -> Result<(), SpaceError> {
    if !matches!(world::scene_read_policy(txn, world).await?, SceneReadPolicy::Public) {
        return Err(SpaceError::NotAuthorized);
    }
    let key = keys::scene_turn(world, scene.as_str());
    if record.state != "open" {
        txn.delete(key);
        return Ok(());
    }
    let days = record.turn_days.ok_or(SpaceError::Conflict)?;
    let eligible = eligible(txn, world, scene, &record.cast, now).await?;
    let mut queue: Queue = match txn.get(&key).await? {
        None => Queue::new(cid.into()),
        Some(raw) => spaces::decode(&raw)?,
    };
    // When the current player is removed, follow the old circle to the
    // next survivor before considering additions to the new cast.
    let previous;
    let order = if queue.current().is_some_and(|player| !record.cast.contains(player)) {
        let old: Cid = queue.cid.parse().map_err(|_| SpaceError::Conflict)?;
        previous = read_block::<Schedule>(txn, world, &old.to_bytes()).await?;
        &previous.cast
    } else {
        &record.cast
    };
    if queue.cid != cid {
        cid.clone_into(&mut queue.cid);
        queue.bump()?;
    }
    queue.reconcile(order, &eligible, days, now)?;
    txn.put(key, spaces::encode(&queue)?);
    Ok(())
}

/// Publication calls this only on a first public in-character admission,
/// never on replay, edits, closings or recreation of the same post URI.
pub(crate) async fn admitted(txn: &mut Txn<'_>, world: &Did, admission: &Admission) -> Result<(), QueueError> {
    let scene = &admission.scene;
    let key = keys::scene_turn(world, scene.as_str());
    let Some(raw) = txn.get(&key).await? else {
        return Ok(());
    };
    if !matches!(world::scene_read_policy(txn, world).await?, SceneReadPolicy::Public) {
        return Ok(());
    }
    let (cid, record) = open(txn, world, scene).await?;
    let mut queue = Queue::load(&raw, &cid)?;
    let days = record.turn_days.ok_or(QueueError::State("Free scene has a queue"))?;
    let now = Utc::now();
    let before = queue.generation;
    let eligible = queue.reconcile_live(txn, world, scene, &record.cast, days, now).await?;
    if queue.current() == Some(&admission.author) {
        queue.pass(&record.cast, &eligible, days, now)?;
    }
    if queue.generation != before {
        txn.put(key, spaces::encode(&queue)?);
    }
    Ok(())
}

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 8192,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            if !input.params.is_empty() {
                return Err(invalid());
            }
            let request = Request::parse(caller, &input.body)?;
            let status = shard
                .run(request)
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(status))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid scene turn request".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "scene turn action not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "scene turn action conflicts with current state".into(),
        },
        SpaceError::NotFound => XrpcError::NotFound,
        _ => XrpcError::Internal,
    }
}

#[derive(Deserialize)]
struct Input {
    world: Did,
    scene: SceneId,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Action {
    Status {},
    Pass {
        op: String,
        swap_record: String,
        revision: String,
    },
    Assign {
        op: String,
        swap_record: String,
        revision: String,
        target: Did,
    },
}

#[derive(Serialize)]
struct Change {
    op: String,
    swap_record: String,
    revision: String,
    target: Option<Did>,
}

struct Request {
    actor: Actor,
    scene: SceneId,
    change: Option<Change>,
}

impl Request {
    fn parse(caller: Caller, body: &[u8]) -> Result<Self, XrpcError> {
        let Input { world, scene, action } = serde_json::from_slice(body).map_err(|_| invalid())?;
        validate_did(world.as_str()).map_err(|_| invalid())?;
        validate_record_key(scene.as_str()).map_err(|_| invalid())?;
        let change = match action {
            Action::Status {} => None,
            Action::Pass {
                op,
                swap_record,
                revision,
            } => Some(Change {
                op,
                swap_record,
                revision,
                target: None,
            }),
            Action::Assign {
                op,
                swap_record,
                revision,
                target,
            } => {
                validate_did(target.as_str()).map_err(|_| invalid())?;
                Some(Change {
                    op,
                    swap_record,
                    revision,
                    target: Some(target),
                })
            }
        };
        if let Some(change) = &change {
            validate_record_key(&change.op).map_err(|_| invalid())?;
            validate_cid(&change.swap_record).map_err(|_| invalid())?;
            if !(1..=512).contains(&change.revision.len()) {
                return Err(invalid());
            }
        }
        let actor = Actor::from_caller(caller, world).map_err(error)?;
        Ok(Self { actor, scene, change })
    }

    async fn authorize(&self, txn: &mut Txn<'_>) -> Result<bool, SpaceError> {
        let actor = &self.actor;
        // A token that read status could otherwise be reused with a write body.
        actor.consume(txn).await?;
        let info = require_active_world(txn, &actor.world).await?;
        let role = if info.owner == actor.member {
            spaces::OWNER_ROLE
        } else {
            spaces::GM_ROLE
        };
        Roster::public(txn, info).await?;
        actor.member_can_rpc(txn, role, SET_CAST).await
    }
}

impl Change {
    // Receipts bind the entire intent, including the scene. The key already
    // binds the actor and World. Never store or replay a previous status.
    async fn first(&self, txn: &mut Txn<'_>, actor: &Actor, scene: &SceneId) -> Result<bool, SpaceError> {
        let key = keys::turn_operation(&actor.world, &actor.member, &self.op);
        let intent = Sha256::digest(spaces::encode(&(scene, self))?);
        if let Some(raw) = txn.get(&key).await? {
            if raw.as_ref() != intent.as_slice() {
                return Err(SpaceError::Conflict);
            }
            return Ok(false);
        }
        txn.put(key, bytes::Bytes::copy_from_slice(&intent));
        Ok(true)
    }
}

impl Op for Request {
    type Output = SceneTurnOutput;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<SceneTurnOutput, SpaceError> {
        let may_assign = self.authorize(txn).await?;
        let Self { actor, scene, change } = self;
        let world = &actor.world;
        let (cid, record) = open(txn, world, &scene).await?;
        let change = match change {
            Some(edit) if record.turn_days.is_none() || (edit.target.is_some() && !may_assign) => {
                return Err(SpaceError::NotAuthorized);
            }
            Some(edit) if edit.first(txn, &actor, &scene).await? => Some(edit),
            _ => None,
        };
        let archived = world::archived(txn, world).await?;
        if archived && change.is_some() {
            return Err(SpaceError::Conflict);
        }
        let can_assign = !archived && may_assign && record.turn_days.is_some();
        let mut choices = None;
        let queue = if let Some(days) = record.turn_days {
            let key = keys::scene_turn(world, scene.as_str());
            let raw = txn.get(&key).await?.ok_or(SpaceError::Conflict)?;
            let mut queue = Queue::load(&raw, &cid)?;
            let before = queue.generation;
            let now = Utc::now();
            // Reading an archive must not advance the turn or reset its deadline.
            let eligible = if archived {
                Vec::new()
            } else {
                queue
                    .reconcile_live(txn, world, &scene, &record.cast, days, now)
                    .await?
            };
            if let Some(edit) = change {
                if edit.swap_record != queue.cid || edit.revision != queue.revision(world, &scene)? {
                    return Err(SpaceError::Conflict);
                }
                match edit.target {
                    Some(target) if eligible.contains(&&target) => queue.select(Some(&target), days, now)?,
                    Some(_) => return Err(SpaceError::Conflict),
                    None if queue.current() == Some(&actor.member) => queue.pass(&record.cast, &eligible, days, now)?,
                    None => return Err(SpaceError::NotAuthorized),
                }
                let uri = format!("at://{world}/{}/{scene}", Scene::NSID);
                actor.audit(txn, NSID, &uri).await?;
            }
            if before != queue.generation {
                txn.put(key, spaces::encode(&queue)?);
            }
            if can_assign {
                choices = Some(eligible.into_iter().map(ToString::to_string).collect());
            }
            queue
        } else {
            Queue::new(cid)
        };
        Ok(SceneTurnOutput {
            world: world.to_string(),
            scene: scene.to_string(),
            revision: queue.revision(world, &scene)?,
            scene_cid: queue.cid,
            archived: archived.then_some(true),
            can_assign,
            can_pass: !archived && queue.turn.as_ref().is_some_and(|turn| turn.player == actor.member),
            current: queue.turn.as_ref().map(|turn| turn.player.to_string()),
            due_at: queue.turn.map(|turn| turn.due_at),
            eligible: choices,
            days: record.turn_days.map(i64::from),
            extra: serde_json::Map::new(),
        })
    }
}
