//! Publish a post first, then durably retry admission of that exact version.

use std::sync::Arc;
use std::time::Duration;

use atproto_dasl::Cid;
use atproto_identity::resolve::{InputType, parse_input};
use atproto_record::datetime::Datetime;
use atproto_record::tid::Tid;
use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use motet_lexicons::at_motet_pilot_dicedefs::Request as RollRequest;
use motet_lexicons::com_atproto_repo_strongref::StrongRef;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::api::State;
use crate::auth::{
    self,
    pds::PdsError,
    store::{SessionRef, StoreError},
};
use crate::outbox::{self, DispatchPermission, EnqueuePost, Job};
use crate::writes::client::{Client, ClientError, PublicPosting};

const POST: &str = "at.motet.pilot.post";
const SUBMIT: &str = "at.motet.pilot.play.submitAdmission";
const WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(200);

/// The authenticated browser procedure for publishing and admitting a post.
pub const CREATE_POST: Method = Method {
    nsid: "at.motet.pilot.createPost",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    // JSON escapes can take six bytes per source character.
    max_body: 512 * 1024,
};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", try_from = "String")]
pub(super) enum Register {
    InCharacter,
    OutOfCharacter,
}

// Serde's enum decoder also accepts objects such as {"in-character":null}.
impl TryFrom<String> for Register {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        match raw.as_str() {
            "in-character" => Ok(Self::InCharacter),
            "out-of-character" => Ok(Self::OutOfCharacter),
            _ => Err("invalid register"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePost {
    author: Option<String>,
    character: Option<String>,
    op: String,
    world: String,
    scene: String,
    body: String,
    register: Register,
    #[serde(default, deserialize_with = "decode_reply")]
    reply: Option<StrongRef>,
    #[serde(default, deserialize_with = "decode_roll")]
    roll: Option<RollRequest>,
}

pub(crate) fn decode_input<T: serde::de::DeserializeOwned>(
    input: &Input,
    message: &'static str,
) -> Result<T, XrpcError> {
    let invalid = || XrpcError::InvalidRequest(message.into());
    // Serde also accepts positional arrays for structs. Require named fields.
    if !input.params.is_empty() || !input.body.trim_ascii_start().starts_with(b"{") {
        return Err(invalid());
    }
    serde_json::from_slice(&input.body).map_err(|_| invalid())
}

// Only omission means no roll. A null or malformed request must not publish plain prose.
pub(super) fn decode_roll<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<RollRequest>, D::Error> {
    let roll = RollRequest::deserialize(deserializer)?;
    if !roll.is_simple() {
        return Err(serde::de::Error::custom("invalid roll request"));
    }
    Ok(Some(roll))
}

fn decode_reply<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<StrongRef>, D::Error> {
    let reply = StrongRef::deserialize(deserializer)?;
    let target = reply.uri.strip_prefix("at://").and_then(|path| path.split_once('/'));
    let valid_post = target.is_some_and(|(author, path)| {
        auth::valid_player_did(author)
            && path.split_once('/').is_some_and(|(collection, key)| {
                collection == POST && Tid::decode(key).is_ok_and(|tid| tid.encode() == key)
            })
    });
    if !valid_post
        || !reply.extra.is_empty()
        || reply.cid.len() > 128
        || !reply.cid.parse::<Cid>().is_ok_and(|cid| cid.to_string() == reply.cid)
    {
        return Err(serde::de::Error::custom("invalid reply target"));
    }
    Ok(Some(reply))
}

pub(super) fn content(
    world: &str,
    scene: &str,
    body: &str,
    register: Register,
    roll: Option<&RollRequest>,
) -> Map<String, Value> {
    let mut fields = Map::from_iter([
        ("world".into(), json!(world)),
        ("scene".into(), json!(scene)),
        ("body".into(), json!(body)),
        ("register".into(), json!(register)),
    ]);
    if let Some(roll) = roll {
        fields.insert("roll".into(), json!(roll));
    }
    fields
}

#[derive(Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
enum Stage<'a> {
    Publish {
        world: &'a str,
        rkey: &'a str,
    },
    Publishing {
        world: &'a str,
        rkey: &'a str,
        pds: Option<&'a str>,
    },
    ReadBack {
        world: &'a str,
        rkey: &'a str,
        pds: Option<&'a str>,
    },
    Admission {
        world: &'a str,
        uri: &'a str,
        cid: &'a str,
    },
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Admission {
    Pending,
    Admitted { epoch: u32, seq: u64 },
    Refused { reason: String },
}

struct PublicSend<'a> {
    world: &'a str,
    scene: &'a str,
    rkey: &'a str,
    record: &'a Value,
    recovering: bool,
    pds: Option<&'a str>,
}

struct Published<'a> {
    world: &'a str,
    uri: &'a str,
    cid: &'a str,
}

fn upstream_failure() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "The post could not be published to the author's PDS.".into(),
    }
}

