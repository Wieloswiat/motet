//! The AppView's XRPC methods. The SvelteKit app is one client of these;
//! anyone else may call them too. Every method is declared here with who may
//! call it (see `motet-xrpc`).
//!
//! Public reads come from archive-derived projections. The controlled member
//! directory verifies a live roster separately and does not serve scene contents.

use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse, Response};
use motet_lexicons::at_motet_pilot_dicedefs::{Request as RollRequest, Result as Roll};
use motet_lexicons::at_motet_pilot_getscene::Character;
use motet_lexicons::at_motet_pilot_querydefs::World;
use motet_xrpc::server::{Authenticate, Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, RegistryError, XrpcError};
use serde::{Deserialize as _, Serialize};
use sqlx::PgPool;

use crate::auth::scene_continuation::Posting;
use crate::private_spaces::credential::SceneRuntime;
use crate::private_spaces::{continuation_wire, entry, read_wire};
use crate::world_details::{WorldRow, with_worlds};
use crate::{auth, writes};

#[derive(Debug)]
pub struct State {
    pub pool: PgPool,
    /// Confidential OAuth and authenticated PDS operations for write handlers.
    pub auth: Arc<auth::Server>,
    /// Resolves tenor endpoints and sends member-authenticated writes.
    pub client: Arc<writes::client::Client>,
}

/// One exact version of a record, as replies and admissions pin them.
pub const GET_RECORD_VERSION: Method = Method {
    nsid: "at.motet.pilot.getRecordVersion",
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};

pub const GET_WORLD: Method = Method {
    nsid: "at.motet.pilot.getWorld",
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};

pub const LIST_SCENES: Method = Method {
    nsid: "at.motet.pilot.listScenes",
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};

pub const GET_SCENE: Method = Method {
    nsid: "at.motet.pilot.getScene",
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};

pub const GET_SESSION: Method = Method {
    nsid: "at.motet.pilot.auth.getSession",
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};

pub const GET_POST_STATUS: Method = Method {
    nsid: "at.motet.pilot.getPostStatus",
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};

mod visibility;
pub(crate) use visibility::lock_public_reads;

/// Health, OAuth and optional operator methods share the API's admission budget and deadline.
pub fn served_router(
    state: Arc<State>,
    authenticate: Authenticate,
    limits: motet_xrpc::limits::Limits,
    runtime: Option<Arc<SceneRuntime>>,
    worker: std::path::PathBuf,
    invitations: Option<Arc<crate::admin::Invitations>>,
    moderators: Arc<crate::moderation::Moderators>,
) -> anyhow::Result<axum::Router> {
    anyhow::ensure!(
        runtime.is_none() || state.auth.member_scene_continuation_enabled(),
        "members play requires the scene continuation guard"
    );
    let (service, posting) = register(&state, authenticate, runtime);
    let service = match invitations {
        None => service,
        Some(admin) => crate::admin::register(service, admin),
    };
    let service = crate::moderation::register(service, moderators);
    let service = crate::preview::register(service, worker);
    let oauth = state.auth.router_with_scene_posting(posting);
    let pool = state.pool.clone();
    Ok(service
        .into_router(state)?
        .layer(axum::middleware::from_fn_with_state(pool, visibility::fence))
        .merge(oauth)
        .route("/_health", axum::routing::get(|| async { "ok" }))
        .layer(axum::middleware::from_fn_with_state(
            limits,
            motet_xrpc::limits::enforce,
        ))
        .layer(axum::middleware::from_fn(entry::no_store)))
}

pub fn router(state: Arc<State>, authenticate: Authenticate) -> Result<axum::Router, RegistryError> {
    let (service, _) = register(&state, authenticate, None);
    Ok(service
        .into_router(state)?
        .layer(axum::middleware::from_fn(entry::no_store)))
}

