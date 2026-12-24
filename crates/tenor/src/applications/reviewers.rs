//! An appointment grants review of consenting submissions, not a Space role.
//! Every membership write cancels the appointment, even a same-CID rejoin.

use atproto_record::tid::Tid;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_play_applications::{ApplicationsInput, NSID, Reviewer};
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::group_opensocial_role::Role;
use motet_rules::Did;
use sha2::{Digest as _, Sha256};

use crate::authorization::Actor;
use crate::shard::Txn;
use crate::spaces::{self, SpaceError, WORLD_MEMBER_ROLE};
use crate::store::keys;

const MAX_REVIEWERS: usize = 100;

pub(super) struct Reviewers {
    pub(super) entries: Vec<Reviewer>,
    pub(super) revision: Option<String>,
}

async fn role_active(txn: &Txn<'_>, world: &Did) -> Result<bool, SpaceError> {
    let members = spaces::world_space(world, spaces::MEMBERS)?;
    Ok(spaces::record_txn(txn, &members, Role::NSID, WORLD_MEMBER_ROLE)
        .await?
        .is_some())
}

async fn ordinary(txn: &Txn<'_>, world: &Did, member: &str, revision: &str) -> Result<bool, SpaceError> {
    let members = spaces::world_space(world, spaces::MEMBERS)?;
    let Some(row) = spaces::record_txn(txn, &members, Membership::NSID, member).await? else {
        return Ok(false);
    };
    let current: Membership = spaces::record_value(&row)?;
    Ok(current.member == member && current.roles == [WORLD_MEMBER_ROLE] && row.cid == revision)
}

impl Reviewers {
    pub(super) async fn current(txn: &Txn<'_>, world: &Did) -> Result<Self, SpaceError> {
        let prefix = keys::application_reviewer(world, "");
        let rows = txn.scan(&prefix, MAX_REVIEWERS + 1).await?;
        if rows.len() > MAX_REVIEWERS {
            return Err(SpaceError::Conflict);
        }
        let mut entries = Vec::with_capacity(rows.len());
        for (key, value) in rows {
            let entry: Reviewer = spaces::decode(&txn.open_application(&key, &value)?)?;
            if key.strip_prefix(prefix.as_slice()) != Some(entry.member.as_bytes()) {
                return Err(SpaceError::Conflict);
            }
            entries.push(entry);
        }
        // A retired role grants no access. Keep the appointments visible to
        // the owner for revocation even while the role is absent.
        let revision = if entries.is_empty() || !role_active(txn, world).await? {
            None
        } else {
            let data = spaces::encode(&(world.as_str(), &entries))?;
            Some(URL_SAFE_NO_PAD.encode(Sha256::digest(data)))
        };
        Ok(Self { entries, revision })
    }

    pub(super) async fn appointment(&self, txn: &Txn<'_>, actor: &Actor) -> Result<Option<&Reviewer>, SpaceError> {
        if self.revision.is_some()
            && let Some(entry) = self.entries.iter().find(|r| r.member == actor.member.as_str())
            && ordinary(txn, &actor.world, &entry.member, &entry.revision).await?
        {
            return Ok(Some(entry));
        }
        Ok(None)
    }

    pub(super) async fn change(
        &self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        request: &ApplicationsInput,
        target: &str,
    ) -> Result<(), SpaceError> {
        if target == actor.member.as_str() {
            return Err(SpaceError::NotAuthorized);
        }
        let key = keys::application_reviewer(&actor.world, target);
        let current = self.entries.iter().find(|r| r.member == target);
        let revision = request.revision.as_deref().ok_or(SpaceError::Conflict)?;
        match request.action.as_str() {
            "appoint" => {
                if current.is_some()
                    || self.entries.len() >= MAX_REVIEWERS
                    || !ordinary(txn, &actor.world, target, revision).await?
                    || !role_active(txn, &actor.world).await?
                {
                    return Err(SpaceError::Conflict);
                }
                let grant = Reviewer {
                    member: target.into(),
                    revision: revision.into(),
                    version: Tid::new().to_string(),
                    extra: serde_json::Map::new(),
                };
                let sealed = txn.seal_application(&key, &spaces::encode(&grant)?)?;
                txn.put(key, sealed.into());
            }
            "revoke" => {
                let grant = current.ok_or(SpaceError::Conflict)?;
                if grant.revision != revision || request.version.as_ref() != Some(&grant.version) {
                    return Err(SpaceError::Conflict);
                }
                txn.delete(key);
            }
            _ => return Err(SpaceError::Conflict),
        }
        actor
            .audit(txn, &format!("{NSID}.{}", request.action), &format!("at://{target}"))
            .await
    }

    // Empty pending rows predate delegation. They stay owner-only until
    // the applicant explicitly resubmits for a particular audience.
    pub(super) fn consent(&self, txn: &Txn<'_>, key: &[u8], revision: Option<&str>) -> Result<Bytes, SpaceError> {
        let Some(revision) = revision else {
            return Ok(Bytes::new());
        };
        if Some(revision) != self.revision.as_deref() {
            return Err(SpaceError::Conflict);
        }
        let grants = self.entries.iter().map(|r| (&r.member, &r.version)).collect::<Vec<_>>();
        Ok(txn.seal_application(key, &spaces::encode(&grants)?)?.into())
    }
}

pub(super) fn shared(txn: &Txn<'_>, key: &[u8], value: &[u8], reviewer: &Reviewer) -> Result<bool, SpaceError> {
    if value.is_empty() {
        return Ok(false);
    }
    let raw = txn.open_application(key, value)?;
    let grants: Vec<(&str, &str)> = serde_json::from_slice(&raw)?;
    Ok(grants.contains(&(reviewer.member.as_str(), reviewer.version.as_str())))
}