fn scene_unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "UpstreamFailure",
        message: "The World host could not confirm public posting for this scene.".into(),
    }
}

fn public_closed() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "PublicPostingClosed",
        message: "Public posting is closed. Retry only with the same operation ID and unchanged post.".into(),
    }
}

fn publication_uncertain() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "The post may have been published; Motet is checking the author's PDS.".into(),
    }
}

fn operation_reused() -> XrpcError {
    XrpcError::InvalidRequest("operation was already used for a different post".into())
}

fn forbidden() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "Forbidden",
        message: "The signed-in author is not authorized to publish.".into(),
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "Result::map_err passes the database error by value"
)]
fn internal(error: sqlx::Error) -> XrpcError {
    tracing::error!(%error, "post outbox database error");
    XrpcError::Internal
}

/// Queues a create-only PDS write and returns its first admission outcome.
///
/// Posts reach their author's PDS in order, even while earlier admissions
/// wait for the tenor. A published post returns its exact URI and CID.
pub async fn create_post(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let (did, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    let request: CreatePost = decode_input(&input, "invalid post request")?;
    if request.author.as_deref().is_some_and(|expected| expected != did) {
        return Err(forbidden());
    }
    if Tid::decode(&request.op).is_err() {
        return Err(XrpcError::InvalidRequest("operation must be a TID".into()));
    }
    match parse_input(&request.world) {
        Ok(InputType::Plc(world) | InputType::Web(world)) if world == request.world => {}
        _ => return Err(XrpcError::InvalidRequest("invalid World DID".into())),
    }
    if !atproto_record::record_key::is_valid_record_key(&request.scene) {
        return Err(XrpcError::InvalidRequest("invalid scene record key".into()));
    }
    if request.body.len() > 65_536 {
        return Err(XrpcError::InvalidRequest("post body is too long".into()));
    }
    if request.body.trim().is_empty() {
        return Err(XrpcError::InvalidRequest("post body cannot be blank".into()));
    }
    let mut identity = content(
        &request.world,
        &request.scene,
        &request.body,
        request.register,
        request.roll.as_ref(),
    );
    if let Some(character) = &request.character {
        if request.register != Register::InCharacter {
            return Err(XrpcError::InvalidRequest(
                "only in-character posts may name a character".into(),
            ));
        }
        identity.insert("character".into(), json!(character));
    }
    if let Some(reply) = &request.reply {
        identity.insert("reply".into(), json!(reply));
    }
    let identity = Value::Object(identity);
    let id = match outbox::existing_post(&state.pool, &did, &request.op, &identity)
        .await
        .map_err(internal)?
    {
        Some((id, true)) => id,
        Some((_, false)) => return Err(operation_reused()),
        None => enqueue_public(&state, &caller, &input.headers, &did, &session, &request, &identity).await?,
    };
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let owner = Uuid::now_v7().to_string();
        if let Some(job) = outbox::claim_post(&state.pool, &owner, Some(id))
            .await
            .map_err(internal)?
        {
            process(&state.pool, &state.auth, &state.client, &job, &owner)
                .await
                .map_err(internal)?;
        }
        let current: (String, Value, Option<Value>) =
            sqlx::query_as("SELECT state, payload, outcome FROM service.outbox WHERE id = $1")
                .bind(id)
                .fetch_one(&state.pool)
                .await
                .map_err(internal)?;
        if let Ok(Stage::Admission { uri, cid, .. }) = Stage::deserialize(&current.1) {
            if current.0 == "failed" {
                let reason = current
                    .2
                    .as_ref()
                    .and_then(|outcome| outcome.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or("Admission failed");
                return Ok(
                    Json(json!({ "uri": uri, "cid": cid, "status": "failed", "reason": reason })).into_response(),
                );
            }
            if current.0 == "done" {
                return Ok(Json(current.2.ok_or(XrpcError::Internal)?).into_response());
            }
            if current.2.is_some() || tokio::time::Instant::now() >= deadline {
                return Ok(Json(json!({ "uri": uri, "cid": cid, "status": "pending" })).into_response());
            }
        } else if let Some(outcome) = current.2 {
            return response(outcome);
        }
        if tokio::time::Instant::now() >= deadline {
            // The request deadline does not tell us whether the PDS saw a create.
            return Err(publication_uncertain());
        }
        tokio::time::sleep(POLL).await;
    }
}

// Only the currently admitted pin counts, even when a newer edit exists at that URI.
async fn reply_available(pool: &PgPool, world: &str, scene: &str, record: &Value) -> sqlx::Result<bool> {
    let Some(reply) = record.get("reply") else {
        return Ok(true);
    };
    let (Some(uri), Some(cid)) = (
        reply.get("uri").and_then(Value::as_str),
        reply.get("cid").and_then(Value::as_str),
    ) else {
        return Ok(false);
    };
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM projection.admitted_posts p \
         JOIN projection.world_dids w ON w.did = p.world_did \
         WHERE p.world_did = $1 AND p.scene = $2 AND p.post_uri = $3 AND p.post_cid = $4 AND NOT p.withheld \
           AND p.record->>'$type' = 'at.motet.pilot.post' \
           AND NOT EXISTS (SELECT 1 FROM service.public_post_cutoff WHERE world = $1 AND reads_restricted))",
    )
    .bind(world)
    .bind(scene)
    .bind(uri)
    .bind(cid)
    .fetch_one(pool)
    .await
}

