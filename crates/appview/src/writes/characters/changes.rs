//! An edit or deletion applies only to the version the player saw.

use std::sync::Arc;

use atproto_dasl::Cid;
use atproto_record::tid::Tid;
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_character::{Character, Sheet};
use motet_lexicons::at_motet_pilot_deletecharacter::{self as remove, DeleteCharacterInput};
use motet_lexicons::at_motet_pilot_updatecharacter::{self as edit, UpdateCharacterInput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Caller, Method, XrpcError};
use serde_json::{Value, json};

use super::{
    CREATE, Published, confirmed_card, current, invalid, pds_error, portrait, record_cid, repository, upstream,
};
use crate::api::State;
use crate::auth::pds::AccountRepo;

const UPDATE: Method = Method {
    nsid: edit::NSID,
    ..CREATE
};
const DELETE: Method = Method {
    nsid: remove::NSID,
    max_body: 4096,
    ..CREATE
};

pub(super) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(UPDATE, update).method(DELETE, delete)
}

fn conflict() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "CharacterConflict",
        message: "This card has changed. Check the latest version before trying again.".into(),
    }
}

impl Published {
    fn matching_version(self, author: &str, rkey: &str, cid: &str) -> Result<Value, XrpcError> {
        if self.checked_key(author)? != rkey {
            return Err(upstream());
        }
        if self.cid != cid {
            return Err(conflict());
        }
        Ok(self.value)
    }
}

async fn target<'a>(
    state: &'a State,
    caller: &Caller,
    input: &'a Input,
    author: &str,
    rkey: &str,
    cid: &str,
) -> Result<(AccountRepo<'a>, Value), XrpcError> {
    let (did, session) = state.auth.delegated_session(caller, &input.headers).await?;
    if author != did {
        return Err(XrpcError::AuthRequired);
    }
    if !input.params.is_empty() || cid.parse::<Cid>().is_err() || Tid::decode(rkey).is_err() {
        return Err(invalid());
    }
    let repo = repository(state, caller, input, session, author).await?;
    let record: Published = serde_json::from_value(current(&repo, rkey).await?).map_err(|_| upstream())?;
    Ok((repo, record.matching_version(author, rkey, cid)?))
}

fn replace_text(
    record: &mut Value,
    name: String,
    summary: Option<String>,
    sheet: Option<Sheet>,
) -> Result<String, XrpcError> {
    // Do not lose createdAt, portraits or fields added by other clients.
    let fields = record.as_object_mut().ok_or_else(upstream)?;
    fields.insert("name".into(), Value::String(name));
    if let Some(summary) = summary {
        fields.insert("summary".into(), Value::String(summary));
    } else {
        fields.remove("summary");
    }
    if let Some(mut updated) = sheet {
        if !updated.extra.is_empty() || !updated.valid_custom() {
            return Err(invalid());
        }
        // Older clients omit the sheet. Newer clients may have stored fields we never show.
        if let Some(previous) = fields.remove("sheet") {
            let previous: Sheet = serde_json::from_value(previous).map_err(|_| upstream())?;
            // An older editor cannot see a custom template. It must not clear it.
            if updated.fields != previous.fields {
                return Err(invalid());
            }
            updated.extra = previous.extra;
        }
        fields.insert("sheet".into(), json!(updated));
    }
    record_cid(record)
}

async fn update(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let UpdateCharacterInput {
        author,
        rkey,
        cid,
        name,
        summary,
        sheet,
        portrait_jpeg,
        remove_portrait,
        extra,
    } = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if !extra.is_empty() {
        return Err(invalid());
    }
    let edit = portrait::Edit::parse(
        &caller,
        &input.headers,
        &author,
        portrait_jpeg,
        remove_portrait.unwrap_or(false),
    )?;
    let (repo, mut record) = target(&state, &caller, &input, &author, &rkey, &cid).await?;
    let text_cid = replace_text(&mut record, name, summary, sheet)?;
    let expected = if let Some(edit) = edit {
        edit.apply(&repo, &mut record).await?
    } else {
        text_cid
    };
    let reply = repo
        .put(Character::NSID, &rkey, &cid, record)
        .await
        .map_err(|error| pds_error(&error))?;
    let card = confirmed_card(reply.ok_or(XrpcError::NotFound)?, &author, &rkey)?;
    if card.cid == expected {
        Ok(Json(card).into_response())
    } else if card.cid == cid {
        Err(upstream())
    } else {
        Err(conflict())
    }
}

