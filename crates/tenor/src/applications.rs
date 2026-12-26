//! Only the applicant, the owner and explicitly approved reviewers see active
//! answers. Keep answers and notes out of repos, Spaces, audits and receipts.

mod draft;
mod reviewers;

use std::collections::BTreeSet;

use atproto_lexicon::validation::syntax::validate_record_key;
use atproto_record::{datetime::Datetime, tid::Tid};
use atproto_space::{SpaceUri, space_repo::OpAction};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use motet_lexicons::at_motet_pilot_play_applications::{ApplicationsInput, ApplicationsOutput, NSID, Reviewer};
use motet_lexicons::at_motet_pilot_worlddefs::{Application, CharacterDraft, Config, Details, Recruiting, Settings};
use motet_lexicons::group_opensocial_membership::Membership;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use self::reviewers::Reviewers;
use crate::authorization::{Actor, require_active_world};
use crate::membership::Roster;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError};
use crate::store::keys;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 32 * 1024,
};

const MAX_PENDING: usize = 100;
const PAGE_SIZE: usize = 10;

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            let request: ApplicationsInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.valid() {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
            if actor.world == actor.member || validate_record_key(actor.member.as_str()).is_err() {
                return Err(invalid());
            }
            let result = shard
                .run(Manage { actor, request })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid application request".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "application action not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "application action conflicts with current state".into(),
        },
        SpaceError::Invalid(_) => invalid(),
        _ => XrpcError::Internal,
    }
}

struct Manage {
    actor: Actor,
    request: ApplicationsInput,
}

struct Recruitment {
    settings: Settings,
    /// The terms revision does not depend on reviewer appointments.
    revision: String,
    roster: Roster,
    available: i64,
    expired: bool,
}

fn form(settings: &Settings) -> Option<&Recruiting> {
    settings.details.config.as_ref()?.recruiting.as_ref()
}

/// Name what an applicant agrees to: the join policy, the notice, the rules
/// shown with the form and its questions. The settings revision changes with
/// every save, so a new theme would discard each pending application. The
/// writer checks the audience, seats and deadline on each request instead.
fn terms(settings: &Settings) -> Result<String, SpaceError> {
    // Name every field, so that a new setting cannot compile until someone
    // decides whether a change to it needs the applicant's agreement.
    let Details {
        join_policy,
        config,
        display_name: _,
        description: _,
        extra: _,
    } = &settings.details;
    let terms = config.as_ref().map(|config| {
        let Config {
            pace,
            post_length,
            rules,
            content,
            off_screen,
            never,
            recruiting,
            sheet_fields: _,
            sheet_mappings: _,
            archived: _,
            announcement: _,
            locations: _,
            arcs: _,
            genre: _,
            language: _,
            system: _,
            tags: _,
            theme: _,
            extra: _,
        } = config;
        let recruiting = recruiting.as_ref().map(|recruiting| {
            let Recruiting {
                title,
                notice,
                fields,
                closes_at: _,
                seats: _,
                extra: _,
            } = recruiting;
            (title, notice, fields.as_deref().unwrap_or_default())
        });
        // An editor may save an empty list where there was none.
        let lines = [content, off_screen, never].map(|labels| labels.as_deref().unwrap_or_default());
        (pace, post_length, rules, lines, recruiting)
    });
    // Keep existing terms valid for pending submissions with no sheet settings.
    let source = match config {
        Some(config) if config.sheet_fields.is_some() || config.sheet_mappings.is_some() => serde_json::to_vec(&(
            &settings.world,
            join_policy,
            terms,
            &config.sheet_fields,
            &config.sheet_mappings,
        ))?,
        _ => serde_json::to_vec(&(&settings.world, join_policy, terms))?,
    };
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(source)))
}

