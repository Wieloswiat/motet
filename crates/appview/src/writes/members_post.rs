//! Explicit member-only posting. Only a pinned author version can be admitted.

use std::time::Duration;

use atproto_dasl::{Cid, compute_cid_from_json};
use atproto_lexicon::validation::syntax::validate_tid;
use atproto_record::tid::Tid;
use atproto_space::{RecordUri, SpaceUri};
use axum::http::{HeaderMap, StatusCode};
use chrono::{SecondsFormat, Utc};
use motet_lexicons::at_motet_pilot_dicedefs::Request as RollRequest;
use motet_xrpc::{Caller, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api::State;
use crate::auth::private_consent::ConsentError;
use crate::auth::{
    pds::{MemberPostGrant, PdsError},
    store::SessionRef,
};
use crate::private_spaces::credential::{ReaderError, SceneSelection};
use crate::writes::client::{ClientError, Target};
use crate::writes::post::{Register, content, decode_roll};

use self::store::{Attempt, Claim, Journal};

mod store;
mod wire;

pub(crate) use wire::{is_method, register};
#[cfg(test)]
mod tests;

const POST: &str = "at.motet.pilot.post";
const SUBMIT: &str = "at.motet.pilot.play.submitAdmission";
const MAX_POST_BYTES: usize = 65_536;
const REQUEST_LIMIT: Duration = Duration::from_secs(60);

/// The prose is held only by the explicit send request.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    body: String,
    register: Register,
    #[serde(default, rename = "memberCharacter", deserialize_with = "decode_character")]
    member_character: Option<String>,
    #[serde(default, deserialize_with = "decode_roll")]
    roll: Option<RollRequest>,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Draft").finish_non_exhaustive()
    }
}

#[derive(Deserialize, Serialize)]
struct Pin {
    space: String,
    generation: u64,
    tenor: String,
    rkey: String,
    cid: String,
    created_at: String,
    register: Register,
    op: Uuid,
}

impl Pin {
    fn new(space: &SpaceUri, generation: u64, tenor: &Target, draft: &Draft) -> Result<Self, XrpcError> {
        let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true);
        let record = draft.record(space, &created_at);
        Ok(Self {
            space: space.to_string(),
            generation,
            tenor: tenor.endpoint().into(),
            rkey: Tid::new().encode(),
            cid: record_cid(&record)?.to_string(),
            created_at,
            register: draft.register,
            // Client UUIDs are only session-local journal keys. The tenor's
            // operation namespace is shared by all sessions of that author.
            op: Uuid::now_v7(),
        })
    }

    fn record(&self, space: &SpaceUri, draft: &Draft) -> Result<Value, XrpcError> {
        let record = draft.record(space, &self.created_at);
        if self.register != draft.register || record_cid(&record)?.to_string() != self.cid {
            return Err(conflict());
        }
        Ok(record)
    }
}

fn decode_character<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    let id = String::deserialize(input)?;
    validate_tid(&id).map_err(|_| serde::de::Error::custom("invalid character ID"))?;
    Ok(Some(id))
}

fn validate_send(body: &str, register: Register, character: Option<&str>) -> Result<(), XrpcError> {
    if character.is_some() && register == Register::OutOfCharacter {
        return Err(XrpcError::InvalidRequest(
            "only in-character posts may use a role".into(),
        ));
    }
    if body.len() > MAX_POST_BYTES || body.trim().is_empty() {
        return Err(XrpcError::InvalidRequest("invalid private post length".into()));
    }
    Ok(())
}

impl Draft {
    fn record(&self, space: &SpaceUri, created_at: &str) -> Value {
        let mut record = content(
            &space.space_did,
            space.space_key.as_str(),
            &self.body,
            self.register,
            self.roll.as_ref(),
        );
        if let Some(id) = &self.member_character {
            record.insert("memberCharacter".into(), json!(id));
        }
        record.insert("$type".into(), json!(POST));
        record.insert("createdAt".into(), json!(created_at));
        Value::Object(record)
    }
}

/// An author-only report, not any form of scene access or copy of the draft.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Progress {
    Prepared,
    WriteUnconfirmed,
    AwaitingAdmission,
    AdmissionUnconfirmed,
    Admitted {
        epoch: u32,
        seq: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        published: bool,
    },
    Refused {
        reason: Refusal,
    },
}

