//! Discover one bounded page of scene links through a current member's own roster read.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant};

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
use sha2::{Digest as _, Sha256};

use super::{Client, Error, MEMBERS, MEMBERS_SCENE, MemberCredential, ReadConsent, authority_denied, kem_key};
use crate::auth::{pds::PdsError, store::SessionRef};

#[path = "directory.rs"]
pub(in crate::private_spaces) mod directory;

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
    // Never add labels to getMemberScenes. Keep them on the browser-only procedures.
    // A duplicate name stays ambiguous even if a third record repeats it.
    #[serde(skip)]
    labels: BTreeMap<String, Option<String>>,
}

impl MemberScenes {
    pub(super) fn from_hints(hints: impl Iterator<Item = (String, Option<String>)>, complete: bool) -> Self {
        let mut scene_keys = Vec::new();
        let mut labels = BTreeMap::new();
        for (key, label) in hints {
            if let Some(label) = label {
                labels
                    .entry(label)
                    .and_modify(|key| *key = None)
                    .or_insert_with(|| Some(key.clone()));
            }
            scene_keys.push(key);
        }
        scene_keys.sort_unstable();
        scene_keys.dedup();
        Self {
            scene_keys,
            complete,
            labels,
        }
    }

    pub(super) fn unique_labels(&self) -> impl Iterator<Item = (&str, &str)> {
        self.labels
            .iter()
            .filter_map(|(label, key)| Some((label.as_str(), key.as_deref()?)))
    }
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
    #[error("the roster is unavailable")]
    Unavailable { stage: &'static str, class: &'static str },
}

impl RosterError {
    fn failed(stage: &'static str, class: &'static str) -> Self {
        Self::Unavailable { stage, class }
    }

