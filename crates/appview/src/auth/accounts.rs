//! One browser cookie carries up to five random session secrets. The first is
//! active. Once the browser opts in, bind every row to the complete, ordered
//! cookie plus a fresh nonce. Neither a saved secret nor an earlier selection
//! (even after switching back) can authenticate. Only the browser has the bytes.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse as _, Redirect, Response};
use chrono::{DateTime, Duration, Utc};
use futures::future::{JoinAll, join_all};
use motet_xrpc::XrpcError;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::pds::{PdsError, Revocation};
use super::store::hash as fingerprint;
use super::{
    Error, Grant, LOGIN_COOKIE, SESSION_COOKIE, SESSION_DAYS, Server, SessionRef, SessionStore, no_store, set_cookie,
    store, trusted_origin, unique_cookie,
};

#[cfg(test)]
mod tests;

const LIMIT: usize = 5;
pub(super) const ACCOUNT: &str = "x-motet-account";

pub(super) fn active(cookie: &str) -> &str {
    cookie.split_once('.').map_or(cookie, |(first, _)| first)
}

fn binding(cookie: &str) -> Option<[u8; 32]> {
    cookie.contains('.').then(|| fingerprint(cookie))
}

// The header asserts the identity the page displayed. It never selects one.
pub(crate) fn matches_account(headers: &HeaderMap, did: &str, required: bool) -> bool {
    let mut values = headers.get_all(ACCOUNT).iter();
    values
        .next()
        .map_or(!required, |value| value == did && values.next().is_none())
}

pub(super) async fn authenticate(
    store: &SessionStore,
    cookie: &str,
    observe_only: bool,
) -> Result<Option<store::Session<Grant>>, store::StoreError> {
    let Some(reference) = SessionRef::from_cookie(active(cookie)) else {
        return Ok(None);
    };
    store
        .browser_session(
            reference,
            binding(cookie).as_ref().map(<[u8; 32]>::as_slice),
            observe_only,
        )
        .await
}

impl Server {
    pub(super) async fn browser_session<'a>(
        &self,
        headers: &'a HeaderMap,
    ) -> Result<(&'a str, store::Session<Grant>), Error> {
        let cookie = browser_cookie(headers)?.ok_or(Error::Invalid)?;
        let session = authenticate(&self.store, cookie, true)
            .await
            .map_err(|_| Error::Internal)?
            .ok_or(Error::Invalid)?;
        Ok((active(cookie), session))
    }

    pub(super) async fn browser_account(&self, headers: &HeaderMap) -> Result<String, XrpcError> {
        if !trusted_origin(headers, &self.origin) {
            return Err(XrpcError::AuthRequired);
        }
        let (_, session) = self
            .browser_session(headers)
            .await
            .map_err(|_| XrpcError::AuthRequired)?;
        matches_account(headers, &session.grant.did, true)
            .then_some(session.grant.did)
            .ok_or(XrpcError::AuthRequired)
    }
}

fn browser_cookie(headers: &HeaderMap) -> Result<Option<&str>, Error> {
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(Error::Invalid);
    }
    unique_cookie(headers, SESSION_COOKIE).map_err(|()| Error::Invalid)
}

#[derive(Deserialize)]
struct Identity {
    did: String,
    handle: String,
    pds: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserAccount<'a> {
    did: &'a str,
    handle: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signed_in_at: Option<DateTime<Utc>>,
}

struct Member<'a> {
    secret: &'a str,
    reference: SessionRef,
    identity: Identity,
    created_at: DateTime<Utc>,
    refreshing: bool,
}

struct Browser<'a> {
    tx: Transaction<'static, Postgres>,
    cookie: Option<&'a str>,
    members: Vec<Member<'a>>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Vec<u8>,
    sealed: Vec<u8>,
    created_at: DateTime<Utc>,
    refreshing: bool,
}

