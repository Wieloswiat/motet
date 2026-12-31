//! Scene records share a shard transaction with their rules and attribution.

pub(crate) mod member_edit;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::sync::Arc;

use atproto_dasl::{BlockStorage, Cid};
use atproto_record::{datetime::Datetime, tid::Tid};
use atproto_space::space_repo::OpAction;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use motet_lexicons::at_motet_pilot_play_getscenecontrols::{GetSceneControlsOutput as SceneControls, NSID as CONTROLS};
use motet_lexicons::at_motet_pilot_setscenecast::Placement;
use motet_lexicons::at_motet_pilot_worlddefs::{MemberSelection, Place};
use motet_rules::world::{Command, Outcome};
use motet_rules::{Did, OperationId, SceneId};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::authorization::Actor;
use crate::character_review::{self, Checked, Interrupt};
use crate::gm_roles::SceneGrants;
use crate::pds::Pds;
use crate::repo::{self, RepoError, Write};
use crate::shard::{Handle, Op, Rejected, Txn};
use crate::spaces::{self, SpaceError, SpaceWrite};
use crate::store::keys;
use crate::world::SceneReadPolicy::{Closing, MembersOnly, Public};

const SCENE: &str = "at.motet.pilot.scene";
const OPEN: &str = "at.motet.pilot.play.openScene";
pub const OPEN_MEMBERS: &str = "at.motet.pilot.play.openMembersScene";
const SET_CAST: &str = "at.motet.pilot.play.setSceneCast";
const CLOSE: &str = "at.motet.pilot.play.closeScene";
const MAX_CAST: usize = 100;

const METHODS: [Method; 4] = [
    Method {
        nsid: CONTROLS,
        kind: Kind::Query,
        access: Access::Service,
        max_body: 0,
    },
    Method {
        nsid: OPEN,
        kind: Kind::Procedure,
        access: Access::Service,
        max_body: 256 * 1024,
    },
    Method {
        nsid: SET_CAST,
        kind: Kind::Procedure,
        access: Access::Service,
        max_body: 256 * 1024,
    },
    Method {
        nsid: CLOSE,
        kind: Kind::Procedure,
        access: Access::Service,
        max_body: 4096,
    },
];

/// Add typed public-scene operations to the service-auth registry.
#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    mut service: Service<S>,
    shard: &Handle,
    member_opening: bool,
    pds: &Arc<Pds>,
) -> Service<S> {
    for method in METHODS {
        let shard = shard.clone();
        let nsid = method.nsid;
        let pds = Arc::clone(pds);
        service = service.method(method, move |_, caller, input| {
            dispatch(shard.clone(), nsid, caller, input, member_opening, Arc::clone(&pds))
        });
    }
    service
}

#[must_use]
pub(crate) fn register_members<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    members_play: bool,
) -> Service<S> {
    let shard = shard.clone();
    let method = Method {
        nsid: OPEN_MEMBERS,
        kind: Kind::Procedure,
        access: Access::Service,
        max_body: 256 * 1024,
    };
    service.method(method, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            let input: OpenRequest =
                serde_json::from_slice(&input.body).map_err(|_| invalid("invalid members scene request"))?;
            if input.turn_days.is_some() && !members_play {
                return Err(invalid("ordered members scenes are not enabled"));
            }
            let changed = shard
                .run(OpenMembersScene::from_request(caller, input)?)
                .await
                .map_err(internal)??;
            Ok(crate::api::no_store(changed))
        }
    })
}

#[derive(Deserialize, Serialize)]
#[expect(missing_debug_implementations, reason = "scene requests can contain private prose")]
pub struct OpenInput {
    pub op: String,
    pub world: String,
    pub title: String,
    pub location: Option<String>,
    pub arc: Option<String>,
    #[serde(default)]
    pub cast: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct OpenRequest {
    #[serde(flatten)]
    scene: OpenInput,
    // Keep requests without a label identical to pre-label operation receipts.
    #[serde(rename = "directoryLabel", skip_serializing_if = "Option::is_none")]
    directory_label: Option<String>,
    #[serde(
        rename = "turnDays",
        default,
        deserialize_with = "turn_days",
        skip_serializing_if = "Option::is_none"
    )]
    turn_days: Option<u8>,
    #[serde(
        default,
        deserialize_with = "motet_lexicons::character_choices",
        skip_serializing_if = "Option::is_none"
    )]
    characters: Option<Vec<String>>,
    #[serde(
        rename = "memberCharacters",
        default,
        deserialize_with = "choices",
        skip_serializing_if = "Option::is_none"
    )]
    member_characters: Option<Vec<MemberSelection>>,
}

