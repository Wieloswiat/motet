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
use motet_xrpc::{Caller, XrpcError};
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
pub(in crate::auth) mod tests;

const LIMIT: usize = 5;
pub(super) const ACCOUNT: &str = "x-motet-account";

pub(super) fn active(cookie: &str) -> &str {
    cookie.split_once('.').map_or(cookie, |(first, _)| first)
}

fn binding(cookie: &str) -> Option<[u8; 32]> {
    cookie.contains('.').then(|| fingerprint(cookie))
}

// The handler has already authenticated the cookie. Keep only the values
// needed to check the original selection after a public visibility wait.
pub(crate) struct BrowserBinding {
    id: SessionRef,
    binding: Option<[u8; 32]>,
}

pub(crate) fn browser_binding(headers: &HeaderMap) -> Option<BrowserBinding> {
    let cookie = unique_cookie(headers, SESSION_COOKIE).ok()??;
    Some(BrowserBinding {
        id: SessionRef::from_cookie(active(cookie))?,
        binding: binding(cookie),
    })
}

impl BrowserBinding {
    pub(crate) async fn check(self, tx: &mut Transaction<'_, Postgres>) -> Result<(), XrpcError> {
        sqlx::query(
            "WITH locked AS MATERIALIZED ( \
                 SELECT expires_at FROM service.oauth_sessions \
                 WHERE id = $1 AND browser_binding IS NOT DISTINCT FROM $2 AND NOT revoked FOR SHARE \
             ) SELECT FROM locked WHERE expires_at > clock_timestamp()",
        )
        .bind(self.id.as_bytes())
        .bind(self.binding.as_ref().map(<[u8; 32]>::as_slice))
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| XrpcError::Internal)?
        .ok_or(XrpcError::AuthRequired)?;
        Ok(())
    }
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

    /// Lock the original delegation before committing work on its behalf.
    /// A later login must not authorize work still pending in a revoked tab.
    pub(crate) async fn lock_write_session(
        &self,
        caller: &Caller,
        headers: &HeaderMap,
        reference: SessionRef,
    ) -> Result<Transaction<'static, Postgres>, XrpcError> {
        let mut tx = self.pool.begin().await.map_err(|_| XrpcError::Internal)?;
        self.lock_write_session_in(&mut tx, caller, headers, reference).await?;
        Ok(tx)
    }

    /// Check the original delegation after any wait for a local write lock.
    /// A failed check must roll back the caller's transaction.
    pub(crate) async fn lock_write_session_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        caller: &Caller,
        headers: &HeaderMap,
        reference: SessionRef,
    ) -> Result<(), XrpcError> {
        let did = super::account_did(caller)?;
        let cookie = if matches!(caller, Caller::AppviewSession { .. }) {
            Some(selected_cookie(headers, reference, did)?)
        } else {
            // delegated_session already spent the service token. Do not select a new grant.
            None
        };
        self.lock_session(tx, did, reference, cookie).await
    }

    /// Lock the public cutoff before the account. Sign-out must be able to
    /// overtake a read waiting on a conversion, even if it rolls back.
    pub(crate) async fn lock_public_reader(
        &self,
        headers: &HeaderMap,
    ) -> Result<(String, i64, Transaction<'static, Postgres>), XrpcError> {
        let did = self.browser_account(headers).await?;
        let mut tx = self.pool.begin().await.map_err(|_| XrpcError::Internal)?;
        let epoch = crate::api::lock_public_reads(&mut tx)
            .await
            .map_err(|_| XrpcError::Internal)?;
        self.lock_cookie_in(&mut tx, &did, headers).await?;
        Ok((did, epoch, tx))
    }

    pub(crate) async fn lock_browser_account(
        &self,
        headers: &HeaderMap,
    ) -> Result<(String, Transaction<'static, Postgres>), XrpcError> {
        let did = self.browser_account(headers).await?;
        let mut tx = self.pool.begin().await.map_err(|_| XrpcError::Internal)?;
        self.lock_cookie_in(&mut tx, &did, headers).await?;
        Ok((did, tx))
    }

    async fn lock_cookie_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        did: &str,
        headers: &HeaderMap,
    ) -> Result<(), XrpcError> {
        let cookie = browser_cookie(headers)
            .map_err(|_| XrpcError::AuthRequired)?
            .ok_or(XrpcError::AuthRequired)?;
        let reference = SessionRef::from_cookie(active(cookie)).ok_or(XrpcError::AuthRequired)?;
        self.lock_session(tx, did, reference, Some(cookie)).await
    }

    async fn lock_session(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        did: &str,
        reference: SessionRef,
        cookie: Option<&str>,
    ) -> Result<(), XrpcError> {
        let (sealed, _) = locked_grant(tx, reference, cookie).await?;
        let identity: Identity = self
            .store
            .session_identity(reference, sealed)
            .map_err(|_| XrpcError::Internal)?;
        if identity.did == did {
            Ok(())
        } else if cookie.is_some() {
            Err(XrpcError::AuthRequired)
        } else {
            Err(super::oauth_session_required())
        }
    }

    /// Check the exact delegation after the last visibility wait. Never
    /// refresh here, spend a second token or look up a newer login by DID.
    pub(crate) async fn lock_rpc(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        reference: SessionRef,
        did: &str,
        browser: Option<&HeaderMap>,
        audience: &str,
        method: &str,
    ) -> Result<(), XrpcError> {
        let cookie = browser
            .map(|headers| selected_cookie(headers, reference, did))
            .transpose()?;
        let (sealed, refreshing) = locked_grant(tx, reference, cookie).await?;
        if refreshing {
            return Err(super::oauth_session_required());
        }
        let grant = self
            .store
            .session_identity(reference, sealed)
            .map_err(|_| XrpcError::Internal)?;
        super::require_rpc(&grant, did, audience, method)
    }

    pub(super) async fn current_grant(&self, headers: &HeaderMap) -> Result<Grant, XrpcError> {
        let (_, session) = self.browser_session(headers).await.map_err(|error| match error {
            Error::Internal => XrpcError::Internal,
            _ => XrpcError::AuthRequired,
        })?;
        Ok(session.grant)
    }

    pub(super) async fn browser_account(&self, headers: &HeaderMap) -> Result<String, XrpcError> {
        if !trusted_origin(headers, &self.origin) {
            return Err(XrpcError::AuthRequired);
        }
        let grant = self.current_grant(headers).await?;
        matches_account(headers, &grant.did, true)
            .then_some(grant.did)
            .ok_or(XrpcError::AuthRequired)
    }
}

