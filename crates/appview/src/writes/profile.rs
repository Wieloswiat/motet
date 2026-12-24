//! Edit the signed-in player's public profile at its source. Readers use the public projection.

use std::sync::Arc;

use atproto_dasl::{Cid, compute_cid_from_json};
use atproto_identity::validation::is_valid_handle;
use atproto_lexicon::validation::{ValidateFlags, validate_record};
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{SecondsFormat, Utc};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_character::Character;
use motet_lexicons::at_motet_pilot_getprofile::{self as get_profile, View};
use motet_lexicons::at_motet_pilot_getpublicprofile::{self as get_public, GetPublicProfileOutput};
use motet_lexicons::at_motet_pilot_profile::Profile;
use motet_lexicons::at_motet_pilot_updateprofile::{self as update_profile, UpdateProfileInput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::characters;
use crate::api::{self, State};
use crate::auth::{pds::PdsClient, store::SessionRef};

const GET: Method = Method {
    nsid: get_profile::NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};
const UPDATE: Method = Method {
    nsid: update_profile::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 48 * 1024,
};
const PUBLIC: Method = Method {
    nsid: get_public::NSID,
    access: Access::Public,
    ..GET
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(GET, get).method(UPDATE, update).method(PUBLIC, public)
}

fn invalid() -> XrpcError {
    api::invalid("profile")
}

fn upstream() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "Could not confirm your profile with your account host.".into(),
    }
}

fn conflict() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "ProfileConflict",
        message: "Your profile has changed. Check the latest version before saving.".into(),
    }
}

fn valid(value: &Value) -> Result<bool, XrpcError> {
    let catalog = motet_lexicons::catalog().map_err(|_| XrpcError::Internal)?;
    Ok(value.get("$type").and_then(Value::as_str) == Some(Profile::NSID)
        && validate_record(Profile::NSID, value, catalog, ValidateFlags::empty()).is_ok())
}

#[derive(Deserialize, sqlx::FromRow)]
struct Published {
    uri: String,
    cid: String,
    value: Value,
}

impl Published {
    fn checked(self, author: &str) -> Result<Self, XrpcError> {
        if self.uri != format!("at://{author}/{}/self", Profile::NSID)
            || !valid(&self.value)?
            || compute_cid_from_json(&self.value).map_err(|_| upstream())?.to_string() != self.cid
        {
            return Err(upstream());
        }
        Ok(self)
    }
}

fn view(author: String, current: Option<Published>) -> Result<View, XrpcError> {
    let mut profile = View {
        author,
        cid: None,
        display_name: None,
        pronouns: None,
        description: None,
        languages: None,
        created_at: None,
        extra: Map::new(),
    };
    if let Some(record) = current {
        let fields: Profile = serde_json::from_value(record.value).map_err(|_| upstream())?;
        profile.cid = Some(record.cid);
        profile.display_name = fields.display_name;
        profile.pronouns = fields.pronouns;
        profile.description = fields.description;
        profile.languages = fields.languages;
        profile.created_at = Some(fields.created_at);
    }
    Ok(profile)
}

async fn read(pds: &PdsClient, session: &SessionRef, did: &str) -> Result<Option<Published>, XrpcError> {
    let reply = pds
        .get_current_record_by_ref(session, did, Profile::NSID, "self")
        .await
        .map_err(|_| upstream())?;
    reply
        .map(|body| {
            serde_json::from_value::<Published>(body)
                .map_err(|_| upstream())?
                .checked(did)
        })
        .transpose()
}

