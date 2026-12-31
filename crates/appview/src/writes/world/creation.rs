//! New members-only Worlds. Staging never submits a signed genesis.
//!
//! The original session can retry an uncertain finish. A replacement session
//! can recover only an already completed receipt, not resume a submitted intent.
//! Draft cleanup is bounded and triggered by fresh prepare requests, so it does
//! not promise erasure at an exact elapsed time without new creation traffic.

use std::sync::Arc;

use atproto_record::tid::Tid;
use axum::Json;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use motet_lexicons::at_motet_pilot_tenor_createmembersworld as create;
use motet_lexicons::at_motet_pilot_tenor_reservemembersworld as reserve;
use motet_lexicons::{
    at_motet_pilot_finishmembersworld, at_motet_pilot_getmembersworldattempt, at_motet_pilot_reentermembersworld,
    at_motet_pilot_stagemembersworld,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api::State;
use crate::auth::{self, private_consent::Intent, store::SessionRef};
use crate::writes::client::ClientError;

use self::store::{Attempt, Created, Current, Draft, Phase, Signed, Store};

mod genesis;
mod recovery;
mod store;
#[cfg(test)]
mod tests;

const STAGE: Method = Method {
    nsid: at_motet_pilot_stagemembersworld::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 32 * 1024,
};
const STATUS: Method = Method {
    nsid: at_motet_pilot_getmembersworldattempt::NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};
const FINISH: Method = Method {
    nsid: at_motet_pilot_finishmembersworld::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 1024,
};
const REENTER: Method = Method {
    nsid: at_motet_pilot_reentermembersworld::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 1024,
};
const CHECK_READER: &str = "at.motet.pilot.tenor.checkReaderAccess";

pub(super) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service
        .method(STAGE, stage)
        .method(STATUS, status)
        .method(FINISH, finish)
        .method(REENTER, reenter)
        .method(recovery::RECOVER, recovery::recover)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Action {
    Prepare {
        attempt: Uuid,
    },
    Reserve {
        attempt: Uuid,
        draft: Draft,
    },
    Manage {
        attempt: Uuid,
        #[serde(rename = "signedOperation")]
        signed_operation: Option<Value>,
    },
    Cancel {
        attempt: Uuid,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    attempt: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reenter {
    world: String,
    resume: Option<auth::private_consent::OwnerResume>,
}

struct Browser<'a> {
    state: &'a State,
    owner: &'a str,
    cookie: SessionRef,
    headers: &'a HeaderMap,
}

impl<'a> Browser<'a> {
    fn new(state: &'a State, caller: &'a Caller, headers: &'a HeaderMap) -> Result<Self, XrpcError> {
        let Caller::AppviewSession { did, .. } = caller else {
            return Err(XrpcError::AuthRequired);
        };
        let cookie = SessionRef::from_cookie(auth::session_cookie(headers)?).ok_or(XrpcError::AuthRequired)?;
        Ok(Self {
            state,
            owner: did,
            cookie,
            headers,
        })
    }

    async fn current(&self) -> Result<Current<'_>, XrpcError> {
        let (session, provider) = self
            .state
            .auth
            .private_creation_binding(self.headers)
            .await
            .map_err(|_| XrpcError::NotFound)?;
        if session != self.cookie {
            return Err(XrpcError::NotFound);
        }
        let tenor = self.state.client.default_target();
        Ok(Current {
            owner: self.owner,
            session,
            provider,
            tenor: tenor.audience(),
            endpoint: tenor.endpoint(),
        })
    }

    fn store(&self) -> Store<'_> {
        Store {
            pool: &self.state.pool,
            seal: self.state.auth.members_world_seal(),
        }
    }

    async fn load(&self, id: Uuid, current: &Current<'_>) -> Result<Attempt, XrpcError> {
        let row = self
            .store()
            .load(id, current.owner, current.session)
            .await
            .map_err(journal_error)?;
        if !row.matches(current) {
            return Err(XrpcError::NotFound);
        }
        Ok(row)
    }
}

async fn stage(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(stage_action(&state, &caller, &input).await))
}

async fn stage_action(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let action: Action = serde_json::from_slice(&input.body).map_err(|_| invalid("invalid World creation action"))?;
    let browser = Browser::new(state, caller, &input.headers)?;
    let current = browser.current().await?;
    match action {
        Action::Prepare { attempt } => {
            let store = browser.store();
            store.reap_drafts().await.map_err(journal_error)?;
            let row = store.prepare(attempt, &current).await.map_err(journal_error)?;
            if !matches!(row.phase(), Phase::Preparing | Phase::Reserving { .. }) {
                return Ok(Json(summary(&row)).into_response());
            }
            start_consent(&browser, Intent::prepare(current.session, attempt)).await
        }
        Action::Reserve { attempt, draft } => reserve_world(&browser, &current, attempt, draft).await,
        Action::Manage {
            attempt,
            signed_operation,
        } => manage(&browser, &current, attempt, signed_operation).await,
        Action::Cancel { attempt } => {
            let row = browser.load(attempt, &current).await?;
            browser.store().cancel(&row).await.map_err(journal_error)?;
            Ok(Json(json!({"attempt":attempt,"phase":"abandoned"})).into_response())
        }
    }
}

