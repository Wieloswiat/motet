//! The same command crosses two trust boundaries. Neither a card key nor a
//! roll expression identifies the grant or prompt that the player accepted.

use std::collections::{BTreeMap, BTreeSet};

use atproto_lexicon::validation::syntax::{validate_cid, validate_did, validate_record_key, validate_tid};

use crate::at_motet_pilot_play_scenetools::{SceneToolsInput, SceneToolsOutput};
use crate::at_motet_pilot_scenetooldefs::{Card, Grant};
use crate::valid_member_name;

fn player(did: &str, world: &str) -> bool {
    did != world && validate_did(did).is_ok()
}

fn pinned_card(
    members_only: bool,
    author: &str,
    card: &str,
    name: &str,
    cid: Option<&str>,
    revision: Option<&str>,
) -> bool {
    validate_did(author).is_ok()
        && validate_tid(card).is_ok()
        && valid_member_name(name)
        && match (members_only, cid, revision) {
            (true, None, Some(revision)) => validate_tid(revision).is_ok(),
            (false, Some(cid), None) => validate_cid(cid).is_ok(),
            _ => false,
        }
}

impl Card {
    /// A private sheet revision and a public record CID are not interchangeable.
    #[must_use]
    pub fn valid(&self, members_only: bool) -> bool {
        self.extra.is_empty()
            && pinned_card(
                members_only,
                &self.author,
                &self.card,
                &self.name,
                self.cid.as_deref(),
                self.revision.as_deref(),
            )
    }
}

impl Grant {
    /// Check the wire shape only. The World checks the current assignment and
    /// readers still need the exact admission before attributing a post.
    #[must_use]
    pub fn valid(&self, members_only: bool) -> bool {
        self.extra.is_empty()
            && validate_tid(&self.grant).is_ok()
            && validate_did(&self.controller).is_ok()
            && pinned_card(
                members_only,
                &self.author,
                &self.card,
                &self.name,
                self.cid.as_deref(),
                self.revision.as_deref(),
            )
    }
}

impl SceneToolsInput {
    /// Require one action by the authenticated player. Reject explicit nulls
    /// when decoding, before Serde turns them into omitted fields.
    #[must_use]
    pub fn valid(&self, actor: &str) -> bool {
        let write = !matches!(self.action.as_str(), "status" | "check");
        if self.actor != actor
            || !self.extra.is_empty()
            || !player(actor, &self.world)
            || validate_did(&self.world).is_err()
            || validate_record_key(&self.scene).is_err()
            || self.op.is_some() != write
            || self.revision.is_some() != write
            || self.scene_cid.is_some() != write
            || self.scene_cid.as_ref().is_some_and(|cid| validate_cid(cid).is_err())
            || [&self.op, &self.revision, &self.card, &self.grant, &self.prompt]
                .into_iter()
                .flatten()
                .any(|id| validate_tid(id).is_err())
            || self.target.as_ref().is_some_and(|target| !player(target, &self.world))
            || self.roll.as_ref().is_some_and(|roll| !roll.is_simple())
        {
            return false;
        }
        if self.action == "check" {
            return self.card.is_none()
                && self.target.is_none()
                && (self.prompt.is_some() || self.grant.is_some() && self.roll.is_none());
        }
        let action = self.action.as_str();
        matches!(action, "status" | "assign" | "revoke" | "ask" | "cancel" | "decline")
            && self.grant.is_none()
            && self.prompt.is_some() == (action == "decline")
            && self.roll.is_some() == (action == "ask")
            && self.card.is_some() == (action == "assign")
            && self.target.is_some() == matches!(action, "assign" | "revoke" | "ask" | "cancel")
    }
}

impl SceneToolsOutput {
    /// A retry returns today's controls, not the original grant or prompt. A
    /// check, unlike a retry, must still find each requested choice in them.
    #[must_use]
    pub fn matches(&self, request: &SceneToolsInput) -> bool {
        if !self.extra.is_empty()
            || self.actor != request.actor
            || self.world != request.world
            || self.scene != request.scene
            || self.members_only != request.members_only
            || validate_cid(&self.scene_cid).is_err()
            || validate_tid(&self.revision).is_err()
            || self.players.is_some() != (self.can_assign || self.can_ask)
            || self.cards.is_some() != self.can_assign
            || !self.valid_lists()
        {
            return false;
        }
        if request.action != "check" {
            return true;
        }
        request
            .grant
            .as_ref()
            .is_none_or(|id| self.grants.iter().any(|g| g.controller == self.actor && &g.grant == id))
            && request.prompt.as_ref().is_none_or(|id| {
                self.prompts.iter().any(|p| {
                    p.target == self.actor
                        && &p.prompt == id
                        && request.roll.as_ref().is_none_or(|roll| roll == &p.roll)
                })
            })
    }

