//! Edit the signed scene, admission rules and private queue together. The
//! members Space still controls reading; casting never grants membership.

use std::collections::BTreeSet;

use atproto_lexicon::validation::syntax::{validate_cid, validate_did, validate_record_key, validate_tid};
use atproto_record::tid::Tid;
use atproto_space::{SpaceUri, space_repo::OpAction};
use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use motet_lexicons::at_motet_pilot_play_membersceneedit::{MemberSceneEditOutput, NSID};
use motet_lexicons::at_motet_pilot_scene::Scene;
use motet_lexicons::at_motet_pilot_worlddefs::{MemberRole, MemberSelection};
use motet_lexicons::{valid_member_history, valid_member_selections};
use motet_rules::world::{Command, Outcome, Refusal};
use motet_rules::{Did, OperationId, SceneId};
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{MAX_CAST, SCENE, can_join_cast};
use crate::authorization::Actor;
use crate::gm_roles::{self, Duty};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError, SpaceWrite};
use crate::{member_overview, world};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 256 * 1024,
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
            let result = shard
                .run(request)
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid scene edit".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(cause: SpaceError) -> XrpcError {
    match cause {
        SpaceError::NotAuthorized | SpaceError::NotFound | SpaceError::Deleted => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "scene edit not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "scene edit conflicts with current state".into(),
        },
        _ => XrpcError::Internal,
    }
}

#[derive(Deserialize)]
struct Input {
    world: Did,
    scene: String,
    generation: String,
    #[serde(flatten)]
    action: Action,
}

// A client omitting either list must not accidentally clear assignments.
#[derive(Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Action {
    Status {},
    Set {
        op: String,
        swap_record: String,
        cast: Vec<String>,
        retained_roles: Vec<String>,
        member_characters: Vec<MemberSelection>,
    },
    Close {
        op: String,
        swap_record: String,
    },
    Reopen {
        op: String,
        swap_record: String,
    },
}

impl Action {
    fn edit(&self) -> Option<(&str, &str)> {
        match self {
            Self::Status {} => None,
            Self::Set { op, swap_record, .. } | Self::Close { op, swap_record } | Self::Reopen { op, swap_record } => {
                Some((op, swap_record))
            }
        }
    }
}

fn valid_cast(cast: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    !cast.is_empty() && cast.len() <= MAX_CAST && cast.iter().all(|did| validate_did(did).is_ok() && seen.insert(did))
}

struct Request {
    actor: Actor,
    space: SpaceUri,
    generation: String,
    action: Action,
}

impl Request {
    fn parse(caller: Caller, body: &[u8]) -> Result<Self, XrpcError> {
        let Input {
            world,
            scene,
            generation,
            action,
        } = serde_json::from_slice(body).map_err(|_| invalid())?;
        validate_tid(&scene).map_err(|_| invalid())?;
        validate_tid(&generation).map_err(|_| invalid())?;
        let actor = Actor::from_caller(caller, world).map_err(error)?;
        let space = format!("at:space/{}/{}/{scene}", actor.world, spaces::MEMBERS_SCENE)
            .parse()
            .map_err(|_| invalid())?;
        if let Some((op, swap)) = action.edit() {
            validate_record_key(op).map_err(|_| invalid())?;
            validate_cid(swap).map_err(|_| invalid())?;
        }
        if let Action::Set {
            cast,
            retained_roles,
            member_characters,
            ..
        } = &action
        {
            let mut ids = BTreeSet::new();
            if !valid_cast(cast)
                || retained_roles.len() + member_characters.len() > MAX_CAST
                || !valid_member_selections(member_characters)
                || !retained_roles
                    .iter()
                    .all(|id| validate_tid(id).is_ok() && ids.insert(id))
                || !member_characters.iter().all(|choice| ids.insert(&choice.id))
            {
                return Err(invalid());
            }
        }
        Ok(Self {
            actor,
            space,
            generation,
            action,
        })
    }

    async fn authorize(&self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let actor = &self.actor;
        // A status token would otherwise also authorize a later write.
        actor.consume(txn).await?;
        member_overview::table(txn, actor).await?;
        if !gm_roles::can_rpc(txn, actor, Duty::Scenes, NSID).await? {
            return Err(SpaceError::NotAuthorized);
        }
        let state = spaces::info_txn(txn, &self.space).await?;
        if state.deleted
            || state.space != self.space
            || state.generation != self.generation
            || state.allowed_clients.is_some()
        {
            return Err(SpaceError::NotAuthorized);
        }
        actor.check_space_read(txn, &self.space).await
    }

