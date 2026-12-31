//! Encrypt the live index separately from prose. Listing opens one page of
//! cards; removing a membership needs only the members' index, never GM notes.

use std::collections::{BTreeMap, BTreeSet};

use atproto_record::tid::Tid;
use motet_lexicons::at_motet_pilot_campaigndefs::{Attendance, Content, Entry};
use motet_lexicons::at_motet_pilot_play_campaign::{CampaignInput, CampaignOutput};
use motet_rules::Did;
use serde::{Deserialize, Serialize};

use super::{Duties, Required};
use crate::authorization::Actor;
use crate::member_overview;
use crate::shard::Txn;
use crate::spaces::{self, SpaceError};
use crate::store::keys;

const MAX_ENTRIES: usize = 128;
const MAX_ANSWERS: usize = 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ledger {
    // Deletion must never allow a new entry to reuse the old address.
    last: Option<String>,
    entries: BTreeMap<String, Pin>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    revision: String,
    // Absent on all other kinds, including entries saved before announcements existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    announcement_pinned: Option<bool>,
    links: Vec<String>,
    answers: BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Card {
    author: String,
    content: Content,
}

impl Card {
    async fn read(txn: &Txn<'_>, key: &[u8], pin: &Pin) -> Result<Self, SpaceError> {
        let raw = txn.get(key).await?.ok_or(SpaceError::Conflict)?;
        let item: Self = spaces::decode(&txn.open_application(key, &raw)?)?;
        if item.content.links != pin.links || item.content.pinned != pin.announcement_pinned {
            return Err(SpaceError::Conflict);
        }
        Ok(item)
    }

    fn required(&self, actor: &Actor, action: &str) -> Result<Required, SpaceError> {
        match (self.content.kind.as_str(), action) {
            ("session", "rsvp") => Ok(Required::Member),
            (_, "rsvp") => Err(SpaceError::Conflict),
            ("session" | "announcement", _) => Ok(Required::Scenes),
            ("journal", _) if self.author == actor.member.as_str() => Ok(Required::Member),
            // An editor can remove a journal, not write as its author.
            ("journal", "save") => Err(SpaceError::NotAuthorized),
            _ => Ok(Required::Lore),
        }
    }
}

pub(super) fn put(txn: &mut Txn<'_>, key: Vec<u8>, value: &impl Serialize) -> Result<(), SpaceError> {
    let sealed = txn.seal_application(&key, &spaces::encode(value)?)?;
    txn.put(key, sealed.into());
    Ok(())
}

fn advance(last: &mut Option<String>) -> Result<String, SpaceError> {
    let next = match last {
        None => Tid::new(),
        Some(value) => {
            let tid = Tid::decode(value).map_err(|_| SpaceError::Conflict)?;
            if tid.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
                return Err(SpaceError::Conflict);
            }
            Tid::next_after(&tid)
        }
    }
    .encode();
    *last = Some(next.clone());
    Ok(next)
}

impl Ledger {
    pub(super) async fn load(txn: &Txn<'_>, world: &Did, audience: &str) -> Result<Self, SpaceError> {
        let key = keys::campaign(world, audience);
        let Some(raw) = txn.get(&key).await? else {
            return Ok(Self::default());
        };
        spaces::decode(&txn.open_application(&key, &raw)?)
    }

    pub(super) fn save(&self, txn: &mut Txn<'_>, world: &Did, audience: &str) -> Result<(), SpaceError> {
        if self.entries.values().map(|pin| pin.answers.len()).sum::<usize>() > MAX_ANSWERS {
            return Err(SpaceError::Conflict);
        }
        put(txn, keys::campaign(world, audience), self)
    }