async fn reserve_world(
    browser: &Browser<'_>,
    current: &Current<'_>,
    id: Uuid,
    draft: Draft,
) -> Result<Response, XrpcError> {
    let draft = genesis::draft(draft).map_err(|_| invalid("invalid World details or rotation key"))?;
    let mut row = browser.load(id, current).await?;
    let store = browser.store();
    match row.phase() {
        Phase::Preparing => {
            row = store
                .advance(row, Phase::Reserving { draft })
                .await
                .map_err(journal_error)?;
        }
        Phase::Reserving { draft: pinned } if pinned == &draft => {}
        Phase::Reserved { reservation } if reservation.draft == draft => {
            return Ok(Json(reservation_reply(&row, current.endpoint, reservation)).into_response());
        }
        _ => return Err(conflict()),
    }
    let token = creation_token(browser, &Intent::prepare(current.session, id)).await?;
    let Phase::Reserving { draft } = row.phase() else {
        return Err(XrpcError::Internal);
    };
    let request = json!({"op":id, "handle":draft.handle, "name":draft.name, "rotationKey":draft.rotation_key,
        "visibility":"private", "tenorRotationKey":false});
    let reply = browser
        .state
        .client
        .post(
            browser.state.client.default_target(),
            &token.into_bearer(),
            reserve::NSID,
            &request,
        )
        .await
        .map_err(|error| tenor_error(&error))?;
    let receipt: reserve::ReserveMembersWorldOutput = serde_json::from_value(reply).map_err(|_| super::upstream())?;
    // Keep the durable state and original request unchanged until the pinned
    // tenor's complete reservation has independently validated.
    let reserved = genesis::validate_reservation(
        Draft {
            handle: draft.handle.clone(),
            name: draft.name.clone(),
            rotation_key: draft.rotation_key.clone(),
        },
        receipt,
        current.endpoint,
    )
    .map_err(|_| super::upstream())?;
    let row = store
        .advance(row, Phase::Reserved { reservation: reserved })
        .await
        .map_err(journal_error)?;
    let Phase::Reserved { reservation } = row.phase() else {
        return Err(XrpcError::Internal);
    };
    Ok(Json(reservation_reply(&row, current.endpoint, reservation)).into_response())
}

async fn manage(
    browser: &Browser<'_>,
    current: &Current<'_>,
    id: Uuid,
    operation: Option<Value>,
) -> Result<Response, XrpcError> {
    let mut row = browser.load(id, current).await?;
    if let Phase::Reserved { reservation } = row.phase() {
        let signed = genesis::validate_signature(
            reservation,
            operation.ok_or_else(|| invalid("signed genesis required"))?,
        )
        .map_err(|_| invalid("signed genesis did not match the reservation"))?;
        row = browser
            .store()
            .advance(row, Phase::Staged { signed })
            .await
            .map_err(journal_error)?;
    } else if let Some(raw) = operation {
        let (_, fingerprint) = genesis::signature_fingerprint(&raw).map_err(|_| conflict())?;
        let expected = match row.phase() {
            Phase::Staged { signed } | Phase::Finishing { signed } => signed.fingerprint,
            Phase::Created { created } => created.fingerprint,
            _ => return Err(conflict()),
        };
        if fingerprint != expected {
            return Err(conflict());
        }
    }
    let signed = match row.phase() {
        Phase::Staged { signed } | Phase::Finishing { signed } => signed,
        Phase::Created { .. } => return Ok(Json(summary(&row)).into_response()),
        _ => return Err(conflict()),
    };
    let intent = Intent::from_reserved_world(current.session, id, &signed.reservation, &signed.did)
        .ok_or(XrpcError::Internal)?;
    start_consent(browser, intent).await
}

async fn status(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(
        async {
            if !state.auth.members_world_read_is_same_origin(&input.headers) {
                return Err(XrpcError::AuthRequired);
            }
            let [(param, id)] = input.params.as_slice() else {
                return Err(invalid("attempt required"));
            };
            if param != "attempt" {
                return Err(invalid("attempt required"));
            }
            let id = Uuid::parse_str(id).map_err(|_| invalid("invalid attempt"))?;
            let browser = Browser::new(&state, &caller, &input.headers)?;
            let row = browser
                .store()
                .load(id, browser.owner, browser.cookie)
                .await
                .map_err(journal_error)?;
            Ok(Json(summary(&row)).into_response())
        }
        .await,
    ))
}

