//! Public and members-only reviews never use interchangeable identifiers.

use atproto_lexicon::validation::syntax::{validate_cid, validate_did, validate_record_key, validate_tid};

use crate::at_motet_pilot_play_characterreview::CharacterReviewInput;

impl CharacterReviewInput {
    /// Reject ambiguous targets before forwarding. Only the tenor can check
    /// which World, reviewer grants and versions are current.
    #[must_use]
    pub fn valid(&self, actor: &str) -> bool {
        let write = self.action != "list";
        if !self.extra.is_empty()
            || validate_did(&self.world).is_err()
            || self.op.is_some() != write
            || self.op.as_deref().is_some_and(|op| validate_record_key(op).is_err())
            || self.version.is_some() != write
            || self.version.as_deref().is_some_and(|v| validate_tid(v).is_err())
        {
            return false;
        }
        match self.action.as_str() {
            "list" | "enable" | "disable" => {
                return self.author.is_none() && self.id.is_none() && self.cid.is_none() && self.revision.is_none();
            }
            "request" | "withdraw" if self.author.as_deref() == Some(actor) => {}
            "approve" | "decline" | "retire" | "reinstate" => {}
            _ => return false,
        }
        self.author
            .as_ref()
            .is_some_and(|did| did != &self.world && validate_did(did).is_ok())
            && self.id.as_deref().is_some_and(|id| validate_tid(id).is_ok())
            && match (self.members_only, &self.cid, &self.revision) {
                (true, None, Some(revision)) => validate_tid(revision).is_ok(),
                (false, Some(cid), None) => validate_cid(cid).is_ok(),
                _ => false,
            }
    }
}