impl Recruitment {
    async fn current(txn: &Txn<'_>, settings: Settings, roster: Roster) -> Result<Self, SpaceError> {
        if !settings.public || settings.members_only || !settings.details.valid() {
            return Err(SpaceError::NotAuthorized);
        }
        let recruiting = form(&settings);
        let seats = recruiting.and_then(|r| r.seats);
        let deadline = recruiting
            .and_then(|r| r.closes_at.as_deref())
            .map(DateTime::parse_from_rfc3339)
            .transpose()
            .map_err(|_| SpaceError::Conflict)?;
        let available = roster.available(txn, seats).await?;
        Ok(Self {
            revision: terms(&settings)?,
            settings,
            roster,
            available,
            expired: deadline.is_some_and(|time| time <= Utc::now()),
        })
    }

    /// Answer for the caller's side: can this player join or submit, or can
    /// the owner approve? The deadline stops new requests, not decisions about
    /// those already sent. If the owner asks for changes, the applicant can
    /// still make them. Otherwise that request could never be approved.
    fn closed(&self, action: &str, application: Option<&Application>) -> bool {
        let details = &self.settings.details;
        let review = matches!(action, "list" | "accept" | "decline" | "revise");
        let invited_back = details.join_policy == "approval" && application.is_some_and(|app| app.status == "revise");
        // A legacy profile alone never opted in to automatic membership.
        details
            .config
            .as_ref()
            .is_none_or(|config| config.archived == Some(true))
            || details.join_policy == "invite"
            || self.available == 0
            || (self.expired && !review && !invited_back)
    }

    async fn require_open(
        &self,
        txn: &Txn<'_>,
        request: &ApplicationsInput,
        target: &str,
        application: Option<&Application>,
    ) -> Result<(), SpaceError> {
        if self.closed(&request.action, application) || request.revision.as_ref() != Some(&self.revision) {
            return Err(SpaceError::Conflict);
        }
        let policy = if request.action == "join" { "open" } else { "approval" };
        if self.settings.details.join_policy != policy {
            return Err(SpaceError::NotAuthorized);
        }
        self.roster.require_outside(txn, target).await
    }
}

impl Op for Manage {
    type Output = ApplicationsOutput;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let Self { actor, mut request } = self;
        // Read and mutation actions share a method. A status token must not
        // authorize another request with a different body.
        actor.consume(txn).await?;
        let info = require_active_world(txn, &actor.world).await?;
        let owner = info.owner == actor.member;
        let manage = matches!(request.action.as_str(), "appoint" | "revoke");
        if manage && !owner {
            return Err(SpaceError::NotAuthorized);
        }
        let roster = Roster::public(txn, info).await?;
        let reviewers = Reviewers::current(txn, &actor.world).await?;
        let appointment = reviewers.appointment(txn, &actor).await?;
        let review = request.action == "list" || request.member.is_some();
        let delegated = if review && !owner {
            Some(appointment.ok_or(SpaceError::NotAuthorized)?)
        } else {
            None
        };
        if owner || appointment.is_some() || matches!(request.action.as_str(), "join" | "submit") {
            roster.authorize(txn, NSID).await?;
        }
        let settings = crate::management::current(txn, &actor.world).await?;
        let mut recruitment = Recruitment::current(txn, settings, roster).await?;
        let target_did = request.member.take();
        let target = target_did.as_deref().unwrap_or(actor.member.as_str());
        let visible = if let Some(reviewer) = delegated
            && request.action != "list"
        {
            let index = keys::pending_application(&actor.world, target);
            let grants = txn.get(&index).await?.unwrap_or_default();
            reviewers::shared(txn, &index, &grants, reviewer)?
        } else {
            true
        };
        recruitment
            .change_once(txn, &actor, &mut request, target, &reviewers, visible)
            .await?;
        // Retries return current state, never withdrawn answers or revoked access.
        let member = !spaces::access::roles_txn(txn, &actor.world, actor.member.as_str())
            .await?
            .is_empty();
        let mut draft = None;
        let (applications, cursor) = if request.action == "list" {
            list(txn, &actor.world, request.cursor.as_deref(), delegated).await?
        } else if manage || !visible || (delegated.is_some() && request.action != "revise") {
            // A retry after another decision must not reveal a terminal note.
            (Vec::new(), None)
        } else {
            let stored = load(txn, &actor.world, target).await?;
            // A receipt outlives the draft. It cannot authorize publication
            // after discard, departure or a new application.
            if request.action == "reserveCharacter" {
                let current = stored.as_ref().is_some_and(|entry| {
                    request.version.as_ref() == Some(&entry.application.version)
                        && entry.draft.as_ref().and_then(|draft| draft.publication_key.as_ref()) == request.op.as_ref()
                });
                if !member || !current {
                    return Err(SpaceError::Conflict);
                }
                crate::world::require_writable(txn, &actor.world).await?;
            }
            let application = stored.map(|stored| {
                if member && request.action == "status" && stored.application.status == "accepted" {
                    draft = stored.draft;
                }
                stored.application
            });
            (application.into_iter().collect(), None)
        };
        let invited = !member
            && txn
                .get(&keys::invitation(&actor.world, actor.member.as_str()))
                .await?
                .is_some();
        let remaining = form(&recruitment.settings)
            .and_then(|r| r.seats)
            .map(|_| recruitment.available);
        let reviewer = appointment.is_some().then_some(true);
        let reviewers = if manage {
            Reviewers::current(txn, &actor.world).await?
        } else {
            reviewers
        };
        Ok(ApplicationsOutput {
            draft,
            reviewer,
            review_revision: reviewers.revision,
            reviewers: (owner && (manage || matches!(request.action.as_str(), "status" | "list")))
                .then_some(reviewers.entries),
            closed: recruitment.closed(&request.action, applications.first()),
            member,
            invited: invited.then_some(true),
            world: request.world,
            revision: recruitment.revision,
            join_policy: recruitment.settings.details.join_policy.clone(),
            details: recruitment.settings.details,
            remaining,
            applications,
            cursor,
            extra: serde_json::Map::new(),
        })
    }
}

