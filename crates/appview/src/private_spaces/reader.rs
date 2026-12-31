//! One-shot private output, gated by the reader independently of the sync sponsor.

use std::fmt;
use std::time::{Duration, Instant};

use atproto_client::client::{Auth, CallLimits, DpopBody, xrpc_call_with_limits};
use atproto_record::tid::Tid;
use atproto_space::{SpaceUri, commit::Commit};
use atproto_space_client::{SpaceAccess, get_latest_commit};
use motet_spaces::SpaceId;
use motet_spaces::serving::{DEFAULT_BOUND_MILLIS, Decision};
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;

use crate::archive::private::SnapshotHead;
use crate::auth::pds::PdsError;
use crate::auth::scene_continuation::SceneUse;
use crate::auth::store::SessionRef;
use crate::private_spaces::access::{PrivateResponse, ReaderLease, SpaceGeneration, VerificationResult};
use crate::private_spaces::snapshot::{self, RepoHost, VerifiedSceneRepo};

use super::{
    Client, Error as CredentialError, MemberCredential, ReadConsent, TENOR_SERVICE, authority_denied, known_space,
    roster::PinnedRepoKey,
};
use motet_lexicons::at_motet_pilot_tenor_checkmembersscenereader::NSID as CHECK_MEMBERS_SCENE_READER;

const CHECK_READER_ACCESS: &str = "at.motet.pilot.tenor.checkReaderAccess";
const MAX_VERDICT_BYTES: u64 = 4096;

#[derive(Debug, Error)]
pub enum ReaderError {
    #[error("no live reader session")]
    Session,
    #[error("the reader needs exact scene read consent")]
    ConsentRequired,
    #[error("the live reader grant changed while checking the scene")]
    GrantChanged,
    #[error("the Space is unavailable to this reader")]
    NotFound,
    #[error("the configured World authority could not be verified")]
    Authority,
    #[error("the current Space incarnation does not match the staged response")]
    Audience,
    #[error("the reader access check could not be completed")]
    Unavailable,
    #[error("no usable sync credential for the staged response")]
    Sponsor,
    #[error("the reader check expired before the response could be released")]
    Stale,
}

/// A live reader check before any private content is staged.
pub(crate) struct CheckedReader<'client, 'pds> {
    client: &'client Client<'pds>,
    session: SessionRef,
    reader: String,
    space: SpaceUri,
    started: Instant,
    lease: ReaderLease,
    audience: SpaceGeneration,
    verdict: ReaderVerdict,
    proof: ReaderProof,
}

// A reader's holder is private to this request. A sync sponsor never enters this proof.
enum ReaderProof {
    ServiceToken,
    SceneCredential(Box<MemberCredential>, SceneUse),
}

enum ReleaseCheck<'a> {
    Sponsor(&'a MemberCredential),
    WorldHead(&'a Commit),
}

/// One staged response and its request-local reader lease. It cannot be reused
/// for another response, session or client. No verdict is shared or cached.
pub struct ReaderRequest<'client, 'pds> {
    checked: CheckedReader<'client, 'pds>,
    response: PrivateResponse,
}

impl fmt::Debug for ReaderRequest<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReaderRequest").finish_non_exhaustive()
    }
}

impl<'pds> Client<'pds> {
    /// Check the live reader's own session and the incarnation fixed at staging.
    /// No bytes leave the response until [`ReaderRequest::release`] rechecks it.
    pub async fn check_reader(
        &self,
        session: &SessionRef,
        response: PrivateResponse,
    ) -> Result<ReaderRequest<'_, 'pds>, ReaderError> {
        let audience = response.audience();
        let space =
            known_space(&audience.space.authority, &audience.space.space_ref()).map_err(|_| ReaderError::Audience)?;
        self.begin_reader(session, space).await?.stage(response)
    }

    pub(super) async fn begin_reader(
        &self,
        session: &SessionRef,
        space: SpaceUri,
    ) -> Result<CheckedReader<'_, 'pds>, ReaderError> {
        let started = Instant::now();
        let reader = self.pds.live_session_did(session).await?;
        let verdict = self.verify_reader(session, &reader, &space).await?;
        self.checked_reader(session, space, reader, started, verdict, ReaderProof::ServiceToken)
    }

