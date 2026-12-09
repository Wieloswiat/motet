//! V3 author evidence. A verified set says what exists, not what AppView may keep.

use std::collections::BTreeSet;

use motet_lexicons::{
    Record as _, at_motet_pilot_post::Post, at_motet_pilot_space_membersscene::NSID as MEMBERS_SCENE,
};
use motet_log::Seq;
use motet_rules::world::Place;
use serde::{Deserialize, Serialize};

use super::{
    Locator, PrivateArchiveError, PrivateStore, RecordAddress, RecordPin, RepoScope, RepoState, SnapshotHead,
    StagedSnapshot,
};
use crate::private_spaces::snapshot::VerifiedSceneRepo;
use crate::projection::RetentionPermit;

const DOMAIN: (&str, &str) = ("selective-evidence-key", "selective-evidence");

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "event", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Evidence {
    AuthorSnapshot(AuthorSnapshot),
    RetainBody(RetainBody),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AuthorSnapshot {
    pub(crate) previous: Option<SnapshotHead>,
    pub(crate) head: SnapshotHead,
    pub(crate) versions: Vec<RecordPin>,
    pub(crate) removed: Vec<RecordAddress>,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Checkpoint {
    pub(crate) seq: Seq,
    pub(crate) head: SnapshotHead,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Admission {
    pub(crate) uri: String,
    pub(crate) cid: String,
    pub(crate) place: Place,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetentionFacts {
    pub(crate) author: Checkpoint,
    pub(crate) world: Checkpoint,
    pub(crate) pin: RecordPin,
    pub(crate) admission: Admission,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetainBody {
    pub(crate) facts: RetentionFacts,
    pub(crate) payload: Locator,
}

pub(crate) fn require_author(scope: &RepoScope) -> Result<(), PrivateArchiveError> {
    if scope.space.kind != MEMBERS_SCENE || scope.repo == scope.space.authority {
        return Err(PrivateArchiveError::Scope);
    }
    Ok(())
}

impl PrivateStore {
    pub(crate) async fn stage_author_snapshot(
        &self,
        seq: Seq,
        baseline: &RepoState,
        snapshot: &VerifiedSceneRepo,
        head: SnapshotHead,
    ) -> Result<StagedSnapshot, PrivateArchiveError> {
        let scope = &baseline.scope;
        require_author(scope)?;
        scope.check(snapshot)?;
        let mut current = BTreeSet::new();
        let mut versions = Vec::new();
        for record in snapshot.records() {
            let pin = RecordPin::from_record(record);
            if pin.address.collection != Post::NSID || !current.insert(pin.address.clone()) {
                return Err(PrivateArchiveError::Envelope);
            }
            if baseline.current.get(&pin.address) != Some(&pin.cid) {
                versions.push(pin);
            }
        }
        let event = Evidence::AuthorSnapshot(AuthorSnapshot {
            previous: baseline.head.as_ref().map(|(_, head)| head.clone()),
            head,
            versions,
            removed: baseline
                .current
                .keys()
                .filter(|address| !current.contains(*address))
                .cloned()
                .collect(),
        });
        self.stage_selective(seq, scope, &event, None).await
    }

    pub(crate) async fn stage_retention(
        &self,
        seq: Seq,
        permit: RetentionPermit,
        snapshot: &VerifiedSceneRepo,
    ) -> Result<StagedSnapshot, PrivateArchiveError> {
        let (scope, facts) = permit.into_parts();
        scope.check(snapshot)?;
        if facts.author.head != SnapshotHead::verified(snapshot)? {
            return Err(PrivateArchiveError::Retention);
        }
        let record = snapshot
            .author_post(&facts.pin.address.rkey)
            .ok_or(PrivateArchiveError::Retention)?;
        if RecordPin::from_record(record) != facts.pin {
            return Err(PrivateArchiveError::Retention);
        }
        let event = Evidence::RetainBody(RetainBody {
            facts,
            payload: Locator::random()?,
        });
        self.stage_selective(seq, &scope, &event, Some(&record.value)).await
    }

    async fn stage_selective(
        &self,
        seq: Seq,
        scope: &RepoScope,
        event: &Evidence,
        body: Option<&[u8]>,
    ) -> Result<StagedSnapshot, PrivateArchiveError> {
        let locator = Locator::random()?;
        let mut stage = StagedSnapshot {
            locator,
            created: Vec::new(),
        };
        let evidence = self.seal_private(seq, locator, scope, event, DOMAIN)?;
        let result = async {
            match (event, body) {
                (Evidence::RetainBody(retain), Some(bytes)) => {
                    self.write_payload(scope, &retain.facts.pin, retain.payload, bytes, &mut stage)
                        .await?;
                }
                (Evidence::AuthorSnapshot(_), None) => {}
                _ => return Err(PrivateArchiveError::Envelope),
            }
            self.put(&mut stage, locator.path("evidence"), evidence).await
        }
        .await;
        if let Err(error) = result {
            self.abandon(stage).await;
            return Err(error);
        }
        Ok(stage)
    }

    pub(crate) async fn read_selective(
        &self,
        seq: Seq,
        locator: Locator,
    ) -> Result<(RepoScope, Evidence), PrivateArchiveError> {
        self.read_private(seq, locator, DOMAIN).await
    }
}
