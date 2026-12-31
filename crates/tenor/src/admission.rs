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
use motet_lexicons::at_motet_pilot_scenetooldefs::Grant;
use motet_rules::world::{Command, EditCheck, Outcome, ReadBack};
use motet_rules::{Cid, Did, OperationId, SceneId, StrongRef};
use thiserror::Error;

use crate::authorization::Actor;
use crate::publication::PostEffects;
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
    pub character: Option<String>,
    pub member_character: Option<String>,
    pub roll: Option<RollRequest>,
    pub public: PublicFields,
}

/// Proof data from a verified read. Only NPCs and prompts also apply to Space posts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicFields {
    pub(crate) npc: Option<Box<Grant>>,
    pub(crate) roll_prompt: Option<String>,
    pub(crate) edit: Option<EditProof>,
    pub(crate) reply: Option<StrongRef>,
    pub(crate) mentions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EditProof {
    pub(crate) previous: StrongRef,
    pub(crate) unchanged: Cid,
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
    /// A public NPC needs a separate read of the owner's approved card.
    /// Sources without this capability cannot admit an NPC.
    fn pds(&self) -> Option<&crate::pds::Pds> {
        None
    }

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
    #[error("invalid public post or edit proof")]
    InvalidPost,
    #[error("invalid private post reference")]
    InvalidPrivatePost,
    #[error("private admission read invariant failed")]
    PrivateReadInvariant,
    #[error("private admission completion could not be confirmed")]
    PrivateUnconfirmed,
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
    admit_inner(shard, records, request, None, None).await
}

/// Read back and decide an admission requested by its authenticated author.
pub(crate) async fn admit_as(
    shard: &Handle,
    records: &impl Records,
    request: Request,
    actor: Actor,
    previous_admission: Option<StrongRef>,
    previous_post: Option<serde_json::Value>,
) -> Result<Decision, AdmitError> {
    // Check the CID even on retries. This binds the complete supplied record
    // to the receipt without retaining another copy of the old text.
    let edit = match (previous_admission, previous_post, &request.replaces) {
        (None, None, _) => None,
        (Some(previous), Some(value), Some(cid)) => {
            Some(EditProof::from_previous(previous, cid, value).ok_or(AdmitError::InvalidPost)?)
        }
        _ => return Err(AdmitError::InvalidPost),
    };
    if let Some(receipt) = shard
        .run(CheckRequest {
            actor: actor.clone(),
            request: request.clone(),
            previous: edit.as_ref().map(|proof| proof.previous.clone()),
        })
        .await??
    {
        return Ok(Decision::Decided(Ok(receipt)));
    }
    admit_inner(shard, records, request, Some(actor), edit).await
}

async fn admit_inner(
    shard: &Handle,
    records: &impl Records,
    request: Request,
    actor: Option<Actor>,
    edit: Option<EditProof>,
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
    // Only an already recorded legacy decision may lack the admission pin.
    if request.replaces.is_some() && edit.is_none() {
        return Err(AdmitError::InvalidPost);
    }
    let fetched = match records.fetch(&request.post).await {
        Ok(Some(fetched)) => fetched,
        Ok(None) => return pending(shard, actor, request, edit, Decision::NotFound).await,
        Err(FetchError::Unavailable(reason)) => {
            tracing::debug!(post = %request.post.uri, %reason, "read-back failed; request stays pending");
            return pending(shard, actor, request, edit, Decision::Unreachable).await;
        }
    };
    if fetched.cid != request.post.cid {
        // The repo holds another version now. That version gets its own
        // request; this one never pins something that isn't there.
        return pending(shard, actor, request, edit, Decision::NotFound).await;
    }
    if fetched.world != request.world {
        return Ok(Decision::OtherWorld);
    }
    if actor.as_ref().is_some_and(|actor| actor.member != fetched.author) {
        return Err(AdmitError::ActorMismatch);
    }
    if edit != fetched.public.edit || (edit.is_some() && fetched.roll.is_some()) {
        return Err(AdmitError::InvalidPost);
    }
    let npc_verified = match (fetched.public.npc.as_deref(), records.pds()) {
        (None, _) => true,
        (Some(grant), Some(pds)) if fetched.valid_npc(grant, false) => {
            // Only the writer selects the card to fetch. Recheck the grant
            // when deciding, since the owner can revoke it during this read.
            let Ok(valid) =
                crate::scene_tools::verify_npc(shard, pds, &fetched.world, &fetched.scene, &fetched.author, grant)
                    .await
            else {
                return pending(shard, actor, request, edit, Decision::Unreachable).await;
            };
            valid
        }
        _ => false,
    };
    let applied = shard
        .run(AdmitPublic {
            npc_verified,
            request,
            fetched,
            actor,
        })
        .await??;
    Ok(Decision::Decided(applied))
}