    // Only authors can unlink their journals. A cycle made entirely of journals
    // could therefore prevent deletion forever after the authors leave. The
    // owner can break mixed cycles by editing the non-journal entry instead.
    async fn check_journal_links(
        &self,
        txn: &Txn<'_>,
        world: &Did,
        id: &str,
        links: &[String],
    ) -> Result<(), SpaceError> {
        let mut pending: Vec<_> = links.iter().collect();
        let mut visited = BTreeSet::new();
        while let Some(next) = pending.pop() {
            if next == id {
                return Err(SpaceError::Conflict);
            }
            if !visited.insert(next) {
                continue;
            }
            let pin = self.entries.get(next).ok_or(SpaceError::Conflict)?;
            if pin.links.is_empty() {
                continue;
            }
            let key = keys::campaign_item(world, "members", next);
            if Card::read(txn, &key, pin).await?.content.kind == "journal" {
                pending.extend(&pin.links);
            }
        }
        Ok(())
    }

    pub(super) async fn edit(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        request: &mut CampaignInput,
        duties: &Duties,
    ) -> Result<Required, SpaceError> {
        // A journal link must not prevent a Scenes delegate from removing an announcement.
        if request.content.as_ref().is_some_and(|content| {
            content
                .links
                .iter()
                .any(|id| self.entries.get(id).is_none_or(|pin| pin.announcement_pinned.is_some()))
        }) {
            return Err(SpaceError::Conflict);
        }
        if request.action == "create" {
            let content = request.content.take().ok_or(SpaceError::Conflict)?;
            let card = Card {
                author: actor.member.to_string(),
                content,
            };
            let required = card.required(actor, "create")?;
            duties.require(required)?;
            if self.entries.len() >= MAX_ENTRIES {
                return Err(SpaceError::Conflict);
            }
            let id = advance(&mut self.last)?;
            let key = keys::campaign_item(&actor.world, &request.audience, &id);
            if txn.get(&key).await?.is_some() {
                return Err(SpaceError::Conflict);
            }
            put(txn, key, &card)?;
            let pin = Pin {
                revision: id.clone(),
                announcement_pinned: card.content.pinned,
                links: card.content.links,
                answers: BTreeMap::new(),
            };
            self.entries.insert(id, pin);
            return Ok(required);
        }
        let id = request.id.as_ref().ok_or(SpaceError::Conflict)?;
        let key = keys::campaign_item(&actor.world, &request.audience, id);
        let pin = self.entries.get(id).ok_or(SpaceError::Conflict)?;
        let mut card = Card::read(txn, &key, pin).await?;
        let required = card.required(actor, &request.action)?;
        duties.require(required)?;
        if request.revision.as_ref() != Some(&pin.revision) {
            return Err(SpaceError::Conflict);
        }
        if let Some(content) = &request.content
            && card.content.kind == "journal"
            && content.links != pin.links
        {
            self.check_journal_links(txn, &actor.world, id, &content.links).await?;
        }
        let pin = self.entries.get_mut(id).ok_or(SpaceError::Conflict)?;
        match request.action.as_str() {
            "save" => {
                let content = request.content.take().ok_or(SpaceError::Conflict)?;
                if content.kind != card.content.kind {
                    return Err(SpaceError::Conflict);
                }
                if content.starts_at != card.content.starts_at {
                    pin.answers.clear();
                }
                card.content = content;
                put(txn, key, &card)?;
                pin.announcement_pinned = card.content.pinned;
                pin.links = card.content.links;
                pin.revision = advance(&mut self.last)?;
            }
            "delete" => {
                if self.entries.values().any(|other| other.links.contains(id)) {
                    return Err(SpaceError::Conflict);
                }
                self.entries.remove(id);
                txn.delete(key);
            }
            "rsvp" => {
                let answer = request.answer.take().ok_or(SpaceError::Conflict)?;
                if answer == "clear" {
                    pin.answers.remove(actor.member.as_str()).ok_or(SpaceError::Conflict)?;
                } else {
                    pin.answers.insert(actor.member.to_string(), answer);
                    if pin.answers.len() > 101 {
                        return Err(SpaceError::Conflict);
                    }
                }
                pin.revision = advance(&mut self.last)?;
            }
            _ => return Err(SpaceError::Conflict),
        }
        Ok(required)
    }

