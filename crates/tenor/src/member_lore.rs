//! Members-only Lore stays on the World shard, outside all repos and Spaces.
//! Keep the tree separate so browsing it never needs to open every page.

use atproto_record::{datetime::Datetime, tid::Tid};
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_memberlore::{Entry, MemberLoreInput, MemberLoreOutput, NSID, Summary};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::authorization::Actor;
use crate::gm_roles::{self, Duty};
use crate::member_overview::table;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::world;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 256 * 1024,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            let invalid = || XrpcError::InvalidRequest("invalid Lore request".into());
            let request: MemberLoreInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.valid() {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
            let result = shard
                .run(Lore { actor, request })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "Lore action not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "the World or page changed or the edit would break the Lore tree".into(),
        },
        SpaceError::NotFound => XrpcError::NotFound,
        _ => XrpcError::Internal,
    }
}

struct Lore {
    actor: Actor,
    request: MemberLoreInput,
}

impl Op for Lore {
    type Output = MemberLoreOutput;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let Self { actor, request } = self;
        let world = &actor.world;
        // A read token could otherwise be used again for an edit.
        actor.consume(txn).await?;
        let settings = table(txn, &actor).await?;
        let may_edit = gm_roles::can_rpc(txn, &actor, Duty::Lore, NSID).await?;
        if request.op.is_some() && !may_edit {
            return Err(SpaceError::NotAuthorized);
        }
        let archived = settings.details.config.and_then(|config| config.archived);
        let mut tree = Tree::load(txn, world).await?;
        let (current, previous, more) = if request.op.is_some() {
            world::require_writable(txn, world).await?;
            (tree.change(txn, &actor, request).await?, None, None)
        } else if request.action == "history" {
            let current = tree.reviewed(txn, world, &request).await?;
            let key = keys::member_lore_history(world, &current.page);
            let history = History::load(txn, &key, &current).await?;
            let (previous, more) = history.before(request.before.as_deref())?;
            (Some(current), previous, Some(more))
        } else {
            (tree.read(txn, world, &request).await?, None, None)
        };
        Ok(MemberLoreOutput {
            world: world.to_string(),
            actor: actor.member.to_string(),
            can_edit: may_edit && archived.is_none(),
            archived,
            pages: tree.pages,
            current,
            previous,
            more,
            extra: serde_json::Map::new(),
        })
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Tree {
    // Keep the high-water mark after deletion, even when the tree is empty.
    last: Option<String>,
    pages: Vec<Summary>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    digest: [u8; 32],
    page: String,
    revision: Option<String>,
}

fn put(txn: &mut Txn<'_>, key: Vec<u8>, value: &impl Serialize) -> Result<(), SpaceError> {
    let sealed = txn.seal_application(&key, &spaces::encode(value)?)?;
    txn.put(key, sealed.into());
    Ok(())
}

fn open_page(txn: &Txn<'_>, key: &[u8], value: &[u8], summary: &Summary) -> Result<Entry, SpaceError> {
    let entry: Entry = spaces::decode(&txn.open_application(key, value)?)?;
    if !entry.matches_summary(summary) {
        return Err(SpaceError::Conflict);
    }
    Ok(entry)
}

// One sealed row per live page. No version lookup can bypass the live
// page check or bring back a deleted page from the log.
#[derive(Default, Deserialize, Serialize)]
struct History(Vec<Entry>);

impl History {
    const LIMIT: usize = 8;

    async fn load(txn: &Txn<'_>, key: &[u8], current: &Entry) -> Result<Self, SpaceError> {
        let Some(value) = txn.get(key).await? else {
            return Ok(Self::default());
        };
        let history: Self = spaces::decode(&txn.open_application(key, &value)?)?;
        if history.0.len() > Self::LIMIT
            || !history.0.is_sorted_by(|a, b| a.revision < b.revision)
            || history.0.iter().any(|entry| !entry.historical_version_of(current))
        {
            return Err(SpaceError::Conflict);
        }
        Ok(history)
    }

    fn before(mut self, cursor: Option<&str>) -> Result<(Option<Entry>, bool), SpaceError> {
        if let Some(id) = cursor {
            let position = self
                .0
                .iter()
                .position(|v| v.revision == id)
                .ok_or(SpaceError::Conflict)?;
            if position == 0 {
                return Err(SpaceError::Conflict);
            }
            self.0.truncate(position);
        }
        Ok((self.0.pop(), !self.0.is_empty()))
    }

