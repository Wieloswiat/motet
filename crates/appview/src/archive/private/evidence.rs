//! Replay facts retained independently of the original record bytes.

use motet_lexicons::Record as _;
use motet_lexicons::{at_motet_pilot_admission::Admission, at_motet_pilot_closing::Closing};
use serde::{Deserialize, Serialize};

use super::PrivateArchiveError;
use crate::private_spaces::snapshot::SnapshotRecord;

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum WorldDecision {
    Admission(AdmissionFacts),
    Closing(ClosingFacts),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AdmissionFacts {
    pub(crate) post: Pin,
    pub(crate) author: String,
    pub(crate) scene: String,
    pub(crate) place: Place,
    authority_rev: u64,
    pub(crate) replaces: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClosingFacts {
    pub(crate) admission: Pin,
    pub(crate) post: Pin,
    pub(crate) scene: String,
    pub(crate) place: Place,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Pin {
    pub(crate) uri: String,
    pub(crate) cid: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Place {
    pub(crate) epoch: u64,
    pub(crate) seq: u64,
}

impl WorldDecision {
    // Decode only the named facts, never preserve unknown record properties in
    // durable evidence. The verifier already checked the complete lexicon.
    pub(super) fn from_record(record: &SnapshotRecord) -> Result<Option<Self>, PrivateArchiveError> {
        let invalid = |_| PrivateArchiveError::Envelope;
        match record.collection.as_str() {
            Admission::NSID => atproto_dasl::from_slice(&record.value)
                .map(|facts| Some(Self::Admission(facts)))
                .map_err(invalid),
            Closing::NSID => atproto_dasl::from_slice(&record.value)
                .map(|facts| Some(Self::Closing(facts)))
                .map_err(invalid),
            _ => Ok(None),
        }
    }
}
