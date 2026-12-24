//! Runs beside the PDS. Only this process holds the PDS administrator password.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, ensure};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse as _, Response};
use axum::{Json, Router, middleware, routing::post};
use motet_net::{Fetcher, Policy};
use motet_xrpc::XrpcError;
use motet_xrpc::limits::{self, Limits};
use serde_json::json;
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

use super::{Issued, Request, invalid, list_invites, response_body, unavailable, valid_code};

struct Gateway {
    credential: Zeroizing<String>,
    admin: Zeroizing<String>,
    client: Fetcher,
    origin: String,
}

/// The public AppView never opens this listener. The PDS is always on pod loopback.
pub async fn serve_proxy() -> anyhow::Result<()> {
    let credential = std::env::var("MOTET_INVITE_PASSWORD").context("invitation proxy credential")?;
    let admin = std::env::var("PDS_ADMIN_PASSWORD").context("PDS administrator password")?;
    let app = router(credential, admin, "http://127.0.0.1:4800".into())?;
    let listener = tokio::net::TcpListener::bind("0.0.0.0:4801").await?;
    axum::serve(listener, app).await?;
    Ok(())
}

pub(super) fn router(credential: String, admin: String, origin: String) -> anyhow::Result<Router> {
    ensure!(
        credential.trim().len() >= 32 && !admin.is_empty() && credential != admin,
        "configure an independent invitation credential"
    );
    let gateway = Gateway {
        credential: Zeroizing::new(credential),
        admin: Zeroizing::new(admin),
        client: Fetcher::new(Policy::default().allow_private())?,
        origin,
    };
    Ok(Router::new()
        .route("/invites", post(invite))
        .with_state(Arc::new(gateway))
        .layer(DefaultBodyLimit::max(128))
        .layer(middleware::from_fn_with_state(
            Limits::new(8, 1, Duration::from_secs(8), None),
            limits::enforce,
        )))
}

async fn invite(
    State(gateway): State<Arc<Gateway>>,
    headers: HeaderMap,
    uri: Uri,
    body: bytes::Bytes,
) -> Result<Response, XrpcError> {
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    let token = auth.next().and_then(|value| value.as_bytes().strip_prefix(b"Bearer "));
    if auth.next().is_some() || !token.is_some_and(|value| bool::from(value.ct_eq(gateway.credential.as_bytes()))) {
        return Err(XrpcError::AuthRequired);
    }
    if uri.query().is_some() {
        return Err(invalid());
    }
    let command: Request = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let http = gateway.client.client();
    let origin = &gateway.origin;
    let request = match &command {
        // The PDS cursor contains the last code. Never put it in a URL.
        Request::List => http.get(format!("{origin}/xrpc/com.atproto.admin.getInviteCodes?limit=500")),
        Request::Create(options) => {
            options.validate()?;
            http.post(format!("{origin}/xrpc/com.atproto.server.createInviteCode"))
                .json(options)
        }
        Request::Revoke { code } => {
            if !valid_code(code) {
                return Err(invalid());
            }
            http.post(format!("{origin}/xrpc/com.atproto.admin.disableInviteCodes"))
                .json(&json!({"codes": [code]}))
        }
    };
    let response = request
        .basic_auth("admin", Some(gateway.admin.as_str()))
        .send()
        .await
        .map_err(|_| unavailable())?;
    let body = response_body(response).await?;
    let mut response = match command {
        Request::List => Json(list_invites(&body)?).into_response(),
        Request::Create(_) => {
            let issued: Issued = serde_json::from_slice(&body).map_err(|_| unavailable())?;
            if !valid_code(&issued.code) {
                return Err(unavailable());
            }
            Json(issued).into_response()
        }
        Request::Revoke { .. } if body.is_empty() => StatusCode::OK.into_response(),
        Request::Revoke { .. } => return Err(unavailable()),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    Ok(response)
}