impl Recruitment {
    async fn change_once(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        request: &mut ApplicationsInput,
        target: &str,
        reviewers: &Reviewers,
        visible: bool,
    ) -> Result<(), SpaceError> {
        let Some(op) = &request.op else { return Ok(()) };
        let key = keys::application_operation(&actor.world, &actor.member, op);
        let digest = Sha256::digest(spaces::encode(&(target, &request))?);
        if let Some(previous) = txn.get(&key).await? {
            if txn.open_application(&key, &previous)? != digest.as_slice() {
                return Err(SpaceError::Conflict);
            }
            return Ok(());
        }
        if !visible {
            return Err(SpaceError::NotAuthorized);
        }
        if !matches!(
            request.action.as_str(),
            "withdraw" | "decline" | "revoke" | "discardDraft"
        ) {
            crate::world::require_writable(txn, &actor.world).await?;
        }
        if matches!(request.action.as_str(), "appoint" | "revoke") {
            reviewers.change(txn, actor, request, target).await?;
        } else {
            self.change(txn, actor, request, target, reviewers).await?;
        }
        let receipt = txn.seal_application(&key, &digest)?;
        txn.put(key, receipt.into());
        Ok(())
    }

    async fn change(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        request: &mut ApplicationsInput,
        target: &str,
        reviewers: &Reviewers,
    ) -> Result<(), SpaceError> {
        let action = request.action.as_str();
        if action == "join" {
            self.require_open(txn, request, target, None).await?;
            self.roster.join(txn, target).await?;
            self.available -= 1;
            return actor
                .audit(txn, &format!("{NSID}.join"), &format!("at://{target}"))
                .await;
        }
        let previous = load(txn, &actor.world, target).await?;
        let current = previous.as_ref().map(|stored| &stored.application);
        if matches!(action, "submit" | "accept") {
            self.require_open(txn, request, target, current).await?;
        }
        if current.map(|app| &app.version) != request.version.as_ref() {
            return Err(SpaceError::Conflict);
        }
        let stored = if action == "submit" {
            // Only a submission replaces the audience. Asking for changes
            // preserves it, even if the owner has since added reviewers.
            let index = keys::pending_application(&actor.world, target);
            let consent = reviewers.consent(txn, &index, request.review_revision.as_deref())?;
            txn.put(index, consent);
            self.submit(request, target)?
        } else if matches!(action, "discardDraft" | "reserveCharacter") {
            let mut prior = previous
                .filter(|stored| stored.application.status == "accepted")
                .ok_or(SpaceError::Conflict)?;
            let draft = prior.draft.as_mut().ok_or(SpaceError::Conflict)?;
            if action == "discardDraft" {
                prior.draft = None;
            } else {
                if draft.publication_key.is_some() {
                    return Err(SpaceError::Conflict);
                }
                draft.publication_key.clone_from(&request.op);
            }
            prior
        } else {
            let mut prior = previous
                .filter(|stored| active(&stored.application))
                .ok_or(SpaceError::Conflict)?;
            let app = &mut prior.application;
            app.version = Tid::new().to_string();
            app.updated_at = Datetime::now().into_string();
            app.note = request.note.take();
            app.status = match action {
                "withdraw" => "withdrawn",
                "decline" => "declined",
                "revise" if app.status == "pending" => "revise",
                "accept" if app.status == "pending" && app.revision == self.revision => {
                    self.roster.join(txn, target).await?;
                    self.available -= 1;
                    "accepted"
                }
                _ => return Err(SpaceError::Conflict),
            }
            .into();
            if app.status != "accepted" {
                prior.draft = None;
            }
            if !active(app) {
                app.fields = None;
                app.answers = None;
            }
            prior
        };
        store(txn, &actor.world, &stored).await?;
        // An applicant acts for themselves. Audit World decisions without
        // disclosing the applicant's identity or private text to other GMs.
        if matches!(request.action.as_str(), "accept" | "decline" | "revise") {
            actor
                .audit(
                    txn,
                    &format!("{NSID}.{}", request.action),
                    &format!("at://{}", actor.world),
                )
                .await?;
        }
        Ok(())
    }