/// Recheck pending results after network I/O without spending the token.
async fn pending(
    shard: &Handle,
    actor: Option<Actor>,
    request: Request,
    edit: Option<EditProof>,
    decision: Decision,
) -> Result<Decision, AdmitError> {
    let receipt = if let Some(actor) = actor {
        shard
            .run(CheckRequest {
                actor,
                request,
                previous: edit.map(|proof| proof.previous),
            })
            .await??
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
        let request = self.0;
        let check = require_public_readback(txn, &request.world, None).await;
        if matches!(check, Ok(()) | Err(AdmitError::SceneWritesClosing))
            && let Some((did, _, _)) = crate::pds::split_at_uri(request.post.uri.as_str())
            && let Some(prior) = recorded_admission(txn, &Did::new(did), &request, None)?
        {
            return Ok(Some(prior));
        }
        check.map(|()| None)
    }
}

struct AdmitPublic {
    npc_verified: bool,
    request: Request,
    fetched: Fetched,
    actor: Option<Actor>,
}

fn command(post: ReadBack, valid_character: bool) -> Command {
    if valid_character {
        Command::Admit { post, replaces: None }
    } else {
        Command::RefuseCharacter { post, replaces: None }
    }
}

impl Fetched {
    fn valid_npc(&self, grant: &Grant, members_only: bool) -> bool {
        self.register == "in-character"
            && self.character.is_none()
            && self.member_character.is_none()
            && grant.controller == self.author.as_str()
            && grant.valid(members_only)
    }

    async fn valid_choices(&self, txn: &Txn<'_>, post: &StrongRef, members_only: bool) -> Result<bool, SpaceError> {
        let npc = self.public.npc.as_deref();
        // An edit retains the original prompt ID but cannot answer it again.
        let prompt = self
            .public
            .roll_prompt
            .as_deref()
            .filter(|_| self.public.edit.is_none());
        if npc.is_none() && prompt.is_none() {
            return Ok(true);
        }
        if npc.is_some_and(|grant| !self.valid_npc(grant, members_only)) || (prompt.is_some() && self.roll.is_none()) {
            return Ok(false);
        }
        // Recreating a deleted post at its old key cannot answer a new prompt.
        if self.public.edit.is_none() {
            let latest = crate::store::keys::publication_latest(&self.world, &post.uri);
            if txn.get(&latest).await?.is_some() {
                return Ok(false);
            }
        }
        crate::scene_tools::check_post(
            txn,
            &self.world,
            &self.scene,
            members_only,
            &self.author,
            npc,
            prompt,
            self.roll.as_ref(),
        )
        .await
    }

    // No character snapshot goes into the rules log or publication intent.
    fn take_effects(&mut self) -> PostEffects {
        if self.public.edit.is_some() {
            return PostEffects::default();
        }
        PostEffects {
            in_character: self.register == "in-character",
            roll: self.roll.take(),
            npc_grant: self.public.npc.take().map(|npc| npc.grant),
            roll_prompt: self.public.roll_prompt.take(),
        }
    }

    async fn public_character(&self, txn: &Txn<'_>) -> Result<bool, AdmitError> {
        #[derive(serde::Deserialize)]
        struct Roles {
            #[serde(default)]
            characters: Vec<String>,
        }
        if self.public.npc.is_some() {
            return Ok(true);
        }
        // Legacy command streams can predate a signed scene. A missing block
        // for an indexed scene, however, must never waive its assignments.
        let roles = match crate::scenes::current::<Roles>(txn, &self.world, &self.scene).await {
            Ok((_, roles)) => roles.characters,
            Err(SpaceError::NotFound) if self.public.edit.is_none() => Vec::new(),
            Err(SpaceError::NotFound) => return Err(AdmitError::InvalidPost),
            Err(error) => return Err(error.into()),
        };
        Ok(self.member_character.is_none()
            && motet_lexicons::valid_post_character(
                self.author.as_str(),
                &self.register,
                self.character.as_deref(),
                &roles,
            ))
    }
}

