//! Sealed OAuth state and browser sessions, shared by AppView instances.
//!
//! A cookie is a random bearer secret; PostgreSQL stores only its hash. Both
//! the grant and pending login are sealed under an operator-provided key and
//! bound to their row and purpose. No secret is included in errors or `Debug`.
//!
//! Refresh holds a per-session transaction advisory lock while an independently
//! committed poison marker is present. If a task or connection disappears
//! after the PDS may have consumed the token, the next reader removes the
//! poisoned session rather than ever returning that token again.

use std::collections::{HashMap, hash_map::Entry};
use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{AeadInPlace as _, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use chrono::{DateTime, Utc};
use motet_rules::world::Place;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgExecutor, PgPool, Postgres, Transaction};
use thiserror::Error;

#[path = "store/scene_continuation.rs"]
mod scene_continuation;

pub(in crate::auth) use scene_continuation::SceneSlot;

const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const SECRET_LEN: usize = 32;
const COOKIE_LEN: usize = 43;
const FORMAT: u8 = 1;
const SESSION_PURPOSE: &[u8; 28] = b"motet/appview/oauth/session\0";
const REENTRY_PURPOSE: &[u8; 28] = b"motet/appview/oauth/reentry\0";
const PENDING_PURPOSE: &[u8; 28] = b"motet/appview/oauth/pending\0";
const PRIVATE_PENDING_PURPOSE: &[u8; 28] = b"motet/appview/oauth/consent\0";
const RECEIPT_PURPOSE: &[u8; 28] = b"motet/appview/oauth/receipt\0";
const RECEIPT_PROOF_SECONDS: i64 = 120;
const MEMBERS_WORLD_PURPOSE: &[u8; 28] = b"motet/members-world-attempt\0";
const MEMBERS_SCENE_OPEN_PURPOSE: &[u8; 28] = b"motet/members-scene-attempt\0";
const MEMBERS_POST_PURPOSE: &[u8; 28] = b"motet/members-post-attempt1\0";
const DIRECTORY_PURPOSE: &[u8; 28] = b"motet/member-directory/v1\0\0\0";
const PROGRESS_PURPOSE: &[u8; 28] = b"motet/member-scene-progress\0";
const DRAFT_PURPOSE: &[u8; 28] = b"motet/member-scene-draft/v1\0";
const NOTES_PURPOSE: &[u8; 28] = b"motet/appview/player-note/v1";
const CONTACT_PURPOSE: &[u8; 28] = b"motet/appview/inbox/contact\0";
const MAX_WAITERS_PER_SESSION: usize = 32;

fn members_post_id(session: SessionRef, attempt: uuid::Uuid) -> RowId {
    let mut digest = Sha256::new();
    digest.update(session.as_bytes());
    digest.update(attempt.as_bytes());
    digest.finalize().into()
}
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const POOL_TIMEOUT: Duration = Duration::from_secs(2);
const INITIAL_BACKOFF: Duration = Duration::from_millis(10);
const MAX_BACKOFF: Duration = Duration::from_millis(200);

type RowId = [u8; 32];
type StoredSession = (Vec<u8>, i64, bool);

// Distinct key domains keep receipt proof rows out of both OAuth callback namespaces.
fn receipt_id(reference: &SessionRef, generation: i64, scope: &[u8]) -> RowId {
    let mut digest = Sha256::new();
    digest.update(RECEIPT_PURPOSE);
    digest.update(reference.as_bytes());
    digest.update(generation.to_be_bytes());
    digest.update(scope);
    digest.finalize().into()
}

struct PendingRow {
    id: RowId,
    binding: RowId,
    sealed: Vec<u8>,
    expires_at: DateTime<Utc>,
}

pub(super) struct LoginSlot {
    id: RowId,
    pub(super) binding: String,
}

impl LoginSlot {
    // The random placeholder ID never leaves the server. No OAuth credentials
    // exist yet. A cancelled request expires even if the browser never returns.
    pub(super) async fn reserve(tx: &mut Transaction<'_, Postgres>, binding: String) -> Result<Self, StoreError> {
        let mut id = [0; 32];
        getrandom::fill(&mut id).map_err(|_| StoreError::Random)?;
        PendingRow {
            id,
            binding: hash(&binding),
            sealed: Vec::new(),
            expires_at: Utc::now() + chrono::Duration::seconds(super::LOGIN_SECONDS),
        }
        .replace_login(&mut **tx)
        .await?;
        // Prune abandoned ordinary logins in small batches without waiting
        // for callbacks or touching private consent and receipt proofs.
        sqlx::query(
            "DELETE FROM service.oauth_pending_logins WHERE id IN ( \
               SELECT id FROM service.oauth_pending_logins WHERE exchanging IS NOT NULL \
                 AND expires_at <= statement_timestamp() LIMIT 16 FOR UPDATE SKIP LOCKED)",
        )
        .execute(&mut **tx)
        .await?;
        Ok(Self { id, binding })
    }

    // PAR can finish after a later sign-in, switch or logout. Only replace
    // this reservation. Never insert a new row after contacting the provider.
    pub(super) async fn activate<T: Serialize + Sync>(
        &self,
        store: &SessionStore,
        state: &str,
        pending: &T,
    ) -> Result<bool, StoreError> {
        let id = hash(state);
        let sealed = store.seal(PENDING_PURPOSE, &id, pending)?;
        let result = sqlx::query(
            "UPDATE service.oauth_pending_logins SET id = $3, sealed = $4 \
             WHERE id = $1 AND browser_binding = $2 AND NOT exchanging AND octet_length(sealed) = 0 \
               AND expires_at > clock_timestamp()",
        )
        .bind(self.id.as_slice())
        .bind(hash(&self.binding).as_slice())
        .bind(id.as_slice())
        .bind(sealed)
        .execute(&store.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}

impl PendingRow {
    async fn replace_login<'e>(self, exec: impl PgExecutor<'e>) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO service.oauth_pending_logins (id, browser_binding, sealed, expires_at, exchanging) \
             VALUES ($1, $2, $3, $4, false) \
             ON CONFLICT (browser_binding) WHERE exchanging IS NOT NULL DO UPDATE SET \
                 id = EXCLUDED.id, sealed = EXCLUDED.sealed, expires_at = EXCLUDED.expires_at, exchanging = false",
        )
        .bind(self.id.as_slice())
        .bind(self.binding.as_slice())
        .bind(self.sealed)
        .bind(self.expires_at)
        .execute(exec)
        .await?;
        Ok(())
    }

    async fn insert<'e>(self, exec: impl PgExecutor<'e>) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO service.oauth_pending_logins (id, browser_binding, sealed, expires_at) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(self.id.as_slice())
        .bind(self.binding.as_slice())
        .bind(self.sealed)
        .bind(self.expires_at)
        .execute(exec)
        .await?;
        Ok(())
    }
}

