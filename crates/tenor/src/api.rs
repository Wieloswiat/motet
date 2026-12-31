//! The tenor's XRPC methods.
//!
//! Every method is declared here with who may call it; see `motet-xrpc` for
//! how that is enforced. The tenor trusts nothing about Motet: a request from
//! Motet's API is service auth from the author's PDS like any other client's,
//! so a self-hosted tenor serves Motet and independent clients the same way.
//!
//! Method names avoid opensocial.group's verbs (`admit` there means letting
//! someone into a group), hence `play.submitAdmission`.

use std::sync::Arc;
use std::time::SystemTime;

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Request, State as AxumState};
use axum::http::{HeaderMap, StatusCode, header, uri::Authority};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use motet_rules::world::{Outcome, Refusal};
use motet_rules::{Cid, Did, OperationId, StrongRef};
use motet_xrpc::server::{Authenticate, Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, RegistryError, XrpcError};
use serde::{Deserialize, Serialize};

use crate::admission::{self, Decision, Records};
use crate::identity::{self, Hosting, IdentityError, SceneRead, receipt};
use crate::invited::{ActivePlayer, Players};
use crate::shard::{Handle, Rejected};

/// The service fragment a World's DID document gives its tenor endpoint.
pub const SERVICE_FRAGMENT: &str = "motet_tenor";

pub const SUBMIT_ADMISSION: Method = Method {
    nsid: "at.motet.pilot.play.submitAdmission",
    kind: Kind::Procedure,
    access: Access::Service,
    // Edit requests include the exact previous post, including escaped prose.
    max_body: 512 * 1024,
};

pub const RESERVE_WORLD: Method = Method {
    nsid: "at.motet.pilot.tenor.reserveWorld",
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

pub const CREATE_WORLD: Method = Method {
    nsid: "at.motet.pilot.tenor.createWorld",
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 16 * 1024,
};

pub const RESERVE_MEMBERS_WORLD: Method = Method {
    nsid: "at.motet.pilot.tenor.reserveMembersWorld",
    ..RESERVE_WORLD
};

pub const CREATE_MEMBERS_WORLD: Method = Method {
    nsid: "at.motet.pilot.tenor.createMembersWorld",
    ..CREATE_WORLD
};

pub const RESOLVE_HANDLE: Method = Method {
    nsid: "com.atproto.identity.resolveHandle",
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};

pub const DESCRIBE_SERVER: Method = Method {
    nsid: "com.atproto.server.describeServer",
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};

/// What the API handlers share.
#[derive(Debug)]
pub struct State<R> {
    pub shard: Handle,
    pub records: R,
    pub hosting: Arc<Hosting>,
}

#[derive(Debug, thiserror::Error)]
pub enum RouterError {
    #[error(transparent)]
    Registry(#[from] RegistryError),
}

/// Compose the public server, including admission bounds for every HTTP route.
pub fn served_router<R: Records + 'static>(
    state: Arc<State<R>>,
    authenticate: Authenticate,
    limits: motet_xrpc::limits::Limits,
) -> Result<axum::Router, RouterError> {
    served_routes(state, authenticate, limits, false, None)
}

/// Enable private admissions and the hosted holder verdict with the same HTTP limits.
pub fn served_router_with_members_play<R: Records + 'static>(
    state: Arc<State<R>>,
    authenticate: Authenticate,
    limits: motet_xrpc::limits::Limits,
) -> Result<axum::Router, RouterError> {
    served_routes(state, authenticate, limits, true, None)
}

/// Require active accounts on the operator's invite-only PDS for private Worlds.
pub fn served_router_with_invited_players<R: Records + 'static>(
    state: Arc<State<R>>,
    provider: url::Url,
    limits: motet_xrpc::limits::Limits,
) -> Result<axum::Router, RouterError> {
    let fetcher = state.hosting.fetcher().clone();
    // A former host can still report an account active after its DID moves.
    let resolver =
        Arc::new(motet_net::identity::DidResolver::new(fetcher.clone(), state.hosting.plc_directory()).without_cache());
    let players = Arc::new(Players::new(provider, fetcher, resolver));
    let authenticate = players.authenticate(state.shard.reader().clone(), state.hosting.audience().to_owned());
    served_routes(state, authenticate, limits, true, Some(&players))
}

