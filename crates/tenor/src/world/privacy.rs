//! The scene read policy is independent of World identity and its recovery epoch.

use atproto_record::tid::Tid;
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
const CONVERSION_V1: &[u8] = b"conversion-v1:";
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
    pub(crate) op: String,
    pub(crate) actor: Did,
    expected_revision: u64,
}

/// A conversion owns its cutoff. An older standalone cutoff cannot be resumed
/// as a conversion: it has neither staged settings nor a verified roster.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Conversion {
    pub(crate) world: Did,
    pub(crate) cutoff: StartedClosing,
    pub(crate) settings_revision: String,
    pub(crate) members_revision: String,
    pub(crate) activation: Option<Activation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Activation {
    pub(crate) final_cid: String,
    /// Members get a current snapshot, never the older roster operations.
    pub(crate) roster_since: String,
}

impl Conversion {
    pub(crate) fn save(&self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let mut encoded = CONVERSION_V1.to_vec();
        serde_json::to_writer(&mut encoded, self)?;
        txn.put(keys::members_only_scenes(&self.world), encoded.into());
        Ok(())
    }

    fn decode(world: &Did, raw: &[u8]) -> Result<Self, SpaceError> {
        let raw = raw.strip_prefix(CONVERSION_V1).ok_or(SpaceError::Conflict)?;
        let receipt: Self = serde_json::from_slice(raw)?;
        if receipt.world != *world
            || receipt.cutoff.revision != CLOSING_REVISION
            || receipt.cutoff.expected_revision != PUBLIC_REVISION
            || receipt.settings_revision.len() != 43
            || Tid::decode(&receipt.cutoff.op).is_err()
            || Tid::decode(&receipt.members_revision).is_err()
            || receipt.activation.as_ref().is_some_and(|active| {
                active.final_cid.parse::<atproto_dasl::Cid>().is_err()
                    || Tid::decode(&active.roster_since).is_err()
                    || active.roster_since <= receipt.members_revision
            })
        {
            return Err(SpaceError::Conflict);
        }
        Ok(receipt)
    }
}

pub(crate) async fn conversion(txn: &Txn<'_>, world: &Did) -> Result<Option<Conversion>, SpaceError> {
    let raw = txn.get(&keys::members_only_scenes(world)).await?;
    match raw.as_deref() {
        None | Some(MEMBERS_ONLY_V1) => Ok(None),
        Some(value) if value.starts_with(CLOSING_V1) => Ok(None),
        Some(value) => Conversion::decode(world, value).map(Some),
    }
}

pub(crate) async fn converted(txn: &Txn<'_>, world: &Did) -> Result<bool, SpaceError> {
    Ok(conversion(txn, world)
        .await?
        .is_some_and(|receipt| receipt.activation.is_some()))
}

impl StartedClosing {
    pub(crate) async fn capture(txn: &Txn<'_>, actor: &Actor, op: String) -> Result<Self, SpaceError> {
        let world = &actor.world;
        if txn.world(world).is_none() {
            return Err(SpaceError::NotFound);
        }
        let head = repo::head_txn(txn, world).await?.ok_or(SpaceError::NotFound)?;
        let publication_before = crate::publication::next_sequence(txn)
            .await
            .map_err(|error| SpaceError::Invalid(format!("cannot establish a publication horizon: {error}")))?;
        Ok(Self {
            revision: CLOSING_REVISION,
            op,
            actor: actor.member.clone(),
            expected_revision: PUBLIC_REVISION,
            initial_public_head: head,
            publication_before,
        })
    }
}

pub(crate) async fn scene_read_policy(txn: &Txn<'_>, world: &Did) -> Result<SceneReadPolicy, SpaceError> {
    let raw = txn.get(&keys::members_only_scenes(world)).await?;
    Ok(match raw.as_deref() {
        None => SceneReadPolicy::Public,
        Some(MEMBERS_ONLY_V1) => SceneReadPolicy::MembersOnly,
        Some(raw) if raw.starts_with(CONVERSION_V1) => {
            let receipt = Conversion::decode(world, raw)?;
            if receipt.activation.is_some() {
                SceneReadPolicy::MembersOnly
            } else {
                SceneReadPolicy::Closing(Box::new(receipt.cutoff))
            }
        }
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
        let receipt = StartedClosing::capture(txn, &self.actor, self.op).await?;
        let mut encoded = CLOSING_V1.to_vec();
        serde_json::to_writer(&mut encoded, &receipt)?;
        txn.put(keys::members_only_scenes(world), encoded.into());
        self.actor.audit(txn, START_CLOSING, &format!("at://{world}")).await?;
        Ok(receipt)
    }
}
