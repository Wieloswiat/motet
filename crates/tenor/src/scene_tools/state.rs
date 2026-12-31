//! One bounded, encrypted row per scene. Authority changes rotate a marker
//! instead of scanning the history of every scene in the World.

use std::collections::BTreeMap;

use atproto_record::tid::Tid;
use motet_lexicons::at_motet_pilot_play_scenetools::SceneToolsInput;
use motet_lexicons::at_motet_pilot_scenetooldefs::{Card, Grant, Prompt};
use motet_rules::{Did, SceneId};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::authorization::Actor;
use crate::keys::KeyError;
use crate::shard::{Txn, TxnError};
use crate::spaces::{self, SpaceError};
use crate::store::keys;

type Stamp = [u8; 16];

// Reserved names cannot be member DIDs.
const ROLES: &str = "roles";
const ROSTER: &str = "roster";

fn rotate(txn: &mut Txn<'_>, world: &Did, name: &str) -> Result<(), SpaceError> {
    let mut stamp = Stamp::default();
    getrandom::fill(&mut stamp).map_err(|_| TxnError::Key(KeyError::Random))?;
    txn.put(
        keys::scene_tools_member(world, name),
        bytes::Bytes::copy_from_slice(&stamp),
    );
    Ok(())
}

async fn stamp(txn: &Txn<'_>, world: &Did, name: &str) -> Result<Stamp, SpaceError> {
    let Some(value) = txn.get(&keys::scene_tools_member(world, name)).await? else {
        return Ok(Stamp::default());
    };
    value.as_ref().try_into().map_err(|_| SpaceError::Conflict)
}

pub(crate) fn role_changed(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    rotate(txn, world, ROLES)
}

pub(crate) fn member_changed(txn: &mut Txn<'_>, world: &Did, member: &str) -> Result<(), SpaceError> {
    // Invalidate open forms as well as requests from or to this member.
    rotate(txn, world, ROSTER)?;
    rotate(txn, world, member)
}

fn asker_key(member: &str) -> String {
    format!("asker/{member}")
}

// A delegate can also be a player. Revoking the right to ask for rolls
// must not cancel their borrowed character or requests addressed to them.
pub(crate) fn scenes_duty_changed(txn: &mut Txn<'_>, world: &Did, member: &str) -> Result<(), SpaceError> {
    rotate(txn, world, ROSTER)?;
    rotate(txn, world, &asker_key(member))
}

pub(crate) async fn scene_changed(txn: &mut Txn<'_>, world: &Did, scene: &str) -> Result<(), SpaceError> {
    let key = keys::scene_tools(world, scene);
    if txn.get(&key).await?.is_some() {
        txn.delete(key);
    }
    Ok(())
}

