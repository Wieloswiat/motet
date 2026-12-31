//! Serving: one route for every method, dispatched through the [`Registry`].
//!
//! A handler can only be added together with its [`Method`] declaration, so
//! the registry and the routes can't drift apart. Each request is checked in
//! the same order, before any handler code runs:
//!
//! 1. the method exists and the HTTP verb matches its kind;
//! 2. the caller is established from the request's credentials;
//! 3. the registry authorizes that caller for that method;
//! 4. only then is a WebSocket upgrade extracted or the bounded body read.
//!
//! An unauthenticated request never gets as far as having its body read.

use std::collections::BTreeMap;
use std::pin::pin;
use std::sync::{Arc, OnceLock};
use std::task::Poll;

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, Method as Verb, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use futures::future::BoxFuture;

use crate::{Caller, Kind, Method, Registry, RegistryError, XrpcError};

/// What a handler receives besides its state and caller.
#[derive(Debug, Default)]
pub struct Input {
    /// Request-local facts supplied by the authenticator, never by HTTP extensions.
    pub auth: Extensions,
    /// Query parameters, in order, repeated keys kept (lexicon arrays).
    pub params: Vec<(String, String)>,
    /// The request body, already bounded by the method's `max_body`.
    pub body: Bytes,
    /// Original headers for checking resource-bound proofs after parsing the
    /// request. Authentication has already verified the credential itself.
    pub headers: HeaderMap,
    /// An upgrade extracted only after the registry authorized this caller.
    /// Subscription handlers consume it; ordinary requests leave it absent.
    pub websocket: Option<WebSocketUpgrade>,
    /// Connection lease installed by the explicit stream-limits route.
    pub stream_permit: Option<crate::limits::StreamPermit>,
}

type Handler<S> = Arc<dyn Fn(S, Caller, Input) -> BoxFuture<'static, Result<Response, XrpcError>> + Send + Sync>;

/// The original HTTP context used to bind credentials to this request.
///
/// The URI is the transport URI; authenticators use their configured public
/// origin, not untrusted forwarded headers, when validating `DPoP` `htu`.
#[derive(Clone, Copy, Debug)]
pub struct AuthenticationContext<'a> {
    pub headers: &'a HeaderMap,
    pub method: &'a Verb,
    pub uri: &'a Uri,
    /// The registry's resolved XRPC method, independent of URI encoding.
    pub nsid: &'a str,
    /// An authenticator can pass facts from this credential check to the handler.
    /// Dispatch starts with an empty slot for each request.
    pub auth: &'a OnceLock<Extensions>,
}

/// Establishes who is calling from their credentials and HTTP context.
/// Returns [`Caller::Anonymous`] only when no credentials are present:
/// credentials that fail verification must return an error.
pub type Authenticate =
    Arc<dyn for<'a> Fn(AuthenticationContext<'a>) -> BoxFuture<'a, Result<Caller, XrpcError>> + Send + Sync>;

/// Optional request-local check installed in [`AuthenticationContext::auth`].
///
/// Verify facts that may change while waiting for the body or a handler,
/// without authenticating a second time with a single-use credential.
pub type Revalidate = Arc<dyn Fn() -> BoxFuture<'static, Result<(), XrpcError>> + Send + Sync>;

/// Makes token-authenticated responses readable by independent browser clients.
/// Do not apply this policy to cookie-authenticated login or consent routes.
pub fn public_cors(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.remove(header::ACCESS_CONTROL_ALLOW_CREDENTIALS);
    headers.append(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("DPoP-Nonce, WWW-Authenticate"),
    );
}

fn suppress_cors(response: &mut Response) {
    let headers = response.headers_mut();
    for name in [
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        header::ACCESS_CONTROL_ALLOW_METHODS,
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        header::ACCESS_CONTROL_MAX_AGE,
    ] {
        headers.remove(name);
    }
    headers.remove("access-control-allow-private-network");
}

const CORS_REQUEST_HEADERS: &str = "authorization,dpop,content-type,accept,accept-language,content-language,atproto-proxy,atproto-space-audience,accept-signature,signature,signature-input";

/// A set of XRPC methods with their handlers, built into an axum router.
pub struct Service<S> {
    methods: Vec<Method>,
    handlers: BTreeMap<&'static str, Handler<S>>,
    authenticate: Authenticate,
}

impl<S> std::fmt::Debug for Service<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service")
            .field("methods", &self.methods)
            .finish_non_exhaustive()
    }
}

impl<S: Clone + Send + Sync + 'static> Service<S> {
    pub fn new(authenticate: Authenticate) -> Self {
        Self {
            methods: Vec::new(),
            handlers: BTreeMap::new(),
            authenticate,
        }
    }

    /// Declares `method` and the handler that serves it.
    #[must_use]
    pub fn method<F, Fut>(mut self, method: Method, handler: F) -> Self
    where
        F: Fn(S, Caller, Input) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response, XrpcError>> + Send + 'static,
    {
        let handler: Handler<S> = Arc::new(move |state, caller, input| Box::pin(handler(state, caller, input)));
        self.handlers.insert(method.nsid, handler);
        self.methods.push(method);
        self
    }

    /// The router serving `/xrpc/{nsid}`. Fails if a method was declared twice.
    pub fn into_router(self, state: S) -> Result<Router, RegistryError> {
        let shared = Arc::new(Shared {
            registry: Registry::new(self.methods)?,
            handlers: self.handlers,
            authenticate: self.authenticate,
            state,
        });
        Ok(Router::new()
            .route("/xrpc/{nsid}", any(dispatch::<S>))
            .with_state(shared))
    }
}

struct Shared<S> {
    registry: Registry,
    handlers: BTreeMap<&'static str, Handler<S>>,
    authenticate: Authenticate,
    state: S,
}