    fn invalid(stage: &'static str) -> Self {
        Self::failed(stage, "invalid_evidence")
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Cursor {
    head: [u8; 32],
    after: String,
}

struct VerifiedPage {
    hints: Vec<(String, Option<String>)>,
    next: Option<Cursor>,
    fingerprint: [u8; 32],
}

impl VerifiedPage {
    fn into_scenes(self) -> MemberScenes {
        MemberScenes::from_hints(self.hints.into_iter(), self.next.is_none())
    }
}

fn bounded<T>(read: impl Future<Output = Result<T, RosterError>>) -> impl Future<Output = Result<T, RosterError>> {
    let read = Box::pin(read);
    async move {
        let started = Instant::now();
        let result = tokio::time::timeout(DEADLINE, read)
            .await
            .unwrap_or_else(|_| Err(RosterError::failed("whole_read", "deadline")));
        // Report only the error selected by the request, not cancelled point reads.
        if let Err(RosterError::Unavailable { stage, class }) = &result {
            tracing::debug!(
                stage,
                class,
                elapsed_ms = started.elapsed().as_millis(),
                "member directory read failed"
            );
        }
        result
    }
}

impl Client<'_> {
    /// Use the requesting session's own delegation, never a sync sponsor or a public grant.
    /// The caller still needs a separate authority check before opening any link.
    pub async fn member_scenes(&self, session: &SessionRef, world: &str) -> Result<MemberScenes, RosterError> {
        bounded(async {
            let credential = self.roster_credential(session, world, ReadConsent::Exact).await?;
            self.read_current_roster(session, &credential).await
        })
        .await
    }

    pub(in crate::private_spaces) async fn check_roster_host(&self, world: &str) -> Result<(), RosterError> {
        let uri = format!("at:space/{world}/{MEMBERS}/self");
        super::known_space(world, &uri).map_err(|error| credential_error(&error))?;
        self.authority(world).await.map_err(|error| credential_error(&error))?;
        Ok(())
    }

    async fn roster_credential(
        &self,
        session: &SessionRef,
        world: &str,
        consent: ReadConsent,
    ) -> Result<MemberCredential, RosterError> {
        let uri = format!("at:space/{world}/{MEMBERS}/self");
        self.acquire_checked(session, world, &uri, consent)
            .await
            .map_err(|error| credential_error(&error))
    }

    pub(super) async fn read_current_roster(
        &self,
        session: &SessionRef,
        credential: &MemberCredential,
    ) -> Result<MemberScenes, RosterError> {
        self.read_roster_page(session, credential, None)
            .await
            .map(VerifiedPage::into_scenes)
    }

    async fn read_roster_page(
        &self,
        session: &SessionRef,
        credential: &MemberCredential,
        cursor: Option<&Cursor>,
    ) -> Result<VerifiedPage, RosterError> {
        let space = &credential.space;
        if space.space_type.as_str() != MEMBERS || space.space_key.as_str() != "self" {
            return Err(RosterError::Refused);
        }
        self.pds
            .check_live_exact_space_grant(session, &credential.member, space)
            .await
            .map_err(|error| pds_error("check_session", &error))?;
        let (authority, document) = self
            .bound_authority(session, space, credential)
            .await
            .map_err(|error| credential_error(&error))?;
        let keys = PinnedRepoKey {
            repo: &space.space_did,
            key: kem_key(&document).ok_or_else(|| RosterError::invalid("roster_key"))?,
        };
        let mut access = SpaceAccess::credential(self.fetcher().client(), authority.origin.as_str(), &credential.grant)
            .with_kem_keys(&keys);
        access.limits.timeout = CALL_TIMEOUT;
        access.limits.max_response_bytes = POINT_BYTES;
        let page = verified_page(access, space, &credential.member, cursor).await?;
        self.pds
            .check_live_exact_space_grant(session, &credential.member, space)
            .await
            .map_err(|error| pds_error("recheck_session", &error))?;
        Ok(page)
    }
}

async fn verified_page(
    access: SpaceAccess<'_>,
    space: &SpaceUri,
    member: &str,
    cursor: Option<&Cursor>,
) -> Result<VerifiedPage, RosterError> {
    let world = space.space_did.as_str();
    let before = get_latest_commit(access, space, world)
        .await
        .map_err(|error| read_error("initial_head", &error))?;
    if !valid_tid(&before.rev) || before.data.len() != 32 {
        return Err(RosterError::invalid("initial_head"));
    }
    let head: [u8; 32] = Sha256::new_with_prefix(&before.rev)
        .chain_update(&before.data)
        .finalize()
        .into();
    if cursor.is_some_and(|cursor| cursor.head != head) {
        return Err(RosterError::Refused);
    }
    let (access_record, membership) = tokio::try_join!(
        point(access, space, Access::NSID, "self", "access_record"),
        point(access, space, Membership::NSID, member, "membership_record"),
    )?;
    let access_record: Access = record(access_record, "access_record")?;
    let membership: Membership = record(membership, "membership_record")?;
    check_membership(&access_record, &membership, member)?;
    // The pinned host rechecks the credential against live roster policy on
    // every call. The same authenticated head brackets the nonpublic flag,
    // explicit membership, and directory pins so they can't span a policy change.
    let mut list_access = access;
    list_access.limits.max_response_bytes = PAGE_BYTES;
    let mut page = list_records(
        list_access,
        &ListRecords {
            space,
            repo: world,
            collection: Some(SpaceIndex::NSID),
            cursor: cursor.map(|cursor| cursor.after.as_str()),
            limit: Some(CANDIDATES),
            exclude_values: Some(true),
        },
    )
    .await
    .map_err(|error| read_error("list_records", &error))?;
    let next = check_page(&mut page, cursor, head)?;
    // Bind a displayed choice to this exact slice too. The list is unsigned;
    // only the matching point reads below let us use its keys and CIDs.
    let mut digest = Sha256::new_with_prefix(head);
    if let Some(cursor) = cursor {
        digest.update(&cursor.after);
    }
    digest.update([0]);
    for row in &page.records {
        digest.update(&row.rkey);
        digest.update(&row.cid);
        digest.update([0]);
    }
    if let Some(cursor) = &next {
        digest.update(&cursor.after);
    }
    let hints: Vec<_> = stream::iter(page.records.into_iter().map(|pin| verify_pin(access, space, pin)))
        .buffered(PARALLEL_READS)
        .try_filter_map(|hint| std::future::ready(Ok(hint)))
        .try_collect()
        .await?;
    if get_latest_commit(access, space, world)
        .await
        .map_err(|error| read_error("final_head", &error))?
        != before
    {
        return Err(RosterError::failed("final_head", "head_changed"));
    }
    // The list itself has no MAC. "Complete" is the hosted authority's
    // observation, not a proof of absence or the World's global visibility.
    Ok(VerifiedPage {
        hints,
        next,
        fingerprint: digest.finalize().into(),
    })
}

// Tenor has already checked the effective read grant. The signed record
// here binds explicit membership to this viewer, not to any role list.
fn check_membership(access: &Access, membership: &Membership, member: &str) -> Result<(), RosterError> {
    if access.public != Some(false) || membership.member != member {
        return Err(RosterError::Refused);
    }
    Ok(())
}

fn check_page(page: &mut RecordPage, cursor: Option<&Cursor>, head: [u8; 32]) -> Result<Option<Cursor>, RosterError> {
    let rows = &page.records;
    if rows.len() > CANDIDATES as usize
        || cursor.is_some_and(|cursor| rows.first().is_none_or(|first| first.rkey <= cursor.after))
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
        return Err(RosterError::invalid("list_records"));
    }
    Ok(page.cursor.take().map(|after| Cursor { head, after }))
}