async fn enqueue_public(
    state: &State,
    caller: &Caller,
    headers: &HeaderMap,
    author: &str,
    session: &SessionRef,
    request: &CreatePost,
    identity: &Value,
) -> Result<Uuid, XrpcError> {
    let character = request
        .character
        .as_deref()
        .map(|uri| {
            if motet_lexicons::character_owner(uri) != Some(author) {
                return Err(XrpcError::InvalidRequest("expected your own character URI".into()));
            }
            uri.rsplit('/').next().ok_or(XrpcError::Internal)
        })
        .transpose()?;
    let proof = state
        .client
        .public_posting(&request.world, &request.scene, author, identity)
        .await;
    if !matches!(proof, Ok(PublicPosting::Open))
        || !reply_available(&state.pool, &request.world, &request.scene, identity)
            .await
            .map_err(internal)?
    {
        // A concurrent request can win insertion while this one checks visibility.
        return match outbox::existing_post(&state.pool, author, &request.op, identity)
            .await
            .map_err(internal)?
        {
            Some((id, true)) => Ok(id),
            Some((_, false)) => Err(operation_reused()),
            None if proof.is_err() => Err(scene_unavailable()),
            None if matches!(proof, Ok(PublicPosting::Archived)) => Err(public_closed()),
            None if matches!(proof, Ok(PublicPosting::InvalidCharacter)) => Err(XrpcError::Protocol {
                status: StatusCode::BAD_REQUEST,
                name: "InvalidCharacter",
                message: "Choose one of your characters in this scene.".into(),
            }),
            None => Err(XrpcError::NotFound),
        };
    }
    // A retry of an existing post must not depend on the character still being available.
    if let Some(key) = character {
        super::characters::read(state.auth.pds(), session, author, key).await?;
    }
    let mut payload = json!({ "stage": "publish", "world": request.world, "rkey": request.op, "record": identity });
    let record = payload
        .get_mut("record")
        .and_then(Value::as_object_mut)
        .ok_or(XrpcError::Internal)?;
    record.insert("$type".into(), json!(POST));
    record.insert("createdAt".into(), json!(Datetime::now().to_string()));
    let tx = state.auth.lock_write_session(caller, headers, *session).await?;
    match outbox::enqueue_public_post(tx, author, &request.op, &payload, identity, session, &request.world)
        .await
        .map_err(internal)?
    {
        EnqueuePost::Ready(id) => Ok(id),
        EnqueuePost::Conflict => Err(operation_reused()),
        EnqueuePost::Closed => Err(public_closed()),
    }
}

