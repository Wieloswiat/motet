//! One World record per character, even when two players chose the same key.

use atproto_lexicon::validation::syntax::{validate_cid, validate_did, validate_record_key, validate_tid};

use crate::at_motet_pilot_play_managecharacter::ManageCharacterInput;

impl ManageCharacterInput {
    /// A player can list only their own cards. The World checks who may unlist them.
    #[must_use]
    pub fn valid(&self, actor: &str) -> bool {
        self.extra.is_empty()
            && self.author != self.world
            && validate_did(&self.world).is_ok()
            && validate_did(&self.author).is_ok()
            && validate_tid(&self.rkey).is_ok()
            && validate_record_key(&self.op).is_ok()
            && validate_record_key(&self.listing_key()).is_ok()
            && match (self.action.as_str(), &self.swap_record) {
                ("add", None) => self.author == actor,
                ("remove", Some(cid)) => validate_cid(cid).is_ok(),
                _ => false,
            }
    }

    #[must_use]
    pub fn listing_key(&self) -> String {
        format!("{}.{}", self.author, self.rkey)
    }
}