fn selected_cookie<'a>(headers: &'a HeaderMap, reference: SessionRef, did: &str) -> Result<&'a str, XrpcError> {
    let cookie = browser_cookie(headers)
        .map_err(|_| XrpcError::AuthRequired)?
        .ok_or(XrpcError::AuthRequired)?;
    if SessionRef::from_cookie(active(cookie)) != Some(reference)
        || !matches_account(headers, did, cookie.contains('.'))
    {
        return Err(XrpcError::AuthRequired);
    }
    Ok(cookie)
}

// Check expiry after any lock wait. Renewal keeps the session id but
// rotates the cookie binding. A service caller has no browser cookie.
async fn locked_grant(
    tx: &mut Transaction<'_, Postgres>,
    reference: SessionRef,
    cookie: Option<&str>,
) -> Result<(Vec<u8>, bool), XrpcError> {
    sqlx::query_as(
        "WITH locked AS MATERIALIZED ( \
             SELECT sealed, refreshing, expires_at FROM service.oauth_sessions \
             WHERE id = $1 AND NOT revoked AND ($2 OR browser_binding IS NOT DISTINCT FROM $3) FOR SHARE \
         ) SELECT sealed, refreshing FROM locked WHERE expires_at > clock_timestamp()",
    )
    .bind(reference.as_bytes())
    .bind(cookie.is_none())
    .bind(cookie.and_then(binding).as_ref().map(<[u8; 32]>::as_slice))
    .fetch_optional(&mut **tx)
    .await
    .map_err(|_| XrpcError::Internal)?
    .ok_or_else(|| {
        if cookie.is_some() {
            XrpcError::AuthRequired
        } else {
            super::oauth_session_required()
        }
    })
}