impl PublicFields {
    async fn command(
        self,
        txn: &Txn<'_>,
        world: &Did,
        post: ReadBack,
        replaces: Option<Cid>,
        valid_character: bool,
    ) -> Result<Command, AdmitError> {
        if let Some(edit) = self.edit {
            // Edits keep the original reply and recipients even after they
            // change posts or leave the scene. Only the author must still qualify.
            let check =
                if !crate::publication::current_public_admission(txn, world, &post.post.uri, &edit.previous).await? {
                    EditCheck::StaleAdmission
                } else if valid_character {
                    EditCheck::Current
                } else {
                    EditCheck::InvalidCharacter
                };
            return Ok(Command::Edit {
                post,
                replaces: replaces.ok_or(AdmitError::InvalidPost)?,
                previous_admission: edit.previous,
                check,
            });
        }
        if self.reply.is_some() || !self.mentions.is_empty() {
            let state = txn.world(world).ok_or(AdmitError::InvalidPost)?;
            if let Some(reply) = self.reply
                && (!reply.uri.as_str().starts_with("at://")
                    || state
                        .admission(&reply.uri)
                        .is_none_or(|target| target.scene != post.scene || target.post != reply))
            {
                return Err(AdmitError::InvalidPost);
            }
            let mut seen = std::collections::BTreeSet::new();
            for member in self.mentions.into_iter().map(Did::new) {
                if member == post.author
                    || state.check_cast(&post.scene, &member).is_err()
                    || crate::spaces::access::roles_txn(txn, world, member.as_str())
                        .await?
                        .is_empty()
                    || !seen.insert(member)
                {
                    return Err(AdmitError::InvalidPost);
                }
            }
        }
        Ok(command(post, valid_character))
    }
}

impl Op for AdmitPublic {
    type Output = Applied;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Applied, AdmitError> {
        let Self {
            request,
            mut fetched,
            actor,
            npc_verified,
        } = self;
        // The cast can change while the author read is in flight. A decision
        // that won the race has priority over the new assignments.
        if let Some(actor) = &actor {
            actor.check_unused(txn).await?;
            if let Some(outcome) = receipt(
                txn,
                actor,
                &request,
                fetched.public.edit.as_ref().map(|proof| &proof.previous),
            )? {
                actor.consume(txn).await?;
                return Ok(Ok(outcome));
            }
            require_public_readback(txn, &request.world, Some(actor)).await?;
            actor.consume(txn).await?;
        } else {
            let check = require_public_readback(txn, &request.world, None).await;
            if matches!(check, Ok(()) | Err(AdmitError::SceneWritesClosing))
                && let Some(prior) = recorded_admission(txn, &fetched.author, &request, None)?
            {
                return Ok(Ok(prior));
            }
            check?;
        }
        let Request {
            op,
            world,
            post,
            replaces,
        } = request;
        let valid_character =
            npc_verified && fetched.public_character(txn).await? && fetched.valid_choices(txn, &post, false).await?;
        let effects = fetched.take_effects();
        let subject = actor.as_ref().map(|_| post.uri.clone());
        let read_back = ReadBack {
            post,
            author: fetched.author,
            scene: fetched.scene,
        };
        let decision = fetched
            .public
            .command(txn, &world, read_back, replaces, valid_character)
            .await?;
        let applied = txn.command_with_post(world, op, decision, effects).await?;
        if let (Some(actor), Some(subject)) = (actor, subject) {
            let outcome = applied.map_err(AdmitError::Rejected)?;
            let action = match &outcome {
                Outcome::Admitted(_) => Some("admit"),
                Outcome::Refused(_) => Some("refuseAdmission"),
                _ => None,
            };
            if let Some(action) = action {
                actor.audit(txn, action, subject.as_str()).await?;
            }
            return Ok(Ok(outcome));
        }
        Ok(applied)
    }
}

struct CheckRequest {
    actor: Actor,
    request: Request,
    previous: Option<StrongRef>,
}

fn receipt(
    txn: &Txn<'_>,
    actor: &Actor,
    request: &Request,
    previous: Option<&StrongRef>,
) -> Result<Option<Outcome>, AdmitError> {
    if actor.world != request.world {
        return Err(AdmitError::ActorMismatch);
    }
    if txn.operation_in_other_world(&actor.world, &request.op) {
        return Err(AdmitError::Rejected(Rejected::OperationReused(request.op.clone())));
    }
    recorded_admission(txn, &actor.member, request, previous)
}

fn recorded_admission(
    txn: &Txn<'_>,
    author: &Did,
    request: &Request,
    previous: Option<&StrongRef>,
) -> Result<Option<Outcome>, AdmitError> {
    let Request {
        op,
        world,
        post,
        replaces,
    } = request;
    txn.world(world)
        .and_then(|state| state.admission_receipt(op, author, post, replaces.as_ref(), previous))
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
        if let Some(outcome) = receipt(txn, &self.actor, &self.request, self.previous.as_ref())? {
            self.actor.consume(txn).await?;
            return Ok(Some(outcome));
        }
        require_public_readback(txn, &self.actor.world, Some(&self.actor)).await?;
        Ok(None)
    }
}
