//! A directory request is not permission to read every sheet.

use atproto_lexicon::validation::syntax::{validate_did, validate_record_key, validate_tid};

use crate::at_motet_pilot_character::Sheet;
use crate::at_motet_pilot_play_membercharacters::{Entry, MemberCharactersInput, Portrait};
use crate::valid_member_name;

fn details(summary: Option<&str>, sheet: Option<&Sheet>) -> bool {
    summary.is_none_or(|value| value.len() <= 8192)
        && sheet.is_none_or(|sheet| {
            sheet.extra.is_empty()
                && sheet.valid_custom()
                && sheet.age.as_ref().is_none_or(|v| v.len() <= 64)
                && sheet.traits.as_ref().is_none_or(|v| v.len() <= 640)
                && [&sheet.affiliation, &sheet.epithet, &sheet.homeland]
                    .into_iter()
                    .flatten()
                    .all(|v| v.len() <= 320)
                && [&sheet.appearance, &sheet.motive, &sheet.relationships]
                    .into_iter()
                    .flatten()
                    .all(|v| v.len() <= 4096)
        })
}

impl Portrait {
    /// Maximum decoded JPEG size, before and after the tenor removes metadata.
    pub const MAX_BYTES: usize = 96_000;
    /// Maximum width and height in pixels.
    pub const MAX_EDGE: u32 = 512;

    // Services still have to decode the base64 and check the image itself.
    fn valid(&self) -> bool {
        self.extra.is_empty()
            && (1..=Self::MAX_BYTES.div_ceil(3) * 4).contains(&self.jpeg.len())
            && !self.alt.trim().is_empty()
            && self.alt.len() <= 480
    }
}

impl MemberCharactersInput {
    /// Keep room for the original sheet plus one padded base64 portrait and description.
    pub const MAX_BODY: usize = (256 + 128) * 1024;

    /// Both services reject unrelated parameters and unrecognized sheet data.
    /// Only the tenor can check which template and revision apply.
    #[must_use]
    pub fn valid(&self) -> bool {
        let action = self.action.as_str();
        let save = matches!(action, "create" | "update");
        let existing = matches!(action, "update" | "delete");
        self.extra.is_empty()
            && validate_did(&self.world).is_ok()
            && (save || matches!(action, "list" | "get" | "delete"))
            && self.op.is_some() == (save || existing)
            && self.op.as_deref().is_none_or(|op| validate_record_key(op).is_ok())
            && self.id.is_some() == (existing || action == "get")
            && self.revision.is_some() == existing
            && (action == "list" || self.cursor.is_none())
            && [&self.id, &self.revision, &self.cursor]
                .into_iter()
                .flatten()
                .all(|id| validate_tid(id).is_ok())
            && self.name.is_some() == save
            && self.name.as_deref().is_none_or(valid_member_name)
            && (save || (self.summary.is_none() && self.sheet.is_none()))
            && self.portrait.as_ref().is_none_or(|portrait| save && portrait.valid())
            && self
                .remove_portrait
                .is_none_or(|remove| remove && action == "update" && self.portrait.is_none())
            && details(self.summary.as_deref(), self.sheet.as_ref())
    }
}

impl Entry {
    /// Reject a malformed or extended card before passing it on to another member.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.extra.is_empty()
            && validate_did(&self.author).is_ok()
            && validate_tid(&self.id).is_ok()
            && validate_tid(&self.revision).is_ok()
            && valid_member_name(&self.name)
            && self.portrait.as_ref().is_none_or(Portrait::valid)
            && details(self.summary.as_deref(), self.sheet.as_ref())
    }
}