// Do not treat an explicit null as a scene without assignments.
fn choices<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Vec<MemberSelection>>, D::Error> {
    let choices = Vec::deserialize(input)?;
    if choices.len() > MAX_CAST {
        return Err(serde::de::Error::custom("a cast can have at most 100 characters"));
    }
    Ok(Some(choices))
}

// Only omission means Free. In particular, do not accept an explicit null.
fn turn_days<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<u8>, D::Error> {
    match u8::deserialize(input)? {
        days @ (3 | 7 | 14) => Ok(Some(days)),
        _ => Err(serde::de::Error::custom("turnDays must be 3, 7 or 14")),
    }
}

/// The explicit private open operation, registered only when opted in.
/// The trusted caller supplies the verified member and request, not the Space URI.
#[expect(
    missing_debug_implementations,
    reason = "the staged request can contain private prose"
)]
pub struct OpenMembersScene {
    request: MutationRequest,
    change: Change,
    directory_label: Option<String>,
}

impl OpenMembersScene {
    pub fn new(caller: Caller, input: OpenInput) -> Result<Self, XrpcError> {
        Self::with_directory_label(caller, input, None)
    }

    /// Only a separate, explicit label may appear in the World members' directory.
    pub fn with_directory_label(
        caller: Caller,
        scene: OpenInput,
        directory_label: Option<String>,
    ) -> Result<Self, XrpcError> {
        Self::from_request(
            caller,
            OpenRequest {
                scene,
                directory_label,
                turn_days: None,
                characters: None,
                member_characters: None,
            },
        )
    }

    fn from_request(caller: Caller, input: OpenRequest) -> Result<Self, XrpcError> {
        if !matches!(&caller, Caller::Service { lxm, .. } if lxm == OPEN_MEMBERS) {
            return Err(XrpcError::AuthRequired);
        }
        if input.characters.is_some() {
            return Err(invalid("public characters are not available in members-only scenes"));
        }
        if input
            .directory_label
            .as_deref()
            .is_some_and(|label| !motet_lexicons::valid_directory_label(label))
        {
            return Err(invalid("invalid members scene directory label"));
        }
        let request = serde_json::to_value(&input).map_err(internal)?;
        let (world, op, change) = parse_open(input.scene, input.turn_days, None, input.member_characters)?;
        let actor = Actor::from_caller(caller, world).map_err(space_error)?;
        Ok(Self {
            request: MutationRequest {
                actor,
                method: OPEN_MEMBERS,
                op,
                request,
            },
            change,
            directory_label: input.directory_label,
        })
    }
}

impl Op for OpenMembersScene {
    type Output = MembersChanged;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let Self {
            request,
            change,
            directory_label,
        } = self;
        let mode = request.authorize(txn).await?;
        if !matches!(mode, MembersOnly) {
            return Err(scene_write_forbidden());
        }
        let ordered = matches!(change, Change::Open { turn_days: Some(_), .. });
        if ordered {
            // Public profiles can host private scenes, but not a queue that memberTurn cannot read.
            crate::member_overview::table(txn, &request.actor)
                .await
                .map_err(space_error)?;
        }
        let receipt_key = request.receipt_key();
        if let Some(result) = request
            .replay_or_require_writable::<MembersChanged>(txn, &receipt_key)
            .await?
        {
            if ordered {
                request
                    .actor
                    .check_space_read(txn, &result.space)
                    .await
                    .map_err(space_error)?;
            }
            request.actor.check_fresh(txn).await.map_err(space_error)?;
            return Ok(result);
        }
        let result = write_members(txn, &request, change, directory_label).await?;
        if ordered {
            crate::turns::opened_members(txn, &request.actor, &result)
                .await
                .map_err(space_error)?;
        }
        request.actor.check_fresh(txn).await.map_err(space_error)?;
        request.finish(txn, receipt_key, &result.uri, &result).await?;
        Ok(result)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CastInput {
    op: String,
    world: String,
    scene: String,
    cast: Vec<String>,
    #[serde(
        default,
        deserialize_with = "motet_lexicons::character_choices",
        skip_serializing_if = "Option::is_none"
    )]
    characters: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "motet_lexicons::scene_placement",
        skip_serializing_if = "Option::is_none"
    )]
    move_to: Option<Placement>,
    swap_record: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CloseInput {
    op: String,
    world: String,
    scene: String,
    swap_record: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Changed {
    pub scene: String,
    pub uri: String,
    pub cid: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct MembersChanged {
    pub scene: String,
    pub space: atproto_space::SpaceUri,
    pub generation: String,
    pub uri: String,
    pub cid: String,
}

#[derive(Deserialize, Serialize)]
struct Receipt<M, Q, R> {
    method: M,
    request: Q,
    result: R,
}

enum Change {
    Open {
        title: String,
        location: Option<String>,
        arc: Option<String>,
        cast: Vec<Did>,
        turn_days: Option<u8>,
        characters: Option<Vec<String>>,
        member_characters: Option<Vec<MemberSelection>>,
    },
    Cast {
        scene: String,
        cast: Vec<Did>,
        characters: Option<Vec<String>>,
        move_to: Option<Placement>,
        swap: Cid,
    },
    Close {
        scene: String,
        swap: Cid,
    },
}

struct MutationRequest {
    actor: Actor,
    method: &'static str,
    op: String,
    request: Value,
}

struct Mutate {
    request: MutationRequest,
    change: Change,
}

fn invalid(error: impl Display) -> XrpcError {
    XrpcError::InvalidRequest(error.to_string())
}

fn internal(error: impl Display) -> XrpcError {
    tracing::error!(%error, "scene operation failed");
    XrpcError::Internal
}

fn space_error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "the actor lacks the current World RPC grant".into(),
        },
        SpaceError::NotFound | SpaceError::Deleted => XrpcError::NotFound,
        SpaceError::Invalid(message) | SpaceError::Repo(RepoError::InvalidRecord(message)) => invalid(message),
        other => internal(other),
    }
}