impl Progress {
    const fn final_result(&self) -> bool {
        matches!(self, Self::Admitted { published: true, .. } | Self::Refused { .. })
    }
}

/// Exact refusal codes, never an upstream diagnostic or copy of request data.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum Refusal {
    UnknownScene,
    SceneClosed,
    NotInCast,
    InvalidCharacter,
    Suspended,
    AlreadyAdmitted,
    StaleEdit,
    SceneChanged,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Decision {
    Pending,
    Admitted {
        epoch: u32,
        seq: u64,
        #[serde(default)]
        published: bool,
    },
    Refused {
        reason: Refusal,
    },
}

impl Decision {
    fn decode(reply: Value) -> Result<Self, XrpcError> {
        let has_marker = reply.get("published").is_some();
        let decision = serde_json::from_value(reply).map_err(|_| unavailable())?;
        if has_marker && !matches!(decision, Self::Admitted { .. }) {
            return Err(unavailable());
        }
        Ok(decision)
    }
}

struct Binding<'a> {
    author: &'a str,
    provider: &'a str,
    session: SessionRef,
}

struct Request<'a> {
    state: &'a State,
    binding: Binding<'a>,
    journal: Journal<'a>,
    id: Uuid,
}

/// Accept the user's exact draft and pin it before making any PDS write.
/// The trusted selection is provided by the explicit post continuation.
pub async fn send(
    state: &State,
    caller: &Caller,
    headers: &HeaderMap,
    id: Uuid,
    selection: &SceneSelection,
    draft: Draft,
) -> Result<Progress, XrpcError> {
    bounded(Box::pin(async {
        let request = Request::new(state, caller, headers, id).await?;
        request.send(selection, &draft).await
    }))
    .await
}

/// Recover only an exact already-written version, or replay its admission.
/// This action can never send the post body, even if the PDS says it is absent.
pub async fn retry(state: &State, caller: &Caller, headers: &HeaderMap, id: Uuid) -> Result<Progress, XrpcError> {
    bounded(Box::pin(async {
        let request = Request::new(state, caller, headers, id).await?;
        let previous = request.load().await?;
        if previous.progress.final_result() || matches!(previous.progress, Progress::Prepared) {
            return Ok(previous.progress);
        }
        request.run(None).await
    }))
    .await
}

/// Read an attempt's current coarse status without doing any remote work.
pub async fn status(state: &State, caller: &Caller, headers: &HeaderMap, id: Uuid) -> Result<Progress, XrpcError> {
    bounded(Box::pin(async {
        let request = Request::new(state, caller, headers, id).await?;
        request.load().await.map(|row| row.progress)
    }))
    .await
}

async fn bounded<F: Future<Output = Result<Progress, XrpcError>>>(action: F) -> Result<Progress, XrpcError> {
    tokio::time::timeout(REQUEST_LIMIT, action)
        .await
        .map_err(|_| unavailable())?
}

impl<'a> Request<'a> {
    async fn new(state: &'a State, caller: &'a Caller, headers: &HeaderMap, id: Uuid) -> Result<Self, XrpcError> {
        let Caller::AppviewSession { did: author, .. } = caller else {
            return Err(XrpcError::AuthRequired);
        };
        let (session, provider) = state
            .auth
            .private_post_binding(headers, author)
            .await
            .map_err(|error| consent_error(&error))?;
        Ok(Self {
            state,
            binding: Binding {
                author,
                provider,
                session,
            },
            journal: Journal {
                pool: &state.pool,
                seal: state.auth.members_world_seal(),
            },
            id,
        })
    }

    async fn load(&self) -> Result<Attempt, XrpcError> {
        self.journal
            .load(&self.binding, self.id)
            .await
            .map_err(|error| journal_error(&error))?
            .ok_or(XrpcError::NotFound)
    }