    async fn prepare(
        txn: &Txn<'_>,
        world: &Did,
        current: Entry,
        request: &MemberLoreInput,
    ) -> Result<Option<(Vec<u8>, Self)>, SpaceError> {
        // Only the writer of the outgoing version could choose to keep it.
        // Never backfill earlier pages based on the incoming edit's choice.
        let keep = current.keep_version == Some(true);
        if request.action == "delete" || (!keep && request.source.is_none()) {
            return Ok(None);
        }
        let key = keys::member_lore_history(world, &current.page);
        let mut history = Self::load(txn, &key, &current).await?;
        if let Some(source) = &request.source {
            let content = request.content.as_ref().ok_or(SpaceError::Conflict)?;
            if !history
                .0
                .iter()
                .any(|v| &v.revision == source && v.has_content(content))
            {
                return Err(SpaceError::Conflict);
            }
        }
        if !keep {
            return Ok(None);
        }
        if history.0.len() == Self::LIMIT {
            history.0.remove(0);
        }
        history.0.push(current);
        Ok(Some((key, history)))
    }
}

impl Tree {
    async fn load(txn: &Txn<'_>, world: &Did) -> Result<Self, SpaceError> {
        let key = keys::member_lore_index(world);
        let Some(value) = txn.get(&key).await? else {
            if !txn.scan(&keys::member_lore_page(world, ""), 1).await?.is_empty() {
                return Err(SpaceError::Conflict);
            }
            return Ok(Self::default());
        };
        let tree: Self = spaces::decode(&txn.open_application(&key, &value)?)?;
        let last = tree.last.as_ref().ok_or(SpaceError::Conflict)?;
        if Tid::decode(last).is_err()
            || !Summary::valid_tree(&tree.pages)
            || tree.pages.iter().any(|p| !p.matches || &p.revision > last)
        {
            return Err(SpaceError::Conflict);
        }
        Ok(tree)
    }

    async fn get(&self, txn: &Txn<'_>, world: &Did, page: &str) -> Result<Entry, SpaceError> {
        let summary = self.pages.iter().find(|p| p.page == page).ok_or(SpaceError::NotFound)?;
        let key = keys::member_lore_page(world, page);
        let value = txn.get(&key).await?.ok_or(SpaceError::Conflict)?;
        open_page(txn, &key, &value, summary)
    }

    async fn reviewed(&self, txn: &Txn<'_>, world: &Did, request: &MemberLoreInput) -> Result<Entry, SpaceError> {
        let page = request.page.as_deref().ok_or(SpaceError::Conflict)?;
        let current = self.get(txn, world, page).await?;
        if Some(&current.revision) != request.revision.as_ref() {
            return Err(SpaceError::Conflict);
        }
        Ok(current)
    }

    async fn read(
        &mut self,
        txn: &Txn<'_>,
        world: &Did,
        request: &MemberLoreInput,
    ) -> Result<Option<Entry>, SpaceError> {
        let query = request.q.as_deref().unwrap_or_default().trim();
        if query.is_empty() {
            return match &request.page {
                None => Ok(None),
                Some(id) => self.get(txn, world, id).await.map(Some),
            };
        }
        // A search scans only this World's live pages, never its receipts or history.
        let query = query.to_lowercase();
        let prefix = keys::member_lore_page(world, "");
        let rows = txn.scan(&prefix, Summary::MAX_PAGES + 1).await?;
        if rows.len() != self.pages.len() {
            return Err(SpaceError::Conflict);
        }
        let mut current = None;
        for (page, (key, value)) in self.pages.iter_mut().zip(rows) {
            if key.strip_prefix(prefix.as_slice()) != Some(page.page.as_bytes()) {
                return Err(SpaceError::Conflict);
            }
            let mut entry = open_page(txn, &key, &value, page)?;
            page.matches = page.title.to_lowercase().contains(&query) || entry.body.to_lowercase().contains(&query);
            if request.page.as_ref() == Some(&page.page) {
                entry.matches = page.matches;
                current = Some(entry);
            }
        }
        if request.page.is_some() && current.is_none() {
            return Err(SpaceError::NotFound);
        }
        Ok(current)
    }

