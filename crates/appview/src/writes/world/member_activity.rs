//! Check only one World at a time. The tenor checks each scene reader; only
//! the AppView sees saved marks. Neither a choice nor a mark grants access.

use std::collections::BTreeSet;
use std::sync::Arc;

use atproto_identity::validation::is_valid_did_method_plc;
use atproto_lexicon::validation::{ValidateFlags, syntax::validate_datetime};
use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::{
    at_motet_pilot_admission as admission, at_motet_pilot_memberactivity as browser,
    at_motet_pilot_play_memberactivity as tenor, valid_directory_label,
};
use motet_rules::world::Place;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use sqlx::PgPool;

use super::{creation::no_store, invalid, management, members_scene, turns, upstream};
use crate::api::State;
use crate::auth::scene_continuation::Stamp;
use crate::auth::store::{SessionRef, SessionStore};
use crate::private_spaces::continuation_wire;
use crate::private_spaces::credential::{DirectoryScope, MAX_PLAY_SEQUENCE, SceneSelection, activity_marks};

#[cfg(test)]
mod tests;

pub(crate) const METHOD: Method = Method {
    nsid: browser::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

pub(crate) async fn handle(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(activity(&state, &caller, &input).await))
}

fn valid_cursor(cursor: &str) -> bool {
    (1..=512).contains(&cursor.len())
        && cursor
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn command(input: &Input) -> Result<browser::MemberActivityInput, XrpcError> {
    const INVALID: &str = "invalid members-only activity request";
    let form: browser::MemberActivityInput = turns::command(input, INVALID)?;
    let valid_action = match (form.action.as_str(), form.choice.as_deref()) {
        ("list", None) => true,
        ("select", Some(token)) => token.len() == 64 && token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        _ => false,
    };
    if !valid_action
        || !form.extra.is_empty()
        || !is_valid_did_method_plc(&form.world)
        || form.cursor.as_deref().is_some_and(|cursor| !valid_cursor(cursor))
    {
        return Err(invalid(INVALID));
    }
    Ok(form)
}

async fn activity(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let form = command(input)?;
    let session = management::session(state, caller, input, &form.actor).await?;
    let pin = || async {
        let current = state
            .auth
            .scene_continuation_session(&input.headers)
            .await
            .map_err(|error| continuation_wire::error(&error))?;
        if current != session.reference {
            return Err(XrpcError::AuthRequired);
        }
        Ok(())
    };
    pin().await?;
    let target = members_scene::controlled_target(state, &form.world).await?;
    let request = tenor::MemberActivityInput {
        world: form.world,
        cursor: form.cursor,
        extra: form.extra,
    };
    // A wait for a bookmark or the continuation slot can outlast membership.
    // Ask the same host about the same page again, using a fresh service token.
    let read = async |pending: Option<Stamp>| {
        pin().await?;
        let check = || async {
            pin().await?;
            let Some(expected) = pending else {
                return Ok(());
            };
            let current = state
                .auth
                .scene_continuation_status(&input.headers)
                .await
                .map_err(|error| continuation_wire::error(&error))?;
            if current != Some(expected) {
                return Err(XrpcError::NotFound);
            }
            // Another tab can hold the slot while the PDS narrows the grant.
            state
                .auth
                .check_browser_rpc(&input.headers, session.actor, target.audience(), tenor::NSID)
                .await
        };
        let value = management::send_to_checked(
            state,
            &session,
            &target,
            tenor::NSID,
            &request,
            super::release::Access::Members,
            check,
        )
        .await?;
        Page::checked(value, &request, session.actor, session.reference)
    };
    let page = read(None).await?;
    let Some(choice) = form.choice else {
        let marks = page.marks(&state.pool, state.auth.members_world_seal()).await?;
        let current = read(None).await?;
        return Ok(Json(page.list(current, marks)?).into_response());
    };
    let selection = SceneSelection::from_activity(page.choice(&choice)?);
    let pending = state
        .auth
        .select_roster_scene(&input.headers, selection)
        .await
        .map_err(|error| continuation_wire::error(&error))?;
    if let Err(error) = read(Some(pending)).await.and_then(|page| page.choice(&choice)) {
        // Never cancel another tab's replacement or an approval already in progress.
        let _ = state.auth.cancel_scene_continuation(&input.headers, pending).await;
        return Err(error);
    }
    Ok(Json(json!({"actor": form.actor, "world": request.world, "pending": pending})).into_response())
}

/// A scene the tenor confirmed this account can read. Never built from browser input.
pub(crate) struct ActivityChoice {
    session: SessionRef,
    space: SpaceUri,
    generation: Tid,
}

impl ActivityChoice {
    pub(crate) fn into_parts(self) -> (SessionRef, SpaceUri, Tid) {
        (self.session, self.space, self.generation)
    }
}

struct Scene {
    choice: ActivityChoice,
    latest: Option<Place>,
    entry: browser::Entry,
}

struct Page {
    actor: String,
    world: String,
    scenes: Vec<Scene>,
    cursor: Option<String>,
}

impl Page {
    fn checked(
        value: Value,
        request: &tenor::MemberActivityInput,
        actor: &str,
        session: SessionRef,
    ) -> Result<Self, XrpcError> {
        if value
            .get("entries")
            .and_then(Value::as_array)
            .is_none_or(|rows| rows.len() > 12)
        {
            return Err(upstream());
        }
        let page: tenor::MemberActivityOutput = turns::response_body(value)?;
        if page.actor != actor
            || page.world != request.world
            || !page.extra.is_empty()
            || page
                .cursor
                .as_deref()
                .is_some_and(|next| !valid_cursor(next) || Some(next) == request.cursor.as_deref())
            || !page
                .entries
                .is_sorted_by(|left, right| left.generation < right.generation)
        {
            return Err(upstream());
        }
        let scope = DirectoryScope::new(&session, actor, &page.world);
        let mut scenes = Vec::with_capacity(page.entries.len());
        let mut seen = BTreeSet::new();
        for row in page.entries {
            if !row.extra.is_empty()
                || row.label.as_deref().is_some_and(|label| !valid_directory_label(label))
                || row.your_turn != row.due_at.is_some()
                || row
                    .due_at
                    .as_deref()
                    .is_some_and(|due| due.len() > 64 || validate_datetime(due, ValidateFlags::empty()).is_err())
            {
                return Err(upstream());
            }
            let (space, generation) =
                members_scene::validated_space(&page.world, &row.scene, &row.space, &row.generation)?;
            // A new post should not invalidate the choice. A changed label or a
            // recreated scene must never redirect a previously displayed link.
            let fingerprint = Sha256::new_with_prefix(b"motet/member-activity/v1\0")
                .chain_update(request.cursor.as_deref().unwrap_or_default())
                .chain_update([0])
                .chain_update(row.generation)
                .chain_update(row.label.as_deref().unwrap_or_default())
                .finalize();
            let entry = browser::Entry {
                choice: scope.choice(&fingerprint.into(), &row.scene),
                code: scope.display_code(&row.scene),
                label: row.label,
                your_turn: row.your_turn,
                due_at: row.due_at,
                unread: false,
                extra: row.extra,
            };
            if !seen.insert(row.scene) {
                return Err(upstream());
            }
            scenes.push(Scene {
                choice: ActivityChoice {
                    session,
                    space,
                    generation,
                },
                latest: row.latest.as_ref().map(place).transpose()?,
                entry,
            });
        }
        Ok(Self {
            actor: page.actor,
            world: page.world,
            scenes,
            cursor: page.cursor,
        })
    }

    fn choice(self, token: &str) -> Result<ActivityChoice, XrpcError> {
        self.scenes
            .into_iter()
            .find(|row| row.entry.choice == token)
            .map(|row| row.choice)
            .ok_or(XrpcError::NotFound)
    }

    async fn marks(&self, pool: &PgPool, store: &SessionStore) -> Result<Vec<Option<Place>>, XrpcError> {
        let keys: Vec<_> = self
            .scenes
            .iter()
            .map(|row| {
                store.progress_id(
                    &self.actor,
                    &row.choice.space.to_string(),
                    row.choice.generation.as_u64(),
                )
            })
            .collect();
        activity_marks(pool, store, &keys).await
    }

    fn list(&self, current: Self, marks: Vec<Option<Place>>) -> Result<browser::MemberActivityOutput, XrpcError> {
        // Marks are positional. Never pair them with a replacement or shifted row.
        // The next cursor is freshly sealed and posts and turns can change independently.
        if !self
            .scenes
            .iter()
            .map(|row| &row.entry.choice)
            .eq(current.scenes.iter().map(|row| &row.entry.choice))
        {
            return Err(XrpcError::NotFound);
        }
        let entries = current
            .scenes
            .into_iter()
            .zip(marks)
            .map(|(row, mark)| browser::Entry {
                unread: row.latest > mark,
                ..row.entry
            })
            .collect();
        Ok(browser::MemberActivityOutput {
            actor: current.actor,
            world: current.world,
            entries: Some(entries),
            cursor: current.cursor,
            pending: None,
            extra: serde_json::Map::new(),
        })
    }
}

fn place(raw: &admission::Place) -> Result<Place, XrpcError> {
    let epoch = u32::try_from(raw.epoch).map_err(|_| upstream())?;
    let seq = u64::try_from(raw.seq).map_err(|_| upstream())?;
    if !raw.extra.is_empty() || seq > MAX_PLAY_SEQUENCE {
        return Err(upstream());
    }
    Ok(Place { epoch, seq })
}
