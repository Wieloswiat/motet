//! A World member can see the shared table, not the owner's settings snapshot.

use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_memberoverview::{MemberOverviewInput, MemberOverviewOutput, NSID};
use motet_lexicons::at_motet_pilot_worlddefs::Details;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use crate::authorization::{Actor, require_active_world};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::{management, reader_access};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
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
            let invalid = || XrpcError::InvalidRequest("expected one World".into());
            let request: MemberOverviewInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.extra.is_empty() {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(|_| XrpcError::AuthRequired)?;
            let result = shard
                .run(Overview(actor))
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(|cause| match cause {
                    SpaceError::NotAuthorized => XrpcError::Protocol {
                        status: StatusCode::FORBIDDEN,
                        name: "Forbidden",
                        message: "member overview not available".into(),
                    },
                    SpaceError::NotFound => XrpcError::NotFound,
                    _ => XrpcError::Internal,
                })?
                .ok_or_else(not_supported)?;
            Ok(crate::api::no_store(result))
        }
    })
}

pub(crate) fn not_supported() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::NOT_IMPLEMENTED,
        name: "NotSupported",
        message: "member table not supported".into(),
    }
}

/// The verified settings are for decisions on the shard. Only `Overview`
/// may return a filtered copy to the reading member.
pub(crate) struct Table {
    pub(crate) details: Details,
    pub(crate) owner: bool,
}

pub(crate) async fn table(txn: &Txn<'_>, actor: &Actor) -> Result<Table, SpaceError> {
    available_table(txn, actor).await?.ok_or(SpaceError::NotAuthorized)
}

async fn available_table(txn: &Txn<'_>, actor: &Actor) -> Result<Option<Table>, SpaceError> {
    let roles = require_directory(txn, actor).await?;
    let info = require_active_world(txn, &actor.world).await?;
    let owner = info.owner == actor.member && roles.iter().any(|role| role == spaces::OWNER_ROLE);
    let Some(settings) = management::available(txn, &actor.world).await? else {
        return Ok(None);
    };
    if !settings.members_only {
        return Err(SpaceError::NotAuthorized);
    }
    Ok(Some(Table {
        details: settings.details,
        owner,
    }))
}

pub(crate) async fn require_directory(txn: &Txn<'_>, actor: &Actor) -> Result<Vec<String>, SpaceError> {
    if !reader_access::eligible_reader(txn, &actor.world, &actor.member).await? {
        return Err(SpaceError::NotAuthorized);
    }
    reader_roles(txn, &actor.world, actor.member.as_str())
        .await?
        .ok_or(SpaceError::NotAuthorized)
}

pub(crate) async fn reader_roles(txn: &Txn<'_>, world: &Did, member: &str) -> Result<Option<Vec<String>>, SpaceError> {
    let roles = spaces::access::roles_txn(txn, world, member).await?;
    let roster = spaces::world_space(world, spaces::MEMBERS)?;
    if member == world.as_str()
        || !roles.iter().any(|r| r == spaces::WORLD_MEMBER_ROLE)
        || !spaces::access::granted_access_txn(txn, &roster, member).await?.read
    {
        return Ok(None);
    }
    Ok(Some(roles))
}

struct Overview(Actor);

impl Op for Overview {
    type Output = Option<MemberOverviewOutput>;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let actor = self.0;
        actor.consume(txn).await?;
        let Some(Table { details, owner }) = available_table(txn, &actor).await? else {
            return Ok(None);
        };
        let archived = details.config.as_ref().and_then(|config| config.archived) == Some(true);
        let duties = crate::gm_roles::duties(txn, &actor).await?;
        Ok(Some(MemberOverviewOutput {
            converted: crate::world::converted(txn, &actor.world).await?.then_some(true),
            duties: (!duties.is_empty()).then(|| duties.into_iter().map(|duty| duty.as_str().to_owned()).collect()),
            actor: actor.member.to_string(),
            world: actor.world.to_string(),
            archived,
            owner,
            details: details.member_overview(),
            extra: serde_json::Map::new(),
        }))
    }
}
