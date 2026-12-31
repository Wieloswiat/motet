//! An appointment delegates named World actions, never a Space role or a
//! generic permission. The actor remains the member who signed the request.

use atproto_lexicon::validation::syntax::{validate_did, validate_record_key};
use atproto_oauth::scopes::RepoAction;
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_page::Page;
use motet_lexicons::at_motet_pilot_play_gmroles::NSID;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::group_opensocial_role::Role;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::authorization::{Actor, Policy, require_active_world};
use crate::membership::{MAX_ENTRIES, Roster};
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, SpaceError, WORLD_MEMBER_ROLE};
use crate::store::keys;
use crate::world::{self, SceneReadPolicy};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Duty {
    Scenes,
    Characters,
    Lore,
    Moderation,
}

impl Duty {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Scenes => "scenes",
            Self::Characters => "characters",
            Self::Lore => "lore",
            Self::Moderation => "moderation",
        }
    }

    fn includes(self, method: &str) -> bool {
        match self {
            Self::Scenes => matches!(
                method,
                motet_lexicons::at_motet_pilot_play_openscene::NSID
                    | motet_lexicons::at_motet_pilot_play_openmembersscene::NSID
                    | motet_lexicons::at_motet_pilot_play_closescene::NSID
                    | motet_lexicons::at_motet_pilot_play_setscenecast::NSID
                    | motet_lexicons::at_motet_pilot_play_scenetools::NSID
                    | motet_lexicons::at_motet_pilot_play_membersceneedit::NSID
                    | motet_lexicons::at_motet_pilot_play_campaign::NSID
            ),
            Self::Characters => method == motet_lexicons::at_motet_pilot_play_characterreview::NSID,
            Self::Lore => matches!(
                method,
                motet_lexicons::at_motet_pilot_play_memberlore::NSID
                    | motet_lexicons::at_motet_pilot_play_campaign::NSID
            ),
            Self::Moderation => method == motet_lexicons::at_motet_pilot_play_worldmoderation::NSID,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    world: String,
    members_only: bool,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Status {},
    Set {
        member: String,
        revision: String,
        duties: Vec<Duty>,
        op: String,
    },
}

impl Request {
    fn valid(&self) -> bool {
        validate_did(&self.world).is_ok()
            && match &self.action {
                Action::Status {} => true,
                Action::Set {
                    member,
                    revision,
                    duties,
                    op,
                } => {
                    member != &self.world
                        && validate_did(member).is_ok()
                        && validate_record_key(member).is_ok()
                        && validate_record_key(op).is_ok()
                        && (1..=512).contains(&revision.len())
                        && !revision.chars().any(char::is_control)
                        && duties.is_sorted_by(|left, right| left < right)
                }
            }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    world: Did,
    actor: Did,
    members_only: bool,
    owner: bool,
    archived: bool,
    duties: Vec<Duty>,
    #[serde(skip_serializing_if = "Option::is_none")]
    members: Option<Vec<Entry>>,
}

#[derive(Serialize)]
pub(crate) struct Entry {
    pub(crate) member: String,
    pub(crate) revision: String,
    pub(crate) duties: Vec<Duty>,
}

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    members_play: bool,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == NSID) {
                return Err(XrpcError::AuthRequired);
            }
            let invalid = || XrpcError::InvalidRequest("invalid GM duties request".into());
            let request: Request = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.valid() {
                return Err(invalid());
            }
            if request.members_only && !members_play {
                return Err(error(SpaceError::NotAuthorized));
            }
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(error)?;
            let result = shard
                .run(Manage {
                    actor,
                    private: request.members_only,
                    action: request.action,
                })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "GM duties not available".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "the World, membership or duties changed".into(),
        },
        _ => XrpcError::Internal,
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Appointment {
    membership: String,
    revision: String,
    duties: Vec<Duty>,
}

impl Appointment {
    async fn load(txn: &Txn<'_>, key: &[u8]) -> Result<Option<Self>, SpaceError> {
        let Some(raw) = txn.get(key).await? else {
            return Ok(None);
        };
        Ok(Some(spaces::decode(&txn.open_application(key, &raw)?)?))
    }

    fn save(&self, txn: &mut Txn<'_>, key: Vec<u8>) -> Result<(), SpaceError> {
        let sealed = txn.seal_application(&key, &spaces::encode(self)?)?;
        txn.put(key, sealed.into());
        Ok(())
    }
}

// Membership writes remove that member's row. Retiring or replacing the role
// must also invalidate open forms, even if a later record has the same CID.
pub(crate) async fn reset(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    let rows = txn.scan(&keys::gm_role(world, ""), MAX_ENTRIES + 1).await?;
    if rows.len() > MAX_ENTRIES {
        return Err(SpaceError::Conflict);
    }
    for (key, _) in rows {
        txn.delete(key.to_vec());
    }
    Ok(())
}

