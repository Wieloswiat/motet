//! Verify one explicitly requested player post without accepting a credential
//! from the caller or granting AppView authority access.

use std::time::Duration;

use atproto_record::tid::Tid;
use atproto_space::{RecordUri, SpaceUri};
use motet_lexicons::{Record, at_motet_pilot_post::Post, at_motet_pilot_scene::Scene};
use motet_rules::{Cid, SceneId};
use sha2::{Digest as _, Sha256};

use super::{Actor, AdmitError, Decision, Fetched, Handle, Op, Outcome, ReadBack, Request, Txn, command, receipt};
use crate::pds::{Pds, PrivateReadFailure};
use crate::publication::{self, PublicationError};
use crate::spaces::{self, MEMBERS_SCENE, SpaceError, SpaceInfo, credentials};

const PUBLICATION_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct PrivateRequest {
    actor: Actor,
    request: Request,
    uri: RecordUri,
    cid: atproto_dasl::Cid,
    intent: [u8; 32],
    fence: credentials::AdmissionFence,
}

impl PrivateRequest {
    fn new(actor: Actor, mut request: Request) -> Result<Self, AdmitError> {
        let uri = RecordUri::parse(request.post.uri.as_str()).map_err(|_| AdmitError::InvalidPrivatePost)?;
        if actor.world != request.world
            || actor.world.as_str() != uri.space.space_did
            || actor.member.as_str() != uri.author_did
        {
            return Err(AdmitError::ActorMismatch);
        }
        if request.replaces.is_some()
            || uri.author_did == uri.space.space_did
            || uri.collection != Post::NSID
            || uri.space.space_type.as_str() != MEMBERS_SCENE
            || Tid::decode(&uri.rkey).is_err()
            || Tid::decode(uri.space.space_key.as_str()).is_err()
            || uri.to_string() != request.post.uri.as_str()
        {
            return Err(AdmitError::InvalidPrivatePost);
        }
        let cid: atproto_dasl::Cid = request
            .post
            .cid
            .as_str()
            .parse()
            .map_err(|_| AdmitError::InvalidPrivatePost)?;
        request.post.cid = Cid::new(cid.to_string());
        let intent =
            Sha256::digest(serde_json::to_vec(&(&request.op, &request.post)).map_err(SpaceError::from)?).into();
        let fence = credentials::AdmissionFence::for_request(&actor, &request.op)?;
        Ok(Self {
            actor,
            request,
            uri,
            cid,
            intent,
            fence,
        })
    }

    fn read_back(&self) -> ReadBack {
        ReadBack {
            post: self.request.post.clone(),
            author: self.actor.member.clone(),
            scene: SceneId::new(self.uri.space.space_key.as_str()),
        }
    }

    async fn authorized(&self, txn: &Txn<'_>) -> Result<(SpaceInfo, atproto_space::storage::RecordRow), AdmitError> {
        if !crate::world::members_only_scenes(txn, &self.actor.world).await? {
            return Err(SpaceError::NotAuthorized.into());
        }
        let state = spaces::info_txn(txn, &self.uri.space)
            .await
            .map_err(|error| match error {
                SpaceError::NotFound | SpaceError::Deleted => SpaceError::NotAuthorized,
                other => other,
            })?;
        if state.deleted {
            return Err(SpaceError::NotAuthorized.into());
        }
        let scene = spaces::record_txn(txn, &self.uri.space, Scene::NSID, self.uri.space.space_key.as_str())
            .await?
            .ok_or(SpaceError::NotAuthorized)?;
        self.actor.check_space_read(txn, &self.uri.space).await?;
        Ok((state, scene))
    }

    async fn prior(&self, txn: &mut Txn<'_>) -> Result<Option<Outcome>, AdmitError> {
        self.actor.check_unused(txn).await?;
        let known = receipt(txn, &self.actor, &self.request, None)?;
        if known.is_some() {
            self.actor.consume(txn).await?;
        } else {
            super::require_new_admission(txn, &self.actor.world).await?;
        }
        Ok(known)
    }
}

enum Prepared<T> {
    Read(T),
    Done(Decision),
}

