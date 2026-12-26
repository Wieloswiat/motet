//! A small invited PDS can have players without a single public Motet record.
//! Cache its public repository metadata, never sessions or private membership.

use std::collections::BTreeMap;
use std::time::Duration;

use futures::{StreamExt as _, stream};
use motet_net::Fetcher;
use serde::Deserialize;
use tokio::sync::watch;
use tokio::time::{Instant, timeout};

use super::{Player, SUGGESTIONS, Server, valid_did, valid_hint};

#[cfg(test)]
#[path = "hosted_tests.rs"]
mod tests;

const MAX_REPOS: usize = 100;
const MAX_AGE: Duration = Duration::from_secs(60);
const REFRESH_LIMIT: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(in crate::auth) struct Directory(watch::Sender<Snapshot>);

#[derive(Default)]
struct Snapshot {
    started: Option<Instant>,
    phase: Phase,
    accounts: BTreeMap<String, Account>,
}

impl Snapshot {
    fn has_labels(&self, dids: &[String]) -> bool {
        !dids.is_empty()
            && dids
                .iter()
                .all(|did| self.accounts.get(did).and_then(Account::handle).is_some())
    }
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Listing,
    Describing,
}

enum Account {
    Inactive,
    Pending,
    Checked { expires: Instant, handle: Option<String> },
}

impl Account {
    fn fresh(&self) -> bool {
        matches!(self, Self::Checked { expires, .. } if Instant::now() < *expires)
    }

    fn handle(&self) -> Option<&str> {
        match self {
            Self::Checked { handle, .. } if self.fresh() => handle.as_deref(),
            _ => None,
        }
    }
}

pub(super) async fn update(server: &Server, dids: &[String]) {
    // Never enumerate a signup entryway. Only this explicitly trusted personal
    // PDS can supply hosted handles. No search terms or roster DIDs reach it.
    if let Some(config) = &server.private_consent {
        server
            .players
            .update(config.provider(), server.pds.private_space_fetcher(), dids)
            .await;
    }
}

impl Directory {
    async fn update(&self, provider: &str, fetcher: &Fetcher, dids: &[String]) {
        // Missing bylines can be new signups. Recheck the public list on a
        // short cooldown without describing all existing accounts again.
        if self.0.borrow().has_labels(dids) {
            return;
        }
        let start = self.0.send_if_modified(|snapshot| {
            if snapshot.phase != Phase::Idle || snapshot.started.is_some_and(|at| at.elapsed() < Duration::from_secs(2))
            {
                return false;
            }
            snapshot.started = Some(Instant::now());
            snapshot.phase = Phase::Listing;
            true
        });
        if start {
            // Typing can cancel the caller. Keep the one shared refresh alive.
            let directory = self.0.clone();
            let provider = provider.to_owned();
            let fetcher = fetcher.clone();
            tokio::spawn(async move {
                let _ = timeout(REFRESH_LIMIT, refresh(&directory, &provider, &fetcher)).await;
                directory.send_modify(|snapshot| snapshot.phase = Phase::Idle);
            });
        }
        let mut updates = self.0.subscribe();
        let wait = if dids.is_empty() {
            Duration::from_millis(300)
        } else {
            REFRESH_LIMIT
        };
        let ready = updates.wait_for(|snapshot| match snapshot.phase {
            Phase::Idle => true,
            Phase::Listing => false,
            Phase::Describing => {
                !dids.is_empty()
                    && dids
                        .iter()
                        .all(|did| !matches!(snapshot.accounts.get(did), Some(Account::Pending)))
            }
        });
        let _ = timeout(wait, ready).await;
    }

    pub(super) fn select(&self, prefix: &str, dids: &[String], projected: Vec<Player>) -> Vec<Player> {
        self.0.borrow().select(prefix, dids, projected)
    }
}

impl Snapshot {
    fn select(&self, prefix: &str, dids: &[String], projected: Vec<Player>) -> Vec<Player> {
        let hosted = self.accounts.iter().filter_map(|(did, account)| {
            let handle = account.handle()?;
            let selected = if dids.is_empty() {
                handle
                    .get(..prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            } else {
                dids.contains(did)
            };
            selected.then(|| Player {
                did: did.clone(),
                handle: handle.to_owned(),
            })
        });
        // A public card may predate a handle change or a deactivation.
        let others = projected
            .into_iter()
            .filter(|p| !self.accounts.contains_key(&p.did) && valid_hint(p));
        hosted
            .chain(others)
            .take(if dids.is_empty() {
                usize::from(SUGGESTIONS)
            } else {
                dids.len()
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct Repositories {
    repos: Vec<Repository>,
}

#[derive(Deserialize)]
struct Repository {
    did: String,
    active: bool,
    status: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Description {
    did: String,
    handle: String,
    handle_is_correct: bool,
}

async fn refresh(directory: &watch::Sender<Snapshot>, provider: &str, fetcher: &Fetcher) {
    let list = format!("{provider}/xrpc/com.atproto.sync.listRepos?limit={MAX_REPOS}");
    let Some(page) = fetcher
        .get_bytes(&list)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Repositories>(&bytes).ok())
    else {
        return;
    };
    let mut pending = Vec::new();
    directory.send_modify(|snapshot| {
        snapshot.phase = Phase::Describing;
        let mut previous = std::mem::take(&mut snapshot.accounts);
        for repo in page
            .repos
            .into_iter()
            .take(MAX_REPOS)
            .filter(|repo| valid_did(&repo.did))
        {
            let account = if !repo.active || repo.status.is_some() {
                Account::Inactive
            } else if let Some(cached) = previous.remove(&repo.did).filter(Account::fresh) {
                cached
            } else {
                pending.push(repo.did.clone());
                Account::Pending
            };
            snapshot.accounts.insert(repo.did, account);
        }
    });
    // Publish each result as it arrives. A slow repository must not erase the
    // earlier results at the deadline or hold up a different player's byline.
    let mut results = stream::iter(pending)
        .map(|did| async move {
            let handle = timeout(Duration::from_secs(1), describe(provider, fetcher, &did))
                .await
                .unwrap_or_default();
            (did, handle)
        })
        .buffer_unordered(4);
    while let Some((did, handle)) = results.next().await {
        directory.send_modify(|snapshot| {
            let ttl = if handle.is_some() {
                MAX_AGE
            } else {
                Duration::from_secs(10)
            };
            snapshot.accounts.insert(
                did,
                Account::Checked {
                    expires: Instant::now() + ttl,
                    handle,
                },
            );
        });
    }
}

async fn describe(provider: &str, fetcher: &Fetcher, did: &str) -> Option<String> {
    let url = format!("{provider}/xrpc/com.atproto.repo.describeRepo?repo={did}");
    let bytes = fetcher.get_bytes(&url).await.ok()?;
    let description: Description = serde_json::from_slice(&bytes).ok()?;
    if !description.handle_is_correct || description.did != did {
        return None;
    }
    let player = Player {
        did: description.did,
        handle: description.handle,
    };
    valid_hint(&player).then_some(player.handle)
}
