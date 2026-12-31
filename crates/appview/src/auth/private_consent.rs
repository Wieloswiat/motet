//! Explicit same-account PDS consent for World setup or private play.
//!
//! Prepare can request only the reserve RPC because the World DID is not known
//! yet. Once the owner has signed the reservation, management adds the exact
//! members Space and private create/open RPCs. An actual opened scene supplies
//! its own key for narrower read/write consent; reentry needs no create RPC.
//! Recovering a receipt is a separate, one-use approval, never a creation.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use anyhow::{Context as _, ensure};
use atproto_identity::resolve::{InputType, parse_input};
use atproto_space::SpaceUri;
use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::Url;
use uuid::Uuid;

use super::login::{self, SCOPE};
use super::pds::{
    Grant, PdsError, REFRESH_MARGIN_SECS, exact_space_post_scope, exact_space_read_scope, space_delegation,
    validate_endpoint,
};
use super::{
    CallbackQuery, Error, Server, SessionRef, login_cookie_name, no_store, set_cookie, stage_login, trusted_origin,
    unique_cookie,
};
use crate::private_spaces::credential::SceneSelection;

#[path = "private_consent/open_scene.rs"]
mod open_scene;
#[path = "private_consent/receipt.rs"]
mod receipt;

use receipt::{LOOKUP_RECEIPT, ReceiptBinding};
pub use receipt::{ReceiptLookup, ReceiptToken};

pub(super) const CALLBACK: &str = "/oauth/private-consent/callback";
pub(super) const STATE_PREFIX: &str = "private_";

const MEMBERS: &str = "group.opensocial.members";
const SCENE: &str = motet_lexicons::at_motet_pilot_space_membersscene::NSID;
const POST: &str = "at.motet.pilot.post";
const RESERVE_WORLD: &str = "at.motet.pilot.tenor.reserveMembersWorld";
const CREATE_WORLD: &str = "at.motet.pilot.tenor.createMembersWorld";
const OPEN_SCENE: &str = "at.motet.pilot.play.openMembersScene";
const CHECK_READER: &str = "at.motet.pilot.tenor.checkReaderAccess";

// World creation addresses the configured host, not a World DID service.
struct CreationAudience(String);

impl CreationAudience {
    fn parse(did: &str) -> anyhow::Result<Self> {
        ensure!(
            !did.contains('#')
                && matches!(parse_input(did), Ok(InputType::Plc(parsed) | InputType::Web(parsed)) if parsed == did),
            "private World creation needs the bare tenor host DID"
        );
        Ok(Self(did.to_owned()))
    }
}

/// Opt-in to one operator-verified personal PDS with the pinned Spaces support.
/// Neither a browser parameter nor ordinary account signup sets this allowlist.
pub(super) struct Config {
    provider: String,
    tenor_audience: CreationAudience,
    reserve: String,
    create: String,
    receipt: String,
}

impl Config {
    pub(super) fn provider(&self) -> &str {
        &self.provider
    }

    fn accepts(&self, grant: &Grant) -> bool {
        grant.pds == self.provider && grant.issuer == self.provider
    }

    pub(super) fn metadata_scope(&self) -> String {
        format!(
            "{SCOPE} {} {} {} rpc:{OPEN_SCENE}?aud=* rpc:{CHECK_READER}?aud=* \
             space:{MEMBERS}?authority=*&skey=self&action=read \
             space:{SCENE}?authority=*&skey=*&action=read \
             space:{SCENE}?authority=*&skey=*&action=create&collection={POST}",
            self.reserve, self.create, self.receipt,
        )
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OwnerResume {
    Play,
}

#[derive(Serialize, Deserialize)]
enum Target {
    Prepare,
    Manage {
        space: SpaceUri,
        reservation: String,
    },
    OwnerReentry(SpaceUri),
    PlayReentry(SpaceUri),
    DelegateOpen(SpaceUri),
    Receipt(ReceiptBinding),
    Roster(SpaceUri),
    Scene {
        space: SpaceUri,
        generation: Option<String>,
        write: bool,
    },
}

/// A server-side private consent continuation.
///
/// The trusted producer binds the live browser session and a server-selected
/// target. The roster intent needs no creation or scene receipt.
pub struct Intent {
    owner: SessionRef,
    attempt: Uuid,
    target: Target,
}

impl fmt::Debug for Intent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Intent").finish_non_exhaustive()
    }
}

