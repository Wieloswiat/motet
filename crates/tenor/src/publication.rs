//! Publish durable rules decisions as World records.
//!
//! Each decision captures its audience and a shard sequence in the same log
//! operation. The audience never follows later scene moves or Space recreation.
//! Publication, its receipt and queue removal form another atomic operation.
//! Operation identities deduplicate retries without suppressing accepted edits
//! that return to earlier bytes. Per-post predecessor receipts preserve history
//! order even when an earlier publication fails.

use std::time::Duration;

use atproto_record::{datetime::Datetime, tid::Tid};
use atproto_space::{RecordUri, SpaceUri};
use bytes::Bytes;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_admission::{Admission as AdmissionRecord, Place};
use motet_lexicons::at_motet_pilot_closing::Closing;
use motet_lexicons::at_motet_pilot_dicedefs::{Request as RollRequest, Result as RollResult};
use motet_lexicons::at_motet_pilot_scene::Scene;
use motet_lexicons::com_atproto_repo_strongref::StrongRef;
use motet_rules::world::{Admission, Outcome};
use motet_rules::{Cid, Did, OperationId};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::task::JoinHandle;

use crate::repo::{self, RepoError};
use crate::shard::{Handle, Op, SubmitError, Txn, TxnError};
use crate::spaces::{self, SpaceError, SpaceInfo, SpaceWrite};
use crate::store::{ReadError, keys};

