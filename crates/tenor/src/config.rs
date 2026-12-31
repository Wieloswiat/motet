//! Configuration, from flags or the environment (`MOTET_TENOR_*`).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::ensure;
use atproto_identity::validation::{is_valid_did_method_plc, validate_service_endpoint};
use clap::Args;
use motet_rules::Did;
use url::Url;

use crate::store::{Reader, keys};

#[derive(Debug, Clone, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "These independent switches are operator controls, not states of one feature."
)]
pub struct Config {
    /// Maximum admitted HTTP requests before returning 503.
    #[arg(long, env = "MOTET_TENOR_MAX_IN_FLIGHT", default_value_t = 128)]
    pub max_in_flight: usize,
    /// Maximum simultaneous firehose subscriptions.
    #[arg(long, env = "MOTET_TENOR_MAX_FIREHOSE_CONNECTIONS", default_value_t = 64)]
    pub max_firehose_connections: usize,
    /// Deadline for ordinary HTTP requests, in seconds.
    #[arg(long, env = "MOTET_TENOR_REQUEST_TIMEOUT_SECS", default_value_t = 30)]
    pub request_timeout_secs: u64,
    /// Where to serve XRPC.
    #[arg(long, env = "MOTET_TENOR_LISTEN", default_value = "127.0.0.1:2584")]
    pub listen: SocketAddr,

    /// Enable controlled members play on a loopback listener only.
    #[arg(long, env = "MOTET_MEMBERS_PLAY")]
    pub members_play: bool,

    /// Dedicated AppView-to-tenor handoff key. Leave unset to disable conversion.
    #[arg(long, env = "MOTET_WORLD_CONVERSION_KEY_FILE")]
    pub conversion_key_file: Option<PathBuf>,

    /// Enable invited private play with accounts hosted at this HTTPS PDS origin.
    #[arg(long, env = "MOTET_INVITED_PLAYER_PDS")]
    pub invited_player_pds: Option<String>,

    /// Public origin advertised in each World's DID document.
    #[arg(long, env = "MOTET_TENOR_PUBLIC_URL")]
    pub public_url: url::Url,

    /// Opt in to the experimental service-authenticated members-only World writes.
    #[arg(long, env = "MOTET_TENOR_MEMBERS_WORLD_WRITES")]
    pub members_world_writes: bool,

    /// Handle suffixes, including the leading dot (for example `.motet.test`).
    /// A hosted handle adds one DNS label to a configured suffix.
    #[arg(long, env = "MOTET_TENOR_HANDLE_DOMAINS", value_delimiter = ',')]
    pub handle_domains: Vec<String>,

    /// Relay origins to announce this tenor to on startup and World creation.
    #[arg(long, env = "MOTET_TENOR_CRAWLERS", value_delimiter = ',')]
    pub relay_urls: Vec<url::Url>,

    /// S3-compatible endpoint for the tenor's bucket.
    #[arg(long, env = "MOTET_TENOR_S3_ENDPOINT")]
    pub s3_endpoint: String,
    #[arg(long, env = "MOTET_TENOR_S3_BUCKET")]
    pub s3_bucket: String,
    #[arg(long, env = "MOTET_TENOR_S3_ACCESS_KEY")]
    pub s3_access_key: String,
    #[arg(long, env = "MOTET_TENOR_S3_SECRET_KEY", hide_env_values = true)]
    pub s3_secret_key: String,
    #[arg(long, env = "MOTET_TENOR_S3_REGION", default_value = "us-east-1")]
    pub s3_region: String,
    /// Allow plain HTTP for the configured S3 endpoint only.
    #[arg(long, env = "MOTET_S3_ALLOW_HTTP")]
    pub s3_allow_http: bool,

    /// The shard this process writes. One shard to start; more come with
    /// multi-node takeover (see docs/adr/0006-storage.md).
    #[arg(long, env = "MOTET_TENOR_SHARD", default_value = "shard-0")]
    pub shard: String,

