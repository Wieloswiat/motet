//! Members-only cards belong to the World, not a public player repo. The shard
//! seals the cards and retry receipts separately from signed scenes. Opening a
//! scene copies the selected names in the same transaction as the cast.

use std::collections::BTreeMap;

use atproto_record::tid::Tid;
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use motet_lexicons::at_motet_pilot_play_membercharacters::{
    Entry, MemberCharactersInput, MemberCharactersOutput, NSID, Portrait,
};
use motet_lexicons::at_motet_pilot_worlddefs::{Field, MemberRole, MemberSelection};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::sync::Semaphore;

use crate::authorization::Actor;
use crate::member_overview::{reader_roles, require_directory, table};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::world;

const PAGE_SIZE: usize = 100;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: MemberCharactersInput::MAX_BODY,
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
            if !input.params.is_empty() {
                return Err(invalid());
            }
            let command = Manage::prepare(caller, &input.body).await?;
            let result = shard
                .run(command)
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid character request".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "character action not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "character or World changed".into(),
        },
        SpaceError::NotFound => XrpcError::NotFound,
        _ => XrpcError::Internal,
    }
}

struct Manage {
    actor: Actor,
    request: MemberCharactersInput,
    digest: Option<[u8; 32]>,
}

impl Manage {
    async fn prepare(caller: Caller, body: &[u8]) -> Result<Self, XrpcError> {
        let mut request: MemberCharactersInput = serde_json::from_slice(body).map_err(|_| invalid())?;
        if !request.valid() {
            return Err(invalid());
        }
        // Serde treats null as omission. Do not silently preserve a portrait
        // when a caller sends an ambiguous edit.
        if body.windows(4).any(|s| s == b"null") {
            let fields: serde_json::Map<String, serde_json::Value> =
                serde_json::from_slice(body).map_err(|_| invalid())?;
            if fields.values().any(serde_json::Value::is_null) {
                return Err(invalid());
            }
        }
        let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
        // Bind retries to the submitted bytes, not a possibly identical raster.
        let digest = if request.op.is_some() {
            Some(Sha256::digest(spaces::encode(&request).map_err(error)?).into())
        } else {
            None
        };
        if let Some(portrait) = &mut request.portrait {
            sanitize(portrait).await?;
        }
        Ok(Self { actor, request, digest })
    }
}

async fn sanitize(portrait: &mut Portrait) -> Result<(), XrpcError> {
    static SLOTS: Semaphore = Semaphore::const_new(4);
    let permit = SLOTS.acquire().await.map_err(|_| XrpcError::Internal)?;
    let bytes = STANDARD.decode(&portrait.jpeg).map_err(|_| invalid())?;
    let clean = tokio::task::spawn_blocking(move || {
        // Keep the slot even if the request times out while decoding.
        let _slot = permit;
        motet_media::raster(&bytes, Portrait::MAX_BYTES, Portrait::MAX_EDGE)
    })
    .await
    .map_err(|_| XrpcError::Internal)?
    .ok_or_else(invalid)?;
    portrait.jpeg.clear();
    STANDARD.encode_string(clean, &mut portrait.jpeg);
    Ok(())
}

impl Op for Manage {
    type Output = MemberCharactersOutput;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let Self { actor, request, digest } = self;
        let world = &actor.world;
        // A token used to list names must not be reusable to change a card.
        actor.consume(txn).await?;
        let current = table(txn, &actor).await?;
        let owner = current.owner;
        let config = current.details.config;
        let archived = config.as_ref().and_then(|config| config.archived);
        let sheet_fields = config.and_then(|config| config.sheet_fields);
        let mut reply = MemberCharactersOutput {
            world: world.to_string(),
            actor: actor.member.to_string(),
            owner: owner.then_some(true),
            archived,
            sheet_fields,
            superseded: None,
            entries: Vec::new(),
            cursor: None,
            extra: serde_json::Map::new(),
        };
        if let Some(digest) = digest {
            change(txn, &actor, request, digest, &mut reply).await?;
        } else if request.action == "list" {
            list(txn, world, request.cursor.as_deref(), &mut reply).await?;
        } else {
            let id = request.id.as_deref().ok_or(SpaceError::Conflict)?;
            let entry = get(txn, world, id).await?;
            require_visible(txn, &actor, &entry).await?;
            reply.entries.push(entry);
        }
        Ok(reply)
    }
}