    fn valid_lists(&self) -> bool {
        let mut players = BTreeSet::new();
        let mut cards = BTreeMap::new();
        if self.players.as_ref().is_some_and(|list| {
            list.len() > 100 || list.iter().any(|did| !player(did, &self.world) || !players.insert(did))
        }) || self.cards.as_ref().is_some_and(|list| {
            list.len() > 100
                || list.iter().any(|card| {
                    card.author != self.actor
                        || !card.valid(self.members_only)
                        || cards.insert(&card.card, card).is_some()
                })
        }) {
            return false;
        }
        // A Scenes delegate can ask other players to roll, not inspect their NPCs.
        let mut controllers = BTreeSet::new();
        let mut grants = BTreeSet::new();
        let mut targets = BTreeSet::new();
        let mut prompts = BTreeSet::new();
        self.grants.len() <= 100
            && self.grants.iter().all(|g| {
                g.valid(self.members_only)
                    && g.author != self.world
                    && controllers.insert(&g.controller)
                    && grants.insert(&g.grant)
                    && (self.players.is_none() || players.contains(&g.controller))
                    && if self.can_assign {
                        // Removing the pin also rejects two controllers for one card.
                        g.author == self.actor
                            && cards.remove(&g.card).is_some_and(|card| {
                                card.cid == g.cid && card.revision == g.revision && card.name == g.name
                            })
                    } else {
                        g.controller == self.actor
                    }
            })
            && self.prompts.len() <= 100
            && self.prompts.iter().all(|p| {
                p.extra.is_empty()
                    && validate_tid(&p.prompt).is_ok()
                    && p.roll.is_simple()
                    && targets.insert(&p.target)
                    && prompts.insert(&p.prompt)
                    && (self.can_ask || p.target == self.actor)
                    && (self.players.is_none() || players.contains(&p.target))
            })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const PLAYER: &str = "did:web:player.test";
    const OTHER: &str = "did:web:other.test";
    const CID: &str = "bafyreie5cvv4h45feadgeuwhbcutmh6t2ceseocckahdoe6uat64zmz454";

    /// Updating another player's prompt must not be possible by adding a
    /// target to a decline or by supplying an operation ID to a check.
    #[test]
    fn personal_choices_never_accept_manager_fields() {
        let mut form: SceneToolsInput = serde_json::from_value(json!({
            "actor":PLAYER,"world":"did:web:world.test","scene":"gate","membersOnly":true,
            "action":"decline","prompt":"3jzfcijpj2z2a","revision":"3jzfcijpj2z2b","sceneCid":CID,"op":"3jzfcijpj2z2c"
        }))
        .unwrap();
        assert!(form.valid(PLAYER));
        assert!(!form.valid(OTHER));
        form.target = Some(OTHER.into());
        assert!(!form.valid(PLAYER));
        form.target = None;
        form.action = "check".into();
        assert!(!form.valid(PLAYER));
        form.op = None;
        form.revision = None;
        form.scene_cid = None;
        assert!(form.valid(PLAYER));
        form.roll = Some(serde_json::from_value(json!({"count":1,"sides":6,"modifier":0})).unwrap());
        assert!(form.valid(PLAYER));
        form.grant = form.prompt.take();
        assert!(!form.valid(PLAYER));
    }

    /// A manager sees other players' requests but cannot use them. Even the
    /// same dice for the same player do not identify a replaced request.
    #[test]
    fn check_binds_the_actor_prompt_and_exact_dice() {
        let roll = json!({"count":1,"sides":6,"modifier":0});
        let form: SceneToolsInput = serde_json::from_value(json!({
            "actor":PLAYER,"world":"did:web:world.test","scene":"gate","membersOnly":true,
            "action":"check","prompt":"3jzfcijpj2z2a","roll":roll
        }))
        .unwrap();
        let mut reply: SceneToolsOutput = serde_json::from_value(json!({
            "actor":PLAYER,"world":form.world,"scene":"gate","membersOnly":true,"revision":"3jzfcijpj2z2b",
            "sceneCid":CID,"canAsk":true,"canAssign":false,"players":[PLAYER,OTHER],"grants":[],
            "prompts":[{"prompt":"3jzfcijpj2z2a","target":PLAYER,"roll":roll}]
        }))
        .unwrap();
        assert!(reply.matches(&form));
        reply.prompts[0].target = OTHER.into();
        assert!(!reply.matches(&form));
        reply.prompts[0].target = PLAYER.into();
        reply.prompts[0].roll.modifier = 1;
        assert!(!reply.matches(&form));
        reply.prompts[0].roll.modifier = 0;
        reply.prompts[0].prompt = "3jzfcijpj2z2c".into();
        assert!(!reply.matches(&form));
    }
}
