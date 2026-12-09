//! The scene read policy is independent of World identity and its recovery epoch.

use motet_rules::Did;
use motet_xrpc::Caller;
use serde::{Deserialize, Serialize};

use crate::authorization::Actor;
use crate::repo;
use crate::shard::{Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;

pub(super) const MEMBERS_ONLY_V1: &[u8] = b"v1";
const CLOSING_V1: &[u8] = b"closing-v1:";
const PUBLIC_REVISION: u64 = 0;
const CLOSING_REVISION: u64 = PUBLIC_REVISION + 1;

/// The exact service-token intent for the internal start operation. No XRPC is registered.
pub const START_CLOSING: &str = "at.motet.pilot.tenor.startSceneReadCutoff";

#[derive(Debug)]
pub(crate) enum SceneReadPolicy {
    Public,
    MembersOnly,
    Closing(Box<StartedClosing>),
}

/// Durable acknowledgement of a freeze, not confirmation of a privacy switch.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StartedClosing {
    /// A scene-read policy revision, unrelated to the World recovery epoch.
    pub revision: u64,
    /// The public head before any remaining decisions are published.
    pub initial_public_head: repo::Head,
    /// Exclusive shard-wide decision sequence. Only earlier intents can drain.
    pub publication_before: u64,
    op: String,
    actor: Did,
    expected_revision: u64,
}

pub(crate) async fn scene_read_policy(txn: &Txn<'_>, world: &Did) -> Result<SceneReadPolicy, SpaceError> {
    let raw = txn.get(&keys::members_only_scenes(world)).await?;
    Ok(match raw.as_deref() {
        None => SceneReadPolicy::Public,
        Some(MEMBERS_ONLY_V1) => SceneReadPolicy::MembersOnly,
        Some(raw) => {
            let receipt = raw
                .strip_prefix(CLOSING_V1)
                .ok_or_else(|| SpaceError::Invalid("unknown World scene policy version".into()))?;
            let closing: StartedClosing = serde_json::from_slice(receipt)?;
            if closing.revision != CLOSING_REVISION || closing.expected_revision != PUBLIC_REVISION {
                return Err(SpaceError::Invalid("invalid World scene policy revision".into()));
            }
            SceneReadPolicy::Closing(Box::new(closing))
        }
    })
}

/// Freeze new scene decisions in a public World at the expected policy revision.
///
/// The trusted caller supplies the verified service token, not a purported owner DID.
#[derive(Debug)]
pub struct StartClosing {
    actor: Actor,
    op: String,
    expected_revision: u64,
}

impl StartClosing {
    pub fn new(caller: Caller, world: Did, op: String, expected_revision: u64) -> Result<Self, SpaceError> {
        if !matches!(&caller, Caller::Service { lxm, .. } if lxm == START_CLOSING) {
            return Err(SpaceError::NotAuthorized);
        }
        atproto_record::record_key::check_record_key(&op).map_err(|error| SpaceError::Invalid(error.into()))?;
        Ok(Self {
            actor: Actor::from_caller(caller, world)?,
            op,
            expected_revision,
        })
    }
}

impl Op for StartClosing {
    type Output = StartedClosing;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let world = &self.actor.world;
        self.actor.require_role(txn, spaces::OWNER_ROLE).await?;
        self.actor.consume(txn).await?;
        match scene_read_policy(txn, world).await? {
            SceneReadPolicy::Closing(receipt)
                if receipt.op == self.op
                    && receipt.actor == self.actor.member
                    && receipt.expected_revision == self.expected_revision =>
            {
                return Ok(*receipt);
            }
            SceneReadPolicy::Closing(_) | SceneReadPolicy::MembersOnly => return Err(SpaceError::Conflict),
            SceneReadPolicy::Public if self.expected_revision != PUBLIC_REVISION => return Err(SpaceError::Conflict),
            SceneReadPolicy::Public => {}
        }
        if txn.world(world).is_none() {
            return Err(SpaceError::NotFound);
        }
        let head = repo::head_txn(txn, world).await?.ok_or(SpaceError::NotFound)?;
        let publication_before = crate::publication::next_sequence(txn)
            .await
            .map_err(|error| SpaceError::Invalid(format!("cannot establish a publication horizon: {error}")))?;
        let receipt = StartedClosing {
            revision: CLOSING_REVISION,
            op: self.op,
            actor: self.actor.member.clone(),
            expected_revision: self.expected_revision,
            initial_public_head: head,
            publication_before,
        };
        let mut encoded = CLOSING_V1.to_vec();
        serde_json::to_writer(&mut encoded, &receipt)?;
        txn.put(keys::members_only_scenes(world), encoded.into());
        self.actor.audit(txn, START_CLOSING, &format!("at://{world}")).await?;
        Ok(receipt)
    }
}
