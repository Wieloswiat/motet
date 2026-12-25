//! Themes a player saves to use again. They live in the player's own public repo.

use std::sync::Arc;

use atproto_dasl::compute_cid_from_json;
use atproto_lexicon::validation::{ValidateFlags, validate_record};
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, SecondsFormat};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_accountrecords::AccountRecord;
use motet_lexicons::at_motet_pilot_savetheme::{self as save_theme, SaveThemeInput, SaveThemeOutput};
use motet_lexicons::at_motet_pilot_theme::Theme;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::{Map, Value, json};

use super::post::decode_input;
use super::records::{author, pds_error, upstream, verify};
use crate::api::{State, invalid, scene_response};

const SAVE: Method = Method {
    nsid: save_theme::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    // Custom ornament paths take most of this.
    max_body: 96 * 1024,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(SAVE, save)
}

fn conflict() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "RecordConflict",
        message: "This theme changed. Reload your themes before saving it again.".into(),
    }
}

/// A retry must produce the same bytes, so the key supplies the time.
fn created_at(rkey: &str) -> Option<String> {
    let micros = Tid::decode(rkey).ok()?.timestamp_micros();
    let time = DateTime::from_timestamp_micros(i64::try_from(micros).ok()?)?;
    Some(time.to_rfc3339_opts(SecondsFormat::Micros, true))
}

fn checked_cid(record: &Value) -> Result<String, XrpcError> {
    let catalog = motet_lexicons::catalog().map_err(|_| XrpcError::Internal)?;
    let valid = serde_json::from_value::<Theme>(record.clone()).is_ok_and(|theme| theme.valid())
        && validate_record(Theme::NSID, record, catalog, ValidateFlags::empty()).is_ok();
    if !valid {
        return Err(invalid("theme"));
    }
    Ok(compute_cid_from_json(record).map_err(|_| invalid("theme"))?.to_string())
}

/// Keep createdAt and fields that other clients added.
fn replace(mut current: Value, form: &SaveThemeInput) -> Result<Value, XrpcError> {
    let fields = current.as_object_mut().ok_or_else(upstream)?;
    fields.insert("name".into(), json!(form.name));
    fields.insert("theme".into(), json!(form.theme));
    Ok(current)
}

async fn save(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let author = author(&caller, &input)?;
    let form: SaveThemeInput = decode_input(&input, "invalid theme")?;
    let created_at = created_at(&form.rkey).ok_or_else(|| invalid("theme key"))?;
    if !form.extra.is_empty() {
        return Err(invalid("theme"));
    }
    let new = json!({"$type": Theme::NSID, "name": form.name, "theme": form.theme, "createdAt": created_at});
    let mut expected = checked_cid(&new)?;

    let repo = state
        .auth
        .account_repo(&input.headers, author)
        .await
        .map_err(|error| pds_error(&error))?;
    // Sessions from before the library lack this permission.
    repo.check_write(Theme::NSID).map_err(|error| pds_error(&error))?;
    let saved = if let Some(cid) = &form.cid {
        let current = repo
            .read(Theme::NSID, &form.rkey)
            .await
            .map_err(|error| pds_error(&error))?
            .ok_or(XrpcError::NotFound)?;
        let current = confirmed(current, author, &form.rkey)?;
        let next = replace(current.value, &form)?;
        expected = checked_cid(&next)?;
        // An earlier attempt may have saved this already and lost its reply.
        if current.cid != expected && current.cid != *cid {
            return Err(conflict());
        }
        repo.put(Theme::NSID, &form.rkey, &current.cid, next).await
    } else {
        repo.create_or_read(Theme::NSID, &form.rkey, new).await
    };
    let saved = saved.map_err(|error| pds_error(&error))?.ok_or_else(upstream)?;
    let saved = confirmed(saved, author, &form.rkey)?;
    if saved.cid != expected {
        return Err(if Some(&saved.cid) == form.cid.as_ref() {
            upstream()
        } else {
            conflict()
        });
    }
    Ok(scene_response(SaveThemeOutput {
        uri: saved.uri,
        cid: saved.cid,
        extra: Map::new(),
    }))
}

fn confirmed(record: Value, author: &str, rkey: &str) -> Result<AccountRecord, XrpcError> {
    let record: AccountRecord = serde_json::from_value(record).map_err(|_| upstream())?;
    verify(&record, author, Theme::NSID)?;
    if record.uri.rsplit('/').next() != Some(rkey) {
        return Err(upstream());
    }
    Ok(record)
}
