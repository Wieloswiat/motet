//! A converted World's old public scenes remain read-only. Membership in
//! the World does not grant access to any of its new scene Spaces.

use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_memberhistory::{MemberHistoryInput, MemberHistoryOutput, NSID, Scene};
use motet_lexicons::{
    Record as _, at_motet_pilot_admission::Admission, at_motet_pilot_post::Post,
    at_motet_pilot_scene::Scene as PublicScene,
};
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{conversion, creation::no_store, invalid, management, member_table, turns};
use crate::api::{State, page_cursor, valid_rkey};
use crate::auth::{self, store::SessionRef};
use crate::outbox::cutoff;

#[cfg(test)]
mod tests;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};
const PAGE: usize = 16;

pub(crate) async fn handle(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(read(&state, &caller, &input).await))
}

async fn read(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    const INVALID: &str = "invalid history request";
    let form: MemberHistoryInput = turns::command(input, INVALID)?;
    if !form.extra.is_empty()
        || form.scene.as_deref().is_some_and(|key| !valid_rkey(key))
        || form.cursor.as_deref().is_some_and(|key| !valid_rkey(key))
    {
        return Err(invalid(INVALID));
    }
    let session = management::session(state, caller, input, &form.actor).await?;
    // Each overview consumes a new service token. The World can revoke
    // membership or roster access while we wait for the local projection.
    let authorize = || async {
        let overview = member_table::current_overview(state, &session, form.world.clone(), None).await?;
        if overview.converted != Some(true) {
            return Err(XrpcError::NotFound);
        }
        Ok(())
    };
    authorize().await?;
    let (page, checkpoint) = stage(&state.pool, session.reference, &form).await?;
    let response = Json(&page).into_response();
    authorize().await?;
    let mut tx = state
        .auth
        .lock_write_session(caller, &input.headers, session.reference)
        .await?;
    checkpoint.recheck(&mut tx, session.reference, &page).await?;
    tx.commit().await.map_err(|_| XrpcError::Internal)?;
    Ok(response)
}

#[derive(sqlx::FromRow, PartialEq, Eq)]
struct Checkpoint {
    archive_seq: Option<i64>,
    projection_id: i64,
    revision: Option<Uuid>,
    frozen_cid: String,
    // A refresh can narrow the RPC grant without changing the selected account.
    generation: i64,
}

impl Checkpoint {
    async fn load(
        conn: &mut PgConnection,
        session: SessionRef,
        actor: &str,
        world: &str,
        authors: &[&str],
    ) -> Result<Self, XrpcError> {
        sqlx::query_as(include_str!("legacy_history/checkpoint.sql"))
            .bind(actor)
            .bind(world)
            .bind(authors)
            .bind(session.as_bytes())
            .fetch_optional(conn)
            .await
            .map_err(|_| XrpcError::Internal)?
            .ok_or(XrpcError::NotFound)
    }

    async fn recheck(
        &self,
        conn: &mut PgConnection,
        session: SessionRef,
        page: &MemberHistoryOutput,
    ) -> Result<(), XrpcError> {
        // A rebuild can replace the schema at the same sequence. Author
        // blocks live outside the archive and the reader's own safety revision.
        let authors = page
            .places
            .iter()
            .filter_map(|row| row.get("author")?.as_str())
            .collect::<Vec<_>>();
        if *self != Self::load(conn, session, &page.actor, &page.world, &authors).await? {
            return Err(XrpcError::NotFound);
        }
        Ok(())
    }
}

// Share the Inbox's live admission and record checks, not its audience.
macro_rules! visible {
    ($query:literal) => {
        concat!(
            include_str!("legacy_history/safety.sql"),
            include_str!("../../inbox/visible.sql"),
            include_str!($query)
        )
    };
}

