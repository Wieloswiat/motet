//! Reviews apply to new assignments, never to existing casts or bylines.
//! Keep one bounded list of version pins per World, not copies of sheets.

use std::collections::BTreeMap;
use std::sync::Arc;

use atproto_record::tid::Tid;
use axum::http::StatusCode;
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_character::Character;
use motet_lexicons::at_motet_pilot_play_characterreview::{CharacterReviewInput, CharacterReviewOutput, Entry, NSID};
use motet_lexicons::at_motet_pilot_worldcharacter::WorldCharacter;
use motet_lexicons::at_motet_pilot_worlddefs::{MemberRole, MemberSelection};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::authorization::{Actor, require_active_world};
use crate::gm_roles::{self, Duty};
use crate::member_overview::{reader_roles, require_directory};
use crate::pds::Pds;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::{management, member_characters, repo, world};

const MAX_ENTRIES: usize = 100;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 8192,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    members_play: bool,
    pds: Arc<Pds>,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        let pds = Arc::clone(&pds);
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            let invalid = || XrpcError::InvalidRequest("invalid character review".into());
            let request: CharacterReviewInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
            if !input.params.is_empty() || !request.valid(actor.member.as_str()) {
                return Err(invalid());
            }
            if request.members_only && !members_play {
                return Err(error(SpaceError::NotAuthorized));
            }
            let result = run_checked(&shard, &pds, Review { actor, request }).await?;
            Ok(crate::api::no_store(result))
        }
    })
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
pub(crate) fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "character review not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "Check the character and its approval before trying again.".into(),
        },
        SpaceError::NotFound => XrpcError::NotFound,
        _ => XrpcError::Internal,
    }
}

#[derive(Serialize, Deserialize)]
struct Table {
    version: String,
    enabled: bool,
    entries: Vec<Entry>,
    // Reinstating an identical card must not restore an NPC assignment.
    #[serde(default)]
    approved_at: BTreeMap<String, String>,
}

impl Table {
    async fn read(txn: &Txn<'_>, world: &Did) -> Result<Self, SpaceError> {
        let key = keys::character_review(world);
        let Some(value) = txn.get(&key).await? else {
            return Ok(Self {
                version: "2222222222222".into(),
                enabled: false,
                entries: Vec::new(),
                approved_at: BTreeMap::new(),
            });
        };
        spaces::decode(&txn.open_application(&key, &value)?)
    }

