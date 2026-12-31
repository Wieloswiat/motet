//! Invitations are private shard state. Only acceptance creates a membership,
//! through the same Space write that reconciles credential and writer access.

use std::sync::Arc;

use atproto_lexicon::validation::syntax::validate_did;
use atproto_oauth::scopes::SpaceAction;
use atproto_record::{record_key::check_record_key, tid::Tid};
use atproto_space::{SpaceUri, space_repo::OpAction};
use axum::http::StatusCode;
use bytes::Bytes;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_play_membership::{Entry, NSID};
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::group_opensocial_permissions::Permissions;
use motet_lexicons::group_opensocial_role::Role;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};

use crate::authorization::{Actor, Policy, require_active_world};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, AccessRecord, SpaceError, SpaceInfo, SpaceWrite, WORLD_MEMBER_ROLE};
use crate::store::keys;
use crate::world::{self, SceneReadPolicy, WorldInfo};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

pub(crate) const MAX_ENTRIES: usize = 100;
// Leave room for custom roles without scanning an unbounded legacy roster.
const MAX_ROSTER: usize = 256;
// Every live Space can carry an independent role grant. Refuse an incomplete
// check rather than granting the role based on only the first page.
const MAX_SPACES: usize = 4096;

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    members_play: bool,
    players: Option<Arc<crate::invited::Players>>,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        let players = players.clone();
        async move {
            if !input.params.is_empty() {
                return Err(invalid());
            }
            let request: Request = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            request.validate()?;
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(error)?;
            // Authentication may have seen a public World. In invited mode
            // only a checked player may cross into a private transaction.
            let mut operation = Manage {
                actor,
                action: request.action,
                op: request.op,
                expected_private: request.members_only,
                members_play: members_play
                    && (players.is_none() || input.auth.get::<crate::invited::ActivePlayer>().is_some()),
            };
            if let Some(players) = players
                && operation.members_play
                && matches!(operation.action, Action::Invite { .. })
            {
                operation = shard
                    .run(CheckInvite(operation))
                    .await
                    .map_err(|_| XrpcError::Internal)?
                    .map_err(error)?;
                if let Action::Invite { member } = &operation.action
                    && operation.expected_private == Some(true)
                {
                    // An ineligible invitee is not a session failure. Leave transient host errors retryable.
                    players.check(member).await.map_err(|failure| match failure {
                        XrpcError::AuthRequired => error(SpaceError::NotAuthorized),
                        other => other,
                    })?;
                }
            }
            let result = shard
                .run(operation)
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid membership request".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "membership action not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "membership action conflicts with current state".into(),
        },
        _ => XrpcError::Internal,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    world: String,
    members_only: Option<bool>,
    op: Option<String>,
    #[serde(flatten)]
    action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Status {},
    Invite { member: String },
    Accept { revision: String },
    Decline { revision: String },
    Leave { revision: String },
    Cancel { member: String, revision: String },
    Remove { member: String, revision: String },
}

impl Request {
    fn validate(&self) -> Result<(), XrpcError> {
        validate_did(&self.world).map_err(|_| invalid())?;
        if matches!(self.action, Action::Status {}) != self.op.is_none() {
            return Err(invalid());
        }
        if let Some(op) = &self.op {
            check_record_key(op).map_err(|_| invalid())?;
        }
        if let Action::Invite { member } | Action::Cancel { member, .. } | Action::Remove { member, .. } = &self.action
        {
            validate_did(member).map_err(|_| invalid())?;
            check_record_key(member).map_err(|_| invalid())?;
            if member == &self.world {
                return Err(invalid());
            }
        }
        if let Action::Accept { revision }
        | Action::Decline { revision }
        | Action::Leave { revision }
        | Action::Cancel { revision, .. }
        | Action::Remove { revision, .. } = &self.action
            && (!(1..=512).contains(&revision.len()) || revision.chars().any(char::is_control))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "lowercase", rename_all_fields = "camelCase")]