fn register(
    state: &State,
    authenticate: Authenticate,
    runtime: Option<Arc<SceneRuntime>>,
) -> (Service<Arc<State>>, Posting) {
    let service = Service::new(authenticate)
        .method(GET_RECORD_VERSION, get_record_version)
        .method(GET_WORLD, get_world)
        .method(LIST_SCENES, list_scenes)
        .method(GET_SCENE, get_scene)
        .method(GET_SESSION, get_session)
        .method(GET_POST_STATUS, get_post_status);
    let service = crate::directory::register(service);
    let service = crate::inbox::register(service);
    let service = crate::lore::register(service);
    let service = crate::theme_history::register(service);
    let service = crate::post_history::register(service);
    let service = crate::post_images::register(service);
    let service = writes::characters::register(service);
    let service = writes::profile::register(service);
    let service = writes::records::register(service);
    let service = writes::themes::register(service);
    let service = writes::delete_post::register(service);
    let controlled = state.auth.private_consent_enabled();
    let service = if controlled { entry::register(service) } else { service };
    let service = writes::world::membership::register(service, runtime.is_some());
    let service = writes::world::world_moderation::register(service, runtime.is_some());
    let service = crate::player_notes::register(service, runtime.is_some());
    let service = writes::world::campaign::register(service, runtime.is_some());
    let service = writes::world::scene_tools::register(service, runtime.is_some());
    let service = writes::world::gm_roles::register(service, runtime.is_some());
    let service = writes::world::character_review::register(service, runtime.is_some());
    let (service, posting) = match runtime {
        Some(runtime) => {
            let posting = Posting::Mounted;
            let service = writes::world::roster_consent::register(service);
            let service = writes::world::conversion::register(service).method(
                writes::world::legacy_history::METHOD,
                writes::world::legacy_history::handle,
            );
            let service = service.method(
                writes::world::member_activity::METHOD,
                writes::world::member_activity::handle,
            );
            let service = writes::world::member_characters::register(service);
            let service = writes::world::member_edit::register(service);
            let service = writes::world::member_table::register(service);
            let service = writes::world::turns::register_members(service);
            let service = writes::members_post::register(service);
            let service = read_wire::register(continuation_wire::register(service, posting), runtime);
            (service, posting)
        }
        None => (service, Posting::Unavailable),
    };
    (
        writes::world::register(service, controlled)
            .method(writes::post::CREATE_POST, writes::post::create_post)
            .method(writes::post::EDIT_POST, writes::post::edit_post),
        posting,
    )
}

async fn get_session(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let (did, handle, can_manage_worlds) = match caller {
        Caller::AppviewSession { did, handle } => {
            let can_manage = state.auth.can_manage_worlds(&input.headers, &did).await?;
            (did, handle, Some(can_manage))
        }
        caller @ Caller::Service { .. } => {
            let did = auth::account_did(&caller)?.to_owned();
            let handle = state.auth.account_handle(&did).await?;
            (did, handle, None)
        }
        Caller::Anonymous | Caller::Account { .. } | Caller::SpaceCredential { .. } => {
            return Err(XrpcError::AuthRequired);
        }
    };
    Ok((
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(motet_lexicons::at_motet_pilot_auth_getsession::GetSessionOutput {
            did,
            handle,
            can_manage_worlds,
            extra: serde_json::Map::new(),
        }),
    )
        .into_response())
}

async fn get_post_status(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let did = auth::account_did(&caller)?;
    validate_params(&input, &["uri"])?;
    let uri = param(&input, "uri")?;
    let row: Option<(String, serde_json::Value, Option<serde_json::Value>)> = sqlx::query_as(
        "SELECT state, payload, outcome FROM ( \
             SELECT state, payload, outcome FROM service.outbox \
             WHERE account = $1 AND kind = 'create-post' AND payload->>'stage' = 'admission' \
               AND payload->>'uri' = $2 ORDER BY sequence DESC LIMIT 1 \
         ) AS latest WHERE NOT EXISTS (SELECT FROM service.public_post_cutoff \
             WHERE world = latest.payload->>'world' AND reads_restricted)",
    )
    .bind(did)
    .bind(uri)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| {
        tracing::error!(%error, "getPostStatus");
        XrpcError::Internal
    })?;
    let (status, payload, outcome) = row.ok_or(XrpcError::NotFound)?;
    if matches!(caller, Caller::AppviewSession { .. }) {
        state.auth.delegated_session(&caller, &input.headers).await?;
    }
    let private_no_store = [(axum::http::header::CACHE_CONTROL, "private, no-store")];
    if status == "queued" {
        let cid = payload
            .get("cid")
            .and_then(serde_json::Value::as_str)
            .ok_or(XrpcError::Internal)?;
        return Ok((
            private_no_store,
            Json(serde_json::json!({ "uri": uri, "cid": cid, "status": "pending" })),
        )
            .into_response());
    }
    if status == "done" {
        return Ok((private_no_store, Json(outcome.ok_or(XrpcError::Internal)?)).into_response());
    }
    let cid = payload
        .get("cid")
        .and_then(serde_json::Value::as_str)
        .ok_or(XrpcError::Internal)?;
    let failed = outcome
        .as_ref()
        .and_then(|value| value.get("error"))
        .and_then(serde_json::Value::as_str)
        .map_or_else(
            || serde_json::json!({ "uri": uri, "cid": cid, "status": "failed" }),
            |reason| serde_json::json!({ "uri": uri, "cid": cid, "status": "failed", "reason": reason }),
        );
    Ok((private_no_store, Json(failed)).into_response())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordVersion {
    uri: String,
    cid: String,
    /// Whether this is the version the author's repo currently holds.
    current: bool,
    value: serde_json::Value,
}