    fn save(&mut self, txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
        let last = Tid::decode(&self.version).map_err(|_| SpaceError::Conflict)?;
        if last.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
            return Err(SpaceError::Conflict);
        }
        self.version = Tid::next_after(&last).encode();
        let mut previous = std::mem::take(&mut self.approved_at);
        for entry in self.entries.iter().filter(|entry| entry.status == "approved") {
            let key = format!("{}/{}", entry.author, entry.id);
            let revision = previous.remove(&key).unwrap_or_else(|| self.version.clone());
            self.approved_at.insert(key, revision);
        }
        let key = keys::character_review(world);
        let sealed = txn.seal_application(&key, &spaces::encode(self)?)?;
        txn.put(key, sealed.into());
        Ok(())
    }

    // A role or roster grant can disappear without a membership write.
    async fn retain_current(&mut self, txn: &Txn<'_>, world: &Did, members_only: bool) -> Result<(), SpaceError> {
        let mut authors = BTreeMap::new();
        for entry in &self.entries {
            if !authors.contains_key(&entry.author) {
                let current = current_author(txn, world, &entry.author, members_only).await?;
                authors.insert(entry.author.clone(), current);
            }
        }
        self.entries.retain(|entry| authors.get(&entry.author) == Some(&true));
        Ok(())
    }

    fn approved(&self, author: &str, id: &str) -> Result<&Entry, SpaceError> {
        self.entries
            .iter()
            .find(|e| e.author == author && e.id == id && e.status == "approved")
            .ok_or(SpaceError::Conflict)
    }

    fn change(&mut self, request: &CharacterReviewInput) -> Result<(), SpaceError> {
        if request.version.as_ref() != Some(&self.version) {
            return Err(SpaceError::Conflict);
        }
        let action = request.action.as_str();
        if matches!(action, "enable" | "disable") {
            if self.enabled == (action == "enable") {
                return Err(SpaceError::Conflict);
            }
            self.enabled = !self.enabled;
            self.entries.clear();
            return Ok(());
        }
        if !self.enabled {
            return Err(SpaceError::Conflict);
        }
        let author = request.author.as_ref().ok_or(SpaceError::Conflict)?;
        let id = request.id.as_ref().ok_or(SpaceError::Conflict)?;
        let index = self
            .entries
            .iter()
            .position(|entry| &entry.author == author && &entry.id == id);
        let same_version = |entry: &Entry| entry.cid == request.cid && entry.revision == request.revision;
        if action == "request" {
            if let Some(i) = index {
                let old = self.entries.get(i).ok_or(SpaceError::Conflict)?;
                if same_version(old) && old.status != "declined" {
                    return Err(SpaceError::Conflict);
                }
                self.entries.remove(i);
            }
            if self.entries.len() >= MAX_ENTRIES {
                return Err(SpaceError::Conflict);
            }
            self.entries.push(Entry {
                author: author.clone(),
                id: id.clone(),
                cid: request.cid.clone(),
                revision: request.revision.clone(),
                status: "pending".into(),
                extra: serde_json::Map::new(),
            });
            return Ok(());
        }
        let index = index.ok_or(SpaceError::Conflict)?;
        let entry = self.entries.get_mut(index).ok_or(SpaceError::Conflict)?;
        if !same_version(entry) {
            return Err(SpaceError::Conflict);
        }
        if action == "withdraw" {
            self.entries.remove(index);
            return Ok(());
        }
        entry.status = match (action, entry.status.as_str()) {
            ("approve", "pending") | ("reinstate", "retired") => "approved",
            ("decline", "pending") => "declined",
            ("retire", "approved") => "retired",
            _ => return Err(SpaceError::Conflict),
        }
        .into();
        Ok(())
    }
}

/// Even an identical membership after rejoining must not restore approval.
pub(crate) async fn membership_changed(txn: &mut Txn<'_>, world: &Did, author: &str) -> Result<(), SpaceError> {
    crate::scene_tools::member_changed(txn, world, author)?;
    invalidate(txn, world, author, None).await
}

/// Recreating a retired role must not revive a review, even if nobody read it in between.
pub(crate) async fn reconcile(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    let mut table = Table::read(txn, world).await?;
    let before = table.entries.len();
    if before == 0 {
        return Ok(());
    }
    let members_only = world::members_only_scenes(txn, world).await?;
    table.retain_current(txn, world, members_only).await?;
    if before != table.entries.len() {
        table.save(txn, world)?;
    }
    Ok(())
}

pub(crate) async fn card_changed(txn: &mut Txn<'_>, world: &Did, author: &str, id: &str) -> Result<(), SpaceError> {
    invalidate(txn, world, author, Some(id)).await
}

async fn invalidate(txn: &mut Txn<'_>, world: &Did, author: &str, id: Option<&str>) -> Result<(), SpaceError> {
    let mut table = Table::read(txn, world).await?;
    let before = table.entries.len();
    table
        .entries
        .retain(|entry| entry.author != author || id.is_some_and(|id| entry.id != id));
    if before != table.entries.len() {
        table.save(txn, world)?;
    }
    Ok(())
}

/// Only the owner can lend their own approved cards. Old review tables
/// predate approval stamps, but cannot contain earlier NPC grants.
pub(crate) async fn owner_cards(
    txn: &Txn<'_>,
    world: &Did,
    owner: &Did,
) -> Result<Option<Vec<(Entry, String)>>, SpaceError> {
    let mut table = Table::read(txn, world).await?;
    if !table.enabled {
        return Ok(None);
    }
    let mut cards = Vec::new();
    for entry in table.entries {
        if entry.author == owner.as_str() && entry.status == "approved" {
            let key = format!("{owner}/{}", entry.id);
            let stamp = table.approved_at.remove(&key).unwrap_or_else(|| table.version.clone());
            cards.push((entry, stamp));
        }
    }
    Ok(Some(cards))
}