// A former member's card stays sealed for a possible return. Knowing its ID
// must not reveal it while the author is absent, even on an attempted edit.
async fn require_visible(txn: &Txn<'_>, actor: &Actor, entry: &Entry) -> Result<(), SpaceError> {
    if entry.author != actor.member.as_str() && reader_roles(txn, &actor.world, &entry.author).await?.is_none() {
        return Err(SpaceError::NotFound);
    }
    Ok(())
}

// A player can have several cards. Share grant checks only within this shard operation.
async fn current_author(
    txn: &Txn<'_>,
    world: &Did,
    author: &str,
    cache: &mut BTreeMap<String, bool>,
) -> Result<bool, SpaceError> {
    if let Some(current) = cache.get(author) {
        return Ok(*current);
    }
    let current = reader_roles(txn, world, author).await?.is_some();
    cache.insert(author.to_owned(), current);
    Ok(current)
}

fn put(txn: &mut Txn<'_>, key: Vec<u8>, value: &impl Serialize) -> Result<(), SpaceError> {
    let sealed = txn.seal_application(&key, &spaces::encode(value)?)?;
    txn.put(key, sealed.into());
    Ok(())
}

pub(crate) async fn read(txn: &Txn<'_>, key: &[u8]) -> Result<Option<Entry>, SpaceError> {
    let Some(value) = txn.get(key).await? else {
        return Ok(None);
    };
    spaces::decode(&txn.open_application(key, &value)?).map(Some)
}

async fn get(txn: &Txn<'_>, world: &Did, id: &str) -> Result<Entry, SpaceError> {
    read(txn, &keys::member_character(world, id))
        .await?
        .ok_or(SpaceError::NotFound)
}

// The list index deliberately contains no sheet or summary. A page and a
// cast selection can each read a hundred names without loading a hundred sheets.
#[derive(Serialize)]
struct IndexEntry<'a> {
    id: &'a str,
    revision: &'a str,
    author: &'a str,
    name: &'a str,
}

async fn list(
    txn: &Txn<'_>,
    world: &Did,
    cursor: Option<&str>,
    reply: &mut MemberCharactersOutput,
) -> Result<(), SpaceError> {
    let prefix = keys::member_character_name(world, "");
    let after = cursor.map(|id| keys::member_character_name(world, id));
    let rows = txn.scan_after(&prefix, after.as_deref(), PAGE_SIZE + 1).await?;
    let more = rows.len() > PAGE_SIZE;
    reply.entries.reserve(rows.len().min(PAGE_SIZE));
    let mut authors = BTreeMap::new();
    for (index, (key, value)) in rows.into_iter().take(PAGE_SIZE).enumerate() {
        let entry: Entry = spaces::decode(&txn.open_application(&key, &value)?)?;
        // Bound work by rows examined, not matches. Even an empty page must advance.
        if more && index + 1 == PAGE_SIZE {
            reply.cursor = Some(entry.id.clone());
        }
        if current_author(txn, world, &entry.author, &mut authors).await? {
            reply.entries.push(entry);
        }
    }
    Ok(())
}

// A deleted ID must never be reassigned, even if the host clock moves back.
async fn next_revision(txn: &mut Txn<'_>, world: &Did) -> Result<String, SpaceError> {
    let key = keys::last_character_tid(world);
    let tid = match txn.get(&key).await? {
        None => Tid::new(),
        Some(raw) => {
            let last = std::str::from_utf8(&raw).map_err(|_| SpaceError::Conflict)?;
            let last = Tid::decode(last).map_err(|_| SpaceError::Conflict)?;
            if last.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
                return Err(SpaceError::Conflict);
            }
            Tid::next_after(&last)
        }
    };
    let revision = tid.encode();
    txn.put(key, bytes::Bytes::copy_from_slice(revision.as_bytes()));
    Ok(revision)
}

#[derive(Serialize, Deserialize)]
struct Receipt<T> {
    digest: [u8; 32],
    id: Option<T>,
    // Older receipts can still return the live sheet, but cannot detect a later edit.
    revision: Option<T>,
}