    // Bind the receipt to this actor and exact request. Keep the caller's
    // operation ID out of storage keys and replay the current scene, not a copy.
    async fn first(&self, txn: &mut Txn<'_>, op: &str) -> Result<Option<OperationId>, SpaceError> {
        let world = &self.actor.world;
        let id = URL_SAFE_NO_PAD.encode(Sha256::digest(crate::store::keys::scene_operation(
            world,
            &self.actor.member,
            op,
        )));
        let key = format!("u/{world}/member-scene-edit/{id}").into_bytes();
        let digest = Sha256::digest(spaces::encode(&(
            self.space.space_key.as_str(),
            &self.generation,
            &self.action,
        ))?);
        if let Some(raw) = txn.get(&key).await? {
            if txn.open_application(&key, &raw)? != digest.as_slice() {
                return Err(SpaceError::Conflict);
            }
            return Ok(None);
        }
        let value = txn.seal_application(&key, &digest)?;
        txn.put(key, value.into());
        Ok(Some(OperationId::new(format!("member-scene-edit/{id}"))))
    }

    async fn apply(
        &mut self,
        txn: &mut Txn<'_>,
        scene: &mut Scene,
        operation: OperationId,
    ) -> Result<Option<Vec<String>>, SpaceError> {
        let world = &self.actor.world;
        let id = SceneId::new(self.space.space_key.as_str());
        let mut previous = None;
        let command = match &mut self.action {
            Action::Set {
                cast,
                retained_roles,
                member_characters,
                ..
            } => {
                if !cast.contains(&scene.opened_by) {
                    return Err(SpaceError::Conflict);
                }
                let mut players = BTreeSet::new();
                for did in cast.iter() {
                    let player = Did::new(did);
                    if !scene.cast.contains(did) && !can_join_cast(txn, world, &self.space, &player).await? {
                        return Err(SpaceError::Conflict);
                    }
                    players.insert(player);
                }
                let roles = crate::member_characters::resolve(txn, &self.actor, member_characters).await?;
                crate::character_review::require_approved(txn, world, &roles, member_characters).await?;
                previous = Some(std::mem::replace(&mut scene.cast, std::mem::take(cast)));
                reassign(scene, retained_roles, roles)?;
                Command::SetSceneCast {
                    scene: id,
                    cast: players,
                }
            }
            Action::Close { .. } if scene.state == "open" => {
                "closed".clone_into(&mut scene.state);
                Command::CloseScene { scene: id }
            }
            Action::Reopen { .. } if scene.state == "closed" => {
                // OpenScene also creates scenes. A missing rules entry must not
                // restart numbering over earlier admissions.
                let rules = txn.world(world).ok_or(SpaceError::Conflict)?;
                if rules.check_cast(&id, &self.actor.member) != Err(Refusal::SceneClosed) {
                    return Err(SpaceError::Conflict);
                }
                "open".clone_into(&mut scene.state);
                Command::OpenScene {
                    scene: id,
                    cast: scene.cast.iter().map(Did::new).collect(),
                }
            }
            _ => return Err(SpaceError::Conflict),
        };
        let decision = txn
            .command(world.clone(), operation, command)
            .await
            .map_err(|_| SpaceError::Invalid("scene command failed".into()))?;
        if !matches!(decision, Ok(Outcome::AuthorityChanged { .. })) {
            return Err(SpaceError::Conflict);
        }
        Ok(previous)
    }

    async fn save(
        &mut self,
        txn: &mut Txn<'_>,
        cid: &str,
        scene: &mut Scene,
        operation: OperationId,
    ) -> Result<String, SpaceError> {
        // An ordered queue follows the old circle if its current player leaves.
        let previous = self.apply(txn, scene, operation).await?;
        scene.edit_revision = Some(next_revision(scene.edit_revision.as_deref())?);
        scene.member_history.get_or_insert_default();
        let mut write = SpaceWrite::create(SCENE, self.space.space_key.as_str(), scene)?;
        write.action = OpAction::Update;
        write.swap = Some(cid.to_owned());
        let result = spaces::write_as_world(txn, &self.space, vec![write]).await?;
        let next = result
            .results
            .into_iter()
            .next()
            .and_then(|result| result.cid)
            .ok_or(SpaceError::Conflict)?;
        let order = previous.as_deref().unwrap_or(&scene.cast);
        crate::turns::changed_members(txn, &self.actor, &self.space, cid, order, &next, scene).await?;
        self.actor
            .audit(txn, NSID, &format!("at://{}", self.actor.world))
            .await?;
        Ok(next)
    }
}

