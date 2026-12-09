//! Discover one bounded set of scene links through a current member's own roster read.

use std::fmt;
use std::time::Duration;

use atproto_client::errors::XrpcError as RemoteError;
use atproto_identity::key::KeyData;
use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use atproto_space_client::{
    KemKeySource, ListRecords, RecordEntry, RecordPage, SpaceAccess, SpaceClientError, SpaceRecord, get_latest_commit,
    get_record, list_records,
};
use futures::{StreamExt as _, TryStreamExt as _, stream};
use motet_lexicons::Record;
use motet_lexicons::group_opensocial_access::Access;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::group_opensocial_space::Space as SpaceIndex;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{Client, Error, MEMBERS, MEMBERS_SCENE, MemberCredential, ReadConsent, kem_key};
use crate::auth::store::SessionRef;

const CANDIDATES: u32 = 16;
const PARALLEL_READS: usize = 4;
const CALL_TIMEOUT: Duration = Duration::from_secs(3);
const DEADLINE: Duration = Duration::from_secs(12);
const PAGE_BYTES: u64 = 32 * 1024;
const POINT_BYTES: u64 = 16 * 1024;

/// The directory can point at a scene the caller cannot open. It doesn't grant scene access.
#[derive(PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberScenes {
    /// Scene keys, without titles, generations, bodies, or cursor data.
    pub scene_keys: Vec<String>,
    /// Whether this bounded read reached the end of the hosted roster's directory.
    pub complete: bool,
}

impl fmt::Debug for MemberScenes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemberScenes").finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RosterError {
    #[error("the roster needs exact read consent")]
    ConsentRequired,
    #[error("the roster isn't readable by this member and application")]
    Refused,
    #[error("the roster could not be verified in its current state")]
    Unverified,
    #[error("the roster is unavailable")]
    Unavailable,
}

impl Client<'_> {
    /// Use the requesting session's own delegation, never a sync sponsor or a public grant.
    /// The caller still needs a separate authority check before opening any link.
    pub async fn member_scenes(&self, session: &SessionRef, world: &str) -> Result<MemberScenes, RosterError> {
        tokio::time::timeout(DEADLINE, self.read_member_scenes(session, world))
            .await
            .map_err(|_| RosterError::Unavailable)?
    }

    pub(in crate::private_spaces) async fn check_roster_host(&self, world: &str) -> Result<(), RosterError> {
        let uri = format!("at:space/{world}/{MEMBERS}/self");
        super::known_space(world, &uri).map_err(|error| credential_error(&error))?;
        self.authority(world).await.map_err(|error| credential_error(&error))?;
        Ok(())
    }

    async fn read_member_scenes(&self, session: &SessionRef, world: &str) -> Result<MemberScenes, RosterError> {
        let uri = format!("at:space/{world}/{MEMBERS}/self");
        let credential = self
            .acquire_checked(session, world, &uri, ReadConsent::Exact)
            .await
            .map_err(|error| credential_error(&error))?;
        self.read_current_roster(session, &credential).await
    }

    pub(super) async fn read_current_roster(
        &self,
        session: &SessionRef,
        credential: &MemberCredential,
    ) -> Result<MemberScenes, RosterError> {
        let space = &credential.space;
        if space.space_type.as_str() != MEMBERS || space.space_key.as_str() != "self" {
            return Err(RosterError::Refused);
        }
        self.pds
            .check_live_exact_space_grant(session, &credential.member, space)
            .await
            .map_err(|_| RosterError::Refused)?;
        let (authority, document) = self
            .bound_authority(session, space, credential)
            .await
            .map_err(|error| credential_error(&error))?;
        let keys = RosterKey {
            world: &space.space_did,
            key: kem_key(&document).ok_or(RosterError::Unverified)?,
        };
        let mut access = SpaceAccess::credential(self.fetcher().client(), authority.origin.as_str(), &credential.grant)
            .with_kem_keys(&keys);
        access.limits.timeout = CALL_TIMEOUT;
        access.limits.max_response_bytes = POINT_BYTES;
        let page = verified_page(access, space, &credential.member).await?;
        self.pds
            .check_live_exact_space_grant(session, &credential.member, space)
            .await
            .map_err(|_| RosterError::Refused)?;
        Ok(page)
    }
}

async fn verified_page(access: SpaceAccess<'_>, space: &SpaceUri, member: &str) -> Result<MemberScenes, RosterError> {
    let world = space.space_did.as_str();
    let before = get_latest_commit(access, space, world)
        .await
        .map_err(|error| read_error(&error))?;
    if !valid_tid(&before.rev) || before.data.len() != 32 {
        return Err(RosterError::Unverified);
    }
    let (access_record, membership) = tokio::try_join!(
        point(access, space, Access::NSID, "self"),
        point(access, space, Membership::NSID, member),
    )?;
    let access_record: Access = record(access_record)?;
    let membership: Membership = record(membership)?;
    if access_record.public != Some(false) || membership.member != member || membership.roles.is_empty() {
        return Err(RosterError::Refused);
    }
    // The pinned host rechecks the credential against live roster policy on
    // every call. The same authenticated head brackets the nonpublic flag,
    // explicit membership, and directory pins so they can't span a policy change.
    let mut list_access = access;
    list_access.limits.max_response_bytes = PAGE_BYTES;
    let page = list_records(
        list_access,
        &ListRecords {
            space,
            repo: world,
            collection: Some(SpaceIndex::NSID),
            cursor: None,
            limit: Some(CANDIDATES),
            exclude_values: Some(true),
        },
    )
    .await
    .map_err(|error| read_error(&error))?;
    let complete = check_page(&page)?;
    let scene_keys: Vec<_> = stream::iter(page.records.into_iter().map(|pin| verify_pin(access, space, pin)))
        .buffered(PARALLEL_READS)
        .try_collect()
        .await?;
    if get_latest_commit(access, space, world)
        .await
        .map_err(|error| read_error(&error))?
        != before
    {
        return Err(RosterError::Unverified);
    }
    // The list itself has no MAC. "Complete" is the hosted authority's
    // observation, not a proof of absence or the World's global visibility.
    let mut scene_keys: Vec<_> = scene_keys.into_iter().flatten().collect();
    scene_keys.sort_unstable();
    scene_keys.dedup();
    Ok(MemberScenes { scene_keys, complete })
}

