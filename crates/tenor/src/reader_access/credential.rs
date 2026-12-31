//! Hosted scene reader verdict for a directly delegated, app-attested credential.

use std::sync::Arc;

use atproto_identity::resolve::{InputType, parse_input};
use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use axum::Json;
use axum::response::IntoResponse;
use motet_lexicons::at_motet_pilot_space_membersscene::NSID as MEMBERS_SCENE;
use motet_lexicons::at_motet_pilot_tenor_checkmembersscenereader::{CheckMembersSceneReaderOutput, NSID};
use motet_rules::Did;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Kind, Method, XrpcError};
use serde::Deserialize;

use super::{MAX_SPACE_URI_BYTES, check_space_info, eligible_reader, explicit_generation};
use crate::invited::Players;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::SpaceError;
use crate::spaces::credentials::{self, CredentialError, VerifiedCredential};
use crate::world;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::SpaceCredential,
    max_body: 4096,
};

pub(crate) fn is_method(nsid: &str) -> bool {
    nsid == NSID
}

pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    players: Option<Arc<Players>>,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, _, input| {
        let shard = shard.clone();
        let players = players.clone();
        async move {
            check(&shard, input, players.as_deref())
                .await
                .map(|output| Json(output).into_response())
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    space: String,
    reader: String,
}

async fn check(
    shard: &Handle,
    input: Input,
    players: Option<&Players>,
) -> Result<CheckMembersSceneReaderOutput, XrpcError> {
    let invalid = || XrpcError::InvalidRequest("expected canonical scene Space and reader in the body".into());
    if !input.params.is_empty() {
        return Err(invalid());
    }
    let request: Request = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if request.space.len() > MAX_SPACE_URI_BYTES || request.reader.len() > 2048 {
        return Err(invalid());
    }
    let space: SpaceUri = request.space.parse().map_err(|_| invalid())?;
    if space.to_string() != request.space
        || space.space_type.as_str() != MEMBERS_SCENE
        || !canonical_tid(space.space_key.as_str())
        || !matches!(parse_input(&space.space_did), Ok(InputType::Plc(did)) if did == space.space_did)
        || !matches!(parse_input(&request.reader), Ok(InputType::Plc(did) | InputType::Web(did)) if did == request.reader)
    {
        return Err(invalid());
    }
    let world = Did::new(&space.space_did);
    let credential = credentials::verify_http(shard.reader(), &input.headers, &space, &world)
        .await
        .map_err(|error| refusal(&error))?;
    if let Some(players) = players {
        players.check(&request.reader).await.map_err(|error| match error {
            XrpcError::AuthRequired => XrpcError::NotFound,
            other => other,
        })?;
    }
    shard
        .run(Check {
            credential,
            reader: Did::new(&request.reader),
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|error| refusal(&error))?
        .ok_or(XrpcError::NotFound)
}

fn canonical_tid(value: &str) -> bool {
    matches!(Tid::decode(value), Ok(tid) if tid.encode() == value)
}

fn refusal(error: &CredentialError) -> XrpcError {
    match error {
        CredentialError::Space(error)
            if !matches!(
                error,
                SpaceError::NotFound | SpaceError::NotAuthorized | SpaceError::Deleted
            ) =>
        {
            unavailable()
        }
        _ => XrpcError::NotFound,
    }
}

fn unavailable() -> XrpcError {
    tracing::error!("could not check a hosted scene reader");
    XrpcError::Internal
}

struct Check {
    credential: VerifiedCredential,
    reader: Did,
}

impl Op for Check {
    type Output = Option<CheckMembersSceneReaderOutput>;
    type Error = CredentialError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, CredentialError> {
        let Some(info) = credentials::recheck_direct_app_reader(txn, &self.credential, &self.reader).await? else {
            return Ok(None);
        };
        let space = self.credential.space();
        if !eligible_reader(txn, self.credential.audience(), &self.reader).await? {
            return Ok(None);
        }
        check_space_info(space, &info)?;
        if !canonical_tid(&info.generation) {
            return Err(SpaceError::Invalid("noncanonical Space generation".into()).into());
        }
        // The default public grant is not the reader's explicit current role.
        let Some(generation) = explicit_generation(txn, info, &self.reader).await? else {
            return Ok(None);
        };
        let archived = world::archived(txn, self.credential.audience())
            .await
            .map_err(SpaceError::from)?;
        Ok(Some(CheckMembersSceneReaderOutput {
            generation,
            archived: archived.then_some(true),
            suspended: txn
                .world(self.credential.audience())
                .map(|rules| rules.is_suspended(&self.reader)),
            extra: serde_json::Map::new(),
        }))
    }
}