pub(crate) async fn roster(txn: &Txn<'_>, actor: &Actor, expected: Option<bool>) -> Result<Roster, SpaceError> {
    let info = require_active_world(txn, &actor.world).await?;
    let private = match world::scene_read_policy(txn, &actor.world).await? {
        SceneReadPolicy::Public => false,
        SceneReadPolicy::MembersOnly => true,
        SceneReadPolicy::Closing(_) => return Err(SpaceError::NotAuthorized),
    };
    if expected.is_some_and(|mode| mode != private) || actor.member == actor.world {
        return Err(SpaceError::NotAuthorized);
    }
    if private {
        crate::member_overview::require_directory(txn, actor).await?;
    }
    Roster::checked(txn, info, private).await
}

async fn assigned(txn: &Txn<'_>, actor: &Actor) -> Result<Vec<Duty>, SpaceError> {
    let members = spaces::world_space(&actor.world, spaces::MEMBERS)?;
    let row = spaces::record_txn(txn, &members, Membership::NSID, actor.member.as_str())
        .await?
        .ok_or(SpaceError::NotAuthorized)?;
    let membership: Membership = spaces::record_value(&row)?;
    if membership.member != actor.member.as_str()
        || membership.roles != [WORLD_MEMBER_ROLE]
        || spaces::record_txn(txn, &members, Role::NSID, WORLD_MEMBER_ROLE)
            .await?
            .is_none()
    {
        return Err(SpaceError::NotAuthorized);
    }
    let key = keys::gm_role(&actor.world, actor.member.as_str());
    let Some(current) = Appointment::load(txn, &key).await? else {
        return Ok(Vec::new());
    };
    if current.membership != row.cid {
        return Err(SpaceError::NotAuthorized);
    }
    Ok(current.duties)
}

// The owner's current policy limits typed operations. Never add it to the
// member's own grants, even for the duration of a request.
async fn delegation(txn: &Txn<'_>, actor: &Actor) -> Result<Option<(Vec<Duty>, Policy)>, SpaceError> {
    let check = async {
        let duties = assigned(txn, actor).await?;
        if duties.is_empty() {
            return Ok(None);
        }
        let roster = roster(txn, actor, None).await?;
        Ok(Some((duties, roster.delegation_policy(txn).await?)))
    };
    match check.await {
        Err(SpaceError::NotAuthorized) => Ok(None),
        result => result,
    }
}

/// Advisory only. Each action must still check its exact RPC grant.
pub(crate) async fn duties(txn: &Txn<'_>, actor: &Actor) -> Result<Vec<Duty>, SpaceError> {
    Ok(delegation(txn, actor).await?.map_or_else(Vec::new, |(list, _)| list))
}

async fn delegated(txn: &Txn<'_>, actor: &Actor, duty: Duty) -> Result<Option<Policy>, SpaceError> {
    Ok(delegation(txn, actor)
        .await?
        .and_then(|(duties, policy)| duties.contains(&duty).then_some(policy)))
}

/// This does not substitute for the target's audience, version or archive checks.
pub(crate) async fn can_rpc(txn: &Txn<'_>, actor: &Actor, duty: Duty, method: &str) -> Result<bool, SpaceError> {
    if !duty.includes(method) {
        return Ok(false);
    }
    let info = require_active_world(txn, &actor.world).await?;
    if info.owner == actor.member {
        return actor.member_can_rpc(txn, spaces::OWNER_ROLE, method).await;
    }
    let Some(policy) = delegated(txn, actor, duty).await? else {
        return Ok(false);
    };
    policy.allows_rpc(method)
}

// Custom scene grants remain independent of owner appointments.
pub(crate) struct SceneGrants {
    direct: Policy,
    delegated: Option<Policy>,
}

impl SceneGrants {
    pub(crate) async fn current(txn: &Txn<'_>, actor: &Actor) -> Result<Self, SpaceError> {
        Ok(Self {
            direct: actor.policy(txn).await?,
            delegated: delegated(txn, actor, Duty::Scenes).await?,
        })
    }

    pub(crate) fn allows(&self, method: &str) -> Result<bool, SpaceError> {
        if self.direct.allows_rpc(method)? {
            return Ok(true);
        }
        if let Some(policy) = &self.delegated
            && Duty::Scenes.includes(method)
        {
            return policy.allows_rpc(method);
        }
        Ok(false)
    }
}

