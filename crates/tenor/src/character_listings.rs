//! A public World lists a character by author and record key. Readers still
//! need the live card from that author's repo. Nothing here opens a scene.

use atproto_dasl::Cid;
use atproto_oauth::scopes::RepoAction;
use axum::http::StatusCode;
use chrono::{SecondsFormat, Utc};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_play_managecharacter::{ManageCharacterInput, ManageCharacterOutput, NSID};
use motet_lexicons::at_motet_pilot_worldcharacter::WorldCharacter;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Kind, Method, XrpcError};
use serde_json::{Map, json};

use crate::authorization::{Actor, require_active_world};
use crate::membership::Roster;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::{management, repo, world};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 8192,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            let request: ManageCharacterInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
            if !input.params.is_empty() || !request.valid(actor.member.as_str()) {
                return Err(invalid());
            }
            let result = shard
                .run(Manage { actor, request })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid character listing".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "character listing not allowed".into(),
        },
        SpaceError::Conflict | SpaceError::Repo(repo::RepoError::InvalidSwap | repo::RepoError::RecordNotFound(_)) => {
            XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                name: "Conflict",
                message: "the character listing changed".into(),
            }
        }
        _ => XrpcError::Internal,
    }
}

struct Manage {
    actor: Actor,
    request: ManageCharacterInput,
}

impl Op for Manage {
    type Output = ManageCharacterOutput;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let Self { actor, request } = self;
        actor.consume(txn).await?;
        let world = &actor.world;
        let info = require_active_world(txn, world).await?;
        let add = request.action == "add";
        // Authors may withdraw their own listings even after leaving.
        if actor.member != info.owner
            && (actor.member.as_str() != request.author
                || (add && spaces::access::roles_txn(txn, world, &request.author).await?.is_empty()))
        {
            return Err(SpaceError::NotAuthorized);
        }
        let roster = Roster::public(txn, info).await?;
        roster
            .authorize_listing(txn, if add { RepoAction::Create } else { RepoAction::Delete })
            .await?;
        if !management::current(txn, world).await?.public {
            return Err(SpaceError::NotAuthorized);
        }
        let rkey = request.listing_key();
        let current = txn.get(&keys::repo_record(world, WorldCharacter::NSID, &rkey)).await?;
        let mut listing_cid = current
            .as_deref()
            .map(Cid::from_bytes)
            .transpose()
            .map_err(|_| SpaceError::Conflict)?
            .map(|cid| cid.to_string());
        let receipt = keys::character_listing_operation(world, &actor.member, &request.op);
        let intent = spaces::encode(&request)?;
        if let Some(previous) = txn.get(&receipt).await? {
            // Return current state, never re-add a card the owner removed.
            if previous != intent || add != listing_cid.is_some() {
                return Err(SpaceError::Conflict);
            }
        } else {
            // Archiving stops additions, not an author's or owner's withdrawal.
            if add {
                world::require_writable(txn, world).await?;
            }
            if !add || listing_cid.is_none() {
                let collection = repo::Nsid::new(WorldCharacter::NSID)?;
                let write = if let Some(cid) = &request.swap_record {
                    if listing_cid.as_ref() != Some(cid) {
                        return Err(SpaceError::Conflict);
                    }
                    let swap = Some(cid.parse().map_err(|_| SpaceError::Conflict)?);
                    repo::Write::Delete { collection, rkey, swap }
                } else {
                    let record = repo::record_from_json(&json!({
                        "$type": WorldCharacter::NSID, "author": request.author, "rkey": request.rkey,
                        "createdAt": Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true),
                    }))?;
                    repo::Write::Create {
                        collection,
                        rkey,
                        record,
                    }
                };
                let committed = repo::commit(txn, world, vec![write], None).await?;
                if !add {
                    crate::character_review::card_changed(txn, world, &request.author, &request.rkey).await?;
                }
                let (uri, cid) = committed.results.into_iter().next().ok_or(SpaceError::Conflict)?;
                actor.audit(txn, &format!("{NSID}.{}", request.action), &uri).await?;
                listing_cid = cid.map(|value| value.to_string());
            }
            txn.put(receipt, intent);
        }
        Ok(ManageCharacterOutput {
            world: request.world,
            author: request.author,
            rkey: request.rkey,
            listing_cid,
            extra: Map::new(),
        })
    }
}
