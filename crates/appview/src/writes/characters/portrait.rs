//! A portrait is part of the public character, not a separately addressable image.

use std::io::Cursor;
use std::sync::Arc;

use atproto_dasl::Cid;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, ImageReader, Limits};
use motet_lexicons::Blob;
use motet_xrpc::server::Input;
use motet_xrpc::{Caller, Method, XrpcError};
use serde::Deserialize as _;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{PUBLIC, Published, invalid, public_key, public_record, record_cid, upstream};
use crate::api::{self, State};
use crate::auth;
use crate::auth::pds::{MAX_PORTRAIT_BYTES, PdsError};

// The lexicon generator supports JSON bodies only. This query returns image/jpeg.
pub(super) const GET: Method = Method {
    nsid: "at.motet.pilot.getCharacterPortrait",
    ..PUBLIC
};
pub(super) const MAX_ENCODED: usize = MAX_PORTRAIT_BYTES.div_ceil(3) * 4;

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

    pub(super) async fn apply(
        self,
        state: &State,
        caller: &Caller,
        headers: &HeaderMap,
        record: &mut Value,
    ) -> Result<String, XrpcError> {
        let fields = record.as_object_mut().ok_or_else(invalid)?;
        match self {
            Self::Remove => {
                fields.remove("portrait");
            }
            Self::Replace(encoded) => {
                let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
                let jpeg = sanitize(bytes).await?;
                let (author, session) = state.auth.delegated_session(caller, headers).await?;
                let blob = state
                    .auth
                    .pds()
                    .upload_portrait(&session, &author, jpeg)
                    .await
                    .map_err(|error| match error {
                        PdsError::Status(StatusCode::FORBIDDEN) => XrpcError::Protocol {
                            status: StatusCode::FORBIDDEN,
                            name: "OAuthSessionRequired",
                            message: "Sign in again to allow portrait uploads.".into(),
                        },
                        _ => upstream(),
                    })?;
                fields.insert("portrait".into(), json!(blob));
            }
        }
        // A switch during a slow upload invalidates the original browser cookie.
        state.auth.delegated_session(caller, headers).await?;
        record_cid(record)
    }
}

// Never send EXIF, comments, or trailing data to the player's host or a reader.
fn raster(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > MAX_PORTRAIT_BYTES || !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(8 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let pixels = if image.width().max(image.height()) > 640 {
        image.thumbnail(640, 640)
    } else {
        image
    }
    .into_rgb8();
    let mut output = Vec::new();
    for quality in [85, 65] {
        output.clear();
        JpegEncoder::new_with_quality(&mut output, quality)
            .encode_image(&pixels)
            .ok()?;
        if output.len() <= MAX_PORTRAIT_BYTES {
            return Some(output);
        }
    }
    None
}

async fn sanitize(bytes: Vec<u8>) -> Result<Vec<u8>, XrpcError> {
    static SLOTS: Semaphore = Semaphore::const_new(4);
    let permit = SLOTS.acquire().await.map_err(|_| XrpcError::Internal)?;
    tokio::task::spawn_blocking(move || {
        // A timeout must not free a slot while the decoder is still running.
        let _slot = permit;
        raster(&bytes)
    })
    .await
    .map_err(|_| XrpcError::Internal)?
    .ok_or_else(invalid)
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
    let source = state
        .auth
        .public_portrait(author, &blob)
        .await
        .map_err(|_| XrpcError::NotFound)?;
    let jpeg = sanitize(source).await.map_err(|_| XrpcError::NotFound)?;
    // A deletion, edit, or account suspension may have arrived while fetching the blob.
    public_record(&state, author, rkey, Some(cid)).await?;
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg"),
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
    use image::RgbImage;

    use super::*;

    const DID: &str = "did:plc:abcdefghijklmnopqrstuvwx";
    const OTHER: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&RgbImage::new(width, height))
            .unwrap();
        bytes
    }

    /// Forwarding the source would publish hidden comments and make retries depend on metadata.
    #[test]
    fn only_pixels_survive_publication_and_the_same_pixels_keep_their_pin() {
        let mut original = jpeg(17, 23);
        let clean = raster(&original).unwrap();
        original.splice(2..2, [0xff, 0xfe, 0, 6, b'h', b'o', b'm', b'e']);
        assert_eq!(raster(&original).unwrap(), clean);
        let view = image::load_from_memory(&clean).unwrap();
        assert_eq!((view.width(), view.height()), (17, 23));
        assert!(raster(&jpeg(1025, 1)).is_none());
        assert!(raster(&jpeg(1, 1025)).is_none());
        assert!(raster(b"\xff\xd8<svg/>\xff\xd9").is_none());
    }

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
        let upload = || Some(STANDARD.encode(jpeg(1, 1)));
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
        let bytes = jpeg(6, 8);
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