/// The caller resolves only new roles and checks their current sheets in this transaction.
pub(crate) async fn require_approved(
    txn: &Txn<'_>,
    world: &Did,
    roles: &[MemberRole],
    choices: &[MemberSelection],
) -> Result<(), SpaceError> {
    if roles.len() != choices.len() {
        return Err(SpaceError::Conflict);
    }
    if roles.is_empty() {
        return Ok(());
    }
    let table = Table::read(txn, world).await?;
    if table.enabled {
        for (role, choice) in roles.iter().zip(choices) {
            let entry = table.approved(&role.author, &role.id)?;
            if choice.id != role.id || entry.revision.as_ref() != Some(&choice.revision) {
                return Err(SpaceError::Conflict);
            }
        }
    }
    Ok(())
}

struct Review {
    actor: Actor,
    request: CharacterReviewInput,
}

struct Authority {
    owner: bool,
    reviewer: bool,
}

impl Review {
    async fn authorize(&self, txn: &Txn<'_>) -> Result<Authority, SpaceError> {
        let Self { actor, request } = self;
        let world = &actor.world;
        let info = require_active_world(txn, world).await?;
        let settings = management::current(txn, world).await?;
        if request.members_only {
            if !settings.members_only {
                return Err(SpaceError::NotAuthorized);
            }
            require_directory(txn, actor).await?;
        } else if !settings.public || !current_author(txn, world, actor.member.as_str(), false).await? {
            return Err(SpaceError::NotAuthorized);
        }
        let reviewer = gm_roles::can_rpc(txn, actor, Duty::Characters, NSID).await?;
        let owner = reviewer && actor.member == info.owner;
        let own = request.author.as_deref() == Some(actor.member.as_str());
        let allowed = match request.action.as_str() {
            "list" => true,
            "enable" | "disable" => owner,
            "request" | "withdraw" => own,
            "retire" => own || reviewer,
            "approve" | "decline" | "reinstate" => reviewer && (owner || !own),
            _ => false,
        };
        if !allowed {
            return Err(SpaceError::NotAuthorized);
        }
        Ok(Authority { owner, reviewer })
    }

    async fn target(&self, txn: &Txn<'_>) -> Result<Vec<PublicCard>, SpaceError> {
        let Self { actor, request } = self;
        let world = &actor.world;
        if matches!(request.action.as_str(), "enable" | "disable" | "withdraw") {
            return Ok(Vec::new());
        }
        let author = request.author.as_deref().ok_or(SpaceError::Conflict)?;
        let id = request.id.as_deref().ok_or(SpaceError::Conflict)?;
        if !current_author(txn, world, author, request.members_only).await? {
            return Err(SpaceError::Conflict);
        }
        if request.members_only {
            let entry = member_characters::read(txn, &keys::member_character_name(world, id))
                .await?
                .ok_or(SpaceError::Conflict)?;
            if entry.author != author || entry.id != id || request.revision.as_ref() != Some(&entry.revision) {
                return Err(SpaceError::Conflict);
            }
        } else if matches!(request.action.as_str(), "request" | "approve" | "reinstate") {
            let cid = request.cid.as_deref().ok_or(SpaceError::Conflict)?;
            return Ok(vec![PublicCard::listed(txn, world, author, id, cid).await?]);
        }
        Ok(Vec::new())
    }

    async fn result(
        self,
        txn: &Txn<'_>,
        authority: Authority,
        mut table: Table,
    ) -> Result<CharacterReviewOutput, SpaceError> {
        let Self { actor, request } = self;
        if authority.reviewer {
            table.retain_current(txn, &actor.world, request.members_only).await?;
        } else {
            table.entries.retain(|entry| entry.author == actor.member.as_str());
        }
        Ok(CharacterReviewOutput {
            actor: actor.member.to_string(),
            world: request.world,
            members_only: request.members_only,
            archived: world::archived(txn, &actor.world).await?,
            owner: authority.owner,
            reviewer: authority.reviewer,
            version: table.version,
            enabled: table.enabled,
            entries: table.entries,
            extra: serde_json::Map::new(),
        })
    }
}