fn param<'a>(input: &'a Input, name: &str) -> Result<&'a str, XrpcError> {
    input
        .params
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .ok_or_else(|| XrpcError::InvalidRequest(format!("{name} is required")))
}

// A shared cache must not keep serving a scene after its World restricts access.
pub(crate) fn scene_response(value: impl Serialize) -> Response {
    ([(axum::http::header::CACHE_CONTROL, "private, no-store")], Json(value)).into_response()
}

async fn get_record_version(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    #[derive(sqlx::FromRow)]
    struct Version {
        value: serde_json::Value,
        current: bool,
        has_roll: bool,
        requested_by: Option<serde_json::Value>,
    }

    let (uri, cid) = (param(&input, "uri")?, param(&input, "cid")?);
    // A personal record can change Worlds between edits. Check this version,
    // not the latest record or an admission that might never arrive. A roll
    // requires this exact admission to be the pin's only visible placement.
    // World config is served only with its matching public Space profile.
    // Profiles and characters appear by current URI, never by historical CID.
    let row: Option<Version> = sqlx::query_as(concat!(
        "SELECT v.record AS value, r.cid IS NOT DISTINCT FROM v.cid AS current, \
              r.collection = 'at.motet.pilot.admission' AND v.record ? 'roll' AS has_roll, \
              CASE WHEN r.collection = 'at.motet.pilot.admission' AND v.record ? 'roll' THEN ( \
                 SELECT p.requested_by FROM projection.scene_posts p JOIN projection.world_dids w ON w.did = p.world_did \
                 WHERE p.world_did = r.did AND p.scene = v.record->>'scene' AND p.roll IS NOT NULL \
                   AND p.original_admission_uri = v.uri AND p.original_admission_cid = v.cid \
              ) END AS requested_by \
         FROM projection.record_versions v JOIN projection.records r USING (uri) \
         WHERE v.uri = $1 AND v.cid = $2 AND v.record->>'$type' = r.collection \
           AND r.collection NOT IN ( \
             'at.motet.pilot.worldConfig', 'at.motet.pilot.page', 'at.motet.pilot.worldCharacter') \
           AND (r.collection NOT IN ('at.motet.pilot.scene', 'at.motet.pilot.admission') OR \
                NOT (v.record ? 'labels' OR coalesce(r.record ? 'labels', false))) \
           AND CASE \
           WHEN r.collection IN ('at.motet.pilot.profile', 'at.motet.pilot.character') THEN \
               r.cid = v.cid AND NOT (v.record ? 'labels') \
               AND NOT EXISTS (SELECT 1 FROM projection.accounts WHERE did = r.did AND NOT active) \
           WHEN r.collection IN ('at.motet.pilot.post', 'at.motet.pilot.roll.request') THEN \
               jsonb_typeof(v.record->'world') = 'string' AND NOT EXISTS ( \
                   SELECT 1 FROM service.public_post_cutoff WHERE world = v.record->>'world' AND reads_restricted) \
           WHEN r.collection IN ('at.motet.pilot.scene', 'at.motet.pilot.admission', \
                                 'at.motet.pilot.closing', 'at.motet.pilot.roll.result') THEN \
               NOT EXISTS (SELECT 1 FROM service.public_post_cutoff WHERE world = r.did AND reads_restricted) \
           ELSE true END",
        include_str!("post_history/public_links.sql")
    ))
    .bind(uri)
    .bind(cid)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "getRecordVersion");
        XrpcError::Internal
    })?;
    // A restricted version and a missing version give the same response.
    let Version {
        value,
        current,
        has_roll,
        requested_by,
    } = row.ok_or(XrpcError::NotFound)?;
    if has_roll && public_roll(requested_by.as_ref(), value.get("roll")).is_none() {
        return Err(XrpcError::NotFound);
    }
    Ok(scene_response(RecordVersion {
        uri: uri.to_owned(),
        cid: cid.to_owned(),
        current,
        value,
    }))
}