fn check_page(page: &RecordPage) -> Result<bool, RosterError> {
    let rows = &page.records;
    if rows.len() > CANDIDATES as usize
        || rows
            .iter()
            .any(|row| row.collection != SpaceIndex::NSID || row.value.is_some() || !valid_tid(&row.rkey))
        || rows
            .windows(2)
            .any(|pair| matches!(pair, [left, right] if right.rkey <= left.rkey))
        || page
            .cursor
            .as_deref()
            .is_some_and(|cursor| rows.last().is_none_or(|last| last.rkey != cursor))
    {
        return Err(RosterError::Unverified);
    }
    Ok(page.cursor.is_none())
}

async fn verify_pin(
    access: SpaceAccess<'_>,
    space: &SpaceUri,
    pin: RecordEntry,
) -> Result<Option<String>, RosterError> {
    let value = point(access, space, SpaceIndex::NSID, &pin.rkey).await?;
    if value.cid != pin.cid {
        return Err(RosterError::Unverified);
    }
    let reference: SpaceIndex = record(value)?;
    let target: SpaceUri = reference.space.parse().map_err(|_| RosterError::Unverified)?;
    if target.space_did != space.space_did || target.to_string() != reference.space {
        return Err(RosterError::Unverified);
    }
    if target.space_type.as_str() != MEMBERS_SCENE {
        return Ok(None);
    }
    let key = target.space_key.as_str();
    if !valid_tid(key) {
        return Err(RosterError::Unverified);
    }
    Ok(Some(key.to_owned()))
}

async fn point(
    access: SpaceAccess<'_>,
    space: &SpaceUri,
    collection: &str,
    rkey: &str,
) -> Result<SpaceRecord, RosterError> {
    get_record(access, space, &space.space_did, collection, rkey)
        .await
        .map_err(|error| read_error(&error))
}

fn record<T: Record + DeserializeOwned>(record: SpaceRecord) -> Result<T, RosterError> {
    if record.value.get("$type").and_then(Value::as_str) != Some(T::NSID) {
        return Err(RosterError::Unverified);
    }
    serde_json::from_value(record.value).map_err(|_| RosterError::Unverified)
}

fn valid_tid(value: &str) -> bool {
    Tid::decode(value).is_ok_and(|tid| tid.to_string() == value)
}

fn credential_error(error: &Error) -> RosterError {
    match error {
        Error::Unavailable => RosterError::Unavailable,
        Error::Refused(status) if status.is_server_error() => RosterError::Unavailable,
        Error::Pds(crate::auth::pds::PdsError::SpaceReadConsent) => RosterError::ConsentRequired,
        _ => RosterError::Refused,
    }
}

fn read_error(error: &SpaceClientError) -> RosterError {
    match error {
        SpaceClientError::Refused {
            error: RemoteError::Unauthorized { .. },
            ..
        } => RosterError::Refused,
        SpaceClientError::Transport { .. }
        | SpaceClientError::Refused {
            error: RemoteError::Upstream { .. } | RemoteError::RateLimited { .. },
            ..
        } => RosterError::Unavailable,
        _ => RosterError::Unverified,
    }
}

struct RosterKey<'a> {
    world: &'a str,
    key: KeyData,
}

#[async_trait::async_trait]
impl KemKeySource for RosterKey<'_> {
    async fn kem_key(&self, did: &str, refresh: bool) -> anyhow::Result<KeyData> {
        anyhow::ensure!(!refresh && did == self.world, "not the pinned roster repo key");
        Ok(self.key.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid first page may have no member-scene hints and still leave a
    /// directory suffix unexamined. A malformed page cannot attest either.
    #[test]
    fn first_page_does_not_attest_the_unread_suffix() {
        let key = Tid::new().to_string();
        let records = vec![RecordEntry {
            collection: SpaceIndex::NSID.into(),
            rkey: key.clone(),
            cid: "host hint; confirmed by the point reads".into(),
            value: None,
        }];
        let partial = RecordPage {
            records,
            cursor: Some(key),
        };
        assert!(!check_page(&partial).expect("valid partial page"));
        let invalid = RecordPage {
            cursor: Some("not-the-last-record".into()),
            ..partial
        };
        assert!(matches!(check_page(&invalid), Err(RosterError::Unverified)));
    }
}