    pub(super) async fn begin_scene_reader(
        &self,
        session: &SessionRef,
        space: SpaceUri,
        expected_generation: Option<u64>,
        usage: SceneUse,
    ) -> Result<CheckedReader<'_, 'pds>, ReaderError> {
        let started = Instant::now();
        let credential = self
            .acquire_checked(session, &space.space_did, &space.to_string(), ReadConsent::ExactReader)
            .await
            .map_err(acquisition_error)?;
        let reader = credential.member.clone();
        let verdict = self
            .verify_scene_reader(session, &reader, &space, &credential, usage)
            .await?;
        if expected_generation.is_some_and(|expected| expected != verdict.generation.as_u64()) {
            return Err(ReaderError::Audience);
        }
        self.checked_reader(
            session,
            space,
            reader,
            started,
            verdict,
            ReaderProof::SceneCredential(Box::new(credential), usage),
        )
    }

    fn checked_reader(
        &self,
        session: &SessionRef,
        space: SpaceUri,
        reader: String,
        started: Instant,
        verdict: ReaderVerdict,
        proof: ReaderProof,
    ) -> Result<CheckedReader<'_, 'pds>, ReaderError> {
        let audience = SpaceGeneration {
            space: SpaceId {
                authority: space.space_did.clone(),
                kind: space.space_type.as_str().into(),
                key: space.space_key.as_str().into(),
            },
            generation: verdict.generation.as_u64(),
        };
        let mut lease = ReaderLease::new(reader.clone(), audience.clone());
        let check = lease.start_verification(0);
        lease.finish_verification(
            check,
            VerificationResult::Granted {
                expires_at_millis: DEFAULT_BOUND_MILLIS,
            },
        );
        if lease.decision(elapsed_millis(started)) != Decision::Serve {
            return Err(ReaderError::Stale);
        }
        Ok(CheckedReader {
            client: self,
            session: *session,
            reader,
            space,
            started,
            lease,
            audience,
            verdict,
            proof,
        })
    }