/// A persistent reference to a session, not a browser bearer cookie.
///
/// The reference is a hash of the random cookie. Reconstruct it from the
/// database with [`SessionRef::from_db`] and never send it to a browser.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionRef(RowId);

impl fmt::Debug for SessionRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionRef([redacted])")
    }
}

impl SessionRef {
    /// Hashes a syntactically valid opaque browser cookie.
    #[must_use]
    pub fn from_cookie(cookie: &str) -> Option<Self> {
        cookie_id(cookie).map(Self)
    }

    /// Restores a previously persisted 32-byte session reference.
    #[must_use]
    pub fn from_db(bytes: &[u8]) -> Option<Self> {
        <RowId>::try_from(bytes).ok().map(Self)
    }

    /// Returns the persistence-safe reference bytes, never the browser cookie.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// A storage error, with no bearer or cryptographic material in its message.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("OAuth storage database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("the OAuth storage key file could not be read: {0}")]
    KeyFile(#[source] std::io::Error),
    #[error("the OAuth storage key must contain 32 raw bytes or standard base64")]
    InvalidKey,
    #[error("the operating system random source failed")]
    Random,
    #[error("OAuth state could not be serialized")]
    Serialize,
    #[error("sealed OAuth state could not be opened")]
    Unseal,
    #[error("the remote OAuth refresh failed; the session was invalidated")]
    Refresh,
    #[error("the session generation moved backwards")]
    Generation,
    #[error("the OAuth session is busy; try again")]
    Busy,
}

/// A decrypted session and the generation observed by its reader.
///
/// Pass `generation` to [`SessionStore::refresh`] when the grant needs renewal.
/// The grant is intentionally omitted from `Debug`.
pub struct Session<T> {
    pub grant: T,
    pub generation: i64,
}

impl<T> fmt::Debug for Session<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("grant", &"[redacted]")
            .field("generation", &self.generation)
            .finish()
    }
}

/// PostgreSQL OAuth state sealed with an external 256-bit key.
#[derive(Clone)]
pub struct SessionStore {
    pool: PgPool,
    locks: PgPool,
    waiters: Arc<Mutex<HashMap<RowId, usize>>>,
    cipher: XChaCha20Poly1305,
    contact_limit: hmac::Hmac<Sha256>,
    progress_lookup: hmac::Hmac<Sha256>,
    draft_lookup: hmac::Hmac<Sha256>,
    notes_lookup: hmac::Hmac<Sha256>,
}

impl fmt::Debug for SessionStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionStore([redacted])")
    }
}

// A database copy must not let anyone match a scene's readers by guessing DIDs.
fn personal_scene_id(mut mac: hmac::Hmac<Sha256>, actor: &str, space: &str, generation: u64) -> RowId {
    use hmac::Mac as _;
    mac.update(actor.as_bytes());
    mac.update(&[0]);
    mac.update(space.as_bytes());
    mac.update(&generation.to_be_bytes());
    mac.finalize().into_bytes().into()
}

fn lookup_mac(key: &[u8; 32], purpose: &[u8]) -> hmac::Hmac<Sha256> {
    use hmac::Mac as _;
    let mut mac = <hmac::Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(purpose);
    mac
}

impl SessionStore {
    /// Uses a key supplied by the operator; do not store it in PostgreSQL.
    #[must_use]
    pub fn new(pool: PgPool, key: [u8; 32]) -> Self {
        // A held coordinator transaction must not consume a connection needed
        // to commit the poison marker or replacement grant.
        let locks = PgPoolOptions::new()
            .max_connections(5)
            .acquire_timeout(POOL_TIMEOUT)
            .connect_lazy_with((*pool.connect_options()).clone());
        Self {
            pool,
            locks,
            waiters: Arc::new(Mutex::new(HashMap::new())),
            cipher: XChaCha20Poly1305::new((&key).into()),
            contact_limit: lookup_mac(&key, b"motet/appview/inbox/rate-limit\0"),
            progress_lookup: lookup_mac(&key, b"motet/appview/member-progress/lookup/v1\0"),
            notes_lookup: lookup_mac(&key, b"motet/appview/player-note/lookup/v1\0"),
            draft_lookup: lookup_mac(&key, b"motet/appview/member-draft/lookup/v1\0"),
        }
    }

    /// Loads 32 raw bytes, or standard base64 with surrounding whitespace.
    pub fn from_file(pool: PgPool, path: &Path) -> Result<Self, StoreError> {
        let contents = std::fs::read(path).map_err(StoreError::KeyFile)?;
        let key = if let Ok(raw) = <[u8; SECRET_LEN]>::try_from(contents.as_slice()) {
            raw
        } else {
            let text = std::str::from_utf8(&contents).map_err(|_| StoreError::InvalidKey)?;
            STANDARD
                .decode(text.trim())
                .ok()
                .and_then(|bytes| <[u8; SECRET_LEN]>::try_from(bytes).ok())
                .ok_or(StoreError::InvalidKey)?
        };
        Ok(Self::new(pool, key))
    }

    /// Stores a complete OAuth grant and returns a fresh, opaque browser secret.
    ///
    /// `expires_at` is the browser session's absolute expiry, not the access
    /// token's expiry. The caller must also check the access token's lifetime.
    pub async fn create_session<T: Serialize + Sync>(
        &self,
        grant: &T,
        expires_at: DateTime<Utc>,
    ) -> Result<String, StoreError> {
        let mut tx = self.pool.begin().await?;
        let cookie = self.insert_session(&mut tx, grant, expires_at).await?;
        tx.commit().await?;
        Ok(cookie)
    }

