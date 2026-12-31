//! The original profile remains publicly downloadable after conversion. Never
//! use its Space or the public config as the destination of a private edit.

use atproto_record::tid::Tid;
use motet_lexicons::at_motet_pilot_worlddefs::Settings;
use motet_rules::Did;

use super::{authorize_write, current, owner_policy};
use crate::authorization::require_active_world;
use crate::shard::Txn;
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::world;

async fn eligible(txn: &Txn<'_>, world: &Did) -> Result<Settings, SpaceError> {
    let info = require_active_world(txn, world).await?;
    let meta = spaces::world_space(world, spaces::META)?;
    let policy = owner_policy(txn, &info, &meta).await?;
    let settings = current(txn, world).await?;
    // Pending applicants would lose the ability to withdraw. Never read or
    // copy their answers to decide whether the World can close recruitment.
    if !settings.public
        || settings.members_only
        || !settings.details.valid()
        || !txn.scan(&keys::pending_application(world, ""), 1).await?.is_empty()
    {
        return Err(SpaceError::Conflict);
    }
    world::require_writable(txn, world).await?;
    authorize_write(&policy, world, &meta, true, settings.details.config.is_some())?;
    // Require both the initial private configuration and future edits. A
    // conversion must not leave the owner unable to archive or reopen.
    authorize_write(&policy, world, &meta, false, false)?;
    authorize_write(&policy, world, &meta, false, true)?;
    Ok(settings)
}

pub(crate) async fn conversion_ready(txn: &Txn<'_>, world: &Did) -> Result<String, SpaceError> {
    Ok(eligible(txn, world).await?.revision)
}

/// Stage in the same writer transaction as Closing. Only a completed
/// conversion lets the members or the owner open this private copy.
pub(crate) async fn stage_conversion(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    let mut settings = eligible(txn, world).await?;
    settings.public = false;
    settings.members_only = true;
    // Private cards still use the template, including an explicitly empty one.
    // The overview omits it along with the application form and its mappings.
    let template = settings
        .details
        .config
        .as_mut()
        .and_then(|config| config.sheet_fields.take());
    settings.details = settings.details.member_overview();
    if let Some(config) = &mut settings.details.config {
        config.sheet_fields = template;
    }
    settings.details.join_policy = "invite".into();
    write(txn, world, &mut settings)
}

pub(super) fn write(txn: &mut Txn<'_>, world: &Did, settings: &mut Settings) -> Result<(), SpaceError> {
    let key = keys::converted_settings(world);
    settings.revision = Tid::new().to_string();
    let sealed = txn.seal_application(&key, &spaces::encode(settings)?)?;
    txn.put(key, sealed.into());
    Ok(())
}

pub(super) async fn read(
    txn: &Txn<'_>,
    world: &Did,
    public_meta: bool,
    members_only: bool,
) -> Result<Option<Settings>, SpaceError> {
    let key = keys::converted_settings(world);
    let sealed = txn.get(&key).await?;
    // The policy, not the presence of a public profile, distinguishes a
    // conversion from a World born private with public metadata.
    if !members_only || !world::converted(txn, world).await? {
        if sealed.is_some() {
            return Err(SpaceError::Conflict);
        }
        return Ok(None);
    }
    let sealed = sealed.ok_or(SpaceError::Conflict)?;
    let settings: Settings = spaces::decode(&txn.open_application(&key, &sealed)?)?;
    let config = settings.details.config.as_ref();
    if !public_meta
        || settings.public
        || !settings.members_only
        || settings.world != world.as_str()
        || !settings.extra.is_empty()
        || Tid::decode(&settings.revision).is_err()
        || !settings.details.valid()
        || settings.details.join_policy != "invite"
        || config.is_some_and(|c| !c.can_replace(None, false))
        || config.and_then(|c| c.archived) != world::archived(txn, world).await?.then_some(true)
    {
        return Err(SpaceError::Conflict);
    }
    Ok(Some(settings))
}
