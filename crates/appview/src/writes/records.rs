//! The player’s own public records, including posts that no World admitted.
//! A projection cannot establish what is still in the player’s repository.

use std::collections::HashSet;
use std::sync::Arc;

use atproto_dasl::{Cid, compute_cid_from_json};
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use axum::response::Response;
use motet_lexicons::at_motet_pilot_accountrecords::{self as list, AccountRecord, AccountRecordsOutput};
use motet_lexicons::at_motet_pilot_removeaccountrecord::{self as remove, RemoveAccountRecordInput};
use motet_lexicons::{
    Record as _, at_motet_pilot_character::Character, at_motet_pilot_post::Post, at_motet_pilot_profile::Profile,
    at_motet_pilot_theme::Theme,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;

use super::post::decode_input;
use crate::api::{State, invalid, optional_param, scene_response, valid_did, validate_params};
use crate::auth::{self, pds::PdsError};
use crate::outbox;

#[cfg(test)]
mod tests;

const PAGE_SIZE: usize = 10;
const LIST: Method = Method {
    nsid: list::NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};
const REMOVE: Method = Method {
    nsid: remove::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(LIST, page).method(REMOVE, delete)
}

pub(super) fn author<'a>(caller: &'a Caller, input: &Input) -> Result<&'a str, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    if !auth::matches_account(&input.headers, did, true) {
        return Err(XrpcError::AuthRequired);
    }
    Ok(did)
}

pub(super) fn upstream() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "Could not verify the current records with your account host.".into(),
    }
}

pub(super) fn pds_error(error: &PdsError) -> XrpcError {
    match error {
        PdsError::Session | PdsError::Refresh | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
            XrpcError::Protocol {
                status: StatusCode::FORBIDDEN,
                name: "OAuthSessionRequired",
                message: "Sign in again to check records at your current account host.".into(),
            }
        }
        _ => upstream(),
    }
}

fn address<'a>(uri: &'a str, author: &str) -> Option<(&'a str, &'a str)> {
    let (repo, path) = uri.strip_prefix("at://")?.split_once('/')?;
    if repo != author {
        return None;
    }
    let (collection, key) = path.split_once('/')?;
    let valid = match collection {
        Post::NSID | Character::NSID | Theme::NSID => Tid::decode(key).is_ok_and(|tid| tid.encode() == key),
        Profile::NSID => key == "self",
        _ => false,
    };
    valid.then_some((collection, key))
}

pub(super) fn verify(record: &AccountRecord, author: &str, collection: &str) -> Result<(), XrpcError> {
    if address(&record.uri, author).is_none_or(|(kind, _)| kind != collection)
        || record.value.get("$type").and_then(Value::as_str) != Some(collection)
        || compute_cid_from_json(&record.value)
            .map_err(|_| upstream())?
            .to_string()
            != record.cid
    {
        return Err(upstream());
    }
    Ok(())
}

fn valid_cursor(value: &str) -> bool {
    (1..=512).contains(&value.len()) && !value.contains(char::is_control)
}

fn checked_page(
    reply: Value,
    author: &str,
    collection: &str,
    cursor: Option<&str>,
) -> Result<AccountRecordsOutput, XrpcError> {
    let mut page: AccountRecordsOutput = serde_json::from_value(reply).map_err(|_| upstream())?;
    if page.records.len() > PAGE_SIZE
        || page
            .cursor
            .as_deref()
            .is_some_and(|next| !valid_cursor(next) || Some(next) == cursor)
    {
        return Err(upstream());
    }
    // Only the record value is part of the export. Never forward unrelated
    // fields from the host’s list or record envelopes to the browser.
    page.extra.clear();
    let mut seen = HashSet::with_capacity(page.records.len());
    for record in &mut page.records {
        if !seen.insert(&record.uri) {
            return Err(upstream());
        }
        verify(record, author, collection)?;
        record.extra.clear();
    }
    Ok(page)
}

fn post_world(record: &AccountRecord) -> Option<&str> {
    record.value.get("world")?.as_str().filter(|did| valid_did(did))
}

