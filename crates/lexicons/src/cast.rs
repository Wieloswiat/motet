//! A role identifies a character, never a posting grant.

use std::collections::BTreeSet;

use atproto_lexicon::validation::syntax::{validate_did, validate_tid};
use serde::{Deserialize, Deserializer, de::Error as _};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::{
    Record as _,
    at_motet_pilot_character::Character,
    at_motet_pilot_worlddefs::{MemberRole, MemberSelection},
};

/// The player's DID in a public character reference. Handles can change owners.
#[must_use]
pub fn character_owner(uri: &str) -> Option<&str> {
    let (author, path) = uri.strip_prefix("at://")?.split_once('/')?;
    let (collection, key) = path.split_once('/')?;
    (collection == Character::NSID && validate_did(author).is_ok() && validate_tid(key).is_ok()).then_some(author)
}

/// Only omission preserves an existing cast. Reject null, duplicates and ambiguous references.
pub fn character_choices<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Vec<String>>, D::Error> {
    let choices = Vec::<String>::deserialize(input)?;
    let mut seen = BTreeSet::new();
    if choices.len() > 100
        || !choices
            .iter()
            .all(|uri| character_owner(uri).is_some() && seen.insert(uri))
    {
        return Err(D::Error::custom("choose at most 100 distinct public characters"));
    }
    Ok(Some(choices))
}

/// A player without a public assignment may narrate or choose any card of their own.
#[must_use]
pub fn valid_post_character(author: &str, register: &str, character: Option<&str>, assignments: &[String]) -> bool {
    match register {
        "out-of-character" => character.is_none(),
        "in-character" => {
            if character.is_some_and(|uri| character_owner(uri) != Some(author)) {
                return false;
            }
            let mut roles = assignments
                .iter()
                .filter(|uri| character_owner(uri) == Some(author))
                .peekable();
            roles.peek().is_none() || roles.any(|uri| Some(uri.as_str()) == character)
        }
        // Registers are open-ended. Preserve existing non-turn posts on scenes
        // without assignments, but never let a new register claim a role.
        _ => assignments.is_empty() && character.is_none(),
    }
}

/// A scene keeps the same name as the selected members-only card.
#[must_use]
pub fn valid_member_name(name: &str) -> bool {
    name.len() <= 640
        && !name.trim().is_empty()
        && !name.chars().any(char::is_control)
        && name.graphemes(true).count() <= 64
}

/// Bind each card to a single revision. Never trust a client-supplied name.
#[must_use]
pub fn valid_member_selections(choices: &[MemberSelection]) -> bool {
    let mut ids = BTreeSet::new();
    choices.len() <= 100
        && choices.iter().all(|choice| {
            choice.extra.is_empty()
                && validate_tid(&choice.id).is_ok()
                && validate_tid(&choice.revision).is_ok()
                && ids.insert(&choice.id)
        })
}

/// A role must name exactly one character of a player in this scene.
#[must_use]
pub fn valid_member_roles(roles: &[MemberRole], cast: &[String]) -> bool {
    let mut ids = BTreeSet::new();
    roles.len() <= 100
        && roles.iter().all(|role| {
            role.extra.is_empty()
                && validate_tid(&role.id).is_ok()
                && ids.insert(&role.id)
                && validate_did(&role.author).is_ok()
                && cast.contains(&role.author)
                && valid_member_name(&role.name)
        })
}

/// In a members-only scene only the assigned IDs are meaningful, even for a narrator.
#[must_use]
pub fn valid_member_character(author: &str, register: &str, character: Option<&str>, roles: &[MemberRole]) -> bool {
    match register {
        "out-of-character" => character.is_none(),
        "in-character" => {
            let mut assigned = roles.iter().filter(|role| role.author == author);
            match character {
                Some(id) => assigned.any(|role| role.id == id),
                None => assigned.next().is_none(),
            }
        }
        _ => false,
    }
}