fn repo_error(error: RepoError) -> XrpcError {
    match error {
        RepoError::InvalidRecord(message) => invalid(message),
        RepoError::RecordNotFound(_) | RepoError::UnknownWorld(_) => XrpcError::NotFound,
        RepoError::InvalidSwap => invalid_swap(),
        other => internal(other),
    }
}

fn invalid_swap() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_REQUEST,
        name: "InvalidSwap",
        message: "the scene changed since the supplied swapRecord".into(),
    }
}

fn world(value: String) -> Result<Did, XrpcError> {
    atproto_lexicon::validation::syntax::validate_did(&value).map_err(invalid)?;
    Ok(Did::new(value))
}

fn key(value: &str) -> Result<(), XrpcError> {
    atproto_record::record_key::check_record_key(value).map_err(invalid)
}

fn cast(values: Vec<String>) -> Result<Vec<Did>, XrpcError> {
    if values.len() > MAX_CAST {
        return Err(invalid("cast exceeds 100 members"));
    }
    values
        .into_iter()
        .map(|value| {
            atproto_lexicon::validation::syntax::validate_did(&value).map_err(invalid)?;
            Ok(Did::new(value))
        })
        .collect()
}

fn parse_open(
    body: OpenInput,
    turn_days: Option<u8>,
    characters: Option<Vec<String>>,
    member_characters: Option<Vec<MemberSelection>>,
) -> Result<(Did, String, Change), XrpcError> {
    key(&body.op)?;
    if let Some(value) = &body.location {
        key(value)?;
    }
    if let Some(value) = &body.arc {
        key(value)?;
    }
    Ok((
        world(body.world)?,
        body.op,
        Change::Open {
            title: body.title,
            location: body.location,
            arc: body.arc,
            cast: cast(body.cast)?,
            turn_days,
            characters,
            member_characters,
        },
    ))
}

async fn dispatch(
    shard: Handle,
    method: &'static str,
    caller: Caller,
    input: Input,
    member_opening: bool,
    pds: Arc<Pds>,
) -> Result<Response, XrpcError> {
    if method == CONTROLS {
        let [(name, target)] = input.params.as_slice() else {
            return Err(invalid("expected exactly one world parameter"));
        };
        if name != "world" {
            return Err(invalid("expected exactly one world parameter"));
        }
        let actor = Actor::from_caller(caller, world(target.clone())?).map_err(space_error)?;
        let mut controls = shard.run(Controls(actor)).await.map_err(internal)??;
        controls.member_character_cast = member_opening.then_some(true);
        controls.member_ordered_turns = member_opening.then_some(true);
        return Ok(Json(controls).into_response());
    }
    let request: Value = serde_json::from_slice(&input.body).map_err(invalid)?;
    if request.get("memberCharacters").is_some() || request.get("memberRoles").is_some() {
        return Err(invalid("members-only characters are not available in public scenes"));
    }
    let (world, op, change) = match method {
        OPEN => {
            let body: OpenRequest = serde_json::from_slice(&input.body).map_err(invalid)?;
            parse_open(body.scene, body.turn_days, body.characters, None)?
        }
        SET_CAST => {
            if !request.is_object() || !input.params.is_empty() {
                return Err(invalid("invalid cast change"));
            }
            let body: CastInput = serde_json::from_slice(&input.body).map_err(|_| invalid("invalid cast change"))?;
            key(&body.op)?;
            key(&body.scene)?;
            let swap = body.swap_record.parse().map_err(invalid)?;
            (
                world(body.world)?,
                body.op,
                Change::Cast {
                    scene: body.scene,
                    cast: cast(body.cast)?,
                    characters: body.characters,
                    move_to: body.move_to,
                    swap,
                },
            )
        }
        CLOSE => {
            let body: CloseInput = serde_json::from_slice(&input.body).map_err(invalid)?;
            key(&body.op)?;
            key(&body.scene)?;
            let swap = body.swap_record.parse().map_err(invalid)?;
            (
                world(body.world)?,
                body.op,
                Change::Close {
                    scene: body.scene,
                    swap,
                },
            )
        }
        _ => return Err(XrpcError::MethodNotImplemented),
    };
    let actor = Actor::from_caller(caller, world).map_err(space_error)?;
    let mutation = Mutate {
        request: MutationRequest {
            actor,
            method,
            op,
            request,
        },
        change,
    };
    let changed = character_review::run_checked(&shard, &pds, mutation).await?;
    Ok(Json(changed).into_response())
}