fn response(outcome: Value) -> Result<Response, XrpcError> {
    if outcome.get("error").is_some() {
        return Err(match outcome.get("error").and_then(Value::as_str) {
            Some("forbidden") => forbidden(),
            Some("scene_not_public" | "reply_not_found") => XrpcError::NotFound,
            // Only a terminal outbox receipt rules out a send by this operation.
            // A pre-enqueue refusal can race another request for the same key.
            Some("invalid_character") => XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                name: "CharacterNotSent",
                message: "The cast changed before Motet sent this post. This attempt has ended.".into(),
            },
            Some("public_closed") => XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                name: "PublicPostNotSent",
                message: "Posting closed before Motet sent this post. This attempt has ended.".into(),
            },
            Some("scene_unavailable") => XrpcError::Protocol {
                status: StatusCode::SERVICE_UNAVAILABLE,
                name: "PublicPostQueued",
                message: "Your post is queued. Motet will retry automatically. Do not post it again.".into(),
            },
            Some("publication_uncertain") => publication_uncertain(),
            Some("conflict") => XrpcError::InvalidRequest("post record key is already in use".into()),
            _ => upstream_failure(),
        });
    }
    Ok(Json(outcome).into_response())
}

/// One fenced attempt. A create-only key and read-back recover uncertain PDS
/// writes; tenor submissions reuse the same durable operation and strong ref.
pub(crate) async fn process(
    pool: &PgPool,
    auth: &auth::Server,
    client: &Client,
    job: &Job,
    owner: &str,
) -> sqlx::Result<()> {
    let session = job.session_id.as_deref().and_then(SessionRef::from_db);
    let Ok(stage) = Stage::deserialize(&job.payload) else {
        outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
        return Ok(());
    };
    let world = match stage {
        Stage::Publish { world, .. }
        | Stage::Publishing { world, .. }
        | Stage::ReadBack { world, .. }
        | Stage::Admission { world, .. } => world,
    };
    if outbox::cutoff::is_closed(pool, world).await? {
        return reconcile_closed(pool, auth, job, owner, session.as_ref(), stage).await;
    }
    let Some(session) = session else {
        outbox::pause(pool, job, owner, &json!({"error": "forbidden"})).await?;
        return Ok(());
    };
    let (recovering, pds) = match stage {
        Stage::Publishing { pds, .. } | Stage::ReadBack { pds, .. } => (true, pds),
        _ => (false, None),
    };
    match stage {
        Stage::Publish { world, rkey }
        | Stage::Publishing { world, rkey, .. }
        | Stage::ReadBack { world, rkey, .. } => {
            let Some(record) = job.payload.get("record") else {
                outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
                return Ok(());
            };
            let scene = record
                .get("scene")
                .and_then(Value::as_str)
                .filter(|value| atproto_record::record_key::is_valid_record_key(value));
            let Some(scene) = scene.filter(|_| record.get("world").and_then(Value::as_str) == Some(world)) else {
                outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
                return Ok(());
            };
            let existing = if recovering {
                match read_back(auth, &session, &job.account, rkey, pds).await {
                    Ok(None) if matches!(stage, Stage::ReadBack { .. }) => return uncertain(pool, job, owner).await,
                    Ok(value) => value,
                    Err(
                        PdsError::Session
                        | PdsError::Refresh
                        | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
                    ) => {
                        outbox::pause(pool, job, owner, &json!({"error": "forbidden"})).await?;
                        return Ok(());
                    }
                    Err(_) => return uncertain(pool, job, owner).await,
                }
            } else {
                None
            };
            let published = if let Some(value) = existing {
                Some((value, true))
            } else {
                let send = PublicSend {
                    world,
                    scene,
                    rkey,
                    record,
                    recovering,
                    pds,
                };
                send_public_record(pool, auth, client, job, owner, &session, send).await?
            };
            let Some((value, read_back)) = published else {
                return Ok(());
            };
            let expected = format!("at://{}/{POST}/{rkey}", job.account);
            let cid = match published_cid(&value, &expected, record, read_back) {
                Ok(cid) => cid,
                Err(error) => {
                    outbox::finish(pool, job, owner, true, &json!({"error": error})).await?;
                    return Ok(());
                }
            };
            let admission = json!({ "stage": "admission", "world": world, "uri": expected, "cid": cid });
            if !outbox::advance(pool, job, owner, &admission).await? {
                return Ok(());
            }
            let post = Published {
                world,
                uri: &expected,
                cid,
            };
            submit(pool, auth, client, job, owner, &session, post).await
        }
        Stage::Admission { world, uri, cid } => {
            submit(pool, auth, client, job, owner, &session, Published { world, uri, cid }).await
        }
    }
}