    pub(super) async fn insert_session<T: Serialize + Sync>(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        grant: &T,
        expires_at: DateTime<Utc>,
    ) -> Result<String, StoreError> {
        let mut secret = [0; SECRET_LEN];
        getrandom::fill(&mut secret).map_err(|_| StoreError::Random)?;
        let cookie = URL_SAFE_NO_PAD.encode(secret);
        let id = hash(&cookie);
        let (sealed, account) = self.seal_with_account_hint(SESSION_PURPOSE, &id, grant)?;
        sqlx::query("INSERT INTO service.oauth_sessions (id, account, sealed, expires_at) VALUES ($1, $2, $3, $4)")
            .bind(id.as_slice())
            .bind(account.as_deref())
            .bind(sealed)
            .bind(expires_at)
            .execute(&mut **tx)
            .await?;
        sqlx::query("INSERT INTO service.oauth_session_locks (id) VALUES ($1)")
            .bind(id.as_slice())
            .execute(&mut **tx)
            .await?;
        Ok(cookie)
    }

    /// Swap the grant of a session whose row the caller holds locked and
    /// return the old one for revocation. The caller must also advance the
    /// generation in `tx`, which fences refreshes, consents and private reads
    /// that started from the old grant.
    pub(super) async fn replace_grant<T: Serialize + DeserializeOwned + Send + Sync>(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        reference: &SessionRef,
        grant: &T,
    ) -> Result<Option<T>, StoreError> {
        let id = &reference.0;
        let sealed: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT sealed FROM service.oauth_sessions \
             WHERE id = $1 AND NOT refreshing AND NOT revoked AND expires_at > clock_timestamp() FOR UPDATE",
        )
        .bind(id.as_slice())
        .fetch_optional(&mut **tx)
        .await?;
        let Some(sealed) = sealed else { return Ok(None) };
        let previous = self.open(SESSION_PURPOSE, id, sealed)?;
        // The account just signed in again, so service callers prefer this
        // grant. Private attempts expire with the session: never extend it.
        sqlx::query("UPDATE service.oauth_sessions SET sealed = $2, created_at = clock_timestamp() WHERE id = $1")
            .bind(id.as_slice())
            .bind(self.seal(SESSION_PURPOSE, id, grant)?)
            .execute(&mut **tx)
            .await?;
        // An ordinary grant lacks exact scene consent. Let the user approve
        // the same choice again and leave its old callback nothing to finish.
        sqlx::query(
            "UPDATE service.members_scene_continuations SET status = 'selected', authorization_nonce = NULL \
             WHERE session_id = $1 AND status IN ('authorizing', 'ready')",
        )
        .bind(id.as_slice())
        .execute(&mut **tx)
        .await?;
        Ok(Some(previous))
    }

    /// Browser authentication must reject a single saved secret, even though
    /// internal jobs can still use its original persistent reference.
    pub(super) async fn browser_session<T: DeserializeOwned>(
        &self,
        reference: SessionRef,
        binding: Option<&[u8]>,
        observe_only: bool,
    ) -> Result<Option<Session<T>>, StoreError> {
        let read = || {
            sqlx::query_as::<_, StoredSession>(
                "SELECT sealed, generation, refreshing FROM service.oauth_sessions \
                 WHERE id = $1 AND browser_binding IS NOT DISTINCT FROM $2 \
                   AND NOT revoked AND expires_at > clock_timestamp()",
            )
            .bind(reference.as_bytes())
            .bind(binding)
            .fetch_optional(&self.pool)
        };
        let mut row = read().await?;
        if !observe_only && row.as_ref().is_some_and(|row| row.2) {
            // A switch can race the end of a refresh. Check the cookie again
            // rather than authorizing solely on the saved session reference.
            if self.get_session_by_ref::<T>(&reference).await?.is_none() {
                return Ok(None);
            }
            row = read().await?;
        }
        row.filter(|row| !row.2)
            .map(|row| self.open_session(&reference.0, row))
            .transpose()
    }

    pub(super) fn session_identity<T: DeserializeOwned>(
        &self,
        reference: SessionRef,
        sealed: Vec<u8>,
    ) -> Result<T, StoreError> {
        self.open(SESSION_PURPOSE, &reference.0, sealed)
    }

    // A remote sign-out must leave no provider credentials. Keep just the DID
    // to check a fresh login, under a purpose that cannot open as a session.
    pub(super) fn seal_reentry(&self, reference: SessionRef, did: &str) -> Result<Vec<u8>, StoreError> {
        self.seal(REENTRY_PURPOSE, &reference.0, &did)
    }

    pub(super) fn open_reentry(&self, reference: SessionRef, sealed: Vec<u8>) -> Result<String, StoreError> {
        self.open(REENTRY_PURPOSE, &reference.0, sealed)
    }

    /// Reads a live grant. An active refresh is awaited rather than mistaken
    /// for a logout; an abandoned refresh invalidates the session. If the
    /// wait limit is reached, it returns [`StoreError::Busy`] without a grant.
    pub async fn get_session<T: DeserializeOwned>(&self, cookie: &str) -> Result<Option<Session<T>>, StoreError> {
        let Some(reference) = SessionRef::from_cookie(cookie) else {
            return Ok(None);
        };
        self.get_session_by_ref(&reference).await
    }

    /// Reads a session from its persistent reference, with the same expiry,
    /// revocation and refresh guarantees as [`Self::get_session`].
    pub async fn get_session_by_ref<T: DeserializeOwned>(
        &self,
        reference: &SessionRef,
    ) -> Result<Option<Session<T>>, StoreError> {
        let id = &reference.0;
        let Some(row) = self.read_session(id).await? else {
            return Ok(None);
        };
        if !row.2 {
            return self.open_session(id, row).map(Some);
        }
        let Some(mut tx) = self.lock_session(id).await? else {
            return Ok(None);
        };
        let result = match self.read_session(id).await? {
            Some(row) if !row.2 => Some(self.open_session(id, row)?),
            Some(row) => {
                invalidate_locked(&mut tx, id, Some(row.1)).await?;
                None
            }
            None => None,
        };
        tx.commit().await?;
        Ok(result)
    }

    /// Observe a grant without triggering refresh recovery or changing the session.
    pub(super) async fn stable_session<T: DeserializeOwned>(
        &self,
        reference: &SessionRef,
    ) -> Result<Option<Session<T>>, StoreError> {
        self.read_session(&reference.0)
            .await?
            .filter(|row| !row.2)
            .map(|row| self.open_session(&reference.0, row))
            .transpose()
    }

    /// Install an independently consented grant only over the generation the
    /// user started with. Unlike refresh, no old PDS credential was consumed.
    pub(super) async fn install_consent<T: Serialize + Sync>(
        &self,
        reference: &SessionRef,
        expected_generation: i64,
        grant: &T,
    ) -> Result<bool, StoreError> {
        self.install_consent_with_proof(reference, expected_generation, grant, None)
            .await
    }

    /// Commit the replacement grant and one matching pending receipt proof together.
    pub(super) async fn install_receipt_consent<T: Serialize + Sync>(
        &self,
        reference: &SessionRef,
        expected_generation: i64,
        grant: &T,
        scope: &[u8],
    ) -> Result<bool, StoreError> {
        let generation = expected_generation.checked_add(1).ok_or(StoreError::Generation)?;
        let id = receipt_id(reference, generation, scope);
        let proof = PendingRow {
            id,
            binding: reference.0,
            sealed: self.seal(RECEIPT_PURPOSE, &id, &scope)?,
            expires_at: Utc::now() + chrono::Duration::seconds(RECEIPT_PROOF_SECONDS),
        };
        self.install_consent_with_proof(reference, expected_generation, grant, Some(proof))
            .await
    }

    async fn install_consent_with_proof<T: Serialize + Sync>(
        &self,
        reference: &SessionRef,
        expected_generation: i64,
        grant: &T,
        proof: Option<PendingRow>,
    ) -> Result<bool, StoreError> {
        let id = &reference.0;
        let sealed = self.seal(SESSION_PURPOSE, id, grant)?;
        let Some(mut tx) = self.lock_session(id).await? else {
            return Ok(false);
        };
        if !Self::write_consent_grant(&mut tx, id, expected_generation, sealed).await? {
            return Ok(false);
        }
        if let Some(proof) = proof {
            proof.insert(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn write_consent_grant(
        tx: &mut Transaction<'_, Postgres>,
        id: &RowId,
        expected_generation: i64,
        sealed: Vec<u8>,
    ) -> Result<bool, StoreError> {
        let result = sqlx::query(
            "UPDATE service.oauth_sessions SET sealed = $3, generation = generation + 1 \
             WHERE id = $1 AND generation = $2 AND NOT refreshing AND NOT revoked AND expires_at > clock_timestamp()",
        )
        .bind(id.as_slice())
        .bind(expected_generation)
        .bind(sealed)
        .execute(&mut **tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// One caller in one live browser generation can spend the exact receipt proof.
    pub(super) async fn consume_receipt_proof(
        &self,
        reference: &SessionRef,
        generation: i64,
        scope: &[u8],
    ) -> Result<bool, StoreError> {
        let Some(mut tx) = self.lock_session(&reference.0).await? else {
            return Ok(false);
        };
        let id = receipt_id(reference, generation, scope);
        let sealed: Option<Vec<u8>> = sqlx::query_scalar(
            "DELETE FROM service.oauth_pending_logins AS pending USING service.oauth_sessions AS session \
             WHERE pending.id = $1 AND pending.browser_binding = $2 AND pending.expires_at > clock_timestamp() \
               AND session.id = $2 AND session.generation = $3 AND NOT session.refreshing AND NOT session.revoked \
               AND session.expires_at > clock_timestamp() RETURNING pending.sealed",
        )
        .bind(id.as_slice())
        .bind(reference.as_bytes())
        .bind(generation)
        .fetch_optional(&mut *tx)
        .await?;
        let matched = sealed
            .map(|sealed| self.open::<Vec<u8>>(RECEIPT_PURPOSE, &id, sealed))
            .transpose()?
            .is_some_and(|expected| expected == scope);
        tx.commit().await?;
        Ok(matched)
    }

    /// Renews one generation at most once across all AppView instances.
    ///
    /// A concurrent caller that observed an older generation receives the
    /// committed replacement without invoking `refresh`. Any remote error is
    /// treated as ambiguous and invalidates the session. If this future is
    /// cancelled after the marker commits, the next reader invalidates it.
    /// If the replacement commit is ambiguous, only a newer committed grant
    /// read back from PostgreSQL may be returned.
    /// Contention past the bounded wait returns [`StoreError::Busy`], without
    /// changing or exposing the grant.
    pub async fn refresh<T, F, Fut, E>(
        &self,
        cookie: &str,
        observed_generation: i64,
        refresh: F,
    ) -> Result<Option<Session<T>>, StoreError>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(T) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let Some(reference) = SessionRef::from_cookie(cookie) else {
            return Ok(None);
        };
        self.refresh_by_ref(&reference, observed_generation, refresh).await
    }

    /// Renews a session by persistent reference with the same serialized,
    /// fail-closed refresh semantics as [`Self::refresh`].
    pub async fn refresh_by_ref<T, F, Fut, E>(
        &self,
        reference: &SessionRef,
        observed_generation: i64,
        refresh: F,
    ) -> Result<Option<Session<T>>, StoreError>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(T) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let id = &reference.0;
        let Some(mut tx) = self.lock_session(id).await? else {
            return Ok(None);
        };
        let Some(row) = self.read_session(id).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        if row.2 {
            invalidate_locked(&mut tx, id, Some(row.1)).await?;
            tx.commit().await?;
            return Ok(None);
        }
        if row.1 > observed_generation {
            let session = self.open_session(id, row)?;
            tx.commit().await?;
            return Ok(Some(session));
        }
        if row.1 < observed_generation {
            return Err(StoreError::Generation);
        }
        let grant = self.open_session::<T>(id, row)?.grant;

        // This commit precedes the network call. Rolling back the lock
        // transaction can never restore a possibly consumed refresh token.
        let marked = sqlx::query(
            "UPDATE service.oauth_sessions SET refreshing = true \
             WHERE id = $1 AND generation = $2 AND NOT refreshing AND NOT revoked AND expires_at > clock_timestamp()",
        )
        .bind(id.as_slice())
        .bind(observed_generation)
        .execute(&self.pool)
        .await?;
        if marked.rows_affected() != 1 {
            tx.commit().await?;
            return Ok(None);
        }
        let Ok(grant) = refresh(grant).await else {
            invalidate_locked(&mut tx, id, Some(observed_generation)).await?;
            tx.commit().await?;
            return Err(StoreError::Refresh);
        };
        let sealed = match self.seal(SESSION_PURPOSE, id, &grant) {
            Ok(sealed) => sealed,
            Err(error) => {
                invalidate_locked(&mut tx, id, Some(observed_generation)).await?;
                tx.commit().await?;
                return Err(error);
            }
        };
        let updated: Result<Option<(i64, bool)>, sqlx::Error> = sqlx::query_as(
            "UPDATE service.oauth_sessions SET sealed = $1, generation = generation + 1, refreshing = false \
             WHERE id = $2 AND generation = $3 AND refreshing AND expires_at > clock_timestamp() \
             RETURNING generation, revoked",
        )
        .bind(sealed)
        .bind(id.as_slice())
        .bind(observed_generation)
        .fetch_optional(&self.pool)
        .await;
        match updated {
            Ok(Some((generation, revoked))) => {
                tx.commit().await?;
                Ok((!revoked).then_some(Session { grant, generation }))
            }
            Ok(None) => {
                tx.commit().await?;
                Ok(None)
            }
            Err(error) => {
                // A lost database response is not evidence that UPDATE failed.
                // If it did commit, its newer generation is the only safe grant.
                if let Some(row) = self.read_session(id).await? {
                    if !row.2 && row.1 > observed_generation {
                        let session = self.open_session(id, row)?;
                        tx.commit().await?;
                        return Ok(Some(session));
                    }
                    invalidate_locked(&mut tx, id, Some(observed_generation)).await?;
                }
                tx.commit().await?;
                Err(StoreError::Database(error))
            }
        }
    }

    /// Revokes the browser session and its grant, including during refresh.
    /// Deletion commits before waiting for an in-flight refresh to finish.
    pub async fn revoke(&self, cookie: &str) -> Result<(), StoreError> {
        let Some(id) = cookie_id(cookie) else {
            return Ok(());
        };
        sqlx::query("DELETE FROM service.oauth_sessions WHERE id = $1")
            .bind(id.as_slice())
            .execute(&self.pool)
            .await?;
        if let Some(mut tx) = self.lock_session(&id).await? {
            invalidate_locked(&mut tx, &id, None).await?;
            tx.commit().await?;
        }
        Ok(())
    }

    /// Immediately revokes a session and takes its latest safe grant for
    /// remote revocation. A refresh already in progress finishes first; if
    /// it was abandoned, its possibly consumed grant is never returned. A
    /// caller may retry after a busy error to finish an earlier revocation.
    pub async fn take_session<T: DeserializeOwned>(&self, cookie: &str) -> Result<Option<Session<T>>, StoreError> {
        let Some(id) = cookie_id(cookie) else {
            return Ok(None);
        };
        let marked = sqlx::query("UPDATE service.oauth_sessions SET revoked = true WHERE id = $1")
            .bind(id.as_slice())
            .execute(&self.pool)
            .await?;
        if marked.rows_affected() != 1 {
            return Ok(None);
        }
        let Some(mut tx) = self.lock_session(&id).await? else {
            return Ok(None);
        };
        let row: Option<StoredSession> =
            sqlx::query_as("SELECT sealed, generation, refreshing FROM service.oauth_sessions WHERE id = $1")
                .bind(id.as_slice())
                .fetch_optional(&mut *tx)
                .await?;
        let session = match row {
            Some(row) if !row.2 => self.open_session(&id, row).map(Some),
            _ => Ok(None),
        };
        // Even corrupt ciphertext must not leave a usable local session.
        invalidate_locked(&mut tx, &id, None).await?;
        tx.commit().await?;
        session
    }

    /// Replace this browser's previous ordinary login, even if its provider
    /// exchange is still in flight. Hash both the state and browser cookie.
    pub async fn store_pending<T: Serialize + Sync>(
        &self,
        state: &str,
        browser_binding: &str,
        pending: &T,
        expires_at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let id = hash(state);
        let sealed = self.seal(PENDING_PURPOSE, &id, pending)?;
        PendingRow {
            id,
            binding: hash(browser_binding),
            sealed,
            expires_at,
        }
        .replace_login(&self.pool)
        .await
    }

    pub(super) async fn store_private_pending<T: Serialize + Sync>(
        &self,
        state: &str,
        browser_binding: &str,
        pending: &T,
        expires_at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.store_pending_for(
            PRIVATE_PENDING_PURPOSE,
            state,
            hash(browser_binding),
            pending,
            expires_at,
        )
        .await
    }

    async fn store_pending_for<T: Serialize + Sync>(
        &self,
        purpose: &[u8; 28],
        state: &str,
        binding: RowId,
        pending: &T,
        expires_at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let id = hash(state);
        PendingRow {
            id,
            binding,
            sealed: self.seal(purpose, &id, pending)?,
            expires_at,
        }
        .insert(&self.pool)
        .await
    }

    /// Atomically consumes a live pending login for its original browser.
    /// A wrong binding does not consume another browser's login.
    pub async fn consume_pending<T: DeserializeOwned>(
        &self,
        state: &str,
        browser_binding: &str,
    ) -> Result<Option<T>, StoreError> {
        let id = hash(state);
        // Claim once before contacting the provider. Keep the row until the
        // session commits so a newer login can still supersede this exchange.
        // NOT leaves NULL unchanged: a private row stays outside the login
        // index even if a legacy caller tries to open it under this purpose.
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "UPDATE service.oauth_pending_logins SET exchanging = NOT exchanging \
             WHERE id = $1 AND browser_binding = $2 AND exchanging IS NOT TRUE AND octet_length(sealed) > 0 \
               AND expires_at > clock_timestamp() RETURNING sealed",
        )
        .bind(id.as_slice())
        .bind(hash(browser_binding).as_slice())
        .fetch_optional(&self.pool)
        .await?;
        row.map(|(sealed,)| self.open(PENDING_PURPOSE, &id, sealed)).transpose()
    }

    pub(super) async fn consume_private_pending<T: DeserializeOwned>(
        &self,
        state: &str,
        browser_binding: &str,
    ) -> Result<Option<T>, StoreError> {
        self.consume_pending_for(PRIVATE_PENDING_PURPOSE, state, hash(browser_binding))
            .await
    }

    async fn consume_pending_for<T: DeserializeOwned>(
        &self,
        purpose: &[u8; 28],
        state: &str,
        binding: RowId,
    ) -> Result<Option<T>, StoreError> {
        let id = hash(state);
        let row: Option<(Vec<u8>,)> = sqlx::query_as(
            "DELETE FROM service.oauth_pending_logins \
             WHERE id = $1 AND browser_binding = $2 AND expires_at > clock_timestamp() RETURNING sealed",
        )
        .bind(id.as_slice())
        .bind(binding.as_slice())
        .fetch_optional(&self.pool)
        .await?;
        row.map(|(sealed,)| self.open(purpose, &id, sealed)).transpose()
    }

    /// Removes expired sessions and pending logins and returns the number
    /// removed. Expiry is enforced by reads even when cleanup has not run.
    pub async fn expire(&self) -> Result<u64, StoreError> {
        // Delete sessions first; marker cleanup must never remove a live row's
        // coordinator, including one created by a concurrent transaction.
        let sessions = sqlx::query("DELETE FROM service.oauth_sessions WHERE expires_at <= clock_timestamp()")
            .execute(&self.pool)
            .await?
            .rows_affected();
        let pending = sqlx::query("DELETE FROM service.oauth_pending_logins WHERE expires_at <= clock_timestamp()")
            .execute(&self.pool)
            .await?
            .rows_affected();
        sqlx::query(
            "DELETE FROM service.oauth_session_locks AS l WHERE l.id IN ( \
             SELECT candidate.id FROM service.oauth_session_locks AS candidate \
             WHERE NOT EXISTS (SELECT 1 FROM service.oauth_sessions AS s WHERE s.id = candidate.id) \
             FOR UPDATE OF candidate SKIP LOCKED)",
        )
        .execute(&self.locks)
        .await?;
        sqlx::query("DELETE FROM service.service_auth_jti WHERE expires_at <= clock_timestamp()")
            .execute(&self.pool)
            .await?;
        Ok(sessions + pending)
    }

    /// Finds the newest live, unrevoked session for `account`.
    ///
    /// The `account` column is an untrusted lookup hint; the unsealed grant's
    /// DID must match `account` before the session is accepted.
    pub async fn find_account_session<T: DeserializeOwned>(
        &self,
        account: &str,
        did_of: impl Fn(&T) -> &str,
    ) -> Result<Option<(SessionRef, Session<T>)>, StoreError> {
        let candidates: Vec<(Vec<u8>,)> = sqlx::query_as(
            "SELECT id FROM service.oauth_sessions \
             WHERE account = $1 AND NOT revoked AND expires_at > clock_timestamp() \
             ORDER BY created_at DESC, id DESC LIMIT 8",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await?;
        for (raw_id,) in candidates {
            let Some(reference) = SessionRef::from_db(&raw_id) else {
                continue;
            };
            if let Some(session) = self.get_session_by_ref::<T>(&reference).await?
                && did_of(&session.grant) == account
            {
                return Ok(Some((reference, session)));
            }
        }
        Ok(None)
    }

    /// Atomically spends `(did, jti)` until `expires_at`. Returns `false` if
    /// the identifier is already live or `expires_at` is no longer in the future.
    pub async fn consume_service_jti(
        &self,
        did: &str,
        jti: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        sqlx::query(
            "DELETE FROM service.service_auth_jti WHERE ctid IN ( \
             SELECT ctid FROM service.service_auth_jti WHERE expires_at <= clock_timestamp() LIMIT 64)",
        )
        .execute(&self.pool)
        .await?;
        let inserted = sqlx::query(
            "INSERT INTO service.service_auth_jti (did, jti, expires_at) \
             SELECT $1, $2, $3 WHERE $3 > clock_timestamp() \
             ON CONFLICT (did, jti) DO UPDATE SET expires_at = EXCLUDED.expires_at \
             WHERE service.service_auth_jti.expires_at <= clock_timestamp() \
               AND EXCLUDED.expires_at > clock_timestamp()",
        )
        .bind(did)
        .bind(jti)
        .bind(expires_at)
        .execute(&self.pool)
        .await?;
        Ok(inserted.rows_affected() == 1)
    }

    async fn read_session(&self, id: &RowId) -> Result<Option<StoredSession>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT sealed, generation, refreshing FROM service.oauth_sessions \
             WHERE id = $1 AND NOT revoked AND expires_at > clock_timestamp()",
        )
        .bind(id.as_slice())
        .fetch_optional(&self.pool)
        .await?)
    }

    async fn lock_session(&self, id: &RowId) -> Result<Option<Transaction<'static, Postgres>>, StoreError> {
        let waiter = SessionWaiter::register(&self.waiters, id)?;
        // Two-int advisory keys are disjoint from the bigint outbox namespace.
        let result = tokio::time::timeout(LOCK_TIMEOUT, async {
            let mut backoff = INITIAL_BACKOFF;
            loop {
                let mut tx = self.locks.begin().await?;
                let row: Option<(i64,)> =
                    sqlx::query_as("SELECT advisory_key FROM service.oauth_session_locks WHERE id = $1")
                        .bind(id.as_slice())
                        .fetch_optional(&mut *tx)
                        .await?;
                let Some((key,)) = row else {
                    tx.commit().await?;
                    return Ok(None);
                };
                let [first, second, third, fourth, fifth, sixth, seventh, eighth] = key.to_be_bytes();
                let (acquired,): (bool,) = sqlx::query_as("SELECT pg_try_advisory_xact_lock($1, $2)")
                    .bind(i32::from_be_bytes([first, second, third, fourth]))
                    .bind(i32::from_be_bytes([fifth, sixth, seventh, eighth]))
                    .fetch_one(&mut *tx)
                    .await?;
                if acquired {
                    // Migration 0002's row-lock comment predates the advisory
                    // lock cutover. Pin this exact marker without waiting so a
                    // deleted row cannot be recreated under a different key.
                    let row: Option<(i32,)> = sqlx::query_as(
                        "SELECT 1 FROM service.oauth_session_locks \
                         WHERE id = $1 AND advisory_key = $2 FOR KEY SHARE SKIP LOCKED",
                    )
                    .bind(id.as_slice())
                    .bind(key)
                    .fetch_optional(&mut *tx)
                    .await?;
                    if row.is_none() {
                        tx.commit().await?;
                        return Ok(None);
                    }
                    return Ok(Some(tx));
                }
                // Never occupy a connection while another session holder runs.
                tx.rollback().await?;
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        })
        .await
        .map_err(|_| StoreError::Busy)?;
        drop(waiter);
        result
    }

    // A canceled enrollment still counts towards request limits, but must not
    // leave a table of addresses that can be read or matched without the key.
    pub(super) fn contact_bucket(&self, domain: &str, value: &str) -> Vec<u8> {
        use hmac::Mac as _;
        let mut mac = self.contact_limit.clone();
        mac.update(domain.as_bytes());
        mac.update(&[0]);
        mac.update(value.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }

    pub(super) fn seal_contact(
        &self,
        revision: uuid::Uuid,
        contact: &super::inbox_email::Contact,
    ) -> Result<Vec<u8>, StoreError> {
        self.seal(CONTACT_PURPOSE, &Sha256::digest(revision.as_bytes()).into(), contact)
    }

    pub(super) fn open_contact(
        &self,
        revision: uuid::Uuid,
        sealed: Vec<u8>,
    ) -> Result<super::inbox_email::Contact, StoreError> {
        self.open(CONTACT_PURPOSE, &Sha256::digest(revision.as_bytes()).into(), sealed)
    }

    pub(crate) fn seal_directory<T: Serialize>(&self, id: &RowId, value: &T) -> Result<Vec<u8>, StoreError> {
        self.seal(DIRECTORY_PURPOSE, id, value)
    }

    pub(crate) fn open_directory<T: DeserializeOwned>(&self, id: &RowId, sealed: Vec<u8>) -> Result<T, StoreError> {
        self.open(DIRECTORY_PURPOSE, id, sealed)
    }

    pub(crate) fn notes_id(&self, actor: &str, world: &str) -> RowId {
        // Unlike a scene draft, the player's notebook survives changes to the World roster.
        personal_scene_id(self.notes_lookup.clone(), actor, world, 0)
    }

    pub(crate) fn seal_notes<T: Serialize>(&self, id: &RowId, value: &T) -> Result<Vec<u8>, StoreError> {
        self.seal(NOTES_PURPOSE, id, value)
    }

    pub(crate) fn open_notes<T: DeserializeOwned>(&self, id: &RowId, sealed: Vec<u8>) -> Result<T, StoreError> {
        self.open(NOTES_PURPOSE, id, sealed)
    }

    pub(crate) fn draft_id(&self, actor: &str, space: &str, generation: u64) -> RowId {
        personal_scene_id(self.draft_lookup.clone(), actor, space, generation)
    }

    pub(crate) fn seal_draft<T: Serialize>(&self, id: &RowId, value: &T) -> Result<Vec<u8>, StoreError> {
        self.seal(DRAFT_PURPOSE, id, value)
    }

    pub(crate) fn open_draft<T: DeserializeOwned>(&self, id: &RowId, sealed: Vec<u8>) -> Result<T, StoreError> {
        self.open(DRAFT_PURPOSE, id, sealed)
    }

    pub(crate) fn progress_id(&self, actor: &str, space: &str, generation: u64) -> RowId {
        personal_scene_id(self.progress_lookup.clone(), actor, space, generation)
    }

    pub(crate) fn seal_progress(&self, id: &RowId, place: Place) -> Result<Vec<u8>, StoreError> {
        self.seal(PROGRESS_PURPOSE, id, &place)
    }

    pub(crate) fn open_progress(&self, id: &RowId, sealed: Vec<u8>) -> Result<Place, StoreError> {
        self.open(PROGRESS_PURPOSE, id, sealed)
    }

    pub(crate) fn seal_members_world<T: Serialize>(&self, id: uuid::Uuid, value: &T) -> Result<Vec<u8>, StoreError> {
        self.seal(MEMBERS_WORLD_PURPOSE, &Sha256::digest(id.as_bytes()).into(), value)
    }

    pub(crate) fn open_members_world<T: DeserializeOwned>(
        &self,
        id: uuid::Uuid,
        sealed: Vec<u8>,
    ) -> Result<T, StoreError> {
        self.open(MEMBERS_WORLD_PURPOSE, &Sha256::digest(id.as_bytes()).into(), sealed)
    }

    pub(crate) fn seal_members_scene_open<T: Serialize>(
        &self,
        id: uuid::Uuid,
        value: &T,
    ) -> Result<Vec<u8>, StoreError> {
        self.seal(MEMBERS_SCENE_OPEN_PURPOSE, &Sha256::digest(id.as_bytes()).into(), value)
    }

    pub(crate) fn open_members_scene_open<T: DeserializeOwned>(
        &self,
        id: uuid::Uuid,
        sealed: Vec<u8>,
    ) -> Result<T, StoreError> {
        self.open(
            MEMBERS_SCENE_OPEN_PURPOSE,
            &Sha256::digest(id.as_bytes()).into(),
            sealed,
        )
    }

    pub(crate) fn seal_members_post<T: Serialize>(
        &self,
        session: SessionRef,
        attempt: uuid::Uuid,
        value: &T,
    ) -> Result<Vec<u8>, StoreError> {
        self.seal(MEMBERS_POST_PURPOSE, &members_post_id(session, attempt), value)
    }

    pub(crate) fn open_members_post<T: DeserializeOwned>(
        &self,
        session: SessionRef,
        attempt: uuid::Uuid,
        sealed: Vec<u8>,
    ) -> Result<T, StoreError> {
        self.open(MEMBERS_POST_PURPOSE, &members_post_id(session, attempt), sealed)
    }

    fn open_session<T: DeserializeOwned>(&self, id: &RowId, row: StoredSession) -> Result<Session<T>, StoreError> {
        Ok(Session {
            grant: self.open(SESSION_PURPOSE, id, row.0)?,
            generation: row.1,
        })
    }

    fn seal<T: Serialize>(&self, purpose: &[u8; 28], id: &RowId, value: &T) -> Result<Vec<u8>, StoreError> {
        self.seal_with_account_hint(purpose, id, value)
            .map(|(sealed, _)| sealed)
    }

    fn seal_with_account_hint<T: Serialize>(
        &self,
        purpose: &[u8; 28],
        id: &RowId,
        value: &T,
    ) -> Result<(Vec<u8>, Option<String>), StoreError> {
        #[derive(Deserialize)]
        struct AccountHint {
            did: Option<String>,
        }

        let mut nonce = [0; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| StoreError::Random)?;
        let aad = associated_data(purpose, id);
        let mut sealed = Vec::with_capacity(1 + NONCE_LEN + TAG_LEN + 128);
        sealed.push(FORMAT);
        sealed.extend_from_slice(&nonce);
        serde_json::to_writer(&mut sealed, value).map_err(|_| StoreError::Serialize)?;
        let plaintext = sealed.get_mut(1 + NONCE_LEN..).ok_or(StoreError::Unseal)?;
        let account = serde_json::from_slice::<AccountHint>(plaintext)
            .ok()
            .and_then(|hint| hint.did)
            .filter(|did| !did.is_empty());
        let tag = self
            .cipher
            .encrypt_in_place_detached(&XNonce::from(nonce), &aad, plaintext)
            .map_err(|_| StoreError::Unseal)?;
        sealed.extend_from_slice(&tag);
        Ok((sealed, account))
    }

    fn open<T: DeserializeOwned>(&self, purpose: &[u8; 28], id: &RowId, mut sealed: Vec<u8>) -> Result<T, StoreError> {
        let (&format, rest) = sealed.split_first().ok_or(StoreError::Unseal)?;
        if format != FORMAT {
            return Err(StoreError::Unseal);
        }
        let (nonce, _) = rest.split_at_checked(NONCE_LEN).ok_or(StoreError::Unseal)?;
        let nonce = <[u8; NONCE_LEN]>::try_from(nonce).map_err(|_| StoreError::Unseal)?;
        let aad = associated_data(purpose, id);
        let body = sealed.get_mut(1 + NONCE_LEN..).ok_or(StoreError::Unseal)?;
        let tag_offset = body.len().checked_sub(TAG_LEN).ok_or(StoreError::Unseal)?;
        let (ciphertext, tag) = body.split_at_mut(tag_offset);
        let tag = <[u8; TAG_LEN]>::try_from(&*tag).map_err(|_| StoreError::Unseal)?;
        self.cipher
            .decrypt_in_place_detached(&XNonce::from(nonce), &aad, ciphertext, &Tag::from(tag))
            .map_err(|_| StoreError::Unseal)?;
        serde_json::from_slice(ciphertext).map_err(|_| StoreError::Unseal)
    }
}