    async fn change(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        request: MemberLoreInput,
    ) -> Result<Option<Entry>, SpaceError> {
        let world = &actor.world;
        let op = request.op.as_deref().ok_or(SpaceError::Conflict)?;
        let key = keys::member_lore_operation(world, &actor.member, op);
        let digest = Sha256::digest(spaces::encode(&request)?).into();
        if let Some(value) = txn.get(&key).await? {
            let receipt: Receipt = spaces::decode(&txn.open_application(&key, &value)?)?;
            if receipt.digest != digest || request.page.as_ref().is_some_and(|p| p != &receipt.page) {
                return Err(SpaceError::Conflict);
            }
            // Never replay superseded prose or claim a later edit was this one.
            let live = self.pages.iter().find(|p| p.page == receipt.page);
            return match (live, receipt.revision) {
                (None, None) if request.action == "delete" => Ok(None),
                (Some(page), Some(revision)) if request.action != "delete" && page.revision == revision => {
                    self.get(txn, world, &page.page).await.map(Some)
                }
                _ => Err(SpaceError::Conflict),
            };
        }
        let create = request.action == "create";
        let history = if create {
            None
        } else {
            let current = self.reviewed(txn, world, &request).await?;
            History::prepare(txn, world, current, &request).await?
        };
        let (page, entry) = self.apply(request)?;
        // Validate the prospective tree before writing any part of the edit.
        if !Summary::valid_tree(&self.pages) {
            return Err(SpaceError::Conflict);
        }
        let target = keys::member_lore_page(world, &page);
        if create
            && (txn.get(&target).await?.is_some() || txn.get(&keys::member_lore_history(world, &page)).await?.is_some())
        {
            return Err(SpaceError::Conflict);
        }
        if let Some(current) = &entry {
            put(txn, target, current)?;
            if let Some((history_key, versions)) = history {
                put(txn, history_key, &versions)?;
            }
        } else {
            txn.delete(target);
            txn.delete(keys::member_lore_history(world, &page));
        }
        put(txn, keys::member_lore_index(world), self)?;
        let revision = entry.as_ref().map(|e| e.revision.clone());
        put(txn, key, &Receipt { digest, page, revision })?;
        // Audit access does not imply access to the page or its ID.
        actor.audit(txn, NSID, &format!("at://{world}")).await?;
        Ok(entry)
    }

    fn apply(&mut self, request: MemberLoreInput) -> Result<(String, Option<Entry>), SpaceError> {
        if request.action == "delete" {
            let id = request.page.ok_or(SpaceError::Conflict)?;
            self.pages.retain(|p| p.page != id);
            return Ok((id, None));
        }
        let content = request.content.ok_or(SpaceError::Conflict)?;
        let revision = self.next_revision()?;
        let page = request.page.unwrap_or_else(|| revision.clone());
        let entry = Entry {
            page: page.clone(),
            revision,
            updated_at: Datetime::now().into_string(),
            title: content.title,
            parent: content.parent,
            links: content.links,
            stub: content.body.trim().is_empty(),
            matches: true,
            keep_version: request.keep_version,
            body: content.body,
            info: content.info,
            extra: content.extra,
        };
        let summary = Summary {
            page: page.clone(),
            revision: entry.revision.clone(),
            updated_at: entry.updated_at.clone(),
            title: entry.title.clone(),
            parent: entry.parent.clone(),
            links: entry.links.clone(),
            stub: entry.stub,
            matches: true,
            extra: serde_json::Map::new(),
        };
        if request.action == "create" {
            self.pages.push(summary);
        } else {
            let prior = self
                .pages
                .iter_mut()
                .find(|p| p.page == page)
                .ok_or(SpaceError::Conflict)?;
            *prior = summary;
        }
        Ok((page, Some(entry)))
    }

    fn next_revision(&mut self) -> Result<String, SpaceError> {
        let tid = match &self.last {
            None => Tid::new(),
            Some(last) => {
                let last = Tid::decode(last).map_err(|_| SpaceError::Conflict)?;
                if last.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
                    return Err(SpaceError::Conflict);
                }
                Tid::next_after(&last)
            }
        };
        let revision = tid.encode();
        self.last = Some(revision.clone());
        Ok(revision)
    }
}