async fn read_back(
    auth: &auth::Server,
    session: &SessionRef,
    author: &str,
    rkey: &str,
    pds: Option<&str>,
) -> Result<Option<Value>, PdsError> {
    match pds {
        Some(pds) => auth.pds().get_pinned_public_post(session, author, pds, rkey).await,
        None => auth.pds().get_record_by_ref(session, POST, rkey).await,
    }
}

fn published_cid<'a>(value: &'a Value, uri: &str, record: &Value, read_back: bool) -> Result<&'a str, &'static str> {
    if value.get("uri").and_then(Value::as_str) != Some(uri) {
        return Err("upstream");
    }
    if read_back && value.get("value") != Some(record) {
        return Err("conflict");
    }
    let cid = value.get("cid").and_then(Value::as_str).ok_or("upstream")?;
    if cid.parse().ok() != Some(atproto_dasl::compute_cid_from_json(record).map_err(|_| "upstream")?) {
        return Err("upstream");
    }
    Ok(cid)
}

async fn uncertain(pool: &PgPool, job: &Job, owner: &str) -> sqlx::Result<()> {
    outbox::reschedule(pool, job, owner, &json!({"error": "publication_uncertain"})).await?;
    Ok(())
}

async fn cancel_unsent(pool: &PgPool, job: &Job, owner: &str) -> sqlx::Result<()> {
    outbox::finish(pool, job, owner, true, &json!({"error": "public_closed"})).await?;
    Ok(())
}

async fn published_at_cutoff(pool: &PgPool, job: &Job, owner: &str) -> sqlx::Result<()> {
    // There may be an unobserved, pre-cut tenor decision. Do not retry the
    // admission or claim that its absence from this outbox proves refusal.
    let outcome =
        json!({"error": "Published to the public PDS; admission was not confirmed before public posting closed."});
    outbox::finish(pool, job, owner, true, &outcome).await?;
    Ok(())
}

async fn reconcile_closed(
    pool: &PgPool,
    auth: &auth::Server,
    job: &Job,
    owner: &str,
    session: Option<&SessionRef>,
    stage: Stage<'_>,
) -> sqlx::Result<()> {
    let (world, rkey, pds) = match stage {
        Stage::Publish { .. } => return cancel_unsent(pool, job, owner).await,
        Stage::Admission { .. } => return published_at_cutoff(pool, job, owner).await,
        Stage::Publishing { world, rkey, pds } | Stage::ReadBack { world, rkey, pds } => (world, rkey, pds),
    };
    let (Some(session), Some(pds), Some(record)) = (session, pds, job.payload.get("record")) else {
        // Missing original origin in a legacy job does not establish absence.
        return uncertain(pool, job, owner).await;
    };
    let Ok(Some(value)) = auth
        .pds()
        .get_pinned_public_post(session, &job.account, pds, rkey)
        .await
    else {
        return uncertain(pool, job, owner).await;
    };
    let uri = format!("at://{}/{POST}/{rkey}", job.account);
    let Ok(cid) = published_cid(&value, &uri, record, true) else {
        return uncertain(pool, job, owner).await;
    };
    let published = json!({"stage":"admission", "world":world, "uri":uri, "cid":cid});
    if outbox::advance(pool, job, owner, &published).await? {
        published_at_cutoff(pool, job, owner).await?;
    }
    Ok(())
}

async fn grant_failure(
    pool: &PgPool,
    job: &Job,
    owner: &str,
    send: &PublicSend<'_>,
    error: &PdsError,
) -> sqlx::Result<()> {
    match error {
        PdsError::Store(StoreError::Busy) if !send.recovering => {
            outbox::retry_publication(pool, job, owner).await?;
        }
        PdsError::Session | PdsError::Refresh => {
            outbox::pause(pool, job, owner, &json!({"error":"forbidden"})).await?;
        }
        _ => uncertain(pool, job, owner).await?,
    }
    Ok(())
}

