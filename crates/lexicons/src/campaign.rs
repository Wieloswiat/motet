//! Only the World can resolve links and permissions. Both endpoints check
//! the audience, kind and fields before sending or releasing protected data.

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{validate_datetime, validate_did, validate_record_key, validate_tid};

use crate::application::text;
use crate::at_motet_pilot_campaigndefs::{Content, Entry};
use crate::at_motet_pilot_play_campaign::{CampaignInput, CampaignOutput};

impl CampaignInput {
    /// Call after typed decoding. An explicit null must not become an omitted
    /// field, particularly when comparing a retry with a completed operation.
    #[must_use]
    pub fn has_null(bytes: &[u8]) -> bool {
        if !bytes.windows(4).any(|s| s == b"null") {
            return false;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return true;
        };
        std::iter::once(&value).chain(value.get("content")).any(|object| {
            object
                .as_object()
                .is_some_and(|fields| fields.values().any(serde_json::Value::is_null))
        })
    }

    /// A mutation names an operation. Changes to an existing entry pin its
    /// revision, including attendance changes to a scheduled session.
    #[must_use]
    pub fn valid(&self) -> bool {
        let action = self.action.as_str();
        let existing = matches!(action, "save" | "delete" | "rsvp");
        let read = matches!(action, "list" | "pinned");
        (existing || read || action == "create")
            && self.extra.is_empty()
            && validate_did(&self.world).is_ok()
            && matches!(self.audience.as_str(), "members" | "gm")
            && (action != "pinned" || self.audience == "members")
            && self
                .cursor
                .as_ref()
                .is_none_or(|id| action == "list" && validate_tid(id).is_ok())
            && self.op.is_none() == read
            && self
                .op
                .as_ref()
                .is_none_or(|op| op.len() <= 128 && validate_record_key(op).is_ok())
            && self.id.is_some() == existing
            && self.id.as_ref().is_none_or(|id| validate_tid(id).is_ok())
            && self.revision.is_some() == existing
            && self.revision.as_ref().is_none_or(|id| validate_tid(id).is_ok())
            && self.content.is_some() == matches!(action, "create" | "save")
            && self
                .content
                .as_ref()
                .is_none_or(|item| item.valid(&self.audience, self.id.as_deref()))
            && self.answer.is_some() == (action == "rsvp")
            && self
                .answer
                .as_deref()
                .is_none_or(|answer| self.audience == "members" && matches!(answer, "yes" | "no" | "maybe" | "clear"))
    }
}

impl Content {
    fn valid(&self, audience: &str, id: Option<&str>) -> bool {
        let kind = self.kind.as_str();
        let allowed = match audience {
            "gm" => kind == "note",
            "members" => matches!(
                kind,
                "chapter" | "event" | "location" | "journal" | "relationship" | "session" | "announcement"
            ),
            _ => false,
        };
        allowed
            && self.extra.is_empty()
            && text(&self.title, 240, false)
            && self.body.len() <= 8192
            && self
                .body
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\t' | '\r' | '\n'))
            && self.pinned.is_some() == (kind == "announcement")
            && (kind != "announcement" || (self.links.is_empty() && self.date.is_none()))
            && self.links.len() <= 8
            && self.links.iter().enumerate().all(|(i, link)| {
                Some(link.as_str()) != id && validate_tid(link).is_ok() && !self.links.iter().take(i).any(|p| p == link)
            })
            && (kind != "event" || self.date.is_some())
            && self
                .date
                .as_deref()
                .is_none_or(|date| kind != "session" && calendar_date(date))
            && self.starts_at.is_some() == (kind == "session")
            && self.starts_at.as_ref().is_none_or(|time| {
                time.len() <= 40
                    && time.get(..10).is_some_and(calendar_date)
                    && validate_datetime(time, ValidateFlags::empty()).is_ok()
            })
            && match (&self.from_name, &self.to_name) {
                (Some(a), Some(b)) => kind == "relationship" && a != b && text(a, 120, false) && text(b, 120, false),
                (None, None) => kind != "relationship",
                _ => false,
            }
    }
}

// A story date is a day, not a local midnight to be shifted across zones.
fn calendar_date(value: &str) -> bool {
    let [y1, y2, y3, y4, b'-', m1, m2, b'-', d1, d2] = value.as_bytes() else {
        return false;
    };
    if ![y1, y2, y3, y4, m1, m2, d1, d2].into_iter().all(u8::is_ascii_digit) {
        return false;
    }
    let pair = |a: u8, b: u8| (a - b'0') * 10 + (b - b'0');
    let year = u16::from(pair(*y1, *y2)) * 100 + u16::from(pair(*y3, *y4));
    let days = match pair(*m1, *m2) {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => 29,
        2 => 28,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&pair(*d1, *d2))
}

impl Entry {
    /// Only sessions have attendees. Each player answers once per session.
    #[must_use]
    pub fn valid(&self, audience: &str, world: &str) -> bool {
        self.extra.is_empty()
            && validate_tid(&self.id).is_ok()
            && validate_tid(&self.revision).is_ok()
            && self.revision >= self.id
            && self.author != world
            && validate_did(&self.author).is_ok()
            && self.content.valid(audience, Some(&self.id))
            && (self.content.kind == "session" || self.attendance.is_empty())
            && self.attendance.len() <= 101
            && self.attendance.is_sorted_by(|a, b| a.member < b.member)
            && self.attendance.iter().all(|r| {
                r.extra.is_empty()
                    && r.member != world
                    && validate_did(&r.member).is_ok()
                    && matches!(r.answer.as_str(), "yes" | "no" | "maybe")
            })
    }
}

impl CampaignOutput {
    /// The cursor is the final ID on a full page, never a hidden row or count.
    pub const PAGE_SIZE: usize = 12;

    /// A separate read returns only the most recently updated pins.
    pub const PINNED_LIMIT: usize = 3;

    /// Check a page against the authenticated actor and validated request.
    #[must_use]
    pub fn matches(&self, request: &CampaignInput, actor: &str) -> bool {
        self.extra.is_empty()
            && self.world == request.world
            && self.actor == actor
            && self.members_only == request.members_only
            && self.audience == request.audience
            && (self.audience != "gm" || self.lore)
            && (!self.archived || request.op.is_none())
            && self.valid_page(request)
            && self
                .entries
                .iter()
                .all(|entry| entry.valid(&self.audience, &self.world))
    }

    fn valid_page(&self, request: &CampaignInput) -> bool {
        if request.action == "pinned" {
            return self.cursor.is_none()
                && self.entries.len() <= Self::PINNED_LIMIT
                && self.entries.is_sorted_by(|a, b| a.revision > b.revision)
                && self.entries.iter().enumerate().all(|(i, entry)| {
                    entry.content.pinned == Some(true) && !self.entries.iter().take(i).any(|other| other.id == entry.id)
                });
        }
        self.entries.len() <= Self::PAGE_SIZE
            && self.entries.is_sorted_by(|a, b| a.id < b.id)
            && self
                .entries
                .iter()
                .all(|entry| request.cursor.as_ref().is_none_or(|id| id < &entry.id))
            && self.cursor.as_ref().is_none_or(|id| {
                self.entries.len() == Self::PAGE_SIZE && self.entries.last().is_some_and(|last| &last.id == id)
            })
    }
}