impl<'a> Browser<'a> {
    // Take all locks in id order. A competing callback, switch or logout must
    // see the new binding (or revocation) before it can return a cookie.
    async fn open(server: &Server, headers: &'a HeaderMap) -> Result<Self, Error> {
        let cookie = browser_cookie(headers)?;
        let mut tx = server.pool.begin().await?;
        let mut members = Vec::new();
        if let Some(value) = cookie {
            let secrets = value.rsplit_once('.').map_or(value, |(list, _)| list);
            let references: Vec<_> = secrets
                .split('.')
                .map(SessionRef::from_cookie)
                .collect::<Option<_>>()
                .ok_or(Error::Invalid)?;
            if references.len() > LIMIT {
                return Err(Error::Invalid);
            }
            let ids: Vec<_> = references.iter().map(SessionRef::as_bytes).collect();
            let mut rows: Vec<Row> = sqlx::query_as(
                "SELECT id, sealed, created_at, refreshing FROM service.oauth_sessions \
                 WHERE id = ANY($1) AND browser_binding IS NOT DISTINCT FROM $2 \
                   AND NOT revoked AND expires_at > clock_timestamp() ORDER BY id FOR UPDATE",
            )
            .bind(ids)
            .bind(binding(value).as_ref().map(<[u8; 32]>::as_slice))
            .fetch_all(&mut *tx)
            .await?;
            for (secret, reference) in secrets.split('.').zip(references) {
                let Some(index) = rows.iter().position(|row| row.id == reference.as_bytes()) else {
                    continue;
                };
                let row = rows.swap_remove(index);
                let identity = server
                    .store
                    .session_identity(reference, row.sealed)
                    .map_err(|_| Error::Internal)?;
                members.push(Member {
                    secret,
                    reference,
                    identity,
                    created_at: row.created_at,
                    refreshing: row.refreshing,
                });
            }
        }
        Ok(Self { tx, cookie, members })
    }

    // Never implicitly promote a saved session if the selected one expired.
    fn current(&self) -> Option<&Member<'a>> {
        self.members
            .first()
            .filter(|first| Some(first.secret) == self.cookie.map(active))
    }

    fn require(&self, headers: &HeaderMap, pin: bool) -> Result<(), Error> {
        let current = self.current().ok_or(Error::Changed)?;
        if !matches_account(
            headers,
            &current.identity.did,
            pin || self.cookie.is_some_and(|c| c.contains('.')),
        ) {
            return Err(Error::Changed);
        }
        Ok(())
    }

    // Rotate even when only one account remains. Never fall back to an old
    // single-account credential. Do not extend any grant's absolute expiry.
    async fn commit(mut self, secrets: &[&str], revoke: &[&str]) -> Result<String, Error> {
        let cookie = if secrets.is_empty() {
            String::new()
        } else {
            format!("{}.{}", secrets.join("."), Uuid::now_v7().simple())
        };
        let next = binding(&cookie);
        let previous = self.current().map(|member| member.reference);
        for secret in secrets.iter().chain(revoke) {
            let id = SessionRef::from_cookie(secret).ok_or(Error::Internal)?;
            let removed = revoke.contains(secret);
            // Fence pending private consent from the account we leave. Never
            // change a grant generation underneath a PDS refresh.
            let fence = !removed && previous == Some(id);
            let changed = sqlx::query(
                "UPDATE service.oauth_sessions SET revoked = $2, browser_binding = $3, \
                    generation = generation + $4::bigint \
                 WHERE id = $1 AND NOT revoked AND expires_at > clock_timestamp() AND NOT (refreshing AND $4 = 1)",
            )
            .bind(id.as_bytes())
            .bind(removed)
            .bind(next.as_ref().map(<[u8; 32]>::as_slice))
            .bind(i64::from(fence))
            .execute(&mut *self.tx)
            .await?;
            if changed.rows_affected() != 1 {
                return Err(Error::Changed);
            }
        }
        self.tx.commit().await?;
        Ok(cookie)
    }
}

impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Internal
    }
}

pub(super) enum Mode<'a> {
    SignIn,
    Add,
    ReplaceExpired,
    Renew(&'a str),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Login {
    previous: Option<[u8; 32]>,
    signed_in: bool,
    add: bool,
    #[serde(default)]
    renew: bool,
}