fn served_routes<R: Records + 'static>(
    state: Arc<State<R>>,
    authenticate: Authenticate,
    limits: motet_xrpc::limits::Limits,
    members_play: bool,
    players: Option<&Arc<Players>>,
) -> Result<axum::Router, RouterError> {
    Ok(routes(state, authenticate, members_play, players)?
        .layer(axum::middleware::from_fn_with_state(
            limits,
            motet_xrpc::limits::enforce,
        ))
        .layer(axum::middleware::from_fn(response_headers)))
}

pub fn router<R: Records + 'static>(
    state: Arc<State<R>>,
    authenticate: Authenticate,
) -> Result<axum::Router, RouterError> {
    Ok(routes(state, authenticate, false, None)?.layer(axum::middleware::from_fn(response_headers)))
}

/// Enable private admissions and the hosted reader verdict for controlled play.
/// Neither the default server nor the separate World creation opt-in exposes them.
pub fn router_with_members_scene_reader<R: Records + 'static>(
    state: Arc<State<R>>,
    authenticate: Authenticate,
) -> Result<axum::Router, RouterError> {
    Ok(routes(state, authenticate, true, None)?.layer(axum::middleware::from_fn(response_headers)))
}

// Match the decoded NSID used by dispatch, even if admission or auth rejects it first.
async fn response_headers(path: Result<Path<String>, PathRejection>, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if let Ok(Path(nsid)) = path {
        let private = nsid == SUBMIT_ADMISSION.nsid
            || nsid == receipt::METHOD.nsid
            || nsid == crate::conversion::METHOD.nsid
            || nsid == crate::roster_consent::METHOD.nsid
            || nsid == crate::membership::METHOD.nsid
            || nsid == crate::world_moderation::METHOD.nsid
            || nsid == crate::campaign::METHOD.nsid
            || nsid == crate::scene_tools::METHOD.nsid
            || nsid == crate::character_review::METHOD.nsid
            || nsid == crate::gm_roles::METHOD.nsid
            || nsid == crate::member_activity::METHOD.nsid
            || nsid == crate::member_characters::METHOD.nsid
            || nsid == crate::scenes::member_edit::METHOD.nsid
            || nsid == crate::member_lore::METHOD.nsid
            || nsid == crate::member_overview::METHOD.nsid
            || nsid == crate::away::MEMBER_METHOD.nsid
            || nsid == crate::turns::MEMBER_METHOD.nsid
            || nsid == crate::character_listings::METHOD.nsid
            || nsid == motet_lexicons::at_motet_pilot_play_away::NSID
            || nsid == motet_lexicons::at_motet_pilot_play_sceneturn::NSID
            || nsid == crate::management::METHOD.nsid
            || nsid == crate::deletion::METHOD.nsid
            || nsid == crate::applications::METHOD.nsid
            || nsid == crate::activity::METHOD.nsid
            || nsid == crate::member_worlds::METHOD.nsid
            || crate::reader_access::is_credential_method(&nsid);
        crate::spaces::http::apply_read_headers(&nsid, private, response.headers_mut());
    }
    response
}

fn member_routes<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    players: Option<Arc<Players>>,
) -> Service<S> {
    let service = crate::member_activity::register(service, shard);
    let service = crate::member_characters::register(service, shard);
    let service = crate::scenes::member_edit::register(service, shard);
    let service = crate::member_lore::register(service, shard);
    let service = crate::member_overview::register(service, shard);
    let service = crate::away::register_member(service, shard);
    let service = crate::turns::register_member(service, shard);
    crate::reader_access::register_credential(service, shard, players)
}

