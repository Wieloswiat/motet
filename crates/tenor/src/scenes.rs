//! Scene records share a shard transaction with their rules and attribution.

use std::collections::BTreeSet;
use std::fmt::Display;

use atproto_dasl::{BlockStorage, Cid};
use atproto_record::{datetime::Datetime, tid::Tid};
use atproto_space::space_repo::OpAction;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use motet_lexicons::at_motet_pilot_worlddefs::Place;
use motet_rules::world::{Command, Outcome};
use motet_rules::{Did, OperationId, SceneId};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::authorization::Actor;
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
const CONTROLS: &str = "at.motet.pilot.play.getSceneControls";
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
pub(crate) fn register<S: Clone + Send + Sync + 'static>(mut service: Service<S>, shard: &Handle) -> Service<S> {
    for method in METHODS {
        let shard = shard.clone();
        let nsid = method.nsid;
        service = service.method(method, move |_, caller, input| {
            dispatch(shard.clone(), nsid, caller, input)
        });
    }
    service
}

#[must_use]
pub(crate) fn register_members<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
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
            let input = serde_json::from_slice(&input.body).map_err(|_| invalid("invalid members scene request"))?;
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
struct MembersOpenInput {
    #[serde(flatten)]
    scene: OpenInput,
    // Keep requests without a label identical to pre-label operation receipts.
    #[serde(rename = "directoryLabel", skip_serializing_if = "Option::is_none")]
    directory_label: Option<String>,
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
        Self::from_request(caller, MembersOpenInput { scene, directory_label })
    }

    fn from_request(caller: Caller, input: MembersOpenInput) -> Result<Self, XrpcError> {
        if !matches!(&caller, Caller::Service { lxm, .. } if lxm == OPEN_MEMBERS) {
            return Err(XrpcError::AuthRequired);
        }
        if input
            .directory_label
            .as_deref()
            .is_some_and(|label| !motet_lexicons::valid_directory_label(label))
        {
            return Err(invalid("invalid members scene directory label"));
        }
        let request = serde_json::to_value(&input).map_err(internal)?;
        let (world, op, change) = parse_open(input.scene)?;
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
        let receipt_key = request.receipt_key();
        if let Some(result) = request.replay(txn, &receipt_key).await? {
            return Ok(result);
        }
        let (scene, encoded, _) = request.prepare(change, txn).await?;
        let result = write_members(txn, &request.actor.world, scene, encoded, directory_label).await?;
        request.finish(txn, receipt_key, &result.uri, &result).await?;
        Ok(result)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CastInput {
    op: String,
    world: String,
    scene: String,
    cast: Vec<String>,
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
        cast: BTreeSet<Did>,
    },
    Cast {
        scene: String,
        cast: BTreeSet<Did>,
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

fn cast(values: Vec<String>) -> Result<BTreeSet<Did>, XrpcError> {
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

fn parse_open(body: OpenInput) -> Result<(Did, String, Change), XrpcError> {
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
        },
    ))
}