impl Login {
    pub(super) async fn start(
        server: &Server,
        headers: &HeaderMap,
        mode: Mode<'_>,
    ) -> Result<(Self, store::LoginSlot), Error> {
        let mut browser = Browser::open(server, headers).await?;
        let signed_in = browser.current().is_some();
        if signed_in || matches!(mode, Mode::Add | Mode::Renew(_)) || headers.contains_key(ACCOUNT) {
            browser.require(headers, true)?;
            match mode {
                Mode::ReplaceExpired => return Err(Error::Changed),
                Mode::SignIn if browser.cookie.is_some_and(|c| c.contains('.')) => return Err(Error::Changed),
                Mode::Renew(did) if !matches_account(headers, did, true) => return Err(Error::Changed),
                Mode::Add if browser.members.len() >= LIMIT => return Err(Error::Limit),
                _ => {}
            }
        } else if !matches!(mode, Mode::ReplaceExpired) && !browser.members.is_empty() {
            return Err(Error::Replace);
        }
        let login = Self {
            previous: browser.cookie.map(fingerprint),
            signed_in,
            add: matches!(mode, Mode::Add),
            renew: matches!(mode, Mode::Renew(_)),
        };
        let binding = unique_cookie(headers, LOGIN_COOKIE)
            .map_err(|()| Error::Invalid)?
            .filter(|value| super::valid_state(value))
            .map_or_else(super::generate_state, str::to_owned);
        let slot = store::LoginSlot::reserve(&mut browser.tx, binding)
            .await
            .map_err(|_| Error::Internal)?;
        browser.tx.commit().await?;
        Ok((login, slot))
    }

    /// `return_to` was validated and sealed at the start. A renewal also
    /// refuses a query there, so the marker cannot alter an existing one.
    pub(super) fn recover(&self, return_to: &str, reason: &'static str) -> Response {
        let target = if self.renew {
            format!("{return_to}?renewal={reason}")
        } else {
            let add = if self.add { "add=true&" } else { "" };
            format!("/sign-in?{add}error={reason}")
        };
        no_store(Redirect::to(&target).into_response())
    }

    pub(super) fn matches_cookie(&self, headers: &HeaderMap) -> Result<bool, Error> {
        Ok(self.previous == browser_cookie(headers)?.map(fingerprint))
    }

    pub(super) async fn finish(
        &self,
        server: &Server,
        headers: &HeaderMap,
        grant: &Grant,
        state: &str,
    ) -> Result<String, Error> {
        let mut browser = Browser::open(server, headers).await?;
        if self.previous != browser.cookie.map(fingerprint) || self.signed_in != browser.current().is_some() {
            return Err(Error::Changed);
        }
        let renewed = if self.renew {
            let member = browser
                .current()
                .filter(|member| member.identity.did == grant.did && !member.refreshing)
                .ok_or(Error::Changed)?;
            Some(member.reference)
        } else {
            None
        };
        let previous: Vec<_> = browser.members.iter().map(|member| member.secret).collect();
        if self.add && (!self.signed_in || previous.len() >= LIMIT) {
            return Err(Error::Changed);
        }
        if self.add && browser.members.iter().any(|m| m.identity.did == grant.did) {
            return Err(Error::Duplicate);
        }
        // A signed-out browser has no session to lock. The provider may
        // have answered after another tab started or completed a login.
        let current = sqlx::query(
            "DELETE FROM service.oauth_pending_logins \
             WHERE id = $1 AND exchanging AND expires_at > clock_timestamp()",
        )
        .bind(fingerprint(state).as_slice())
        .execute(&mut *browser.tx)
        .await?;
        if current.rows_affected() != 1 {
            return Err(Error::Changed);
        }
        if let Some(reference) = renewed {
            // Private attempts are sealed to this session. Keep its id and
            // expiry, but always rotate the cookie, even a legacy bare one.
            let replaced: Grant = server
                .store
                .replace_grant(&mut browser.tx, &reference, grant)
                .await
                .map_err(|_| Error::Internal)?
                .ok_or(Error::Changed)?;
            crate::outbox::resume_account(&mut *browser.tx, &grant.did, &reference).await?;
            let cookie = browser.commit(&previous, &[]).await?;
            // Revoke by grant: the session now holds the replacement.
            revoked_in_time(join_all([server.pds.revoke_grant(&replaced)])).await;
            return Ok(cookie);
        }
        let secret = server
            .store
            .insert_session(&mut browser.tx, grant, Utc::now() + Duration::days(SESSION_DAYS))
            .await
            .map_err(|_| Error::Internal)?;
        let reference = SessionRef::from_cookie(&secret).ok_or(Error::Internal)?;
        crate::outbox::resume_account(&mut *browser.tx, &grant.did, &reference).await?;
        if self.add {
            let accounts: Vec<_> = std::iter::once(secret.as_str()).chain(previous).collect();
            return browser.commit(&accounts, &[]).await;
        }
        browser.commit(&[], &previous).await?;
        // Never strand a browser on its revoked cookie if the PDS is slow.
        if !previous.is_empty() {
            revoke_remote(server, &previous).await;
        }
        Ok(secret)
    }
}