async fn verify_pin(
    access: SpaceAccess<'_>,
    space: &SpaceUri,
    pin: RecordEntry,
) -> Result<Option<(String, Option<String>)>, RosterError> {
    let value = point(access, space, SpaceIndex::NSID, &pin.rkey, "directory_pin").await?;
    if value.cid != pin.cid {
        return Err(RosterError::failed("directory_pin", "pin_changed"));
    }
    let mut reference: SpaceIndex = record(value, "directory_pin")?;
    let target: SpaceUri = reference
        .space
        .parse()
        .map_err(|_| RosterError::invalid("directory_pin"))?;
    if target.space_did != space.space_did || target.to_string() != reference.space {
        return Err(RosterError::invalid("directory_pin"));
    }
    if target.space_type.as_str() != MEMBERS_SCENE {
        return Ok(None);
    }
    let key = target.space_key.as_str();
    if !valid_tid(key) {
        return Err(RosterError::invalid("directory_pin"));
    }
    let label = match reference.extra.remove("motetDirectoryLabel") {
        Some(Value::String(label)) if motet_lexicons::valid_directory_label(&label) => Some(label),
        _ => None,
    };
    Ok(Some((key.to_owned(), label)))
}

async fn point(
    access: SpaceAccess<'_>,
    space: &SpaceUri,
    collection: &str,
    rkey: &str,
    stage: &'static str,
) -> Result<SpaceRecord, RosterError> {
    get_record(access, space, &space.space_did, collection, rkey)
        .await
        .map_err(|error| read_error(stage, &error))
}

fn record<T: Record + DeserializeOwned>(record: SpaceRecord, stage: &'static str) -> Result<T, RosterError> {
    if record.value.get("$type").and_then(Value::as_str) != Some(T::NSID) {
        return Err(RosterError::invalid(stage));
    }
    serde_json::from_value(record.value).map_err(|_| RosterError::invalid(stage))
}

fn valid_tid(value: &str) -> bool {
    Tid::decode(value).is_ok_and(|tid| tid.to_string() == value)
}

fn credential_error(error: &Error) -> RosterError {
    match error {
        Error::Unavailable => RosterError::failed("identity_resolution", "resolution_failed"),
        Error::AuthorityTransport => RosterError::failed("authority_exchange", "transport"),
        Error::Refused(_) | Error::ReadRefused => RosterError::failed("authority_exchange", "refused"),
        Error::Pds(error) => pds_error("session_grant", error),
        Error::PdsDelegation(error) => pds_error("pds_delegation", error),
        Error::Delegation => RosterError::invalid("pds_delegation"),
        Error::Credential => RosterError::invalid("authority_exchange"),
        Error::Space | Error::Authority | Error::Sponsor | Error::Binding | Error::AccessDenied => RosterError::Refused,
    }
}

fn pds_error(stage: &'static str, error: &PdsError) -> RosterError {
    match error {
        PdsError::Session => RosterError::Refused,
        PdsError::SpaceReadConsent => RosterError::ConsentRequired,
        // A PDS HTTP error is not a verdict from the World authority, even
        // when it is a 401/403. Keep storage and upstream failures retryable.
        PdsError::Store(_) => RosterError::failed(stage, "session_store"),
        PdsError::Transport => RosterError::failed(stage, "transport"),
        PdsError::Status(_) => RosterError::failed(stage, "refused"),
        _ => RosterError::failed(stage, "grant_failed"),
    }
}

