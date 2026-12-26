//! Check a member grant without minting a credential or authorizing a response with data.

use std::fmt::Display;

use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use axum::Json;
use axum::http::{HeaderValue, header};
use axum::response::IntoResponse;
use motet_lexicons::at_motet_pilot_tenor_checkreaderaccess::{CheckReaderAccessOutput, NSID};
use motet_rules::Did;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use crate::authorization::Actor;
use crate::keys::Purpose;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError, SpaceInfo};
use crate::store::keys;
use crate::world::{Status, WorldInfo};

mod credential;

pub(crate) use credential::{is_method as is_credential_method, register as register_credential};

const MAX_SPACE_URI_BYTES: usize = 1024;
const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Query,
    access: Access::Service,
    max_body: 0,
};

pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            let mut response = match check(&shard, caller, input).await {
                Ok(output) => Json(output).into_response(),
                Err(error) => error.into_response(),
            };
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
            Ok(response)
        }
    })
}

async fn check(shard: &Handle, caller: Caller, input: Input) -> Result<CheckReaderAccessOutput, XrpcError> {
    let invalid = || XrpcError::InvalidRequest("expected exactly one canonical Space URI".into());
    let [(name, value)] = input.params.as_slice() else {
        return Err(invalid());
    };
    if name != "space" || value.len() > MAX_SPACE_URI_BYTES {
        return Err(invalid());
    }
    let space = SpaceUri::parse(value).map_err(|_| invalid())?;
    if space.to_string() != *value {
        return Err(invalid());
    }
    let actor = Actor::from_caller(caller, Did::new(&space.space_did)).map_err(|_| XrpcError::AuthRequired)?;
    let result = shard.run(Check { actor, space }).await.map_err(internal)?;
    let generation = match result {
        Ok(result) => result.ok_or(XrpcError::NotFound)?,
        Err(SpaceError::NotAuthorized) => return Err(XrpcError::AuthRequired),
        Err(error) => return Err(internal(error)),
    };
    Ok(CheckReaderAccessOutput {
        generation,
        extra: serde_json::Map::new(),
    })
}

fn internal(error: impl Display) -> XrpcError {
    tracing::error!(%error, "reader access check failed");
    XrpcError::Internal
}

struct Check {
    actor: Actor,
    space: SpaceUri,
}

impl Check {
    async fn current_generation(&self, txn: &Txn<'_>) -> Result<Option<String>, SpaceError> {
        if !eligible_reader(txn, &self.actor.world, &self.actor.member).await? {
            return Ok(None);
        }
        let info = match spaces::info_txn(txn, &self.space).await {
            Ok(info) => info,
            Err(SpaceError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        check_space_info(&self.space, &info)?;
        // A service token proves the member, not the client. Never turn a
        // private read grant into an app-policy bypass or an anonymous grant.
        if info.deleted || info.allowed_clients.is_some() {
            return Ok(None);
        }
        explicit_generation(txn, info, &self.actor.member).await
    }
}

pub(crate) async fn eligible_reader(txn: &Txn<'_>, world: &Did, member: &Did) -> Result<bool, SpaceError> {
    let Some(raw) = txn.get(&keys::world_info(world)).await? else {
        return Ok(false);
    };
    let info: WorldInfo = serde_json::from_slice(&raw)?;
    if info.did != *world {
        return Err(SpaceError::Invalid("World identity does not match stored key".into()));
    }
    Ok(info.status == Status::Active
        && member != world
        && txn.get(&keys::world_info(member)).await?.is_none()
        && txn.get(&keys::sealed_key(member, Purpose::Signing)).await?.is_none())
}

fn check_space_info(space: &SpaceUri, info: &SpaceInfo) -> Result<(), SpaceError> {
    if info.space != *space || Tid::decode(&info.generation).is_err() {
        return Err(SpaceError::Invalid(
            "stored Space identity or generation is invalid".into(),
        ));
    }
    Ok(())
}

async fn explicit_generation(txn: &Txn<'_>, info: SpaceInfo, member: &Did) -> Result<Option<String>, SpaceError> {
    let access = spaces::access::granted_access_txn(txn, &info.space, member.as_str()).await?;
    Ok(access.read.then_some(info.generation))
}

impl Op for Check {
    type Output = Option<String>;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        // Read role grants and the Space generation in one shard view. An
        // earlier mutation in the batch must be visible to this check.
        let generation = self.current_generation(txn).await?;
        self.actor.check_fresh(txn).await?;
        Ok(generation)
    }
}
