//! Admitting a post: read it back from where its author keeps it, then
//! commit the decision in the World's command stream.
//!
//! The read-back is what makes an admission trustworthy. The tenor never
//! admits a version it hasn't fetched from the author's PDS (or their Space
//! repo), so an admission can't point at a record that doesn't exist, and a
//! player can't collect admissions for unpublished posts while in the cast
//! and publish them after being removed. What counts is the record as
//! fetched: its author, its CID and the scene it names. Whatever the request
//! claimed about them is only a hint.
//!
//! Requests come from Motet's API as people post (in parallel with the PDS
//! write), from Spaces write notifications, and from sync. Automatic
//! ingestion uses [`admit`]; member requests also check current membership
//! and record their actor in the decision's transaction.

use motet_lexicons::at_motet_pilot_dicedefs::Request as RollRequest;
use motet_rules::world::{Command, Outcome, ReadBack};
use motet_rules::{Cid, Did, OperationId, SceneId, StrongRef};
use thiserror::Error;

use crate::authorization::Actor;
use crate::shard::{Applied, Handle, Op, Rejected, SubmitError, Txn};
use crate::spaces::SpaceError;

mod private;
pub(crate) use private::admit_private;

/// A post version as its author's PDS returned it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    pub cid: Cid,
    pub author: Did,
    pub world: Did,
    pub scene: SceneId,
    pub register: String,
    pub roll: Option<RollRequest>,
}

#[derive(Debug, Error)]
pub enum FetchError {
    /// The PDS couldn't be asked, or didn't answer usefully. Not evidence
    /// that the record doesn't exist.
    #[error("couldn't read the record: {0}")]
    Unavailable(String),
}

/// Where posts are read back from: the author's PDS for public posts, their
/// Space repo for private ones.
pub trait Records: Send + Sync {
    /// The record's current version, or `None` if its repo says it has none.
    fn fetch(&self, post: &StrongRef) -> impl Future<Output = Result<Option<Fetched>, FetchError>> + Send;
}

/// One request to admit a post version.
#[derive(Clone, Debug)]
pub struct Request {
    pub op: OperationId,
    pub world: Did,
    pub post: StrongRef,
    /// For an edit, the admitted version it replaces.
    pub replaces: Option<Cid>,
}

/// What became of a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// The World's command stream decided, durably: admitted or refused.
    Decided(Applied),
    /// The pinned version isn't (or isn't yet) what the author's repo holds.
    /// Nothing was written to the World. The caller keeps the request
    /// pending: the PDS write may still land, and sync or a write
    /// notification will bring it back here.
    NotFound,
    /// The PDS couldn't be read. Pending, as above; not a refusal.
    Unreachable,
    /// The record names another World. Nothing to decide here.
    OtherWorld,
}