async fn current_author(txn: &Txn<'_>, world: &Did, author: &str, members_only: bool) -> Result<bool, SpaceError> {
    if members_only {
        return Ok(reader_roles(txn, world, author).await?.is_some());
    }
    Ok(author != world.as_str() && !spaces::access::roles_txn(txn, world, author).await?.is_empty())
}

impl Op for Checked<Review> {
    type Output = CharacterReviewOutput;
    type Error = Interrupt<Review>;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let Review { actor, request } = &self.task;
        actor.consume(txn).await?;
        let authority = self.task.authorize(txn).await?;
        let world = &actor.world;
        let mut table = Table::read(txn, world).await?;
        let Some(op) = &request.op else {
            return Ok(self.task.result(txn, authority, table).await?);
        };
        let key = keys::character_review_operation(world, &actor.member, op);
        let digest: [u8; 32] = Sha256::digest(spaces::encode(request)?).into();
        if let Some(value) = txn.get(&key).await.map_err(SpaceError::from)? {
            if txn.open_application(&key, &value).map_err(SpaceError::from)? != digest {
                return Err(SpaceError::Conflict.into());
            }
            return Ok(self.task.result(txn, authority, table).await?);
        }
        if request.action != "withdraw" {
            world::require_writable(txn, world).await?;
        }
        table.change(request)?;
        let cards = self.task.target(txn).await?;
        let review = self.confirm(cards)?;
        let Review { actor, request } = &review;
        table.save(txn, &actor.world)?;
        // Audit World decisions only. Other GMs need neither the author nor the card ID.
        let personal = matches!(request.action.as_str(), "request" | "withdraw")
            || (request.action == "retire" && request.author.as_deref() == Some(actor.member.as_str()));
        if !personal {
            actor
                .audit(
                    txn,
                    &format!("{NSID}.{}", request.action),
                    &format!("at://{}", actor.world),
                )
                .await?;
        }
        let sealed = txn.seal_application(&key, &digest).map_err(SpaceError::from)?;
        txn.put(key, sealed.into());
        Ok(review.result(txn, authority, table).await?)
    }
}

impl From<SpaceError> for Interrupt<Review> {
    fn from(value: SpaceError) -> Self {
        Self::Refused(error(value))
    }
}

/// The writer checks approvals before any outbound request, then checks them
/// again when committing. An unchanged role or a receipt needs no PDS read.
#[derive(PartialEq, Eq)]
pub(crate) struct PublicCard {
    author: String,
    id: String,
    cid: String,
}

impl PublicCard {
    pub(crate) async fn listed(
        txn: &Txn<'_>,
        world: &Did,
        author: &str,
        id: &str,
        cid: &str,
    ) -> Result<Self, SpaceError> {
        let listing = format!("{author}.{id}");
        if txn
            .get(&keys::repo_record(world, WorldCharacter::NSID, &listing))
            .await?
            .is_none()
        {
            return Err(SpaceError::Conflict);
        }
        Ok(Self {
            author: author.into(),
            id: id.into(),
            cid: cid.into(),
        })
    }