pub(super) async fn list(State(server): State<Arc<Server>>, headers: HeaderMap) -> Result<Response, Error> {
    let browser = Browser::open(&server, &headers).await?;
    if headers.contains_key(ACCOUNT) {
        browser.require(&headers, true)?;
    }
    if browser.current().is_none() {
        return Ok(Json(json!({"accounts": []})).into_response());
    }
    let accounts: Vec<_> = browser
        .members
        .iter()
        .enumerate()
        .map(|(index, member)| {
            let identity = &member.identity;
            BrowserAccount {
                did: &identity.did,
                handle: &identity.handle,
                account_host: if index == 0 {
                    url::Url::parse(&identity.pds)
                        .ok()
                        .and_then(|pds| pds.host_str().map(str::to_owned))
                } else {
                    None
                },
                signed_in_at: (index == 0).then_some(member.created_at),
            }
        })
        .collect();
    Ok(Json(json!({"accounts": accounts})).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Switch {
    did: String,
}

pub(super) async fn switch(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    Form(target): Form<Switch>,
) -> Result<Response, Error> {
    change(&server, &headers, Change::Switch(&target.did)).await
}

pub(super) async fn sign_out(State(server): State<Arc<Server>>, headers: HeaderMap) -> Result<Response, Error> {
    change(&server, &headers, Change::SignOut).await
}

pub(super) async fn sign_out_all(State(server): State<Arc<Server>>, headers: HeaderMap) -> Result<Response, Error> {
    change(&server, &headers, Change::SignOutAll).await
}

enum Change<'a> {
    Switch(&'a str),
    SignOut,
    SignOutAll,
}

async fn change(server: &Server, headers: &HeaderMap, change: Change<'_>) -> Result<Response, Error> {
    if !trusted_origin(headers, &server.origin) {
        return Err(Error::Forbidden);
    }
    let mut browser = Browser::open(server, headers).await?;
    browser.require(headers, !matches!(change, Change::SignOut))?;
    if let Some(binding) = unique_cookie(headers, LOGIN_COOKIE).map_err(|()| Error::Invalid)? {
        sqlx::query("DELETE FROM service.oauth_pending_logins WHERE browser_binding = $1 AND exchanging IS NOT NULL")
            .bind(fingerprint(binding).as_slice())
            .execute(&mut *browser.tx)
            .await?;
    }
    let mut keep: Vec<_> = browser.members.iter().map(|member| member.secret).collect();
    let (removed, select) = match change {
        Change::Switch(did) => {
            let index = browser
                .members
                .iter()
                .position(|m| m.identity.did == did && !m.refreshing)
                .filter(|i| *i != 0)
                .ok_or(Error::Changed)?;
            (Vec::new(), Some(index))
        }
        Change::SignOut => {
            let removed = keep.remove(0);
            // A saved account may have an interrupted background refresh.
            // Prefer a usable session without dropping any other accounts.
            let ready = browser.members.iter().skip(1).position(|m| !m.refreshing);
            (vec![removed], ready)
        }
        Change::SignOutAll => (std::mem::take(&mut keep), None),
    };
    if let Some(index) = select.filter(|index| *index != 0) {
        let selected = keep.remove(index);
        keep.insert(0, selected);
    }
    let cookie = browser.commit(&keep, &removed).await?;
    let status = if revoke_remote(server, &removed).await {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::BAD_GATEWAY
    };
    let mut response = status.into_response();
    set_cookie(
        &mut response,
        SESSION_COOKIE,
        &cookie,
        if cookie.is_empty() { 0 } else { SESSION_DAYS * 86_400 },
    )?;
    Ok(response)
}

async fn revoke_remote(server: &Server, secrets: &[&str]) -> bool {
    revoked_in_time(join_all(secrets.iter().map(|secret| server.pds.revoke(secret)))).await
}

async fn revoked_in_time<F: Future<Output = Result<Revocation, PdsError>> + Send>(revocations: JoinAll<F>) -> bool {
    // The local change is durable. A slow provider must not hold up the
    // replacement cookie for accounts that are still signed in.
    tokio::time::timeout(std::time::Duration::from_secs(1), revocations)
        .await
        .is_ok_and(|results| results.iter().all(Result::is_ok))
}