    async fn verify_reader(
        &self,
        session: &SessionRef,
        reader: &str,
        space: &SpaceUri,
    ) -> Result<ReaderVerdict, ReaderError> {
        let authority = self.authority(&space.space_did).await.map_err(|error| match error {
            super::Error::Unavailable => ReaderError::Unavailable,
            _ => ReaderError::Authority,
        })?;
        let mut url = authority
            .origin
            .join(&format!("xrpc/{CHECK_READER_ACCESS}"))
            .map_err(|_| ReaderError::Authority)?;
        url.query_pairs_mut().append_pair("space", &space.to_string());
        let fetcher = self.fetcher();
        fetcher.check_destination(&url).map_err(|_| ReaderError::Authority)?;
        let token = self
            .pds
            .service_token_by_ref(
                session,
                &format!("{}{TENOR_SERVICE}", space.space_did),
                CHECK_READER_ACCESS,
            )
            .await?;
        let mut bearer = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| ReaderError::Unavailable)?;
        bearer.set_sensitive(true);
        let headers = HeaderMap::from_iter([
            (header::AUTHORIZATION, bearer),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-store")),
        ]);
        let verdict = xrpc_call_with_limits(
            fetcher.client(),
            &Auth::None,
            Method::GET,
            url.as_str(),
            None,
            &headers,
            CallLimits {
                timeout: None,
                max_response_bytes: Some(fetcher.max_response_bytes().min(MAX_VERDICT_BYTES)),
            },
        )
        .await
        .map_err(|_| ReaderError::Unavailable)?;
        if verdict.status == StatusCode::NOT_FOUND
            && verdict
                .body
                .as_ref()
                .and_then(|body| body.get("error"))
                .and_then(Value::as_str)
                == Some("NotFound")
        {
            return Err(ReaderError::NotFound);
        }
        if verdict.status != StatusCode::OK {
            return Err(ReaderError::Unavailable);
        }
        let verdict = checked_verdict(verdict.body, SceneUse::Read)?;
        if self.pds.live_session_did(session).await? != reader {
            return Err(ReaderError::Session);
        }
        Ok(verdict)
    }

    async fn verify_scene_reader(
        &self,
        session: &SessionRef,
        reader: &str,
        space: &SpaceUri,
        credential: &MemberCredential,
        usage: SceneUse,
    ) -> Result<ReaderVerdict, ReaderError> {
        if credential.member != reader || credential.grant.claims.client_id.as_deref() != Some(self.pds.client_id()) {
            return Err(ReaderError::Session);
        }
        let (authority, _) = self
            .bound_authority(session, space, credential)
            .await
            .map_err(acquisition_error)?;
        self.require_live_scene_grant(session, reader, space, credential.grant_generation)
            .await?;
        let url = authority
            .origin
            .join(&format!("xrpc/{CHECK_MEMBERS_SCENE_READER}"))
            .map_err(|_| ReaderError::Authority)?;
        let fetcher = self.fetcher();
        fetcher.check_destination(&url).map_err(|_| ReaderError::Authority)?;
        let signed = credential
            .grant
            .sign(&space.space_did)
            .map_err(|_| ReaderError::Authority)?;
        let mut headers = HeaderMap::new();
        for (name, value) in signed.iter() {
            let mut value = HeaderValue::from_str(value).map_err(|_| ReaderError::Authority)?;
            value.set_sensitive(true);
            headers.insert(header::HeaderName::from_static(name), value);
        }
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-store"));
        let body = json!({"space":space.to_string(), "reader":reader});
        let response = xrpc_call_with_limits(
            fetcher.client(),
            &Auth::None,
            Method::POST,
            url.as_str(),
            Some(DpopBody::Json(&body)),
            &headers,
            CallLimits {
                timeout: None,
                max_response_bytes: Some(fetcher.max_response_bytes().min(MAX_VERDICT_BYTES)),
            },
        )
        .await
        .map_err(|_| ReaderError::Unavailable)?;
        if response.status != StatusCode::OK {
            let denied = response
                .body
                .as_ref()
                .and_then(|body| body.get("error"))
                .and_then(Value::as_str)
                .is_some_and(|code| code == "NotFound" || authority_denied(code));
            return Err(if response.status.is_client_error() && denied {
                ReaderError::NotFound
            } else {
                ReaderError::Unavailable
            });
        }
        self.require_live_scene_grant(session, reader, space, credential.grant_generation)
            .await?;
        checked_verdict(response.body, usage)
    }

    async fn require_live_scene_grant(
        &self,
        session: &SessionRef,
        reader: &str,
        space: &SpaceUri,
        generation: i64,
    ) -> Result<(), ReaderError> {
        if !self
            .pds
            .exact_reader_grant_is_current(session, reader, space, generation)
            .await?
        {
            return Err(ReaderError::GrantChanged);
        }
        Ok(())
    }
}

impl<'client, 'pds> CheckedReader<'client, 'pds> {
    pub(super) const fn audience(&self) -> &SpaceGeneration {
        &self.audience
    }

    pub(crate) const fn generation(&self) -> Tid {
        self.verdict.generation
    }

    // An archive during staging does not revoke access to history.
    pub(super) const fn archived(&self) -> bool {
        self.verdict.archived
    }

    fn scene_holder(&self) -> Result<&MemberCredential, ReaderError> {
        match &self.proof {
            ReaderProof::SceneCredential(credential, _) => Ok(credential),
            ReaderProof::ServiceToken => Err(ReaderError::Sponsor),
        }
    }

    pub(super) async fn world_snapshot(&self) -> Result<VerifiedSceneRepo, ReaderError> {
        self.client
            .snapshot(
                &self.session,
                self.scene_holder()?,
                &self.audience,
                &self.space.space_did,
            )
            .await
            .map_err(|_| ReaderError::Unavailable)
    }