pub(super) fn browser_cookie(headers: &HeaderMap) -> Result<Option<&str>, Error> {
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
        Self::load(server, headers, server.pool.begin().await?).await
    }

    async fn load(
        server: &Server,
        headers: &'a HeaderMap,
        mut tx: Transaction<'static, Postgres>,
    ) -> Result<Self, Error> {
        let cookie = browser_cookie(headers)?;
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

    // Only a fresh sign-in as the previously selected account can restore
    // this browser's list. Neither the old cookie nor the lookup hint proves
    // that identity. Never disclose it to the signed-out browser.
    async fn signed_out_account(&mut self, store: &SessionStore) -> Result<Option<String>, Error> {
        let Some(cookie) = self.cookie else { return Ok(None) };
        let Some(binding) = binding(cookie) else {
            return Ok(None);
        };
        let selected = SessionRef::from_cookie(active(cookie)).ok_or(Error::Changed)?;
        let sealed: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT sealed FROM service.oauth_sessions \
             WHERE id = $1 AND browser_binding = $2 AND revoked AND expires_at > clock_timestamp()",
        )
        .bind(selected.as_bytes())
        .bind(binding.as_slice())
        .fetch_optional(&mut *self.tx)
        .await?;
        sealed
            .map(|value| store.open_reentry(selected, value))
            .transpose()
            .map_err(|_| Error::Internal)
    }

    async fn end_account_sessions(&mut self, store: &SessionStore) -> Result<(), Error> {
        let current = self.members.first().ok_or(Error::Changed)?;
        let did = &current.identity.did;
        sqlx::query(
            "INSERT INTO service.oauth_sign_outs (account, cutoff) VALUES ($1, nextval('service.oauth_login_order')) \
             ON CONFLICT (account) DO UPDATE SET cutoff = EXCLUDED.cutoff",
        )
        .bind(did)
        .execute(&mut *self.tx)
        .await?;

        // Bound memory even for many browsers. The account index is only a
        // hint. Verify every grant before invalidating it, including sessions
        // that are not selected in their browsers.
        let mut ended_current = false;
        let mut after = Vec::<u8>::new();
        loop {
            let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
                "SELECT id, sealed FROM service.oauth_sessions \
                 WHERE (account = $1 OR account IS NULL OR id = $2) AND id > $3 \
                   AND NOT revoked AND expires_at > clock_timestamp() ORDER BY id LIMIT 64 FOR UPDATE",
            )
            .bind(did)
            .bind(current.reference.as_bytes())
            .bind(&after)
            .fetch_all(&mut *self.tx)
            .await?;
            let Some((last, _)) = rows.last() else { break };
            after.clone_from(last);
            let mut ids = Vec::with_capacity(rows.len());
            let mut reentries = Vec::with_capacity(rows.len());
            for (id, sealed) in rows {
                let reference = SessionRef::from_db(&id).ok_or(Error::Internal)?;
                let identity: Identity = store.session_identity(reference, sealed).map_err(|_| Error::Internal)?;
                if identity.did == *did {
                    ended_current |= reference == current.reference;
                    ids.push(id);
                    reentries.push(store.seal_reentry(reference, did).map_err(|_| Error::Internal)?);
                }
            }
            // A refresh already at the provider must not reinstall credentials
            // when its response arrives. Leave expiry and browser binding intact.
            sqlx::query(
                "UPDATE service.oauth_sessions s SET revoked = true, refreshing = false, \
                    generation = generation + 1, sealed = r.sealed \
                 FROM unnest($1::bytea[], $2::bytea[]) AS r(id, sealed) WHERE s.id = r.id",
            )
            .bind(ids)
            .bind(reentries)
            .execute(&mut *self.tx)
            .await?;
        }
        if !ended_current {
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
    Resume,
    Renew(&'a str),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Login {
    previous: Option<[u8; 32]>,
    signed_in: bool,
    add: bool,
    #[serde(default)]
    renew: bool,
    #[serde(default)]
    resume: Option<String>,
    #[serde(default)]
    order: i64,
}

impl Login {
    pub(super) async fn start(
        server: &Server,
        headers: &HeaderMap,
        mode: Mode<'_>,
    ) -> Result<(Self, store::LoginSlot), Error> {
        let mut browser = Browser::open(server, headers).await?;
        let signed_in = browser.current().is_some();
        let mut resume = None;
        if signed_in || matches!(mode, Mode::Add | Mode::Renew(_)) || headers.contains_key(ACCOUNT) {
            browser.require(headers, true)?;
            match mode {
                Mode::ReplaceExpired | Mode::Resume => return Err(Error::Changed),
                Mode::SignIn if browser.cookie.is_some_and(|c| c.contains('.')) => return Err(Error::Changed),
                Mode::Renew(did) if !matches_account(headers, did, true) => return Err(Error::Changed),
                Mode::Add if browser.members.len() >= LIMIT => return Err(Error::Limit),
                _ => {}
            }
        } else if matches!(mode, Mode::Resume) {
            resume = browser.signed_out_account(&server.store).await?;
            if resume.is_none() || browser.members.is_empty() {
                return Err(Error::Changed);
            }
        } else if !matches!(mode, Mode::ReplaceExpired) && !browser.members.is_empty() {
            return Err(if browser.signed_out_account(&server.store).await?.is_some() {
                Error::Resume
            } else {
                Error::Replace
            });
        }
        let login = Self {
            order: sqlx::query_scalar("SELECT nextval('service.oauth_login_order')")
                .fetch_one(&mut *browser.tx)
                .await?,
            resume,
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
        // The DID is known only after exchange. Serialize the final install
        // against sign-out before taking any session locks, never across I/O
        // to the provider. Other callbacks can proceed together.
        let mut tx = server.pool.begin().await?;
        sqlx::query("LOCK TABLE service.oauth_sign_outs IN SHARE MODE")
            .execute(&mut *tx)
            .await?;
        let mut browser = Browser::load(server, headers, tx).await?;
        if self.previous != browser.cookie.map(fingerprint) || self.signed_in != browser.current().is_some() {
            return Err(Error::Changed);
        }
        if let Some(expected) = &self.resume
            && (browser.members.is_empty()
                || expected != &grant.did
                || browser.signed_out_account(&server.store).await?.as_ref() != Some(expected))
        {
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
        let keep_saved = self.add || self.resume.is_some();
        if keep_saved && browser.members.iter().any(|m| m.identity.did == grant.did) {
            return Err(Error::Duplicate);
        }
        // A signed-out browser has no session to lock. The provider may
        // have answered after another tab started or completed a login.
        let current = sqlx::query(
            "DELETE FROM service.oauth_pending_logins \
             WHERE id = $1 AND exchanging AND expires_at > clock_timestamp() \
               AND NOT EXISTS (SELECT 1 FROM service.oauth_sign_outs WHERE account = $2 AND cutoff >= $3)",
        )
        .bind(fingerprint(state).as_slice())
        .bind(&grant.did)
        .bind(self.order)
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
        if keep_saved {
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

pub(super) async fn sign_out_everywhere(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    change(&server, &headers, Change::SignOutEverywhere).await
}

enum Change<'a> {
    Switch(&'a str),
    SignOut,
    SignOutAll,
    SignOutEverywhere,
}

async fn change(server: &Server, headers: &HeaderMap, change: Change<'_>) -> Result<Response, Error> {
    if !trusted_origin(headers, &server.origin) {
        return Err(Error::Forbidden);
    }
    let mut tx = server.pool.begin().await?;
    let everywhere = matches!(change, Change::SignOutEverywhere);
    if everywhere {
        // Two browsers can have the same pair of accounts in opposite orders.
        // Serialize cross-browser removals before either locks its own rows.
        sqlx::query("LOCK TABLE service.oauth_sign_outs IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await?;
    }
    let mut browser = Browser::load(server, headers, tx).await?;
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
        Change::SignOut | Change::SignOutEverywhere => {
            let selected = keep.remove(0);
            let removed = if everywhere {
                browser.end_account_sessions(&server.store).await?;
                Vec::new()
            } else {
                vec![selected]
            };
            // A saved account may have an interrupted background refresh.
            // Prefer a usable session without dropping any other accounts.
            let ready = browser.members.iter().skip(1).position(|m| !m.refreshing);
            (removed, ready)
        }
        Change::SignOutAll => (std::mem::take(&mut keep), None),
    };
    if let Some(index) = select.filter(|index| *index != 0) {
        let selected = keep.remove(index);
        keep.insert(0, selected);
    }
    let cookie = browser.commit(&keep, &removed).await?;
    let status = if removed.is_empty() || revoke_remote(server, &removed).await {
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