#[derive(Serialize)]
struct Record {
    uri: String,
    cid: String,
    value: serde_json::Value,
}

#[derive(Serialize)]
struct StrongRef {
    uri: String,
    cid: String,
}

#[derive(Serialize)]
struct Place {
    epoch: i64,
    seq: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AdmittedPost {
    #[serde(skip_serializing_if = "Option::is_none")]
    author_handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    author_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    character_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    npc_name: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    answered_roll: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    roll: Option<Roll>,
    admission: StrongRef,
    uri: String,
    cid: String,
    author: String,
    place: Place,
    value: serde_json::Value,
}

#[derive(sqlx::FromRow)]
struct PostRow {
    author_handle: Option<String>,
    author_name: Option<String>,
    character_name: Option<String>,
    npc_card: Option<sqlx::types::Json<writes::characters::Published>>,
    roll_prompt: Option<String>,
    admission_uri: String,
    admission_cid: String,
    post_uri: String,
    post_cid: String,
    author: String,
    epoch: i64,
    place_seq: i64,
    roll: Option<serde_json::Value>,
    requested_by: Option<serde_json::Value>,
    record: serde_json::Value,
}

#[derive(Serialize)]
struct Scenes {
    scenes: Vec<Record>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
}

#[derive(Serialize)]
struct ScenePage {
    world: World,
    scene: Record,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    characters: Vec<Character>,
    posts: Vec<AdmittedPost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
}

pub(crate) fn invalid(name: &str) -> XrpcError {
    XrpcError::InvalidRequest(format!("invalid {name}"))
}

pub(crate) fn validate_params(input: &Input, allowed: &[&str]) -> Result<(), XrpcError> {
    for (index, (name, _)) in input.params.iter().enumerate() {
        if !allowed.contains(&name.as_str()) || input.params.iter().take(index).any(|(key, _)| key == name) {
            return Err(invalid(name));
        }
    }
    Ok(())
}

pub(crate) fn optional_param<'a>(input: &'a Input, name: &str) -> Option<&'a str> {
    input
        .params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

pub(crate) fn limit(input: &Input) -> Result<usize, XrpcError> {
    match optional_param(input, "limit") {
        None => Ok(50),
        Some(value) if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) => value
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(|| invalid("limit")),
        Some(_) => Err(invalid("limit")),
    }
}

pub(crate) fn valid_did(value: &str) -> bool {
    let Some((method, id)) = value.strip_prefix("did:").and_then(|v| v.split_once(':')) else {
        return false;
    };
    if value.len() > 2048
        || method.is_empty()
        || !method.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        || id.is_empty()
        || id.ends_with(':')
    {
        return false;
    }
    let mut bytes = id.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            if !bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
                || !bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
            {
                return false;
            }
        } else if !(byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':')) {
            return false;
        }
    }
    true
}

pub(crate) fn valid_handle(value: &str) -> bool {
    if value.len() > 253 || !value.contains('.') {
        return false;
    }
    let mut labels = value.split('.');
    if !labels.all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
            && label.bytes().last().is_some_and(|b| b.is_ascii_alphanumeric())
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return false;
    }
    value
        .rsplit('.')
        .next()
        .and_then(|label| label.bytes().next())
        .is_some_and(|b| b.is_ascii_alphabetic())
}

pub(crate) fn valid_rkey(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'-' | b':'))
}