/// Publishing a page also requires each corresponding repository action.
pub(crate) async fn authorize_lore(txn: &Txn<'_>, actor: &Actor, action: &str) -> Result<(), SpaceError> {
    let policy = if let Some(policy) = delegated(txn, actor, Duty::Lore).await? {
        policy
    } else {
        let info = require_active_world(txn, &actor.world).await?;
        let role = if info.owner == actor.member {
            spaces::OWNER_ROLE
        } else {
            spaces::GM_ROLE
        };
        actor.require_role(txn, role).await?;
        actor.policy(txn).await?
    };
    policy.rpc(motet_lexicons::at_motet_pilot_play_editlore::NSID)?;
    match action {
        "create" => policy.typed_repo(Page::NSID, RepoAction::Create),
        "save" => policy.typed_repo(Page::NSID, RepoAction::Update),
        "delete" => policy.typed_repo(Page::NSID, RepoAction::Delete),
        "status" => {
            for write in [RepoAction::Create, RepoAction::Update, RepoAction::Delete] {
                policy.typed_repo(Page::NSID, write)?;
            }
            Ok(())
        }
        _ => Err(SpaceError::NotAuthorized),
    }
}

struct Manage {
    actor: Actor,
    private: bool,
    action: Action,
}

impl Op for Manage {
    type Output = Status;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Status, SpaceError> {
        let actor = &self.actor;
        // Status and edits use the same token method.
        actor.consume(txn).await?;
        let roster = roster(txn, actor, Some(self.private)).await?;
        roster.delegation_policy(txn).await?;
        let owner = roster.owner() == &actor.member;
        let (duties, members) = if owner {
            let mut entries = entries(txn, &actor.world, &roster).await?;
            self.change(txn, &mut entries).await?;
            (
                vec![Duty::Scenes, Duty::Characters, Duty::Lore, Duty::Moderation],
                Some(entries),
            )
        } else {
            if !matches!(self.action, Action::Status {}) {
                return Err(SpaceError::NotAuthorized);
            }
            (assigned(txn, actor).await?, None)
        };
        Ok(Status {
            archived: world::archived(txn, &actor.world).await?,
            actor: self.actor.member,
            world: self.actor.world,
            members_only: self.private,
            owner,
            duties,
            members,
        })
    }
}

pub(crate) async fn entries(txn: &mut Txn<'_>, world: &Did, roster: &Roster) -> Result<Vec<Entry>, SpaceError> {
    let members = spaces::world_space(world, spaces::MEMBERS)?;
    if spaces::record_txn(txn, &members, Role::NSID, WORLD_MEMBER_ROLE)
        .await?
        .is_none()
    {
        return Ok(Vec::new());
    }
    let ordinary = roster.ordinary_members(txn).await?;
    let mut entries = Vec::with_capacity(ordinary.len());
    for member in ordinary {
        let key = keys::gm_role(world, &member.member);
        let current = if let Some(current) = Appointment::load(txn, &key).await? {
            if current.membership != member.revision {
                return Err(SpaceError::Conflict);
            }
            current
        } else {
            // Pin even the first empty form. An identical rejoin must not
            // accept an appointment intended for a previous membership.
            let empty = Appointment {
                membership: member.revision,
                revision: Tid::new().to_string(),
                duties: Vec::new(),
            };
            empty.save(txn, key)?;
            empty
        };
        entries.push(Entry {
            member: member.member,
            revision: current.revision,
            duties: current.duties,
        });
    }
    Ok(entries)
}

impl Manage {
    async fn change(&self, txn: &mut Txn<'_>, entries: &mut [Entry]) -> Result<(), SpaceError> {
        let Action::Set {
            member,
            revision,
            duties,
            op,
        } = &self.action
        else {
            return Ok(());
        };
        let actor = &self.actor;
        let key = keys::gm_operation(&actor.world, &actor.member, op);
        let digest = Sha256::digest(spaces::encode(&(self.private, &self.action))?);
        if let Some(raw) = txn.get(&key).await? {
            if txn.open_application(&key, &raw)? != digest.as_slice() {
                return Err(SpaceError::Conflict);
            }
            // Return the live roster, never a snapshot or a fresh appointment.
            return Ok(());
        }
        let entry = entries
            .iter_mut()
            .find(|entry| entry.member == *member && entry.revision == *revision)
            .ok_or(SpaceError::Conflict)?;
        if !duties.is_empty() {
            world::require_writable(txn, &actor.world).await?;
        }
        let target = keys::gm_role(&actor.world, member);
        let mut grant = Appointment::load(txn, &target).await?.ok_or(SpaceError::Conflict)?;
        grant.revision = Tid::new().to_string();
        grant.duties.clone_from(duties);
        grant.save(txn, target)?;
        if entry.duties.contains(&Duty::Scenes) != duties.contains(&Duty::Scenes) {
            crate::scene_tools::scenes_duty_changed(txn, &actor.world, member)?;
        }
        entry.revision = grant.revision;
        entry.duties = grant.duties;
        let sealed = txn.seal_application(&key, &digest)?;
        txn.put(key, sealed.into());
        let action = if duties.is_empty() { "revoke" } else { "set" };
        actor
            .audit(txn, &format!("{NSID}.{action}"), &format!("at://{member}"))
            .await
    }
}