#[derive(Debug, Error)]
pub enum AdmitError {
    #[error("the authenticated actor does not match the requested World or post author")]
    ActorMismatch,
    #[error("the World is not accepting new scene decisions")]
    SceneWritesClosing,
    #[error("invalid private post reference")]
    InvalidPrivatePost,
    #[error("private admission read invariant failed")]
    PrivateReadInvariant,
    #[error(transparent)]
    PrivatePublication(#[from] crate::publication::PublicationError),
    #[error(transparent)]
    Queue(#[from] crate::publication::QueueError),
    #[error(transparent)]
    Shard(#[from] SubmitError),
    #[error(transparent)]
    Space(#[from] SpaceError),
    #[error("admission command was rejected: {0}")]
    Rejected(Rejected),
}

/// Read back and decide an admission brought by automatic ingestion.
pub async fn admit(shard: &Handle, records: &impl Records, request: Request) -> Result<Decision, AdmitError> {
    admit_inner(shard, records, request, None).await
}

/// Read back and decide an admission requested by its authenticated author.
pub(crate) async fn admit_as(
    shard: &Handle,
    records: &impl Records,
    request: Request,
    actor: Actor,
) -> Result<Decision, AdmitError> {
    if let Some(receipt) = shard
        .run(CheckRequest {
            actor: actor.clone(),
            request: request.clone(),
        })
        .await??
    {
        return Ok(Decision::Decided(Ok(receipt)));
    }
    admit_inner(shard, records, request, Some(actor)).await
}

async fn admit_inner(
    shard: &Handle,
    records: &impl Records,
    request: Request,
    actor: Option<Actor>,
) -> Result<Decision, AdmitError> {
    if request.post.uri.as_str().starts_with("at:space/") {
        return Err(AdmitError::InvalidPrivatePost);
    }
    if actor.as_ref().is_some_and(|actor| actor.world != request.world) {
        return Err(AdmitError::ActorMismatch);
    }
    if actor.is_none()
        && let Some(receipt) = shard.run(CheckAutomatic(request.clone())).await??
    {
        return Ok(Decision::Decided(Ok(receipt)));
    }
    let fetched = match records.fetch(&request.post).await {
        Ok(Some(fetched)) => fetched,
        Ok(None) => return pending(shard, actor, request, Decision::NotFound).await,
        Err(FetchError::Unavailable(reason)) => {
            tracing::debug!(post = %request.post.uri, %reason, "read-back failed; request stays pending");
            return pending(shard, actor, request, Decision::Unreachable).await;
        }
    };
    if fetched.cid != request.post.cid {
        // The repo holds another version now. That version gets its own
        // request; this one never pins something that isn't there.
        return pending(shard, actor, request, Decision::NotFound).await;
    }
    if fetched.world != request.world {
        return Ok(Decision::OtherWorld);
    }
    if actor.as_ref().is_some_and(|actor| actor.member != fetched.author) {
        return Err(AdmitError::ActorMismatch);
    }
    let read_back = ReadBack {
        post: request.post,
        author: fetched.author,
        scene: fetched.scene,
    };
    let applied = match actor {
        Some(actor) => {
            shard
                .run(AdmitAs {
                    register: fetched.register,
                    roll: fetched.roll,
                    actor,
                    op: request.op,
                    post: read_back,
                    replaces: request.replaces,
                })
                .await??
        }
        None => {
            shard
                .run(AdmitPublic {
                    register: fetched.register,
                    roll: fetched.roll,
                    world: request.world,
                    op: request.op,
                    post: read_back,
                    replaces: request.replaces,
                })
                .await??
        }
    };
    Ok(Decision::Decided(applied))
}

/// Recheck pending results after network I/O without spending the token.
async fn pending(
    shard: &Handle,
    actor: Option<Actor>,
    request: Request,
    decision: Decision,
) -> Result<Decision, AdmitError> {
    let receipt = if let Some(actor) = actor {
        shard.run(CheckRequest { actor, request }).await??
    } else {
        shard.run(CheckAutomatic(request)).await??
    };
    Ok(receipt.map_or(decision, |outcome| Decision::Decided(Ok(outcome))))
}

// These paths verify only a public author repo, not a record in the scene's Space.
async fn require_public_readback(txn: &Txn<'_>, world: &Did, actor: Option<&Actor>) -> Result<(), AdmitError> {
    use crate::world::SceneReadPolicy::{Closing, MembersOnly, Public};
    match crate::world::scene_read_policy(txn, world).await? {
        Public => {
            if let Some(actor) = actor {
                actor.policy(txn).await?;
            }
            require_new_admission(txn, world).await
        }
        Closing(_) => Err(AdmitError::SceneWritesClosing),
        MembersOnly => Err(SpaceError::NotAuthorized.into()),
    }
}

async fn require_new_admission(txn: &Txn<'_>, world: &Did) -> Result<(), AdmitError> {
    if crate::world::archived(txn, world).await.map_err(SpaceError::from)? {
        return Err(AdmitError::SceneWritesClosing);
    }
    Ok(())
}

struct CheckAutomatic(Request);

impl Op for CheckAutomatic {
    type Output = Option<Outcome>;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let Request {
            op,
            world,
            post,
            replaces,
        } = self.0;
        match require_public_readback(txn, &world, None).await {
            Ok(()) => Ok(None),
            Err(AdmitError::SceneWritesClosing) => {
                if let Some((did, _, _)) = crate::pds::split_at_uri(post.uri.as_str())
                    && let Some(prior) = recorded_admission(txn, &world, &Did::new(did), &op, &post, replaces.as_ref())?
                {
                    return Ok(Some(prior));
                }
                Err(AdmitError::SceneWritesClosing)
            }
            Err(error) => Err(error),
        }
    }
}

struct AdmitPublic {
    world: Did,
    op: OperationId,
    post: ReadBack,
    replaces: Option<Cid>,
    register: String,
    roll: Option<RollRequest>,
}

impl Op for AdmitPublic {
    type Output = Applied;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Applied, AdmitError> {
        match require_public_readback(txn, &self.world, None).await {
            Ok(()) => {}
            Err(AdmitError::SceneWritesClosing) => {
                return recorded_admission(
                    txn,
                    &self.world,
                    &self.post.author,
                    &self.op,
                    &self.post.post,
                    self.replaces.as_ref(),
                )?
                .map(Ok)
                .ok_or(AdmitError::SceneWritesClosing);
            }
            Err(error) => return Err(error),
        }
        Ok(txn
            .command_with_post(
                self.world,
                self.op,
                Command::Admit {
                    post: self.post,
                    replaces: self.replaces,
                },
                self.roll.as_ref(),
                Some(&self.register),
            )
            .await?)
    }
}

struct CheckRequest {
    actor: Actor,
    request: Request,
}

fn receipt(
    txn: &Txn<'_>,
    actor: &Actor,
    op: &OperationId,
    post: &StrongRef,
    replaces: Option<&Cid>,
) -> Result<Option<Outcome>, AdmitError> {
    if txn.operation_in_other_world(&actor.world, op) {
        return Err(AdmitError::Rejected(Rejected::OperationReused(op.clone())));
    }
    recorded_admission(txn, &actor.world, &actor.member, op, post, replaces)
}

fn recorded_admission(
    txn: &Txn<'_>,
    world: &Did,
    author: &Did,
    op: &OperationId,
    post: &StrongRef,
    replaces: Option<&Cid>,
) -> Result<Option<Outcome>, AdmitError> {
    txn.world(world)
        .and_then(|state| state.admission_receipt(op, author, post, replaces))
        .map(|result| {
            result
                .cloned()
                .map_err(|_| AdmitError::Rejected(Rejected::OperationReused(op.clone())))
        })
        .transpose()
}

impl Op for CheckRequest {
    type Output = Option<Outcome>;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, AdmitError> {
        self.actor.check_unused(txn).await?;
        if let Some(outcome) = receipt(
            txn,
            &self.actor,
            &self.request.op,
            &self.request.post,
            self.request.replaces.as_ref(),
        )? {
            self.actor.consume(txn).await?;
            return Ok(Some(outcome));
        }
        require_public_readback(txn, &self.actor.world, Some(&self.actor)).await?;
        Ok(None)
    }
}

struct AdmitAs {
    actor: Actor,
    op: OperationId,
    post: ReadBack,
    replaces: Option<Cid>,
    register: String,
    roll: Option<RollRequest>,
}

impl Op for AdmitAs {
    type Output = Applied;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Applied, AdmitError> {
        self.actor.check_unused(txn).await?;
        if let Some(outcome) = receipt(txn, &self.actor, &self.op, &self.post.post, self.replaces.as_ref())? {
            self.actor.consume(txn).await?;
            return Ok(Ok(outcome));
        }
        require_public_readback(txn, &self.actor.world, Some(&self.actor)).await?;
        self.actor.consume(txn).await?;
        let seen = txn
            .world(&self.actor.world)
            .is_some_and(|world| world.has_operation(&self.op));
        let subject = (!seen).then(|| self.post.post.uri.clone());
        let applied = txn
            .command_with_post(
                self.actor.world.clone(),
                self.op,
                Command::Admit {
                    post: self.post,
                    replaces: self.replaces,
                },
                self.roll.as_ref(),
                Some(&self.register),
            )
            .await?
            .map_err(AdmitError::Rejected)?;
        // Refusals also consume an operation ID durably. Attribute the first
        // decision, but never attribute a retry or a reused operation ID.
        if let Some(subject) = subject {
            let action = match &applied {
                Outcome::Admitted(_) => Some("admit"),
                Outcome::Refused(_) => Some("refuseAdmission"),
                _ => None,
            };
            if let Some(action) = action {
                self.actor.audit(txn, action, subject.as_str()).await?;
            }
        }
        Ok(Ok(applied))
    }
}
