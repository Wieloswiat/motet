//! One-shot private output, gated by the reader independently of the sync sponsor.

use std::fmt;
use std::time::Instant;

use atproto_client::client::{Auth, CallLimits, xrpc_call_with_limits};
use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use motet_spaces::serving::{DEFAULT_BOUND_MILLIS, Decision};
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use crate::auth::pds::PdsError;
use crate::auth::store::SessionRef;
use crate::private_spaces::access::{PrivateResponse, ReaderLease, VerificationResult};

use super::{Client, MemberCredential, TENOR_SERVICE, known_space};

const CHECK_READER_ACCESS: &str = "at.motet.pilot.tenor.checkReaderAccess";
const MAX_VERDICT_BYTES: u64 = 4096;

#[derive(Debug, Error)]
pub enum ReaderError {
    #[error("no live reader session")]
    Session,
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

/// One staged response and its request-local reader lease. It cannot be reused
/// for another response, session or client. No verdict is shared or cached.
pub struct ReaderRequest<'client, 'pds> {
    client: &'client Client<'pds>,
    session: SessionRef,
    reader: String,
    space: SpaceUri,
    started: Instant,
    lease: ReaderLease,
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
        let started = Instant::now();
        let audience = response.audience();
        let space =
            known_space(&audience.space.authority, &audience.space.space_ref()).map_err(|_| ReaderError::Audience)?;
        let reader = self.pds.live_session_did(session).await?;
        let mut lease = ReaderLease::new(reader.clone(), audience.clone());
        let check = lease.start_verification(0);
        self.verify_reader(session, &reader, &space, audience.generation)
            .await?;
        lease.finish_verification(
            check,
            VerificationResult::Granted {
                expires_at_millis: DEFAULT_BOUND_MILLIS,
            },
        );
        if lease.decision(elapsed_millis(started)) != Decision::Serve {
            return Err(ReaderError::Stale);
        }
        Ok(ReaderRequest {
            client: self,
            session: *session,
            reader,
            space,
            started,
            lease,
            response,
        })
    }

    async fn verify_reader(
        &self,
        session: &SessionRef,
        reader: &str,
        space: &SpaceUri,
        generation: u64,
    ) -> Result<(), ReaderError> {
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
        let verdict: Verdict = serde_json::from_value(verdict.body.ok_or(ReaderError::Unavailable)?)
            .map_err(|_| ReaderError::Unavailable)?;
        let current = Tid::decode(&verdict.generation).map_err(|_| ReaderError::Unavailable)?;
        if current.encode() != verdict.generation || current.as_u64() != generation {
            return Err(ReaderError::Audience);
        }
        if self.pds.live_session_did(session).await? != reader {
            return Err(ReaderError::Session);
        }
        Ok(())
    }
}

impl ReaderRequest<'_, '_> {
    /// Confirm the sponsor still syncs this Space, then recheck the reader just
    /// before releasing the bytes. A final grant cannot extend the initial
    /// request's lifetime. This is not a shared invalidation mechanism: changes
    /// after the final authority observation can still race output.
    pub async fn release(mut self, sponsor: &MemberCredential) -> Result<Vec<u8>, ReaderError> {
        if self.lease.decision(elapsed_millis(self.started)) != Decision::Serve {
            return Err(ReaderError::Stale);
        }
        self.client
            .list_writers(&sponsor.session, &self.space, sponsor, None, Some(1))
            .await
            .map_err(|_| ReaderError::Sponsor)?;
        let audience = self.response.audience().clone();
        if let Err(error) = self
            .client
            .verify_reader(&self.session, &self.reader, &self.space, audience.generation)
            .await
        {
            self.lease.invalidate();
            return Err(error);
        }
        let permit = self
            .lease
            .permit(Some(&self.reader), &audience, true, elapsed_millis(self.started))
            .ok_or(ReaderError::Stale)?;
        self.response
            .release(
                &self.lease,
                &permit,
                Some(&self.reader),
                &audience,
                true,
                elapsed_millis(self.started),
            )
            .ok_or(ReaderError::Stale)
    }
}

#[derive(Deserialize)]
struct Verdict {
    generation: String,
}

impl From<PdsError> for ReaderError {
    fn from(error: PdsError) -> Self {
        match error {
            PdsError::Session => Self::Session,
            _ => Self::Unavailable,
        }
    }
}

fn elapsed_millis(started: Instant) -> u64 {
    Instant::now()
        .checked_duration_since(started)
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(u64::MAX)
}
