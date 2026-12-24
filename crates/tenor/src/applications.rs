//! Applications belong to the applicant and World owner. Never copy answers
//! or notes into a repo, Space, audit subject or operation receipt.

use atproto_lexicon::validation::syntax::validate_record_key;
use atproto_record::{datetime::Datetime, tid::Tid};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use motet_lexicons::at_motet_pilot_play_applications::{ApplicationsInput, ApplicationsOutput, NSID};
use motet_lexicons::at_motet_pilot_worlddefs::{Application, Config, Details, Recruiting, Settings};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Kind, Method, XrpcError};
use sha2::{Digest as _, Sha256};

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
    /// See [`terms`]. Every revision in this method's contract is this one.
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
    let config = config.as_ref().map(|config| {
        let Config {
            pace,
            post_length,
            rules,
            content,
            off_screen,
            never,
            recruiting,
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
    let source = serde_json::to_vec(&(&settings.world, join_policy, config))?;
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
        details.config.is_none()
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
        let review = request.action == "list" || request.member.is_some();
        if review && actor.member != info.owner {
            return Err(SpaceError::NotAuthorized);
        }
        let roster = Roster::public(txn, info).await?;
        if review || matches!(request.action.as_str(), "join" | "submit") {
            roster.authorize(txn, NSID).await?;
        }
        let settings = crate::management::current(txn, &actor.world).await?;
        let mut recruitment = Recruitment::current(txn, settings, roster).await?;
        let target_did = request.member.take();
        let target = target_did.as_deref().unwrap_or(actor.member.as_str());
        if let Some(op) = &request.op {
            let key = keys::application_operation(&actor.world, &actor.member, op);
            let digest = Sha256::digest(spaces::encode(&(target, &request))?);
            if let Some(previous) = txn.get(&key).await? {
                if txn.open_application(&key, &previous)? != digest.as_slice() {
                    return Err(SpaceError::Conflict);
                }
            } else {
                recruitment.change(txn, &actor, &mut request, target).await?;
                let receipt = txn.seal_application(&key, &digest)?;
                txn.put(key, receipt.into());
            }
        }
        // Retries return current state, never withdrawn answers or revoked access.
        let (applications, cursor) = if request.action == "list" {
            list(txn, &actor.world, request.cursor.as_deref()).await?
        } else {
            (load(txn, &actor.world, target).await?.into_iter().collect(), None)
        };
        let member = !spaces::access::roles_txn(txn, &actor.world, actor.member.as_str())
            .await?
            .is_empty();
        let invited = !member
            && txn
                .get(&keys::invitation(&actor.world, actor.member.as_str()))
                .await?
                .is_some();
        let remaining = form(&recruitment.settings)
            .and_then(|r| r.seats)
            .map(|_| recruitment.available);
        Ok(ApplicationsOutput {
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
    async fn change(
        &mut self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        request: &mut ApplicationsInput,
        target: &str,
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
        if matches!(action, "submit" | "accept") {
            self.require_open(txn, request, target, previous.as_ref()).await?;
        }
        if previous.as_ref().map(|app| &app.version) != request.version.as_ref() {
            return Err(SpaceError::Conflict);
        }
        let mut application = if action == "submit" {
            let fields = form(&self.settings)
                .and_then(|r| r.fields.as_ref())
                .ok_or(SpaceError::Conflict)?;
            Application {
                member: target.into(),
                revision: self.revision.clone(),
                fields: Some(fields.clone()),
                answers: request.answers.take(),
                note: None,
                status: "pending".into(),
                version: Tid::new().to_string(),
                updated_at: Datetime::now().into_string(),
                extra: serde_json::Map::new(),
            }
        } else {
            let mut app = previous.filter(active).ok_or(SpaceError::Conflict)?;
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
            app
        };
        if !active(&application) {
            application.fields = None;
            application.answers = None;
        }
        store(txn, &actor.world, &application).await?;
        // An applicant acts for themselves. Audit World decisions without
        // disclosing the applicant's identity or private text to other GMs.
        if matches!(action, "accept" | "decline" | "revise") {
            actor
                .audit(txn, &format!("{NSID}.{action}"), &format!("at://{}", actor.world))
                .await?;
        }
        Ok(())
    }
}

fn active(application: &Application) -> bool {
    matches!(application.status.as_str(), "pending" | "revise")
}

// A grant or removal (including a generic Space write) supersedes pending
// requests. Reviewing a stale request must never undo a later removal.
pub(crate) fn supersede(txn: &mut Txn<'_>, world: &Did, target: &str) {
    txn.delete(keys::application(world, target));
    txn.delete(keys::pending_application(world, target));
}

async fn load(txn: &Txn<'_>, world: &Did, target: &str) -> Result<Option<Application>, SpaceError> {
    let key = keys::application(world, target);
    let Some(raw) = txn.get(&key).await? else {
        return Ok(None);
    };
    let application: Application = spaces::decode(&txn.open_application(&key, &raw)?)?;
    if application.member != target || !application.valid() {
        return Err(SpaceError::Conflict);
    }
    Ok(Some(application))
}

async fn store(txn: &mut Txn<'_>, world: &Did, application: &Application) -> Result<(), SpaceError> {
    if !application.valid() {
        return Err(SpaceError::Invalid("invalid application".into()));
    }
    let key = keys::application(world, &application.member);
    let sealed = txn.seal_application(&key, &spaces::encode(application)?)?;
    txn.put(key, sealed.into());
    let index = keys::pending_application(world, &application.member);
    if active(application) {
        txn.put(index, Bytes::new());
        let pending = txn.scan(&keys::pending_application(world, ""), MAX_PENDING + 1).await?;
        if pending.len() > MAX_PENDING {
            return Err(SpaceError::Conflict);
        }
    } else {
        txn.delete(index);
    }
    Ok(())
}

async fn list(
    txn: &Txn<'_>,
    world: &Did,
    cursor: Option<&str>,
) -> Result<(Vec<Application>, Option<String>), SpaceError> {
    // Scan only the bounded active DID index. Historical decisions and
    // private answers for other pages never enter this request.
    let prefix = keys::pending_application(world, "");
    let mut applications = Vec::with_capacity(PAGE_SIZE);
    for (key, _) in txn.scan(&prefix, MAX_PENDING).await? {
        let target = key
            .strip_prefix(prefix.as_slice())
            .and_then(|raw| std::str::from_utf8(raw).ok())
            .ok_or(SpaceError::Conflict)?;
        if cursor.is_some_and(|after| target <= after) {
            continue;
        }
        if applications.len() == PAGE_SIZE {
            let next = applications.last().map(|app: &Application| app.member.clone());
            return Ok((applications, next));
        }
        applications.push(
            load(txn, world, target)
                .await?
                .filter(active)
                .ok_or(SpaceError::Conflict)?,
        );
    }
    Ok((applications, None))
}