async fn change(
    txn: &mut Txn<'_>,
    actor: &Actor,
    request: MemberCharactersInput,
    digest: [u8; 32],
    reply: &mut MemberCharactersOutput,
) -> Result<(), SpaceError> {
    let world = &actor.world;
    let op = request.op.as_deref().ok_or(SpaceError::Conflict)?;
    let key = keys::member_character_operation(world, &actor.member, op);
    if let Some(value) = txn.get(&key).await? {
        let receipt: Receipt<String> = spaces::decode(&txn.open_application(&key, &value)?)?;
        if receipt.digest != digest {
            return Err(SpaceError::Conflict);
        }
        // Return current state, never a superseded sheet or a second copy.
        if let Some(id) = receipt.id {
            let entry = get(txn, world, &id).await?;
            if entry.author != actor.member.as_str() {
                return Err(SpaceError::NotFound);
            }
            if receipt.revision.is_some_and(|revision| revision != entry.revision) {
                reply.superseded = Some(true);
            }
            reply.entries.push(entry);
        }
        return Ok(());
    }
    world::require_writable(txn, world).await?;
    let entry = apply(
        txn,
        actor,
        request,
        reply.owner == Some(true),
        reply.sheet_fields.as_deref(),
    )
    .await?;
    let receipt = Receipt {
        digest,
        id: entry.as_ref().map(|entry| entry.id.as_str()),
        revision: entry.as_ref().map(|entry| entry.revision.as_str()),
    };
    put(txn, key, &receipt)?;
    reply.entries.extend(entry);
    Ok(())
}

async fn apply(
    txn: &mut Txn<'_>,
    actor: &Actor,
    request: MemberCharactersInput,
    owner: bool,
    template: Option<&[Field]>,
) -> Result<Option<Entry>, SpaceError> {
    let world = &actor.world;
    let mut portrait = request.portrait;
    let fields = request.sheet.as_ref().and_then(|sheet| sheet.fields.as_deref());
    if let Some(id) = request.id.as_deref() {
        let current = get(txn, world, id).await?;
        if current.author != actor.member.as_str() && !(owner && request.action == "delete") {
            require_visible(txn, actor, &current).await?;
            return Err(SpaceError::NotAuthorized);
        }
        if request.revision.as_ref() != Some(&current.revision) {
            return Err(SpaceError::Conflict);
        }
        crate::character_review::card_changed(txn, world, &current.author, id).await?;
        if request.action == "delete" {
            txn.delete(keys::member_character(world, id));
            txn.delete(keys::member_character_name(world, id));
            return Ok(None);
        }
        if fields != current.sheet.as_ref().and_then(|sheet| sheet.fields.as_deref()) {
            return Err(SpaceError::Conflict);
        }
        if portrait.is_none() && request.remove_portrait != Some(true) {
            portrait = current.portrait;
        }
    } else if fields != template {
        return Err(SpaceError::Conflict);
    }
    let revision = next_revision(txn, world).await?;
    let entry = Entry {
        id: request.id.unwrap_or_else(|| revision.clone()),
        revision,
        author: actor.member.to_string(),
        name: request.name.ok_or(SpaceError::Conflict)?,
        sheet: request.sheet,
        portrait,
        summary: request.summary,
        extra: request.extra,
    };
    put(txn, keys::member_character(world, &entry.id), &entry)?;
    let name = IndexEntry {
        id: &entry.id,
        revision: &entry.revision,
        author: &entry.author,
        name: &entry.name,
    };
    put(txn, keys::member_character_name(world, &entry.id), &name)?;
    Ok(Some(entry))
}

/// Resolve the exact cards chosen by the opener, in the scene transaction.
pub(crate) async fn resolve(
    txn: &Txn<'_>,
    actor: &Actor,
    choices: &[MemberSelection],
) -> Result<Vec<MemberRole>, SpaceError> {
    if !motet_lexicons::valid_member_selections(choices) {
        return Err(SpaceError::Invalid("invalid character selection".into()));
    }
    if !choices.is_empty() {
        require_directory(txn, actor).await?;
    }
    let world = &actor.world;
    let mut roles = Vec::with_capacity(choices.len());
    let mut authors = BTreeMap::new();
    for choice in choices {
        let entry = read(txn, &keys::member_character_name(world, &choice.id))
            .await?
            .ok_or(SpaceError::Conflict)?;
        if entry.id != choice.id
            || entry.revision != choice.revision
            || !current_author(txn, world, &entry.author, &mut authors).await?
        {
            return Err(SpaceError::Conflict);
        }
        roles.push(MemberRole {
            id: entry.id,
            author: entry.author,
            name: entry.name,
            extra: serde_json::Map::new(),
        });
    }
    Ok(roles)
}