    // A later post can advance the repo without changing any pin on this page.
    // Refresh the complete set on advance, not on a fork or a rollback.
    pub(super) async fn author_snapshot(
        &self,
        author: &str,
        retained: Option<&SnapshotHead>,
    ) -> Result<(Option<VerifiedSceneRepo>, RepoHost), ReaderError> {
        if author == self.space.space_did {
            return Err(ReaderError::Audience);
        }
        let observed = if let Some(expected) = retained {
            let source = self.author_source(author).await?;
            let head = self.latest_commit(&source).await?;
            if !author_advanced(expected, &head)? {
                return Ok((None, source));
            }
            Some((source, head))
        } else {
            None
        };
        let (snapshot, source) = self
            .client
            .snapshot_with_source(&self.session, self.scene_holder()?, &self.audience, author)
            .await
            .map_err(snapshot_error)?;
        if let Some((host, head)) = observed
            && (!source.same_source(&host) || snapshot.commit() != &head)
        {
            return Err(ReaderError::Stale);
        }
        Ok((Some(snapshot), source))
    }

    async fn author_source(&self, author: &str) -> Result<RepoHost, ReaderError> {
        if author == self.space.space_did {
            return Err(ReaderError::Audience);
        }
        self.current_repo_host(author).await
    }

    async fn current_repo_host(&self, repo: &str) -> Result<RepoHost, ReaderError> {
        self.client
            .repo_host(&self.session, self.scene_holder()?, &self.space, repo)
            .await
            .map_err(snapshot_error)
    }

    async fn latest_commit(&self, host: &RepoHost) -> Result<Commit, ReaderError> {
        let credential = self.scene_holder()?;
        let keys = PinnedRepoKey {
            repo: &host.repo,
            key: host.kem.clone(),
        };
        let mut access = SpaceAccess::credential(
            self.client.fetcher().client(),
            host.endpoint.as_str(),
            &credential.grant,
        )
        .with_kem_keys(&keys);
        access.limits.timeout = Duration::from_secs(5);
        access.limits.max_response_bytes = MAX_VERDICT_BYTES;
        let commit = get_latest_commit(access, &self.space, &host.repo)
            .await
            .map_err(|_| ReaderError::Unavailable)?;
        self.client
            .require_live_scene_grant(&self.session, &self.reader, &self.space, credential.grant_generation)
            .await?;
        Ok(commit)
    }

    pub(super) async fn check_author_head(
        &self,
        source: &RepoHost,
        expected: &SnapshotHead,
    ) -> Result<(), ReaderError> {
        let current = self.author_source(&source.repo).await?;
        if !current.same_source(source) {
            return Err(ReaderError::Stale);
        }
        if author_advanced(expected, &self.latest_commit(&current).await?)? {
            return Err(ReaderError::Stale);
        }
        Ok(())
    }

    pub(super) async fn recheck_world_snapshot(&self, expected: &Commit) -> Result<(), ReaderError> {
        let host = self.current_repo_host(&self.space.space_did).await?;
        if &self.latest_commit(&host).await? != expected {
            return Err(ReaderError::Stale);
        }
        self.recheck_reader().await
    }

    pub(crate) async fn recheck_reader(&self) -> Result<(), ReaderError> {
        let verdict = match &self.proof {
            ReaderProof::ServiceToken => {
                self.client
                    .verify_reader(&self.session, &self.reader, &self.space)
                    .await?
            }
            ReaderProof::SceneCredential(credential, usage) => {
                self.client
                    .verify_scene_reader(&self.session, &self.reader, &self.space, credential, *usage)
                    .await?
            }
        };
        if verdict.generation != self.verdict.generation {
            return Err(ReaderError::Audience);
        }
        if self.lease.decision(elapsed_millis(self.started)) != Decision::Serve {
            return Err(ReaderError::Stale);
        }
        Ok(())
    }

    pub(super) fn stage(self, response: PrivateResponse) -> Result<ReaderRequest<'client, 'pds>, ReaderError> {
        if response.audience() != self.audience() {
            return Err(ReaderError::Audience);
        }
        Ok(ReaderRequest {
            checked: self,
            response,
        })
    }
}

impl ReaderRequest<'_, '_> {
    /// Confirm the sponsor still syncs this Space, then recheck the reader just
    /// before releasing the bytes. A final grant cannot extend the initial
    /// request's lifetime. This is not a shared invalidation mechanism: changes
    /// after the final authority observation can still race output.
    pub async fn release(self, sponsor: &MemberCredential) -> Result<Vec<u8>, ReaderError> {
        self.release_checked(ReleaseCheck::Sponsor(sponsor)).await
    }