// Keep one immutable name per ID. Moving a retired assignment back into
// the cast still requires a current card with the original name and author.
fn reassign(scene: &mut Scene, keep: &[String], additions: Vec<MemberRole>) -> Result<(), SpaceError> {
    let mut roles = Vec::with_capacity(keep.len() + additions.len());
    let history = scene.member_history.get_or_insert_default();
    for role in scene.member_roles.take().unwrap_or_default() {
        if keep.contains(&role.id) {
            roles.push(role);
        } else {
            history.push(role);
        }
    }
    if roles.len() != keep.len() {
        return Err(SpaceError::Conflict);
    }
    for role in additions {
        if let Some(index) = history.iter().position(|old| old.id == role.id)
            && history.remove(index) != role
        {
            return Err(SpaceError::Conflict);
        }
        roles.push(role);
    }
    if !valid_member_history(&roles, history) || roles.iter().any(|role| !scene.cast.contains(&role.author)) {
        return Err(SpaceError::Conflict);
    }
    scene.member_roles = Some(roles);
    Ok(())
}

// A restored cast (or reopen) must not restore a previous scene CID.
fn next_revision(previous: Option<&str>) -> Result<String, SpaceError> {
    let Some(previous) = previous else {
        return Ok(Tid::new().encode());
    };
    let last = Tid::decode(previous).map_err(|_| SpaceError::Conflict)?;
    if last.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
        return Err(SpaceError::Conflict);
    }
    Ok(Tid::next_after(&last).encode())
}

impl Op for Request {
    type Output = MemberSceneEditOutput;
    type Error = SpaceError;

    async fn run(mut self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        self.authorize(txn).await?;
        let id = self.space.space_key.as_str();
        let row = spaces::record_txn(txn, &self.space, SCENE, id)
            .await?
            .ok_or(SpaceError::NotAuthorized)?;
        let mut scene: Scene = spaces::record_value(&row)?;
        let roles = scene.member_roles.as_deref().unwrap_or_default();
        if row.collection != SCENE
            || row.rkey != id
            || atproto_dasl::cid::compute_cid(&row.value).to_string() != row.cid
            || !matches!(scene.state.as_str(), "open" | "closed")
            || !matches!(scene.turn_days, None | Some(3 | 7 | 14))
            || !valid_cast(&scene.cast)
            || !scene.cast.contains(&scene.opened_by)
            || scene.characters.is_some()
            || roles.iter().any(|role| !scene.cast.contains(&role.author))
            || scene.edit_revision.is_some() != scene.member_history.is_some()
            || scene.edit_revision.as_ref().is_some_and(|id| validate_tid(id).is_err())
            || !valid_member_history(roles, scene.member_history.as_deref().unwrap_or_default())
        {
            return Err(SpaceError::Conflict);
        }
        let archived = world::archived(txn, &self.actor.world).await?;
        let mut cid = row.cid;
        if let Some((op, swap)) = self.action.edit()
            && let Some(operation) = self.first(txn, op).await?
        {
            if archived || cid != swap {
                return Err(SpaceError::Conflict);
            }
            cid = self.save(txn, &cid, &mut scene, operation).await?;
        }
        self.actor.check_fresh(txn).await?;
        Ok(MemberSceneEditOutput {
            actor: self.actor.member.to_string(),
            world: self.actor.world.to_string(),
            scene: row.rkey,
            generation: self.generation,
            scene_cid: cid,
            opener: scene.opened_by,
            cast: scene.cast,
            member_roles: scene.member_roles.unwrap_or_default(),
            turn_days: scene.turn_days,
            closed: scene.state == "closed",
            archived,
            op: self.action.edit().map(|(op, _)| op.to_owned()),
            extra: serde_json::Map::new(),
        })
    }
}
