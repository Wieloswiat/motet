//! Optional controls for one open scene. Neither an assignment nor a roll
//! request changes the World's cast, posting permissions or turn order.

mod post;
mod state;

use std::sync::Arc;

use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_characterreview::Entry;
use motet_lexicons::at_motet_pilot_play_scenetools::{NSID, SceneToolsInput, SceneToolsOutput};
use motet_lexicons::at_motet_pilot_scenetooldefs::{Card, Grant};
use motet_rules::{Did, SceneId};
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;

pub(crate) use post::{check_post, verify_npc};
use state::{Scope, State};
pub(crate) use state::{consume_prompt, member_changed, role_changed, scene_changed, scene_moved, scenes_duty_changed};

use crate::authorization::{Actor, require_active_world};
use crate::character_review::{self, PublicCard};
use crate::gm_roles::{self, Duty};
use crate::membership::Roster;
use crate::pds::Pds;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::{member_characters, turns, world};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 8192,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    members_play: bool,
    pds: Arc<Pds>,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        let pds = Arc::clone(&pds);
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            let invalid = || XrpcError::InvalidRequest("invalid scene tools request".into());
            // Decode directly so duplicate fields are errors. Comparing the
            // result also rejects explicit nulls where omission was intended.
            let request: SceneToolsInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
            if !input.params.is_empty()
                || !request.valid(actor.member.as_str())
                || serde_json::to_value(&request).map_err(|_| invalid())?
                    != serde_json::from_slice::<Value>(&input.body).map_err(|_| invalid())?
            {
                return Err(invalid());
            }
            if request.members_only && !members_play {
                return Err(error(SpaceError::NotAuthorized));
            }
            let task = UseTools {
                actor,
                request,
                before_read: None,
            };
            let result = task.execute(&shard, &pds).await?;
            Ok(crate::api::no_store(result.ok_or_else(|| error(SpaceError::Conflict))?))
        }
    })
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(cause: SpaceError) -> XrpcError {
    match cause {
        SpaceError::NotAuthorized | SpaceError::NotFound | SpaceError::Deleted => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "scene tools not available".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "Check the latest scene before trying again.".into(),
        },
        _ => XrpcError::Internal,
    }
}

struct UseTools {
    actor: Actor,
    request: SceneToolsInput,
    before_read: Option<BeforeRead>,
}

struct BeforeRead {
    revision: String,
    cards: Vec<Lookup>,
}

struct Lookup {
    pin: PublicCard,
    grant: Option<String>,
    result: CardResult,
}

enum CardResult {
    Current(String),
    Withdrawn,
    Unavailable,
}

impl Lookup {
    async fn fetch(&mut self, pds: &Pds) {
        self.result = match self.pin.current_name(pds).await {
            Ok(Some(name)) => CardResult::Current(name),
            Ok(None) => CardResult::Withdrawn,
            Err(_) => CardResult::Unavailable,
        };
    }
}

impl BeforeRead {
    fn current(&self, revision: &str, cards: &[Lookup]) -> bool {
        self.revision == revision
            && self.cards.len() == cards.len()
            && self
                .cards
                .iter()
                .zip(cards)
                .all(|(old, new)| old.pin == new.pin && old.grant == new.grant)
    }

    fn withdrawn(&self, grant: &Grant) -> bool {
        self.cards
            .iter()
            .any(|card| card.grant.as_ref() == Some(&grant.grant) && matches!(card.result, CardResult::Withdrawn))
    }
}

enum Interrupt {
    ReadBack(Box<UseTools>, BeforeRead),
    Refused(SpaceError),
}

impl From<SpaceError> for Interrupt {
    fn from(value: SpaceError) -> Self {
        Self::Refused(value)
    }
}

impl UseTools {
    // Unlike a cast change, a controls request can succeed even when a
    // particular card is unavailable. Recheck all authority on the writer.
    async fn execute(self, shard: &Handle, pds: &Pds) -> Result<Option<SceneToolsOutput>, XrpcError> {
        let mut task = self;
        loop {
            match shard.run(task).await.map_err(|_| XrpcError::Internal)? {
                Ok(done) => return Ok(done),
                Err(Interrupt::Refused(cause)) => return Err(error(cause)),
                Err(Interrupt::ReadBack(mut pending, mut read)) => {
                    for batch in read.cards.chunks_mut(4) {
                        futures::future::join_all(batch.iter_mut().map(|card| card.fetch(pds))).await;
                    }
                    pending.before_read = Some(read);
                    task = *pending;
                }
            }
        }
    }
}

struct Scene {
    space: Option<SpaceUri>,
    cast: Vec<Did>,
    scope: Scope,
}