struct Controls(Actor);

impl Op for Controls {
    type Output = SceneControls;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<SceneControls, XrpcError> {
        self.0.check_fresh(txn).await.map_err(space_error)?;
        let grants = SceneGrants::current(txn, &self.0).await.map_err(space_error)?;
        let writable = !crate::world::archived(txn, &self.0.world).await.map_err(internal)?;
        self.0.check_fresh(txn).await.map_err(space_error)?;
        let allowed = |method| grants.allows(method).map_err(space_error);
        // Cast and close grants are checked again on each write.
        Ok(SceneControls {
            set_cast: writable && allowed(SET_CAST)?,
            close: writable && allowed(CLOSE)?,
            // Advertise support independently of this member's grants.
            ordered_turns: Some(true),
            exact_public_edits: Some(true),
            scene_tools: Some(true),
            move_scene: Some(true),
            character_cast: Some(true),
            member_character_cast: None,
            member_ordered_turns: None,
            extra: serde_json::Map::new(),
        })
    }
}

pub(crate) async fn read_block<T: DeserializeOwned>(txn: &Txn<'_>, world: &Did, cid: &[u8]) -> Result<T, SpaceError> {
    let block = txn.get(&keys::block(world, cid)).await?.ok_or(SpaceError::Conflict)?;
    atproto_dasl::from_slice(&block).map_err(|_| SpaceError::Conflict)
}

pub(crate) async fn current<T: DeserializeOwned>(
    txn: &Txn<'_>,
    world: &Did,
    scene: &SceneId,
) -> Result<(String, T), SpaceError> {
    let index = txn
        .get(&keys::repo_record(world, SCENE, scene.as_str()))
        .await?
        .ok_or(SpaceError::NotFound)?;
    let cid = Cid::from_bytes(&index).map_err(|_| SpaceError::Conflict)?;
    Ok((cid.to_string(), read_block(txn, world, &index).await?))
}

/// Load the current signed public record through the transaction overlay.
async fn existing(txn: &Txn<'_>, world: &Did, scene: &str, swap: Cid) -> Result<Value, XrpcError> {
    let index = txn
        .get(&keys::repo_record(world, SCENE, scene))
        .await
        .map_err(internal)?
        .ok_or(XrpcError::NotFound)?;
    let cid = Cid::from_bytes(&index).map_err(internal)?;
    if cid != swap {
        return Err(invalid_swap());
    }
    let block = txn
        .blocks(world)
        .get(&cid)
        .await
        .map_err(internal)?
        .ok_or_else(|| internal("scene index points to a missing block"))?;
    atproto_dasl::from_slice_to_json(&block).map_err(internal)
}

fn require_open(record: &Value) -> Result<(), XrpcError> {
    match record.get("state").and_then(Value::as_str) {
        Some("open") => Ok(()),
        Some("closed") => Err(XrpcError::Protocol {
            status: StatusCode::BAD_REQUEST,
            name: "SceneClosed",
            message: "the scene is already closed".into(),
        }),
        _ => Err(invalid("the scene is not open")),
    }
}

fn active_place(places: Option<&[Place]>, id: Option<&str>) -> bool {
    id.is_none_or(|id| {
        places.is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry.id == id && entry.archived != Some(true))
        })
    })
}

// Check new assignments inside the World transaction, after replay. Archiving
// a place must not invalidate receipts, cast edits or closure of an old scene.
async fn check_places(txn: &Txn<'_>, world: &Did, location: Option<&str>, arc: Option<&str>) -> Result<(), XrpcError> {
    if location.is_none() && arc.is_none() {
        return Ok(());
    }
    let settings = crate::management::current(txn, world).await.map_err(space_error)?;
    if settings.public
        && settings.details.config.is_some_and(|config| {
            active_place(config.locations.as_deref(), location) && active_place(config.arcs.as_deref(), arc)
        })
    {
        return Ok(());
    }
    Err(invalid("choose an active location and story arc from this World"))
}