    pub(super) async fn check_author_head(
        &self,
        source: &RepoHost,
        expected: &SnapshotHead,
    ) -> Result<(), ReaderError> {
        self.checked.check_author_head(source, expected).await
    }

    pub(super) async fn release_world_snapshot(self, world_head: &Commit) -> Result<Vec<u8>, ReaderError> {
        self.release_checked(ReleaseCheck::WorldHead(world_head)).await
    }

    async fn release_checked(self, check: ReleaseCheck<'_>) -> Result<Vec<u8>, ReaderError> {
        let Self { checked, response } = self;
        if checked.lease.decision(elapsed_millis(checked.started)) != Decision::Serve {
            return Err(ReaderError::Stale);
        }
        let sponsor = match check {
            ReleaseCheck::Sponsor(credential) => credential,
            ReleaseCheck::WorldHead(_) => checked.scene_holder()?,
        };
        checked
            .client
            .list_writers(&sponsor.session, &checked.space, sponsor, None, Some(1))
            .await
            .map_err(|_| ReaderError::Sponsor)?;
        match check {
            ReleaseCheck::Sponsor(_) => checked.recheck_reader().await?,
            ReleaseCheck::WorldHead(expected) => checked.recheck_world_snapshot(expected).await?,
        }
        let permit = checked
            .lease
            .permit(
                Some(&checked.reader),
                &checked.audience,
                true,
                elapsed_millis(checked.started),
            )
            .ok_or(ReaderError::Stale)?;
        response
            .release(
                &checked.lease,
                &permit,
                Some(&checked.reader),
                &checked.audience,
                true,
                elapsed_millis(checked.started),
            )
            .ok_or(ReaderError::Stale)
    }
}

#[derive(Clone, Copy)]
struct ReaderVerdict {
    generation: Tid,
    archived: bool,
}

impl From<PdsError> for ReaderError {
    fn from(error: PdsError) -> Self {
        match error {
            PdsError::Session => Self::Session,
            PdsError::SpaceReadConsent => Self::ConsentRequired,
            _ => Self::Unavailable,
        }
    }
}

fn author_advanced(expected: &SnapshotHead, head: &Commit) -> Result<bool, ReaderError> {
    match head.rev.cmp(&expected.rev) {
        std::cmp::Ordering::Greater => Ok(true),
        std::cmp::Ordering::Equal if head.data.as_slice() == expected.digest.as_slice() => Ok(false),
        _ => Err(ReaderError::Stale),
    }
}

fn snapshot_error(error: snapshot::Error) -> ReaderError {
    match error {
        snapshot::Error::Credential(error) => acquisition_error(error),
        _ => ReaderError::Unavailable,
    }
}

fn acquisition_error(error: CredentialError) -> ReaderError {
    match error {
        CredentialError::Pds(error) | CredentialError::PdsDelegation(error) => error.into(),
        CredentialError::AccessDenied => ReaderError::NotFound,
        CredentialError::Binding => ReaderError::GrantChanged,
        CredentialError::Authority
        | CredentialError::Space
        | CredentialError::Sponsor
        | CredentialError::Delegation
        | CredentialError::Credential => ReaderError::Authority,
        _ => ReaderError::Unavailable,
    }
}

fn checked_verdict(body: Option<Value>, usage: SceneUse) -> Result<ReaderVerdict, ReaderError> {
    #[derive(Deserialize)]
    struct Verdict {
        generation: String,
        #[serde(default)]
        archived: bool,
        suspended: Option<bool>,
    }

    let verdict: Verdict =
        serde_json::from_value(body.ok_or(ReaderError::Unavailable)?).map_err(|_| ReaderError::Unavailable)?;
    let generation = Tid::decode(&verdict.generation).map_err(|_| ReaderError::Unavailable)?;
    if generation.encode() != verdict.generation {
        return Err(ReaderError::Unavailable);
    }
    if verdict.archived && !matches!(usage, SceneUse::Read) {
        return Err(ReaderError::NotFound);
    }
    // Older hosts can still serve history, but silence cannot authorize a PDS write.
    if matches!(usage, SceneUse::Publish) && verdict.suspended.ok_or(ReaderError::Unavailable)? {
        return Err(ReaderError::NotFound);
    }
    Ok(ReaderVerdict {
        generation,
        archived: verdict.archived,
    })
}

