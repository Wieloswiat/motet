//! Publish lore as the World. Its live public tree, not the AppView's
//! possibly older copy, decides whether a move or deletion is safe.

use atproto_dasl::Cid;
use atproto_oauth::scopes::RepoAction;
use atproto_record::{datetime::Datetime, tid::Tid};
use axum::http::StatusCode;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_loredefs::{Changed, Content};
use motet_lexicons::at_motet_pilot_page::Page;
use motet_lexicons::at_motet_pilot_play_editlore::{EditLoreInput, NSID};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use sha2::{Digest as _, Sha256};

use crate::authorization::{Actor, require_active_world};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::{management, repo};

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 128 * 1024,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            let request: EditLoreInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.valid() {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(request.world.as_str())).map_err(error)?;
            let reply = shard
                .run(Edit { actor, request })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(reply))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid lore request".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "public lore editing not allowed".into(),
        },
        SpaceError::Conflict | SpaceError::Repo(repo::RepoError::InvalidSwap | repo::RepoError::RecordNotFound(_)) => {
            XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                name: "Conflict",
                message: "the page changed or the edit would break the lore tree".into(),
            }
        }
        SpaceError::Repo(repo::RepoError::InvalidRecord(_)) => invalid(),
        _ => XrpcError::Internal,
    }
}

struct Edit {
    actor: Actor,
    request: EditLoreInput,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    intent: [u8; 32],
    changed: Changed,
}

impl Op for Edit {
    type Output = Changed;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Changed, SpaceError> {
        let Self { actor, request } = self;
        let world = &actor.world;
        // A status token is also valid for an edit. Spend it before replying.
        actor.consume(txn).await?;
        let info = require_active_world(txn, world).await?;
        let role = if info.owner == actor.member {
            spaces::OWNER_ROLE
        } else {
            spaces::GM_ROLE
        };
        actor.require_role(txn, role).await?;
        let policy = actor.policy(txn).await?;
        policy.rpc(NSID)?;
        match request.action.as_str() {
            "create" => policy.typed_repo(Page::NSID, RepoAction::Create)?,
            "save" => policy.typed_repo(Page::NSID, RepoAction::Update)?,
            "delete" => policy.typed_repo(Page::NSID, RepoAction::Delete)?,
            "status" => {
                for action in [RepoAction::Create, RepoAction::Update, RepoAction::Delete] {
                    policy.typed_repo(Page::NSID, action)?;
                }
            }
            _ => return Err(SpaceError::NotAuthorized),
        }
        // This verifies the declaration, current meta access and scene policy.
        if !management::current(txn, world).await?.public {
            return Err(SpaceError::NotAuthorized);
        }
        let Some(op) = &request.op else {
            return Ok(Changed {
                can_edit: !crate::world::archived(txn, world).await?,
                page: None,
                cid: None,
                extra: Map::new(),
            });
        };
        let key = keys::lore_operation(world, &actor.member, op);
        let intent: [u8; 32] = Sha256::digest(serde_json::to_vec(&request)?).into();
        if let Some(raw) = txn.get(&key).await? {
            let prior: Receipt = spaces::decode(&raw)?;
            if prior.intent != intent {
                return Err(SpaceError::Conflict);
            }
            return Ok(prior.changed);
        }
        crate::world::require_writable(txn, world).await?;
        let page = request.page.unwrap_or_else(|| Tid::new().to_string());
        let swap = request
            .swap_record
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|_| SpaceError::Conflict)?;
        let write = prepare(txn, world, &page, swap, request.content.as_ref()).await?;
        let committed = repo::commit(txn, world, vec![write], None).await?;
        let (uri, cid) = committed.results.into_iter().next().ok_or(SpaceError::Conflict)?;
        actor.audit(txn, NSID, &uri).await?;
        let receipt = Receipt {
            intent,
            changed: Changed {
                can_edit: true,
                page: Some(page),
                cid: cid.map(|c| c.to_string()),
                extra: Map::new(),
            },
        };
        txn.put(key, spaces::encode(&receipt)?);
        Ok(receipt.changed)
    }
}

async fn prepare(
    txn: &Txn<'_>,
    world: &Did,
    key: &str,
    swap: Option<Cid>,
    content: Option<&Content>,
) -> Result<repo::Write, SpaceError> {
    let collection = repo::Nsid::new(Page::NSID)?;
    let rkey = key.to_owned();
    let Some(content) = content else {
        // Never orphan a child or silently rewrite another page's links.
        let prefix = keys::repo_records(world, Some(Page::NSID));
        let pages = txn.scan(&prefix, Page::MAX_PAGES + 1).await?;
        if pages.len() > Page::MAX_PAGES {
            return Err(SpaceError::Conflict);
        }
        for (_, cid) in pages {
            let page = load(txn, world, &cid).await?;
            if page.parent.as_deref() == Some(key) || page.links.contains(&rkey) {
                return Err(SpaceError::Conflict);
            }
        }
        return Ok(repo::Write::Delete { collection, rkey, swap });
    };
    if swap.is_none()
        && txn
            .scan(&keys::repo_records(world, Some(Page::NSID)), Page::MAX_PAGES)
            .await?
            .len()
            >= Page::MAX_PAGES
    {
        return Err(SpaceError::Conflict);
    }
    for link in &content.links {
        if link == key || txn.get(&keys::repo_record(world, Page::NSID, link)).await?.is_none() {
            return Err(SpaceError::Conflict);
        }
    }
    check_parent(txn, world, key, content.parent.as_deref()).await?;
    // Even restoring old content must yield a fresh CID for the next editor.
    let record = repo::record_from_json(&json!({
        "$type": Page::NSID, "content": content,
        "revision": Tid::new().to_string(), "updatedAt": Datetime::now().into_string(),
    }))?;
    Ok(match swap {
        None => repo::Write::Create {
            collection,
            rkey,
            record,
        },
        Some(_) => repo::Write::Update {
            collection,
            rkey,
            record,
            swap,
        },
    })
}

async fn check_parent(txn: &Txn<'_>, world: &Did, key: &str, parent: Option<&str>) -> Result<(), SpaceError> {
    let mut next = parent.map(str::to_owned);
    for _ in 0..Page::MAX_PAGES {
        let Some(ancestor) = next else { return Ok(()) };
        if ancestor == key {
            return Err(SpaceError::Conflict);
        }
        let cid = txn
            .get(&keys::repo_record(world, Page::NSID, &ancestor))
            .await?
            .ok_or(SpaceError::Conflict)?;
        next = load(txn, world, &cid).await?.parent;
    }
    Err(SpaceError::Conflict)
}

async fn load(txn: &Txn<'_>, world: &Did, cid: &[u8]) -> Result<Content, SpaceError> {
    let raw = txn.get(&keys::block(world, cid)).await?.ok_or(SpaceError::Conflict)?;
    let page: Page = atproto_dasl::from_slice(&raw).map_err(|_| SpaceError::Conflict)?;
    if !page.valid() {
        return Err(SpaceError::Conflict);
    }
    Ok(page.content)
}
