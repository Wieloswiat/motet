//! One player's live activity on this tenor. Page over Worlds and ordered
//! scenes, not matches: even an empty page must have bounded cost.

use std::sync::Arc;

use atproto_lexicon::validation::syntax::validate_record_key;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::at_motet_pilot_play_listactivity::{Item, ListActivityInput, ListActivityOutput, NSID};
use motet_rules::{Did, SceneId};
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};

use crate::api::{State, no_store, service_actor};
use crate::authorization::{ServiceToken, require_active_world};
use crate::membership::Roster;
use crate::shard::{Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::{applications, member_worlds, turns, world};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 2048,
};

const WORLDS: usize = 4;
const SCENES: usize = 4;
const MAX_CURSOR: usize = 1024;

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid activity request".into())
}

pub(crate) async fn handle<R: Send + Sync>(
    state: Arc<State<R>>,
    caller: Caller,
    input: Input,
) -> Result<Response, XrpcError> {
    let token = service_actor(caller, &state.hosting)?;
    let body: ListActivityInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if !input.params.is_empty() || !body.extra.is_empty() {
        return Err(invalid());
    }
    let cursor = match body.cursor {
        Some(text) if (1..=MAX_CURSOR).contains(&text.len()) => {
            Some(URL_SAFE_NO_PAD.decode(text).map_err(|_| invalid())?)
        }
        // The only valid request without a cursor is an empty object, not an explicit null.
        None if !input.body.windows(4).any(|s| s == b"null") => None,
        _ => return Err(invalid()),
    };
    let result = state
        .shard
        .run(List { token, cursor })
        .await
        .map_err(|_| XrpcError::Internal)??;
    Ok(no_store(result))
}

struct List {
    token: ServiceToken,
    cursor: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct Position {
    world: Did,
    // None finishes the World. Otherwise resume its turns after this key,
    // without repeating the player's application or invitation.
    scene: Option<String>,
}

impl Op for List {
    type Output = ListActivityOutput;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let actor = &self.token.issuer;
        let (after, mut scene) = if let Some(bytes) = self.cursor {
            let raw = txn.open_activity_cursor(actor, &bytes).map_err(|_| invalid())?;
            let position: Position = serde_json::from_slice(&raw).map_err(|_| invalid())?;
            (Some(position.world), position.scene)
        } else {
            (None, None)
        };
        member_worlds::consume_player(txn, &self.token).await?;

        // Release the borrow before the writer reconciles any skipped turns.
        let following: Vec<_> = txn.world_ids(after.as_ref(), WORLDS + 1).cloned().collect();
        let resume = after.filter(|_| scene.is_some());
        let mut worlds = resume.into_iter().chain(following).peekable();
        let mut page = Page {
            items: Vec::new(),
            remaining: SCENES,
        };
        let mut cursor = None;
        for count in 1..=WORLDS {
            let Some(world) = worlds.next() else { break };
            let next = page
                .visit(txn, actor, &world, scene.take().as_deref())
                .await
                .map_err(|_| XrpcError::Internal)?;
            let full = count == WORLDS || page.remaining == 0;
            if next.is_some() || (full && worlds.peek().is_some()) {
                let raw = serde_json::to_vec(&Position { world, scene: next }).map_err(|_| XrpcError::Internal)?;
                let sealed = txn.seal_activity_cursor(actor, &raw).map_err(|_| XrpcError::Internal)?;
                let text = URL_SAFE_NO_PAD.encode(sealed);
                if text.len() > MAX_CURSOR {
                    return Err(XrpcError::Internal);
                }
                cursor = Some(text);
                break;
            }
        }
        Ok(ListActivityOutput {
            actor: actor.to_string(),
            items: page.items,
            cursor,
            extra: serde_json::Map::new(),
        })
    }
}

struct Page {
    items: Vec<Item>,
    remaining: usize,
}

async fn public_world(txn: &Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    let info = require_active_world(txn, world).await?;
    Roster::public(txn, info).await?;
    Ok(())
}

impl Page {
    async fn visit(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Did,
        world: &Did,
        after: Option<&str>,
    ) -> Result<Option<String>, SpaceError> {
        if world::archived(txn, world).await? {
            return Ok(None);
        }
        match public_world(txn, world).await {
            Ok(()) => {}
            Err(SpaceError::NotAuthorized | SpaceError::NotFound | SpaceError::Deleted) => return Ok(None),
            Err(error) => return Err(error),
        }
        let start = self.items.len();
        let member = !spaces::access::roles_txn(txn, world, actor.as_str()).await?.is_empty();
        if after.is_none() {
            if let Some((status, updated)) = applications::own_status(txn, world, actor).await? {
                self.items.push(Item {
                    updated_at: Some(updated),
                    ..item(world, status)
                });
            }
            if !member && member_worlds::invited(txn, world, actor).await? {
                self.items.push(item(world, "invited".into()));
            }
        }
        let next = if member {
            self.turns(txn, actor, world, after).await?
        } else {
            None
        };
        if let Some((first, rest)) = self.items.split_at_mut(start).1.split_first_mut() {
            first.world_name = member_worlds::public_name(txn, world).await?;
            for other in rest {
                other.world_name.clone_from(&first.world_name);
            }
        }
        Ok(next)
    }

    async fn turns(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Did,
        world: &Did,
        after: Option<&str>,
    ) -> Result<Option<String>, SpaceError> {
        let prefix = keys::scene_turn(world, "");
        let start = after.map(|scene| keys::scene_turn(world, scene));
        // Peek one queue ahead so an exact final page needs no continuation.
        // Never load its scene or reconcile it until the next request.
        let rows = txn.scan_after(&prefix, start.as_deref(), self.remaining + 1).await?;
        let more = rows.len() > self.remaining;
        for (key, raw) in rows {
            let key = key
                .strip_prefix(prefix.as_slice())
                .and_then(|bytes| str::from_utf8(bytes).ok())
                .ok_or(SpaceError::Conflict)?;
            validate_record_key(key).map_err(|_| SpaceError::Conflict)?;
            let scene = SceneId::new(key);
            if let Some(turn) = turns::suggestion(txn, world, &scene, actor, &raw).await? {
                self.items.push(Item {
                    scene: Some(scene.to_string()),
                    scene_cid: Some(turn.cid),
                    title: Some(turn.title),
                    due_at: Some(turn.due_at),
                    ..item(world, "turn".into())
                });
            }
            self.remaining -= 1;
            if self.remaining == 0 {
                return Ok(more.then(|| scene.to_string()));
            }
        }
        Ok(None)
    }
}

fn item(world: &Did, kind: String) -> Item {
    Item {
        kind,
        world: world.to_string(),
        world_name: None,
        scene: None,
        scene_cid: None,
        title: None,
        due_at: None,
        updated_at: None,
        extra: serde_json::Map::new(),
    }
}