fn routes<R: Records + 'static>(
    state: Arc<State<R>>,
    authenticate: Authenticate,
    members_play: bool,
    players: Option<&Arc<Players>>,
) -> Result<axum::Router, RouterError> {
    let spaces = Arc::new(crate::spaces::http::State {
        shard: state.shard.clone(),
        resolver: Arc::new(motet_net::identity::DidResolver::new(
            state.hosting.fetcher().clone(),
            state.hosting.plc_directory(),
        )),
        fetcher: state.hosting.fetcher().clone(),
    });
    let private_pds = members_play.then(|| {
        let resolver: Arc<dyn motet_xrpc::IdentityResolver> = match players {
            Some(players) => Arc::<Players>::clone(players),
            None => Arc::clone(&spaces.resolver),
        };
        Arc::new(crate::pds::Pds::new(spaces.fetcher.clone(), resolver))
    });
    let authenticate = crate::spaces::http::authenticate(authenticate, Arc::clone(&spaces));
    let invited = players.is_some();
    let service = Service::new(authenticate)
        .method(SUBMIT_ADMISSION, move |state, caller, input| {
            submit_admission::<R>(state, caller, input, private_pds.clone())
        })
        .method(RESERVE_WORLD, |state, caller, input| {
            reserve_world::<R>(state, caller, input, SceneRead::Public)
        })
        .method(CREATE_WORLD, |state, caller, input| {
            create_world::<R>(state, caller, input, SceneRead::Public)
        })
        .method(crate::activity::METHOD, crate::activity::handle::<R>)
        .method(crate::member_worlds::METHOD, move |state, caller, input| {
            let include_private = members_play && (!invited || input.auth.get::<ActivePlayer>().is_some());
            crate::member_worlds::handle::<R>(state, caller, input, include_private)
        })
        .method(RESOLVE_HANDLE, resolve_handle::<R>)
        .method(DESCRIBE_SERVER, describe_server::<R>);
    // The public origin identifies this service and its hosted handles.
    let well_known = axum::Router::new()
        .route("/.well-known/atproto-did", axum::routing::get(handle_did::<R>))
        .route("/.well-known/did.json", axum::routing::get(service_document::<R>))
        .with_state(Arc::clone(&state));
    let service = crate::sync::methods(service);
    let service = match players {
        Some(players) => crate::spaces::http::register_invited(service, &spaces, players),
        None => crate::spaces::http::register(service, &spaces),
    };
    let service = crate::repo_writes::register(service, &state.shard);
    let service = crate::lore::register(service, &state.shard);
    let character_pds = Arc::new(crate::pds::Pds::new(
        spaces.fetcher.clone(),
        Arc::clone(&spaces.resolver),
    ));
    let service = crate::world_moderation::register(service, &state.shard, members_play);
    let service = crate::campaign::register(service, &state.shard, members_play);
    let service = crate::character_listings::register(service, &state.shard);
    let service = crate::character_review::register(service, &state.shard, members_play, Arc::clone(&character_pds));
    let service = crate::scene_tools::register(service, &state.shard, members_play, Arc::clone(&character_pds));
    let service = crate::gm_roles::register(service, &state.shard, members_play);
    let service = crate::management::register(service, &state.shard, members_play);
    let service = crate::deletion::register(service, &state.shard, &state.hosting);
    let service = crate::applications::register(service, &state.shard);
    let service = crate::away::register(service, &state.shard);
    let service = crate::turns::register(service, &state.shard);
    let open_members = invited || state.hosting.members_world_writes();
    let service = crate::scenes::register(service, &state.shard, members_play && open_members, &character_pds);
    let service = crate::membership::register(service, &state.shard, members_play, players.cloned());
    let service = crate::reader_access::register(service, &state.shard);
    let service = if members_play {
        member_routes(service, &state.shard, players.cloned())
    } else {
        service
    };
    let service = if open_members {
        let service = service
            .method(RESERVE_MEMBERS_WORLD, |state, caller, input| {
                reserve_world::<R>(state, caller, input, SceneRead::MembersOnly)
            })
            .method(CREATE_MEMBERS_WORLD, |state, caller, input| {
                create_world::<R>(state, caller, input, SceneRead::MembersOnly)
            })
            .method(receipt::METHOD, get_members_world_creation_receipt::<R>);
        crate::scenes::register_members(service, &state.shard, members_play)
    } else {
        service
    };
    let routes = match &state.hosting.conversion {
        Some(key) if members_play && open_members => {
            let key = Arc::clone(key);
            let service = crate::roster_consent::register(service, &state.shard);
            let service = crate::conversion::register(service, &state.shard, players.cloned(), Arc::clone(&key));
            service
                .into_router(state)?
                .layer(axum::middleware::from_fn_with_state(key, crate::conversion_key::guard))
        }
        _ => service.into_router(state)?,
    };
    Ok(routes.merge(well_known))
}