impl super::Server {
    pub(crate) fn members_world_seal(&self) -> &SessionStore {
        &self.store
    }

    pub(crate) fn members_world_read_is_same_origin(&self, headers: &axum::http::HeaderMap) -> bool {
        let foreign = headers
            .get("sec-fetch-site")
            .is_some_and(|site| !matches!(site.as_bytes(), b"same-origin" | b"none"));
        !foreign && (!headers.contains_key(axum::http::header::ORIGIN) || super::trusted_origin(headers, &self.origin))
    }
}

// The guard is dropped on success, error, timeout and cancellation. Its
// synchronous mutex is held only for the count update, never across an await.
struct SessionWaiter<'a> {
    waiters: &'a Mutex<HashMap<RowId, usize>>,
    id: RowId,
}

impl<'a> SessionWaiter<'a> {
    fn register(waiters: &'a Mutex<HashMap<RowId, usize>>, id: &RowId) -> Result<Self, StoreError> {
        let mut counts = waiters.lock().map_err(|_| StoreError::Busy)?;
        let count = counts.entry(*id).or_default();
        if *count >= MAX_WAITERS_PER_SESSION {
            return Err(StoreError::Busy);
        }
        *count += 1;
        drop(counts);
        Ok(Self { waiters, id: *id })
    }
}