    /// Operations per group commit.
    #[arg(long, env = "MOTET_TENOR_MAX_BATCH", default_value_t = 256)]
    pub max_batch: usize,

    /// Seconds between checkpoints of the shard's state, when it changed.
    /// A takeover replays at most about this much of the log.
    #[arg(long, env = "MOTET_TENOR_CHECKPOINT_SECS", default_value = "10", value_parser = parse_secs)]
    pub checkpoint_every: Duration,

    /// The file holding the master key that seals every World's keys: 32
    /// bytes, raw or base64. Keep it outside the bucket, and back it up:
    /// without it no World on this tenor can sign again.
    #[arg(long, env = "MOTET_TENOR_MASTER_KEY_FILE")]
    pub master_key_file: PathBuf,

    /// Accounts that may delete any World here, as comma-separated PLC DIDs.
    #[arg(long, env = "MOTET_ADMIN_DIDS", default_value = "")]
    pub admin_dids: String,

    #[arg(long, env = "MOTET_PLC_DIRECTORY", default_value = "https://plc.directory")]
    pub plc_directory: String,

    /// Allow plain HTTP and private addresses, including federation requests. Development only.
    #[arg(long, env = "MOTET_ALLOW_PRIVATE_NETWORK")]
    pub allow_private_network: bool,
}

impl Config {
    /// Reject unsafe combinations before opening storage or claiming the shard.
    pub fn validate_play(&self) -> anyhow::Result<Option<Url>> {
        let controlled = self.members_play || self.members_world_writes;
        let Some(provider) = &self.invited_player_pds else {
            ensure!(
                self.conversion_key_file.is_none() || (self.members_play && self.members_world_writes),
                "World conversion needs members play and private World writes"
            );
            ensure!(
                !controlled || self.listen.ip().is_loopback(),
                "controlled members play requires a loopback tenor listener"
            );
            return Ok(None);
        };
        ensure!(
            !controlled && !self.allow_private_network,
            "invited play cannot use development switches"
        );
        for origin in [provider.as_str(), self.public_url.as_str(), self.plc_directory.as_str()] {
            ensure!(
                validate_service_endpoint(origin).is_ok() && Url::parse(origin)?.path() == "/",
                "invited play requires public HTTPS origins for the player PDS, tenor and PLC"
            );
        }
        Ok(Some(Url::parse(provider)?))
    }

    /// Require exact DIDs, not handles. A handle can move to someone else.
    pub fn operators(&self) -> anyhow::Result<Vec<Did>> {
        let list = self.admin_dids.trim();
        if list.is_empty() {
            return Ok(Vec::new());
        }
        list.split(',')
            .map(|did| {
                let did = did.trim();
                ensure!(
                    is_valid_did_method_plc(did),
                    "MOTET_ADMIN_DIDS needs comma-separated PLC DIDs"
                );
                Ok(Did::new(did))
            })
            .collect()
    }

    /// After `validate_play` and replay, refuse to downgrade a protected shard
    /// to the ordinary Space handlers, which do not check hosted accounts.
    pub async fn validate_replay(&self, reader: &Reader) -> anyhow::Result<()> {
        if self.invited_player_pds.is_some() || self.members_play || self.members_world_writes {
            return Ok(());
        }
        // Scan only World metadata, in small pages since it includes rules snapshots.
        // Any policy marker, even a closing or unknown version, requires opt-in.
        let mut after = None;
        loop {
            let mut rows = reader.scan(keys::WORLDS, after.as_deref(), 8).await?;
            ensure!(
                !rows.iter().any(|(key, _)| key.ends_with(keys::SCENE_POLICY_SUFFIX)),
                "this shard contains protected Worlds; configure invited play before serving it"
            );
            let Some((key, _)) = rows.pop() else {
                return Ok(());
            };
            after = Some(key);
        }
    }
}

