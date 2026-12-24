//! One account's current relationships on this tenor. Page over identities,
//! not matches, so a player with no memberships cannot scan the entire shard.

use std::sync::Arc;

use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_play_listmemberworlds::{
    ListMemberWorldsInput, ListMemberWorldsOutput, NSID, World,
};
use motet_lexicons::at_motet_pilot_play_membership::Entry;
use motet_lexicons::group_opensocial_profile::Profile;
use motet_rules::Did;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use crate::api::{State, no_store, service_actor};
use crate::authorization::{ServiceToken, require_active_world};
use crate::keys::Purpose;
use crate::shard::{Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::world::{self, SceneReadPolicy};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 1024,
};

const PAGE: usize = 16;

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid World directory request".into())
}

pub(crate) async fn handle<R: Send + Sync>(
    state: Arc<State<R>>,
    caller: Caller,
    input: Input,
    members_play: bool,
) -> Result<Response, XrpcError> {
    let token = service_actor(caller, &state.hosting)?;
    let body: ListMemberWorldsInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if !input.params.is_empty() || !body.extra.is_empty() || body.cursor.as_ref().is_some_and(|c| c.len() > 256) {
        return Err(invalid());
    }
    let cursor = body
        .cursor
        .map(|c| URL_SAFE_NO_PAD.decode(c))
        .transpose()
        .map_err(|_| invalid())?;
    let operation = List {
        token,
        cursor,
        members_play,
    };
    let result = state.shard.run(operation).await.map_err(|_| XrpcError::Internal)??;
    Ok(no_store(result))
}

struct List {
    token: ServiceToken,
    cursor: Option<Vec<u8>>,
    members_play: bool,
}

impl Op for List {
    type Output = ListMemberWorldsOutput;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let actor = &self.token.issuer;
        let after = self
            .cursor
            .as_deref()
            .map(|bytes| txn.open_world_cursor(actor, bytes))
            .transpose()
            .map_err(|_| invalid())?;
        consume_player(txn, &self.token).await?;
        let mut ids = txn.world_ids(after.as_ref(), PAGE + 1);
        let mut worlds = Vec::new();
        let mut last = None;
        for did in ids.by_ref().take(PAGE) {
            if let Some(world) = relationship(txn, actor, did, self.members_play)
                .await
                .map_err(|_| XrpcError::Internal)?
            {
                worlds.push(world);
            }
            last = Some(did);
        }
        let cursor = match (ids.next(), last) {
            (Some(_), Some(did)) => {
                Some(URL_SAFE_NO_PAD.encode(txn.seal_world_cursor(actor, did).map_err(|_| XrpcError::Internal)?))
            }
            _ => None,
        };
        Ok(ListMemberWorldsOutput {
            actor: actor.to_string(),
            worlds,
            cursor,
            extra: serde_json::Map::new(),
        })
    }
}

pub(crate) async fn consume_player(txn: &mut Txn<'_>, token: &ServiceToken) -> Result<(), XrpcError> {
    let actor = &token.issuer;
    token.consume(txn).await.map_err(|error| match error {
        SpaceError::NotAuthorized => XrpcError::AuthRequired,
        _ => XrpcError::Internal,
    })?;
    // A hosted World's signing key is not a player identity.
    for key in [keys::world_info(actor), keys::sealed_key(actor, Purpose::Signing)] {
        if txn.get(&key).await.map_err(|_| XrpcError::Internal)?.is_some() {
            return Err(XrpcError::AuthRequired);
        }
    }
    Ok(())
}

pub(crate) async fn invited(txn: &Txn<'_>, did: &Did, actor: &Did) -> Result<bool, SpaceError> {
    let Some(raw) = txn.get(&keys::invitation(did, actor.as_str())).await? else {
        return Ok(false);
    };
    let invitation: Entry = spaces::decode(&raw)?;
    if invitation.member != actor.as_str() {
        return Err(SpaceError::Conflict);
    }
    Ok(true)
}

async fn relationship(txn: &Txn<'_>, actor: &Did, did: &Did, members_play: bool) -> Result<Option<World>, SpaceError> {
    let members_only = match world::scene_read_policy(txn, did).await? {
        SceneReadPolicy::Public => false,
        SceneReadPolicy::MembersOnly if members_play => true,
        SceneReadPolicy::MembersOnly | SceneReadPolicy::Closing(_) => return Ok(None),
    };
    let info = require_active_world(txn, did).await?;
    let roles = spaces::access::roles_txn(txn, did, actor.as_str()).await?;
    let status = if roles.is_empty() {
        if !invited(txn, did, actor).await? {
            return Ok(None);
        }
        "invited"
    } else if members_only && !roles.iter().any(|r| r == spaces::WORLD_MEMBER_ROLE) {
        return Ok(None);
    } else if info.owner == *actor && roles.iter().any(|r| r == spaces::OWNER_ROLE) {
        "owner"
    } else {
        "member"
    };
    Ok(Some(World {
        did: did.to_string(),
        handle: Some(info.handle),
        display_name: public_name(txn, did).await?,
        members_only,
        status: status.into(),
        extra: serde_json::Map::new(),
    }))
}

// Neither an invitation nor membership alone authorizes private profile reads.
pub(crate) async fn public_name(txn: &Txn<'_>, did: &Did) -> Result<Option<String>, SpaceError> {
    let meta = spaces::world_space(did, spaces::META)?;
    let info = spaces::info_txn(txn, &meta).await?;
    if info.deleted
        || info.space != meta
        || info.allowed_clients.is_some()
        || !spaces::access_txn(txn, &meta, None).await?.read
    {
        return Ok(None);
    }
    let Some(row) = spaces::record_txn(txn, &meta, Profile::NSID, "self").await? else {
        return Ok(None);
    };
    let name = spaces::record_value::<Profile>(&row)?.display_name;
    Ok((!name.trim().is_empty() && name.len() <= 640 && !name.chars().any(char::is_control)).then_some(name))
}