pub(crate) fn page_cursor(value: &str) -> Result<(i64, i64), XrpcError> {
    let parse = |part: &str| {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid("cursor"));
        }
        part.parse::<i64>().map_err(|_| invalid("cursor"))
    };
    let (epoch, seq) = value.split_once(':').ok_or_else(|| invalid("cursor"))?;
    Ok((parse(epoch)?, parse(seq)?))
}

pub(crate) fn database_error(error: &sqlx::Error) -> XrpcError {
    tracing::error!(%error, "public projection query");
    XrpcError::Internal
}

async fn world(pool: &PgPool, actor: &str) -> Result<World, XrpcError> {
    let by_did = valid_did(actor);
    if !by_did && !valid_handle(actor) {
        return Err(invalid("actor"));
    }
    // A conflicting handle must not select an arbitrary World.
    let rows: Vec<WorldRow> = sqlx::query_as(with_worlds!(
        r#"SELECT did, handle, display_name, description, join_policy, config::text AS config FROM worlds
           WHERE ($2 AND did = $1) OR (NOT $2 AND lower(handle COLLATE "C") = lower($1 COLLATE "C"))
           LIMIT 2"#
    ))
    .bind(actor)
    .bind(by_did)
    .fetch_all(pool)
    .await
    .map_err(|error| database_error(&error))?;
    let [world] = <Vec<_> as TryInto<[_; 1]>>::try_into(rows).map_err(|_| XrpcError::NotFound)?;
    Ok(world.into())
}

async fn get_world(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    validate_params(&input, &["actor"])?;
    Ok(scene_response(world(&state.pool, param(&input, "actor")?).await?))
}