impl Intent {
    /// A signed-in owner is explicitly starting a private World reservation.
    #[must_use]
    pub const fn prepare(owner: SessionRef, attempt: Uuid) -> Self {
        Self {
            owner,
            attempt,
            target: Target::Prepare,
        }
    }

    /// Use the DID computed from the exact owner-signed verified reservation.
    #[must_use]
    pub fn from_reserved_world(owner: SessionRef, attempt: Uuid, reservation: &str, signed_did: &str) -> Option<Self> {
        if !valid_reservation(reservation) {
            return None;
        }
        Some(Self {
            owner,
            attempt,
            target: Target::Manage {
                space: members(signed_did)?,
                reservation: reservation.to_owned(),
            },
        })
    }

    /// Re-enter an already created World identified by a trusted receipt.
    /// A receipt does not establish a current World role or read grant.
    #[must_use]
    pub(crate) fn from_created_world(
        owner: SessionRef,
        attempt: Uuid,
        world: &str,
        resume: Option<OwnerResume>,
    ) -> Option<Self> {
        let space = members(world)?;
        let target = match resume {
            None => Target::OwnerReentry(space),
            Some(OwnerResume::Play) => Target::PlayReentry(space),
        };
        Some(Self { owner, attempt, target })
    }

    /// Select a known World for roster-only consent. The DID is not membership.
    #[must_use]
    pub(crate) fn for_member_roster(session: SessionRef, world: &str) -> Option<Self> {
        Some(Self {
            owner: session,
            attempt: Uuid::new_v4(),
            target: Target::Roster(members(world)?),
        })
    }

    /// Request exact read (and only on explicit post intent, create) for a validated scene.
    #[must_use]
    pub fn for_scene_selection(selection: &SceneSelection, attempt: Uuid, write: bool) -> Option<Self> {
        let (owner, space, generation) = selection.consent_target()?;
        Some(Self {
            owner,
            attempt,
            target: Target::Scene {
                space: space.clone(),
                generation: generation.map(|generation| generation.encode()),
                write,
            },
        })
    }
}

fn valid_reservation(reservation: &str) -> bool {
    reservation.len() == 43
        && reservation
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn world_did(value: &str) -> bool {
    matches!(parse_input(value), Ok(InputType::Plc(did)) if did == value)
}

fn members(world: &str) -> Option<SpaceUri> {
    if !world_did(world) {
        return None;
    }
    format!("at:space/{world}/{MEMBERS}/self").parse().ok()
}

impl Target {
    fn scope(&self, config: &Config, current: &str) -> String {
        let private = match self {
            Self::Prepare => &config.reserve,
            Self::Manage { space, .. } => &format!("{} {}", management_scope(&space.space_did), config.create),
            Self::OwnerReentry(space) | Self::PlayReentry(space) => &management_scope(&space.space_did),
            Self::DelegateOpen(space) => &format!(
                "{} {}",
                delegate_open_rpc(&space.space_did),
                exact_space_read_scope(space)
            ),
            Self::Receipt(_) => &config.receipt,
            Self::Roster(space)
            | Self::Scene {
                space, write: false, ..
            } => &exact_space_read_scope(space),
            Self::Scene { space, write: true, .. } => {
                &format!("{} {}", exact_space_read_scope(space), exact_space_post_scope(space))
            }
        };
        login::replacement_scope(current, private)
    }

    fn space(&self) -> Option<&SpaceUri> {
        match self {
            Self::Prepare | Self::Receipt(_) => None,
            Self::Manage { space, .. }
            | Self::OwnerReentry(space)
            | Self::PlayReentry(space)
            | Self::DelegateOpen(space)
            | Self::Roster(space)
            | Self::Scene { space, .. } => Some(space),
        }
    }

    fn matches_owner(&self, config: &Config, grant: &Grant) -> bool {
        match self {
            Self::Receipt(binding) => binding.matches_owner(&config.tenor_audience, &grant.did),
            _ => true,
        }
    }

    fn resume(&self, origin: &str, attempt: Uuid, status: &str) -> Result<Url, Error> {
        let path = match self {
            Self::Prepare | Self::Manage { .. } | Self::OwnerReentry(_) | Self::Receipt(_) => "/new-world",
            Self::Scene { .. } | Self::Roster(_) | Self::PlayReentry(_) | Self::DelegateOpen(_) => "/play/continue",
        };
        let mut resume = Url::parse(origin)
            .and_then(|url| url.join(path))
            .map_err(|_| Error::Internal)?;
        // Neither the creation receipt nor a request to open a scene belongs in a play URL.
        if matches!(
            self,
            Self::Prepare | Self::Manage { .. } | Self::OwnerReentry(_) | Self::Roster(_)
        ) {
            resume
                .query_pairs_mut()
                .append_pair("consentAttempt", &attempt.to_string());
        }
        resume.query_pairs_mut().append_pair("consent", status);
        Ok(resume)
    }
}

fn delegate_open_rpc(world: &str) -> String {
    format!("rpc:{OPEN_SCENE}?aud={world}%23motet_tenor")
}

fn management_scope(world: &str) -> String {
    format!("rpc:{OPEN_SCENE}?aud=* rpc:{CHECK_READER}?aud=* space:{MEMBERS}?authority={world}&skey=self&action=read")
}

// An ordinary login or refresh can also return Space scopes. Only a verified
// roster callback seals this marker. Replacing the Grant drops it; switching
// accounts advances the generation even if the player switches back.
#[derive(Serialize, Deserialize)]
struct RosterReturn {
    attempt: Uuid,
    generation: i64,
    world: String,
}

impl RosterReturn {
    fn matches_scope(&self, config: &Config, scope: &str) -> bool {
        let Some(space) = members(&self.world) else {
            return false;
        };
        single_space(scope) && exact_grant(scope, &Target::Roster(space).scope(config, scope))
    }
}

#[derive(Serialize)]
struct RosterGrant<'a> {
    #[serde(flatten)]
    grant: &'a Grant,
    roster_return: RosterReturn,
}