async fn send_public_record(
    pool: &PgPool,
    auth: &auth::Server,
    client: &Client,
    job: &Job,
    owner: &str,
    session: &SessionRef,
    send: PublicSend<'_>,
) -> sqlx::Result<Option<(Value, bool)>> {
    let prepared = match auth
        .pds()
        .prepare_public_post(session, &job.account, send.rkey, send.record)
        .await
    {
        Ok(prepared) => prepared,
        Err(error) => {
            grant_failure(pool, job, owner, &send, &error).await?;
            return Ok(None);
        }
    };
    let origin = prepared.pds();
    if send.pds.is_some_and(|pds| pds != origin) {
        uncertain(pool, job, owner).await?;
        return Ok(None);
    }
    // The World can archive while we refresh. No remote check can recall
    // a create already in flight; admission still checks the World writer.
    if !confirm_posting(pool, client, job, owner, &send).await? {
        return Ok(None);
    }
    // Do not dispatch a prepared grant revoked during the host checks.
    let session_error = match auth.pds().live_session_did(session).await {
        Ok(did) if did == job.account => None,
        Ok(_) => Some(PdsError::Session),
        Err(error) => Some(error),
    };
    if let Some(error) = session_error {
        grant_failure(pool, job, owner, &send, &error).await?;
        return Ok(None);
    }
    // An admission can disappear while the post waits in the queue or refreshes its grant.
    if !reply_available(pool, send.world, send.scene, send.record).await? {
        if send.recovering {
            uncertain(pool, job, owner).await?;
        } else {
            outbox::finish(pool, job, owner, true, &json!({"error": "reply_not_found"})).await?;
        }
        return Ok(None);
    }
    match outbox::mark_publishing(pool, job, owner, send.world, origin).await? {
        DispatchPermission::Open(()) => {}
        DispatchPermission::Closed if send.recovering => {
            uncertain(pool, job, owner).await?;
            return Ok(None);
        }
        DispatchPermission::Closed => {
            cancel_unsent(pool, job, owner).await?;
            return Ok(None);
        }
        DispatchPermission::Stale => return Ok(None),
    }
    let origin = origin.to_owned();
    let permit = match outbox::dispatch_permission(pool, job, owner, send.world, "publishing").await? {
        DispatchPermission::Open(permit) => permit,
        DispatchPermission::Closed => {
            // The durable attempt marker preceded the permit but no request
            // started under it. A previous attempt can still have committed.
            if send.recovering {
                uncertain(pool, job, owner).await?;
            } else {
                cancel_unsent(pool, job, owner).await?;
            }
            return Ok(None);
        }
        DispatchPermission::Stale => return Ok(None),
    };
    let written = auth.pds().dispatch_public_post(prepared).await;
    permit.rollback().await?;
    match written {
        Ok(value) => Ok(Some((value, false))),
        Err(PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)) => {
            outbox::pause(pool, job, owner, &json!({"error": "forbidden"})).await?;
            Ok(None)
        }
        Err(_) => {
            if let Ok(Some(value)) = auth
                .pds()
                .get_pinned_public_post(session, &job.account, &origin, send.rkey)
                .await
            {
                Ok(Some((value, true)))
            } else {
                uncertain(pool, job, owner).await?;
                Ok(None)
            }
        }
    }
}

async fn confirm_posting(
    pool: &PgPool,
    client: &Client,
    job: &Job,
    owner: &str,
    send: &PublicSend<'_>,
) -> sqlx::Result<bool> {
    match client
        .public_posting(send.world, send.scene, &job.account, send.record)
        .await
    {
        Ok(PublicPosting::Open) => return Ok(true),
        // The original create may still land, but a cast change ends permission
        // to send it again. Keep checking its key without blocking later posts.
        Ok(PublicPosting::InvalidCharacter) if send.recovering => {
            outbox::read_back_only(pool, job, owner, &json!({"error": "publication_uncertain"})).await?;
        }
        // A prior create may still land. Unlike a permanent cutoff, archive
        // can end, so the retry keeps its place in the author's queue.
        _ if send.recovering => uncertain(pool, job, owner).await?,
        Ok(PublicPosting::Archived) => cancel_unsent(pool, job, owner).await?,
        Ok(PublicPosting::InvalidCharacter) => {
            outbox::finish(pool, job, owner, true, &json!({"error": "invalid_character"})).await?;
        }
        Ok(PublicPosting::SceneMissing) => {
            outbox::finish(pool, job, owner, true, &json!({"error": "scene_not_public"})).await?;
        }
        Err(_) => {
            outbox::reschedule(pool, job, owner, &json!({"error": "scene_unavailable"})).await?;
        }
    }
    Ok(false)
}