enum Status {
    Owner {
        members_only: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
        invitations: Vec<Entry>,
        members: Vec<Entry>,
    },
    Member {
        members_only: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    Invited {
        members_only: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
        revision: String,
    },
    Outside,
}

struct Manage {
    actor: Actor,
    op: Option<String>,
    action: Action,
    expected_private: Option<bool>,
    members_play: bool,
}

// Check the owner and audience before asking the player host about an invitee.
// Don't spend the token or hold the writer while the host responds.
struct CheckInvite(Manage);

impl Op for CheckInvite {
    type Output = Manage;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Manage, SpaceError> {
        let mut operation = self.0;
        operation.actor.check_unused(txn).await?;
        let (roster, _) = operation.roster(txn).await?;
        operation.expected_private = Some(roster.private);
        Ok(operation)
    }
}

impl Manage {
    async fn roster(&self, txn: &Txn<'_>) -> Result<(Roster, bool), SpaceError> {
        let actor = &self.actor;
        let info = require_active_world(txn, &actor.world).await?;
        let private = match world::scene_read_policy(txn, &actor.world).await? {
            SceneReadPolicy::Public => false,
            SceneReadPolicy::MembersOnly if self.members_play => true,
            SceneReadPolicy::MembersOnly | SceneReadPolicy::Closing(_) => return Err(SpaceError::NotAuthorized),
        };
        let converted = private && world::converted(txn, &actor.world).await?;
        // Play discovers both kinds of World. Only an unchanged audience
        // permits a legacy client to omit its intent, even on an exact retry.
        let allowed = match self.expected_private {
            Some(true) => private || self.op.is_none(),
            Some(false) => !private,
            None => !converted,
        };
        if !allowed {
            return Err(SpaceError::NotAuthorized);
        }
        let members = spaces::world_space(&actor.world, spaces::MEMBERS)?;
        let roster = Roster { info, members, private };
        if roster.info.owner == actor.member {
            roster.policy(txn).await?;
            if converted {
                crate::member_overview::require_directory(txn, actor).await?;
            }
        } else if matches!(
            self.action,
            Action::Invite { .. } | Action::Cancel { .. } | Action::Remove { .. }
        ) {
            return Err(SpaceError::NotAuthorized);
        }
        Ok((roster, converted))
    }
}

impl Op for Manage {
    type Output = Status;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Status, SpaceError> {
        let actor = &self.actor;
        // Status uses the same service method as a mutation. Spending that
        // token prevents a second request from changing the body to a write.
        actor.consume(txn).await?;
        let (roster, converted) = self.roster(txn).await?;
        if let Some(op) = &self.op {
            let key = keys::membership_operation(&actor.world, &actor.member, op);
            // Keep existing receipt bytes until conversion. Relabelling an old
            // public request as private must not recover a roster or a grant.
            let intent = if converted {
                spaces::encode(&("membersOnly", &self.action))?
            } else {
                spaces::encode(&self.action)?
            };
            if let Some(previous) = txn.get(&key).await? {
                if previous != intent {
                    return Err(SpaceError::Conflict);
                }
            } else {
                roster.change(txn, actor, &self.action).await?;
                txn.put(key, intent);
            }
        }
        // Never replay an old roster or resurrect an expired relationship.
        let status = roster.status(txn, &actor.member).await?;
        if converted && matches!(status, Status::Member { .. }) {
            crate::member_overview::require_directory(txn, actor).await?;
        }
        Ok(status)
    }
}

pub(crate) struct Roster {
    info: WorldInfo,
    members: SpaceUri,
    private: bool,
}

pub(crate) async fn roster_rows(
    txn: &Txn<'_>,
    world: &Did,
    members: &SpaceUri,
) -> Result<Vec<(Bytes, Bytes)>, SpaceError> {
    let prefix = keys::space_records(world, members, Some(Membership::NSID));
    let rows = txn.scan(&prefix, MAX_ROSTER + 1).await?;
    if rows.len() > MAX_ROSTER {
        return Err(SpaceError::Conflict);
    }
    Ok(rows)
}

impl Roster {
    pub(crate) async fn public(txn: &Txn<'_>, info: WorldInfo) -> Result<Self, SpaceError> {
        if !matches!(world::scene_read_policy(txn, &info.did).await?, SceneReadPolicy::Public) {
            return Err(SpaceError::NotAuthorized);
        }
        Self::checked(txn, info, false).await
    }

    pub(crate) async fn checked(txn: &Txn<'_>, info: WorldInfo, private: bool) -> Result<Self, SpaceError> {
        let members = spaces::world_space(&info.did, spaces::MEMBERS)?;
        let roster = Self { info, members, private };
        roster.require_private_rosters(txn).await?;
        Ok(roster)
    }

    pub(crate) const fn owner(&self) -> &Did {
        &self.info.owner
    }

    pub(crate) async fn delegation_policy(&self, txn: &Txn<'_>) -> Result<Policy, SpaceError> {
        let (policy, _) = self.policy(txn).await?;
        policy.rpc(crate::gm_roles::METHOD.nsid)?;
        policy.assign(spaces::GM_ROLE)?;
        Ok(policy)
    }