async fn list_scenes(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    validate_params(&input, &["actor", "limit", "cursor"])?;
    let limit = limit(&input)?;
    let cursor = optional_param(&input, "cursor");
    if cursor.is_some_and(|value| !valid_rkey(value)) {
        return Err(invalid("cursor"));
    }
    let world = world(&state.pool, param(&input, "actor")?).await?;
    let mut rows: Vec<(String, String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT rkey, uri, cid, record FROM projection.scenes \
         WHERE world_did = $1 AND NOT (record ? 'labels') AND ($2::text IS NULL OR rkey COLLATE \"C\" > $2 COLLATE \"C\") \
           AND NOT EXISTS (SELECT 1 FROM service.public_post_cutoff WHERE world = $1 AND reads_restricted) \
         ORDER BY rkey COLLATE \"C\" LIMIT $3",
    )
    .bind(&world.did)
    .bind(cursor)
    .bind(i64::try_from(limit + 1).map_err(|_| XrpcError::Internal)?)
    .fetch_all(&state.pool)
    .await
    .map_err(|error| database_error(&error))?;
    let more = rows.len() > limit;
    if more {
        rows.pop();
    }
    let cursor = if more {
        rows.last().map(|row| row.0.clone())
    } else {
        None
    };
    let scenes = rows
        .into_iter()
        .map(|(_, uri, cid, value)| Record { uri, cid, value })
        .collect();
    Ok(scene_response(Scenes { scenes, cursor }))
}

fn valid_label(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains(char::is_control)
}

impl From<PostRow> for AdmittedPost {
    fn from(row: PostRow) -> Self {
        let roll = public_roll(row.requested_by.as_ref(), row.roll.as_ref());
        let npc_name = row.npc_card.and_then(|published| {
            let grant = npc_grant(&row.record, &row.author, false)?;
            let card = published.0.card(&grant.author).ok()?;
            (card.name == grant.name).then_some(card.name)
        });
        Self {
            npc_name,
            answered_roll: answered_roll(&row.record, row.roll_prompt.as_deref(), roll.as_ref()),
            admission: StrongRef {
                uri: row.admission_uri,
                cid: row.admission_cid,
            },
            uri: row.post_uri,
            cid: row.post_cid,
            author_handle: row
                .author_handle
                .filter(|handle| !handle.eq_ignore_ascii_case("handle.invalid") && valid_handle(handle)),
            author_name: row.author_name.filter(|name| valid_label(name)),
            character_name: row.character_name.filter(|name| valid_label(name)),
            author: row.author,
            place: Place {
                epoch: row.epoch,
                seq: row.place_seq,
            },
            roll,
            value: row.record,
        }
    }
}

// A post can request this speaker, but cannot confer the assignment. Callers
// also require the original World's matching grant on the exact placement.
pub(crate) fn npc_grant(
    post: &serde_json::Value,
    author: &str,
    members_only: bool,
) -> Option<motet_lexicons::at_motet_pilot_scenetooldefs::Grant> {
    use motet_lexicons::at_motet_pilot_scenetooldefs::Grant;

    let npc = post.get("npc")?;
    if post.get("register")?.as_str()? != "in-character"
        || post.get("character").is_some()
        || post.get("memberCharacter").is_some()
        || npc.get(if members_only { "cid" } else { "revision" }).is_some()
    {
        return None;
    }
    let grant = Grant::deserialize(npc).ok()?;
    (grant.controller == author && grant.valid(members_only)).then_some(grant)
}

pub(crate) fn answered_roll(post: &serde_json::Value, prompt: Option<&str>, roll: Option<&Roll>) -> bool {
    roll.is_some()
        && prompt.is_some_and(|id| {
            atproto_lexicon::validation::syntax::validate_tid(id).is_ok()
                && post.get("rollPrompt").and_then(serde_json::Value::as_str) == Some(id)
        })
}

pub(crate) fn public_roll(post: Option<&serde_json::Value>, result: Option<&serde_json::Value>) -> Option<Roll> {
    admitted_roll(post?, Roll::deserialize(result?).ok()?)
}

// Only a World result that answers the exact admitted post can be displayed.
// A malformed roll does not withdraw the author's prose.
pub(crate) fn admitted_roll(post: &serde_json::Value, result: Roll) -> Option<Roll> {
    let input = post.get("roll")?;
    if input.as_object()?.len() != 3 || post.get("body")?.as_str()?.trim().is_empty() {
        return None;
    }
    let request = RollRequest::deserialize(input).ok()?;
    result.matches_request(&request).then_some(result)
}

// Do not substitute historical names. A missing or unreadable card must not
// withhold the scene or erase the assignment on its signed record.
async fn scene_characters(db: &mut sqlx::PgConnection, scene: &Record) -> Result<Vec<Character>, XrpcError> {
    #[derive(sqlx::FromRow)]
    struct Role {
        #[sqlx(flatten)]
        card: writes::characters::Published,
        author: String,
    }

    let (Some(uris), Some(players)) = (
        scene.value.get("characters").and_then(serde_json::Value::as_array),
        scene.value.get("cast").and_then(serde_json::Value::as_array),
    ) else {
        return Ok(Vec::new());
    };
    if uris.is_empty() || uris.len() > 100 || players.len() > 100 {
        return Ok(Vec::new());
    }
    let choices: Vec<_> = uris
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter(|uri| {
            motet_lexicons::character_owner(uri).is_some_and(|author| players.iter().any(|did| did == author))
        })
        .collect();
    let rows: Vec<Role> = sqlx::query_as(
        "SELECT r.did AS author, r.uri, r.cid, r.record AS value \
         FROM unnest($1::text[]) WITH ORDINALITY AS role(uri, position) \
         JOIN projection.records r ON r.uri = role.uri LEFT JOIN projection.accounts a ON a.did = r.did \
         WHERE r.collection = 'at.motet.pilot.character' AND r.cid IS NOT NULL AND NOT (r.record ? 'labels') \
           AND a.active IS DISTINCT FROM false ORDER BY role.position",
    )
    .bind(&choices)
    .fetch_all(db)
    .await
    .map_err(|error| database_error(&error))?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let card = row.card.card(&row.author).ok()?;
            Some(Character {
                uri: card.uri,
                name: card.name,
                extra: serde_json::Map::new(),
            })
        })
        .collect())
}