pub(crate) async fn admit_private(
    shard: &Handle,
    pds: &Pds,
    request: Request,
    actor: Actor,
) -> Result<(Decision, bool), AdmitError> {
    let private = PrivateRequest::new(actor, request)?;
    let decision = decide(shard, pds, &private).await?;
    let Decision::Decided(Ok(Outcome::Admitted(admission))) = &decision else {
        return Ok((decision, false));
    };
    let publication = CompletePublication {
        private,
        admission: admission.clone(),
    };
    // The decision already committed. A timeout neither cancels a queued
    // operation nor proves it did not publish. The background publisher can
    // recover it even if this caller leaves before enqueuing the completion.
    // A timeout can also mean the writer never checked release authority.
    let published = tokio::time::timeout(PUBLICATION_WAIT, shard.run(publication))
        .await
        .map_err(|_| AdmitError::PrivateUnconfirmed)?
        .map_err(PublicationError::from)??;
    Ok((decision, published))
}

struct CompletePublication {
    private: PrivateRequest,
    admission: motet_rules::world::Admission,
}

impl Op for CompletePublication {
    type Output = bool;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<bool, AdmitError> {
        let private = self.private;
        let (state, _) = private
            .authorized(txn)
            .await
            .map_err(|_| AdmitError::PrivateUnconfirmed)?;
        private
            .actor
            .check_fresh(txn)
            .await
            .map_err(|_| AdmitError::PrivateUnconfirmed)?;
        let inconsistent = || PublicationError::Invariant("matching private admission decision missing");
        let decided = receipt(txn, &private.actor, &private.request, None).map_err(|_| inconsistent())?;
        if !matches!(decided, Some(Outcome::Admitted(admitted)) if admitted == self.admission) {
            return Err(inconsistent().into());
        }
        match publication::complete_private(txn, &private.request.op, &self.admission, &state).await {
            Ok(()) => Ok(true),
            Err(PublicationError::PredecessorUnpublished) => Ok(false),
            Err(PublicationError::StaleAudience) => Err(AdmitError::PrivateUnconfirmed),
            Err(error) => Err(error.into()),
        }
    }
}

async fn decide(shard: &Handle, pds: &Pds, private: &PrivateRequest) -> Result<Decision, AdmitError> {
    let first = shard.run(Preflight(private.clone())).await??;
    let generation = match first {
        Prepared::Read(generation) => generation,
        Prepared::Done(decision) => return Ok(decision),
    };
    let target = match pds.private_target(&private.uri.author_did).await {
        Ok(target) => target,
        Err(failure) => return read_failed(shard, private, failure).await,
    };
    let minted = shard
        .run(Mint {
            private: private.clone(),
            generation,
            endpoint: target.endpoint.clone(),
        })
        .await??;
    let credentials::AdmissionGrant { grant, proof } = match minted {
        Prepared::Read(grant) => grant,
        Prepared::Done(decision) => return Ok(decision),
    };
    let verified = if let Some(remaining) = proof.remaining() {
        pds.verify_private(&target, &private.uri, &private.cid, &grant, remaining)
            .await
    } else {
        Err(PrivateReadFailure::AttemptExpired)
    };
    drop(grant);
    let retire = Retire {
        space: private.uri.space.clone(),
        jti: proof.claims.jti.clone(),
    };
    // The mint also queued timed retirement if the process stops here.
    let fetched = match verified {
        Ok(fetched) => fetched,
        Err(failure) => {
            shard.run(retire).await??;
            return read_failed(shard, private, failure).await;
        }
    };
    let error = match shard
        .run(Decide {
            private: private.clone(),
            proof,
            fetched,
        })
        .await
    {
        Ok(Ok(decision)) => return Ok(decision),
        Ok(Err(error)) => error,
        Err(error) => error.into(),
    };
    shard.run(retire).await??;
    Err(error)
}

async fn read_failed(
    shard: &Handle,
    private: &PrivateRequest,
    failure: PrivateReadFailure,
) -> Result<Decision, AdmitError> {
    if failure == PrivateReadFailure::Invariant {
        return Err(AdmitError::PrivateReadInvariant);
    }
    tracing::debug!(
        ?failure,
        "private admission point read did not verify the submitted version"
    );
    let pending = if failure == PrivateReadFailure::ChangedVersion {
        Decision::NotFound
    } else {
        Decision::Unreachable
    };
    match shard.run(Preflight(private.clone())).await?? {
        Prepared::Read(_) => Ok(pending),
        Prepared::Done(decision) => Ok(decision),
    }
}