async fn get(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    api::validate_params(&input, &[])?;
    let (did, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    let current = read(state.auth.pds(), &session, &did).await?;
    Ok(api::scene_response(view(did, current)?))
}

struct Change {
    previous: Option<String>,
    value: Value,
    expected: String,
}

fn parse_edit(did: &str, body: &[u8]) -> Result<UpdateProfileInput, XrpcError> {
    let edit: UpdateProfileInput = serde_json::from_slice(body).map_err(|_| invalid())?;
    if edit.author != did {
        return Err(XrpcError::AuthRequired);
    }
    if !edit.extra.is_empty() || edit.cid.as_ref().is_some_and(|cid| cid.parse::<Cid>().is_err()) {
        return Err(invalid());
    }
    Ok(edit)
}

fn prepare(edit: UpdateProfileInput, current: Option<Published>) -> Result<Change, XrpcError> {
    if current.as_ref().map(|record| &record.cid) != edit.cid.as_ref() {
        return Err(conflict());
    }
    // Keep the original creation date and fields added by other clients.
    let mut value = current.map_or_else(
        || {
            json!({
                "$type": Profile::NSID,
                "createdAt": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            })
        },
        |record| record.value,
    );
    let fields = value.as_object_mut().ok_or_else(upstream)?;
    for (key, text) in [
        ("displayName", edit.display_name),
        ("pronouns", edit.pronouns),
        ("description", edit.description),
    ] {
        if let Some(text) = text {
            if key != "description" && text.contains(char::is_control) {
                return Err(invalid());
            }
            fields.insert(key.into(), Value::String(text));
        } else {
            fields.remove(key);
        }
    }
    if let Some(languages) = edit.languages {
        if languages.is_empty() {
            fields.remove("languages");
        } else {
            fields.insert(
                "languages".into(),
                Value::Array(languages.into_iter().map(Value::String).collect()),
            );
        }
    }
    if !valid(&value)? {
        return Err(invalid());
    }
    let expected = compute_cid_from_json(&value).map_err(|_| invalid())?.to_string();
    Ok(Change {
        previous: edit.cid,
        value,
        expected,
    })
}

async fn update(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    api::validate_params(&input, &[])?;
    let (did, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    let edit = parse_edit(&did, &input.body)?;
    let pds = state.auth.pds();
    let change = prepare(edit, read(pds, &session, &did).await?)?;
    // Even a lost response may follow a commit. Never repeat or relax a conditional write.
    let _ = match &change.previous {
        Some(cid) => {
            pds.put_record_by_ref(&session, &did, Profile::NSID, "self", cid, change.value)
                .await
        }
        None => {
            pds.create_record_by_ref(&session, Profile::NSID, Some("self"), change.value)
                .await
        }
    };
    let result = read(pds, &session, &did).await?;
    let actual = result.as_ref().map(|record| &record.cid);
    if actual == Some(&change.expected) {
        Ok(api::scene_response(view(did, result)?))
    } else if actual == change.previous.as_ref() {
        Err(upstream())
    } else {
        Err(conflict())
    }
}

#[derive(sqlx::FromRow)]
struct Projected {
    handle: Option<String>,
    #[sqlx(flatten)]
    profile: Published,
}

async fn public(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    api::validate_params(&input, &["author"])?;
    let author = api::optional_param(&input, "author")
        .filter(|did| api::valid_did(did))
        .ok_or_else(invalid)?;
    // The account check covers both the profile and cards. Never fill gaps from history or a private Space.
    let mut snapshot = state
        .pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .map_err(|error| api::database_error(&error))?;
    let row: Projected = sqlx::query_as(
        "SELECT r.uri, r.cid, r.record AS value, a.handle FROM projection.records r \
         LEFT JOIN projection.accounts a USING (did) \
         WHERE r.uri = $1 AND r.did = $2 AND r.cid IS NOT NULL AND a.active IS DISTINCT FROM false \
           AND NOT (r.record ? 'labels')",
    )
    .bind(format!("at://{author}/{}/self", Profile::NSID))
    .bind(author)
    .fetch_optional(&mut *snapshot)
    .await
    .map_err(|error| api::database_error(&error))?
    .ok_or(XrpcError::NotFound)?;
    let profile = row.profile.checked(author).map_err(|_| XrpcError::NotFound)?;
    let cards: Vec<characters::Published> = sqlx::query_as(
        "SELECT uri, cid, record AS value FROM projection.records \
         WHERE did = $1 AND collection = $2 AND cid IS NOT NULL AND NOT (record ? 'labels') \
         ORDER BY rkey COLLATE \"C\" DESC LIMIT 20",
    )
    .bind(author)
    .bind(Character::NSID)
    .fetch_all(&mut *snapshot)
    .await
    .map_err(|error| api::database_error(&error))?;
    snapshot.commit().await.map_err(|error| api::database_error(&error))?;
    Ok(api::scene_response(GetPublicProfileOutput {
        profile: view(author.to_owned(), Some(profile))?,
        handle: row
            .handle
            .filter(|h| h != "handle.invalid" && is_valid_handle(h).as_deref() == Some(h)),
        characters: cards.into_iter().filter_map(|card| card.card(author).ok()).collect(),
        extra: Map::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DID: &str = "did:plc:abcdefghijklmnopqrstuvwx";
    const OTHER: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";

    fn published() -> Published {
        let value = json!({
            "$type": Profile::NSID, "createdAt": "2025-01-01T00:00:00Z", "languages": ["fr", "en"],
            "displayName": "Mae", "description": "Old", "extension": {"nested": 12}
        });
        Published {
            uri: format!("at://{DID}/{}/self", Profile::NSID),
            cid: compute_cid_from_json(&value).unwrap().to_string(),
            value,
        }
    }

    /// An old tab must not overwrite a different player or resurrect a deleted profile.
    #[test]
    fn edits_require_the_same_player_and_exact_version_including_absence() {
        let draft = json!({"author": DID, "pronouns": "she/her"}).to_string();
        assert_eq!(parse_edit(OTHER, draft.as_bytes()), Err(XrpcError::AuthRequired));
        let create = || parse_edit(DID, draft.as_bytes()).unwrap();
        let first = prepare(create(), None).unwrap();
        assert!(first.previous.is_none());
        assert_eq!(prepare(create(), Some(published())).err(), Some(conflict()));
        let edit = || UpdateProfileInput {
            cid: Some(first.expected.clone()),
            ..create()
        };
        assert_eq!(prepare(edit(), None).err(), Some(conflict()));
        assert_eq!(prepare(edit(), Some(published())).err(), Some(conflict()));
        assert!(published().checked(OTHER).is_err());
        let mut changed = published();
        changed.value["displayName"] = json!("Mira");
        assert!(changed.checked(DID).is_err());
    }

    /// Rebuilding from the displayed fields would erase data from other clients.
    #[test]
    fn clearing_text_preserves_unedited_fields_without_exposing_extensions() {
        let original = published().checked(DID).unwrap();
        let edit = json!({"author": DID, "cid": original.cid, "displayName": "Mira"});
        let change = prepare(parse_edit(DID, edit.to_string().as_bytes()).unwrap(), Some(original)).unwrap();
        assert_eq!(change.previous, Some(published().cid));
        assert_eq!(change.value["createdAt"], "2025-01-01T00:00:00Z");
        assert_eq!(change.value["languages"], json!(["fr", "en"]));
        assert_eq!(change.value["extension"], json!({"nested": 12}));
        assert!(change.value.get("description").is_none());
        let updated = Published {
            value: change.value,
            cid: change.expected,
            ..published()
        };
        let visible = view(DID.into(), Some(updated.checked(DID).unwrap())).unwrap();
        assert_eq!(visible.display_name.as_deref(), Some("Mira"));
        assert!(visible.extra.is_empty());
    }

    /// A client can bypass the form or count a combining mark as another character.
    #[test]
    fn the_host_checks_graphemes_and_rejects_unexpected_profile_fields() {
        let draft = |text| serde_json::from_value(json!({"author": DID, "description": text})).unwrap();
        let limit = "e\u{301}".repeat(300);
        assert!(prepare(draft(&limit), None).is_ok());
        assert_eq!(prepare(draft(&format!("{limit}!")), None).err(), Some(invalid()));
        let injected = json!({"author": DID, "createdAt": "2020-01-01T00:00:00Z"});
        assert_eq!(parse_edit(DID, injected.to_string().as_bytes()), Err(invalid()));
    }
}
