//! Publish a post first, then durably retry admission of that exact version.

use std::sync::Arc;
use std::time::Duration;

use atproto_dasl::Cid;
use atproto_identity::resolve::{InputType, parse_input};
use atproto_record::datetime::Datetime;
use atproto_record::tid::Tid;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use motet_lexicons::at_motet_pilot_dicedefs::Request as RollRequest;
use motet_lexicons::at_motet_pilot_scenetooldefs::Grant;
use motet_lexicons::com_atproto_repo_strongref::StrongRef;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use uuid::Uuid;

pub(super) mod choices;
mod dispatch;
mod edits;

use choices::{decode_npc, decode_tid};
pub use edits::{EDIT_POST, edit_post};

use crate::api::{State, scene_response};
use crate::auth::{self, pds::PdsError, store::SessionRef};
use crate::outbox::{self, DispatchPermission, EnqueuePost, Enqueued, Job};
use crate::post_images::{Uploads, decode_uploads};
use crate::writes::client::{Client, ClientError, PublicPosting, Speaker};
use crate::writes::world::scene_tools;

const POST: &str = "at.motet.pilot.post";
const SUBMIT: &str = "at.motet.pilot.play.submitAdmission";
const WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(200);

/// The authenticated browser procedure for publishing and admitting a post.
pub const CREATE_POST: Method = Method {
    nsid: "at.motet.pilot.createPost",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    // Escaped prose plus four bounded JPEGs in base64.
    max_body: 2 * 1024 * 1024,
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
    #[serde(default, deserialize_with = "decode_npc")]
    npc: Option<Box<Grant>>,
    #[serde(default, rename = "rollPrompt", deserialize_with = "decode_tid")]
    roll_prompt: Option<String>,
    #[serde(default, deserialize_with = "super::mentions::decode")]
    mentions: Option<Vec<String>>,
    #[serde(default, deserialize_with = "decode_uploads")]
    images: Option<Uploads>,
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
    npc: Option<&Grant>,
    roll_prompt: Option<&str>,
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
    if let Some(grant) = npc {
        fields.insert("npc".into(), json!(grant));
    }
    if let Some(prompt) = roll_prompt {
        fields.insert("rollPrompt".into(), json!(prompt));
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
    Admission(#[serde(borrow)] Published<'a>),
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

#[derive(Deserialize)]
struct Published<'a> {
    world: &'a str,
    uri: &'a str,
    cid: &'a str,
    tools_scene: Option<&'a str>,
}

impl Published<'_> {
    fn payload(&self, job: &Job) -> Value {
        let mut data = Map::from_iter([
            ("stage".into(), json!("admission")),
            ("world".into(), json!(self.world)),
            ("uri".into(), json!(self.uri)),
            ("cid".into(), json!(self.cid)),
        ]);
        if let Some(scene) = self.tools_scene {
            data.insert("tools_scene".into(), json!(scene));
        }
        if let Some(edit) = job.payload.get("edit") {
            data.insert("edit".into(), edit.clone());
        }
        Value::Object(data)
    }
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

fn validate(op: &str, did: &str, scene: &str, body: &str) -> Result<(), XrpcError> {
    if Tid::decode(op).is_err() {
        return Err(XrpcError::InvalidRequest("operation must be a TID".into()));
    }
    match parse_input(did) {
        Ok(InputType::Plc(world) | InputType::Web(world)) if world == did => {}
        _ => return Err(XrpcError::InvalidRequest("invalid World DID".into())),
    }
    if !atproto_record::record_key::is_valid_record_key(scene) {
        return Err(XrpcError::InvalidRequest("invalid scene record key".into()));
    }
    if body.len() > 65_536 {
        return Err(XrpcError::InvalidRequest("post body is too long".into()));
    }
    if body.trim().is_empty() {
        return Err(XrpcError::InvalidRequest("post body cannot be blank".into()));
    }
    Ok(())
}

/// Queues a create-only PDS write and returns its first admission outcome.
///
/// Posts reach their author's PDS in order, even while earlier admissions
/// wait for the tenor. A published post returns its exact URI and CID.
pub async fn create_post(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let (did, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    let request: CreatePost = decode_input(&input, "invalid post request")?;
    if request.author.as_deref().is_some_and(|expected| expected != did)
        || request.npc.as_ref().is_some_and(|grant| grant.controller != did)
    {
        return Err(forbidden());
    }
    choices::validate(
        request.register,
        request.character.as_deref(),
        request.npc.as_deref(),
        request.roll.as_ref(),
        request.roll_prompt.as_deref(),
        false,
    )?;
    let rich = request.images.is_some()
        || request.mentions.is_some()
        || request.npc.is_some()
        || request.roll_prompt.is_some();
    if rich && request.author.as_deref() != Some(super::records::author(&caller, &input)?) {
        return Err(forbidden());
    }
    validate(&request.op, &request.world, &request.scene, &request.body)?;
    let mut identity = content(
        &request.world,
        &request.scene,
        &request.body,
        request.register,
        request.roll.as_ref(),
        request.npc.as_deref(),
        request.roll_prompt.as_deref(),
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
    if let Some(mentions) = &request.mentions {
        identity.insert("mentions".into(), json!(mentions));
    }
    let uploads = if let Some(images) = &request.images {
        let prepared = images.prepare().await?;
        identity.insert("images".into(), prepared.images);
        Some(prepared.uploads)
    } else {
        None
    };
    let identity = Value::Object(identity);
    let intent = Intent {
        caller: &caller,
        headers: &input.headers,
        session,
        author: &did,
        world: &request.world,
        op: &request.op,
        identity: &identity,
    };
    let queued = intent
        .queue(&state, || {
            create_payload(&state, &did, &session, &request, &identity, uploads)
        })
        .await?;
    receipt(&state, queued, &caller, &input.headers, session, &request.world).await
}

async fn receipt(
    state: &State,
    queued: Enqueued,
    caller: &Caller,
    headers: &HeaderMap,
    session: SessionRef,
    world: &str,
) -> Result<Response, XrpcError> {
    let delivery = wait(state, queued.id).await?;
    match check_receipt(state, caller, headers, session, world).await {
        Ok(()) => delivery.response(),
        // Do not turn a lost receipt into permission to start a second post.
        // A lookup of an earlier operation still gets the normal denial.
        Err(_) if queued.inserted && delivery.needs_confirmation() => Err(XrpcError::Protocol {
            status: StatusCode::BAD_GATEWAY,
            name: "UpstreamFailure",
            message: "The post may already be public. Retry only with the same operation ID and unchanged post.".into(),
        }),
        Err(error) => Err(error),
    }
}

async fn check_receipt(
    state: &State,
    caller: &Caller,
    headers: &HeaderMap,
    session: SessionRef,
    world: &str,
) -> Result<(), XrpcError> {
    // Sign-out can overtake a conversion, even if it rolls back. Check the
    // original session after that wait and only this World's restriction.
    let mut tx = state.pool.begin().await.map_err(internal)?;
    crate::api::lock_public_reads(&mut tx).await.map_err(internal)?;
    state
        .auth
        .lock_write_session_in(&mut tx, caller, headers, session)
        .await?;
    let restricted: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM service.public_post_cutoff WHERE world=$1 AND reads_restricted)",
    )
    .bind(world)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if restricted {
        return Err(XrpcError::NotFound);
    }
    tx.commit().await.map_err(internal)
}

#[derive(sqlx::FromRow)]
struct Delivery {
    state: String,
    published: Option<Value>,
    outcome: Option<Value>,
    first_pause: bool,
}

impl Delivery {
    fn needs_confirmation(&self) -> bool {
        // A first pause precedes admission dispatch. A later one cannot
        // rule out an earlier decision whose reply was lost.
        !self.first_pause && (self.published.is_some() || self.state != "failed")
    }

    fn response(self) -> Result<Response, XrpcError> {
        let Some(published) = self.published else {
            // A deadline does not tell us whether the PDS saw the write.
            return response(self.outcome.ok_or_else(publication_uncertain)?);
        };
        let Ok(Stage::Admission(Published { uri, cid, .. })) = Stage::deserialize(&published) else {
            return Err(XrpcError::Internal);
        };
        match self.state.as_str() {
            "failed" => {
                let reason = self
                    .outcome
                    .as_ref()
                    .and_then(|outcome| outcome.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or("Admission failed");
                Ok(scene_response(
                    json!({ "uri": uri, "cid": cid, "status": "failed", "reason": reason }),
                ))
            }
            "done" => Ok(scene_response(self.outcome.ok_or(XrpcError::Internal)?)),
            _ => Ok(scene_response(json!({ "uri": uri, "cid": cid, "status": "pending" }))),
        }
    }
}

async fn wait(state: &State, id: Uuid) -> Result<Delivery, XrpcError> {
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
        let current: Delivery = sqlx::query_as(
            "SELECT state, CASE WHEN payload->>'stage' = 'admission' THEN payload - 'edit' END AS published,
                    outcome, paused AND attempts = 1 AS first_pause
             FROM service.outbox WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .map_err(internal)?;
        if current.outcome.is_some() || current.state != "queued" || tokio::time::Instant::now() >= deadline {
            return Ok(current);
        }
        tokio::time::sleep(POLL).await;
    }
}

// A reply cannot be based on a superseded, ambiguous or hidden version.
async fn targets_available(pool: &PgPool, actor: &str, world: &str, scene: &str, record: &Value) -> sqlx::Result<bool> {
    if let Some(mentions) = record.get("mentions")
        && !super::mentions::allowed(pool, actor, world, scene, mentions).await?
    {
        return Ok(false);
    }
    let Some(reply) = record.get("reply") else {
        return Ok(true);
    };
    let Ok(pin) = StrongRef::deserialize(reply) else {
        return Ok(false);
    };
    Ok(crate::post_history::visible(pool, actor, world, scene, &pin, None)
        .await?
        .is_some())
}

fn extended(record: &Value) -> bool {
    needs_edits(record) || choices::present(record)
}

fn needs_edits(record: &Value) -> bool {
    ["previousAdmission", "images", "mentions"]
        .iter()
        .any(|key| record.get(*key).is_some())
}

async fn posting(
    pool: &PgPool,
    auth: &auth::Server,
    client: &Client,
    session: &SessionRef,
    author: &str,
    world: &str,
    record: &Value,
) -> Result<PublicPosting, XrpcError> {
    let scene = record.get("scene").and_then(Value::as_str).ok_or(XrpcError::NotFound)?;
    if !extended(record) {
        return client
            .public_posting(world, scene, author, record)
            .await
            .map_err(|_| scene_unavailable());
    }
    let target = client.world_target(world).await.map_err(|_| scene_unavailable())?;
    if needs_edits(record) {
        super::world::require_edits(auth, client, session, &target, world).await?;
    }
    let speaker = if record.get("npc").is_some() {
        Speaker::NpcSubjectToCheck
    } else {
        Speaker::Player
    };
    let permission = client
        .public_posting_at(&target, world, scene, author, record, speaker)
        .await
        .map_err(|_| scene_unavailable())?;
    if matches!(permission, PublicPosting::Open) && choices::present(record) {
        // A correction must still have a current NPC assignment, but cannot
        // spend the original roll prompt again.
        scene_tools::check(pool, auth, client, session, &target, author, record, false).await?;
    }
    Ok(permission)
}

async fn origin(auth: &auth::Server, session: &SessionRef, author: &str, world: &str) -> Result<String, XrpcError> {
    let pds = auth
        .pds()
        .public_post_origin(session, author, &format!("{world}#motet_tenor"))
        .await
        .map_err(|e| super::records::pds_error(&e))?;
    auth.check_account_host(author, &pds)
        .await
        .map_err(|e| super::records::pds_error(&e))?;
    Ok(pds)
}

async fn create_payload(
    state: &State,
    author: &str,
    session: &SessionRef,
    request: &CreatePost,
    identity: &Value,
    uploads: Option<Value>,
) -> Result<Value, XrpcError> {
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
    match posting(
        &state.pool,
        &state.auth,
        &state.client,
        session,
        author,
        &request.world,
        identity,
    )
    .await?
    {
        PublicPosting::Open => {}
        PublicPosting::Archived => return Err(public_closed()),
        PublicPosting::InvalidCharacter => {
            return Err(XrpcError::Protocol {
                status: StatusCode::BAD_REQUEST,
                name: "InvalidCharacter",
                message: "Choose one of your characters in this scene.".into(),
            });
        }
        PublicPosting::InvalidMention | PublicPosting::SceneMissing => return Err(XrpcError::NotFound),
    }
    if !targets_available(&state.pool, author, &request.world, &request.scene, identity)
        .await
        .map_err(internal)?
    {
        return Err(XrpcError::NotFound);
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
    if extended(identity) {
        let pds = origin(&state.auth, session, author, &request.world).await?;
        payload
            .as_object_mut()
            .ok_or(XrpcError::Internal)?
            .insert("pds".into(), Value::String(pds));
    }
    if let Some(uploads) = uploads {
        payload
            .as_object_mut()
            .ok_or(XrpcError::Internal)?
            .insert("uploads".into(), uploads);
    }
    Ok(payload)
}

struct Intent<'a> {
    caller: &'a Caller,
    headers: &'a HeaderMap,
    session: SessionRef,
    author: &'a str,
    op: &'a str,
    world: &'a str,
    identity: &'a Value,
}

impl Intent<'_> {
    async fn existing(&self, pool: &PgPool) -> Result<Option<Enqueued>, XrpcError> {
        match outbox::existing_post(pool, self.author, self.op, self.identity)
            .await
            .map_err(internal)?
        {
            Some((_, false)) => Err(operation_reused()),
            Some((id, true)) => Ok(Some(Enqueued { id, inserted: false })),
            None => Ok(None),
        }
    }

    async fn queue<F>(&self, state: &State, prepare: impl FnOnce() -> F) -> Result<Enqueued, XrpcError>
    where
        F: Future<Output = Result<Value, XrpcError>>,
    {
        // A completed retry must not depend on the scene or predecessor still
        // being current. A concurrent request can win insertion during checks.
        if let Some(queued) = self.existing(&state.pool).await? {
            return Ok(queued);
        }
        let payload = match prepare().await {
            Ok(payload) => payload,
            Err(error) => return self.existing(&state.pool).await?.ok_or(error),
        };
        let tx = state
            .auth
            .lock_write_session(self.caller, self.headers, self.session)
            .await?;
        match outbox::enqueue_public_post(
            tx,
            self.author,
            self.op,
            &payload,
            self.identity,
            &self.session,
            self.world,
        )
        .await
        .map_err(internal)?
        {
            EnqueuePost::Ready(queued) => Ok(queued),
            EnqueuePost::Conflict => Err(operation_reused()),
            EnqueuePost::Closed => Err(public_closed()),
        }
    }
}

fn response(outcome: Value) -> Result<Response, XrpcError> {
    if outcome.get("error").is_some() {
        return Err(match outcome.get("error").and_then(Value::as_str) {
            Some("forbidden") => forbidden(),
            Some("edit_unavailable") => edits::unavailable(),
            Some("scene_not_public" | "reply_not_found") => XrpcError::NotFound,
            // Only a terminal outbox receipt rules out a send by this operation.
            // A pre-enqueue refusal can race another request for the same key.
            Some("choice_not_sent") => XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                name: "CharacterNotSent",
                message: "Motet could not confirm the speaker or requested roll. This attempt has ended.".into(),
            },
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
    Ok(scene_response(outcome))
}

fn queued_record(job: &Job) -> Option<&Value> {
    if job.payload.get("edit").is_some() {
        job.payload.get("replacement")
    } else {
        job.payload.get("record")
    }
}

/// One fenced attempt. Conditional writes and read-back recover uncertain PDS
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
        | Stage::Admission(Published { world, .. }) => world,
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
        _ => (false, job.payload.get("pds").and_then(Value::as_str)),
    };
    match stage {
        Stage::Publish { world, rkey }
        | Stage::Publishing { world, rkey, .. }
        | Stage::ReadBack { world, rkey, .. } => {
            let Some(record) = queued_record(job) else {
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
            let send = PublicSend {
                world,
                scene,
                rkey,
                record,
                recovering,
                pds,
            };
            let attempt = dispatch::Attempt {
                pool,
                auth,
                client,
                job,
                owner,
                session: &session,
            };
            let published = attempt.publish(&send, matches!(stage, Stage::ReadBack { .. })).await?;
            let Some((value, read_back)) = published else {
                return Ok(());
            };
            let expected = format!("at://{}/{POST}/{rkey}", job.account);
            let cid = match published_cid(&value, &expected, record, read_back) {
                Ok(cid) => cid,
                Err(PublicationError::Unconfirmed) => {
                    // A broken acknowledgement can follow a committed write.
                    // Only the original record can settle it, never another send.
                    return outbox::read_back_only(pool, job, owner).await;
                }
                Err(PublicationError::Conflict) => {
                    outbox::finish(pool, job, owner, true, &json!({"error":"conflict"})).await?;
                    return Ok(());
                }
            };
            let post = Published {
                world,
                uri: &expected,
                cid,
                tools_scene: choices::present(record).then_some(scene),
            };
            if !outbox::advance(pool, job, owner, &post.payload(job)).await? {
                return Ok(());
            }
            submit(pool, auth, client, job, owner, &session, post).await
        }
        Stage::Admission(post) => submit(pool, auth, client, job, owner, &session, post).await,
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

enum PublicationError {
    Unconfirmed,
    Conflict,
}

fn published_cid<'a>(
    value: &'a Value,
    uri: &str,
    record: &Value,
    read_back: bool,
) -> Result<&'a str, PublicationError> {
    if value.get("uri").and_then(Value::as_str) != Some(uri) {
        return Err(PublicationError::Unconfirmed);
    }
    let actual = if read_back {
        value
            .get("value")
            .filter(|body| body.is_object())
            .ok_or(PublicationError::Unconfirmed)?
    } else {
        record
    };
    let cid = value
        .get("cid")
        .and_then(Value::as_str)
        .ok_or(PublicationError::Unconfirmed)?;
    let computed = atproto_dasl::compute_cid_from_json(actual).map_err(|_| PublicationError::Unconfirmed)?;
    if cid.parse().ok() != Some(computed) {
        return Err(PublicationError::Unconfirmed);
    }
    if read_back && actual != record {
        return Err(PublicationError::Conflict);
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
        Stage::Admission(_) => return published_at_cutoff(pool, job, owner).await,
        Stage::Publishing { world, rkey, pds } | Stage::ReadBack { world, rkey, pds } => (world, rkey, pds),
    };
    let (Some(session), Some(pds), Some(record)) = (session, pds, queued_record(job)) else {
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

async fn submit(
    pool: &PgPool,
    auth: &auth::Server,
    client: &Client,
    job: &Job,
    owner: &str,
    session: &SessionRef,
    post: Published<'_>,
) -> sqlx::Result<()> {
    let Published {
        world,
        uri,
        cid,
        tools_scene,
    } = post;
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
    // A replacement host must not silently admit a plain post or an unrelated roll.
    let edit = job.payload.get("edit");
    let support = async {
        if tools_scene.is_some() {
            scene_tools::require_support(auth, client, session, &target, &job.account, false).await?;
        }
        if edit.is_some() {
            super::world::require_edits(auth, client, session, &target, world).await?;
        }
        Ok::<_, XrpcError>(())
    };
    let pause = || async {
        let blocked = json!({"uri": uri, "cid": cid, "status": "pending", "error": "forbidden"});
        outbox::pause(pool, job, owner, &blocked).await?;
        Ok(())
    };
    match support.await {
        Ok(()) => {}
        Err(
            XrpcError::AuthRequired
            | XrpcError::Protocol {
                name: "OAuthSessionRequired",
                ..
            },
        ) => return pause().await,
        Err(_) => {
            outbox::retry_admission(
                pool,
                job,
                owner,
                &pending,
                "The World host could not confirm support for this post.",
            )
            .await?;
            return Ok(());
        }
    }
    let (token, generation) = match auth
        .pds()
        .public_admission_token(session, &job.account, target.audience())
        .await
    {
        Ok(issued) => issued,
        Err(
            PdsError::Session | PdsError::Refresh | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
        ) => return pause().await,
        Err(_) => {
            outbox::retry_admission(pool, job, owner, &pending, "PDS service token could not be obtained").await?;
            return Ok(());
        }
    };
    let mut request = json!({"op": job.op_id, "world": world, "post": {"uri": uri, "cid": cid}});
    if let Some(edit) = edit {
        if let (Some(data), Some(fields)) = (request.as_object_mut(), edit.as_object()) {
            data.extend(fields.clone());
        } else {
            outbox::finish(pool, job, owner, true, &json!({"error":"upstream"})).await?;
            return Ok(());
        }
    }
    if !matches!(auth.pds().live_session_did(session).await, Ok(did) if did == job.account) {
        return pause().await;
    }
    let permit = match outbox::dispatch_permission(pool, job, owner, world, "admission", generation).await? {
        DispatchPermission::Open(permit) => permit,
        DispatchPermission::Closed => return published_at_cutoff(pool, job, owner).await,
        DispatchPermission::Stale => return pause().await,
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