impl Scene {
    async fn open(
        txn: &Txn<'_>,
        world: &Did,
        scene: &SceneId,
        members_only: bool,
        actor: &Did,
    ) -> Result<Self, SpaceError> {
        let info = require_active_world(txn, world).await?;
        world::require_writable(txn, world).await?;
        let (space, generation, roster) = if members_only {
            if Tid::decode(scene.as_str()).is_err() || !world::members_only_scenes(txn, world).await? {
                return Err(SpaceError::NotAuthorized);
            }
            let space: SpaceUri = format!("at:space/{world}/{}/{scene}", spaces::MEMBERS_SCENE).parse()?;
            let current = spaces::info_txn(txn, &space).await?;
            if current.space != space
                || current.deleted
                || current.allowed_clients.is_some()
                || Tid::decode(&current.generation).is_err()
            {
                return Err(SpaceError::NotAuthorized);
            }
            (
                Some(space),
                Some(current.generation),
                Roster::checked(txn, info, true).await?,
            )
        } else {
            (None, None, Roster::public(txn, info).await?)
        };
        roster.authorize(txn, NSID).await?;
        let owner = roster.owner();
        if !turns::scene_member(txn, world, space.as_ref(), actor).await?
            || (owner != actor && !turns::scene_member(txn, world, space.as_ref(), owner).await?)
        {
            return Err(SpaceError::NotAuthorized);
        }
        let (cid, cast) = turns::open_cast(txn, world, scene, space.as_ref()).await?;
        if cast.len() > 100 {
            return Err(SpaceError::Conflict);
        }
        let scope = Scope::current(txn, world, owner.clone(), cid, generation).await?;
        Ok(Self { space, cast, scope })
    }

    async fn players(&self, txn: &Txn<'_>, world: &Did, scene: &SceneId) -> Result<Vec<String>, SpaceError> {
        let rules = txn.world(world).ok_or(SpaceError::Conflict)?;
        let mut players = Vec::with_capacity(self.cast.len());
        for member in &self.cast {
            if rules.check_cast(scene, member).is_ok()
                && turns::scene_member(txn, world, self.space.as_ref(), member).await?
            {
                players.push(member.to_string());
            }
        }
        Ok(players)
    }
}

struct Controls {
    state: State,
    players: Vec<String>,
    can_ask: bool,
    can_assign: bool,
    choices: Vec<Entry>,
}

impl UseTools {
    async fn controls(&self, txn: &Txn<'_>, scene: &SceneId) -> Result<Controls, SpaceError> {
        let Self { actor, request, .. } = self;
        let world = &actor.world;
        let opened = Scene::open(txn, world, scene, request.members_only, &actor.member).await?;
        let players = opened.players(txn, world, scene).await?;
        let can_ask = gm_roles::can_rpc(txn, actor, Duty::Scenes, NSID).await?;
        let is_cast = players.contains(&request.actor);
        if !can_ask && !is_cast {
            return Err(SpaceError::NotAuthorized);
        }
        let approved = character_review::owner_cards(txn, world, &opened.scope.owner).await?;
        let can_assign = can_ask && actor.member == opened.scope.owner && approved.is_some();
        match request.action.as_str() {
            "status" => {}
            "decline" | "check" if is_cast => {}
            "ask" | "cancel" if can_ask => {}
            "assign" | "revoke" if can_assign => {}
            _ => return Err(SpaceError::NotAuthorized),
        }
        let (mut choices, approvals): (Vec<Entry>, _) = approved
            .unwrap_or_default()
            .into_iter()
            .map(|(entry, stamp)| {
                let id = entry.id.clone();
                (entry, (id, stamp))
            })
            .unzip();
        let state = State::current(txn, world, scene, opened.scope, &players, approvals).await?;
        if !can_assign {
            choices.retain(|entry| {
                state
                    .grants
                    .iter()
                    .any(|grant| grant.controller == request.actor && grant.card == entry.id)
            });
        }
        Ok(Controls {
            state,
            players,
            can_ask,
            can_assign,
            choices,
        })
    }
}

async fn public_card(txn: &Txn<'_>, world: &Did, entry: &Entry) -> Result<PublicCard, SpaceError> {
    let cid = entry.cid.as_deref().ok_or(SpaceError::Conflict)?;
    PublicCard::listed(txn, world, &entry.author, &entry.id, cid).await
}

async fn public_lookups(
    txn: &Txn<'_>,
    world: &Did,
    choices: &[Entry],
    grants: &[Grant],
) -> Result<Vec<Lookup>, SpaceError> {
    let mut lookups = Vec::with_capacity(choices.len());
    for entry in choices {
        let loan = grants.iter().find(|grant| grant.card == entry.id);
        lookups.push(Lookup {
            pin: public_card(txn, world, entry).await?,
            grant: loan.map(|g| g.grant.clone()),
            result: CardResult::Unavailable,
        });
    }
    Ok(lookups)
}

