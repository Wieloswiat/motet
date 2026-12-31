//! One current member's Inbox in a selected private World. Walk only the
//! members' directory, never the host inventory of unlisted or retired Spaces.

use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use atproto_space::storage::{RecordRow, SpaceRepoStorage};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_play_memberactivity::{Entry, MemberActivityInput, MemberActivityOutput, NSID};
use motet_lexicons::group_opensocial_space::Space as SpaceIndex;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;

use crate::authorization::Actor;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::storage::TxnStorage;
use crate::spaces::{self, SpaceError};
use crate::{management, member_overview, turns};

mod published;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

const MAX_CURSOR: usize = 512;
const PAGE: u32 = 12;

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid member activity request".into())
}

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            let request: MemberActivityInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.extra.is_empty() {
                return Err(invalid());
            }
            let cursor = match request.cursor {
                Some(text) if (1..=MAX_CURSOR).contains(&text.len()) => {
                    Some(URL_SAFE_NO_PAD.decode(text).map_err(|_| invalid())?)
                }
                None => None,
                _ => return Err(invalid()),
            };
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(|_| XrpcError::AuthRequired)?;
            let result = shard
                .run(List { actor, cursor })
                .await
                .map_err(|_| XrpcError::Internal)??
                .ok_or_else(member_overview::not_supported)?;
            Ok(crate::api::no_store(result))
        }
    })
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(cause: SpaceError) -> XrpcError {
    match cause {
        SpaceError::NotAuthorized | SpaceError::NotFound | SpaceError::Deleted => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "member activity not available".into(),
        },
        _ => XrpcError::Internal,
    }
}

struct List {
    actor: Actor,
    cursor: Option<Vec<u8>>,
}

fn valid_tid(value: &str) -> bool {
    Tid::decode(value).is_ok_and(|tid| tid.to_string() == value)
}

impl Op for List {
    type Output = Option<MemberActivityOutput>;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let actor = self.actor;
        actor.consume(txn).await.map_err(error)?;
        member_overview::require_directory(txn, &actor).await.map_err(error)?;
        let Some(settings) = management::available(txn, &actor.world).await.map_err(error)? else {
            return Ok(None);
        };
        if !settings.members_only {
            return Err(error(SpaceError::NotAuthorized));
        }
        let archived = settings.details.config.and_then(|config| config.archived) == Some(true);
        let roster = spaces::world_space(&actor.world, spaces::MEMBERS).map_err(error)?;
        let info = spaces::info_txn(txn, &roster).await.map_err(error)?;
        if !valid_tid(&info.generation) {
            return Err(XrpcError::Internal);
        }
        let domain = format!("{NSID}/{}/{}/{}", actor.world, actor.member, info.generation);
        let after = self
            .cursor
            .map(|sealed| {
                let bytes = txn
                    .open_application(domain.as_bytes(), &sealed)
                    .map_err(|_| invalid())?;
                String::from_utf8(bytes).map_err(|_| invalid())
            })
            .transpose()?;
        let page = TxnStorage::new(txn, &actor.world)
            .list_records(&roster, SpaceIndex::NSID, after.as_deref(), PAGE, true)
            .await
            .map_err(|_| XrpcError::Internal)?;
        let mut entries = Vec::with_capacity(page.records.len());
        let mut rows = page.records.into_iter().peekable();
        let mut cursor = None;
        let mut remaining = published::PAGE_BUDGET;
        while let Some(row) = rows.next() {
            if let Some(item) = entry(txn, &actor, &row, archived, &mut remaining)
                .await
                .map_err(error)?
            {
                entries.push(item);
            }
            let last = rows.peek().is_none();
            if last && page.cursor.is_none() {
                break;
            }
            if last || remaining == 0 {
                let sealed = txn
                    .seal_application(domain.as_bytes(), row.rkey.as_bytes())
                    .map_err(|_| XrpcError::Internal)?;
                cursor = Some(URL_SAFE_NO_PAD.encode(sealed));
                break;
            }
        }
        actor.check_fresh(txn).await.map_err(error)?;
        Ok(Some(MemberActivityOutput {
            actor: actor.member.to_string(),
            world: actor.world.to_string(),
            entries,
            cursor,
            extra: serde_json::Map::new(),
        }))
    }
}

async fn entry(
    txn: &mut Txn<'_>,
    actor: &Actor,
    row: &RecordRow,
    archived: bool,
    remaining: &mut usize,
) -> Result<Option<Entry>, SpaceError> {
    if row.collection != SpaceIndex::NSID
        || !valid_tid(&row.rkey)
        || atproto_dasl::cid::compute_cid(&row.value).to_string() != row.cid
    {
        return Err(SpaceError::Conflict);
    }
    let mut reference: SpaceIndex = spaces::record_value(row)?;
    let space: SpaceUri = reference.space.parse()?;
    if reference.extra.get("$type").and_then(Value::as_str) != Some(SpaceIndex::NSID)
        || space.space_type.as_str() != spaces::MEMBERS_SCENE
        || space.space_did != actor.world.as_str()
        || space.to_string() != reference.space
        || !valid_tid(space.space_key.as_str())
    {
        return Ok(None);
    }
    let info = match spaces::info_txn(txn, &space).await {
        Ok(info) => info,
        Err(SpaceError::NotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    // The directory is a hint, not a read grant. A service token does not
    // identify an approved client, even when the actor owns the World.
    if info.deleted
        || !info.indexed
        || info.allowed_clients.is_some()
        || info.space != space
        || info.generation != row.rkey
        || !spaces::access::granted_access_txn(txn, &space, actor.member.as_str())
            .await?
            .read
        || spaces::access_txn(txn, &space, None).await?.read
    {
        return Ok(None);
    }
    let label = match reference.extra.remove("motetDirectoryLabel") {
        Some(Value::String(label)) if motet_lexicons::valid_directory_label(&label) => Some(label),
        _ => None,
    };
    let due_at = turns::member_due(txn, actor, &space, archived).await?;
    let latest = published::latest(txn, &actor.world, &info, remaining).await?;
    Ok(Some(Entry {
        scene: space.space_key.to_string(),
        space: reference.space,
        generation: info.generation,
        label,
        latest,
        your_turn: due_at.is_some(),
        due_at,
        extra: serde_json::Map::new(),
    }))
}
