//! The members Space used to be owner-only. Never grant a new audience
//! access to custom records, former memberships or application drafts.

use atproto_lexicon::validation::syntax::validate_did;
use atproto_record::{datetime::Datetime, tid::Tid};
use atproto_space::{SpaceUri, space_repo::OpAction};
use motet_lexicons::Record;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::group_opensocial_permissions::Permissions;
use motet_lexicons::group_opensocial_role::Role;
use motet_lexicons::group_opensocial_space::Space as SpaceIndex;
use motet_rules::Did;

use crate::authorization::Actor;
use crate::keys::Purpose;
use crate::membership::{self, MAX_ENTRIES};
use crate::shard::Txn;
use crate::spaces::{self, AccessRecord, GM_ROLE, OWNER_ROLE, SpaceError, SpaceWrite, WORLD_MEMBER_ROLE};
use crate::store::keys;

#[derive(PartialEq, Eq)]
pub(super) struct Snapshot {
    pub(super) revision: String,
    pub(super) players: Vec<String>,
    ordinary_role: bool,
}

impl Snapshot {
    pub(super) async fn check(txn: &Txn<'_>, actor: &Actor) -> Result<Self, SpaceError> {
        let world = &actor.world;
        let members = spaces::world_space(world, spaces::MEMBERS)?;
        if !txn.scan(&keys::invitation(world, ""), 1).await?.is_empty()
            || txn.key(world, Purpose::Signing).await?.is_none()
            || txn.key(world, Purpose::Kem).await?.is_none()
        {
            return Err(SpaceError::Conflict);
        }
        inventory(txn, world, &members).await?;
        let ordinary_role = check_grants(txn, &members).await?;
        let rows = membership::roster_rows(txn, world, &members).await?;
        // Account for every live row in this Space before making it readable:
        // three Space indexes, permissions, access, two or three roles and players.
        let count = rows.len() + 7 + usize::from(ordinary_role);
        if rows.len() > MAX_ENTRIES + 1
            || txn
                .scan(&keys::space_records(world, &members, None), count + 1)
                .await?
                .len()
                != count
        {
            return Err(SpaceError::Conflict);
        }
        let mut players = Vec::with_capacity(rows.len());
        for (key, raw) in rows {
            let row = spaces::decode(&raw)?;
            let entry: Membership = spaces::record_value(&row)?;
            let player = entry.member;
            let expected = if player == actor.member.as_str() {
                OWNER_ROLE
            } else {
                WORLD_MEMBER_ROLE
            };
            if key.as_ref() != keys::space_record(world, &members, Membership::NSID, &player)
                || entry.roles != [expected]
                || validate_did(&player).is_err()
                || (expected == WORLD_MEMBER_ROLE
                    && (!ordinary_role || !crate::roster_consent::accepted(txn, world, &player).await?))
                || !crate::reader_access::eligible_reader(txn, world, &Did::new(&player)).await?
                || crate::applications::has_draft(txn, world, &player).await?
            {
                return Err(SpaceError::Conflict);
            }
            players.push(player);
        }
        let revision = spaces::storage::current_state_txn(txn, world, &members)
            .await?
            .rev
            .ok_or(SpaceError::Conflict)?;
        if !players.iter().any(|did| did == actor.member.as_str()) || Tid::decode(&revision).is_err() {
            return Err(SpaceError::Conflict);
        }
        Ok(Self {
            revision,
            players,
            ordinary_role,
        })
    }

    pub(super) async fn activate(&self, txn: &mut Txn<'_>, actor: &Actor) -> Result<String, SpaceError> {
        let world = &actor.world;
        let members = spaces::world_space(world, spaces::MEMBERS)?;
        let mut writes = Vec::with_capacity(self.players.len() + 3);
        if !self.ordinary_role {
            writes.push(spaces::member_role()?);
        }
        let mut grant = spaces::owner_grant();
        grant.assignable.push(WORLD_MEMBER_ROLE.into());
        let permissions = spaces::bootstrap_permissions(grant, true);
        let mut access = spaces::owner_access(false);
        access.grants.push(spaces::member_read_grant(&members));
        writes.push(update(SpaceWrite::create(Permissions::NSID, "self", &permissions)?));
        writes.push(update(SpaceWrite::create(AccessRecord::NSID, "self", &access)?));
        // Reissue rather than exposing the old join dates or extensions. The
        // normal membership hooks also retire appointments and cast approvals.
        for player in &self.players {
            let roles = if player == actor.member.as_str() {
                vec![OWNER_ROLE.into(), WORLD_MEMBER_ROLE.into()]
            } else {
                vec![WORLD_MEMBER_ROLE.into()]
            };
            let member = Membership {
                created_at: Datetime::now().into_string(),
                member: player.clone(),
                roles,
                extra: serde_json::Map::new(),
            };
            writes.push(update(SpaceWrite::create(Membership::NSID, player, &member)?));
        }
        let revision = Box::pin(spaces::activate_roster(txn, world, writes)).await?;
        for player in &self.players {
            crate::member_overview::reader_roles(txn, world, player)
                .await?
                .ok_or(SpaceError::NotAuthorized)?;
        }
        Ok(revision)
    }
}