async fn finish(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(finish_world(&state, &caller, &input).await))
}

async fn finish_world(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let Finish { attempt } = serde_json::from_slice(&input.body).map_err(|_| invalid("invalid finish request"))?;
    let browser = Browser::new(state, caller, &input.headers)?;
    let current = browser.current().await?;
    let mut row = browser.load(attempt, &current).await?;
    if let Phase::Created { .. } = row.phase() {
        return Ok(Json(summary(&row)).into_response());
    }
    if let Phase::Staged { signed } = row.phase() {
        let intent = Intent::from_reserved_world(current.session, attempt, &signed.reservation, &signed.did)
            .ok_or(XrpcError::Internal)?;
        if !state
            .auth
            .private_consent_ready(&input.headers, &intent)
            .await
            .map_err(|_| super::upstream())?
        {
            return Err(consent_required());
        }
        let pinned = signed.clone();
        row = browser
            .store()
            .advance(row, Phase::Finishing { signed: pinned })
            .await
            .map_err(journal_error)?;
    }
    let Phase::Finishing { signed } = row.phase() else {
        return Err(conflict());
    };
    let intent = Intent::from_reserved_world(current.session, attempt, &signed.reservation, &signed.did)
        .ok_or(XrpcError::Internal)?;
    let request = json!({"reservation":signed.reservation,"signedOperation":signed.genesis});
    // This auth operation uses one current grant for both exact World consent
    // and token mint, then checks its generation again. We cannot recall bytes
    // already handed to the tenor after a concurrent logout.
    let token = creation_token(&browser, &intent).await?;
    let reply = state
        .client
        .post(
            state.client.default_target(),
            &token.into_bearer(),
            create::NSID,
            &request,
        )
        .await
        .map_err(|error| tenor_error(&error))?;
    let reply: create::CreateMembersWorldOutput = serde_json::from_value(reply).map_err(|_| super::upstream())?;
    let created = checked_created(signed, reply.did, reply.handle, &reply.scene_read).ok_or_else(super::upstream)?;
    commit_created(&browser.store(), row, created).await
}

fn checked_created(signed: &Signed, did: String, handle: String, scene_read: &str) -> Option<Created> {
    (did == signed.did && handle == signed.handle && scene_read == "membersOnly").then_some(Created {
        world: did,
        handle,
        fingerprint: signed.fingerprint,
    })
}

async fn commit_created(store: &Store<'_>, row: Attempt, created: Created) -> Result<Response, XrpcError> {
    let done = store
        .advance(row, Phase::Created { created })
        .await
        .map_err(journal_error)?;
    Ok(Json(summary(&done)).into_response())
}

async fn reenter(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(reenter_world(&state, &caller, &input).await))
}

async fn reenter_world(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let Reenter { world, resume } =
        serde_json::from_slice(&input.body).map_err(|_| invalid("invalid World entry request"))?;
    if resume.is_some() && !state.auth.member_scene_continuation_enabled() {
        return Err(XrpcError::NotFound);
    }
    let browser = Browser::new(state, caller, &input.headers)?;
    let current = browser.current().await?;
    let row = match browser.store().created(current.owner, &world).await {
        Err(store::Error::NotFound)
            if matches!(resume, Some(auth::private_consent::OwnerResume::Play)) && input.params.is_empty() =>
        {
            return Box::pin(delegate_entry(state, caller, input, &current, &world)).await;
        }
        result => result.map_err(journal_error)?,
    };
    if !row.matches_owner(&current) {
        return Err(XrpcError::NotFound);
    }
    let intent = Intent::from_created_world(current.session, row.id, &world, resume).ok_or(XrpcError::NotFound)?;
    if !state
        .auth
        .private_consent_ready(&input.headers, &intent)
        .await
        .map_err(|_| super::upstream())?
    {
        // The auth response also carries the one-use browser cookie. Only
        // the authority verdict below can produce an entry response.
        return start_consent(&browser, intent).await;
    }
    let target = state
        .client
        .world_target(&world)
        .await
        .map_err(|_| XrpcError::NotFound)?;
    if target.endpoint() != current.endpoint {
        return Err(XrpcError::NotFound);
    }
    let space = format!("at:space/{world}/group.opensocial.members/self");
    let token = state
        .auth
        .pds()
        .service_token_by_ref(&current.session, target.audience(), CHECK_READER)
        .await
        .map_err(|_| XrpcError::NotFound)?;
    let verdict = state
        .client
        .query(&target, &token, CHECK_READER, &[("space", &space)])
        .await
        .map_err(|_| XrpcError::NotFound)?;
    let generation = verdict
        .get("generation")
        .and_then(Value::as_str)
        .ok_or(XrpcError::NotFound)?;
    if Tid::decode(generation).is_err()
        || state
            .auth
            .pds()
            .live_session_did(&current.session)
            .await
            .map_err(|_| XrpcError::NotFound)?
            != current.owner
    {
        return Err(XrpcError::NotFound);
    }
    // The generation is a current read grant, not proof of a World role.
    // Management actions must independently ask the tenor for permission.
    let Phase::Created { created } = row.phase() else {
        return Err(XrpcError::NotFound);
    };
    Ok(
        Json(json!({"did":created.world,"handle":created.handle,"sceneRead":"membersOnly","access":"member"}))
            .into_response(),
    )
}