async fn move_scene(txn: &Txn<'_>, world: &Did, record: &mut Value, placement: Placement) -> Result<(), XrpcError> {
    check_places(
        txn,
        world,
        placement.location.as_deref().filter(|id| !id.is_empty()),
        placement.arc.as_deref().filter(|id| !id.is_empty()),
    )
    .await?;
    let fields = record.as_object_mut().ok_or(XrpcError::Internal)?;
    let mut moved = false;
    for (field, id) in [("location", placement.location), ("arc", placement.arc)] {
        let Some(id) = id else { continue };
        if id.is_empty() {
            moved |= fields.remove(field).is_some();
        } else if fields.get(field).and_then(Value::as_str) != Some(&id) {
            fields.insert(field.into(), id.into());
            moved = true;
        }
    }
    if !moved {
        return Err(invalid("choose a different location or story arc"));
    }
    Ok(())
}

// Only the signed array carries a turn order. Admission always uses the same players as a set.
fn set_cast(record: &mut Value, mut cast: Vec<Did>) -> Result<(BTreeSet<Did>, bool), XrpcError> {
    let opener = record
        .get("openedBy")
        .and_then(Value::as_str)
        .ok_or_else(|| internal("scene has no opener"))?;
    if !cast.iter().any(|did| did.as_str() == opener) {
        cast.insert(0, Did::new(opener));
    }
    if record.get("turnDays").is_none() {
        cast.sort_unstable();
        cast.dedup();
    } else if let Some(previous) = record.get("cast") {
        // Keep returning players in signed order. Append additions by DID,
        // independently of the client's input order.
        let mut positions = BTreeMap::new();
        let previous = previous.as_array().ok_or_else(|| internal("invalid scene cast"))?;
        for (index, member) in previous.iter().enumerate() {
            let did = member.as_str().ok_or_else(|| internal("invalid scene cast member"))?;
            positions.insert(did, index);
        }
        let rank = |did: &Did| positions.get(did.as_str()).copied().unwrap_or(usize::MAX);
        cast.sort_unstable_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    }
    if cast.len() > MAX_CAST {
        return Err(invalid("cast including the opener exceeds 100 members"));
    }
    let count = cast.len();
    let signed = json!(cast);
    let players: BTreeSet<_> = cast.into_iter().collect();
    if players.len() != count {
        return Err(invalid("ordered cast members must be unique"));
    }
    let fields = record.as_object_mut().ok_or(XrpcError::Internal)?;
    let changed = fields.get("cast") != Some(&signed);
    fields.insert("cast".into(), signed);
    Ok((players, changed))
}

// An older client can remove a player but cannot silently clear everyone else's roles.
fn set_characters(
    record: &mut Value,
    players: &BTreeSet<Did>,
    characters: Option<Vec<String>>,
) -> Result<bool, XrpcError> {
    let in_cast = |uri: &str| {
        motet_lexicons::character_owner(uri).is_some_and(|author| players.iter().any(|did| did.as_str() == author))
    };
    if let Some(characters) = characters {
        if !characters.iter().all(|uri| in_cast(uri)) {
            return Err(invalid("choose public characters belonging to cast members"));
        }
        let fields = record.as_object_mut().ok_or(XrpcError::Internal)?;
        let signed = Value::from(characters);
        let changed = fields.get("characters") != Some(&signed);
        fields.insert("characters".into(), signed);
        return Ok(changed);
    }
    if let Some(previous) = record.get_mut("characters") {
        let roles = previous.as_array_mut().ok_or(XrpcError::Internal)?;
        let count = roles.len();
        roles.retain(|uri| uri.as_str().is_some_and(in_cast));
        return Ok(roles.len() != count);
    }
    Ok(false)
}

fn cast_error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "Check the cast and selected characters before opening a scene.".into(),
        },
        other => space_error(other),
    }
}

async fn set_member_characters(
    txn: &Txn<'_>,
    actor: &Actor,
    cast: &BTreeSet<Did>,
    choices: &[MemberSelection],
    record: &mut Value,
) -> Result<(), XrpcError> {
    let roles = crate::member_characters::resolve(txn, actor, choices)
        .await
        .map_err(cast_error)?;
    if roles
        .iter()
        .any(|role| !cast.iter().any(|did| did.as_str() == role.author))
    {
        return Err(invalid("choose characters belonging to cast members"));
    }
    character_review::require_approved(txn, &actor.world, &roles, choices)
        .await
        .map_err(character_review::error)?;
    record
        .as_object_mut()
        .ok_or(XrpcError::Internal)?
        .insert("memberRoles".into(), json!(roles));
    Ok(())
}

#[derive(Clone, Copy)]
enum SceneWrite {
    Create,
    Replace(Cid),
    MoveOnly(Cid),
}

