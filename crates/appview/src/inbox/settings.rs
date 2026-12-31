//! Following and notification levels are independent. Changing a level
//! cannot subscribe someone or confer any permission to read a World.

use std::sync::Arc;

use axum::response::Response;
use motet_lexicons::at_motet_pilot_inboxsettings::InboxSettingsOutput;
use motet_lexicons::at_motet_pilot_inboxupdate::InboxUpdateInput;
use motet_xrpc::server::Input;
use motet_xrpc::{Caller, XrpcError};
use sqlx::PgConnection;

use super::{Saved, account, check, database_error, lock, page};
use crate::api::{State, invalid, scene_response, valid_did, valid_rkey, validate_params};
use crate::world_details::with_public_posts;

macro_rules! with_choices {
    ($query:literal) => {
        with_public_posts!(concat!(
            include_str!("visible.sql"),
            include_str!("choices.sql"),
            include_str!("checkpoint.sql"),
            include_str!($query)
        ))
    };
}

pub(super) async fn get(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let actor = account(&caller, &input)?;
    validate_params(&input, &[])?;
    page::<InboxSettingsOutput>(&state, &caller, &input, || {
        sqlx::query_as(with_choices!("settings.sql")).bind(actor)
    })
    .await
}

const fn clock(value: &str) -> bool {
    matches!(
        value.as_bytes(),
        [b'0'..=b'1', b'0'..=b'9', b':', b'0'..=b'5', b'0'..=b'9']
            | [b'2', b'0'..=b'3', b':', b'0'..=b'5', b'0'..=b'9']
    )
}

fn validate(patch: &InboxUpdateInput) -> Result<(), XrpcError> {
    let defaults = patch.player.is_some()
        || patch.watching.is_some()
        || patch.email.is_some()
        || patch.push.is_some()
        || patch.mentions.is_some()
        || patch.quiet_start.is_some()
        || patch.quiet_end.is_some()
        || patch.time_zone.is_some();
    let scoped = patch.following.is_some() || patch.level.is_some();
    if !patch.extra.is_empty()
        || scoped != patch.world.is_some()
        || !matches!(
            (defaults, scoped, patch.clear_unavailable),
            (true, false, None) | (false, true, None) | (false, false, Some(1..=100))
        )
    {
        return Err(invalid("settings"));
    }
    if patch
        .scene
        .as_deref()
        .is_some_and(|scene| !scoped || !valid_rkey(scene))
        || patch.world.as_deref().is_some_and(|world| {
            // Keep the composite key within PostgreSQL's btree tuple limit.
            !valid_did(world) || patch.actor.len() + world.len() + patch.scene.as_ref().map_or(0, String::len) > 2500
        })
    {
        return Err(invalid("target"));
    }
    if !matches!(patch.player.as_deref(), None | Some("all" | "replies" | "mute"))
        || !matches!(patch.watching.as_deref(), None | Some("all" | "replies" | "mute"))
        || !matches!(
            patch.level.as_deref(),
            None | Some("all" | "replies" | "mute" | "inherit")
        )
        || !matches!(patch.email.as_deref(), None | Some("off" | "now" | "daily" | "weekly"))
        || patch
            .time_zone
            .as_deref()
            .is_some_and(|zone| zone.is_empty() || zone.len() > 128 || zone.contains(char::is_control))
    {
        return Err(invalid("preference"));
    }
    match (patch.quiet_start.as_deref(), patch.quiet_end.as_deref()) {
        (None, None) | (Some(""), Some("")) => Ok(()),
        (Some(start), Some(end)) if start != end && clock(start) && clock(end) => Ok(()),
        _ => Err(invalid("quiet hours")),
    }
}

