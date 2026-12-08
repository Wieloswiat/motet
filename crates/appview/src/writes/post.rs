//! Publish a post first, then durably retry admission of that exact version.

use std::sync::Arc;
use std::time::Duration;

use atproto_identity::resolve::{InputType, parse_input};
use atproto_record::datetime::Datetime;
use atproto_record::tid::Tid;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::api::State;
use crate::auth::{
    self,
    pds::PdsError,
    store::{SessionRef, StoreError},
};
use crate::outbox::{self, Job};
use crate::writes::client::{Client, ClientError};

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

#[derive(Deserialize)]
struct CreatePost {
    op: String,
    world: String,
    scene: String,
    body: String,
    register: String,
}

#[derive(Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
enum Stage<'a> {
    Publish { world: &'a str, rkey: &'a str },
    Publishing { world: &'a str, rkey: &'a str },
    Admission { world: &'a str, uri: &'a str, cid: &'a str },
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
        message: "The World host could not confirm a public scene.".into(),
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
    let request: CreatePost =
        serde_json::from_slice(&input.body).map_err(|_| XrpcError::InvalidRequest("invalid post request".into()))?;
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
    if request.body.chars().count() > 65_536 {
        return Err(XrpcError::InvalidRequest("post body is too long".into()));
    }
    let identity = json!({
        "world": request.world,
        "scene": request.scene,
        "body": request.body,
        "register": request.register,
    });
    let id = match outbox::existing_post(&state.pool, &did, &request.op, &identity)
        .await
        .map_err(internal)?
    {
        Some((id, true)) => id,
        Some((_, false)) => return Err(operation_reused()),
        None => enqueue_public(&state, &did, &session, &request, &identity).await?,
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

async fn enqueue_public(
    state: &State,
    author: &str,
    session: &SessionRef,
    request: &CreatePost,
    identity: &Value,
) -> Result<Uuid, XrpcError> {
    let proof = state.client.is_public_scene(&request.world, &request.scene).await;
    if !matches!(proof, Ok(true)) {
        // A concurrent request can win insertion while this one checks the host.
        return match outbox::existing_post(&state.pool, author, &request.op, identity)
            .await
            .map_err(internal)?
        {
            Some((id, true)) => Ok(id),
            Some((_, false)) => Err(operation_reused()),
            None if matches!(proof, Ok(false)) => Err(XrpcError::NotFound),
            None => Err(scene_unavailable()),
        };
    }
    let record = json!({
        "$type": POST,
        "world": request.world,
        "scene": request.scene,
        "body": request.body,
        "register": request.register,
        "createdAt": Datetime::now().to_string(),
    });
    let payload = json!({ "stage": "publish", "world": request.world, "rkey": request.op, "record": record });
    outbox::enqueue_post(&state.pool, author, &request.op, &payload, identity, session)
        .await
        .map_err(internal)?
        .ok_or_else(operation_reused)
}

fn response(outcome: Value) -> Result<Response, XrpcError> {
    if outcome.get("error").is_some() {
        return Err(match outcome.get("error").and_then(Value::as_str) {
            Some("forbidden") => forbidden(),
            Some("scene_not_public") => XrpcError::NotFound,
            Some("scene_unavailable") => scene_unavailable(),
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
    let Some(session) = job.session_id.as_deref().and_then(SessionRef::from_db) else {
        outbox::pause(pool, job, owner, &json!({"error": "forbidden"})).await?;
        return Ok(());
    };
    let Ok(stage) = Stage::deserialize(&job.payload) else {
        outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
        return Ok(());
    };
    let recovering = matches!(stage, Stage::Publishing { .. });
    match stage {
        Stage::Publish { world, rkey } | Stage::Publishing { world, rkey } => {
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
                match auth.pds().get_record_by_ref(&session, POST, rkey).await {
                    Ok(value) => value,
                    Err(
                        PdsError::Session
                        | PdsError::Refresh
                        | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
                    ) => {
                        outbox::pause(pool, job, owner, &json!({"error": "forbidden"})).await?;
                        return Ok(());
                    }
                    Err(_) => {
                        outbox::reschedule(pool, job, owner, &json!({"error": "publication_uncertain"})).await?;
                        return Ok(());
                    }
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
                };
                send_public_record(pool, auth, client, job, owner, &session, send).await?
            };
            let Some((value, read_back)) = published else {
                return Ok(());
            };
            if read_back && value.get("value") != Some(record) {
                outbox::finish(pool, job, owner, true, &json!({"error": "conflict"})).await?;
                return Ok(());
            }
            let expected = format!("at://{}/{POST}/{rkey}", job.account);
            let uri = value.get("uri").and_then(Value::as_str);
            let cid = value.get("cid").and_then(Value::as_str);
            let Some(cid) = cid.filter(|cid| cid.parse::<atproto_dasl::cid::Cid>().is_ok()) else {
                outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
                return Ok(());
            };
            if uri != Some(expected.as_str()) {
                outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
                return Ok(());
            }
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

async fn send_public_record(
    pool: &PgPool,
    auth: &auth::Server,
    client: &Client,
    job: &Job,
    owner: &str,
    session: &SessionRef,
    send: PublicSend<'_>,
) -> sqlx::Result<Option<(Value, bool)>> {
    let PublicSend {
        world,
        scene,
        rkey,
        record,
        recovering,
    } = send;
    if !mark_verified_send(pool, client, job, owner, world, scene, recovering).await? {
        return Ok(None);
    }
    let written = auth
        .pds()
        .create_record_by_ref(session, POST, Some(rkey), record.clone())
        .await;
    match written {
        Ok(value) => Ok(Some((value, false))),
        Err(PdsError::Store(StoreError::Busy)) => {
            // Session locking failed before createRecord could be sent.
            if recovering {
                outbox::reschedule(pool, job, owner, &json!({"error": "publication_uncertain"})).await?;
            } else {
                outbox::retry_publication(pool, job, owner).await?;
            }
            Ok(None)
        }
        Err(
            PdsError::Session | PdsError::Refresh | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
        ) => {
            outbox::pause(pool, job, owner, &json!({"error": "forbidden"})).await?;
            Ok(None)
        }
        Err(_) => {
            if let Ok(Some(value)) = auth.pds().get_record_by_ref(session, POST, rkey).await {
                Ok(Some((value, true)))
            } else {
                // The write may still complete. Read it back before
                // trying the same create-only key again.
                outbox::reschedule(pool, job, owner, &json!({"error": "publication_uncertain"})).await?;
                Ok(None)
            }
        }
    }
}

async fn mark_verified_send(
    pool: &PgPool,
    client: &Client,
    job: &Job,
    owner: &str,
    world: &str,
    scene: &str,
    recovering: bool,
) -> sqlx::Result<bool> {
    match client.is_public_scene(world, scene).await {
        Ok(true) => return outbox::mark_publishing(pool, job, owner).await,
        // A prior create may still land; keep the job for read-back without sending.
        _ if recovering => outbox::reschedule(pool, job, owner, &json!({"error": "publication_uncertain"})).await?,
        Ok(false) => outbox::finish(pool, job, owner, true, &json!({"error": "scene_not_public"})).await?,
        Err(_) => outbox::reschedule(pool, job, owner, &json!({"error": "scene_unavailable"})).await?,
    };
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
    let answer = client.post(&target, &token, SUBMIT, &request).await;
    let answer = match answer {
        Ok(value) => serde_json::from_value::<Admission>(value).ok(),
        Err(ClientError::Forbidden) => {
            let refused = json!({"uri": uri, "cid": cid, "status": "refused", "reason": "Forbidden"});
            outbox::finish(pool, job, owner, false, &refused).await?;
            return Ok(());
        }
        Err(ClientError::Unauthorized) => {
            outbox::retry_admission(
                pool,
                job,
                owner,
                &pending,
                "Tenor repeatedly rejected the service token",
            )
            .await?;
            return Ok(());
        }
        Err(ClientError::InvalidRequest(_) | ClientError::InvalidSwap | ClientError::SceneClosed) => {
            outbox::finish(pool, job, owner, true, &json!({"error": "upstream"})).await?;
            return Ok(());
        }
        Err(ClientError::NotFound | ClientError::Upstream) => {
            outbox::retry_admission(
                pool,
                job,
                owner,
                &pending,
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
                &pending,
                "Tenor admission did not reach a final outcome",
            )
            .await?;
            return Ok(());
        }
    };
    outbox::finish(pool, job, owner, false, &outcome).await?;
    Ok(())
}