/// Admits candidate World and Space-notification audiences for signature checks.
/// Each handler binds that audience to its own target before doing work.
#[must_use]
pub fn accepts_audience(aud: &str, tenor_audience: &str) -> bool {
    tenor_audience
        .split_once('#')
        .is_some_and(|(did, fragment)| aud == did && fragment == SERVICE_FRAGMENT)
        || (!aud.contains('#') && aud.starts_with("did:plc:"))
        || aud.split_once('#').is_some_and(|(did, fragment)| {
            did.starts_with("did:plc:") && matches!(fragment, SERVICE_FRAGMENT | "atproto_pds")
        })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmitAdmission {
    op: String,
    world: String,
    post: StrongRef,
    replaces: Option<String>,
    previous_admission: Option<StrongRef>,
    previous_post: Option<serde_json::Value>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
enum Submitted {
    /// Durably admitted, at this place.
    Admitted {
        epoch: u32,
        seq: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        published: Option<bool>,
    },
    /// Durably refused; the author can be told why.
    Refused { reason: String },
    /// Not decided yet: the record isn't readable (yet). Retry with the same
    /// operation ID, or let sync bring it.
    Pending,
}

fn admission_forbidden() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "Forbidden",
        message: "the World is not accepting new scene decisions".into(),
    }
}

fn admission_error(error: &admission::AdmitError, private: bool) -> XrpcError {
    match error {
        admission::AdmitError::ActorMismatch => XrpcError::AuthRequired,
        admission::AdmitError::InvalidPost => XrpcError::InvalidRequest("invalid post or edit proof".into()),
        admission::AdmitError::InvalidPrivatePost => XrpcError::InvalidRequest("invalid private post reference".into()),
        admission::AdmitError::Queue(crate::publication::QueueError::InvalidRoll) => {
            XrpcError::InvalidRequest("rolls require a new post in the same audience".into())
        }
        admission::AdmitError::Rejected(Rejected::UnknownWorld(_)) => XrpcError::NotFound,
        admission::AdmitError::Rejected(Rejected::OperationReused(_)) => {
            XrpcError::InvalidRequest("operation ID reused for a different request".into())
        }
        admission::AdmitError::SceneWritesClosing
        | admission::AdmitError::Rejected(Rejected::SceneWritesClosing(_)) => admission_forbidden(),
        admission::AdmitError::Space(crate::spaces::SpaceError::NotAuthorized) => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "current World membership is required".into(),
        },
        admission::AdmitError::PrivateUnconfirmed => XrpcError::Protocol {
            status: StatusCode::SERVICE_UNAVAILABLE,
            name: "UpstreamFailure",
            message: "could not confirm publication; retry the same operation".into(),
        },
        admission::AdmitError::PrivatePublication(error) => {
            tracing::error!(kind = error.diagnostic(), "private admission publication failed");
            XrpcError::Internal
        }
        _ if private => {
            tracing::error!("private admission failed");
            XrpcError::Internal
        }
        error => {
            tracing::error!(%error, "admission failed");
            XrpcError::Internal
        }
    }
}