async fn prepare(
    change: Change,
    actor: &Actor,
    txn: &Txn<'_>,
) -> Result<(String, Value, Command, SceneWrite), XrpcError> {
    let world = &actor.world;
    Ok(match change {
        Change::Open {
            title,
            location,
            arc,
            cast,
            turn_days,
            characters,
            member_characters,
        } => {
            check_places(txn, world, location.as_deref(), arc.as_deref()).await?;
            let scene = Tid::new().to_string();
            let mut record = json!({
                "$type": SCENE, "title": title, "state": "open",
                "openedBy": actor.member, "createdAt": Datetime::now().to_string(),
            });
            let fields = record
                .as_object_mut()
                .ok_or_else(|| internal("scene record must be an object"))?;
            if let Some(location) = location {
                fields.insert("location".into(), location.into());
            }
            if let Some(arc) = arc {
                fields.insert("arc".into(), arc.into());
            }
            if let Some(days) = turn_days {
                fields.insert("turnDays".into(), days.into());
            }
            let (cast, _) = set_cast(&mut record, cast)?;
            set_characters(&mut record, &cast, characters)?;
            if let Some(choices) = member_characters {
                set_member_characters(txn, actor, &cast, &choices, &mut record).await?;
            }
            let command = Command::OpenScene {
                scene: SceneId::new(&scene),
                cast,
            };
            (scene, record, command, SceneWrite::Create)
        }
        Change::Cast {
            scene,
            cast,
            characters,
            move_to,
            swap,
        } => {
            let mut record = existing(txn, world, &scene, swap).await?;
            require_open(&record)?;
            let (cast, players_changed) = set_cast(&mut record, cast)?;
            // The editor sends [] even for older scenes with no roles field.
            // Preserve that absence on a move: it is not a recast.
            let characters =
                characters.filter(|roles| move_to.is_none() || !roles.is_empty() || record.get("characters").is_some());
            let roles_changed = set_characters(&mut record, &cast, characters)?;
            let mut write = SceneWrite::Replace(swap);
            if let Some(placement) = move_to {
                move_scene(txn, world, &mut record, placement).await?;
                if !players_changed && !roles_changed {
                    write = SceneWrite::MoveOnly(swap);
                }
            }
            let command = Command::SetSceneCast {
                scene: SceneId::new(&scene),
                cast,
            };
            (scene, record, command, write)
        }
        Change::Close { scene, swap } => {
            let mut record = existing(txn, world, &scene, swap).await?;
            require_open(&record)?;
            record
                .as_object_mut()
                .ok_or_else(|| internal("scene record must be an object"))?
                .insert("state".into(), "closed".into());
            let command = Command::CloseScene {
                scene: SceneId::new(&scene),
            };
            (scene, record, command, SceneWrite::Replace(swap))
        }
    })
}

async fn write_public(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: &str,
    record: Bytes,
    change: SceneWrite,
) -> Result<(String, String), XrpcError> {
    let collection = repo::Nsid::new(SCENE).map_err(repo_error)?;
    let write = match change {
        SceneWrite::Replace(swap) | SceneWrite::MoveOnly(swap) => Write::Update {
            collection,
            rkey: scene.into(),
            record,
            swap: Some(swap),
        },
        SceneWrite::Create => Write::Create {
            collection,
            rkey: scene.into(),
            record,
        },
    };
    let committed = repo::commit(txn, world, vec![write], None).await.map_err(repo_error)?;
    let (uri, cid) = committed
        .results
        .into_iter()
        .next()
        .ok_or_else(|| internal("missing scene result"))?;
    Ok((uri, cid.ok_or_else(|| internal("scene write has no CID"))?.to_string()))
}

async fn can_join_cast(
    txn: &Txn<'_>,
    world: &Did,
    space: &atproto_space::SpaceUri,
    player: &Did,
) -> Result<bool, SpaceError> {
    Ok(crate::reader_access::eligible_reader(txn, world, player).await?
        && crate::member_overview::reader_roles(txn, world, player.as_str())
            .await?
            .is_some()
        && spaces::access::granted_access_txn(txn, space, player.as_str())
            .await?
            .read)
}

async fn check_opening_cast(
    txn: &Txn<'_>,
    actor: &Actor,
    space: &atproto_space::SpaceUri,
    cast: &BTreeSet<Did>,
) -> Result<(), SpaceError> {
    // Legacy openers can start free scenes without roster access. They still
    // need the member role and the scene's own read grant.
    if !crate::reader_access::eligible_reader(txn, &actor.world, &actor.member).await? {
        return Err(SpaceError::NotAuthorized);
    }
    actor.require_role(txn, spaces::WORLD_MEMBER_ROLE).await?;
    actor.check_space_read(txn, space).await?;
    for player in cast {
        if player != &actor.member && !can_join_cast(txn, &actor.world, space, player).await? {
            return Err(SpaceError::Conflict);
        }
    }
    Ok(())
}