    pub(crate) async fn authorize(&self, txn: &Txn<'_>, method: &str) -> Result<(), SpaceError> {
        self.policy(txn).await?.0.rpc(method)
    }

    // A member's request never grants them generic writes to the World repo.
    pub(crate) async fn authorize_listing(
        &self,
        txn: &Txn<'_>,
        action: atproto_oauth::scopes::RepoAction,
    ) -> Result<(), SpaceError> {
        let (policy, _) = self.policy(txn).await?;
        policy.rpc(crate::character_listings::METHOD.nsid)?;
        policy.typed_repo(
            motet_lexicons::at_motet_pilot_worldcharacter::WorldCharacter::NSID,
            action,
        )
    }

    pub(crate) async fn available(&self, txn: &Txn<'_>, seats: Option<i64>) -> Result<i64, SpaceError> {
        // Invitations reserve places even before the recipients accept.
        let invites = txn.scan(&keys::invitation(&self.info.did, ""), MAX_ENTRIES + 1).await?;
        let members = self.ordinary_members(txn).await?;
        let limit = i64::try_from(MAX_ENTRIES).map_err(|_| SpaceError::Conflict)?;
        let taken = i64::try_from(members.len() + invites.len()).map_err(|_| SpaceError::Conflict)?;
        Ok((seats.unwrap_or(limit) - taken).max(0))
    }

    pub(crate) async fn require_outside(&self, txn: &Txn<'_>, target: &str) -> Result<(), SpaceError> {
        if target == self.info.owner.as_str()
            || txn.get(&keys::invitation(&self.info.did, target)).await?.is_some()
            || spaces::record_txn(txn, &self.members, Membership::NSID, target)
                .await?
                .is_some()
        {
            return Err(SpaceError::Conflict);
        }
        Ok(())
    }

    pub(crate) async fn join(&self, txn: &mut Txn<'_>, target: &str) -> Result<(), SpaceError> {
        self.ensure_role(txn).await?;
        self.admit(txn, target).await
    }

    async fn admit(&self, txn: &mut Txn<'_>, target: &str) -> Result<(), SpaceError> {
        if spaces::record_txn(txn, &self.members, Membership::NSID, target)
            .await?
            .is_some()
        {
            return Err(SpaceError::Conflict);
        }
        let membership = Membership {
            member: target.into(),
            // The timestamp distinguishes an immediate rejoin by CID.
            created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            roles: vec![WORLD_MEMBER_ROLE.into()],
            extra: serde_json::Map::new(),
        };
        self.write(txn, SpaceWrite::create(Membership::NSID, target, &membership)?)
            .await?;
        // A join must leave the entire ordinary roster manageable.
        self.ordinary_members(txn).await?;
        Ok(())
    }

    async fn status(&self, txn: &Txn<'_>, actor: &Did) -> Result<Status, SpaceError> {
        let world = &self.info.did;
        if actor == &self.info.owner {
            let invitations = txn.scan(&keys::invitation(world, ""), MAX_ENTRIES + 1).await?;
            if invitations.len() > MAX_ENTRIES {
                return Err(SpaceError::Conflict);
            }
            return Ok(Status::Owner {
                members_only: self.private,
                archived: world::archived(txn, world).await?.then_some(true),
                invitations: invitations
                    .into_iter()
                    .map(|(_, raw)| spaces::decode(&raw))
                    .collect::<Result<_, _>>()?,
                members: self.ordinary_members(txn).await?,
            });
        }
        if !spaces::access::roles_txn(txn, world, actor.as_str()).await?.is_empty() {
            let row = spaces::record_txn(txn, &self.members, Membership::NSID, actor.as_str())
                .await?
                .ok_or(SpaceError::Conflict)?;
            // Look at every assigned role, even a retired one. A filtered
            // role list cannot authorize deleting the whole membership.
            let current: Membership = spaces::record_value(&row)?;
            let revision = if current.roles == [WORLD_MEMBER_ROLE] && self.can_leave(txn).await? {
                Some(row.cid)
            } else {
                None
            };
            return Ok(Status::Member {
                members_only: self.private,
                archived: world::archived(txn, world).await?.then_some(true),
                revision,
            });
        }
        if let Some(raw) = txn.get(&keys::invitation(world, actor.as_str())).await? {
            let invite: Entry = spaces::decode(&raw)?;
            return Ok(Status::Invited {
                members_only: self.private,
                archived: world::archived(txn, world).await?.then_some(true),
                revision: invite.revision,
            });
        }
        Ok(Status::Outside)
    }

