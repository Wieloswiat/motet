//! Private Motet reports and account filters. Only the local database receives
//! these requests. Neither World authority nor a service token grants review.

use std::fmt;
use std::sync::Arc;

use atproto_identity::validation::is_valid_did_method_plc;
use axum::http::StatusCode;
use motet_lexicons::{at_motet_pilot_moderation, at_motet_pilot_moderationsafety};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use crate::api::{self, State};
use crate::auth;

mod reports;
mod safety;
#[cfg(test)]
mod tests;

/// Separate from World roles and the list of signup code issuers.
pub struct Moderators(Vec<String>);

impl fmt::Debug for Moderators {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Moderators").finish_non_exhaustive()
    }
}

impl Moderators {
    /// A blank list disables reporting and review, not history or filters.
    pub fn new(accounts: &str) -> anyhow::Result<Self> {
        let mut dids = Vec::new();
        if !accounts.trim().is_empty() {
            for did in accounts.split(',').map(str::trim) {
                anyhow::ensure!(
                    is_valid_did_method_plc(did),
                    "expected comma-separated PLC DIDs for moderators"
                );
                dids.push(did.to_owned());
            }
        }
        Ok(Self(dids))
    }
}

const REPORTS: Method = Method {
    nsid: at_motet_pilot_moderation::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 32 * 1024,
};
const SAFETY: Method = Method {
    nsid: at_motet_pilot_moderationsafety::NSID,
    ..REPORTS
};

pub(crate) fn is_method(nsid: &str) -> bool {
    nsid == REPORTS.nsid || nsid == SAFETY.nsid
}

pub(crate) fn register(service: Service<Arc<State>>, moderators: Arc<Moderators>) -> Service<Arc<State>> {
    service
        .method(REPORTS, move |state, caller, input| {
            let moderators = Arc::clone(&moderators);
            async move { dispatch(&state, &caller, &input, Some(&moderators)).await }
        })
        .method(SAFETY, |state, caller, input| async move {
            dispatch(&state, &caller, &input, None).await
        })
}

async fn dispatch(
    state: &State,
    caller: &Caller,
    input: &Input,
    moderators: Option<&Moderators>,
) -> Result<axum::response::Response, XrpcError> {
    let actor = account(caller, input)?;
    let (_, session) = state.auth.delegated_session(caller, &input.headers).await?;
    let mut tx = state.pool.begin().await.map_err(|_| XrpcError::Internal)?;
    let response = match moderators {
        Some(reviewers) => reports::handle(&mut tx, reviewers, actor, input).await,
        None => safety::handle(&mut tx, actor, input).await,
    };
    // Let sign-out overtake a slow query. Recheck even on a conflict, and
    // roll back any pending decision or safety change if the account changed.
    state
        .auth
        .lock_write_session_in(&mut tx, caller, &input.headers, session)
        .await?;
    let response = response?;
    tx.commit().await.map_err(|_| XrpcError::Internal)?;
    Ok(response)
}

fn account<'a>(caller: &'a Caller, input: &Input) -> Result<&'a str, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    if !auth::matches_account(&input.headers, did, true) {
        return Err(XrpcError::AuthRequired);
    }
    if !input.params.is_empty() {
        return Err(invalid());
    }
    Ok(did)
}

fn invalid() -> XrpcError {
    api::invalid("moderation request")
}

fn forbidden() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "Forbidden",
        message: "This account cannot perform that action.".into(),
    }
}

fn conflict() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "Conflict",
        message: "Check the latest state before trying again.".into(),
    }
}