    async fn send(&self, selection: &SceneSelection, draft: &Draft) -> Result<Progress, XrpcError> {
        validate_send(&draft.body, draft.register, draft.member_character.as_deref())?;
        let (session, space, generation) = selection.consent_target().ok_or(XrpcError::NotFound)?;
        if session != self.binding.session {
            return Err(XrpcError::NotFound);
        }
        let existing = self
            .journal
            .load(&self.binding, self.id)
            .await
            .map_err(|error| journal_error(&error))?;
        let accepted = if let Some(existing) = existing {
            existing
        } else {
            let target = self.tenor(space).await?;
            let reader = self
                .state
                .client
                .roster_client(self.state.auth.pds())
                .map_err(|_| unavailable())?;
            let live = reader
                .post_selection_generation(&session, selection)
                .await
                .map_err(|error| reader_error(&error))?;
            let candidate = Pin::new(space, live, &target, draft)?;
            self.journal
                .accept(&self.binding, self.id, candidate)
                .await
                .map_err(|error| journal_error(&error))?
        };
        if accepted.pin.space != space.to_string()
            || generation.is_some_and(|generation| generation.as_u64() != accepted.pin.generation)
        {
            return Err(conflict());
        }
        let record = accepted.pin.record(space, draft)?;
        if matches!(accepted.progress, Progress::Admitted { .. } | Progress::Refused { .. }) {
            return Ok(accepted.progress);
        }
        self.run(Some(&record)).await
    }

    async fn run(&self, record: Option<&Value>) -> Result<Progress, XrpcError> {
        let claim = self
            .journal
            .claim(&self.binding, self.id)
            .await
            .map_err(|error| journal_error(&error))?;
        let result = self.advance(&claim, record).await;
        self.journal
            .release(&self.binding, self.id, claim)
            .await
            .map_err(|error| journal_error(&error))?;
        result
    }

    async fn advance(&self, claim: &Claim, record: Option<&Value>) -> Result<Progress, XrpcError> {
        let Attempt { pin, progress } = &claim.attempt;
        if progress.final_result()
            || matches!(progress, Progress::Prepared) && record.is_none()
            || matches!(progress, Progress::Admitted { .. }) && record.is_some()
        {
            return Ok(progress.clone());
        }
        let space: SpaceUri = pin.space.parse().map_err(|_| unavailable())?;
        let target = self.tenor(&space).await?;
        if target.endpoint() != pin.tenor {
            return Err(XrpcError::NotFound);
        }
        let reader = self
            .state
            .client
            .roster_client(self.state.auth.pds())
            .map_err(|_| unavailable())?;
        if !matches!(progress, Progress::Prepared) {
            reader
                .recheck_post_scene(&self.binding.session, &space, pin.generation)
                .await
                .map_err(|error| reader_error(&error))?;
        }
        let grant = self
            .state
            .auth
            .pds()
            .member_post_grant(self.binding.session, self.binding.author, self.binding.provider, &space)
            .await
            .map_err(|error| pds_error(&error))?;
        let cid: Cid = pin.cid.parse().map_err(|_| unavailable())?;
        if matches!(progress, Progress::Prepared | Progress::WriteUnconfirmed)
            && !self.confirm_write(claim, &grant, &space, &cid, record).await?
        {
            return Ok(Progress::WriteUnconfirmed);
        }
        self.admit(claim, &grant, &space, &target).await
    }

    async fn confirm_write(
        &self,
        claim: &Claim,
        grant: &MemberPostGrant<'_>,
        space: &SpaceUri,
        cid: &Cid,
        record: Option<&Value>,
    ) -> Result<bool, XrpcError> {
        let pin = &claim.attempt.pin;
        let prior = matches!(claim.attempt.progress, Progress::WriteUnconfirmed);
        if prior
            && grant
                .confirm(&pin.rkey, *cid)
                .await
                .map_err(|error| pds_error(&error))?
        {
            self.progress(claim, Progress::AwaitingAdmission).await?;
            return Ok(true);
        }
        let Some(record) = record else { return Ok(false) };
        let reader = self
            .state
            .client
            .roster_client(self.state.auth.pds())
            .map_err(|_| unavailable())?;
        reader
            .check_post_author(
                &self.binding.session,
                space,
                pin.generation,
                self.binding.author,
                record,
            )
            .await
            .map_err(|error| reader_error(&error))?;
        // If this marks an earlier miss, that request could still land. This
        // call can only create the identical value at the identical key.
        self.progress(claim, Progress::WriteUnconfirmed).await?;
        grant
            .publish(&pin.rkey, *cid, record)
            .await
            .map_err(|error| pds_error(&error))?;
        self.progress(claim, Progress::AwaitingAdmission).await?;
        Ok(true)
    }