    pub(crate) async fn current_name(&self, pds: &Pds) -> Result<Option<String>, XrpcError> {
        match self.verify(pds).await {
            Ok(name) => Ok(Some(name)),
            Err(XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn verify(&self, pds: &Pds) -> Result<String, XrpcError> {
        #[derive(Deserialize)]
        struct Record {
            uri: String,
            cid: String,
            value: Value,
        }
        let changed = || error(SpaceError::Conflict);
        let body = pds
            .public_record(&self.author, Character::NSID, &self.id)
            .await
            .map_err(|_| XrpcError::Internal)?
            .ok_or_else(changed)?;
        let record: Record = serde_json::from_slice(&body).map_err(|_| changed())?;
        if record.cid != self.cid
            || record.uri != format!("at://{}/{}/{}", self.author, Character::NSID, self.id)
            || record.value.get("$type").and_then(Value::as_str) != Some(Character::NSID)
            || record.value.get("labels").is_some()
        {
            return Err(changed());
        }
        // Hash every field, including extensions, before deserializing a typed card.
        let bytes = repo::record_from_json(&record.value).map_err(|_| changed())?;
        if atproto_dasl::cid::compute_cid(&bytes).to_string() != self.cid {
            return Err(changed());
        }
        repo::validate_record(Character::NSID, &self.id, &bytes).map_err(|_| changed())?;
        let card: Character = serde_json::from_value(record.value).map_err(|_| changed())?;
        if !motet_lexicons::valid_member_name(&card.name) || card.sheet.is_some_and(|sheet| !sheet.valid_custom()) {
            return Err(changed());
        }
        Ok(card.name)
    }
}

pub(crate) async fn public_assignments(
    txn: &Txn<'_>,
    world: &Did,
    characters: &[String],
    previous: Option<&Value>,
) -> Result<Vec<PublicCard>, SpaceError> {
    let table = Table::read(txn, world).await?;
    if !table.enabled {
        return Ok(Vec::new());
    }
    let previous = previous.and_then(|v| v.get("characters")).and_then(Value::as_array);
    let mut cards = Vec::new();
    for uri in characters {
        if previous.is_some_and(|entries| entries.iter().any(|entry| entry.as_str() == Some(uri.as_str()))) {
            continue;
        }
        let (author, _, id) = crate::pds::split_at_uri(uri).ok_or(SpaceError::Conflict)?;
        let entry = table.approved(author, id)?;
        let cid = entry.cid.as_deref().ok_or(SpaceError::Conflict)?;
        if !current_author(txn, world, author, false).await? {
            return Err(SpaceError::Conflict);
        }
        cards.push(PublicCard::listed(txn, world, author, id, cid).await?);
    }
    Ok(cards)
}

/// Returning an error from a shard operation rolls back all staged effects,
/// including token consumption. Resume the same operation at most once, after
/// verifying just the pins chosen by the writer, never arbitrary client URIs.
pub(crate) enum Interrupt<T> {
    Refused(XrpcError),
    ReadBack(Box<T>, Vec<PublicCard>),
}

impl<T> From<XrpcError> for Interrupt<T> {
    fn from(error: XrpcError) -> Self {
        Self::Refused(error)
    }
}

pub(crate) struct Checked<T> {
    pub(crate) task: T,
    verified: Option<(Vec<PublicCard>, Vec<Option<String>>)>,
}

impl<T> Checked<T> {
    pub(crate) fn confirm(self, cards: Vec<PublicCard>) -> Result<T, Interrupt<T>> {
        let (task, names) = self.names(cards)?;
        if names.iter().any(Option::is_none) {
            return Err(error(SpaceError::Conflict).into());
        }
        Ok(task)
    }

    /// A picker can omit an obsolete card without hiding the other choices.
    pub(crate) fn names(self, cards: Vec<PublicCard>) -> Result<(T, Vec<Option<String>>), Interrupt<T>> {
        match self.verified {
            Some((verified, names)) if verified == cards => Ok((self.task, names)),
            Some(_) => Err(error(SpaceError::Conflict).into()),
            None if !cards.is_empty() => Err(Interrupt::ReadBack(Box::new(self.task), cards)),
            None => Ok((self.task, Vec::new())),
        }
    }
}

pub(crate) async fn run_checked<T, O>(shard: &Handle, pds: &Pds, task: T) -> Result<O, XrpcError>
where
    Checked<T>: Op<Output = O, Error = Interrupt<T>>,
{
    let first = Checked { task, verified: None };
    let (task, cards) = match shard.run(first).await.map_err(|_| XrpcError::Internal)? {
        Ok(done) => return Ok(done),
        Err(Interrupt::Refused(error)) => return Err(error),
        Err(Interrupt::ReadBack(task, cards)) => (task, cards),
    };
    let mut names = Vec::with_capacity(cards.len());
    for batch in cards.chunks(4) {
        names.extend(futures::future::try_join_all(batch.iter().map(|card| card.current_name(pds))).await?);
    }
    let checked = Checked {
        task: *task,
        verified: Some((cards, names)),
    };
    shard
        .run(checked)
        .await
        .map_err(|_| XrpcError::Internal)?
        .map_err(|cause| match cause {
            Interrupt::Refused(error) => error,
            Interrupt::ReadBack(_, _) => XrpcError::Internal,
        })
}