fn elapsed_millis(started: Instant) -> u64 {
    Instant::now()
        .checked_duration_since(started)
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(u64::MAX)
}

/// A later, unadmitted post needs a fresh verified set, not a stale-page
/// failure. A different set at the same revision is never an advance.
#[tokio::test]
async fn a_later_post_can_refresh_retained_prose_but_a_fork_cannot() {
    use super::reader_tests::{fixture_audience, snapshot_post};

    let audience = fixture_audience();
    let author = "did:plc:cccccccccccccccccccccccc";
    let key = audience.space.key.as_str();
    let post = snapshot_post(key, "3k5c5oqqa2225", "Admitted prose");
    let later = snapshot_post(key, "3k5c5oqqa2226", "Pending");
    let rev = "3k5c5oqqa2232";
    let first = snapshot::verified_fixture(&audience, author, rev, vec![post.clone()]).await;
    let fork = snapshot::verified_fixture(&audience, author, rev, vec![later.clone()]).await;
    let next = snapshot::verified_fixture(&audience, author, "3k5c5oqqa2233", vec![post, later]).await;
    let retained = SnapshotHead::verified(&first).unwrap();
    assert!(!author_advanced(&retained, first.commit()).unwrap());
    assert!(author_advanced(&retained, next.commit()).unwrap());
    assert!(matches!(
        author_advanced(&retained, fork.commit()),
        Err(ReaderError::Stale)
    ));
    let updated = SnapshotHead::verified(&next).unwrap();
    assert!(matches!(
        author_advanced(&updated, first.commit()),
        Err(ReaderError::Stale)
    ));
}

/// A cached or missing sanction check cannot authorize new prose. Treating
/// suspension as revoked consent would also block recovery and private drafts.
#[test]
fn only_new_publication_requires_an_explicit_unsuspended_reader() {
    let tid = "3k5c5oqqa2222";
    let verdict = |suspended: Value| Some(json!({"generation":tid, "suspended":suspended}));
    assert!(checked_verdict(verdict(json!(false)), SceneUse::Publish).is_ok());
    assert!(matches!(
        checked_verdict(verdict(json!(true)), SceneUse::Publish),
        Err(ReaderError::NotFound)
    ));
    for usage in [SceneUse::Read, SceneUse::Post] {
        assert!(checked_verdict(verdict(json!(true)), usage).is_ok());
    }
    for invalid in [
        Some(json!({"generation":tid})),
        verdict(Value::Null),
        verdict(json!("false")),
    ] {
        assert!(matches!(
            checked_verdict(invalid, SceneUse::Publish),
            Err(ReaderError::Unavailable)
        ));
    }
    assert!(matches!(
        checked_verdict(
            Some(json!({"generation":tid,"archived":true,"suspended":false})),
            SceneUse::Publish
        ),
        Err(ReaderError::NotFound)
    ));
}

/// Ignoring the archive field could send new prose to the PDS. Treating it as a
/// revoked grant would instead break both reading and post recovery.
#[test]
fn archive_preserves_the_reader_generation_but_refuses_a_new_author_write() {
    let tid = "3k5c5oqqa2222";
    let live = Some(json!({"generation":tid}));
    let marked = |value: Value| Some(json!({"generation":tid,"archived":value}));
    let active = checked_verdict(live, SceneUse::Post).expect("live scene");
    let history = checked_verdict(marked(json!(true)), SceneUse::Read).expect("readable history");
    assert_eq!(history.generation, active.generation);
    assert!(!active.archived);
    assert!(history.archived);
    assert!(matches!(
        checked_verdict(marked(json!(true)), SceneUse::Post),
        Err(ReaderError::NotFound)
    ));
    for invalid in [Value::Null, json!(1), json!("true")] {
        assert!(matches!(
            checked_verdict(marked(invalid), SceneUse::Post),
            Err(ReaderError::Unavailable)
        ));
    }
}
