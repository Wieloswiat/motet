//! Only the World owner can consult earlier public themes. Restoring one
//! uses the same revision-checked settings save as any other edit.

use std::sync::Arc;

use atproto_lexicon::validation::syntax::{validate_cid, validate_tid};
use axum::http::StatusCode;
use axum::response::Response;
use futures::TryStreamExt as _;
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_themehistory::{self, Entry, ThemeHistoryInput, ThemeHistoryOutput};
use motet_lexicons::at_motet_pilot_worldconfig::WorldConfig;
use motet_lexicons::at_motet_pilot_worlddefs::Settings;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Map;
use sqlx::{PgPool, types::Json};

use crate::api::{State, database_error, invalid, scene_response, valid_did};
use crate::world_details::with_worlds;
use crate::writes::post::decode_input;
use crate::writes::world::management;

const READ: Method = Method {
    nsid: at_motet_pilot_themehistory::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 8192,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(READ, read)
}

async fn read(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: ThemeHistoryInput = decode_input(&input, "invalid theme history request")?;
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    if !form.extra.is_empty()
        || !valid_did(&form.world)
        || !(1..=512).contains(&form.revision.len())
        || form.revision.chars().any(char::is_control)
    {
        return Err(invalid("theme history request"));
    }
    let (target, current) = Box::pin(management::current_settings(
        &state,
        &session,
        &input,
        &form.actor,
        &form.world,
    ))
    .await?;
    let history = earlier(&state.pool, current, &form.revision).await?;
    session
        .delegation()
        .check(
            &state,
            &target,
            motet_lexicons::at_motet_pilot_play_manageworld::NSID,
            crate::writes::world::release::Access::History(&form.world),
        )
        .await?;
    Ok(scene_response(ThemeHistoryOutput {
        world: form.world,
        revision: form.revision,
        history,
        extra: Map::new(),
    }))
}

#[derive(sqlx::FromRow)]
struct Row {
    rev: Option<String>,
    cid: Option<String>,
    record: Option<String>,
}

impl Row {
    fn decode(self) -> Option<(String, WorldConfig)> {
        let rev = self.rev?;
        validate_tid(&rev).ok()?;
        validate_cid(&self.cid?).ok()?;
        let record: WorldConfig = serde_json::from_str(&self.record?).ok()?;
        validate_cid(&record.profile_cid).ok()?;
        if record.extra.len() != 1 || record.extra.get("$type")?.as_str()? != WorldConfig::NSID {
            return None;
        }
        Some((rev, record))
    }
}

async fn earlier(pool: &PgPool, settings: Settings, revision: &str) -> Result<Vec<Entry>, XrpcError> {
    if !settings.public || settings.members_only {
        return Err(XrpcError::NotFound);
    }
    if settings.revision != revision {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "The World changed. Reload its settings to see earlier themes.".into(),
        });
    }
    let mut details = settings.details;
    let Some(current) = details.config.take() else {
        return Ok(Vec::new());
    };
    // Only the current Space profile survives in the projection. Require the
    // same pin on every version. Seek past the last deletion even if a newer
    // create arrived first, and bound the scan before checking old records.
    let mut rows = sqlx::query_as::<_, Row>(with_worlds!(
        r#"SELECT h.rev, h.cid, h.record::text AS record
           FROM worlds w
           JOIN projection.records c ON c.uri = 'at://' || w.did || '/at.motet.pilot.worldConfig/self'
           LEFT JOIN LATERAL (
               SELECT rev FROM projection.version_deletions WHERE uri = c.uri ORDER BY rev DESC LIMIT 1
           ) d ON true
           LEFT JOIN LATERAL (
               SELECT v.rev, v.cid, v.record FROM projection.observed_versions v
               WHERE v.uri = c.uri AND v.rev < c.rev AND v.rev > coalesce(d.rev, '')
               ORDER BY v.rev DESC, v.cid LIMIT 32
           ) h ON h.record->>'profileCid' = c.record->>'profileCid'
                AND octet_length(h.record::text) <= 98304
           WHERE w.did = $1 AND NOT w.restricted AND w.display_name = $2
             AND w.description IS NOT DISTINCT FROM $3 AND w.join_policy = $4 AND w.config = $5
           ORDER BY h.rev DESC, h.cid"#
    ))
    .bind(&settings.world)
    .bind(&details.display_name)
    .bind(&details.description)
    .bind(&details.join_policy)
    .bind(Json(&current))
    .fetch(pool);
    let mut history: Vec<Entry> = Vec::new();
    let mut visible = false;
    while let Some(row) = rows.try_next().await.map_err(|e| database_error(&e))? {
        visible = true;
        let Some((rev, record)) = row.decode() else { continue };
        details.config = Some(record.config);
        if !details.valid() {
            continue;
        }
        let Some(theme) = details.config.take().and_then(|config| config.theme) else {
            continue;
        };
        if current.theme.as_ref() != Some(&theme) && !history.iter().any(|entry| entry.theme == theme) {
            history.push(Entry {
                rev,
                theme,
                extra: Map::new(),
            });
        }
    }
    if !visible {
        return Err(XrpcError::NotFound);
    }
    Ok(history)
}

#[cfg(test)]
mod tests;
