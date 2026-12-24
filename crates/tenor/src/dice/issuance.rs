//! Internal free-form rolls only. Do not register an XRPC until publication,
//! limits on request rates and the record schema are settled (ADR 0024).

use atproto_dasl::cid::compute_cid;
use atproto_record::tid::Tid;
use motet_dice::{GRAMMAR_VERSION, Limits, SEED_ALGORITHM_VERSION, parse};
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_roll_request::Request as RollRequest;
use motet_lexicons::at_motet_pilot_roll_result::Result as RollResult;
use motet_lexicons::at_motet_pilot_scene::Scene;
use motet_rules::dice::{
    Audience, Dice, Eligibility, Epoch, Failure, Inputs, Outcome, Phase, Refusal, Request, RequestKey,
};
use motet_rules::{Did, OperationId, RecordUri, SceneId, StrongRef};
use motet_xrpc::Caller;
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use crate::authorization::Actor;
use crate::keys::KeyError;
use crate::pds::{Pds, split_at_uri};
use crate::repo;
use crate::shard::{Handle, Op, SubmitError, Txn, TxnError};
use crate::spaces::SpaceError;
use crate::store::keys;
use crate::world::{SceneReadPolicy, scene_read_policy};

/// The verified service-token intent. This method has no network route.
pub const REQUEST_PUBLIC: &str = "at.motet.pilot.play.requestPublicRoll";
const RULES: &str = "motet-free-form/1";
const POLICY: &str = "motet-dice-limits/1";
const LIMITS: Limits = Limits {
    max_values: 1000,
    max_sides: 1_000_000,
    entropy_words: 8192,
};
const MAX_GROUPS: usize = 64;

