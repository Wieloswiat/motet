//! Both ends of the World RPC reject unknown fields rather than publish
//! prose under a visibility rule they do not understand.

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{
    validate_cid, validate_datetime, validate_did, validate_record_key, validate_tid,
};

use crate::Record;
use crate::application::text;
use crate::at_motet_pilot_loredefs::{Content, Fact};
use crate::at_motet_pilot_page::Page;
use crate::at_motet_pilot_play_editlore::EditLoreInput;
use crate::at_motet_pilot_play_memberlore::{Entry, MemberLoreInput, MemberLoreOutput, Summary};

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
            && valid_heading(&self.title, self.parent.as_deref(), &self.links)
            && valid_prose(&self.body, &self.info)
    }
}

fn valid_heading(title: &str, parent: Option<&str>, links: &[String]) -> bool {
    text(title, 360, false)
        && parent.is_none_or(|parent| validate_tid(parent).is_ok())
        && links.len() <= 16
        && links
            .iter()
            .enumerate()
            .all(|(i, link)| validate_tid(link).is_ok() && !links.iter().take(i).any(|prior| prior == link))
}

fn valid_prose(body: &str, info: &[Fact]) -> bool {
    body.len() <= 16384
        && body.chars().all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
        && info.len() <= 8
        && info
            .iter()
            .all(|fact| fact.extra.is_empty() && text(&fact.label, 120, false) && text(&fact.value, 360, false))
}

impl MemberLoreInput {
    /// Bind history reads and edits to the live revision. Neither an ordinary
    /// read nor a deletion can opt a version into history.
    #[must_use]
    pub fn valid(&self) -> bool {
        let action = self.action.as_str();
        let search = matches!(action, "list" | "get");
        let existing = matches!(action, "save" | "delete" | "history" | "restore");
        let edit = matches!(action, "create" | "save" | "restore");
        (search || existing || action == "create")
            && self.extra.is_empty()
            && validate_did(&self.world).is_ok()
            && self
                .q
                .as_ref()
                .is_none_or(|q| search && q.len() <= 240 && !q.chars().any(char::is_control))
            && self.op.is_none() == (search || action == "history")
            && self
                .op
                .as_ref()
                .is_none_or(|op| op.len() <= 128 && validate_record_key(op).is_ok())
            && self.page.is_some() == (existing || action == "get")
            && self.page.as_ref().is_none_or(|page| validate_tid(page).is_ok())
            && self.revision.is_some() == existing
            && self.revision.as_ref().is_none_or(|rev| validate_tid(rev).is_ok())
            && self
                .before
                .as_ref()
                .is_none_or(|id| action == "history" && validate_tid(id).is_ok())
            && self.source.is_some() == (action == "restore")
            && self.source.as_ref().is_none_or(|id| validate_tid(id).is_ok())
            && self.keep_version.is_none_or(|keep| edit && keep)
            && self.content.is_some() == edit
            && self.content.as_ref().is_none_or(Content::valid)
    }
}

impl Summary {
    /// Bound the complete members-only tree, including body search.
    pub const MAX_PAGES: usize = 128;

    /// Check the full index in page key order. All links stay in this tree;
    /// only parent relationships have to be acyclic.
    #[must_use]
    pub fn valid_tree(pages: &[Self]) -> bool {
        if pages.len() > Self::MAX_PAGES || !pages.is_sorted_by(|a, b| a.page < b.page) {
            return false;
        }
        pages.iter().all(|page| {
            page.extra.is_empty()
                && validate_tid(&page.page).is_ok()
                && validate_tid(&page.revision).is_ok()
                && page.revision >= page.page
                && validate_datetime(&page.updated_at, ValidateFlags::empty()).is_ok()
                && valid_heading(&page.title, page.parent.as_deref(), &page.links)
                && page
                    .links
                    .iter()
                    .all(|id| id != &page.page && pages.binary_search_by(|p| p.page.cmp(id)).is_ok())
                && page.has_root(pages)
        })
    }

