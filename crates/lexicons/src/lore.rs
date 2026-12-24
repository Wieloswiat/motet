//! Both ends of the World RPC reject unknown fields rather than publish
//! prose under a visibility rule they do not understand.

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{
    validate_cid, validate_datetime, validate_did, validate_record_key, validate_tid,
};

use crate::Record;
use crate::application::text;
use crate::at_motet_pilot_loredefs::Content;
use crate::at_motet_pilot_page::Page;
use crate::at_motet_pilot_play_editlore::EditLoreInput;

impl EditLoreInput {
    /// A mutation needs an operation key. Only an edit of an existing page
    /// can carry its address and must name the exact version it replaces.
    #[must_use]
    pub fn valid(&self) -> bool {
        let action = self.action.as_str();
        let existing = matches!(action, "save" | "delete");
        matches!(action, "status" | "create" | "save" | "delete")
            && self.extra.is_empty()
            && validate_did(&self.world).is_ok()
            && self.op.is_none() == (action == "status")
            && self
                .op
                .as_ref()
                .is_none_or(|op| op.len() <= 128 && validate_record_key(op).is_ok())
            && self.page.is_some() == existing
            && self.page.as_ref().is_none_or(|page| validate_tid(page).is_ok())
            && self.swap_record.is_some() == existing
            && self.swap_record.as_ref().is_none_or(|cid| validate_cid(cid).is_ok())
            && self.content.is_some() == matches!(action, "create" | "save")
            && self.content.as_ref().is_none_or(Content::valid)
    }
}

impl Page {
    /// World writes and public reads share a bound on the live tree, not its history.
    pub const MAX_PAGES: usize = 256;

    /// Check the published shape, including its type tag and audience.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.extra.len() == 1
            && self.extra.get("$type").is_some_and(|tag| tag == Self::NSID)
            && validate_tid(&self.revision).is_ok()
            && validate_datetime(&self.updated_at, ValidateFlags::empty()).is_ok()
            && self.content.valid()
    }
}

impl Content {
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && text(&self.title, 360, false)
            && self.body.len() <= 16384
            && self
                .body
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
            && self.parent.as_ref().is_none_or(|parent| validate_tid(parent).is_ok())
            && self.info.len() <= 8
            && self
                .info
                .iter()
                .all(|fact| fact.extra.is_empty() && text(&fact.label, 120, false) && text(&fact.value, 360, false))
            && self.links.len() <= 16
            && self
                .links
                .iter()
                .enumerate()
                .all(|(i, link)| validate_tid(link).is_ok() && !self.links.iter().take(i).any(|prior| prior == link))
    }
}