async fn dispatch<S: Clone + Send + Sync + 'static>(
    State(shared): State<Arc<Shared<S>>>,
    Path(nsid): Path<String>,
    request: Request,
) -> Response {
    let preflight = request.method() == Verb::OPTIONS;
    // Cookie-bearing requests and AppView cookie sessions must never inherit
    // wildcard CORS or public caching. Token-only requests remain readable by
    // independent browser clients without credentials.
    let mut private_cors = request.headers().contains_key(header::COOKIE);
    let mut response = match serve(&shared, &nsid, request, &mut private_cors).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    if private_cors {
        suppress_cors(&mut response);
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    } else {
        public_cors(&mut response);
    }
    response
        .headers_mut()
        .append(header::VARY, HeaderValue::from_static("Cookie, Authorization"));
    if preflight {
        response.headers_mut().append(
            header::VARY,
            HeaderValue::from_static("Access-Control-Request-Method, Access-Control-Request-Headers"),
        );
    }
    response
}

async fn serve<S: Clone + Send + Sync + 'static>(
    shared: &Shared<S>,
    nsid: &str,
    request: Request,
    private_cors: &mut bool,
) -> Result<Response, XrpcError> {
    let (mut parts, body) = request.into_parts();
    if parts.method == Verb::OPTIONS {
        return preflight(&shared.registry, nsid, &parts.headers);
    }
    let kind = match parts.method {
        Verb::GET => Kind::Query,
        Verb::POST => Kind::Procedure,
        _ => return Err(XrpcError::InvalidRequest("XRPC uses GET and POST only".into())),
    };
    let method = shared.registry.resolve(nsid, kind)?;
    if parts.headers.contains_key(header::COOKIE) && parts.headers.contains_key(header::AUTHORIZATION) {
        return Err(XrpcError::InvalidRequest(
            "requests must not combine Cookie and Authorization credentials".into(),
        ));
    }
    let auth = OnceLock::new();
    let caller = (shared.authenticate)(AuthenticationContext {
        auth: &auth,
        headers: &parts.headers,
        method: &parts.method,
        uri: &parts.uri,
        nsid: method.nsid,
    })
    .await?;
    *private_cors |= matches!(&caller, Caller::AppviewSession { .. });
    let method = Registry::authorize_method(method, &caller)?;
    let handler = shared
        .handlers
        .get(method.nsid)
        .ok_or(XrpcError::MethodNotImplemented)?;
    // Extracting an upgrade consumes its transport capability. Keep it behind
    // the same authorization boundary as ordinary request bodies.
    let websocket = if parts.headers.contains_key(header::UPGRADE) {
        Some(
            WebSocketUpgrade::from_request_parts(&mut parts, &())
                .await
                .map_err(|error| XrpcError::InvalidRequest(error.to_string()))?,
        )
    } else {
        None
    };
    let mut auth = auth.into_inner().unwrap_or_default();
    let revalidate = auth.remove::<Revalidate>();
    let (result, waited) = {
        let mut read = pin!(axum::body::to_bytes(body, method.max_body));
        match futures::poll!(&mut read) {
            Poll::Ready(result) => (result, false),
            Poll::Pending => (read.await, true),
        }
    };
    let body = result.map_err(|_| XrpcError::PayloadTooLarge(method.max_body))?;
    let params = parse_query(parts.uri.query())?;
    if waited && let Some(check) = &revalidate {
        check().await?;
    }
    let response = handler(
        shared.state.clone(),
        caller,
        Input {
            auth,
            params,
            body,
            headers: parts.headers,
            websocket,
            stream_permit: parts.extensions.remove::<crate::limits::StreamPermit>(),
        },
    )
    .await?;
    if let Some(check) = revalidate {
        check().await.map_err(|error| {
            // A procedure may have committed. Never report a definitive
            // rejection or release the original result after authority loss.
            if kind == Kind::Procedure {
                XrpcError::Protocol {
                    status: StatusCode::SERVICE_UNAVAILABLE,
                    name: "UpstreamFailure",
                    message: "could not confirm the operation outcome".into(),
                }
            } else {
                error
            }
        })?;
    }
    Ok(response)
}

fn preflight(registry: &Registry, nsid: &str, headers: &HeaderMap) -> Result<Response, XrpcError> {
    let invalid = || XrpcError::InvalidRequest("invalid XRPC CORS preflight".into());
    let mut origins = headers.get_all(header::ORIGIN).iter();
    match (origins.next(), origins.next()) {
        (Some(origin), None) if !origin.as_bytes().is_empty() => {}
        _ => return Err(invalid()),
    }
    let mut methods = headers.get_all(header::ACCESS_CONTROL_REQUEST_METHOD).iter();
    let (kind, verb) = match (methods.next().map(HeaderValue::as_bytes), methods.next()) {
        (Some(b"GET"), None) => (Kind::Query, "GET"),
        (Some(b"POST"), None) => (Kind::Procedure, "POST"),
        _ => return Err(invalid()),
    };
    let _method = registry.resolve(nsid, kind)?;
    for requested in headers.get_all(header::ACCESS_CONTROL_REQUEST_HEADERS) {
        for name in requested.to_str().map_err(|_| invalid())?.split(',') {
            if !CORS_REQUEST_HEADERS
                .split(',')
                .any(|allowed| allowed.eq_ignore_ascii_case(name.trim()))
            {
                return Err(invalid());
            }
        }
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static(verb));
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(CORS_REQUEST_HEADERS),
    );
    Ok(response)
}

fn parse_query(query: Option<&str>) -> Result<Vec<(String, String)>, XrpcError> {
    let Some(query) = query else { return Ok(Vec::new()) };
    serde_urlencoded::from_str(query).map_err(|_| XrpcError::InvalidRequest("malformed query string".into()))
}