struct Preflight(PrivateRequest);

impl Op for Preflight {
    type Output = Prepared<String>;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, AdmitError> {
        let (state, _) = self.0.authorized(txn).await?;
        if let Some(outcome) = self.0.prior(txn).await? {
            return Ok(Prepared::Done(Decision::Decided(Ok(outcome))));
        }
        if self.0.fence.is_busy(txn).await? {
            return Ok(Prepared::Done(Decision::Unreachable));
        }
        Ok(Prepared::Read(state.generation))
    }
}

struct Mint {
    private: PrivateRequest,
    generation: String,
    endpoint: String,
}

impl Op for Mint {
    type Output = Prepared<credentials::AdmissionGrant>;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, AdmitError> {
        let private = self.private;
        let (state, _) = private.authorized(txn).await?;
        if state.generation != self.generation {
            return Err(SpaceError::NotAuthorized.into());
        }
        if let Some(outcome) = private.prior(txn).await? {
            return Ok(Prepared::Done(Decision::Decided(Ok(outcome))));
        }
        let world = txn.world(&private.actor.world).ok_or(SpaceError::NotAuthorized)?;
        // Unlike the public path, a failed eligibility check must not mint a
        // private read credential to produce a more detailed refusal.
        if world.check(&private.read_back(), None).is_err() {
            return Err(SpaceError::NotAuthorized.into());
        }
        let grant = credentials::mint_admission(
            txn,
            state,
            &private.actor.member,
            self.endpoint,
            private.intent,
            private.fence,
        )
        .await?;
        Ok(grant.map_or(Prepared::Done(Decision::Unreachable), Prepared::Read))
    }
}

struct Decide {
    private: PrivateRequest,
    proof: credentials::AdmissionProof,
    fetched: Fetched,
}

impl Op for Decide {
    type Output = Decision;
    type Error = AdmitError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Decision, AdmitError> {
        let private = self.private;
        let (state, row) = private.authorized(txn).await?;
        if let Some(outcome) = private.prior(txn).await? {
            credentials::retire_admission(txn, &private.uri.space, &self.proof.claims.jti).await?;
            return Ok(Decision::Decided(Ok(outcome)));
        }
        credentials::recheck_admission(
            txn,
            &state,
            &private.actor.member,
            &self.proof,
            private.intent,
            &private.fence,
        )
        .await?;
        // The rules command checks current cast, open state and sanctions.
        // Token consumption, decision, audit and the publication intent commit together.
        private.actor.consume(txn).await?;
        let post = private.read_back();
        let scene: Scene = atproto_dasl::from_slice(&row.value).map_err(|_| AdmitError::PrivateReadInvariant)?;
        let roles = scene.member_roles.as_deref().unwrap_or_default();
        if scene.characters.is_some() || !motet_lexicons::valid_member_roles(roles, &scene.cast) {
            return Err(AdmitError::PrivateReadInvariant);
        }
        let mut fetched = self.fetched;
        let own_role = fetched.character.is_none()
            && motet_lexicons::valid_member_character(
                post.author.as_str(),
                &fetched.register,
                fetched.member_character.as_deref(),
                roles,
            );
        let valid_character =
            (own_role || fetched.public.npc.is_some()) && fetched.valid_choices(txn, &post.post, true).await?;
        let outcome = txn
            .command_with_post(
                private.actor.world.clone(),
                private.request.op,
                command(post, valid_character),
                fetched.take_effects(),
            )
            .await?
            .map_err(AdmitError::Rejected)?;
        if let Some(action) = match &outcome {
            Outcome::Admitted(_) => Some("admit"),
            Outcome::Refused(_) => Some("refuseAdmission"),
            _ => None,
        } {
            private
                .actor
                .audit(txn, action, private.request.post.uri.as_str())
                .await?;
        }
        credentials::retire_admission(txn, &private.uri.space, &self.proof.claims.jti).await?;
        Ok(Decision::Decided(Ok(outcome)))
    }
}

struct Retire {
    space: SpaceUri,
    jti: String,
}

impl Op for Retire {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        credentials::retire_admission(txn, &self.space, &self.jti).await
    }
}