    // The owner may have changed what this role means or lost the right to
    // remove it. Only advertise the ordinary departure action while it applies.
    async fn can_leave(&self, txn: &Txn<'_>) -> Result<bool, SpaceError> {
        let check = async {
            self.require_private_rosters(txn).await?;
            let policy = self.ordinary_policy(txn).await?;
            policy.assign(WORLD_MEMBER_ROLE)?;
            policy.space(&self.members, Some(Membership::NSID), SpaceAction::Delete)
        };
        match check.await {
            Ok(()) => Ok(true),
            Err(SpaceError::NotAuthorized | SpaceError::Conflict) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn require_private_rosters(&self, txn: &Txn<'_>) -> Result<(), SpaceError> {
        let gms = spaces::world_space(&self.info.did, spaces::GMS)?;
        if spaces::access_txn(txn, &gms, None).await?.read || spaces::access_txn(txn, &self.members, None).await?.read {
            return Err(SpaceError::NotAuthorized);
        }
        Ok(())
    }

    pub(crate) async fn ordinary_members(&self, txn: &Txn<'_>) -> Result<Vec<Entry>, SpaceError> {
        let mut result = Vec::new();
        for (_, raw) in roster_rows(txn, &self.info.did, &self.members).await? {
            let record = spaces::decode(&raw)?;
            let membership: Membership = spaces::record_value(&record)?;
            if membership.roles == [WORLD_MEMBER_ROLE] && membership.member != self.info.owner.as_str() {
                result.push(Entry {
                    member: membership.member,
                    revision: record.cid,
                    extra: serde_json::Map::new(),
                });
            }
        }
        if result.len() > MAX_ENTRIES {
            return Err(SpaceError::Conflict);
        }
        Ok(result)
    }

    async fn change(&self, txn: &mut Txn<'_>, actor: &Actor, action: &Action) -> Result<(), SpaceError> {
        let world = &self.info.did;
        let (verb, target) = match action {
            Action::Status {} => return Err(SpaceError::Conflict),
            Action::Invite { member } => ("invite", member.as_str()),
            Action::Cancel { member, .. } => ("cancel", member.as_str()),
            Action::Remove { member, .. } => ("remove", member.as_str()),
            Action::Accept { .. } => ("accept", actor.member.as_str()),
            Action::Decline { .. } => ("decline", actor.member.as_str()),
            Action::Leave { .. } => ("leave", actor.member.as_str()),
        };
        if target == self.info.owner.as_str() {
            return Err(SpaceError::NotAuthorized);
        }
        self.require_private_rosters(txn).await?;
        let key = keys::invitation(world, target);
        match action {
            Action::Invite { .. } => {
                self.require_outside(txn, target).await?;
                world::require_writable(txn, world).await?;
                // Legacy Worlds have no recruiting form but still share the roster limit.
                let seats = if crate::management::configured(txn, world).await? {
                    crate::management::current(txn, world)
                        .await?
                        .details
                        .config
                        .and_then(|config| config.recruiting)
                        .and_then(|form| form.seats)
                } else {
                    None
                };
                if self.available(txn, seats).await? == 0 {
                    return Err(SpaceError::Conflict);
                }
                self.ensure_role(txn).await?;
                let policy = self.ordinary_policy(txn).await?;
                policy.assign(WORLD_MEMBER_ROLE)?;
                policy.space(&self.members, Some(Membership::NSID), SpaceAction::Create)?;
                let invite = Entry {
                    member: target.into(),
                    revision: Tid::new().to_string(),
                    extra: serde_json::Map::new(),
                };
                txn.put(key, spaces::encode(&invite)?);
            }
            Action::Remove { revision, .. } | Action::Leave { revision } => {
                let row = spaces::record_txn(txn, &self.members, Membership::NSID, target)
                    .await?
                    .ok_or(SpaceError::Conflict)?;
                let current: Membership = spaces::record_value(&row)?;
                if current.member != target
                    || row.rkey != target
                    || current.roles != [WORLD_MEMBER_ROLE]
                    || row.cid != *revision
                {
                    return Err(SpaceError::Conflict);
                }
                self.write(
                    txn,
                    SpaceWrite {
                        action: OpAction::Delete,
                        collection: Membership::NSID.into(),
                        rkey: row.rkey,
                        value: None,
                        swap: Some(row.cid),
                    },
                )
                .await?;
            }
            Action::Accept { revision } | Action::Decline { revision } | Action::Cancel { revision, .. } => {
                let pending = txn.get(&key).await?.ok_or(SpaceError::Conflict)?;
                let invite: Entry = spaces::decode(&pending)?;
                if invite.member != target || invite.revision != *revision {
                    return Err(SpaceError::Conflict);
                }
                if matches!(action, Action::Accept { .. }) {
                    world::require_writable(txn, world).await?;
                    self.admit(txn, target).await?;
                } else {
                    txn.delete(key);
                }
            }
            Action::Status {} => return Err(SpaceError::Conflict),
        }
        actor
            .audit(txn, &format!("{NSID}.{verb}"), &format!("at://{target}"))
            .await
    }

    async fn policy(&self, txn: &Txn<'_>) -> Result<(Policy, Permissions), SpaceError> {
        let permissions = spaces::record_txn(txn, &self.members, Permissions::NSID, "self")
            .await?
            .ok_or(SpaceError::NotAuthorized)?;
        let grants = spaces::record_value(&permissions)?;
        let policy = Policy::owner(txn, &self.info, &grants).await?;
        policy.rpc(NSID)?;
        policy.space(&self.members, None, SpaceAction::Read)?;
        Ok((policy, grants))
    }

    async fn inventory(&self, txn: &Txn<'_>) -> Result<Vec<(Bytes, Bytes)>, SpaceError> {
        let rows = txn.scan(&keys::space_inventory(&self.info.did), MAX_SPACES + 1).await?;
        if rows.len() > MAX_SPACES {
            return Err(SpaceError::Conflict);
        }
        Ok(rows)
    }

    // Public Worlds predate the ordinary role. On first invitation or join,
    // extend the original bootstrap owner grant, never a customized grant.
    async fn ensure_role(&self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        if self.private
            || spaces::record_txn(txn, &self.members, Role::NSID, WORLD_MEMBER_ROLE)
                .await?
                .is_some()
        {
            return Ok(());
        }
        let (policy, mut permissions) = self.policy(txn).await?;
        let original = spaces::owner_grant();
        let owner = permissions
            .grants
            .iter_mut()
            .find(|grant| **grant == original)
            .ok_or(SpaceError::NotAuthorized)?;
        let role = spaces::member_role()?;
        // The generic reactivation check below reads every membership and
        // Space, including retired ones. Bound both before calling it.
        self.ordinary_members(txn).await?;
        self.inventory(txn).await?;
        policy.records(txn, &self.members, std::slice::from_ref(&role)).await?;
        policy.space(&self.members, Some(Permissions::NSID), SpaceAction::Update)?;
        owner.assignable.push(WORLD_MEMBER_ROLE.into());
        let mut grant = SpaceWrite::create(Permissions::NSID, "self", &permissions)?;
        grant.action = OpAction::Update;
        spaces::write_as_world(txn, &self.members, vec![role, grant]).await?;
        Ok(())
    }

    // The owner can change grants independently, even while the invitation is
    // pending. Never grant a custom role via a previously ordinary invitation.
    async fn ordinary_policy(&self, txn: &Txn<'_>) -> Result<Policy, SpaceError> {
        let (policy, permissions) = self.policy(txn).await?;
        if permissions.grants.iter().any(|grant| grant.role == WORLD_MEMBER_ROLE)
            || spaces::record_txn(txn, &self.members, Role::NSID, WORLD_MEMBER_ROLE)
                .await?
                .is_none()
        {
            return Err(SpaceError::NotAuthorized);
        }
        for (_, value) in self.inventory(txn).await? {
            let info: SpaceInfo = spaces::decode(&value)?;
            if info.deleted {
                continue;
            }
            let row = spaces::record_txn(txn, &info.space, AccessRecord::NSID, "self")
                .await?
                .ok_or(SpaceError::NotAuthorized)?;
            let access: AccessRecord = spaces::record_value(&row)?;
            for grant in access.grants {
                if grant.role == WORLD_MEMBER_ROLE
                    && (!self.private
                        || (info.space != self.members && info.space.space_type.as_str() != spaces::MEMBERS_SCENE)
                        || grant != spaces::member_read_grant(&info.space))
                {
                    return Err(SpaceError::NotAuthorized);
                }
            }
        }
        Ok(policy)
    }

    async fn write(&self, txn: &mut Txn<'_>, write: SpaceWrite) -> Result<(), SpaceError> {
        let policy = self.ordinary_policy(txn).await?;
        policy.records(txn, &self.members, std::slice::from_ref(&write)).await?;
        spaces::write_as_world(txn, &self.members, vec![write]).await?;
        Ok(())
    }
}