async fn stage(
    pool: &PgPool,
    session: SessionRef,
    form: &MemberHistoryInput,
) -> Result<(MemberHistoryOutput, Checkpoint), XrpcError> {
    let selected = form.scene.as_deref();
    let (after_title, after_place) = match selected {
        None => (form.cursor.as_deref(), None),
        Some(_) => (None, form.cursor.as_deref().map(page_cursor).transpose()?),
    };
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .map_err(|_| XrpcError::Internal)?;
    let checkpoint = Checkpoint::load(&mut tx, session, &form.actor, &form.world, &[]).await?;
    if !cutoff::history_matches(&mut tx, &form.world)
        .await
        .map_err(|_| XrpcError::Internal)?
    {
        return Err(XrpcError::NotFound);
    }
    let limit = i64::try_from(PAGE + 1).map_err(|_| XrpcError::Internal)?;
    let mut titles: Vec<(String, String, Value)> = sqlx::query_as(visible!("legacy_history/scenes.sql"))
        .bind(&form.actor)
        .bind(&form.world)
        .bind(selected)
        .bind(after_title)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| XrpcError::Internal)?;
    let mut cursor = if titles.len() > PAGE {
        titles.pop();
        titles.last().map(|(key, _, _)| key.clone())
    } else {
        None
    };
    let mut scenes = Vec::with_capacity(titles.len());
    for (scene, cid, record) in titles {
        if !valid_rkey(&scene) || !conversion::valid(PublicScene::NSID, &record, &cid) {
            return Err(XrpcError::NotFound);
        }
        let title = record.get("title").and_then(Value::as_str).ok_or(XrpcError::NotFound)?;
        scenes.push(Scene {
            scene,
            title: if title.trim().is_empty() {
                "Untitled".into()
            } else {
                title.into()
            },
            extra: Map::new(),
        });
    }
    let places = if let Some(scene) = selected {
        if scenes.len() != 1 {
            return Err(XrpcError::NotFound);
        }
        let (epoch, seq) = after_place.unwrap_or((-1, -1));
        let mut rows: Vec<Admitted> = sqlx::query_as(visible!("legacy_history/places.sql"))
            .bind(&form.actor)
            .bind(&form.world)
            .bind(scene)
            .bind(epoch)
            .bind(seq)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
            .map_err(|_| XrpcError::Internal)?;
        if rows.len() > PAGE {
            rows.pop();
            cursor = rows.last().map(|row| format!("{}:{}", row.epoch, row.place_seq));
        }
        rows.into_iter().map(Admitted::present).collect()
    } else {
        Vec::new()
    };
    tx.commit().await.map_err(|_| XrpcError::Internal)?;
    let page = MemberHistoryOutput {
        actor: form.actor.clone(),
        world: form.world.clone(),
        scenes,
        places,
        cursor,
        extra: Map::new(),
    };
    Ok((page, checkpoint))
}

#[derive(sqlx::FromRow)]
struct Admitted {
    epoch: i64,
    place_seq: i64,
    author: String,
    post_cid: String,
    record: Value,
    admission_cid: String,
    admission: Value,
    allowed: bool,
}

impl Admitted {
    fn present(self) -> Value {
        let place = json!({"epoch": self.epoch, "seq": self.place_seq});
        if !self.allowed
            || !auth::valid_player_did(&self.author)
            || !conversion::valid(Admission::NSID, &self.admission, &self.admission_cid)
            || !conversion::valid(Post::NSID, &self.record, &self.post_cid)
        {
            return json!({"kind": "withheld", "place": place});
        }
        // Never forward the full record: later fields, mentions, images and
        // character addresses are not part of this read-only view.
        let Value::Object(mut fields) = self.record else {
            return json!({"kind": "withheld", "place": place});
        };
        fields.retain(|key, _| matches!(key.as_str(), "register" | "body"));
        fields.insert("kind".into(), "post".into());
        fields.insert("author".into(), self.author.into());
        fields.insert("place".into(), place);
        Value::Object(fields)
    }
}