impl Drop for SessionWaiter<'_> {
    fn drop(&mut self) {
        let Ok(mut counts) = self.waiters.lock() else {
            return;
        };
        if let Entry::Occupied(mut entry) = counts.entry(self.id) {
            if *entry.get() == 1 {
                entry.remove();
            } else {
                *entry.get_mut() -= 1;
            }
        }
    }
}

// Explicit revocation is unconditional. Failed or interrupted refreshes can
// remove only their own marker, never the DID left by a remote sign-out.
async fn invalidate_locked(
    tx: &mut Transaction<'_, Postgres>,
    id: &RowId,
    refresh_generation: Option<i64>,
) -> Result<(), StoreError> {
    let removed = sqlx::query(
        "DELETE FROM service.oauth_sessions WHERE id = $1 \
         AND ($2::bigint IS NULL OR (refreshing AND generation = $2))",
    )
    .bind(id.as_slice())
    .bind(refresh_generation)
    .execute(&mut **tx)
    .await?;
    if refresh_generation.is_some() && removed.rows_affected() == 0 {
        return Ok(());
    }
    sqlx::query("DELETE FROM service.oauth_session_locks WHERE id = $1")
        .bind(id.as_slice())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) fn hash(secret: &str) -> RowId {
    Sha256::digest(secret.as_bytes()).into()
}