#[derive(Debug, Error)]
pub enum RequestError {
    #[error("not a public free-form request for this World and author")]
    Invalid,
    #[error("the author's PDS did not confirm this record version")]
    Unconfirmed,
    #[error("the stored roll cannot be resumed")]
    Inconsistent,
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Space(#[from] SpaceError),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Storage(#[from] TxnError),
    #[error(transparent)]
    Shard(#[from] SubmitError),
    #[error(transparent)]
    Codec(#[from] serde_json::Error),
}

/// Reserve and evaluate an immutable public request for a verified member.
///
/// Success is internal only: even a recorded outcome is pending publication.
/// If interrupted after reservation, retry the same pin with a fresh token.
pub async fn record_public(
    shard: &Handle,
    pds: &Pds,
    caller: Caller,
    world: Did,
    op: OperationId,
    pin: StrongRef,
) -> Result<(), RequestError> {
    let attempt = Attempt::new(caller, world, op, pin)?;
    let mut next = shard.run(Reserve { attempt, read: None }).await??;
    // Another writer operation might win during read-back. Even on fetch
    // failure, consult the durable receipt again before answering.
    if let Next::Fetch(attempt) = next {
        let read = Some(attempt.fetch(pds).await);
        next = shard.run(Reserve { attempt, read }).await??;
    }
    match next {
        Next::Fetch(_) => Err(RequestError::Inconsistent),
        Next::Evaluate(evaluate) => shard.run(evaluate).await?,
        Next::Recorded => Ok(()),
    }
}

struct Attempt {
    actor: Actor,
    op: OperationId,
    pin: StrongRef,
    key: RequestKey,
}

struct Verified {
    scene: SceneId,
    expression: String,
    epoch: Epoch,
}

#[derive(Deserialize)]
struct Response {
    uri: String,
    cid: String,
    value: Value,
}

impl Attempt {
    fn new(caller: Caller, world: Did, op: OperationId, pin: StrongRef) -> Result<Self, RequestError> {
        if !matches!(&caller, Caller::Service { lxm, .. } if lxm == REQUEST_PUBLIC) {
            return Err(Refusal::Unauthorized.into());
        }
        let actor = Actor::from_caller(caller, world)?;
        let (author, collection, rkey) = split_at_uri(pin.uri.as_str()).ok_or(RequestError::Invalid)?;
        if author != actor.member.as_str()
            || collection != RollRequest::NSID
            || !matches!(Tid::decode(rkey), Ok(tid) if tid.encode() == rkey)
            || atproto_record::record_key::check_record_key(op.as_str()).is_err()
            || pin.cid.as_str().parse::<atproto_dasl::Cid>().is_err()
        {
            return Err(RequestError::Invalid);
        }
        let key = RequestKey {
            audience: Audience::Public,
            author: actor.member.clone(),
            collection: collection.into(),
            rkey: rkey.into(),
        };
        Ok(Self { actor, op, pin, key })
    }

    async fn fetch(&self, pds: &Pds) -> Result<Verified, RequestError> {
        let body = pds
            .public_record(self.actor.member.as_str(), RollRequest::NSID, &self.key.rkey)
            .await
            .map_err(|_| RequestError::Unconfirmed)?
            .ok_or(RequestError::Unconfirmed)?;
        self.verify(&body)
    }

    fn verify(&self, body: &[u8]) -> Result<Verified, RequestError> {
        if body.len() > 16 * 1024 {
            return Err(RequestError::Invalid);
        }
        let response: Response = serde_json::from_slice(body).map_err(|_| RequestError::Unconfirmed)?;
        let record = repo::record_from_json(&response.value).map_err(|_| RequestError::Invalid)?;
        if response.uri != self.pin.uri.as_str()
            || response.cid != self.pin.cid.as_str()
            || compute_cid(&record).to_string() != response.cid
        {
            return Err(RequestError::Unconfirmed);
        }
        repo::validate_record(RollRequest::NSID, &self.key.rkey, &record).map_err(|_| RequestError::Invalid)?;
        let request: RollRequest = serde_json::from_value(response.value).map_err(|_| RequestError::Invalid)?;
        // The draft lexicon lacks epoch and audience. Require both explicitly
        // and reject extensions rather than ignoring an action or a Space.
        let extra = request.extra;
        if request.world != self.actor.world.as_str()
            || request.opportunity.is_some()
            || extra.len() != 3
            || extra.get("$type").and_then(Value::as_str) != Some(RollRequest::NSID)
            || extra.get("audience").and_then(Value::as_str) != Some("public")
        {
            return Err(RequestError::Invalid);
        }
        let epoch = extra
            .get("epoch")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(RequestError::Invalid)?;
        // Expanding implicit counts can push e.g. 65 d6 groups over the
        // parser limit. Preserve that input so it records a limits failure,
        // not a syntax error or a pre-reservation refusal.
        let expression = parse(&request.expression)
            .ok()
            .map(|expr| expr.to_string())
            .filter(|text| text.len() <= motet_dice::MAX_LEN)
            .unwrap_or(request.expression);
        Ok(Verified {
            scene: SceneId::new(request.scene),
            expression,
            epoch: Epoch(epoch),
        })
    }
}

struct Reserve {
    attempt: Attempt,
    read: Option<Result<Verified, RequestError>>,
}

enum Next {
    Fetch(Attempt),
    Evaluate(Evaluate),
    Recorded,
}

impl Op for Reserve {
    type Output = Next;
    type Error = RequestError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Next, RequestError> {
        let Attempt { actor, op, key, pin } = self.attempt;
        let world = &actor.world;
        actor.check_unused(txn).await?;
        if !matches!(scene_read_policy(txn, world).await?, SceneReadPolicy::Public) {
            return Err(Refusal::Unauthorized.into());
        }
        actor.policy(txn).await?;
        let operation = keys::roll_operation(world, &op);
        let address = keys::public_roll(world, &actor.member, &key.rkey);
        let prior = txn.get(&operation).await?;
        if prior.as_ref().is_some_and(|target| target.as_ref() != address) {
            return Err(Refusal::Conflict.into());
        }
        // An existing operation can finish. A fresh alias would create a new receipt.
        if prior.is_none() {
            crate::world::require_writable(txn, world).await?;
        }
        let evaluate = if let Some(raw) = txn.get(&address).await? {
            let dice: Dice = serde_json::from_slice(&raw)?;
            let receipt = dice.receipt(&key).ok_or(RequestError::Inconsistent)?;
            if receipt.request.cid != pin.cid || receipt.request.world != *world {
                return Err(Refusal::Conflict.into());
            }
            matches!(receipt.phase, Phase::Accepted)
        } else {
            if prior.is_some() {
                return Err(RequestError::Inconsistent);
            }
            let Some(read) = self.read else {
                return Ok(Next::Fetch(Attempt { actor, op, pin, key }));
            };
            let dice = reserve(txn, world, op, &key, pin.cid, read?).await?;
            actor.audit(txn, "reserveRoll", pin.uri.as_str()).await?;
            txn.put(address.clone(), serde_json::to_vec(&dice)?.into());
            true
        };
        actor.consume(txn).await?;
        // Keep retry aliases separately. Neither the number of earlier rolls
        // nor aliases for one pin should grow a single shard mutation.
        if prior.is_none() {
            txn.put(operation, address.into());
        }
        Ok(if evaluate {
            Next::Evaluate(Evaluate {
                world: actor.world,
                key,
            })
        } else {
            Next::Recorded
        })
    }
}

async fn reserve(
    txn: &mut Txn<'_>,
    world: &Did,
    op: OperationId,
    key: &RequestKey,
    cid: motet_rules::Cid,
    read: Verified,
) -> Result<Dice, RequestError> {
    let state = txn.world(world).ok_or(Refusal::Unauthorized)?;
    state
        .check_cast(&read.scene, &key.author)
        .map_err(|_| Refusal::Unauthorized)?;
    if txn
        .get(&keys::repo_record(world, Scene::NSID, read.scene.as_str()))
        .await?
        .is_none()
    {
        return Err(Refusal::Unauthorized.into());
    }
    let authority_revision = state.authority_rev();
    // Free-form requests never share a slot. Keep one bounded state per pin;
    // the transaction enforces the cross-request operation and URI indexes.
    let mut dice = Dice::new(world.clone(), Epoch(state.epoch()));
    let request = Request {
        world: world.clone(),
        key: key.clone(),
        cid,
        epoch: read.epoch,
        opportunity: None,
        inputs: Inputs {
            scene: read.scene,
            audience: Audience::Public,
            audience_generation: 0,
            action: None,
            expression: read.expression,
            grammar: GRAMMAR_VERSION.into(),
            rules_version: RULES.into(),
            sheet: None,
            algorithm_version: SEED_ALGORITHM_VERSION.into(),
            limits_policy_version: POLICY.into(),
        },
        authority_revision,
        result_uri: result_uri(txn, world).await?,
        sealed_seed: txn.seal_roll_seed(world, key)?,
    };
    dice.reserve(op, request, Eligibility::Eligible)?;
    Ok(dice)
}

async fn result_uri(txn: &mut Txn<'_>, world: &Did) -> Result<RecordUri, RequestError> {
    let key = keys::last_roll_tid(world);
    let tid = match txn.get(&key).await? {
        None => Tid::new(),
        Some(raw) => {
            let last = std::str::from_utf8(&raw).map_err(|_| RequestError::Inconsistent)?;
            let last = Tid::decode(last).map_err(|_| RequestError::Inconsistent)?;
            // The SDK panics if a corrupt watermark exhausts the TID space.
            if last.timestamp_micros() == Tid::MAX_TIMESTAMP_MICROS {
                return Err(RequestError::Inconsistent);
            }
            Tid::next_after(&last)
        }
    }
    .to_string();
    let collection = RollResult::NSID;
    if txn.get(&keys::repo_record(world, collection, &tid)).await?.is_some() {
        return Err(RequestError::Inconsistent);
    }
    let uri = RecordUri::new(format!("at://{world}/{collection}/{tid}"));
    txn.put(key, tid.into());
    Ok(uri)
}

struct Evaluate {
    world: Did,
    key: RequestKey,
}

impl Op for Evaluate {
    type Output = ();
    type Error = RequestError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), RequestError> {
        let address = keys::public_roll(&self.world, &self.key.author, &self.key.rkey);
        let raw = txn.get(&address).await?.ok_or(RequestError::Inconsistent)?;
        let mut dice: Dice = serde_json::from_slice(&raw)?;
        let receipt = dice.receipt(&self.key).ok_or(RequestError::Inconsistent)?;
        if receipt.request.world != self.world || receipt.request.inputs.audience != Audience::Public {
            return Err(RequestError::Inconsistent);
        }
        if receipt.phase == Phase::Accepted {
            dice.record(&self.key, evaluate(txn, &receipt.request)?)?;
            txn.put(address, serde_json::to_vec(&dice)?.into());
        }
        Ok(())
    }
}

fn evaluate(txn: &Txn<'_>, request: &Request) -> Result<Outcome, RequestError> {
    let inputs = &request.inputs;
    let failed = |code| Outcome::Failed {
        code,
        details: Vec::new(),
    };
    if inputs.grammar != GRAMMAR_VERSION
        || inputs.algorithm_version != SEED_ALGORITHM_VERSION
        || inputs.rules_version != RULES
        || inputs.limits_policy_version != POLICY
    {
        return Ok(failed(Failure::Unsupported));
    }
    let Ok(expr) = parse(&inputs.expression) else {
        return Ok(failed(Failure::InvalidNotation));
    };
    match txn.evaluate_roll(request, &expr, LIMITS)? {
        Ok(roll) if roll.groups.len() > MAX_GROUPS || roll.expression.len() > motet_dice::MAX_LEN => {
            Ok(failed(Failure::LimitsExceeded))
        }
        Ok(roll) => Ok(Outcome::Rolled(serde_json::to_vec(&roll)?)),
        Err(error) => Ok(failed(super::failure_code(&error).ok_or(RequestError::Inconsistent)?)),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