async fn get_scene(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    validate_params(&input, &["actor", "scene", "limit", "cursor"])?;
    let limit = limit(&input)?;
    let scene = param(&input, "scene")?;
    if !valid_rkey(scene) {
        return Err(invalid("scene"));
    }
    let cursor = optional_param(&input, "cursor").map(page_cursor).transpose()?;
    let world = world(&state.pool, param(&input, "actor")?).await?;
    // Read the gate, scene and posts at one point in time. A cutoff between
    // queries must not let later posts through an earlier scene check.
    let mut snapshot = state
        .pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .map_err(|error| database_error(&error))?;
    let row: Option<(String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT uri, cid, record FROM projection.scenes WHERE world_did = $1 AND rkey = $2 \
           AND NOT (record ? 'labels') \
           AND NOT EXISTS (SELECT 1 FROM service.public_post_cutoff WHERE world = $1 AND reads_restricted)",
    )
    .bind(&world.did)
    .bind(scene)
    .fetch_optional(&mut *snapshot)
    .await
    .map_err(|error| database_error(&error))?;
    let (uri, cid, value) = row.ok_or(XrpcError::NotFound)?;
    let scene_record = Record { uri, cid, value };
    let characters = scene_characters(&mut snapshot, &scene_record).await?;
    // Two placements of one pin could show different results. Count them across
    // the whole scene, then page the prose and look up only this page's labels.
    let mut rows: Vec<PostRow> = sqlx::query_as(concat!(
        "WITH page AS ( \
             SELECT * FROM projection.scene_posts v WHERE world_did = $1 AND scene = $2 \
             AND NOT withheld AND ($3::bigint IS NULL OR (epoch, place_seq) > ($3, $4))",
        include_str!("post_history/public_links.sql"),
        "ORDER BY epoch, place_seq LIMIT $5 \
         ) \
         SELECT admission_uri, admission_cid, post_uri, post_cid, author, epoch, place_seq, p.record, \
            CASE WHEN a.active THEN a.handle END AS author_handle, \
            CASE WHEN jsonb_typeof(f.record->'displayName') = 'string' AND octet_length(f.record->>'displayName') <= 640 \
                 THEN f.record->>'displayName' END AS author_name, \
            CASE WHEN jsonb_typeof(c.record->'name') = 'string' AND octet_length(c.record->>'name') <= 640 \
                 THEN c.record->>'name' END AS character_name, \
            CASE WHEN n.cid IS NOT NULL AND owner.active IS DISTINCT FROM false AND a.active IS DISTINCT FROM false \
                 THEN jsonb_build_object('uri', n.uri, 'cid', n.cid, 'value', n.record) END AS npc_card, \
            p.roll, p.requested_by, CASE WHEN a.active IS DISTINCT FROM false THEN p.roll_prompt END AS roll_prompt \
         FROM page p \
         LEFT JOIN projection.accounts a ON a.did = p.author \
         LEFT JOIN projection.records f ON f.uri = 'at://' || p.author || '/at.motet.pilot.profile/self' \
            AND a.active IS DISTINCT FROM false AND f.cid IS NOT NULL AND f.record->>'$type' = 'at.motet.pilot.profile' \
            AND NOT (f.record ? 'labels') \
         LEFT JOIN projection.records c ON c.uri = p.record->>'character' \
            AND a.active IS DISTINCT FROM false AND p.record->>'register' = 'in-character' AND c.did = p.author \
            AND c.collection = 'at.motet.pilot.character' AND c.record->>'$type' = c.collection AND c.cid IS NOT NULL \
            AND NOT (c.record ? 'labels') \
         LEFT JOIN projection.records n ON p.npc_grant IS NOT NULL \
            AND n.uri = 'at://' || (p.record#>>'{npc,author}') || '/at.motet.pilot.character/' \
                       || (p.record#>>'{npc,card}') \
            AND n.cid = p.record#>>'{npc,cid}' AND NOT (n.record ? 'labels') \
         LEFT JOIN projection.accounts owner ON owner.did = n.did \
         ORDER BY epoch, place_seq"
    ))
    .bind(&world.did)
    .bind(scene)
    .bind(cursor.map(|c| c.0))
    .bind(cursor.map(|c| c.1))
    .bind(i64::try_from(limit + 1).map_err(|_| XrpcError::Internal)?)
    .fetch_all(&mut *snapshot)
    .await
    .map_err(|error| database_error(&error))?;
    snapshot.commit().await.map_err(|error| database_error(&error))?;
    let more = rows.len() > limit;
    if more {
        rows.pop();
    }
    let cursor = if more {
        rows.last().map(|row| format!("{}:{}", row.epoch, row.place_seq))
    } else {
        None
    };
    let posts = rows.into_iter().map(AdmittedPost::from).collect();
    Ok(scene_response(ScenePage {
        world,
        scene: scene_record,
        characters,
        posts,
        cursor,
    }))
}