async fn submit_admission<R: Records>(
    state: Arc<State<R>>,
    caller: Caller,
    input: Input,
    private_pds: Option<Arc<crate::pds::Pds>>,
) -> Result<Response, XrpcError> {
    let Caller::Service { did, .. } = &caller else {
        return Err(XrpcError::AuthRequired);
    };
    let body: SubmitAdmission = serde_json::from_slice(&input.body)
        .map_err(|_| XrpcError::InvalidRequest("invalid admission request".into()))?;
    // The private ref's authority is the World, not the submitting author.
    // Its separate parser binds both DIDs before any private network read.
    let private = body.post.uri.as_str().starts_with("at:space/");
    if private && (body.previous_admission.is_some() || body.previous_post.is_some()) {
        return Err(XrpcError::InvalidRequest("unexpected private edit proof".into()));
    }
    if !private && !body.post.uri.as_str().starts_with(&format!("at://{did}/")) {
        return Err(XrpcError::AuthRequired);
    }
    let request = admission::Request {
        op: OperationId::new(format!("{did}/{}", body.op)),
        world: Did::new(body.world),
        post: body.post,
        replaces: body.replaces.map(Cid::new),
    };
    // Public acknowledgement remains decision-only. Private admission can
    // additionally acknowledge its own already-queued publication.
    let actor =
        crate::authorization::Actor::from_caller(caller, request.world.clone()).map_err(|_| XrpcError::AuthRequired)?;
    let (decision, published) = if private {
        let pds = private_pds.as_deref().ok_or_else(|| XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "private posting is disabled".into(),
        })?;
        admission::admit_private(&state.shard, pds, request, actor).await
    } else {
        admission::admit_as(
            &state.shard,
            &state.records,
            request,
            actor,
            body.previous_admission,
            body.previous_post,
        )
        .await
        .map(|decision| (decision, false))
    }
    .map_err(|error| admission_error(&error, private))?;
    let submitted = match decision {
        Decision::Decided(Ok(Outcome::Admitted(a))) => Submitted::Admitted {
            epoch: a.place.epoch,
            seq: a.place.seq,
            published: published.then_some(true),
        },
        Decision::Decided(Ok(Outcome::Refused(refusal))) => Submitted::Refused {
            reason: refusal_code(&refusal).to_owned(),
        },
        Decision::Decided(Err(Rejected::UnknownWorld(_))) | Decision::OtherWorld => return Err(XrpcError::NotFound),
        Decision::Decided(Err(Rejected::OperationReused(_))) => {
            return Err(XrpcError::InvalidRequest(
                "operation ID reused for a different request".into(),
            ));
        }
        Decision::Decided(Ok(other)) => {
            tracing::error!(?other, "admission produced an unexpected outcome");
            return Err(XrpcError::Internal);
        }
        Decision::Decided(Err(Rejected::SceneWritesClosing(_))) => return Err(admission_forbidden()),
        Decision::Decided(Err(Rejected::AlreadyBegun(_))) => return Err(XrpcError::Internal),
        Decision::NotFound | Decision::Unreachable => Submitted::Pending,
    };
    Ok(Json(submitted).into_response())
}

/// Stable, machine-readable refusal reasons for the lexicon's `knownValues`.
fn refusal_code(refusal: &Refusal) -> &'static str {
    match refusal {
        Refusal::UnknownScene => "UnknownScene",
        Refusal::SceneClosed => "SceneClosed",
        Refusal::NotInCast => "NotInCast",
        Refusal::InvalidCharacter => "InvalidCharacter",
        Refusal::Suspended => "Suspended",
        Refusal::AlreadyAdmitted => "AlreadyAdmitted",
        Refusal::StaleEdit { .. } => "StaleEdit",
        Refusal::SceneChanged => "SceneChanged",
    }
}

pub(crate) fn service_actor(
    caller: Caller,
    hosting: &Hosting,
) -> Result<crate::authorization::ServiceToken, XrpcError> {
    if !matches!(&caller, Caller::Service { audience, .. } if audience == hosting.service_did()) {
        return Err(XrpcError::AuthRequired);
    }
    crate::authorization::ServiceToken::from_caller(caller).map_err(|_| XrpcError::AuthRequired)
}

async fn reserve_world<R: Records>(
    state: Arc<State<R>>,
    caller: Caller,
    input: Input,
    scene_read: SceneRead,
) -> Result<Response, XrpcError> {
    let owner = service_actor(caller, &state.hosting)?;
    let request = serde_json::from_slice(&input.body).map_err(|e| XrpcError::InvalidRequest(e.to_string()))?;
    let reserved = state
        .shard
        .run(identity::AuthorizedReserve {
            token: owner,
            request,
            scene_read,
            hosting: Arc::clone(&state.hosting),
            now: SystemTime::now(),
        })
        .await
        .map_err(IdentityError::from)
        .map_err(identity_error)?
        .map_err(identity_error)?;
    Ok(match scene_read {
        SceneRead::Public => Json(reserved).into_response(),
        SceneRead::MembersOnly => no_store(reserved),
    })
}

pub(crate) fn no_store(body: impl Serialize) -> Response {
    ([(header::CACHE_CONTROL, "private, no-store")], Json(body)).into_response()
}

async fn create_world<R: Records>(
    state: Arc<State<R>>,
    caller: Caller,
    input: Input,
    scene_read: SceneRead,
) -> Result<Response, XrpcError> {
    let owner = service_actor(caller, &state.hosting)?;
    let request = serde_json::from_slice(&input.body).map_err(|e| XrpcError::InvalidRequest(e.to_string()))?;
    let created = identity::create(&state.shard, &state.hosting, owner, request, scene_read)
        .await
        .map_err(identity_error)?;
    let info = created.info;
    Ok(match created.scene_read {
        SceneRead::Public => Json(serde_json::json!({ "did": info.did, "handle": info.handle })).into_response(),
        SceneRead::MembersOnly => {
            no_store(serde_json::json!({ "did": info.did, "handle": info.handle, "sceneRead": created.scene_read }))
        }
    })
}