    fn has_root(&self, pages: &[Self]) -> bool {
        let mut next = self.parent.as_ref();
        for _ in 0..pages.len() {
            let Some(id) = next else { return true };
            let Ok(i) = pages.binary_search_by(|p| p.page.cmp(id)) else {
                return false;
            };
            next = pages.get(i).and_then(|p| p.parent.as_ref());
        }
        false
    }
}

impl Entry {
    /// Never attach a different page or a previous revision to this index.
    #[must_use]
    pub fn matches_summary(&self, summary: &Summary) -> bool {
        self.extra.is_empty()
            && self.keep_version != Some(false)
            && self.page == summary.page
            && self.revision == summary.revision
            && self.updated_at == summary.updated_at
            && self.title == summary.title
            && self.parent == summary.parent
            && self.links == summary.links
            && self.matches == summary.matches
            && self.stub == summary.stub
            && self.stub == self.body.trim().is_empty()
            && valid_prose(&self.body, &self.info)
    }

    /// Check a retained version against the live page. Parent and related
    /// pages can disappear; recheck the complete tree before restoring.
    #[must_use]
    pub fn historical_version_of(&self, current: &Self) -> bool {
        self.keep_version == Some(true)
            && self.page == current.page
            && self.page <= self.revision
            && self.revision < current.revision
            && validate_tid(&self.revision).is_ok()
            && validate_datetime(&self.updated_at, ValidateFlags::empty()).is_ok()
            && self.matches
            && self.extra.is_empty()
            && self.stub == self.body.trim().is_empty()
            && valid_heading(&self.title, self.parent.as_deref(), &self.links)
            && valid_prose(&self.body, &self.info)
    }

    /// Restores may not change the reviewed version's content.
    #[must_use]
    pub fn has_content(&self, content: &Content) -> bool {
        self.title == content.title
            && self.parent == content.parent
            && self.links == content.links
            && self.body == content.body
            && self.info == content.info
    }
}

impl MemberLoreOutput {
    /// Check the reply against the validated request before releasing private data.
    #[must_use]
    pub fn matches(&self, request: &MemberLoreInput, actor: &str) -> bool {
        if self.actor != actor
            || self.world != request.world
            || !self.extra.is_empty()
            || self.archived == Some(false)
            || (self.can_edit && self.archived.is_some())
            || (request.op.is_some() && !self.can_edit)
            || self.more.is_some() != (request.action == "history")
            || (self.previous.is_some() && self.more.is_none())
            || !Summary::valid_tree(&self.pages)
            || (request.q.as_ref().is_none_or(|q| q.trim().is_empty()) && self.pages.iter().any(|page| !page.matches))
        {
            return false;
        }
        match (request.action.as_str(), &self.current) {
            ("list", None) => true,
            ("delete", None) => self.pages.iter().all(|p| Some(&p.page) != request.page.as_ref()),
            ("history", Some(entry)) => {
                Some(&entry.page) == request.page.as_ref()
                    && Some(&entry.revision) == request.revision.as_ref()
                    && self.pages.iter().any(|p| entry.matches_summary(p))
                    && self.previous.as_ref().map_or_else(
                        || self.more == Some(false) && request.before.is_none(),
                        |prior| {
                            prior.historical_version_of(entry)
                                && request
                                    .before
                                    .as_ref()
                                    .is_none_or(|id| &prior.revision < id && id < &entry.revision)
                        },
                    )
            }
            ("get" | "create" | "save" | "restore", Some(entry)) => {
                request.page.as_ref().is_none_or(|id| id == &entry.page)
                    && request.revision.as_ref().is_none_or(|old| old < &entry.revision)
                    && (request.op.is_none() || entry.keep_version == request.keep_version)
                    && request
                        .content
                        .as_ref()
                        .is_none_or(|content| entry.has_content(content))
                    && self.pages.iter().any(|p| entry.matches_summary(p))
            }
            _ => false,
        }
    }
}