fn cookie_id(cookie: &str) -> Option<RowId> {
    let mut decoded = [0; SECRET_LEN + 1];
    if cookie.len() != COOKIE_LEN || URL_SAFE_NO_PAD.decode_slice(cookie, &mut decoded).ok()? != SECRET_LEN {
        return None;
    }
    Some(hash(cookie))
}

fn associated_data(purpose: &[u8; 28], id: &RowId) -> [u8; 60] {
    let mut aad = [0; 60];
    let (purpose_slot, id_slot) = aad.split_at_mut(28);
    purpose_slot.copy_from_slice(purpose);
    id_slot.copy_from_slice(id);
    aad
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// A failed proof insert must not commit a new session grant or generation.
    #[tokio::test]
    #[ignore = "integration: PostgreSQL"]
    async fn receipt_consent_rolls_back_if_its_proof_cannot_be_installed() {
        let pool = motet_testkit::services::database().await;
        crate::MIGRATOR.run(&pool).await.expect("migrations");
        let store = SessionStore::new(pool.clone(), [62; 32]);
        let original = json!({"did":"did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "scope":"initial grant"});
        let expires_at = Utc::now() + chrono::Duration::minutes(1);
        let cookie = store.create_session(&original, expires_at).await.expect("session");
        let reference = SessionRef::from_cookie(&cookie).expect("session reference");
        let scope = b"one exact receipt intent";
        PendingRow {
            id: receipt_id(&reference, 1, scope),
            binding: reference.0,
            sealed: vec![1],
            expires_at,
        }
        .insert(&pool)
        .await
        .expect("force proof insert conflict");
        let candidate = json!({"did":"did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "scope":"receipt consent"});
        assert!(
            store
                .install_receipt_consent(&reference, 0, &candidate, scope)
                .await
                .is_err()
        );
        let stored = store
            .stable_session::<Value>(&reference)
            .await
            .expect("read")
            .expect("preserved session");
        assert_eq!(stored.generation, 0);
        assert_eq!(stored.grant, original);
        assert!(
            !store
                .consume_receipt_proof(&reference, 1, scope)
                .await
                .expect("unapproved generation")
        );
    }
}