/// Queue failure aborts the enclosing rules operation before acknowledgement.
#[derive(Debug, Error)]
pub enum QueueError {
    #[error(transparent)]
    Transaction(#[from] TxnError),
    #[error(transparent)]
    Space(#[from] SpaceError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("a roll requires a new post in the same audience")]
    InvalidRoll,
    #[error("the post roll could not be drawn")]
    RollFailed,
    #[error("invalid publication queue state: {0}")]
    State(&'static str),
}

#[derive(Debug, Error)]
pub enum PublicationError {
    #[error("the scene had no unique audience when the post was admitted")]
    UnknownAudience,
    #[error("the admission's Space generation is no longer live")]
    StaleAudience,
    #[error("the post's preceding decision has not been published")]
    PredecessorUnpublished,
    #[error("the rules position or authority revision exceeds the lexicon integer range")]
    IntegerRange,
    #[error("invalid private publication state: {0}")]
    Invariant(&'static str),
    #[error(transparent)]
    Transaction(#[from] TxnError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Submit(#[from] SubmitError),
    #[error(transparent)]
    Repo(#[from] RepoError),
    #[error(transparent)]
    Space(#[from] SpaceError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Queue(#[from] QueueError),
}

impl PublicationError {
    // Queue payloads can be private even when corruption makes their audience
    // unreadable. Never format the underlying errors in publication logs.
    pub(crate) const fn diagnostic(&self) -> &'static str {
        match self {
            Self::UnknownAudience => "unknown_audience",
            Self::Queue(QueueError::InvalidRoll | QueueError::RollFailed) => "roll",
            Self::StaleAudience => "stale_audience",
            Self::PredecessorUnpublished => "predecessor_unpublished",
            Self::IntegerRange | Self::Invariant(_) | Self::Queue(QueueError::State(_)) => "invalid_state",
            Self::Json(_) | Self::Queue(QueueError::Json(_)) => "invalid_record",
            Self::Transaction(_) | Self::Read(_) | Self::Queue(QueueError::Transaction(_)) => "storage",
            Self::Submit(_) => "writer",
            Self::Repo(_) | Self::Space(_) | Self::Queue(QueueError::Space(_)) => "record_write",
        }
    }
}

/// The audience at admission time; unknown locations never default to public.
#[derive(Debug, Deserialize, Serialize)]
pub enum Destination {
    Public,
    Space { uri: SpaceUri, generation: String },
    Unknown,
}

#[derive(Deserialize)]
struct Intent {
    sequence: u64,
    world: Did,
    admission: Admission,
    previous_admission: Option<StrongRef>,
    #[serde(default)]
    roll: Option<RollResult>,
    npc_grant: Option<String>,
    roll_prompt: Option<String>,
    closing: bool,
    previous: Option<u64>,
    destination: Destination,
}

/// The immutable record address and decision-time destination.
#[derive(Debug, Deserialize, Serialize)]
pub struct Receipt {
    pub rkey: String,
    pub record: StrongRef,
    pub destination: Destination,
}

fn sequence(value: &[u8]) -> Result<u64, QueueError> {
    Ok(u64::from_be_bytes(
        value
            .try_into()
            .map_err(|_| QueueError::State("sequence is not a u64"))?,
    ))
}

pub(crate) async fn next_sequence(txn: &Txn<'_>) -> Result<u64, QueueError> {
    txn.get(keys::PUBLICATION_SEQ)
        .await?
        .map_or(Ok(0), |raw| sequence(&raw))
}

// An edit or even a closing followed by recreation cannot grant a reroll
// or spend another turn. Recheck roll audiences at publication too.
fn first_in_audience(admission: &Admission, destination: &Destination, previous: Option<u64>, closing: bool) -> bool {
    if closing || previous.is_some() || admission.replaces.is_some() {
        return false;
    }
    let author_post = admission.post.uri.as_str();
    match destination {
        Destination::Public => author_post.starts_with("at://"),
        Destination::Space { uri, .. } => RecordUri::parse(author_post).is_ok_and(|post| post.space == *uri),
        Destination::Unknown => false,
    }
}

/// The latest decision may have changed while the author’s PDS was being read.
/// Never fall back to an older publication when the latest is still queued.
pub(crate) async fn current_public_admission(
    txn: &Txn<'_>,
    world: &Did,
    post: &motet_rules::RecordUri,
    previous: &motet_rules::StrongRef,
) -> Result<bool, QueueError> {
    let Some(latest) = txn.get(&keys::publication_latest(world, post)).await? else {
        return Ok(false);
    };
    let Some(value) = txn.get(&keys::publication(sequence(&latest)?)).await? else {
        return Ok(false);
    };
    let receipt: Receipt = serde_json::from_slice(&value)?;
    if !matches!(receipt.destination, Destination::Public)
        || receipt.record.uri != previous.uri.as_str()
        || receipt.record.cid != previous.cid.as_str()
        || receipt.record.uri != format!("at://{world}/{}/{}", AdmissionRecord::NSID, receipt.rkey)
    {
        return Ok(false);
    }
    let index = txn
        .get(&keys::repo_record(world, AdmissionRecord::NSID, &receipt.rkey))
        .await?;
    Ok(index
        .is_some_and(|raw| atproto_dasl::Cid::from_bytes(&raw).is_ok_and(|cid| cid.to_string() == receipt.record.cid)))
}

/// Only the first admission can spend a prompt or a turn. Record the
/// assignment ID, not another copy of the owner's card or its name.
#[derive(Default)]
pub(crate) struct PostEffects {
    pub(crate) in_character: bool,
    pub(crate) roll: Option<RollRequest>,
    pub(crate) npc_grant: Option<String>,
    pub(crate) roll_prompt: Option<String>,
}

/// Capture the decision identity and audience while the command owns the writer.
/// The operation's effects are logged, so replay never re-resolves the audience.
pub(crate) async fn enqueue(
    txn: &mut Txn<'_>,
    world: &Did,
    operation: &OperationId,
    outcome: &Outcome,
    effects: PostEffects,
) -> Result<(), QueueError> {
    #[derive(Serialize)]
    struct Pending<'a> {
        sequence: u64,
        world: &'a Did,
        admission: &'a Admission,
        #[serde(skip_serializing_if = "Option::is_none")]
        previous_admission: Option<&'a motet_rules::StrongRef>,
        #[serde(skip_serializing_if = "Option::is_none")]
        roll: Option<RollResult>,
        #[serde(skip_serializing_if = "Option::is_none")]
        npc_grant: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        roll_prompt: Option<String>,
        closing: bool,
        previous: Option<u64>,
        destination: &'a Destination,
    }
    let (admission, closing) = match outcome {
        Outcome::Admitted(admission) => (admission, false),
        Outcome::Closed(admission) => (admission, true),
        _ => return Ok(()),
    };
    let operation_key = keys::publication_operation(world, operation);
    if txn.get(&operation_key).await?.is_some() {
        return Ok(());
    }
    let latest = keys::publication_latest(world, &admission.post.uri);
    let previous = txn.get(&latest).await?.map(|raw| sequence(&raw)).transpose()?;
    let destination = if closing {
        prior_destination(
            txn,
            previous.ok_or(QueueError::State("closing has no admission decision"))?,
        )
        .await?
    } else if admission.post.uri.as_str().starts_with("at:space/") {
        private_destination(txn, world, admission).await?
    } else {
        destination(txn, world, admission.scene.as_str()).await?
    };
    let first = first_in_audience(admission, &destination, previous, closing);
    if effects.npc_grant.is_some() && (!first || !effects.in_character) {
        return Err(QueueError::State("invalid NPC placement"));
    }
    if (!first && effects.roll.is_some()) || (effects.roll_prompt.is_some() && effects.roll.is_none()) {
        return Err(QueueError::InvalidRoll);
    }
    let roll = effects
        .roll
        .as_ref()
        .map(|request| crate::dice::roll_post(request).ok_or(QueueError::RollFailed))
        .transpose()?;
    if let Some(prompt) = &effects.roll_prompt {
        crate::scene_tools::consume_prompt(txn, world, &admission.scene, &admission.author, prompt).await?;
    }
    if effects.in_character && first {
        crate::turns::admitted(txn, world, admission, &destination).await?;
    }
    let next = next_sequence(txn).await?;
    let following = next
        .checked_add(1)
        .ok_or(QueueError::State("decision sequence exhausted"))?;
    let value = serde_json::to_vec(&Pending {
        sequence: next,
        world,
        admission,
        previous_admission: txn.world(world).and_then(|state| state.edit_predecessor(operation)),
        roll,
        npc_grant: effects.npc_grant,
        roll_prompt: effects.roll_prompt,
        closing,
        previous,
        destination: &destination,
    })?;
    let encoded = Bytes::copy_from_slice(&next.to_be_bytes());
    txn.put(keys::publication_queue(next), value.into());
    txn.put(operation_key, encoded.clone());
    txn.put(latest, encoded);
    txn.put(
        keys::PUBLICATION_SEQ.to_vec(),
        Bytes::copy_from_slice(&following.to_be_bytes()),
    );
    Ok(())
}

/// Every queued public decision will add one more record to the frozen set.
/// The queue is shard-wide. Never declare a World drained from a partial scan.
pub(crate) async fn pending_public(txn: &Txn<'_>, world: &Did, before: u64) -> Result<usize, SpaceError> {
    const MAX_QUEUE: usize = 4096;
    let rows = txn.scan(keys::PUBLICATIONS, MAX_QUEUE + 1).await?;
    if rows.len() > MAX_QUEUE || next_sequence(txn).await.map_err(|_| SpaceError::Conflict)? < before {
        return Err(SpaceError::Conflict);
    }
    let mut pending = 0;
    for (key, value) in rows {
        let intent: Intent = serde_json::from_slice(&value)?;
        if intent.world != *world {
            continue;
        }
        if intent.sequence >= before
            || key.as_ref() != keys::publication_queue(intent.sequence)
            || !matches!(intent.destination, Destination::Public)
        {
            return Err(SpaceError::Conflict);
        }
        crate::conversion::check_pending(txn, world, &intent.admission).await?;
        pending += 1;
    }
    Ok(pending)
}

/// Drop a deleted World's unpublished decisions.
pub(crate) async fn discard(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    #[derive(Deserialize)]
    struct Target {
        world: Did,
    }
    for (key, value) in txn.scan(keys::PUBLICATIONS, usize::MAX).await? {
        if serde_json::from_slice::<Target>(&value)?.world == *world {
            txn.delete(key.into());
        }
    }
    Ok(())
}

async fn prior_destination(txn: &Txn<'_>, previous: u64) -> Result<Destination, QueueError> {
    if let Some(value) = txn.get(&keys::publication(previous)).await? {
        return Ok(serde_json::from_slice::<Receipt>(&value)?.destination);
    }
    let value = txn
        .get(&keys::publication_queue(previous))
        .await?
        .ok_or(QueueError::State("preceding admission has neither intent nor receipt"))?;
    Ok(serde_json::from_slice::<Intent>(&value)?.destination)
}

async fn private_destination(txn: &Txn<'_>, world: &Did, admission: &Admission) -> Result<Destination, QueueError> {
    let bad = || QueueError::State("private admission has no matching scene Space");
    let uri = RecordUri::parse(admission.post.uri.as_str()).map_err(|_| bad())?;
    if uri.space.space_did != world.as_str()
        || uri.space.space_type.as_str() != spaces::MEMBERS_SCENE
        || uri.space.space_key.as_str() != admission.scene.as_str()
        || uri.author_did != admission.author.as_str()
        || uri.collection != motet_lexicons::at_motet_pilot_post::Post::NSID
    {
        return Err(bad());
    }
    let info = spaces::info_txn(txn, &uri.space).await?;
    if info.deleted
        || spaces::record_txn(txn, &uri.space, Scene::NSID, admission.scene.as_str())
            .await?
            .is_none()
    {
        return Err(bad());
    }
    Ok(Destination::Space {
        uri: info.space,
        generation: info.generation,
    })
}

async fn destination(txn: &Txn<'_>, world: &Did, scene: &str) -> Result<Destination, QueueError> {
    let public = txn.get(&keys::repo_record(world, Scene::NSID, scene)).await?.is_some();
    let mut private = None;
    for (_, value) in txn.scan(&keys::space_inventory(world), usize::MAX).await? {
        let info: SpaceInfo = serde_json::from_slice(&value)?;
        if !info.deleted
            && spaces::record_txn(txn, &info.space, Scene::NSID, scene)
                .await?
                .is_some()
        {
            if public || private.is_some() {
                return Ok(Destination::Unknown);
            }
            private = Some(Destination::Space {
                uri: info.space,
                generation: info.generation,
            });
        }
    }
    Ok(private.unwrap_or(if public {
        Destination::Public
    } else {
        Destination::Unknown
    }))
}

/// Publish one queued decision, only after its post's predecessor is published.
/// A missing queue item or an existing decision receipt is a successful no-op.
#[derive(Debug)]
pub struct Publish {
    pub key: Bytes,
}

impl Op for Publish {
    type Output = bool;
    type Error = PublicationError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<bool, PublicationError> {
        if !self.key.starts_with(keys::PUBLICATIONS) {
            return Ok(false);
        }
        let Some(value) = txn.get(&self.key).await? else {
            return Ok(false);
        };
        let intent: Intent = serde_json::from_slice(&value)?;
        if self.key.as_ref() != keys::publication_queue(intent.sequence) {
            return Err(QueueError::State("intent does not match its publication position").into());
        }
        check_horizon(txn, &intent).await?;
        let index = keys::publication(intent.sequence);
        if txn.get(&index).await?.is_some() {
            txn.delete(self.key.to_vec());
            return Ok(false);
        }
        publish_intent(txn, self.key.to_vec(), index, intent).await?;
        Ok(true)
    }
}

/// Attest only the already-decided private operation, not a record located by
/// place or by the latest publication for a post. The caller checked live read
/// access and the exact durable rules receipt in this transaction.
pub(crate) async fn complete_private(
    txn: &mut Txn<'_>,
    operation: &OperationId,
    admission: &Admission,
    audience: &SpaceInfo,
) -> Result<(), PublicationError> {
    let world = Did::new(&audience.space.space_did);
    let position = txn
        .get(&keys::publication_operation(&world, operation))
        .await?
        .ok_or(PublicationError::Invariant("operation has no publication position"))?;
    let position = sequence(&position)?;
    let index = keys::publication(position);
    let queue = keys::publication_queue(position);
    let receipt = match (txn.get(&index).await?, txn.get(&queue).await?) {
        (Some(value), None) => serde_json::from_slice::<Receipt>(&value)?,
        (None, Some(value)) => {
            let intent: Intent = serde_json::from_slice(&value)?;
            if intent.sequence != position || intent.world != world || intent.closing || intent.admission != *admission
            {
                return Err(PublicationError::Invariant(
                    "operation points to a different publication intent",
                ));
            }
            check_destination(&intent.destination, audience)?;
            check_horizon(txn, &intent).await?;
            publish_intent(txn, queue, index, intent).await?
        }
        _ => {
            return Err(PublicationError::Invariant(
                "operation lacks exactly one publication intent or receipt",
            ));
        }
    };
    verify_private_receipt(txn, &receipt, admission, audience).await
}

fn check_destination(destination: &Destination, audience: &SpaceInfo) -> Result<(), PublicationError> {
    match destination {
        Destination::Space { uri, generation } if *uri == audience.space => {
            if audience.deleted || *generation != audience.generation {
                return Err(PublicationError::StaleAudience);
            }
            Ok(())
        }
        _ => Err(PublicationError::Invariant(
            "publication has a different private destination",
        )),
    }
}

async fn verify_private_receipt(
    txn: &Txn<'_>,
    receipt: &Receipt,
    admission: &Admission,
    audience: &SpaceInfo,
) -> Result<(), PublicationError> {
    check_destination(&receipt.destination, audience)?;
    let bad = || PublicationError::Invariant("receipt does not bind the exact World-owned admission");
    let uri = RecordUri::parse(&receipt.record.uri).map_err(|_| bad())?;
    if uri.to_string() != receipt.record.uri
        || uri.space != audience.space
        || uri.author_did != audience.space.space_did
        || uri.collection != AdmissionRecord::NSID
        || uri.rkey != receipt.rkey
        || Tid::decode(&uri.rkey).is_err()
    {
        return Err(bad());
    }
    let row = spaces::record_txn(txn, &uri.space, AdmissionRecord::NSID, &uri.rkey)
        .await?
        .ok_or_else(bad)?;
    if row.rkey != uri.rkey
        || row.collection != AdmissionRecord::NSID
        || row.cid != receipt.record.cid
        || atproto_dasl::cid::compute_cid(&row.value).to_string() != row.cid
    {
        return Err(bad());
    }
    let value = atproto_dasl::from_slice_to_json(&row.value).map_err(|_| bad())?;
    if value.get("$type").and_then(serde_json::Value::as_str) != Some(AdmissionRecord::NSID) {
        return Err(bad());
    }
    let record: AdmissionRecord = serde_json::from_value(value)?;
    if record.previous_admission.is_some()
        || record.post != post_ref(admission)
        || record.roll.as_ref().is_some_and(|roll| !roll.is_simple())
        || (record.roll_prompt.is_some() && record.roll.is_none())
        || record.author != admission.author.as_str()
        || record.scene != admission.scene.as_str()
        || record.place != place(admission)?
        || u64::try_from(record.authority_rev).ok() != Some(admission.authority_rev)
        || record.replaces.as_deref() != admission.replaces.as_ref().map(Cid::as_str)
    {
        return Err(bad());
    }
    Ok(())
}

async fn check_horizon(txn: &Txn<'_>, intent: &Intent) -> Result<(), PublicationError> {
    if let crate::world::SceneReadPolicy::Closing(cutoff) = crate::world::scene_read_policy(txn, &intent.world).await?
        && (intent.sequence >= cutoff.publication_before || next_sequence(txn).await? < cutoff.publication_before)
    {
        return Err(QueueError::State("intent is outside the frozen publication horizon").into());
    }
    Ok(())
}

async fn publish_intent(
    txn: &mut Txn<'_>,
    queue: Vec<u8>,
    index: Vec<u8>,
    intent: Intent,
) -> Result<Receipt, PublicationError> {
    let previous = if let Some(previous) = intent.previous {
        let value = txn
            .get(&keys::publication(previous))
            .await?
            .ok_or(PublicationError::PredecessorUnpublished)?;
        Some(serde_json::from_slice::<Receipt>(&value)?)
    } else {
        None
    };
    if let Destination::Space { uri, generation } = &intent.destination {
        let info = spaces::info_txn(txn, uri).await?;
        if info.deleted || info.generation != *generation {
            return Err(PublicationError::StaleAudience);
        }
    }
    if let Some(pin) = &intent.previous_admission
        && (intent.closing
            || intent.admission.replaces.is_none()
            || !matches!(&intent.destination, Destination::Public)
            || !matches!(&previous, Some(receipt) if matches!(receipt.destination, Destination::Public) && receipt.record == *pin))
    {
        return Err(QueueError::State("edit does not follow its public admission").into());
    }
    if intent.roll.as_ref().is_some_and(|roll| !roll.is_simple())
        || (intent.roll_prompt.is_some() && intent.roll.is_none())
        || ((intent.roll.is_some() || intent.npc_grant.is_some())
            && !first_in_audience(&intent.admission, &intent.destination, intent.previous, intent.closing))
    {
        return Err(QueueError::State("invalid post roll or NPC grant").into());
    }
    let receipt = if intent.closing {
        let closing = Closing {
            admission: previous
                .ok_or(QueueError::State("closing has no admission receipt"))?
                .record,
            post: post_ref(&intent.admission),
            scene: intent.admission.scene.to_string(),
            place: place(&intent.admission)?,
            created_at: Datetime::now().into_string(),
            extra: serde_json::Map::new(),
        };
        write_record(txn, &intent.world, intent.destination, &closing).await?
    } else {
        let record = admission_record(
            &intent.admission,
            intent.previous_admission,
            intent.roll,
            intent.npc_grant,
            intent.roll_prompt,
        )?;
        write_record(txn, &intent.world, intent.destination, &record).await?
    };
    txn.put(index, serde_json::to_vec(&receipt)?.into());
    txn.delete(queue);
    Ok(receipt)
}

fn post_ref(admission: &Admission) -> StrongRef {
    StrongRef {
        uri: admission.post.uri.to_string(),
        cid: admission.post.cid.to_string(),
        extra: serde_json::Map::new(),
    }
}

fn place(admission: &Admission) -> Result<Place, PublicationError> {
    Ok(Place {
        epoch: i64::from(admission.place.epoch),
        seq: i64::try_from(admission.place.seq).map_err(|_| PublicationError::IntegerRange)?,
        extra: serde_json::Map::new(),
    })
}

fn admission_record(
    admission: &Admission,
    previous_admission: Option<StrongRef>,
    roll: Option<RollResult>,
    npc_grant: Option<String>,
    roll_prompt: Option<String>,
) -> Result<AdmissionRecord, PublicationError> {
    Ok(AdmissionRecord {
        previous_admission,
        post: post_ref(admission),
        author: admission.author.to_string(),
        scene: admission.scene.to_string(),
        place: place(admission)?,
        authority_rev: i64::try_from(admission.authority_rev).map_err(|_| PublicationError::IntegerRange)?,
        replaces: admission.replaces.as_ref().map(ToString::to_string),
        roll,
        npc_grant,
        roll_prompt,
        created_at: Datetime::now().into_string(),
        extra: serde_json::Map::new(),
    })
}

async fn write_record<T: Record + Serialize + Sync>(
    txn: &mut Txn<'_>,
    world: &Did,
    destination: Destination,
    record: &T,
) -> Result<Receipt, PublicationError> {
    let rkey = Tid::new().to_string();
    let record = match &destination {
        Destination::Space { uri, .. } => {
            let write = SpaceWrite::create(T::NSID, &rkey, record)?;
            let committed = spaces::write_as_world(txn, uri, vec![write]).await?;
            let result = committed
                .results
                .into_iter()
                .next()
                .expect("one create returns one result");
            StrongRef {
                uri: result.uri,
                cid: result.cid.expect("a successful create has a CID"),
                extra: serde_json::Map::new(),
            }
        }
        Destination::Public => {
            let mut value = serde_json::to_value(record)?;
            value
                .as_object_mut()
                .ok_or_else(|| RepoError::InvalidRecord("publication must be a record object".into()))?
                .insert("$type".into(), T::NSID.into());
            let committed = repo::publish(
                txn,
                world,
                repo::Write::Create {
                    collection: repo::Nsid::new(T::NSID)?,
                    rkey: rkey.clone(),
                    record: repo::record_from_json(&value)?,
                },
            )
            .await?;
            let (uri, cid) = committed
                .results
                .into_iter()
                .next()
                .expect("one create returns one result");
            StrongRef {
                uri,
                cid: cid.expect("a successful create has a CID").to_string(),
                extra: serde_json::Map::new(),
            }
        }
        Destination::Unknown => return Err(PublicationError::UnknownAudience),
    };
    Ok(Receipt {
        rkey,
        record,
        destination,
    })
}

/// Results of one bounded-page pass. Failed records retain their queue position.
#[derive(Debug, Default)]
pub struct Drained {
    pub published: usize,
    pub failed: usize,
}

/// Drain committed decisions in shard sequence order, including prior processes.
///
/// Per-record failures retain the intent and block its post's later decisions,
/// not independent posts. Storage or writer loss returns an error to supervision.
pub async fn drain(handle: &Handle) -> Result<Drained, PublicationError> {
    let mut drained = Drained::default();
    let mut after: Option<Bytes> = None;
    loop {
        let page = handle.reader().scan(keys::PUBLICATIONS, after.as_deref(), 128).await?;
        if page.is_empty() {
            return Ok(drained);
        }
        for (key, _) in page {
            after = Some(key.clone());
            match handle.run(Publish { key }).await? {
                Ok(true) => drained.published += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(kind = error.diagnostic(), "publication remains queued");
                    drained.failed += 1;
                }
            }
        }
    }
}

/// Start the recovering publisher, with failed passes backing off to one minute.
///
/// Poll for new decisions immediately, then at one-second intervals.
/// Aborting is safe: the writer makes publication and its receipt durable
/// together, even if the caller leaves.
#[must_use]
pub fn spawn(handle: Handle) -> JoinHandle<Result<(), PublicationError>> {
    tokio::spawn(async move {
        let mut delay = Duration::from_secs(1);
        loop {
            let result = drain(&handle).await?;
            tokio::time::sleep(delay).await;
            delay = if result.failed == 0 {
                Duration::from_secs(1)
            } else {
                (delay * 2).min(Duration::from_secs(60))
            };
        }
    })
}