async fn submit(
    pool: &PgPool,
    auth: &auth::Server,
    client: &Client,
    job: &Job,
    owner: &str,
    session: &SessionRef,
    post: Published<'_>,
) -> sqlx::Result<()> {
    let Published { world, uri, cid } = post;
    let pending = json!({"uri": uri, "cid": cid, "status": "pending"});
    if !outbox::may_submit(pool, job, owner).await? {
        outbox::reschedule(pool, job, owner, &pending).await?;
        return Ok(());
    }
    let target = match client.world_target(world).await {
        Ok(target) => target,
        Err(ClientError::InvalidRequest(_)) => {
            outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
            return Ok(());
        }
        Err(_) => {
            outbox::retry_admission(pool, job, owner, &pending, "World tenor could not be resolved").await?;
            return Ok(());
        }
    };
    let token = match auth
        .pds()
        .service_token_by_ref(session, target.audience(), SUBMIT)
        .await
    {
        Ok(token) => token,
        Err(
            PdsError::Session | PdsError::Refresh | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
        ) => {
            let blocked = json!({"uri": uri, "cid": cid, "status": "pending", "error": "forbidden"});
            outbox::pause(pool, job, owner, &blocked).await?;
            return Ok(());
        }
        Err(_) => {
            outbox::retry_admission(pool, job, owner, &pending, "PDS service token could not be obtained").await?;
            return Ok(());
        }
    };
    let request = json!({"op": job.op_id, "world": world, "post": {"uri": uri, "cid": cid}});
    let permit = match outbox::dispatch_permission(pool, job, owner, world, "admission").await? {
        DispatchPermission::Open(permit) => permit,
        DispatchPermission::Closed => return published_at_cutoff(pool, job, owner).await,
        DispatchPermission::Stale => return Ok(()),
    };
    let answer = client.post(&target, &token, SUBMIT, &request).await;
    permit.rollback().await?;
    record_admission_result(pool, job, owner, post, &pending, answer).await
}

async fn record_admission_result(
    pool: &PgPool,
    job: &Job,
    owner: &str,
    post: Published<'_>,
    pending: &Value,
    answer: Result<Value, ClientError>,
) -> sqlx::Result<()> {
    let Published { uri, cid, .. } = post;
    let answer = match answer {
        Ok(value) => serde_json::from_value::<Admission>(value).ok(),
        Err(ClientError::Forbidden) => {
            let refused = json!({"uri": uri, "cid": cid, "status": "refused", "reason": "Forbidden"});
            outbox::finish(pool, job, owner, false, &refused).await?;
            return Ok(());
        }
        Err(ClientError::Unauthorized) => {
            outbox::retry_admission(pool, job, owner, pending, "Tenor repeatedly rejected the service token").await?;
            return Ok(());
        }
        Err(
            ClientError::InvalidRequest(_)
            | ClientError::InvalidSwap
            | ClientError::SceneClosed
            | ClientError::Conflict,
        ) => {
            outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
            return Ok(());
        }
        Err(ClientError::NotFound | ClientError::TableNotSupported | ClientError::Upstream) => {
            outbox::retry_admission(
                pool,
                job,
                owner,
                pending,
                "Tenor admission service remained unavailable",
            )
            .await?;
            return Ok(());
        }
    };
    let outcome = match answer {
        Some(Admission::Admitted { epoch, seq }) => {
            json!({ "uri": uri, "cid": cid, "status": "admitted", "epoch": epoch, "seq": seq })
        }
        Some(Admission::Refused { reason }) if !reason.is_empty() => {
            json!({ "uri": uri, "cid": cid, "status": "refused", "reason": reason })
        }
        _ => {
            outbox::retry_admission(
                pool,
                job,
                owner,
                pending,
                "Tenor admission did not reach a final outcome",
            )
            .await?;
            return Ok(());
        }
    };
    outbox::finish(pool, job, owner, false, &outcome).await?;
    Ok(())
}
