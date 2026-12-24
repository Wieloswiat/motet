//! Public lore never reads a private Space. The current projection decides
//! whether a page and its older versions are still visible.

use std::collections::BTreeSet;
use std::sync::Arc;

use atproto_lexicon::validation::syntax::{validate_cid, validate_tid};
use axum::response::Response;
use futures::TryStreamExt as _;
use motet_lexicons::at_motet_pilot_editlore as edit;
use motet_lexicons::at_motet_pilot_getlore::{self, GetLoreOutput};
use motet_lexicons::at_motet_pilot_loredefs::{Changed, Entry, Summary};
use motet_lexicons::at_motet_pilot_page::Page;
use motet_lexicons::at_motet_pilot_play_editlore::{self as host, EditLoreInput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::{Map, Value};

use crate::api::{State, database_error, invalid, optional_param, scene_response, valid_did, validate_params};
use crate::world_details::with_worlds;
use crate::writes::post::decode_input;
use crate::writes::world::{management, upstream};

const READ: Method = Method {
    nsid: at_motet_pilot_getlore::NSID,
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};
const EDIT: Method = Method {
    nsid: edit::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 128 * 1024,
};

macro_rules! in_world {
    ($query:expr) => {
        with_worlds!(concat!(
            ", lore_scope AS (SELECT * FROM worlds WHERE did = $1) ",
            include_str!("lore/pages.sql"),
            $query
        ))
    };
}

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(READ, read).method(EDIT, publish)
}

async fn publish(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: edit::EditLoreInput = decode_input(&input, "invalid lore request")?;
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    let request = EditLoreInput {
        world: form.world,
        action: form.action,
        op: form.op,
        page: form.page,
        swap_record: form.swap_record,
        content: form.content,
        extra: form.extra,
    };
    if !request.valid() {
        return Err(invalid("lore request"));
    }
    // Do not forward prose or a member token for an unavailable World. The
    // tenor still verifies its own current profile and policy on the writer.
    let visible: bool = sqlx::query_scalar(in_world!("SELECT EXISTS (SELECT FROM public_lore)"))
        .bind(&request.world)
        .fetch_one(&state.pool)
        .await
        .map_err(|e| database_error(&e))?;
    if !visible {
        return Err(XrpcError::NotFound);
    }
    let response = management::send(&state, &session, &request.world, host::NSID, &request).await?;
    Ok(scene_response(checked_reply(&request, response)?))
}

fn checked_reply(request: &EditLoreInput, response: Value) -> Result<Changed, XrpcError> {
    let reply: Changed = serde_json::from_value(response).map_err(|_| upstream())?;
    if !reply.extra.is_empty()
        || (request.op.is_some() && !reply.can_edit)
        || reply.page.is_some() != request.op.is_some()
        || reply.page.as_ref().is_some_and(|page| validate_tid(page).is_err())
        || (request.page.is_some() && reply.page != request.page)
        || reply.cid.is_some() != request.content.is_some()
        || reply.cid.as_ref().is_some_and(|cid| validate_cid(cid).is_err())
    {
        return Err(upstream());
    }
    Ok(reply)
}

#[derive(sqlx::FromRow)]
struct Row {
    rkey: Option<String>,
    cid: Option<String>,
    record: Option<Value>,
    matches: Option<bool>,
    historical: bool,
    selected: bool,
}

impl Row {
    fn decode(self) -> Option<Entry> {
        let record: Page = serde_json::from_value(self.record?).ok()?;
        let cid = self.cid?;
        if !record.valid() || validate_cid(&cid).is_err() {
            return None;
        }
        let content = record.content;
        Some(Entry {
            page: self.rkey?,
            cid,
            updated_at: record.updated_at,
            title: content.title,
            parent: content.parent,
            links: content.links,
            stub: content.body.trim().is_empty(),
            matches: self.matches?,
            body: content.body,
            info: content.info,
            extra: Map::new(),
        })
    }
}

fn summary(entry: Entry) -> Summary {
    Summary {
        page: entry.page,
        cid: entry.cid,
        updated_at: entry.updated_at,
        title: entry.title,
        parent: entry.parent,
        links: entry.links,
        stub: entry.stub,
        matches: entry.matches,
        extra: entry.extra,
    }
}

async fn read(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    validate_params(&input, &["world", "page", "version", "q"])?;
    let world = optional_param(&input, "world")
        .filter(|did| valid_did(did))
        .ok_or_else(|| invalid("world"))?;
    let page = optional_param(&input, "page");
    let version = optional_param(&input, "version");
    let q = optional_param(&input, "q").unwrap_or_default();
    if page.is_some_and(|key| validate_tid(key).is_err())
        || version.is_some_and(|cid| page.is_none() || validate_cid(cid).is_err())
        || q.len() > 240
        || q.contains(char::is_control)
    {
        return Err(invalid("lore query"));
    }
    let mut rows = sqlx::query_as::<_, Row>(in_world!(include_str!("lore/read.sql")))
        .bind(world)
        .bind(page)
        .bind(q.trim())
        .bind(version)
        .fetch(&state.pool);
    let mut pages = Vec::new();
    let mut history = Vec::new();
    let mut current = None;
    let mut visible = false;
    while let Some(row) = rows.try_next().await.map_err(|e| database_error(&e))? {
        visible = true;
        let historical = row.historical;
        let selected = row.selected;
        let Some(entry) = row.decode() else { continue };
        if selected {
            current = Some(entry);
        } else if historical {
            history.push(summary(entry));
        } else {
            pages.push(summary(entry));
        }
    }
    if !visible || pages.len() > Page::MAX_PAGES || ((page.is_some() || !history.is_empty()) && current.is_none()) {
        return Err(XrpcError::NotFound);
    }
    let keys: BTreeSet<_> = pages.iter().map(|p| p.page.clone()).collect();
    if pages
        .iter()
        .any(|p| p.parent.as_ref().is_some_and(|id| !keys.contains(id)))
        || current.as_ref().is_some_and(|entry| !keys.contains(&entry.page))
    {
        return Err(XrpcError::NotFound);
    }
    // An old version may still refer to a removed page. Do not send that
    // page's key, even when the caller can see the rest of the revision.
    for item in pages.iter_mut().chain(&mut history) {
        item.links.retain(|id| keys.contains(id));
        item.parent = item.parent.take().filter(|id| keys.contains(id));
    }
    if let Some(entry) = &mut current {
        entry.links.retain(|id| keys.contains(id));
        entry.parent = entry.parent.take().filter(|id| keys.contains(id));
    }
    Ok(scene_response(GetLoreOutput {
        pages,
        current,
        history,
        extra: Map::new(),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Archiving disables editing even for the owner. A read-only answer is
    /// valid for a status check but must never confirm a page deletion.
    #[test]
    fn archived_lore_remains_readable_without_confirming_a_write() {
        let world = "did:web:world.example";
        let status = serde_json::from_value(json!({"world":world, "action":"status"})).unwrap();
        let reply = checked_reply(&status, json!({"canEdit":false})).unwrap();
        assert!(!reply.can_edit);

        let page = "3jzfcijpj2z2a";
        let delete = serde_json::from_value(json!({
            "world":world, "action":"delete", "op":"remove", "page":page,
            "swapRecord":atproto_dasl::cid::compute_cid(b"lore").to_string()
        }))
        .unwrap();
        assert!(checked_reply(&delete, json!({"canEdit":false, "page":page})).is_err());
        assert!(checked_reply(&delete, json!({"canEdit":true, "page":page})).is_ok());
    }
}
