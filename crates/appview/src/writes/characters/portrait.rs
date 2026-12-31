//! A portrait is part of the public character, not a separately addressable image.

use std::sync::Arc;

use atproto_dasl::Cid;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use motet_lexicons::Blob;
use motet_xrpc::server::Input;
use motet_xrpc::{Caller, Method, XrpcError};
use serde::Deserialize as _;
use serde_json::{Value, json};

use super::{PUBLIC, Published, invalid, pds_error, public_key, public_record, record_cid};
use crate::api::{self, State};
use crate::auth;
use crate::auth::pds::{AccountRepo, PdsError};
use crate::post_images::jpeg;
pub(super) use crate::post_images::jpeg::MAX_ENCODED;

// The lexicon generator supports JSON bodies only. This query returns image/jpeg.
pub(super) const GET: Method = Method {
    nsid: "at.motet.pilot.getCharacterPortrait",
    ..PUBLIC
};

pub(super) enum Edit {
    Remove,
    Replace(String),
}

impl Edit {
    pub(super) fn parse(
        caller: &Caller,
        headers: &HeaderMap,
        author: &str,
        jpeg: Option<String>,
        remove: bool,
    ) -> Result<Option<Self>, XrpcError> {
        let edit = match (jpeg, remove) {
            (None, false) => return Ok(None),
            (None, true) => Self::Remove,
            (Some(data), false) if data.len() <= MAX_ENCODED => Self::Replace(data),
            _ => return Err(invalid()),
        };
        if !matches!(caller, Caller::AppviewSession { did, .. } if did == author)
            || !auth::matches_account(headers, author, true)
        {
            return Err(XrpcError::AuthRequired);
        }
        Ok(Some(edit))
    }

    pub(super) async fn apply(self, repo: &AccountRepo<'_>, record: &mut Value) -> Result<String, XrpcError> {
        let fields = record.as_object_mut().ok_or_else(invalid)?;
        match self {
            Self::Remove => {
                fields.remove("portrait");
            }
            Self::Replace(encoded) => {
                let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
                let jpeg = jpeg::sanitize(bytes).await?.ok_or_else(invalid)?;
                let blob = repo.upload_portrait(jpeg).await.map_err(|error| match error {
                    PdsError::Status(StatusCode::FORBIDDEN) => XrpcError::Protocol {
                        status: StatusCode::FORBIDDEN,
                        name: "OAuthSessionRequired",
                        message: "Sign in again to allow portrait uploads.".into(),
                    },
                    _ => pds_error(&error),
                })?;
                fields.insert("portrait".into(), json!(blob));
            }
        }
        record_cid(record)
    }
}

fn pinned(record: &Published, author: &str, cid: &str) -> Result<Blob, XrpcError> {
    if record.cid != cid || record.value.get("labels").is_some() {
        return Err(XrpcError::NotFound);
    }
    record.checked_key(author).map_err(|_| XrpcError::NotFound)?;
    let blob = record.value.get("portrait").ok_or(XrpcError::NotFound)?;
    Blob::deserialize(blob).map_err(|_| XrpcError::NotFound)
}

pub(super) async fn get(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    if input
        .headers
        .get("sec-fetch-site")
        .is_some_and(|site| site != "same-origin" && site != "none")
    {
        return Err(XrpcError::NotFound);
    }
    api::validate_params(&input, &["author", "rkey", "cid"])?;
    let (author, rkey) = public_key(&input)?;
    let cid = api::optional_param(&input, "cid")
        .filter(|cid| cid.parse::<Cid>().is_ok())
        .ok_or_else(invalid)?;
    let blob = pinned(&public_record(&state, author, rkey, Some(cid)).await?, author, cid)?;
    let jpeg = jpeg::read(&state.auth, author, &blob).await?;
    // A deletion, edit, or account suspension may have arrived while fetching the blob.
    public_record(&state, author, rkey, Some(cid)).await?;
    let headers = [
        (header::CONTENT_TYPE, jpeg::MIME),
        (header::CACHE_CONTROL, "private, no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox"),
        (
            header::HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
    ];
    Ok((headers, jpeg).into_response())
}

#[cfg(test)]
mod tests {
    use atproto_dasl::cid::compute_raw_cid;

    use super::*;
    use crate::post_images::jpeg::fixture;

    const DID: &str = "did:plc:abcdefghijklmnopqrstuvwx";
    const OTHER: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";

    /// A valid account elsewhere in a browser's saved list cannot change the active player's portrait.
    #[test]
    fn a_portrait_edit_requires_one_browser_actor_and_an_unambiguous_intent() {
        let browser = Caller::AppviewSession {
            did: DID.into(),
            handle: "alice.example".into(),
        };
        let mut headers = HeaderMap::new();
        assert!(Edit::parse(&browser, &headers, DID, None, true).is_err());
        headers.insert("x-motet-account", DID.parse().unwrap());
        let upload = || Some(STANDARD.encode(fixture(1, 1)));
        assert!(Edit::parse(&browser, &headers, DID, upload(), true).is_err());
        assert!(Edit::parse(&browser, &headers, DID, Some("A".repeat(MAX_ENCODED + 1)), false).is_err());
        assert!(Edit::parse(&browser, &headers, OTHER, upload(), false).is_err());
        let account = Caller::Account { did: DID.into() };
        assert!(Edit::parse(&account, &headers, DID, upload(), false).is_err());
        assert!(matches!(
            Edit::parse(&browser, &headers, DID, upload(), false),
            Ok(Some(Edit::Replace(_)))
        ));
        headers.append("x-motet-account", OTHER.parse().unwrap());
        assert!(Edit::parse(&browser, &headers, DID, upload(), false).is_err());
    }

    /// Checking only a blob CID would reveal a stale or labelled card, even when it reuses the same image.
    #[test]
    fn a_blob_must_belong_to_the_requested_unlabelled_card_version() {
        let bytes = fixture(6, 8);
        let blob = compute_raw_cid(&bytes).to_string();
        let mut value = json!({
            "$type": "at.motet.pilot.character", "createdAt": "2026-03-01T12:15:00Z", "name": "Tern",
            "portrait": {"$type": "blob", "ref": {"$link": blob}, "size": bytes.len(), "mimeType": "image/jpeg"}
        });
        let uri = format!("at://{DID}/at.motet.pilot.character/3jzfcijpj2z2a");
        let current = Published {
            uri: uri.clone(),
            cid: record_cid(&value).unwrap(),
            value: value.clone(),
        };
        assert_eq!(pinned(&current, DID, &current.cid).unwrap().reference.link, blob);
        assert!(pinned(&current, OTHER, &current.cid).is_err());
        assert!(pinned(&current, DID, &blob).is_err());
        assert_eq!(current.card(DID).unwrap().has_portrait, Some(true));
        value["labels"] = json!({});
        let labelled = Published {
            uri,
            cid: record_cid(&value).unwrap(),
            value,
        };
        assert!(pinned(&labelled, DID, &labelled.cid).is_err());
    }
}
