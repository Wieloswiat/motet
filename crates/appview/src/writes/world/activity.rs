//! The tenor knows whose turn it is. Public projections and reader filters
//! can hide an item, never establish membership or add a turn.

use std::sync::Arc;

use atproto_identity::validation::is_valid_did_method_plc;
use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{validate_cid, validate_datetime, validate_record_key};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::at_motet_pilot_listactivity::{ListActivityInput, ListActivityOutput, NSID};
use motet_lexicons::at_motet_pilot_play_listactivity::{self as tenor, Item};
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;
use sqlx::{PgConnection, types::Json};

use super::{forbidden, invalid, management, service_token_error, turns, upstream};
use crate::api::{State, scene_response};
use crate::writes::client::ClientError;

#[cfg(test)]
mod tests;

pub(super) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 2048,
};

pub(super) async fn handle(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let Caller::AppviewSession { did, .. } = &caller else {
        return Err(XrpcError::AuthRequired);
    };
    let request: ListActivityInput = turns::command(&input, "invalid activity request")?;
    if !request.extra.is_empty() || request.cursor.as_deref().is_some_and(|c| !valid_cursor(c)) {
        return Err(invalid("invalid activity request"));
    }
    let session = management::session(&state, &caller, &input, did).await?;
    let target = state.client.default_target();
    let token = state
        .auth
        .pds()
        .scoped_service_token_by_ref(&session.reference, target.audience(), tenor::NSID)
        .await
        .map_err(service_token_error)?;
    let body = serde_json::to_value(&request).map_err(|_| XrpcError::Internal)?;
    state
        .auth
        .check_browser_rpc(&input.headers, did, target.audience(), tenor::NSID)
        .await?;
    let reply = state
        .client
        .post(target, &token, tenor::NSID, &body)
        .await
        .map_err(|error| match error {
            ClientError::InvalidRequest(_) => invalid("invalid activity request"),
            ClientError::Unauthorized | ClientError::Forbidden => forbidden(),
            _ => upstream(),
        })?;
    let mut page = validated(reply, did, request.cursor.as_deref())?;
    // Re-evaluate the exact page under the cutoff instead of discarding it
    // when an unrelated World converts. Do not fetch a replacement page.
    let mut tx = state.pool.begin().await.map_err(|_| XrpcError::Internal)?;
    crate::api::lock_public_reads(&mut tx)
        .await
        .map_err(|_| XrpcError::Internal)?;
    filter(&mut tx, &mut page).await?;
    state
        .auth
        .lock_rpc(
            &mut tx,
            session.reference,
            did,
            Some(&input.headers),
            target.audience(),
            tenor::NSID,
        )
        .await?;
    tx.commit().await.map_err(|_| XrpcError::Internal)?;
    Ok(scene_response(page))
}

fn valid_cursor(value: &str) -> bool {
    const MAX_CURSOR: usize = 1024;
    (1..=MAX_CURSOR).contains(&value.len())
        && URL_SAFE_NO_PAD
            .decode_slice(value, &mut [0; MAX_CURSOR * 3 / 4])
            .is_ok()
}

fn plain(value: &str, limit: usize) -> bool {
    value.len() <= limit && !value.trim().is_empty() && !value.chars().any(char::is_control)
}

fn timestamp(value: &str) -> bool {
    value.len() <= 64 && validate_datetime(value, ValidateFlags::empty()).is_ok()
}

// Two application states occupy the same position, so a conflicting pair
// of decisions is just as invalid as two turns for the same scene.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Position<'a> {
    Application,
    Invitation,
    Turn(&'a str),
}

fn position(item: &Item) -> Result<Position<'_>, XrpcError> {
    if !item.extra.is_empty()
        || !is_valid_did_method_plc(&item.world)
        || item.world_name.as_deref().is_some_and(|name| !plain(name, 640))
    {
        return Err(upstream());
    }
    let scene = (
        item.scene.as_deref(),
        item.scene_cid.as_deref(),
        item.title.as_deref(),
        item.due_at.as_deref(),
    );
    match (item.kind.as_str(), item.updated_at.as_deref(), scene) {
        ("pending" | "revise" | "accepted" | "declined", Some(time), (None, None, None, None)) if timestamp(time) => {
            Ok(Position::Application)
        }
        ("invited", None, (None, None, None, None)) => Ok(Position::Invitation),
        ("turn", None, (Some(key), Some(cid), Some(title), Some(due)))
            if validate_record_key(key).is_ok()
                && validate_cid(cid).is_ok()
                && plain(title, 1200)
                && timestamp(due) =>
        {
            Ok(Position::Turn(key))
        }
        _ => Err(upstream()),
    }
}

fn validated(reply: Value, actor: &str, cursor: Option<&str>) -> Result<ListActivityOutput, XrpcError> {
    if reply
        .get("items")
        .and_then(Value::as_array)
        .is_none_or(|items| items.len() > 12)
    {
        return Err(upstream());
    }
    let page: tenor::ListActivityOutput = turns::response_body(reply)?;
    if page.actor != actor
        || !page.extra.is_empty()
        || page
            .cursor
            .as_deref()
            .is_some_and(|next| !valid_cursor(next) || Some(next) == cursor)
    {
        return Err(upstream());
    }
    let mut worlds = 0;
    let mut turn_count = 0;
    let mut previous = None;
    for item in &page.items {
        let key = position(item)?;
        let world = item.world.as_str();
        let name = item.world_name.as_deref();
        if world == actor {
            return Err(upstream());
        }
        match previous {
            Some((did, prior_name, prior_key)) if did == world && name == prior_name && key > prior_key => {}
            Some((did, _, _)) if did >= world => return Err(upstream()),
            _ => worlds += 1,
        }
        if matches!(key, Position::Turn(_)) {
            turn_count += 1;
        }
        previous = Some((world, name, key));
    }
    if worlds > 4 || turn_count > 4 {
        return Err(upstream());
    }
    Ok(ListActivityOutput {
        actor: page.actor,
        items: page.items,
        cursor: page.cursor,
        extra: page.extra,
    })
}

// Omit unconfirmed items until Tap and the public profile reader catch up.
// Even a fully filtered page keeps its continuation. Never follow it here.
async fn filter(connection: &mut PgConnection, page: &mut ListActivityOutput) -> Result<(), XrpcError> {
    if page.items.is_empty() {
        return Ok(());
    }
    let visible = sqlx::query_scalar::<_, bool>(include_str!("activity/visible.sql"))
        .bind(&page.actor)
        .bind(Json(&page.items))
        .fetch_all(connection)
        .await
        .map_err(|_| XrpcError::Internal)?;
    if visible.len() != page.items.len() {
        return Err(XrpcError::Internal);
    }
    let mut visible = visible.into_iter();
    page.items.retain(|_| visible.next() == Some(true));
    Ok(())
}