    pub(super) async fn page(
        self,
        txn: &Txn<'_>,
        world: &Did,
        request: &CampaignInput,
    ) -> Result<(Vec<Entry>, Option<String>), SpaceError> {
        let rows = self.entries.into_iter();
        if request.action == "pinned" {
            // Revisions increase across this whole ledger. Sort the bounded
            // index, not a page of entries, before opening any prose.
            let mut pinned: Vec<_> = rows.filter(|(_, pin)| pin.announcement_pinned == Some(true)).collect();
            pinned.sort_unstable_by(|(_, a), (_, b)| b.revision.cmp(&a.revision));
            let newest = pinned.into_iter().take(CampaignOutput::PINNED_LIMIT);
            return Self::read_page(txn, world, request, newest).await;
        }
        let next = rows.skip_while(|(id, _)| request.cursor.as_ref().is_some_and(|c| id <= c));
        Self::read_page(txn, world, request, next).await
    }

    async fn read_page(
        txn: &Txn<'_>,
        world: &Did,
        request: &CampaignInput,
        mut rows: impl Iterator<Item = (String, Pin)> + Send,
    ) -> Result<(Vec<Entry>, Option<String>), SpaceError> {
        let mut entries = Vec::with_capacity(rows.size_hint().1.unwrap_or(0).min(CampaignOutput::PAGE_SIZE));
        let mut readers = BTreeMap::new();
        for (id, pin) in rows.by_ref().take(CampaignOutput::PAGE_SIZE) {
            let key = keys::campaign_item(world, &request.audience, &id);
            let card = Card::read(txn, &key, &pin).await?;
            let mut attendance = Vec::with_capacity(pin.answers.len());
            for (member, answer) in pin.answers {
                // Roster access can change without rewriting memberships.
                if request.members_only {
                    let visible = if let Some(known) = readers.get(&member) {
                        *known
                    } else {
                        let allowed = member_overview::reader_roles(txn, world, &member).await?.is_some();
                        readers.insert(member.clone(), allowed);
                        allowed
                    };
                    if !visible {
                        continue;
                    }
                }
                attendance.push(Attendance {
                    member,
                    answer,
                    extra: serde_json::Map::new(),
                });
            }
            let entry = Entry {
                id,
                revision: pin.revision,
                author: card.author,
                content: card.content,
                attendance,
                extra: serde_json::Map::new(),
            };
            if !entry.valid(&request.audience, world.as_str()) {
                return Err(SpaceError::Conflict);
            }
            entries.push(entry);
        }
        let cursor = rows.next().and_then(|_| entries.last().map(|entry| entry.id.clone()));
        Ok((entries, cursor))
    }

    fn withdraw(&mut self, member: &str) -> Result<bool, SpaceError> {
        let mut changed = false;
        for pin in self.entries.values_mut() {
            if pin.answers.remove(member).is_some() {
                pin.revision = advance(&mut self.last)?;
                changed = true;
            }
        }
        Ok(changed)
    }
}

/// Even an identical rejoin must not restore a previous RSVP.
pub(crate) async fn membership_changed(txn: &mut Txn<'_>, world: &Did, member: &str) -> Result<(), SpaceError> {
    let mut ledger = Ledger::load(txn, world, "members").await?;
    if ledger.withdraw(member)? {
        ledger.save(txn, world, "members")?;
    }
    Ok(())
}

/// A role can be retired and recreated without a membership write.
pub(crate) async fn reconcile(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    let mut ledger = Ledger::load(txn, world, "members").await?;
    let mut checked = BTreeSet::new();
    let mut removed = Vec::new();
    for member in ledger.entries.values().flat_map(|pin| pin.answers.keys()) {
        if checked.insert(member) && spaces::access::roles_txn(txn, world, member).await?.is_empty() {
            removed.push(member.clone());
        }
    }
    if removed.is_empty() {
        return Ok(());
    }
    for member in removed {
        ledger.withdraw(&member)?;
    }
    ledger.save(txn, world, "members")
}