fn parse_secs(s: &str) -> Result<Duration, std::num::ParseIntError> {
    s.parse().map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invited() -> Config {
        Config {
            max_in_flight: 1,
            max_firehose_connections: 1,
            request_timeout_secs: 30,
            listen: "0.0.0.0:2584".parse().expect("pod listener"),
            members_play: false,
            conversion_key_file: None,
            members_world_writes: false,
            invited_player_pds: Some("https://pds.motet.at".into()),
            public_url: "https://tenor.motet.at".parse().expect("tenor URL"),
            handle_domains: vec![],
            relay_urls: vec![],
            s3_endpoint: String::new(),
            s3_bucket: String::new(),
            s3_access_key: String::new(),
            s3_secret_key: String::new(),
            s3_region: String::new(),
            s3_allow_http: true,
            shard: String::new(),
            max_batch: 1,
            checkpoint_every: Duration::from_secs(10),
            master_key_file: PathBuf::new(),
            admin_dids: String::new(),
            plc_directory: "https://plc.directory".into(),
            allow_private_network: false,
        }
    }

    /// Even a policy marker beyond the first page must prevent a restart
    /// without hosted account checks. A public shard needs no such opt-in.
    #[tokio::test]
    async fn replay_cannot_downgrade_protected_worlds() {
        use std::sync::Arc;

        use bytes::Bytes;
        use object_store::{ObjectStore, memory::InMemory};

        use crate::keys::MasterKey;
        use crate::shard::{Entry, Mutation, Shard, Write};

        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let key = Arc::new(MasterKey::from_bytes(&[23; 32]));
        let mut shard = Shard::open(Arc::clone(&store), "restart", Arc::clone(&key))
            .await
            .unwrap();
        let entries = ('a'..='z').map(|suffix| Mutation {
            key: keys::world_info(&Did::new(format!("did:plc:aaaaaaaaaaaaaaaaaaaaaaa{suffix}"))).into(),
            value: Some(Bytes::from_static(b"{}")),
        });
        let write = |mutations| {
            Entry::Write(Write {
                mutations,
                events: vec![],
            })
        };
        shard.commit(&[write(entries.collect())]).await.unwrap();
        let mut config = invited();
        config.invited_player_pds = None;
        config.validate_replay(&shard.reader()).await.unwrap();
        let marker = Mutation {
            key: keys::members_only_scenes(&Did::new("did:plc:aaaaaaaaaaaaaaaaaaaaaaaz")).into(),
            value: Some(Bytes::from_static(b"v1")),
        };
        shard.commit(&[write(vec![marker])]).await.unwrap();
        shard.close().await.unwrap();
        let reopened = Shard::open(store, "restart", key).await.unwrap();
        let reader = reopened.reader();
        assert!(config.validate_replay(&reader).await.is_err());
        invited().validate_replay(&reader).await.unwrap();
        config.listen = "127.0.0.1:2584".parse().unwrap();
        config.members_world_writes = true;
        config.validate_replay(&reader).await.unwrap();
    }

    /// A leftover development flag or local origin must not silently turn
    /// the production listener into an unrestricted private World host.
    #[test]
    fn invited_play_rejects_development_modes_and_insecure_hosts() {
        let mut config = invited();
        assert!(matches!(config.validate_play(), Ok(Some(_))));
        config.allow_private_network = true;
        assert!(config.validate_play().is_err());
        config.allow_private_network = false;
        config.members_world_writes = true;
        assert!(config.validate_play().is_err());
        config.members_world_writes = false;
        config.members_play = true;
        assert!(config.validate_play().is_err());
        config.members_play = false;
        for host in [
            "http://pds.motet.at",
            "https://127.0.0.1",
            "https://pds.motet.at/profile",
        ] {
            config.invited_player_pds = Some(host.into());
            assert!(config.validate_play().is_err());
        }
        config.invited_player_pds = None;
        config.members_play = true;
        assert!(config.validate_play().is_err());
        config.listen = "127.0.0.1:2584".parse().expect("test listener");
        assert!(matches!(config.validate_play(), Ok(None)));
    }
}