async fn write_members(
    txn: &mut Txn<'_>,
    request: &MutationRequest,
    change: Change,
    directory_label: Option<String>,
) -> Result<MembersChanged, XrpcError> {
    let actor = &request.actor;
    let world = &actor.world;
    let (scene, record, command, _) = prepare(change, actor, txn).await?;
    let Command::OpenScene { cast, .. } = &command else {
        return Err(XrpcError::Internal);
    };
    if txn
        .get(&keys::repo_record(world, SCENE, &scene))
        .await
        .map_err(internal)?
        .is_some()
    {
        return Err(internal("members scene key already exists in the public repo"));
    }
    let tid = scene.parse().map_err(internal)?;
    let info = spaces::create_members_scene(txn, world, &tid, directory_label)
        .await
        .map_err(space_error)?;
    check_opening_cast(txn, actor, &info.space, cast)
        .await
        .map_err(cast_error)?;
    let encoded = request.apply(txn, &record, command).await?;
    let committed = spaces::write_as_world(
        txn,
        &info.space,
        vec![SpaceWrite {
            action: OpAction::Create,
            collection: SCENE.into(),
            rkey: scene.clone(),
            value: Some(encoded.into()),
            swap: None,
        }],
    )
    .await
    .map_err(space_error)?;
    let result = committed
        .results
        .into_iter()
        .next()
        .ok_or_else(|| internal("missing scene result"))?;
    Ok(MembersChanged {
        scene,
        space: info.space,
        generation: info.generation,
        uri: result.uri,
        cid: result.cid.ok_or_else(|| internal("scene write has no CID"))?,
    })
}

fn scene_write_forbidden() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "Forbidden",
        message: "the World does not allow this kind of scene write".into(),
    }
}

impl MutationRequest {
    async fn authorize(&self, txn: &mut Txn<'_>) -> Result<crate::world::SceneReadPolicy, XrpcError> {
        let grants = SceneGrants::current(txn, &self.actor).await.map_err(space_error)?;
        if !grants.allows(self.method).map_err(space_error)? {
            return Err(space_error(SpaceError::NotAuthorized));
        }
        self.actor.consume(txn).await.map_err(space_error)?;
        let world = &self.actor.world;
        if txn.world(world).is_none() {
            return Err(internal("hosted World has no rules state"));
        }
        crate::world::scene_read_policy(txn, world).await.map_err(space_error)
    }

    fn receipt_key(&self) -> Vec<u8> {
        keys::scene_operation(&self.actor.world, &self.actor.member, &self.op)
    }

    async fn replay_or_require_writable<T: DeserializeOwned>(
        &self,
        txn: &Txn<'_>,
        key: &[u8],
    ) -> Result<Option<T>, XrpcError> {
        let Some(raw) = txn.get(key).await.map_err(internal)? else {
            if crate::world::archived(txn, &self.actor.world).await.map_err(internal)? {
                return Err(scene_write_forbidden());
            }
            return Ok(None);
        };
        // Older private openings stored a JSON object just like public ones.
        let raw = if self.method == OPEN_MEMBERS && !raw.starts_with(b"{") {
            Bytes::from(txn.open_application(key, &raw).map_err(internal)?)
        } else {
            raw
        };
        let receipt: Receipt<String, Value, Value> = serde_json::from_slice(&raw).map_err(|_| XrpcError::Internal)?;
        if receipt.method != self.method || receipt.request != self.request {
            return Err(invalid("operation ID was already used for a different request"));
        }
        serde_json::from_value(receipt.result)
            .map(Some)
            .map_err(|_| XrpcError::Internal)
    }

    async fn apply(&self, txn: &mut Txn<'_>, record: &Value, command: Command) -> Result<Bytes, XrpcError> {
        let encoded = repo::record_from_json(record).map_err(repo_error)?;
        let operation = OperationId::new(format!("scene/{}/{}", self.actor.member, self.op));
        match txn
            .command(self.actor.world.clone(), operation, command)
            .await
            .map_err(internal)?
        {
            Ok(Outcome::AuthorityChanged { .. }) => Ok(encoded),
            Err(Rejected::UnknownWorld(_)) | Ok(Outcome::Refused(_)) => Err(XrpcError::NotFound),
            Err(Rejected::SceneWritesClosing(_)) => Err(scene_write_forbidden()),
            other => Err(internal(format!("unexpected rules outcome: {other:?}"))),
        }
    }

