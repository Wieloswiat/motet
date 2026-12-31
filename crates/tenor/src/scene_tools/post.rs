//! Preflight selects a public card using only shard state. The PDS read
//! happens off the writer. Admission repeats the checks in its transaction.

use motet_lexicons::at_motet_pilot_dicedefs::Request as RollRequest;
use motet_lexicons::at_motet_pilot_scenetooldefs::Grant;
use motet_rules::{Did, SceneId};

use super::{Scene, member_name, public_card, state::State};
use crate::character_review::{self, PublicCard};
use crate::pds::Pds;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::SpaceError;

struct Verify {
    world: Did,
    scene: SceneId,
    author: Did,
    grant: Grant,
}

impl Op for Verify {
    type Output = Option<PublicCard>;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let Self {
            world,
            scene,
            author,
            grant,
        } = self;
        let Some(state) = current(txn, &world, &scene, false, &author).await? else {
            return Ok(None);
        };
        let Some(entry) = assignment(txn, &state, &world, &author, &grant).await? else {
            return Ok(None);
        };
        public_card(txn, &world, &entry).await.map(Some)
    }
}

pub(crate) async fn verify_npc(
    shard: &Handle,
    pds: &Pds,
    world: &Did,
    scene: &SceneId,
    author: &Did,
    npc: &Grant,
) -> Result<bool, SpaceError> {
    let task = Verify {
        world: world.clone(),
        scene: scene.clone(),
        author: author.clone(),
        grant: npc.clone(),
    };
    let pin = match shard.run(task).await.map_err(|_| SpaceError::Conflict)? {
        Ok(Some(pin)) => pin,
        Ok(None)
        | Err(SpaceError::NotAuthorized | SpaceError::NotFound | SpaceError::Conflict | SpaceError::Deleted) => {
            return Ok(false);
        }
        Err(other) => return Err(other),
    };
    let name = pin
        .current_name(pds)
        .await
        .map_err(|_| SpaceError::ServiceNotResolvable("card unavailable".into()))?;
    if name.as_ref() == Some(&npc.name) {
        return Ok(true);
    }
    // Restoring the old record later should not resurrect this grant. A
    // concurrent reassignment, even to the same card, gets a different ID.
    let stale = Stale {
        world: world.clone(),
        scene: scene.clone(),
        grant: npc.grant.clone(),
    };
    shard.run(stale).await.map_err(|_| SpaceError::Conflict)??;
    Ok(false)
}

struct Stale {
    world: Did,
    scene: SceneId,
    grant: String,
}

impl Op for Stale {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        if let Some(mut state) = State::read(txn, &self.world, &self.scene).await?
            && let Some(index) = state.grants.iter().position(|g| g.grant == self.grant)
        {
            state.grants.remove(index);
            state.save_next(txn, &self.world, &self.scene).await?;
        }
        Ok(())
    }
}

async fn current(
    txn: &Txn<'_>,
    world: &Did,
    scene: &SceneId,
    members_only: bool,
    author: &Did,
) -> Result<Option<State>, SpaceError> {
    let Some(state) = State::read(txn, world, scene).await? else {
        return Ok(None);
    };
    let opened = match Scene::open(txn, world, scene, members_only, author).await {
        Ok(opened) => opened,
        Err(SpaceError::NotAuthorized | SpaceError::NotFound | SpaceError::Deleted | SpaceError::Conflict) => {
            return Ok(None);
        }
        Err(other) => return Err(other),
    };
    let rules = txn.world(world).ok_or(SpaceError::Conflict)?;
    Ok((state.scope == opened.scope
        && opened.cast.contains(author)
        && rules.check_cast(scene, author).is_ok()
        && state.has_player(txn, world, author.as_str()).await?)
        .then_some(state))
}

async fn assignment(
    txn: &Txn<'_>,
    state: &State,
    world: &Did,
    author: &Did,
    grant: &Grant,
) -> Result<Option<super::Entry>, SpaceError> {
    if grant.controller != author.as_str() || !state.grants.contains(grant) {
        return Ok(None);
    }
    let Some(entries) = character_review::owner_cards(txn, world, &state.scope.owner).await? else {
        return Ok(None);
    };
    let Some((entry, stamp)) = entries.into_iter().find(|(entry, _)| entry.id == grant.card) else {
        return Ok(None);
    };
    Ok(
        (entry.cid == grant.cid && entry.revision == grant.revision && state.approved(&entry.id, &stamp))
            .then_some(entry),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Borrow the exact record fields in both admission paths without copying a post"
)]
pub(crate) async fn check_post(
    txn: &Txn<'_>,
    world: &Did,
    scene: &SceneId,
    members_only: bool,
    author: &Did,
    npc: Option<&Grant>,
    prompt: Option<&str>,
    roll: Option<&RollRequest>,
) -> Result<bool, SpaceError> {
    let Some(state) = current(txn, world, scene, members_only, author).await? else {
        return Ok(false);
    };
    if let Some(id) = prompt {
        let Some(item) = state.asked(txn, world, author, id).await? else {
            return Ok(false);
        };
        if roll != Some(&item.roll) {
            return Ok(false);
        }
    }
    if let Some(grant) = npc {
        let Some(entry) = assignment(txn, &state, world, author, grant).await? else {
            return Ok(false);
        };
        if members_only {
            return Ok(member_name(txn, world, &entry).await? == grant.name);
        }
        public_card(txn, world, &entry).await?;
    }
    Ok(true)
}