pub(super) async fn update(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let actor = account(&caller, &input)?;
    validate_params(&input, &[])?;
    let patch: InboxUpdateInput = serde_json::from_slice(&input.body).map_err(|_| invalid("settings"))?;
    if patch.actor != actor {
        return Err(XrpcError::AuthRequired);
    }
    validate(&patch)?;
    let (session, mut tx) = lock(&state, &caller, &input).await?;
    sqlx::query("INSERT INTO service.inbox_preferences(actor) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(|e| database_error(&e))?;
    if let Some(count) = patch.clear_unavailable {
        lock_subscriptions(&mut tx, actor).await?;
        let cleared = sqlx::query(with_choices!("clear.sql"))
            .bind(actor)
            .bind(count)
            .execute(&mut *tx)
            .await
            .map_err(|e| database_error(&e))?;
        if cleared.rows_affected() == 0 {
            return Err(invalid("unavailable count"));
        }
    } else if let Some(world) = &patch.world {
        lock_subscriptions(&mut tx, actor).await?;
        subscription(&mut tx, &patch, world).await?;
    } else {
        let saved = sqlx::query(
            "UPDATE service.inbox_preferences SET player = coalesce($2,player), watching = coalesce($3,watching), \
             mentions = coalesce($9,mentions), email = coalesce($4,email), push = coalesce($5,push), \
             time_zone = coalesce($6,time_zone), \
             quiet_start = nullif(coalesce($7,quiet_start), ''), quiet_end = nullif(coalesce($8,quiet_end), '') \
             WHERE actor = $1 AND ($6::text IS NULL OR EXISTS (SELECT FROM pg_timezone_names WHERE name = $6))",
        )
        .bind(actor)
        .bind(patch.player)
        .bind(patch.watching)
        .bind(patch.email)
        .bind(patch.push)
        .bind(patch.time_zone)
        .bind(patch.quiet_start)
        .bind(patch.quiet_end)
        .bind(patch.mentions)
        .execute(&mut *tx)
        .await
        .map_err(|e| database_error(&e))?;
        if saved.rows_affected() != 1 {
            return Err(invalid("time zone"));
        }
    }
    check(&mut tx, actor, session, &[], None).await?;
    tx.commit().await.map_err(|e| database_error(&e))?;
    Ok(scene_response(Saved { actor, ok: true }))
}

// Serialize the read-modify-write and both count checks across tabs.
async fn lock_subscriptions(conn: &mut PgConnection, actor: &str) -> Result<(), XrpcError> {
    sqlx::query("SELECT FROM service.inbox_preferences WHERE actor = $1 FOR UPDATE")
        .bind(actor)
        .execute(conn)
        .await
        .map_err(|e| database_error(&e))?;
    Ok(())
}

async fn subscription(conn: &mut PgConnection, patch: &InboxUpdateInput, world: &str) -> Result<(), XrpcError> {
    let scene = patch.scene.as_deref().unwrap_or_default();
    // An explicit reset frees the slot even if the target has disappeared.
    // Neither its visibility nor the existence of a saved choice affects the reply.
    if patch.following == Some(false) && patch.level.as_deref() == Some("inherit") {
        return remove(conn, &patch.actor, world, scene).await;
    }
    let (old_follow, old_level): (Option<bool>, Option<String>) = sqlx::query_as(with_public_posts!(concat!(
        include_str!("visible.sql"),
        "SELECT sub.following, sub.level FROM worlds w \
         LEFT JOIN service.inbox_subscriptions sub ON sub.actor = $1 AND sub.world = w.did AND sub.scene = $3 \
         WHERE w.did = $2 AND NOT w.restricted \
           AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor = w.did AND $1 = ANY(blocked)) \
           AND ($3 = '' OR EXISTS ( \
             SELECT FROM visible_scenes s WHERE s.world_did = w.did AND s.rkey = $3))"
    )))
    .bind(&patch.actor)
    .bind(world)
    .bind(scene)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| database_error(&e))?
    .ok_or(XrpcError::NotFound)?;
    let following = patch.following.or(old_follow).unwrap_or_default();
    let level = match patch.level.as_deref() {
        None => old_level.as_deref(),
        Some("inherit") => None,
        level => level,
    };
    if !following && level.is_none() {
        return remove(conn, &patch.actor, world, scene).await;
    }
    let result = sqlx::query(
        "INSERT INTO service.inbox_subscriptions(actor, world, scene, following, level) \
         SELECT $1, $2, $3, $4, $5 WHERE $6 OR (SELECT count(*) FROM service.inbox_subscriptions WHERE actor = $1) < 100 \
         ON CONFLICT (actor, world, scene) DO UPDATE SET following = excluded.following, level = excluded.level",
    )
    .bind(&patch.actor)
    .bind(world)
    .bind(scene)
    .bind(following)
    .bind(level)
    .bind(old_follow.is_some())
    .execute(conn)
    .await
    .map_err(|e| database_error(&e))?;
    if result.rows_affected() == 0 {
        return Err(invalid("subscription count"));
    }
    Ok(())
}

async fn remove(conn: &mut PgConnection, actor: &str, world: &str, scene: &str) -> Result<(), XrpcError> {
    sqlx::query("DELETE FROM service.inbox_subscriptions WHERE actor = $1 AND world = $2 AND scene = $3")
        .bind(actor)
        .bind(world)
        .bind(scene)
        .execute(conn)
        .await
        .map_err(|e| database_error(&e))?;
    Ok(())
}