async fn dispatch(shard: Handle, method: &'static str, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    if method == CONTROLS {
        let [(name, target)] = input.params.as_slice() else {
            return Err(invalid("expected exactly one world parameter"));
        };
        if name != "world" {
            return Err(invalid("expected exactly one world parameter"));
        }
        let actor = Actor::from_caller(caller, world(target.clone())?).map_err(space_error)?;
        let controls = shard.run(Controls(actor)).await.map_err(internal)??;
        return Ok(Json(controls).into_response());
    }
    let request: Value = serde_json::from_slice(&input.body).map_err(invalid)?;
    let (world, op, change) = match method {
        OPEN => parse_open(serde_json::from_slice(&input.body).map_err(invalid)?)?,
        SET_CAST => {
            let body: CastInput = serde_json::from_slice(&input.body).map_err(invalid)?;
            key(&body.op)?;
            key(&body.scene)?;
            let swap = body.swap_record.parse().map_err(invalid)?;
            (
                world(body.world)?,
                body.op,
                Change::Cast {
                    scene: body.scene,
                    cast: cast(body.cast)?,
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
    let changed = shard
        .run(Mutate {
            request: MutationRequest {
                actor,
                method,
                op,
                request,
            },
            change,
        })
        .await
        .map_err(internal)??;
    Ok(Json(changed).into_response())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneControls {
    set_cast: bool,
    close: bool,
}

struct Controls(Actor);

impl Op for Controls {
    type Output = SceneControls;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<SceneControls, XrpcError> {
        self.0.check_fresh(txn).await.map_err(space_error)?;
        let policy = self.0.policy(txn).await.map_err(space_error)?;
        let allowed = |method| match policy.rpc(method) {
            Ok(()) => Ok(true),
            Err(SpaceError::NotAuthorized) => Ok(false),
            Err(error) => Err(space_error(error)),
        };
        // These are current grants, not a reservation of authority for a later write.
        Ok(SceneControls {
            set_cast: allowed(SET_CAST)?,
            close: allowed(CLOSE)?,
        })
    }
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

async fn prepare(
    change: Change,
    actor: &Actor,
    txn: &Txn<'_>,
) -> Result<(String, Value, Command, Option<Cid>), XrpcError> {
    let world = &actor.world;
    Ok(match change {
        Change::Open {
            title,
            location,
            arc,
            mut cast,
        } => {
            check_places(txn, world, location.as_deref(), arc.as_deref()).await?;
            cast.insert(actor.member.clone());
            if cast.len() > MAX_CAST {
                return Err(invalid("cast including the opener exceeds 100 members"));
            }
            let scene = Tid::new().to_string();
            let mut record = json!({
                "$type": SCENE, "title": title, "state": "open", "cast": cast,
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
            let command = Command::OpenScene {
                scene: SceneId::new(&scene),
                cast,
            };
            (scene, record, command, None)
        }
        Change::Cast { scene, mut cast, swap } => {
            let mut record = existing(txn, world, &scene, swap).await?;
            require_open(&record)?;
            let opener = record
                .get("openedBy")
                .and_then(Value::as_str)
                .ok_or_else(|| internal("scene has no opener"))?;
            cast.insert(Did::new(opener));
            if cast.len() > MAX_CAST {
                return Err(invalid("cast including the opener exceeds 100 members"));
            }
            record
                .as_object_mut()
                .ok_or_else(|| internal("scene record must be an object"))?
                .insert("cast".into(), json!(cast));
            let command = Command::SetSceneCast {
                scene: SceneId::new(&scene),
                cast,
            };
            (scene, record, command, Some(swap))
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
            (scene, record, command, Some(swap))
        }
    })
}

async fn write_public(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: &str,
    record: Bytes,
    swap: Option<Cid>,
) -> Result<(String, String), XrpcError> {
    let collection = repo::Nsid::new(SCENE).map_err(repo_error)?;
    let write = if let Some(swap) = swap {
        Write::Update {
            collection,
            rkey: scene.into(),
            record,
            swap: Some(swap),
        }
    } else {
        Write::Create {
            collection,
            rkey: scene.into(),
            record,
        }
    };
    let committed = repo::commit(txn, world, vec![write], None).await.map_err(repo_error)?;
    let (uri, cid) = committed
        .results
        .into_iter()
        .next()
        .ok_or_else(|| internal("missing scene result"))?;
    Ok((uri, cid.ok_or_else(|| internal("scene write has no CID"))?.to_string()))
}

async fn write_members(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: String,
    record: Bytes,
    directory_label: Option<String>,
) -> Result<MembersChanged, XrpcError> {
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
    let committed = spaces::write_as_world(
        txn,
        &info.space,
        vec![SpaceWrite {
            action: OpAction::Create,
            collection: SCENE.into(),
            rkey: scene.clone(),
            value: Some(record.into()),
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
        self.actor
            .policy(txn)
            .await
            .map_err(space_error)?
            .rpc(self.method)
            .map_err(space_error)?;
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

    async fn replay<T: DeserializeOwned>(&self, txn: &Txn<'_>, key: &[u8]) -> Result<Option<T>, XrpcError> {
        let Some(raw) = txn.get(key).await.map_err(internal)? else {
            return Ok(None);
        };
        let receipt: Receipt<String, Value, Value> = serde_json::from_slice(&raw).map_err(internal)?;
        if receipt.method != self.method || receipt.request != self.request {
            return Err(invalid("operation ID was already used for a different request"));
        }
        serde_json::from_value(receipt.result).map(Some).map_err(internal)
    }

    async fn prepare(&self, change: Change, txn: &mut Txn<'_>) -> Result<(String, Bytes, Option<Cid>), XrpcError> {
        let (scene, record, command, swap) = prepare(change, &self.actor, txn).await?;
        let encoded = repo::record_from_json(&record).map_err(repo_error)?;
        let operation = OperationId::new(format!("scene/{}/{}", self.actor.member, self.op));
        match txn
            .command(self.actor.world.clone(), operation, command)
            .await
            .map_err(internal)?
        {
            Ok(Outcome::AuthorityChanged { .. }) => Ok((scene, encoded, swap)),
            Err(Rejected::UnknownWorld(_)) | Ok(Outcome::Refused(_)) => Err(XrpcError::NotFound),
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
        txn.put(key, serde_json::to_vec(&receipt).map_err(internal)?.into());
        Ok(())
    }
}

impl Op for Mutate {
    type Output = Changed;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Changed, XrpcError> {
        let Self { request, change } = self;
        let mode = request.authorize(txn).await?;
        if !matches!(mode, Public | Closing(_)) {
            return Err(scene_write_forbidden());
        }
        let receipt_key = request.receipt_key();
        if let Some(result) = request.replay(txn, &receipt_key).await? {
            return Ok(result);
        }
        if matches!(mode, Closing(_)) {
            return Err(scene_write_forbidden());
        }
        let (scene, encoded, swap) = request.prepare(change, txn).await?;
        let (uri, cid) = write_public(txn, &request.actor.world, &scene, encoded, swap).await?;
        let result = Changed { scene, uri, cid };
        request.finish(txn, receipt_key, &result.uri, &result).await?;
        Ok(result)
    }
}