impl<'a> RosterGrant<'a> {
    fn approved(grant: &'a Grant, space: &SpaceUri, attempt: Uuid, previous: i64) -> Option<Self> {
        if !single_space(&grant.scope) {
            return None;
        }
        Some(Self {
            grant,
            roster_return: RosterReturn {
                attempt,
                generation: previous.checked_add(1)?,
                world: space.space_did.clone(),
            },
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct PendingConsent {
    owner: Vec<u8>,
    generation: i64,
    did: String,
    pds: String,
    issuer: String,
    attempt: Uuid,
    target: Target,
    requested: String,
}

// Keep legacy login's required return_to absent. A pre-upgrade AppView must
// not deserialize a private continuation as authorization to replace login.
#[derive(Serialize, Deserialize)]
struct PendingPrivate {
    pending: login::Pending,
    consent: PendingConsent,
}

fn scope_set(scope: &str) -> BTreeSet<&str> {
    scope.split_ascii_whitespace().collect()
}

fn single_space(scope: &str) -> bool {
    scope
        .split_ascii_whitespace()
        .filter(|token| token.starts_with("space:"))
        .count()
        == 1
}

fn exact_grant(returned: &str, requested: &str) -> bool {
    scope_set(returned) == scope_set(requested)
}

impl Grant {
    pub(super) fn scene_refresh_due(&self) -> bool {
        self.expires_at <= Utc::now().timestamp().saturating_add(REFRESH_MARGIN_SECS)
    }

    // Expiry can be repaired. A missing permission needs new consent instead.
    pub(super) fn has_scopes(&self, requested: &str) -> bool {
        let granted = scope_set(&self.scope);
        requested.split_ascii_whitespace().all(|scope| granted.contains(scope))
    }
}

pub(super) fn covers(grant: &Grant, requested: &str) -> bool {
    grant.expires_at > Utc::now().timestamp() && grant.has_scopes(requested)
}

/// Why an explicit consent start could not be made. No provider data escapes.
#[derive(Debug, thiserror::Error)]
pub enum ConsentError {
    #[error("private consent is unavailable for this account provider")]
    Unsupported,
    #[error("the same authenticated owner session is required")]
    Session,
    #[error("private consent could not be started")]
    Unavailable,
}

/// A short-lived token for immediate dispatch to the configured tenor.
pub struct CreationToken(String);

impl fmt::Debug for CreationToken {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("CreationToken").finish_non_exhaustive()
    }
}

impl CreationToken {
    /// Consume the wrapper when sending this token on the one trusted request.
    #[must_use]
    pub fn into_bearer(self) -> String {
        self.0
    }
}

impl Server {
    pub(super) async fn refresh_scene_grant(&self, session: &SessionRef) -> Result<(), ConsentError> {
        self.pds.fresh_grant(session).await.map_err(|error| match error {
            PdsError::Session => ConsentError::Session,
            _ => ConsentError::Unavailable,
        })?;
        Ok(())
    }

    /// Enable the private scope ceiling only for one configured PDS/AS origin.
    ///
    /// Pass the default creation target's bare host DID, not a World service
    /// audience. Configure before sharing the server with request tasks.
    pub fn with_private_consent(
        mut self: Arc<Self>,
        provider: &str,
        tenor_audience: &str,
    ) -> anyhow::Result<Arc<Self>> {
        let provider = validate_endpoint(self.pds.private_space_fetcher(), provider)?;
        ensure!(provider.path() == "/", "private consent provider must be an origin");
        let tenor_audience = CreationAudience::parse(tenor_audience)?;
        let encoded = url::form_urlencoded::byte_serialize(tenor_audience.0.as_bytes()).collect::<String>();
        let config = Config {
            provider: provider.origin().ascii_serialization(),
            tenor_audience,
            reserve: format!("rpc:{RESERVE_WORLD}?aud={encoded}"),
            create: format!("rpc:{CREATE_WORLD}?aud={encoded}"),
            receipt: format!("rpc:{LOOKUP_RECEIPT}?aud={encoded}"),
        };
        Arc::get_mut(&mut self)
            .context("configure private consent before sharing the auth server")?
            .private_consent = Some(config);
        Ok(self)
    }

    /// Start a real permission request, or omit `authorizeUrl` if the same
    /// live owner grant already covers the trusted continuation.
    /// Does not finish a World or perform any scene operation.
    pub async fn start_private_consent(&self, headers: &HeaderMap, intent: Intent) -> Result<Response, ConsentError> {
        let (config, current) = self.bound_owner_grant(headers, &intent).await?;
        let requested = intent.target.scope(config, &current.grant.scope);
        if !matches!(intent.target, Target::Receipt(_)) && covers(&current.grant, &requested) {
            return Ok(no_store(Json(json!({})).into_response()));
        }
        self.request_private_consent(current, intent, requested).await
    }

    async fn request_private_consent(
        &self,
        current: super::store::Session<Grant>,
        intent: Intent,
        requested: String,
    ) -> Result<Response, ConsentError> {
        let (started, consent) = self
            .start_scoped_consent(
                current,
                intent,
                requested,
                &format!("{}{CALLBACK}", self.origin),
                STATE_PREFIX,
            )
            .await?;
        stage_login(self, started, |pending| PendingPrivate { pending, consent })
            .await
            .map_err(|_| ConsentError::Unavailable)
    }

    pub(super) async fn start_scoped_consent(
        &self,
        current: super::store::Session<Grant>,
        intent: Intent,
        requested: String,
        redirect_uri: &str,
        state_prefix: &str,
    ) -> Result<(login::Started, PendingConsent), ConsentError> {
        let grant = current.grant;
        let started = self
            .client
            .start(login::Start::Reconsent {
                did: &grant.did,
                pds: &grant.pds,
                issuer: &grant.issuer,
                scope: &requested,
                redirect_uri,
                state_prefix,
            })
            .await
            .map_err(|_| ConsentError::Unavailable)?;
        let consent = PendingConsent {
            owner: intent.owner.as_bytes().to_vec(),
            generation: current.generation,
            did: grant.did,
            pds: grant.pds,
            issuer: grant.issuer,
            attempt: intent.attempt,
            target: intent.target,
            requested,
        };
        Ok((started, consent))
    }

    pub(super) fn wanted_scene_scope(&self, intent: &Intent, current: &str) -> Result<String, ConsentError> {
        let config = self.private_consent.as_ref().ok_or(ConsentError::Unsupported)?;
        Ok(intent.target.scope(config, current))
    }

    /// Check consent for a trusted continuation without starting PAR or finalizing anything.
    /// A successful check alone is not a World membership or management decision.
    pub async fn private_consent_ready(&self, headers: &HeaderMap, intent: &Intent) -> Result<bool, ConsentError> {
        Ok(self.checked_owner_grant(headers, intent).await?.is_some())
    }

    /// Check the exact reservation intent and obtain its matching tenor token.
    ///
    /// Dispatch immediately for the stored reservation. The final session check
    /// cannot revoke a token already handed to an external request.
    pub async fn private_creation_token(
        &self,
        headers: &HeaderMap,
        intent: &Intent,
    ) -> Result<Option<CreationToken>, ConsentError> {
        let method = match intent.target {
            Target::Prepare => RESERVE_WORLD,
            Target::Manage { .. } => CREATE_WORLD,
            Target::OwnerReentry(_)
            | Target::PlayReentry(_)
            | Target::DelegateOpen(_)
            | Target::Roster(_)
            | Target::Scene { .. }
            | Target::Receipt(_) => return Ok(None),
        };
        let Some((config, checked)) = self.checked_owner_grant(headers, intent).await? else {
            return Ok(None);
        };
        self.mint_private_host_token(headers, intent, config, &checked, method)
            .await
            .map(|token| token.map(CreationToken))
    }

    async fn mint_private_host_token(
        &self,
        headers: &HeaderMap,
        intent: &Intent,
        config: &Config,
        checked: &super::store::Session<Grant>,
        method: &str,
    ) -> Result<Option<String>, ConsentError> {
        let token = self
            .pds
            .service_token_from_grant(&checked.grant, &config.tenor_audience.0, method)
            .await
            .map_err(|_| ConsentError::Unavailable)?;
        let (_, live) = self.bound_owner_grant(headers, intent).await?;
        Ok((live.generation == checked.generation).then_some(token))
    }

    async fn checked_owner_grant(
        &self,
        headers: &HeaderMap,
        intent: &Intent,
    ) -> Result<Option<(&Config, super::store::Session<Grant>)>, ConsentError> {
        let (config, current) = self.bound_owner_grant(headers, intent).await?;
        if !covers(&current.grant, &intent.target.scope(config, &current.grant.scope)) {
            return Ok(None);
        }
        if let Some(space) = intent.target.space()
            && !self.verify_candidate_read(&current.grant, space).await
        {
            return Ok(None);
        }
        let (_, live) = self.bound_owner_grant(headers, intent).await?;
        Ok((live.generation == current.generation).then_some((config, current)))
    }

    /// Whether this AppView has the operator's private-consent backend enabled.
    #[must_use]
    pub const fn private_consent_enabled(&self) -> bool {
        self.private_consent.is_some()
    }

    /// Only the approved same-origin browser account can select a roster.
    /// A valid cookie and provider do not establish readership by themselves.
    pub(crate) async fn private_roster_session(
        &self,
        headers: &HeaderMap,
        did: &str,
    ) -> Result<SessionRef, ConsentError> {
        let (_, session, _) = self.roster_grant(headers, did).await?;
        Ok(session)
    }

    async fn roster_grant(
        &self,
        headers: &HeaderMap,
        did: &str,
    ) -> Result<(&Config, SessionRef, super::store::Session<Grant>), ConsentError> {
        if !self.members_world_read_is_same_origin(headers) {
            return Err(ConsentError::Session);
        }
        let config = self.private_consent.as_ref().ok_or(ConsentError::Unsupported)?;
        let (session, current) = self.stable_owner_grant(headers, None).await?;
        if current.grant.did != did || !config.accepts(&current.grant) {
            return Err(ConsentError::Session);
        }
        Ok((config, session, current))
    }

    /// Return a selector only. Reading the roster still needs fresh membership.
    pub(crate) async fn resume_member_roster(
        &self,
        headers: &HeaderMap,
        did: &str,
        attempt: Uuid,
    ) -> Result<Option<String>, ConsentError> {
        #[derive(Deserialize)]
        struct Marker {
            roster_return: Option<RosterReturn>,
        }

        let (config, owner, current) = self.roster_grant(headers, did).await?;
        let live = self
            .store
            .stable_session::<Marker>(&owner)
            .await
            .map_err(|_| ConsentError::Unavailable)?
            .ok_or(ConsentError::Session)?;
        let Some(marker) = live.grant.roster_return else {
            return Ok(None);
        };
        if live.generation != current.generation
            || marker.generation != live.generation
            || marker.attempt != attempt
            || current.grant.expires_at <= Utc::now().timestamp()
        {
            return Ok(None);
        }
        Ok(marker
            .matches_scope(config, &current.grant.scope)
            .then_some(marker.world))
    }

    /// Check the browser owner and return the configured PDS/AS origin pin.
    /// A binding permits staging a local attempt, not reserve or create.
    pub async fn private_creation_binding(&self, headers: &HeaderMap) -> Result<(SessionRef, &str), ConsentError> {
        let (config, owner, _) = self.approved_owner_grant(headers, None).await?;
        Ok((owner, &config.provider))
    }

    /// Bind an author journal lookup to a live session, without recovering a pending refresh.
    pub(crate) async fn private_post_binding(
        &self,
        headers: &HeaderMap,
        did: &str,
    ) -> Result<(SessionRef, &str), ConsentError> {
        let (config, session, current) = self.approved_owner_grant(headers, None).await?;
        if current.grant.did != did {
            return Err(ConsentError::Session);
        }
        Ok((session, &config.provider))
    }

    /// Read the opt-in for this browser account without refreshing or using its grant.
    pub(crate) async fn private_creation_capability(
        &self,
        headers: &HeaderMap,
        did: &str,
    ) -> Result<bool, ConsentError> {
        if !self.members_world_read_is_same_origin(headers) {
            return Err(ConsentError::Session);
        }
        let (_, current) = self.stable_owner_grant(headers, None).await?;
        if current.grant.did != did {
            return Err(ConsentError::Session);
        }
        Ok(self
            .private_consent
            .as_ref()
            .is_some_and(|config| config.accepts(&current.grant)))
    }

    async fn bound_owner_grant(
        &self,
        headers: &HeaderMap,
        intent: &Intent,
    ) -> Result<(&Config, super::store::Session<Grant>), ConsentError> {
        let (config, _, grant) = self.approved_owner_grant(headers, Some(intent.owner)).await?;
        if !intent.target.matches_owner(config, &grant.grant) {
            return Err(ConsentError::Session);
        }
        Ok((config, grant))
    }

    pub(super) async fn approved_owner_grant(
        &self,
        headers: &HeaderMap,
        expected: Option<SessionRef>,
    ) -> Result<(&Config, SessionRef, super::store::Session<Grant>), ConsentError> {
        let config = self.private_consent.as_ref().ok_or(ConsentError::Unsupported)?;
        if !trusted_origin(headers, &self.origin) {
            return Err(ConsentError::Session);
        }
        let (owner, current) = self.stable_owner_grant(headers, expected).await?;
        if !config.accepts(&current.grant) {
            return Err(ConsentError::Unsupported);
        }
        Ok((config, owner, current))
    }

    async fn stable_owner_grant(
        &self,
        headers: &HeaderMap,
        expected: Option<SessionRef>,
    ) -> Result<(SessionRef, super::store::Session<Grant>), ConsentError> {
        let (secret, current) = self.browser_session(headers).await.map_err(|error| match error {
            Error::Internal => ConsentError::Unavailable,
            _ => ConsentError::Session,
        })?;
        let owner = SessionRef::from_cookie(secret).ok_or(ConsentError::Session)?;
        if expected.is_some_and(|expected| expected != owner) {
            return Err(ConsentError::Session);
        }
        Ok((owner, current))
    }

    async fn finish_private_consent(
        &self,
        pending: login::Pending,
        consent: PendingConsent,
        browser_session: &str,
        query: CallbackQuery,
        binding_cookie: &str,
    ) -> Result<Response, Error> {
        let reference = SessionRef::from_cookie(browser_session).ok_or(Error::Invalid)?;
        if reference.as_bytes() != consent.owner || query.iss != consent.issuer {
            return Err(Error::Invalid);
        }
        let (code, status) = match (query.code.as_deref(), query.error.as_deref()) {
            (Some(code), None) => (Some(code), "retry"),
            (None, Some("access_denied")) => (None, "denied"),
            (None, Some(_)) => (None, "retry"),
            _ => return Err(Error::Invalid),
        };
        let installed = if let Some(code) = code {
            self.verify_and_install_consent(reference, &consent, pending, code, &query.state)
                .await
        } else {
            false
        };
        let status = if installed { "granted" } else { status };
        let resume = consent.target.resume(&self.origin, consent.attempt, status)?;
        let mut response = Redirect::to(&resume[url::Position::BeforePath..]).into_response();
        set_cookie(&mut response, binding_cookie, "", 0)?;
        Ok(no_store(response))
    }

    async fn verify_and_install_consent(
        &self,
        reference: SessionRef,
        consent: &PendingConsent,
        pending: login::Pending,
        code: &str,
        state: &str,
    ) -> bool {
        let redirect_uri = format!("{}{CALLBACK}", self.origin);
        let Some(candidate) = self
            .verified_consent_candidate(reference, consent, pending, code, state, &redirect_uri)
            .await
        else {
            return false;
        };
        if let Target::Receipt(binding) = &consent.target {
            let Ok(scope) = binding.proof_scope(consent.attempt) else {
                return false;
            };
            self.store
                .install_receipt_consent(&reference, consent.generation, &candidate, &scope)
                .await
                .unwrap_or(false)
        } else if let Target::Roster(space) = &consent.target {
            let Some(installed) = RosterGrant::approved(&candidate, space, consent.attempt, consent.generation) else {
                return false;
            };
            self.store
                .install_consent(&reference, consent.generation, &installed)
                .await
                .unwrap_or(false)
        } else {
            self.store
                .install_consent(&reference, consent.generation, &candidate)
                .await
                .unwrap_or(false)
        }
    }

    pub(super) async fn verified_consent_candidate(
        &self,
        reference: SessionRef,
        consent: &PendingConsent,
        pending: login::Pending,
        code: &str,
        state: &str,
        redirect_uri: &str,
    ) -> Option<Grant> {
        let config = self.private_consent.as_ref()?;
        let current = self.store.stable_session::<Grant>(&reference).await.ok()??;
        if (matches!(consent.target, Target::DelegateOpen(_)) && !self.member_scene_continuation_enabled())
            || current.generation != consent.generation
            || !consent.matches(&current.grant)
            || !config.accepts(&current.grant)
            || !consent.target.matches_owner(config, &current.grant)
            || consent.requested != consent.target.scope(config, &current.grant.scope)
        {
            return None;
        }
        let Ok(candidate) = self
            .client
            .finish_at(pending, code, state, &consent.issuer, redirect_uri)
            .await
        else {
            tracing::debug!("private consent could not complete the bound OAuth exchange");
            return None;
        };
        if !consent.matches(&candidate) || !exact_grant(&candidate.scope, &consent.requested) {
            tracing::debug!("private consent returned a different account or scope");
            return None;
        }
        if let Some(space) = consent.target.space()
            && !self.verify_candidate_read(&candidate, space).await
        {
            return None;
        }
        Some(candidate)
    }

    async fn verify_candidate_read(&self, candidate: &Grant, space: &SpaceUri) -> bool {
        let Ok(key) = self.client.reconsent_signing_key(&candidate.did, &candidate.pds).await else {
            tracing::debug!("private consent could not verify the account signing key");
            return false;
        };
        let Ok(token) = space_delegation(self.pds.private_space_fetcher(), candidate, space).await else {
            tracing::debug!("private consent could not obtain the member's direct delegation");
            return false;
        };
        let verified =
            crate::private_spaces::credential::verify_delegation(&token, &candidate.did, space, &key).is_ok();
        if !verified {
            tracing::debug!("private consent refused an invalid direct delegation");
        }
        verified
    }
}

pub(super) async fn callback(
    State(server): State<Arc<Server>>,
    Query(query): Query<CallbackQuery>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    if !query.state.starts_with(STATE_PREFIX) || headers.contains_key(header::AUTHORIZATION) {
        return Err(Error::Invalid);
    }
    let name = login_cookie_name(&query.state)?;
    let binding = unique_cookie(&headers, &name)
        .map_err(|()| Error::Invalid)?
        .ok_or(Error::Invalid)?;
    let (owner, _) = server.browser_session(&headers).await?;
    let pending = server
        .store
        .consume_private_pending::<PendingPrivate>(&query.state, binding)
        .await
        .map_err(|_| Error::Internal)?
        .ok_or(Error::Invalid)?;
    server
        .finish_private_consent(pending.pending, pending.consent, owner, query, &name)
        .await
}

impl PendingConsent {
    pub(super) const fn generation(&self) -> i64 {
        self.generation
    }

    pub(super) fn callback_matches(&self, reference: &SessionRef, issuer: &str) -> bool {
        reference.as_bytes() == self.owner && issuer == self.issuer
    }

    fn matches(&self, grant: &Grant) -> bool {
        grant.did == self.did && grant.pds == self.pds && grant.issuer == self.issuer
    }
}

#[cfg(test)]
mod reentry_tests;

#[cfg(test)]
#[path = "private_consent_tests.rs"]
mod tests;