async fn member_name(txn: &Txn<'_>, world: &Did, entry: &Entry) -> Result<String, SpaceError> {
    let card = member_characters::read(txn, &keys::member_character_name(world, &entry.id))
        .await?
        .ok_or(SpaceError::Conflict)?;
    if entry.author != card.author || entry.id != card.id || entry.revision.as_ref() != Some(&card.revision) {
        return Err(SpaceError::Conflict);
    }
    Ok(card.name)
}

async fn checked_cards(
    txn: &Txn<'_>,
    world: &Did,
    members_only: bool,
    choices: Vec<Entry>,
    reads: Vec<Lookup>,
) -> Result<Vec<Card>, SpaceError> {
    let mut cards = Vec::with_capacity(choices.len());
    let mut reads = reads.into_iter();
    for entry in choices {
        let name = if members_only {
            member_name(txn, world, &entry).await?
        } else if let CardResult::Current(name) = reads.next().ok_or(SpaceError::Conflict)?.result {
            name
        } else {
            continue;
        };
        cards.push(Card {
            card: entry.id,
            author: entry.author,
            cid: entry.cid,
            revision: entry.revision,
            name,
            extra: serde_json::Map::new(),
        });
    }
    Ok(cards)
}

fn matches_card(card: &Card, grant: &Grant) -> bool {
    card.card == grant.card
        && card.author == grant.author
        && card.cid == grant.cid
        && card.revision == grant.revision
        && card.name == grant.name
}

impl Op for UseTools {
    type Output = Option<SceneToolsOutput>;
    type Error = Interrupt;

    async fn run(mut self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let before_read = self.before_read.take();
        let Self { actor, request, .. } = &self;
        actor.consume(txn).await?;
        let scene = SceneId::new(&request.scene);
        let Controls {
            mut state,
            players,
            can_ask,
            can_assign,
            choices,
        } = self.controls(txn, &scene).await?;
        let lookups = if request.members_only {
            Vec::new()
        } else {
            public_lookups(txn, &actor.world, &choices, &state.grants).await?
        };
        if !lookups.is_empty() && before_read.is_none() {
            let read = BeforeRead {
                revision: state.revision,
                cards: lookups,
            };
            return Err(Interrupt::ReadBack(Box::new(self), read));
        }
        let world = &actor.world;
        let previous = state.grants.len();
        let reads = if let Some(read) = before_read {
            // A concurrent approval can change the entire picker. Retire only
            // the exact loans checked, even if the form must now be rejected.
            state.grants.retain(|g| !read.withdrawn(g));
            if !read.current(&state.revision, &lookups) {
                if previous == state.grants.len() {
                    return Err(SpaceError::Conflict.into());
                }
                state.save_next(txn, world, &scene).await?;
                actor.check_fresh(txn).await?;
                return Ok(None);
            }
            read.cards
        } else {
            Vec::new()
        };
        let cards = checked_cards(txn, world, request.members_only, choices, reads).await?;
        let visible = |g: &Grant| can_assign || g.controller == request.actor;
        state.grants.retain(|g| {
            !visible(g)
                || cards
                    .iter()
                    .find(|card| card.card == g.card)
                    .map_or(!request.members_only, |card| matches_card(card, g))
        });
        if previous != state.grants.len() {
            state.revision.clear();
        }
        let accepted = state.apply(txn, actor, &scene, request, &cards).await?;
        actor.check_fresh(txn).await?;
        if !accepted {
            return Ok(None);
        }
        // Never reveal an unverified grant. A transient failure hides the
        // loan from this reply without cancelling it in persistent state.
        state
            .grants
            .retain(|g| visible(g) && cards.iter().any(|card| matches_card(card, g)));
        let reply = SceneToolsOutput {
            actor: actor.member.to_string(),
            world: world.to_string(),
            scene: scene.to_string(),
            members_only: request.members_only,
            scene_cid: state.scope.cid,
            revision: state.revision,
            can_assign,
            can_ask,
            players: can_ask.then_some(players),
            cards: can_assign.then_some(cards),
            grants: state.grants,
            prompts: state
                .prompts
                .into_iter()
                .map(|asked| asked.item)
                .filter(|p| can_ask || p.target == request.actor)
                .collect(),
            extra: serde_json::Map::new(),
        };
        // Commit observed revocations even when the requested check fails.
        Ok(reply.matches(request).then_some(reply))
    }
}
