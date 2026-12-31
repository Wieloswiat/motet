//! Public post images. No request chooses a blob or an account host directly.

pub(crate) mod jpeg;
mod uploads;

pub(crate) use uploads::{Pending, Uploads, decode_uploads, pending};

use std::sync::Arc;

use atproto_dasl::{Cid, compute_cid_from_json};
use atproto_record::tid::Tid;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use motet_lexicons::at_motet_pilot_getpostimage::{self, GetPostImageInput, GetPostImageOutput};
use motet_lexicons::at_motet_pilot_imagedefs::Image;
use motet_lexicons::com_atproto_repo_strongref::StrongRef;
use motet_lexicons::{Blob, Record as _, at_motet_pilot_admission::Admission, at_motet_pilot_post::Post};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize as _;
use serde_json::{Map, Value, json};
use sqlx::PgExecutor;

use crate::api::{State, database_error, scene_response, valid_rkey};
use crate::auth::{pds::supports_portrait, valid_player_did};
use crate::post_history;
use crate::writes::{post::decode_input, world::management};

const MAX_IMAGES: usize = 4;
const READ: Method = Method {
    nsid: at_motet_pilot_getpostimage::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 8192,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(READ, read)
}

fn valid_alt(alt: &str) -> bool {
    alt.len() <= 2_000 && !alt.trim().is_empty() && !alt.contains('\0')
}

fn owner<'a>(pin: &'a StrongRef, collection: &str) -> Option<&'a str> {
    let (did, path) = pin.uri.strip_prefix("at://")?.split_once('/')?;
    let (nsid, key) = path.split_once('/')?;
    (pin.extra.is_empty()
        && valid_player_did(did)
        && nsid == collection
        && Tid::decode(key).is_ok_and(|tid| tid.encode() == key)
        && pin.cid.parse::<Cid>().is_ok_and(|cid| cid.to_string() == pin.cid))
    .then_some(did)
}

fn attachment(record: &Value, request: &GetPostImageInput) -> Option<Blob> {
    let images = record.get("images")?.as_array()?;
    let entry = images.get(usize::try_from(request.index).ok()?)?;
    let image = Image::deserialize(entry).ok()?;
    if images.len() > MAX_IMAGES
        || !valid_alt(&image.alt)
        || !image.extra.is_empty()
        || !supports_portrait(&image.image)
        || entry.get("image")? != &json!(image.image)
        || record.get("labels").is_some()
        || record.get("$type")?.as_str()? != Post::NSID
        || record.get("world")?.as_str()? != request.world
        || record.get("scene")?.as_str()? != request.scene
        || compute_cid_from_json(record).ok()?.to_string() != request.post.cid
    {
        return None;
    }
    Some(image.image)
}

async fn current<'e>(executor: impl PgExecutor<'e>, request: &GetPostImageInput) -> Result<Blob, XrpcError> {
    post_history::visible(
        executor,
        &request.actor,
        &request.world,
        &request.scene,
        &request.post,
        Some(&request.admission),
    )
    .await
    .map_err(|error| database_error(&error))?
    .and_then(|record| attachment(&record, request))
    .ok_or(XrpcError::NotFound)
}

async fn read(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let request: GetPostImageInput = decode_input(&input, "invalid post image request")?;
    management::session(&state, &caller, &input, &request.actor).await?;
    if !request.extra.is_empty()
        || !valid_rkey(&request.scene)
        || owner(&request.admission, Admission::NSID) != Some(request.world.as_str())
    {
        return Err(XrpcError::NotFound);
    }
    let author = owner(&request.post, Post::NSID).ok_or(XrpcError::NotFound)?;
    let blob = current(&state.pool, &request).await?;
    let jpeg = jpeg::read(&state.auth, author, &blob).await?;
    let result = GetPostImageOutput {
        jpeg: STANDARD.encode(jpeg),
        extra: Map::new(),
    };
    // A block, withdrawal, edit or account switch can overtake a slow PDS.
    let (active, _, mut tx) = state.auth.lock_public_reader(&input.headers).await?;
    if active != request.actor {
        return Err(XrpcError::AuthRequired);
    }
    if current(&mut *tx, &request).await? != blob {
        return Err(XrpcError::NotFound);
    }
    let response = scene_response(result);
    tx.commit().await.map_err(|error| database_error(&error))?;
    Ok(response)
}

#[cfg(test)]
mod tests;
