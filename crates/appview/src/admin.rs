//! Site signup codes. Never forward a browser request or an upstream response verbatim.

use std::fmt;
use std::sync::Arc;

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::{
    at_motet_pilot_admin_createinvite as create, at_motet_pilot_admin_listinvites as list,
    at_motet_pilot_admin_revokeinvite as revoke,
};
use motet_net::{Fetcher, Policy};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

mod proxy;
#[cfg(test)]
mod tests;

pub use proxy::serve_proxy;

/// The password is only for the cluster's invitation proxy, not the player PDS.
pub struct Invitations {
    issuers: Vec<String>,
    password: Zeroizing<String>,
    client: Fetcher,
    origin: String,
}

impl fmt::Debug for Invitations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invitations").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
enum Action {
    List,
    Create,
    Revoke,
}

pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    mut service: Service<S>,
    admin: Arc<Invitations>,
) -> Service<S> {
    for (action, nsid, kind, max_body, admin) in [
        (Action::List, list::NSID, Kind::Query, 0, Arc::clone(&admin)),
        (Action::Create, create::NSID, Kind::Procedure, 128, Arc::clone(&admin)),
        (Action::Revoke, revoke::NSID, Kind::Procedure, 128, admin),
    ] {
        let method = Method {
            nsid,
            kind,
            access: Access::AppviewSession,
            max_body,
        };
        service = service.method(method, move |_, caller, input| {
            let admin = Arc::clone(&admin);
            async move { admin.run(action, &caller, &input).await }
        });
    }
    service
}

pub(crate) fn base32(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

fn valid_code(code: &str) -> bool {
    code.strip_prefix("pds-").is_some_and(|suffix| base32(suffix, 10))
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("Invalid invitation request.".into())
}

fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "Could not confirm the invitation request.".into(),
    }
}

impl Invitations {
    /// Require exact PLC DIDs, not reassignable handles. An empty list grants no access.
    pub fn new(issuers: &str, password: String) -> anyhow::Result<Self> {
        let password = Zeroizing::new(password);
        anyhow::ensure!(password.trim().len() >= 32, "invalid invitation proxy credential");
        let mut dids = Vec::new();
        if !issuers.trim().is_empty() {
            for did in issuers.split(',').map(str::trim) {
                anyhow::ensure!(
                    did.strip_prefix("did:plc:").is_some_and(|id| base32(id, 24)),
                    "expected comma-separated PLC DIDs for invitation operators"
                );
                dids.push(did.to_owned());
            }
        }
        Ok(Self {
            issuers: dids,
            password,
            // No user-selected hosts, redirects or ambient proxies on this private channel.
            client: Fetcher::new(Policy::default().allow_private())?,
            origin: "http://motet-player-pds:4801".into(),
        })
    }

    async fn run(&self, action: Action, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
        // Access::AppviewSession also accepts service tokens. An operator must use the browser session.
        let Caller::AppviewSession { did, .. } = caller else {
            return Err(XrpcError::AuthRequired);
        };
        // The session verifier checks this header when supplied. Require it even on
        // GETs so opening a link can never display the entire list of codes.
        if !input.headers.contains_key("x-motet-account") {
            return Err(XrpcError::AuthRequired);
        }
        if !self.issuers.contains(did) {
            return Err(XrpcError::Protocol {
                status: StatusCode::FORBIDDEN,
                name: "Forbidden",
                message: "Invitation management is restricted.".into(),
            });
        }
        if !input.params.is_empty() {
            return Err(invalid());
        }
        let request = match action {
            Action::List => Request::List,
            Action::Create => {
                let options: Create = crate::writes::post::decode_input(input, "Invalid invitation request.")?;
                options.validate()?;
                Request::Create(options)
            }
            Action::Revoke => {
                let request: revoke::RevokeInviteInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
                if !request.extra.is_empty() || !valid_code(&request.code) {
                    return Err(invalid());
                }
                Request::Revoke { code: request.code }
            }
        };
        let response = self
            .client
            .client()
            .post(format!("{}/invites", self.origin))
            .bearer_auth(self.password.as_str())
            .json(&request)
            .send()
            .await
            .map_err(|_| unavailable())?;
        let body = response_body(response).await?;
        match action {
            Action::List => {
                let list: list::ListInvitesOutput = serde_json::from_slice(&body).map_err(|_| unavailable())?;
                Ok(Json(list).into_response())
            }
            Action::Create => {
                let issued: Issued = serde_json::from_slice(&body).map_err(|_| unavailable())?;
                if !valid_code(&issued.code) {
                    return Err(unavailable());
                }
                Ok(Json(json!({"code": issued.code})).into_response())
            }
            Action::Revoke if body.is_empty() => Ok(Json(json!({})).into_response()),
            Action::Revoke => Err(unavailable()),
        }
    }
}

fn single_use() -> u8 {
    1
}

/// The AppView and the invitation sidecar independently enforce the same limit.
/// Only an omitted count defaults to one. Null or a fractional count is invalid.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Create {
    #[serde(default = "single_use")]
    use_count: u8,
}

impl Create {
    fn validate(&self) -> Result<(), XrpcError> {
        if !(1..=100).contains(&self.use_count) {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    List,
    Create(Create),
    Revoke { code: String },
}

#[derive(Deserialize, Serialize)]
struct Issued {
    code: String,
}

async fn response_body(response: reqwest::Response) -> Result<bytes::Bytes, XrpcError> {
    if response.status() != StatusCode::OK {
        return Err(unavailable());
    }
    to_bytes(Body::from_stream(response.bytes_stream()), 256 * 1024)
        .await
        .map_err(|_| unavailable())
}

#[derive(Deserialize)]
struct Page {
    codes: Vec<PdsInvite>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdsInvite {
    code: String,
    created_at: String,
    available: u32,
    disabled: bool,
}

fn list_invites(body: &[u8]) -> Result<list::ListInvitesOutput, XrpcError> {
    let page: Page = serde_json::from_slice(body).map_err(|_| unavailable())?;
    if page.codes.len() > 500 {
        return Err(unavailable());
    }
    let mut invites = Vec::with_capacity(page.codes.len());
    for item in page.codes {
        if !valid_code(&item.code) || chrono::DateTime::parse_from_rfc3339(&item.created_at).is_err() {
            return Err(unavailable());
        }
        invites.push(list::Invite {
            code: item.code,
            created_at: item.created_at,
            remaining: item.available.into(),
            disabled: item.disabled,
            extra: serde_json::Map::new(),
        });
    }
    Ok(list::ListInvitesOutput {
        invites,
        truncated: page.cursor.is_some(),
        extra: serde_json::Map::new(),
    })
}
