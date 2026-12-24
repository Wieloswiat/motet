//! Optional daily reminders. The PDS mailbox and legacy settings never enroll a player.

mod delivery;
mod enrollment;
mod transport;

use std::path::Path;
use std::sync::Arc;

use anyhow::Context as _;
use axum::Json;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use motet_xrpc::XrpcError;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;
use zeroize::Zeroize as _;

use super::Server;

#[async_trait::async_trait]
pub(super) trait Mailer: Send + Sync {
    async fn verify(&self, address: &str, code: &str) -> Result<(), ()>;
    async fn remind(&self, address: &str) -> Result<(), ()>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Contact {
    actor: String,
    address: String,
    code: Option<String>,
}

impl Drop for Contact {
    fn drop(&mut self) {
        self.address.zeroize();
        self.code.zeroize();
    }
}

/// Check the exact relay used by `serve`, without submitting a message or
/// loading any player addresses. Discard SMTP diagnostics, which can include secrets.
pub async fn check_inbox_email(path: &Path, origin: &str) -> anyhow::Result<()> {
    transport::load(path, origin)?.check().await
}

impl Server {
    /// Enable delivery using an operator-mounted secret file, before sharing the server.
    /// Reject incomplete or non-TLS settings rather than falling back to another relay.
    pub fn with_inbox_email(mut self: Arc<Self>, path: &Path) -> anyhow::Result<Arc<Self>> {
        let mail = transport::load(path, &self.origin)?;
        Arc::get_mut(&mut self)
            .context("configure Inbox email before sharing the auth server")?
            .mail = Some(Arc::new(mail));
        Ok(self)
    }

    /// Run only alongside the HTTP service. Archive replay never delivers mail.
    pub async fn run_inbox_email(self: Arc<Self>, shutdown: watch::Receiver<bool>) {
        delivery::run(self, shutdown).await;
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Command {
    Status {},
    Request { address: String },
    Verify { revision: Uuid, code: String },
    Remove { revision: Uuid },
}

struct Outcome {
    state: &'static str,
    revision: Option<Uuid>,
    hint: Option<String>,
    verification: Option<Contact>,
}

// Keep the response type separate: neither the address nor the verification
// code belongs in a browser reply, including responses to a lost send.
#[derive(Serialize)]
pub(super) struct Status {
    actor: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paused: Option<bool>,
}

const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) async fn handle(State(server): State<Arc<Server>>, request: Request) -> Result<Json<Status>, StatusCode> {
    let (parts, body) = request.into_parts();
    if parts.uri.query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut types = parts.headers.get_all(header::CONTENT_TYPE).iter();
    if !types
        .next()
        .is_some_and(|t| t.as_bytes().eq_ignore_ascii_case(b"application/json"))
        || types.next().is_some()
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let bytes = to_bytes(body, 2048).await.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let command = serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    let (actor, mut tx) = server
        .lock_browser_account(&parts.headers)
        .await
        .map_err(|error| match error {
            XrpcError::AuthRequired => StatusCode::UNAUTHORIZED,
            _ => UNAVAILABLE,
        })?;
    // Also serialize first-time requests, when there is no contact row to lock.
    sqlx::query("SET LOCAL statement_timeout = '5s'")
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 1801))")
        .bind(&actor)
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let outcome = enrollment::apply(&server, &mut tx, &actor, command).await;
    if let Err(status) = outcome
        && status.is_server_error()
    {
        return Err(status);
    }
    // A wrong code still spends a guess. Never keep locks across SMTP, and
    // never resend automatically if the relay's acknowledgment was lost.
    tx.commit().await.map_err(|_| UNAVAILABLE)?;
    let outcome = outcome?;
    if let Some(contact) = outcome.verification {
        let code = contact.code.as_deref().ok_or(UNAVAILABLE)?;
        let mail = server.mail.as_ref().ok_or(UNAVAILABLE)?;
        mail.verify(&contact.address, code).await.map_err(|()| UNAVAILABLE)?;
    }
    if !server
        .browser_account(&parts.headers)
        .await
        .is_ok_and(|did| did == actor)
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(Status {
        actor,
        state: outcome.state,
        revision: outcome.revision,
        hint: outcome.hint,
        paused: (server.mail.is_none() && matches!(outcome.state, "pending" | "daily")).then_some(true),
    }))
}