const fn update(mut write: SpaceWrite) -> SpaceWrite {
    write.action = OpAction::Update;
    write
}

async fn require_row(txn: &Txn<'_>, space: &SpaceUri, expected: SpaceWrite) -> Result<(), SpaceError> {
    let row = spaces::record_txn(txn, space, &expected.collection, &expected.rkey)
        .await?
        .ok_or(SpaceError::Conflict)?;
    if Some(row.value) != expected.value {
        return Err(SpaceError::Conflict);
    }
    Ok(())
}

async fn check_grants(txn: &Txn<'_>, members: &SpaceUri) -> Result<bool, SpaceError> {
    for (role, title) in [(OWNER_ROLE, "Owner"), (GM_ROLE, "GM")] {
        require_row(
            txn,
            members,
            SpaceWrite::create(Role::NSID, role, &spaces::bootstrap_role(title, false))?,
        )
        .await?;
    }
    // The first public invitation installs the ordinary role. Owner-only
    // Worlds may still have the original bootstrap grant instead.
    let mut grant = spaces::owner_grant();
    let present = spaces::record_txn(txn, members, Role::NSID, WORLD_MEMBER_ROLE)
        .await?
        .is_some();
    if present {
        require_row(txn, members, spaces::member_role()?).await?;
        grant.assignable.push(WORLD_MEMBER_ROLE.into());
    }
    let permissions = spaces::bootstrap_permissions(grant, false);
    require_row(
        txn,
        members,
        SpaceWrite::create(Permissions::NSID, "self", &permissions)?,
    )
    .await?;
    Ok(present)
}

async fn inventory(txn: &Txn<'_>, world: &Did, members: &SpaceUri) -> Result<(), SpaceError> {
    // Bound the credential and writer reconciliation done by the signed
    // roster commit. Reject extra Spaces, including retired generations.
    const MAX_CREDENTIALS: usize = 4096;
    if txn.scan(&keys::space_inventory(world), 4).await?.len() != 3
        || txn
            .scan(&keys::space_credentials(world), MAX_CREDENTIALS + 1)
            .await?
            .len()
            > MAX_CREDENTIALS
        || !txn.scan(&keys::space_delegated_credentials(world), 1).await?.is_empty()
    {
        return Err(SpaceError::Conflict);
    }
    for kind in [spaces::MEMBERS, spaces::META, spaces::GMS] {
        let space = spaces::world_space(world, kind)?;
        let info = spaces::info_txn(txn, &space).await?;
        if info.space != space
            || info.deleted
            || !info.indexed
            || info.allowed_clients.is_some()
            || Tid::decode(&info.generation).is_err()
            || txn
                .scan(&keys::space_notify_registrations(&space), MAX_ENTRIES + 1)
                .await?
                .len()
                > MAX_ENTRIES
            || txn.scan(&keys::space_notify_writers(&space), 2).await?.len() != 1
            || txn
                .get(&keys::space_notify_writer(&space, world.as_str()))
                .await?
                .is_none()
        {
            return Err(SpaceError::Conflict);
        }
        let access = spaces::owner_access(kind == spaces::META);
        require_row(txn, &space, SpaceWrite::create(AccessRecord::NSID, "self", &access)?).await?;
        let row = spaces::record_txn(txn, members, SpaceIndex::NSID, &info.generation)
            .await?
            .ok_or(SpaceError::Conflict)?;
        let index: SpaceIndex = spaces::record_value(&row)?;
        if index.space != space.to_string() || index.extra.keys().any(|key| key != "$type") {
            return Err(SpaceError::Conflict);
        }
    }
    Ok(())
}