async fn delete(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let DeleteCharacterInput {
        author,
        rkey,
        cid,
        extra,
    } = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if !extra.is_empty() {
        return Err(invalid());
    }
    let (repo, _) = target(&state, &caller, &input, &author, &rkey, &cid).await?;
    let remaining = repo
        .delete(Character::NSID, &rkey, &cid)
        .await
        .map_err(|error| pds_error(&error))?;
    if let Some(record) = remaining {
        if confirmed_card(record, &author, &rkey)?.cid != cid {
            return Err(conflict());
        }
        return Err(upstream());
    }
    Ok(Json(json!({"deleted": true})).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DID: &str = "did:plc:abcdefghijklmnopqrstuvwx";
    const KEY: &str = "3jzfcijpj2z2a";

    fn published() -> Published {
        let value = json!({
            "$type":Character::NSID, "createdAt":"2026-03-01T12:15:00Z", "name":"Sparrow",
            "summary":"First mate", "origin":{"name":"Bergen"}
        });
        Published {
            uri: format!("at://{DID}/{}/{KEY}", Character::NSID),
            cid: record_cid(&value).unwrap(),
            value,
        }
    }

    /// Comparing only the URI would let an old tab replace or remove a newer version.
    #[test]
    fn a_change_requires_the_exact_owner_path_and_version() {
        let cid = published().cid;
        let other = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
        assert!(published().matching_version(other, KEY, &cid).is_err());
        assert!(published().matching_version(DID, "3jzfcijpj2z2b", &cid).is_err());
        let mut newer = published();
        newer.cid = replace_text(&mut newer.value, "Tern".into(), None, None).unwrap();
        assert_eq!(newer.matching_version(DID, KEY, &cid), Err(conflict()));
    }

    /// An older editor must not erase the sheet, or an edit expose unrecognized fields on a card.
    #[test]
    fn edits_touch_only_the_sheet_fields_the_player_can_review() {
        let mut record = published();
        record.value["sheet"] = json!({"epithet":"Wanderer", "extension":42});
        replace_text(&mut record.value, "Tern".into(), None, None).unwrap();
        assert_eq!(record.value["sheet"]["epithet"], "Wanderer");
        let update = serde_json::from_value(json!({"traits":"Keen eyes"})).unwrap();
        record.cid = replace_text(&mut record.value, "Tern".into(), None, Some(update)).unwrap();
        assert_eq!(record.value["sheet"]["extension"], 42);
        let sheet = record.card(DID).unwrap().sheet.unwrap();
        assert!(sheet.extra.is_empty());
        assert!(sheet.epithet.is_none());
        assert_eq!(sheet.traits.as_deref(), Some("Keen eyes"));
    }

    /// Rebuilding from the displayed card would silently drop fields authored elsewhere.
    #[test]
    fn clearing_a_summary_preserves_unedited_fields_but_does_not_expose_them_on_cards() {
        let mut sheet = published();
        let original = json!({
            "$type": "blob", "ref": {"$link": atproto_dasl::cid::compute_raw_cid(b"elsewhere").to_string()},
            "mimeType": "image/webp", "size": 9
        });
        sheet.value["portrait"] = original.clone();
        sheet.cid = replace_text(&mut sheet.value, "Tern".into(), None, None).unwrap();
        assert_eq!(sheet.value["origin"], json!({"name":"Bergen"}));
        assert_eq!(sheet.value["portrait"], original);
        assert!(sheet.value.get("summary").is_none());
        let card = sheet.card(DID).unwrap();
        assert_eq!(card.created_at, "2026-03-01T12:15:00Z");
        assert_eq!(card.has_portrait, Some(false));
        assert!(card.extra.is_empty());
    }
}