    async fn finish<T: Serialize + Sync>(
        self,
        txn: &mut Txn<'_>,
        key: Vec<u8>,
        uri: &str,
        result: &T,
    ) -> Result<(), XrpcError> {
        self.actor.audit(txn, self.method, uri).await.map_err(space_error)?;
        let receipt = Receipt {
            method: self.method,
            request: self.request,
            result,
        };
        let raw = serde_json::to_vec(&receipt).map_err(internal)?;
        let value = if self.method == OPEN_MEMBERS {
            txn.seal_application(&key, &raw).map_err(internal)?
        } else {
            raw
        };
        txn.put(key, value.into());
        Ok(())
    }
}

impl Op for Checked<Mutate> {
    type Output = Changed;
    type Error = Interrupt<Mutate>;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Changed, Self::Error> {
        let Mutate { request, change } = &self.task;
        let mode = request.authorize(txn).await?;
        if !matches!(mode, Public | Closing(_)) {
            return Err(scene_write_forbidden().into());
        }
        let receipt_key = request.receipt_key();
        if let Some(result) = request.replay_or_require_writable(txn, &receipt_key).await? {
            request.actor.check_fresh(txn).await.map_err(space_error)?;
            return Ok(result);
        }
        let world = &request.actor.world;
        if matches!(mode, Closing(_)) {
            return Err(scene_write_forbidden().into());
        }
        let cards = match change {
            Change::Open {
                characters: Some(roles),
                ..
            } => character_review::public_assignments(txn, world, roles, None).await,
            Change::Cast {
                scene,
                characters: Some(roles),
                swap,
                ..
            } => {
                let old = existing(txn, world, scene, *swap).await?;
                require_open(&old)?;
                character_review::public_assignments(txn, world, roles, Some(&old)).await
            }
            _ => Ok(Vec::new()),
        }
        .map_err(character_review::error)?;
        let Mutate { request, change } = self.confirm(cards)?;
        let world = &request.actor.world;
        let (scene, record, command, write) = prepare(change, &request.actor, txn).await?;
        let encoded = request.apply(txn, &record, command).await?;
        let (uri, cid) = write_public(txn, world, &scene, encoded, write).await?;
        match write {
            SceneWrite::MoveOnly(previous) => crate::scene_tools::scene_moved(txn, world, &scene, previous, &cid).await,
            SceneWrite::Create | SceneWrite::Replace(_) => crate::scene_tools::scene_changed(txn, world, &scene).await,
        }
        .map_err(space_error)?;
        if record.get("turnDays").is_some() {
            crate::turns::changed(txn, world, &scene, &cid, &record).await?;
        }
        request.actor.check_fresh(txn).await.map_err(space_error)?;
        let result = Changed { scene, uri, cid };
        request.finish(txn, receipt_key, &result.uri, &result).await?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn player(index: u8) -> Did {
        Did::new(format!("did:web:player{index:03}.test"))
    }

    proptest! {
        /// Sorting an entire replacement by DID can move the opener or a returning
        /// player behind new arrivals, even though the admission set is correct.
        #[test]
        fn edits_keep_returning_players_ahead_of_new_arrivals(
            mut original in prop::collection::btree_set(0_u8..32, 0..24),
            mut replacement in prop::collection::btree_set(0_u8..32, 0..24),
            reverse in any::<bool>(),
        ) {
            original.insert(16);
            let previous: Vec<_> = original.iter().rev().copied().map(player).collect();
            let mut record = json!({"openedBy": player(16), "turnDays": 3, "cast": previous});
            let mut input: Vec<_> = replacement.iter().copied().map(player).collect();
            if reverse {
                input.reverse();
            }
            let (rules, _) = set_cast(&mut record, input).unwrap();

            replacement.insert(16);
            let retained = original.iter().rev().filter(|&id| replacement.contains(id));
            let expected: Vec<_> = retained.chain(replacement.difference(&original)).copied().map(player).collect();
            prop_assert_eq!(&record["cast"], &json!(expected));
            prop_assert_eq!(rules, replacement.into_iter().map(player).collect::<BTreeSet<_>>());
        }
    }

    /// Checking only the submitted count can sign a 101st player or give one
    /// person two places. Free scenes still accept repeated names as one player.
    #[test]
    fn the_opener_counts_once_toward_the_cast_limit() {
        let mut ordered = json!({"openedBy": player(0), "turnDays": 14});
        assert!(set_cast(&mut ordered, (1..=100).map(player).collect()).is_err());
        assert!(set_cast(&mut ordered, vec![player(0), player(0)]).is_err());
        assert_eq!(
            set_cast(&mut ordered, (0..100).map(player).collect()).unwrap().0.len(),
            100
        );

        let mut free = json!({"openedBy": player(2)});
        set_cast(&mut free, vec![player(3), player(1), player(1)]).unwrap();
        assert_eq!(free["cast"], json!([player(1), player(2), player(3)]));
    }
}
