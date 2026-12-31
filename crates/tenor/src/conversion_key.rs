//! Only the AppView which fenced public reads may finish a conversion. Its
//! credential cannot substitute for the owner's method-bound service token.

use std::fmt;
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use subtle::ConstantTimeEq as _;
use tokio::sync::RwLock;

pub(crate) struct Credential {
    header: String,
    pub(crate) transition: Arc<RwLock<()>>,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential").finish_non_exhaustive()
    }
}

impl Credential {
    pub(crate) fn new(key: [u8; 32]) -> Self {
        Self {
            header: URL_SAFE_NO_PAD.encode(key),
            transition: Arc::default(),
        }
    }

    pub(crate) fn accepts(&self, headers: &HeaderMap) -> bool {
        let mut values = headers.get_all("x-motet-conversion").iter();
        values
            .next()
            .is_some_and(|v| bool::from(self.header.as_bytes().ct_eq(v.as_bytes())))
            && values.next().is_none()
    }
}

/// The issuer checks a World's current policy *before* XRPC reads the body.
/// Drain those requests before changing policy. A cancelled operation already
/// in the shard queue precedes the transition in that same FIFO.
pub(crate) async fn guard(
    State(credential): State<Arc<Credential>>,
    Path(method): Path<String>,
    request: Request,
    next: Next,
) -> Response {
    if method == crate::conversion::METHOD.nsid || !request.headers().contains_key(header::AUTHORIZATION) {
        return next.run(request).await;
    }
    let _read = credential.transition.read().await;
    next.run(request).await
}
