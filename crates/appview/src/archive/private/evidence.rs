//! Replay facts retained independently of the original record bytes.

use motet_lexicons::Record as _;
use motet_lexicons::{at_motet_pilot_admission::Admission, at_motet_pilot_closing::Closing};
use serde::{Deserialize, Serialize};

use super::PrivateArchiveError;
use crate::private_spaces::snapshot::SnapshotRecord;

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum WorldDecision {
    Admission(AdmissionFacts),
    Closing(ClosingFacts),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AdmissionFacts {
    post: Pin,
    author: String,
    scene: String,
    place: Place,
    authority_rev: u64,
    replaces: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClosingFacts {
    admission: Pin,
    post: Pin,
    scene: String,
    place: Place,
}

#[derive(Serialize, Deserialize)]
struct Pin {
    uri: String,
    cid: String,
}

#[derive(Serialize, Deserialize)]
struct Place {
    epoch: u64,
    seq: u64,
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
