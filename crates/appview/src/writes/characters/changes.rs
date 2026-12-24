//! An edit or deletion applies only to the version the player saw.

use std::sync::Arc;

use atproto_dasl::{Cid, compute_cid_from_json};
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_character::Character;
use motet_lexicons::at_motet_pilot_deletecharacter::{self as remove, DeleteCharacterInput};
use motet_lexicons::at_motet_pilot_updatecharacter::{self as edit, UpdateCharacterInput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Caller, Method, XrpcError};
use serde_json::{Value, json};

use super::{CREATE, Published, current, invalid, read, upstream, valid_character};
use crate::api::State;
use crate::auth::store::SessionRef;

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

async fn target(
    state: &State,
    caller: &Caller,
    input: &Input,
    author: &str,
    rkey: &str,
    cid: &str,
) -> Result<(SessionRef, Value), XrpcError> {
    let (did, session) = state.auth.delegated_session(caller, &input.headers).await?;
    if author != did {
        return Err(XrpcError::AuthRequired);
    }
    if !input.params.is_empty() || cid.parse::<Cid>().is_err() {
        return Err(invalid());
    }
    let record = current(state.auth.pds(), &session, author, rkey).await?;
    Ok((session, record.matching_version(author, rkey, cid)?))
}

fn replace_text(record: &mut Value, name: String, summary: Option<String>) -> Result<String, XrpcError> {
    // Do not lose createdAt, portraits or fields added by other clients.
    let fields = record.as_object_mut().ok_or_else(upstream)?;
    fields.insert("name".into(), Value::String(name));
    if let Some(summary) = summary {
        fields.insert("summary".into(), Value::String(summary));
    } else {
        fields.remove("summary");
    }
    if !valid_character(record)? {
        return Err(invalid());
    }
    Ok(compute_cid_from_json(record).map_err(|_| invalid())?.to_string())
}

async fn update(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let UpdateCharacterInput {
        author,
        rkey,
        cid,
        name,
        summary,
        extra,
    } = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if !extra.is_empty() {
        return Err(invalid());
    }
    let (session, mut record) = target(&state, &caller, &input, &author, &rkey, &cid).await?;
    let expected = replace_text(&mut record, name, summary)?;
    let pds = state.auth.pds();
    // A timeout can follow a commit. Confirm the result instead of repeating the write.
    let _ = pds
        .put_record_by_ref(&session, &author, Character::NSID, &rkey, &cid, record)
        .await;
    let card = read(pds, &session, &author, &rkey).await?;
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
    let (session, _) = target(&state, &caller, &input, &author, &rkey, &cid).await?;
    let pds = state.auth.pds();
    let _ = pds
        .delete_record_by_ref(&session, &author, Character::NSID, &rkey, &cid)
        .await;
    match read(pds, &session, &author, &rkey).await {
        Err(XrpcError::NotFound) => Ok(Json(json!({"deleted": true})).into_response()),
        Ok(card) if card.cid != cid => Err(conflict()),
        _ => Err(upstream()),
    }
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
            cid: compute_cid_from_json(&value).unwrap().to_string(),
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
        newer.cid = replace_text(&mut newer.value, "Tern".into(), None).unwrap();
        assert_eq!(newer.matching_version(DID, KEY, &cid), Err(conflict()));
    }

    /// Rebuilding from the displayed card would silently drop fields authored elsewhere.
    #[test]
    fn clearing_a_summary_preserves_unedited_fields_but_does_not_expose_them_on_cards() {
        let mut sheet = published();
        sheet.cid = replace_text(&mut sheet.value, "Tern".into(), None).unwrap();
        assert_eq!(sheet.value["origin"], json!({"name":"Bergen"}));
        assert!(sheet.value.get("summary").is_none());
        let card = sheet.card(DID).unwrap();
        assert_eq!(card.created_at, "2026-03-01T12:15:00Z");
        assert!(card.extra.is_empty());
    }
}