    fn submit(&self, request: &mut ApplicationsInput, target: &str) -> Result<Stored, SpaceError> {
        let config = self.settings.details.config.as_ref().ok_or(SpaceError::Conflict)?;
        let fields = config
            .recruiting
            .as_ref()
            .and_then(|r| r.fields.as_ref())
            .ok_or(SpaceError::Conflict)?;
        let answers = request.answers.take().ok_or(SpaceError::Conflict)?;
        let draft = if request.keep_draft == Some(true) {
            Some(draft::snapshot(config, &answers)?)
        } else {
            None
        };
        let application = Application {
            member: target.into(),
            revision: self.revision.clone(),
            fields: Some(fields.clone()),
            answers: Some(answers),
            note: None,
            status: "pending".into(),
            version: Tid::new().to_string(),
            updated_at: Datetime::now().into_string(),
            extra: serde_json::Map::new(),
        };
        Ok(Stored { application, draft })
    }
}

// Keep the legacy application shape when no draft exists. The optional draft
// shares its encryption and lifetime, but is never part of a reviewable row.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    application: Application,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft: Option<CharacterDraft>,
}

impl Stored {
    fn valid(&self) -> bool {
        self.application.valid()
            && self
                .draft
                .as_ref()
                .is_none_or(|draft| matches!(self.application.status.as_str(), "pending" | "accepted") && draft.valid())
    }
}

fn active(application: &Application) -> bool {
    matches!(application.status.as_str(), "pending" | "revise")
}

// Every membership write revokes review and supersedes pending requests.
// A promotion does not end the applicant's membership or discard their draft.
pub(crate) async fn supersede(
    txn: &mut Txn<'_>,
    world: &Did,
    target: &str,
    action: OpAction,
) -> Result<(), SpaceError> {
    txn.delete(keys::application_reviewer(world, target));
    txn.delete(keys::pending_application(world, target));
    if action == OpAction::Update
        && load(txn, world, target)
            .await?
            .is_some_and(|stored| stored.application.status == "accepted")
        && !spaces::access::roles_txn(txn, world, target).await?.is_empty()
    {
        return Ok(());
    }
    txn.delete(keys::application(world, target));
    Ok(())
}

