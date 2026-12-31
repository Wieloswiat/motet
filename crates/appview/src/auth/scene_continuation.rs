//! A short-lived same-cookie choice, not a grant, reader verdict, or post intent.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use axum::Extension;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::login;
use super::private_consent::{ConsentError, Intent, PendingConsent, covers};
use super::store::{SceneSlot, Session, SessionRef, StoreError};
use super::{CallbackQuery, Error, Server, generate_state, login_cookie_name, no_store, set_cookie, unique_cookie};
use crate::auth::pds::Grant;
use crate::private_spaces::credential::SceneSelection;

pub(super) const CALLBACK: &str = "/oauth/member-scene-consent/callback";
pub(super) const PREFIX: &str = "ms1-";
const OPEN_WINDOW: Duration = Duration::from_secs(120);
const CONSENT_WINDOW: Duration = Duration::from_secs(120);

/// Whether this router actually dispatches the controlled post procedure.
#[derive(Clone, Copy)]
pub(crate) enum Posting {
    Unavailable,
    Mounted,
}

impl Posting {
    pub(crate) const fn available(self) -> bool {
        matches!(self, Self::Mounted)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(crate) enum Purpose {
    Read,
    Post,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub(crate) enum Phase {
    Opening,
    Selected,
    Authorizing,
    Ready,
    Denied,
    Retry,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stamp {
    pub id: Uuid,
    pub purpose: Purpose,
    pub status: Phase,
}

impl Stamp {
    fn new(purpose: Purpose, status: Phase) -> Self {
        Self {
            id: Uuid::new_v4(),
            purpose,
            status,
        }
    }
    fn at(self, status: Phase) -> Self {
        Self { status, ..self }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum SceneUse {
    Read,
    /// Posting consent also covers saving a draft without publishing it.
    Post,
    /// A new author record additionally requires a live suspension check.
    Publish,
}

#[derive(Clone, Copy)]
enum SceneCheck {
    Start,
    Recheck,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ContinuationError {
    #[error("a live same-origin browser session is required")]
    Session,
    #[error("members scene continuation is not available for this account")]
    Unsupported,
    #[error("the selected scene needs exact consent")]
    ConsentRequired,
    #[error("the displayed choice has expired or changed")]
    Gone,
    #[error("the browser session already has another choice")]
    InUse,
    #[error("the private scene continuation is temporarily unavailable")]
    Unavailable,
}

impl From<StoreError> for ContinuationError {
    fn from(_: StoreError) -> Self {
        Self::Unavailable
    }
}

impl From<ConsentError> for ContinuationError {
    fn from(error: ConsentError) -> Self {
        match error {
            ConsentError::Session => Self::Session,
            ConsentError::Unsupported => Self::Unsupported,
            ConsentError::Unavailable => Self::Unavailable,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Choice {
    owner: String,
    provider: String,
    target: Target,
}

#[derive(Serialize, Deserialize)]
enum Target {
    Opening(Uuid),
    Selected {
        space: SpaceUri,
        generation: Option<Tid>,
        open_attempt: Option<Uuid>,
    },
}

/// Constructed only from a successfully unsealed, live choice for its original session.
pub(crate) struct RestoredSelection {
    session: SessionRef,
    space: SpaceUri,
    generation: Option<Tid>,
    deadline: Instant,
}

impl RestoredSelection {
    pub(crate) fn into_parts(self) -> (SessionRef, SpaceUri, Option<Tid>, Instant) {
        (self.session, self.space, self.generation, self.deadline)
    }
}

struct Browser<'a> {
    session: SessionRef,
    provider: &'a str,
    current: Session<Grant>,
}

impl Browser<'_> {
    fn choice(&self, target: Target) -> Choice {
        Choice {
            owner: self.current.grant.did.clone(),
            provider: self.provider.into(),
            target,
        }
    }

    fn accepts(&self, choice: &Choice) -> bool {
        choice.owner == self.current.grant.did && choice.provider == self.provider
    }
}

impl SceneSlot {
    fn into_selection(self, session: SessionRef) -> Result<SceneSelection, ContinuationError> {
        let Target::Selected { space, generation, .. } = self.choice.target else {
            return Err(ContinuationError::Gone);
        };
        Ok(SceneSelection::from_continuation(RestoredSelection {
            session,
            space,
            generation,
            deadline: self.deadline,
        }))
    }
}

/// One reserved opener operation. Even if attaching fails, only its validated
/// tenor receipt—not the local slot—can establish that the scene opened.
pub(crate) struct Opening {
    session: SessionRef,
    attempt: Uuid,
    stamp: Stamp,
}

impl fmt::Debug for Opening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Opening").finish_non_exhaustive()
    }
}

pub(crate) struct ConsentStarted {
    pub pending: Stamp,
    pub authorize_url: Option<String>,
    pub cookie: Option<HeaderMap>,
}

#[derive(Serialize, Deserialize)]
struct PendingScene {
    pending: login::Pending,
    consent: PendingConsent,
    stamp: Stamp,
    nonce: Uuid,
}

impl Server {
    /// Register the controlled bridge only where its native callers were explicitly installed.
    pub fn with_member_scene_continuation(mut self: Arc<Self>) -> anyhow::Result<Arc<Self>> {
        anyhow::ensure!(self.private_consent_enabled(), "configure private consent first");
        Arc::get_mut(&mut self)
            .ok_or_else(|| anyhow::anyhow!("configure scene continuation before sharing"))?
            .member_scene_continuation = true;
        Ok(self)
    }

    #[must_use]
    pub const fn member_scene_continuation_enabled(&self) -> bool {
        self.member_scene_continuation
    }

    async fn scene_browser<'a>(&'a self, headers: &HeaderMap) -> Result<Browser<'a>, ContinuationError> {
        if !self.member_scene_continuation_enabled() {
            return Err(ContinuationError::Unsupported);
        }
        let (config, session, current) = self.approved_owner_grant(headers, None).await?;
        Ok(Browser {
            session,
            provider: config.provider(),
            current,
        })
    }

    async fn slot(&self, browser: &Browser<'_>) -> Result<Option<SceneSlot>, ContinuationError> {
        let slot = self.store.scene_slot(&browser.session).await?;
        if slot.as_ref().is_some_and(|slot| !browser.accepts(&slot.choice)) {
            return Err(ContinuationError::Gone);
        }
        Ok(slot)
    }

    async fn exact_slot(&self, browser: &Browser<'_>, expected: Stamp) -> Result<SceneSlot, ContinuationError> {
        self.slot(browser)
            .await?
            .filter(|slot| slot.stamp == expected)
            .ok_or(ContinuationError::Gone)
    }

    pub(crate) async fn scene_continuation_status(
        &self,
        headers: &HeaderMap,
    ) -> Result<Option<Stamp>, ContinuationError> {
        let browser = self.scene_browser(headers).await?;
        Ok(self.slot(&browser).await?.map(|slot| slot.stamp))
    }

    /// Check the same-origin actor before doing work to produce an actual roster hint.
    pub(crate) async fn scene_continuation_session(
        &self,
        headers: &HeaderMap,
    ) -> Result<SessionRef, ContinuationError> {
        Ok(self.scene_browser(headers).await?.session)
    }

    pub(crate) async fn select_roster_scene(
        &self,
        headers: &HeaderMap,
        selection: SceneSelection,
    ) -> Result<Stamp, ContinuationError> {
        let browser = self.scene_browser(headers).await?;
        let target = selected_target(&browser, &selection, None)?;
        let stamp = Stamp::new(Purpose::Read, Phase::Selected);
        if !self
            .store
            .begin_scene_slot(&browser.session, stamp, &browser.choice(target), selection.deadline())
            .await?
        {
            return Err(ContinuationError::InUse);
        }
        Ok(stamp)
    }

    /// Claim before contacting tenor. Only the exact original opener may retry its claim.
    pub(crate) async fn claim_scene_open(
        &self,
        headers: &HeaderMap,
        attempt: Uuid,
        continuation_id: Option<Uuid>,
    ) -> Result<Opening, ContinuationError> {
        let browser = self.scene_browser(headers).await?;
        // A tab may still hold a different attempt after cancellation. A recovery
        // must never claim a new slot, even if the displayed request expired.
        let stamp = if let Some(id) = continuation_id {
            let expected = Stamp {
                id,
                purpose: Purpose::Read,
                status: Phase::Opening,
            };
            let slot = self.exact_slot(&browser, expected).await?;
            if !matches!(slot.choice.target, Target::Opening(original) if original == attempt) {
                return Err(ContinuationError::Gone);
            }
            expected
        } else if let Some(slot) = self.slot(&browser).await? {
            let same = match slot.choice.target {
                Target::Opening(original) => original == attempt,
                Target::Selected { open_attempt, .. } => open_attempt == Some(attempt),
            };
            if !same {
                return Err(ContinuationError::InUse);
            }
            slot.stamp
        } else {
            let stamp = Stamp::new(Purpose::Read, Phase::Opening);
            let target = browser.choice(Target::Opening(attempt));
            if !self
                .store
                .begin_scene_slot(&browser.session, stamp, &target, Instant::now() + OPEN_WINDOW)
                .await?
            {
                return Err(ContinuationError::InUse);
            }
            stamp
        };
        Ok(Opening {
            session: browser.session,
            attempt,
            stamp,
        })
    }

    pub(crate) async fn attach_opened_scene(
        &self,
        headers: &HeaderMap,
        opening: Opening,
        selection: SceneSelection,
    ) -> Result<Stamp, ContinuationError> {
        let browser = self.scene_browser(headers).await?;
        if opening.session != browser.session {
            return Err(ContinuationError::Gone);
        }
        let desired = selected_target(&browser, &selection, Some(opening.attempt))?;
        let slot = self
            .slot(&browser)
            .await?
            .filter(|slot| slot.stamp.id == opening.stamp.id)
            .ok_or(ContinuationError::Gone)?;
        if let Some(selected) = matching_open(&slot, &desired) {
            return Ok(selected);
        }
        if slot.stamp != opening.stamp
            || !matches!(slot.choice.target, Target::Opening(attempt) if attempt == opening.attempt)
        {
            return Err(ContinuationError::Gone);
        }
        let next = slot.stamp.at(Phase::Selected);
        let choice = browser.choice(desired);
        if !self
            .store
            .replace_scene_slot(&browser.session, slot.stamp, next, &choice, selection.deadline())
            .await?
        {
            return self
                .slot(&browser)
                .await?
                .filter(|slot| slot.stamp.id == opening.stamp.id)
                .and_then(|slot| matching_open(&slot, &choice.target))
                .ok_or(ContinuationError::Gone);
        }
        Ok(next)
    }

    pub(crate) async fn cancel_scene_continuation(
        &self,
        headers: &HeaderMap,
        expected: Stamp,
    ) -> Result<(), ContinuationError> {
        let browser = self.scene_browser(headers).await?;
        let slot = self.exact_slot(&browser, expected).await?;
        if self.store.cancel_scene_slot(&browser.session, slot.stamp).await? {
            Ok(())
        } else {
            Err(ContinuationError::Gone)
        }
    }

    pub(crate) async fn prepare_scene_post(
        &self,
        headers: &HeaderMap,
        expected: Stamp,
        posting: Posting,
    ) -> Result<Stamp, ContinuationError> {
        if !posting.available() {
            return Err(ContinuationError::Unsupported);
        }
        if expected.purpose != Purpose::Read || expected.status != Phase::Ready {
            return Err(ContinuationError::Gone);
        }
        let browser = self.scene_browser(headers).await?;
        let slot = self.exact_slot(&browser, expected).await?;
        let next = Stamp::new(Purpose::Post, Phase::Selected);
        if !self
            .store
            .replace_scene_slot(&browser.session, expected, next, &slot.choice, slot.deadline)
            .await?
        {
            return Err(ContinuationError::Gone);
        }
        Ok(next)
    }

    pub(crate) async fn consent_scene_choice(
        &self,
        headers: &HeaderMap,
        expected: Stamp,
        posting: Posting,
    ) -> Result<ConsentStarted, ContinuationError> {
        if expected.purpose == Purpose::Post && !posting.available() {
            return Err(ContinuationError::Unsupported);
        }
        if expected.status != Phase::Selected {
            return Err(ContinuationError::Gone);
        }
        let browser = self.scene_browser(headers).await?;
        let slot = self.exact_slot(&browser, expected).await?;
        let deadline = slot.deadline;
        let selection = slot.into_selection(browser.session)?;
        let intent = Intent::for_scene_selection(&selection, expected.id, expected.purpose == Purpose::Post)
            .ok_or(ContinuationError::Gone)?;
        let requested = self.wanted_scene_scope(&intent, &browser.current.grant.scope)?;
        let generation = browser.current.generation;
        if covers(&browser.current.grant, &requested) {
            if !self
                .store
                .mark_scene_slot(&browser.session, expected, None, Phase::Ready, None, generation)
                .await?
            {
                return Err(ContinuationError::Gone);
            }
            return Ok(ConsentStarted {
                pending: expected.at(Phase::Ready),
                authorize_url: None,
                cookie: None,
            });
        }
        let nonce = Uuid::new_v4();
        let awaiting = expected.at(Phase::Authorizing);
        if !self
            .store
            .mark_scene_slot(
                &browser.session,
                expected,
                None,
                Phase::Authorizing,
                Some(nonce),
                generation,
            )
            .await?
        {
            return Err(ContinuationError::Gone);
        }
        let redirect_uri = format!("{}{CALLBACK}", self.origin);
        let session = browser.session;
        let started = self
            .start_scoped_consent(browser.current, intent, requested, &redirect_uri, PREFIX)
            .await;
        let result = match started {
            Ok((started, consent)) => {
                self.stage_scene_callback(&session, awaiting, nonce, started, consent, deadline)
                    .await
            }
            Err(error) => Err(error.into()),
        };
        if result.is_err() {
            let _ = self
                .store
                .mark_scene_slot(&session, awaiting, Some(nonce), Phase::Retry, None, generation)
                .await;
        }
        result
    }

    async fn stage_scene_callback(
        &self,
        session: &SessionRef,
        stamp: Stamp,
        nonce: Uuid,
        started: login::Started,
        consent: PendingConsent,
        deadline: Instant,
    ) -> Result<ConsentStarted, ContinuationError> {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(ContinuationError::Gone);
        };
        let seconds = i64::try_from(remaining.min(CONSENT_WINDOW).as_secs()).map_err(|_| ContinuationError::Gone)?;
        if seconds == 0 {
            return Err(ContinuationError::Gone);
        }
        let name = login_cookie_name(&started.state).map_err(|_| ContinuationError::Unavailable)?;
        let binding = generate_state();
        let expiry = chrono::Utc::now() + chrono::Duration::seconds(seconds);
        self.store
            .store_scene_pending(
                &started.state,
                session,
                &binding,
                &PendingScene {
                    pending: started.pending,
                    consent,
                    stamp,
                    nonce,
                },
                expiry,
            )
            .await?;
        let mut response = ().into_response();
        set_cookie(&mut response, &name, &binding, seconds).map_err(|_| ContinuationError::Unavailable)?;
        Ok(ConsentStarted {
            pending: stamp,
            authorize_url: Some(started.location),
            cookie: Some(response.headers().clone()),
        })
    }

    /// Renew an expiring access token only to start work on the current choice.
    pub(crate) async fn begin_scene_use(
        &self,
        headers: &HeaderMap,
        id: Uuid,
        usage: SceneUse,
    ) -> Result<SceneSelection, ContinuationError> {
        self.check_scene_continuation(headers, id, usage, SceneCheck::Start)
            .await
    }

    /// Recheck before dispatch or release without renewing the grant.
    pub(crate) async fn resolve_scene_continuation(
        &self,
        headers: &HeaderMap,
        id: Uuid,
        usage: SceneUse,
    ) -> Result<SceneSelection, ContinuationError> {
        self.check_scene_continuation(headers, id, usage, SceneCheck::Recheck)
            .await
    }

    async fn check_scene_continuation(
        &self,
        headers: &HeaderMap,
        id: Uuid,
        usage: SceneUse,
        check: SceneCheck,
    ) -> Result<SceneSelection, ContinuationError> {
        let browser = self.scene_browser(headers).await?;
        let slot = self
            .slot(&browser)
            .await?
            .filter(|slot| {
                slot.stamp.id == id
                    && slot.stamp.status == Phase::Ready
                    && (matches!(usage, SceneUse::Read) || slot.stamp.purpose == Purpose::Post)
            })
            .ok_or(ContinuationError::Gone)?;
        let stamp = slot.stamp;
        let selection = slot.into_selection(browser.session)?;
        let intent = Intent::for_scene_selection(&selection, id, !matches!(usage, SceneUse::Read))
            .ok_or(ContinuationError::Gone)?;
        // A writer can outlast the access token. Never renew a grant to release
        // work staged under an earlier one. The PDS may narrow the replacement.
        let grant = &browser.current.grant;
        if matches!(check, SceneCheck::Start) && grant.scene_refresh_due() {
            let requested = self.wanted_scene_scope(&intent, &grant.scope)?;
            if !grant.has_scopes(&requested) {
                return Err(ContinuationError::ConsentRequired);
            }
            self.refresh_scene_grant(&browser.session).await?;
        }
        let live = self.scene_browser(headers).await?;
        let wanted = self.wanted_scene_scope(&intent, &live.current.grant.scope)?;
        if live.session != browser.session || !covers(&live.current.grant, &wanted) {
            return Err(ContinuationError::ConsentRequired);
        }
        self.exact_slot(&live, stamp).await?;
        Ok(selection)
    }
}

fn matching_open(slot: &SceneSlot, desired: &Target) -> Option<Stamp> {
    match (&slot.choice.target, desired) {
        (
            Target::Selected {
                space,
                generation,
                open_attempt: Some(attempt),
            },
            Target::Selected {
                space: received,
                generation: received_gen,
                open_attempt: Some(original),
            },
        ) if space == received && generation == received_gen && attempt == original => Some(slot.stamp),
        _ => None,
    }
}

fn selected_target(
    browser: &Browser<'_>,
    selection: &SceneSelection,
    open_attempt: Option<Uuid>,
) -> Result<Target, ContinuationError> {
    let (owner, space, generation) = selection.consent_target().ok_or(ContinuationError::Gone)?;
    if owner != browser.session {
        return Err(ContinuationError::Gone);
    }
    Ok(Target::Selected {
        space: space.clone(),
        generation,
        open_attempt,
    })
}

/// OAuth callback: record an advisory and install only an exact current scoped
/// grant. No roster or scene read, opener, post intent, or publisher runs here.
pub(super) async fn callback(
    State(server): State<Arc<Server>>,
    Extension(posting): Extension<Posting>,
    Query(query): Query<CallbackQuery>,
    headers: HeaderMap,
) -> Response {
    no_store(match finish(&server, query, &headers, posting).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    })
}

async fn finish(
    server: &Server,
    query: CallbackQuery,
    headers: &HeaderMap,
    posting: Posting,
) -> Result<Response, Error> {
    if !server.member_scene_continuation_enabled()
        || !query.state.starts_with(PREFIX)
        || headers.contains_key(header::AUTHORIZATION)
    {
        return Err(Error::Invalid);
    }
    let name = login_cookie_name(&query.state)?;
    let binding = unique_cookie(headers, &name)
        .map_err(|()| Error::Invalid)?
        .ok_or(Error::Invalid)?;
    let (secret, _) = server.browser_session(headers).await?;
    let session = SessionRef::from_cookie(secret).ok_or(Error::Invalid)?;
    let pending = server
        .store
        .consume_scene_pending::<PendingScene>(&query.state, &session, binding)
        .await
        .map_err(|_| Error::Internal)?
        .ok_or(Error::Invalid)?;
    if !pending.consent.callback_matches(&session, &query.iss) {
        return Err(Error::Invalid);
    }
    let status = callback_status(server, session, &query, pending, posting).await;
    let mut response = Redirect::to(match status {
        Phase::Ready => "/play/continue?consent=granted",
        Phase::Denied => "/play/continue?consent=denied",
        _ => "/play/continue?consent=retry",
    })
    .into_response();
    set_cookie(&mut response, &name, "", 0)?;
    Ok(response)
}

async fn callback_status(
    server: &Server,
    session: SessionRef,
    query: &CallbackQuery,
    pending: PendingScene,
    posting: Posting,
) -> Phase {
    let PendingScene {
        pending,
        consent,
        stamp,
        nonce,
    } = pending;
    let result = server.store.scene_slot(&session).await;
    if !result.is_ok_and(|slot| slot.is_some_and(|slot| slot.stamp == stamp && slot.authorization == Some(nonce))) {
        return Phase::Retry;
    }
    let generation = consent.generation();
    // A read-only replica can acknowledge a losing Post callback, never install its grant.
    let posting_refused = stamp.purpose == Purpose::Post && !posting.available();
    if !posting_refused && let (Some(code), None) = (&query.code, &query.error) {
        let redirect_uri = format!("{}{CALLBACK}", server.origin);
        if let Some(grant) = server
            .verified_consent_candidate(session, &consent, pending, code, &query.state, &redirect_uri)
            .await
            && server
                .store
                .install_scene_consent(&session, stamp, nonce, generation, &grant)
                .await
                .is_ok_and(|ok| ok)
        {
            return Phase::Ready;
        }
    }
    let status = if !posting_refused && query.code.is_none() && query.error.as_deref() == Some("access_denied") {
        Phase::Denied
    } else {
        Phase::Retry
    };
    if server
        .store
        .mark_scene_slot(&session, stamp, Some(nonce), status, None, generation)
        .await
        .is_ok_and(|ok| ok)
    {
        status
    } else {
        Phase::Retry
    }
}

#[cfg(test)]
#[path = "scene_continuation/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "scene_continuation/posting_tests.rs"]
mod posting_tests;
