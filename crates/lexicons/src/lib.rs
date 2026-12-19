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

pub use generated::*;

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