    async fn admit(
        &self,
        claim: &Claim,
        grant: &MemberPostGrant<'_>,
        space: &SpaceUri,
        target: &Target,
    ) -> Result<Progress, XrpcError> {
        let pin = &claim.attempt.pin;
        let token = grant.admission_token().await.map_err(|error| pds_error(&error))?;
        // The known decision remains visible even if confirmation fails after dispatch.
        if !matches!(claim.attempt.progress, Progress::Admitted { .. }) {
            self.progress(claim, Progress::AdmissionUnconfirmed).await?;
        }
        let uri = RecordUri::new(space.clone(), self.binding.author.into(), POST.into(), pin.rkey.clone());
        let request = json!({"op":pin.op,"world":space.space_did,"post":{"uri":uri.to_string(),"cid":pin.cid}});
        let reply = self
            .state
            .client
            .post(target, &token, SUBMIT, &request)
            .await
            .map_err(|error| match error {
                // A World can stop accepting posts after the PDS write. This
                // denial is not a durable decision about an earlier attempt.
                ClientError::Forbidden | ClientError::NotFound => XrpcError::NotFound,
                _ => unavailable(),
            })?;
        let progress = match Decision::decode(reply)? {
            Decision::Pending if matches!(claim.attempt.progress, Progress::AdmissionUnconfirmed) => {
                Progress::AdmissionUnconfirmed
            }
            Decision::Pending => Progress::AwaitingAdmission,
            Decision::Admitted { epoch, seq, published } => Progress::Admitted { epoch, seq, published },
            Decision::Refused { reason } => Progress::Refused { reason },
        };
        self.progress(claim, progress).await
    }

    async fn progress(&self, claim: &Claim, progress: Progress) -> Result<Progress, XrpcError> {
        self.journal
            .advance(&self.binding, self.id, claim, progress)
            .await
            .map_err(|error| journal_error(&error))
    }

    async fn tenor(&self, space: &SpaceUri) -> Result<Target, XrpcError> {
        let target = self
            .state
            .client
            .world_target(&space.space_did)
            .await
            .map_err(|_| unavailable())?;
        if target.endpoint() != self.state.client.default_target().endpoint() {
            return Err(XrpcError::NotFound);
        }
        Ok(target)
    }
}

fn record_cid(record: &Value) -> Result<Cid, XrpcError> {
    compute_cid_from_json(record).map_err(|_| XrpcError::InvalidRequest("invalid private post".into()))
}

fn journal_error(error: &store::Error) -> XrpcError {
    match error {
        store::Error::Missing => XrpcError::NotFound,
        store::Error::Busy => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "PrivatePostInUse",
            message: "Another request is checking this attempt. Try again with the same attempt.".into(),
        },
        store::Error::Quota => XrpcError::Protocol {
            status: StatusCode::TOO_MANY_REQUESTS,
            name: "PrivatePostAttemptLimit",
            message: "This browser session has reached its private post attempt limit.".into(),
        },
        store::Error::Contradiction => {
            tracing::warn!("private publication reply disagrees with a saved admission");
            unavailable()
        }
        store::Error::Unavailable => unavailable(),
    }
}

fn consent_error(error: &ConsentError) -> XrpcError {
    match error {
        ConsentError::Session | ConsentError::Unsupported => XrpcError::AuthRequired,
        ConsentError::Unavailable => unavailable(),
    }
}

fn reader_error(error: &ReaderError) -> XrpcError {
    match error {
        ReaderError::Session => XrpcError::AuthRequired,
        ReaderError::NotFound | ReaderError::Audience => XrpcError::NotFound,
        ReaderError::ConsentRequired => consent_required(),
        _ => unavailable(),
    }
}

fn pds_error(error: &PdsError) -> XrpcError {
    match error {
        PdsError::Session => XrpcError::AuthRequired,
        PdsError::SpaceReadConsent | PdsError::PrivatePostConsent => consent_required(),
        PdsError::PrivatePostConflict => conflict(),
        _ => unavailable(),
    }
}

fn consent_required() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "ConsentRequired",
        message: "Approve posting in this scene before continuing the same attempt.".into(),
    }
}

fn conflict() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "PrivatePostConflict",
        message: "This attempt no longer matches the original post. No replacement was sent.".into(),
    }
}

pub(crate) fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "Unavailable",
        message: "This attempt could not be confirmed. Check it again before starting another post.".into(),
    }
}