// A role can be retired and restored without touching the membership record.
// Check the bounded roster at retirement, not the history of applications.
pub(crate) async fn reconcile_retired_roles(
    txn: &mut Txn<'_>,
    world: &Did,
    members: &SpaceUri,
    retired: &BTreeSet<String>,
) -> Result<(), SpaceError> {
    if crate::world::members_only_scenes(txn, world).await? || !crate::management::configured(txn, world).await? {
        return Ok(());
    }
    for (_, raw) in crate::membership::roster_rows(txn, world, members).await? {
        let record = spaces::decode(&raw)?;
        let membership: Membership = spaces::record_value(&record)?;
        if !membership.roles.iter().any(|role| retired.contains(role)) {
            continue;
        }
        let member = &membership.member;
        if spaces::access::roles_txn(txn, world, member).await?.is_empty()
            && load(txn, world, member)
                .await?
                .is_some_and(|stored| stored.application.status == "accepted")
        {
            txn.delete(keys::application(world, member));
        }
    }
    Ok(())
}

// The activity list has no review target and never receives answers or notes.
pub(crate) async fn own_status(
    txn: &Txn<'_>,
    world: &Did,
    actor: &Did,
) -> Result<Option<(String, String)>, SpaceError> {
    Ok(load(txn, world, actor.as_str())
        .await?
        .map(|stored| stored.application)
        .filter(|app| matches!(app.status.as_str(), "pending" | "revise" | "accepted" | "declined"))
        .map(|app| (app.status, app.updated_at)))
}

async fn load(txn: &Txn<'_>, world: &Did, target: &str) -> Result<Option<Stored>, SpaceError> {
    let key = keys::application(world, target);
    let Some(raw) = txn.get(&key).await? else {
        return Ok(None);
    };
    let stored: Stored = spaces::decode(&txn.open_application(&key, &raw)?)?;
    if stored.application.member != target || !stored.valid() {
        return Err(SpaceError::Conflict);
    }
    Ok(Some(stored))
}

async fn store(txn: &mut Txn<'_>, world: &Did, stored: &Stored) -> Result<(), SpaceError> {
    let application = &stored.application;
    if !stored.valid() {
        return Err(SpaceError::Invalid("invalid application".into()));
    }
    let key = keys::application(world, &application.member);
    let sealed = txn.seal_application(&key, &spaces::encode(stored)?)?;
    txn.put(key, sealed.into());
    if active(application) {
        let pending = txn.scan(&keys::pending_application(world, ""), MAX_PENDING + 1).await?;
        if pending.len() > MAX_PENDING {
            return Err(SpaceError::Conflict);
        }
    } else {
        txn.delete(keys::pending_application(world, &application.member));
    }
    Ok(())
}

async fn list(
    txn: &Txn<'_>,
    world: &Did,
    cursor: Option<&str>,
    delegated: Option<&Reviewer>,
) -> Result<(Vec<Application>, Option<String>), SpaceError> {
    // Scan only the bounded active DID index. Historical decisions and
    // private answers for other pages never enter this request.
    let prefix = keys::pending_application(world, "");
    let mut applications = Vec::with_capacity(PAGE_SIZE);
    for (key, grants) in txn.scan(&prefix, MAX_PENDING).await? {
        let target = key
            .strip_prefix(prefix.as_slice())
            .and_then(|raw| std::str::from_utf8(raw).ok())
            .ok_or(SpaceError::Conflict)?;
        if cursor.is_some_and(|after| target <= after) {
            continue;
        }
        if let Some(reviewer) = delegated
            && !reviewers::shared(txn, &key, &grants, reviewer)?
        {
            continue;
        }
        if applications.len() == PAGE_SIZE {
            let next = applications.last().map(|app: &Application| app.member.clone());
            return Ok((applications, next));
        }
        applications.push(
            load(txn, world, target)
                .await?
                .map(|stored| stored.application)
                .filter(active)
                .ok_or(SpaceError::Conflict)?,
        );
    }
    Ok((applications, None))
}
