//! One-shot private output, gated by the reader independently of the sync sponsor.

use std::fmt;
use std::time::Instant;

use atproto_client::client::{Auth, CallLimits, xrpc_call_with_limits};
use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use motet_spaces::SpaceId;
use motet_spaces::serving::{DEFAULT_BOUND_MILLIS, Decision};
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use crate::auth::pds::PdsError;
use crate::auth::store::SessionRef;
use crate::private_spaces::access::{PrivateResponse, ReaderLease, SpaceGeneration, VerificationResult};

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

/// A live reader check before any private content is staged.
pub(super) struct CheckedReader<'client, 'pds> {
    client: &'client Client<'pds>,
    session: SessionRef,
    reader: String,
    space: SpaceUri,
    started: Instant,
    lease: ReaderLease,
    audience: SpaceGeneration,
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
        let generation = self.verify_reader(session, &reader, &space).await?;
        let audience = SpaceGeneration {
            space: SpaceId {
                authority: space.space_did.clone(),
                kind: space.space_type.as_str().into(),
                key: space.space_key.as_str().into(),
            },
            generation,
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
        })
    }

    async fn verify_reader(&self, session: &SessionRef, reader: &str, space: &SpaceUri) -> Result<u64, ReaderError> {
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
        if current.encode() != verdict.generation {
            return Err(ReaderError::Unavailable);
        }
        if self.pds.live_session_did(session).await? != reader {
            return Err(ReaderError::Session);
        }
        Ok(current.as_u64())
    }
}

impl<'client, 'pds> CheckedReader<'client, 'pds> {
    pub(super) const fn audience(&self) -> &SpaceGeneration {
        &self.audience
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
        let Self { checked, response } = self;
        if checked.lease.decision(elapsed_millis(checked.started)) != Decision::Serve {
            return Err(ReaderError::Stale);
        }
        checked
            .client
            .list_writers(&sponsor.session, &checked.space, sponsor, None, Some(1))
            .await
            .map_err(|_| ReaderError::Sponsor)?;
        let generation = checked
            .client
            .verify_reader(&checked.session, &checked.reader, &checked.space)
            .await?;
        if generation != checked.audience.generation {
            return Err(ReaderError::Audience);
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