fn read_error(stage: &'static str, error: &SpaceClientError) -> RosterError {
    match error {
        SpaceClientError::Refused {
            error:
                RemoteError::Unauthorized { code, .. }
                | RemoteError::Lexicon {
                    status: 400..=499,
                    code,
                    ..
                },
            ..
        } if authority_denied(code) => RosterError::Refused,
        // The SDK flattens per-call timeouts and other transport errors.
        SpaceClientError::Transport { .. } => RosterError::failed(stage, "transport"),
        SpaceClientError::Refused { .. } => RosterError::failed(stage, "refused"),
        _ => RosterError::invalid(stage),
    }
}

pub(super) struct PinnedRepoKey<'a> {
    pub(super) repo: &'a str,
    pub(super) key: KeyData,
}

#[async_trait::async_trait]
impl KemKeySource for PinnedRepoKey<'_> {
    async fn kem_key(&self, did: &str, refresh: bool) -> anyhow::Result<KeyData> {
        anyhow::ensure!(!refresh && did == self.repo, "not the pinned repo key");
        Ok(self.key.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The consumer of authority-checked, authenticated records must use
    /// explicit membership, not impose its own role requirement.
    #[test]
    fn consumer_accepts_roleless_membership_after_authority_verification() {
        let did = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
        let member = Membership {
            member: did.into(),
            roles: vec![],
            created_at: "2026-01-01T00:00:00Z".into(),
            extra: serde_json::Map::new(),
        };
        let mut access = Access {
            public: Some(false),
            grants: vec![],
            extra: serde_json::Map::new(),
        };
        check_membership(&access, &member, did).expect("member with a current direct grant");
        assert!(matches!(
            check_membership(&access, &member, "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb"),
            Err(RosterError::Refused)
        ));
        access.public = Some(true);
        assert!(matches!(
            check_membership(&access, &member, did),
            Err(RosterError::Refused)
        ));
    }

    /// A provider 403 or damaged stored grant cannot answer for the World.
    /// A named denial from the verified authority can.
    #[test]
    fn roster_error_keeps_provider_and_authority_attribution_separate() {
        use crate::auth::store::StoreError;
        for fault in [
            PdsError::Store(StoreError::Unseal),
            PdsError::Transport,
            PdsError::Refresh,
            PdsError::Status(reqwest::StatusCode::FORBIDDEN),
        ] {
            assert!(matches!(
                credential_error(&Error::Pds(fault)),
                RosterError::Unavailable { .. }
            ));
        }
        assert!(matches!(
            pds_error("check_session", &PdsError::Session),
            RosterError::Refused
        ));
        assert!(matches!(
            pds_error("check_session", &PdsError::SpaceReadConsent),
            RosterError::ConsentRequired
        ));
        let denied = |code: &str| SpaceClientError::Refused {
            method: "getRecord".into(),
            host: "https://tenor.example.test".into(),
            error: RemoteError::Unauthorized {
                code: code.into(),
                message: "not for the browser".into(),
            },
        };
        let pds_refusal = credential_error(&Error::PdsDelegation(PdsError::Status(reqwest::StatusCode::FORBIDDEN)));
        assert!(matches!(
            pds_refusal,
            RosterError::Unavailable {
                stage: "pds_delegation",
                class: "refused"
            }
        ));
        assert!(matches!(
            read_error("directory_pin", &denied("CredentialRevoked")),
            RosterError::Refused
        ));
        assert!(matches!(
            read_error("directory_pin", &denied("NotAuthorized")),
            RosterError::Unavailable {
                stage: "directory_pin",
                class: "refused"
            }
        ));
    }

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
        let mut partial = RecordPage {
            records,
            cursor: Some(key),
        };
        let replay = check_page(&mut partial, None, [0; 32])
            .expect("valid partial page")
            .expect("unread suffix");
        assert!(
            check_page(&mut partial, Some(&replay), [0; 32]).is_err(),
            "a page must advance"
        );
        let mut invalid = RecordPage {
            cursor: Some("not-the-last-record".into()),
            ..partial
        };
        assert!(matches!(
            check_page(&mut invalid, None, [0; 32]),
            Err(RosterError::Unavailable {
                stage: "list_records",
                class: "invalid_evidence"
            })
        ));
    }
}