async fn get_members_world_creation_receipt<R: Records>(
    state: Arc<State<R>>,
    caller: Caller,
    input: Input,
) -> Result<Response, XrpcError> {
    let token = service_actor(caller, &state.hosting)?;
    if !input.params.is_empty() {
        return Err(XrpcError::NotFound);
    }
    let input = serde_json::from_slice(&input.body).map_err(|_| XrpcError::NotFound)?;
    let found = state.shard.run(receipt::Lookup { token, input }).await.map_err(|_| {
        tracing::error!("World receipt reader is unavailable");
        XrpcError::Internal
    })?;
    let found = match found {
        Ok(result) => result.ok_or(XrpcError::NotFound)?,
        Err(IdentityError::Space(crate::spaces::SpaceError::NotAuthorized)) => return Err(XrpcError::AuthRequired),
        Err(_) => {
            tracing::error!("World receipt state could not be verified");
            return Err(XrpcError::Internal);
        }
    };
    Ok(Json(found).into_response())
}

async fn resolve_handle<R: Records>(
    state: Arc<State<R>>,
    _caller: Caller,
    input: Input,
) -> Result<Response, XrpcError> {
    let mut handles = input.params.iter().filter(|(key, _)| key == "handle");
    let Some((_, handle)) = handles.next() else {
        return Err(XrpcError::InvalidRequest("handle is required".into()));
    };
    if handles.next().is_some() {
        return Err(XrpcError::InvalidRequest("handle must appear once".into()));
    }
    let did = identity::resolve_handle(state.shard.reader(), handle)
        .await
        .map_err(identity_error)?;
    Ok(Json(serde_json::json!({ "did": did })).into_response())
}

async fn describe_server<R: Records>(
    state: Arc<State<R>>,
    _caller: Caller,
    _input: Input,
) -> Result<Response, XrpcError> {
    Ok(Json(serde_json::json!({
        "did": state.hosting.service_did(),
        "availableUserDomains": state.hosting.domains(),
        "inviteCodeRequired": false,
    }))
    .into_response())
}

async fn service_document<R: Records>(AxumState(state): AxumState<Arc<State<R>>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "@context": ["https://www.w3.org/ns/did/v1"],
        "id": state.hosting.service_did(),
        "service": [{
            "id": state.hosting.audience(),
            "type": "MotetTenor",
            "serviceEndpoint": state.hosting.endpoint(),
        }],
    }))
}

async fn handle_did<R: Records>(
    AxumState(state): AxumState<Arc<State<R>>>,
    headers: HeaderMap,
) -> Result<String, XrpcError> {
    let authority: Authority = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|host| host.parse().ok())
        .ok_or_else(|| XrpcError::InvalidRequest("a valid Host header is required".into()))?;
    identity::resolve_handle(state.shard.reader(), authority.host())
        .await
        .map(|did| did.as_str().to_owned())
        .map_err(identity_error)
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "Result::map_err consumes the identity error"
)]
fn identity_error(error: IdentityError) -> XrpcError {
    match error {
        IdentityError::NotOwner | IdentityError::Space(crate::spaces::SpaceError::NotAuthorized) => {
            XrpcError::Protocol {
                status: StatusCode::FORBIDDEN,
                name: "Forbidden",
                message: error.to_string(),
            }
        }
        IdentityError::HandleNotFound | IdentityError::ReservationNotFound => XrpcError::NotFound,
        IdentityError::HandleTaken => XrpcError::Protocol {
            status: StatusCode::BAD_REQUEST,
            name: "HandleTaken",
            message: error.to_string(),
        },
        IdentityError::InvalidHandle
        | IdentityError::InvalidReserveOp
        | IdentityError::InvalidRotationKey
        | IdentityError::ReservationExpired
        | IdentityError::InvalidProfile(_)
        | IdentityError::InvalidOperation => XrpcError::InvalidRequest(error.to_string()),
        _ => {
            tracing::error!(%error, "World identity operation failed");
            XrpcError::Internal
        }
    }
}