/// Only a public move that keeps the cast and roles can carry loans and
/// requests forward. Keep all authority stamps; a move cannot renew access.
pub(crate) async fn scene_moved(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: &str,
    previous: atproto_dasl::Cid,
    cid: &str,
) -> Result<(), SpaceError> {
    let scene = SceneId::new(scene);
    if let Some(mut state) = State::read(txn, world, &scene).await? {
        if state.scope.generation.is_some() || state.scope.cid != previous.to_string() {
            return Err(SpaceError::Conflict);
        }
        cid.clone_into(&mut state.scope.cid);
        // Moving back can restore the old scene CID, but not an old form.
        state.save_next(txn, world, &scene).await?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Scope {
    pub cid: String,
    generation: Option<String>,
    pub owner: Did,
    owner_stamp: Stamp,
    roles: Stamp,
}

impl Scope {
    pub(super) async fn current(
        txn: &Txn<'_>,
        world: &Did,
        owner: Did,
        cid: String,
        generation: Option<String>,
    ) -> Result<Self, SpaceError> {
        Ok(Self {
            cid,
            generation,
            owner_stamp: stamp(txn, world, owner.as_str()).await?,
            owner,
            roles: stamp(txn, world, ROLES).await?,
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Asked {
    asker: String,
    stamp: Stamp,
    #[serde(default)]
    duty: Stamp,
    pub item: Prompt,
}

impl Asked {
    async fn current(&self, txn: &Txn<'_>, world: &Did) -> Result<bool, SpaceError> {
        Ok(self.stamp == stamp(txn, world, &self.asker).await?
            && self.duty == stamp(txn, world, &asker_key(&self.asker)).await?)
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct State {
    pub scope: Scope,
    pub revision: String,
    roster: Stamp,
    players: BTreeMap<String, Stamp>,
    approvals: BTreeMap<String, String>,
    pub grants: Vec<Grant>,
    pub prompts: Vec<Asked>,
}

impl State {
    pub(super) async fn read(txn: &Txn<'_>, world: &Did, scene: &SceneId) -> Result<Option<Self>, SpaceError> {
        let key = keys::scene_tools(world, scene.as_str());
        let Some(value) = txn.get(&key).await? else {
            return Ok(None);
        };
        spaces::decode(&txn.open_application(&key, &value)?).map(Some)
    }

    pub(super) async fn save_next(
        &mut self,
        txn: &mut Txn<'_>,
        world: &Did,
        scene: &SceneId,
    ) -> Result<(), SpaceError> {
        self.revision = next(txn, world).await?;
        self.save(txn, world, scene)
    }

    fn save(&self, txn: &mut Txn<'_>, world: &Did, scene: &SceneId) -> Result<(), SpaceError> {
        let key = keys::scene_tools(world, scene.as_str());
        let sealed = txn.seal_application(&key, &spaces::encode(self)?)?;
        txn.put(key, sealed.into());
        Ok(())
    }

    pub(super) async fn current(
        txn: &Txn<'_>,
        world: &Did,
        scene: &SceneId,
        scope: Scope,
        eligible: &[String],
        approvals: BTreeMap<String, String>,
    ) -> Result<Self, SpaceError> {
        let roster = stamp(txn, world, ROSTER).await?;
        let mut players = BTreeMap::new();
        for player in eligible {
            players.insert(player.clone(), stamp(txn, world, player).await?);
        }
        let mut current = Self {
            scope,
            revision: String::new(),
            roster,
            players,
            approvals,
            grants: Vec::new(),
            prompts: Vec::new(),
        };
        let Some(old) = Self::read(txn, world, scene)
            .await?
            .filter(|old| old.scope == current.scope)
        else {
            return Ok(current);
        };
        let unchanged = |player: &str| {
            current
                .players
                .get(player)
                .is_some_and(|s| old.players.get(player) == Some(s))
        };
        let same = roster == old.roster && current.players == old.players && current.approvals == old.approvals;
        if same {
            return Ok(old);
        }
        current.grants = old
            .grants
            .into_iter()
            .filter(|grant| {
                unchanged(&grant.controller)
                    && current
                        .approvals
                        .get(&grant.card)
                        .is_some_and(|s| old.approvals.get(&grant.card) == Some(s))
            })
            .collect();
        for asked in old.prompts {
            if unchanged(&asked.item.target) && asked.current(txn, world).await? {
                current.prompts.push(asked);
            }
        }
        Ok(current)
    }

    pub(super) async fn has_player(&self, txn: &Txn<'_>, world: &Did, player: &str) -> Result<bool, SpaceError> {
        Ok(self.players.get(player) == Some(&stamp(txn, world, player).await?))
    }

    pub(super) fn approved(&self, id: &str, version: &str) -> bool {
        self.approvals.get(id).is_some_and(|stamp| stamp == version)
    }

    pub(super) async fn asked(
        &self,
        txn: &Txn<'_>,
        world: &Did,
        author: &Did,
        prompt: &str,
    ) -> Result<Option<&Prompt>, SpaceError> {
        for asked in &self.prompts {
            if asked.item.target == author.as_str() && asked.item.prompt == prompt && asked.current(txn, world).await? {
                return Ok(Some(&asked.item));
            }
        }
        Ok(None)
    }

    /// Return false to commit a reconciliation but reject the stale form.
    /// A retry never restores an old prompt, even after a rejoin.
    pub(super) async fn apply(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        scene: &SceneId,
        input: &SceneToolsInput,
        cards: &[Card],
    ) -> Result<bool, SpaceError> {
        let world = &actor.world;
        let refreshed = self.revision.is_empty();
        if refreshed {
            self.save_next(txn, world, scene).await?;
        }
        let Some(op) = &input.op else { return Ok(true) };
        let key = keys::scene_tools_operation(world, &actor.member, op);
        let digest: [u8; 32] = Sha256::digest(spaces::encode(input)?).into();
        if let Some(raw) = txn.get(&key).await? {
            return Ok(txn.open_application(&key, &raw)? == digest);
        }
        if refreshed
            || input.scene_cid.as_ref() != Some(&self.scope.cid)
            || input.revision.as_ref() != Some(&self.revision)
        {
            return Ok(false);
        }
        self.change(txn, actor, input, cards).await?;
        if input.action != "decline" {
            actor
                .audit(
                    txn,
                    &format!("{}.{}", super::NSID, input.action),
                    &format!("at://{world}"),
                )
                .await?;
        }
        let sealed = txn.seal_application(&key, &digest)?;
        txn.put(key, sealed.into());
        self.save(txn, world, scene)?;
        Ok(true)
    }

    async fn change(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        input: &SceneToolsInput,
        cards: &[Card],
    ) -> Result<(), SpaceError> {
        let target = input.target.as_deref().unwrap_or(&input.actor);
        if !self.players.contains_key(target) {
            return Err(SpaceError::Conflict);
        }
        self.revision = next(txn, &actor.world).await?;
        match input.action.as_str() {
            "assign" => {
                let card = cards
                    .iter()
                    .find(|c| Some(&c.card) == input.card.as_ref())
                    .ok_or(SpaceError::Conflict)?;
                self.grants
                    .retain(|grant| grant.controller != target && grant.card != card.card);
                self.grants.push(Grant {
                    controller: target.into(),
                    grant: next(txn, &actor.world).await?,
                    author: card.author.clone(),
                    card: card.card.clone(),
                    name: card.name.clone(),
                    cid: card.cid.clone(),
                    revision: card.revision.clone(),
                    extra: serde_json::Map::new(),
                });
            }
            "revoke" => {
                let index = self
                    .grants
                    .iter()
                    .position(|grant| grant.controller == target)
                    .ok_or(SpaceError::Conflict)?;
                self.grants.remove(index);
            }
            "ask" => {
                self.prompts.retain(|p| p.item.target != target);
                self.prompts.push(Asked {
                    asker: input.actor.clone(),
                    stamp: stamp(txn, &actor.world, &input.actor).await?,
                    duty: stamp(txn, &actor.world, &asker_key(&input.actor)).await?,
                    item: Prompt {
                        target: target.into(),
                        prompt: next(txn, &actor.world).await?,
                        roll: input.roll.clone().ok_or(SpaceError::Conflict)?,
                        extra: serde_json::Map::new(),
                    },
                });
            }
            "cancel" | "decline" => self.remove_prompt(target, input.prompt.as_deref())?,
            _ => return Err(SpaceError::Conflict),
        }
        Ok(())
    }

    fn remove_prompt(&mut self, target: &str, id: Option<&str>) -> Result<(), SpaceError> {
        let index = self
            .prompts
            .iter()
            .position(|p| p.item.target == target && id.is_none_or(|id| id == p.item.prompt))
            .ok_or(SpaceError::Conflict)?;
        self.prompts.remove(index);
        Ok(())
    }
}

// Never restart the sequence on scene replacement, clock rollback or reopen.
async fn next(txn: &mut Txn<'_>, world: &Did) -> Result<String, SpaceError> {
    let key = keys::scene_tools_member(world, "last");
    let tid = match txn.get(&key).await? {
        None => Tid::new(),
        Some(raw) => {
            let raw = txn.open_application(&key, &raw)?;
            let last = Tid::decode(std::str::from_utf8(&raw).map_err(|_| SpaceError::Conflict)?)
                .map_err(|_| SpaceError::Conflict)?;
            if last.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
                return Err(SpaceError::Conflict);
            }
            Tid::next_after(&last)
        }
    }
    .encode();
    let sealed = txn.seal_application(&key, tid.as_bytes())?;
    txn.put(key, sealed.into());
    Ok(tid)
}

/// Publication calls this only for the first successful placement, never
/// for a refusal, edit or replay. A mismatch aborts the roll too.
pub(crate) async fn consume_prompt(
    txn: &mut Txn<'_>,
    world: &Did,
    scene: &SceneId,
    author: &Did,
    prompt: &str,
) -> Result<(), SpaceError> {
    let mut state = State::read(txn, world, scene).await?.ok_or(SpaceError::Conflict)?;
    state.remove_prompt(author.as_str(), Some(prompt))?;
    state.save_next(txn, world, scene).await
}