async fn delegate_entry(
    state: &State,
    caller: &Caller,
    input: &Input,
    current: &Current<'_>,
    world: &str,
) -> Result<Response, XrpcError> {
    let session = super::management::session(state, caller, input, current.owner).await?;
    if session.reference != current.session {
        return Err(XrpcError::AuthRequired);
    }
    let check = || super::member_table::require_scene_delegate(state, &session, world);
    check().await?;
    let (generation, redirect) = state
        .auth
        .delegate_open_consent(&input.headers, session.reference, session.actor, world)
        .await
        .map_err(|_| super::upstream())?;
    // The provider confirms the player's permission, not the current appointment.
    check().await?;
    if !state
        .auth
        .scene_open_grant_current(&input.headers, session.reference, generation)
        .await
        .map_err(|_| super::upstream())?
    {
        return Err(XrpcError::AuthRequired);
    }
    Ok(redirect
        .unwrap_or_else(|| Json(json!({"did":world,"sceneRead":"membersOnly","access":"member"})).into_response()))
}

async fn creation_token(
    browser: &Browser<'_>,
    intent: &Intent,
) -> Result<auth::private_consent::CreationToken, XrpcError> {
    browser
        .state
        .auth
        .private_creation_token(browser.headers, intent)
        .await
        .map_err(|_| super::upstream())?
        .ok_or_else(consent_required)
}

async fn start_consent(browser: &Browser<'_>, intent: Intent) -> Result<Response, XrpcError> {
    // Do not decode/re-wrap the body and lose the host-only OAuth cookie.
    browser
        .state
        .auth
        .start_private_consent(browser.headers, intent)
        .await
        .map_err(|_| super::upstream())
}

fn reservation_reply(row: &Attempt, endpoint: &str, reserved: &store::Reserved) -> Value {
    json!({"attempt":row.id,"phase":"reserved","tenorUrl":endpoint,"reservation":reserved.receipt.reservation,
        "operation":reserved.receipt.operation,"signingBytes":reserved.receipt.signing_bytes,
        "expiresAt":row.expires_at.timestamp()})
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AttemptSummary<'a> {
    attempt: Uuid,
    phase: &'static str,
    expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    world: Option<WorldReceipt<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorldReceipt<'a> {
    did: &'a str,
    handle: &'a str,
    scene_read: &'static str,
}

fn summary(row: &Attempt) -> AttemptSummary<'_> {
    let world = if let Phase::Created { created } = row.phase() {
        Some(WorldReceipt {
            did: &created.world,
            handle: &created.handle,
            scene_read: "membersOnly",
        })
    } else {
        None
    };
    AttemptSummary {
        attempt: row.id,
        phase: row.phase().name(),
        expires_at: row.expires_at.timestamp(),
        world,
    }
}

pub(super) fn no_store(result: Result<Response, XrpcError>) -> Response {
    let mut response = match result {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    response
}

fn invalid(reason: &'static str) -> XrpcError {
    XrpcError::InvalidRequest(reason.into())
}

fn conflict() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "WorldAttemptChanged",
        message: "Reload this World draft before continuing.".into(),
    }
}

fn consent_required() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "WorldConsentRequired",
        message: "Approve this World request with your account provider first.".into(),
    }
}

fn journal_error(error: store::Error) -> XrpcError {
    match error {
        store::Error::NotFound => XrpcError::NotFound,
        store::Error::Expired => XrpcError::Protocol {
            status: StatusCode::GONE,
            name: "WorldDraftExpired",
            message: "This World draft has expired or was abandoned.".into(),
        },
        store::Error::Conflict => conflict(),
        store::Error::Store => XrpcError::Internal,
    }
}

fn tenor_error(error: &ClientError) -> XrpcError {
    match error {
        ClientError::NotFound => XrpcError::NotFound,
        ClientError::Forbidden | ClientError::Unauthorized => super::forbidden(),
        ClientError::InvalidRequest(_) => invalid("the tenor refused this World creation request"),
        _ => super::upstream(),
    }
}
