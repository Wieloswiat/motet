//! Configuration, from flags or the environment (`MOTET_TENOR_*`).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use clap::Args;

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

    #[arg(long, env = "MOTET_PLC_DIRECTORY", default_value = "https://plc.directory")]
    pub plc_directory: String,

    /// Allow plain HTTP and private addresses, including federation requests. Development only.
    #[arg(long, env = "MOTET_ALLOW_PRIVATE_NETWORK")]
    pub allow_private_network: bool,
}

fn parse_secs(s: &str) -> Result<Duration, std::num::ParseIntError> {
    s.parse().map(Duration::from_secs)
}