// A public repo can still contain posts from a World that restricted reads.
// Check the World on this version, even if it never reached the projection.
async fn retain_public_posts(state: &State, records: &mut Vec<AccountRecord>) -> Result<(), XrpcError> {
    let worlds: Vec<_> = records.iter().filter_map(post_world).collect();
    let restricted: Vec<String> =
        sqlx::query_scalar("SELECT world FROM service.public_post_cutoff WHERE world = ANY($1) AND reads_restricted")
            .bind(worlds)
            .fetch_all(&state.pool)
            .await
            .map_err(|_| XrpcError::Internal)?;
    records.retain(|record| post_world(record).is_some_and(|did| !restricted.iter().any(|world| world == did)));
    // An unadmitted copy in a different World can still link to the old
    // admission or reply target. Check those exact pins without sending prose.
    let links: Vec<_> = records
        .iter()
        .filter(|record| record.value.get("reply").is_some() || record.value.get("previousAdmission").is_some())
        .map(|record| {
            (
                &record.uri,
                record.value.get("reply"),
                record.value.get("previousAdmission"),
            )
        })
        .collect();
    if !links.is_empty() {
        let public: Vec<String> = sqlx::query_scalar(concat!(
            "SELECT item->>0 FROM jsonb_array_elements($1::jsonb) item \
             CROSS JOIN LATERAL (SELECT jsonb_build_object('reply', item->1, 'previousAdmission', item->2)) v(record) \
             WHERE true",
            include_str!("../post_history/public_links.sql")
        ))
        .bind(sqlx::types::Json(links))
        .fetch_all(&state.pool)
        .await
        .map_err(|_| XrpcError::Internal)?;
        records.retain(|r| {
            (r.value.get("reply").is_none() && r.value.get("previousAdmission").is_none()) || public.contains(&r.uri)
        });
    }
    Ok(())
}

async fn page(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let author = author(&caller, &input)?;
    validate_params(&input, &["collection", "cursor"])?;
    let collection = optional_param(&input, "collection")
        .filter(|kind| matches!(*kind, Post::NSID | Character::NSID | Profile::NSID | Theme::NSID))
        .ok_or_else(|| invalid("collection"))?;
    let cursor = optional_param(&input, "cursor");
    if cursor.is_some_and(|value| !valid_cursor(value)) {
        return Err(invalid("cursor"));
    }
    let repo = state
        .auth
        .account_repo(&input.headers, author)
        .await
        .map_err(|error| pds_error(&error))?;
    let reply = repo
        .list(collection, PAGE_SIZE, cursor)
        .await
        .map_err(|error| pds_error(&error))?;
    let mut result = checked_page(reply, author, collection, cursor)?;
    if collection == Post::NSID && !result.records.is_empty() {
        retain_public_posts(&state, &mut result.records).await?;
    }
    repo.check_browser().await.map_err(|error| pds_error(&error))?;
    Ok(scene_response(result))
}

fn check_current(
    current: Value,
    author: &str,
    collection: &str,
    selected: &RemoveAccountRecordInput,
) -> Result<(), XrpcError> {
    let current: AccountRecord = serde_json::from_value(current).map_err(|_| upstream())?;
    verify(&current, author, collection)?;
    if current.uri != selected.uri {
        return Err(upstream());
    }
    if current.cid != selected.cid {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "RecordConflict",
            message: "This record changed. Review it again before deleting it.".into(),
        });
    }
    Ok(())
}

pub(super) async fn check_publication(state: &State, author: &str, key: &str) -> Result<(), XrpcError> {
    // A paused write may still publish. An edit's key is not its operation ID.
    // Jobs at admission retry only the World decision, never the PDS write.
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM service.outbox \
         WHERE account = $1 AND coalesce(payload->>'rkey', op_id) = $2 AND kind = $3 AND state = 'queued' \
           AND payload->>'stage' IS DISTINCT FROM 'admission')",
    )
    .bind(author)
    .bind(key)
    .bind(outbox::POST_KIND)
    .fetch_one(&state.pool)
    .await
    .map_err(|_| XrpcError::Internal)?;
    if pending {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "RecordPending",
            message: "Motet is still publishing this post. Check it again later.".into(),
        });
    }
    Ok(())
}

async fn delete(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let author = author(&caller, &input)?;
    let selected: RemoveAccountRecordInput = decode_input(&input, "invalid record reference")?;
    let (collection, key) = address(&selected.uri, author).ok_or_else(|| invalid("record URI"))?;
    if !selected.extra.is_empty()
        || selected.cid.len() > 128
        || !selected
            .cid
            .parse::<Cid>()
            .is_ok_and(|cid| cid.to_string() == selected.cid)
    {
        return Err(invalid("record reference"));
    }
    let repo = state
        .auth
        .account_repo(&input.headers, author)
        .await
        .map_err(|error| pds_error(&error))?;
    repo.check_write(collection).map_err(|error| pds_error(&error))?;
    let current = repo.read(collection, key).await.map_err(|error| pds_error(&error))?;
    if collection == Post::NSID {
        check_publication(&state, author, key).await?;
    }
    if let Some(record) = current {
        check_current(record, author, collection, &selected)?;
        if let Some(remaining) = repo
            .delete(collection, key, &selected.cid)
            .await
            .map_err(|error| pds_error(&error))?
        {
            check_current(remaining, author, collection, &selected)?;
            return Err(upstream());
        }
    } else {
        repo.ensure_current().await.map_err(|error| pds_error(&error))?;
    }
    Ok(scene_response(selected))
}
