//! Wire types for Motet's records, generated from `lexicons/`.
//!
//! These are the shapes on the wire and nothing more: adapters convert them
//! into `motet-rules` values at the edge, after validating them against the
//! schemas in [`SCHEMAS`] (generated) (lengths, formats, known values) with
//! `atproto-lexicon`. Every generated object keeps fields it doesn't know in
//! `extra` and writes them back. Open unions also keep unknown `$type` variants,
//! so data from newer clients passes through untouched.

#[rustfmt::skip] // generated: lexgen-check compares it byte for byte
mod generated;

mod application;
mod campaign;
mod cast;
mod character_listings;
mod character_review;
mod lore;
mod member_characters;
mod scene_tools;
mod world;

pub use cast::{
    character_choices, character_owner, scene_placement, valid_member_character, valid_member_history,
    valid_member_name, valid_member_roles, valid_member_selections, valid_post_character,
};
pub use generated::*;

use world::valid_application_fields;

use std::sync::LazyLock;

use atproto_lexicon::validation::BaseCatalog;
use serde::{Deserialize, Serialize};

/// The exact offline schema catalog shared by record writers and ingesters.
pub fn catalog() -> Result<&'static BaseCatalog, &'static str> {
    static CATALOG: LazyLock<Result<BaseCatalog, String>> = LazyLock::new(|| {
        let mut catalog = BaseCatalog::new();
        for (_, schema) in SCHEMAS {
            catalog.add_schema_json(schema).map_err(|error| error.to_string())?;
        }
        Ok(catalog)
    });
    CATALOG.as_ref().map_err(String::as_str)
}

/// A scene directory label is shared with all members. Accept only its
/// canonical form so the choice a reader sees binds the exact signed text.
#[must_use]
pub fn valid_directory_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 320
        && label.trim() == label
        && label.chars().count() <= 80
        && !label.chars().any(char::is_control)
}

fn simple_dice(count: i64, sides: i64, modifier: i64) -> bool {
    (1..=20).contains(&count) && (2..=1000).contains(&sides) && (-1000..=1000).contains(&modifier)
}

impl at_motet_pilot_dicedefs::Request {
    /// Reject extensions rather than rolling with rules the player didn't request.
    #[must_use]
    pub fn is_simple(&self) -> bool {
        self.extra.is_empty() && simple_dice(self.count, self.sides, self.modifier)
    }
}

impl at_motet_pilot_dicedefs::Result {
    /// A valid total alone cannot stand in for all the requested dice.
    #[must_use]
    pub fn is_simple(&self) -> bool {
        self.extra.is_empty()
            && simple_dice(self.count, self.sides, self.modifier)
            && usize::try_from(self.count) == Ok(self.faces.len())
            && self.faces.iter().all(|face| (1..=self.sides).contains(face))
            && self.faces.iter().sum::<i64>() + self.modifier == self.total
    }

    /// Check the World's result against the request in the exact admitted post.
    #[must_use]
    pub fn matches_request(&self, request: &at_motet_pilot_dicedefs::Request) -> bool {
        request.is_simple()
            && self.is_simple()
            && self.count == request.count
            && self.sides == request.sides
            && self.modifier == request.modifier
    }
}

/// A record type: its collection NSID and record-key kind.
pub trait Record {
    const NSID: &'static str;
    const KEY: &'static str;
}

/// A reference to a blob in the author's repo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    #[serde(rename = "$type")]
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: CidLink,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    pub size: u64,
}

/// A CID in DAG-JSON form: `{"$link": "bafy…"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CidLink {
    #[serde(rename = "$link")]
    pub link: String,
}

/// Bytes in DAG-JSON form: `{"$bytes": "<base64>"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bytes {
    #[serde(rename = "$bytes")]
    pub bytes: String,
}
