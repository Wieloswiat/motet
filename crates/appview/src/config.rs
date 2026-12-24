//! Configuration, from flags or the environment (`MOTET_APPVIEW_*`).

use std::fs::File;
use std::io::Read as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, ensure};
use clap::Args;
use futures::TryStreamExt as _;
use object_store::aws::{AmazonS3Builder, S3ConditionalPut};
use object_store::{ObjectStore as _, path::Path as ObjectPath};
use serde::Deserialize;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::archive::private::PrivateStore;

#[derive(Debug, Clone, Args)]
pub struct Config {
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: String,

    /// S3-compatible storage for the archive.
    #[arg(long, env = "MOTET_APPVIEW_S3_ENDPOINT")]
    pub s3_endpoint: String,
    #[arg(long, env = "MOTET_APPVIEW_S3_BUCKET")]
    pub s3_bucket: String,
    #[arg(long, env = "MOTET_APPVIEW_S3_ACCESS_KEY")]
    pub s3_access_key: String,
    #[arg(long, env = "MOTET_APPVIEW_S3_SECRET_KEY", hide_env_values = true)]
    pub s3_secret_key: String,
    #[arg(long, env = "MOTET_APPVIEW_S3_REGION", default_value = "us-east-1")]
    pub s3_region: String,
    /// Allow plain HTTP for the configured S3 endpoint only.
    #[arg(long, env = "MOTET_S3_ALLOW_HTTP")]
    pub s3_allow_http: bool,
    #[arg(long, env = "MOTET_APPVIEW_ARCHIVE_PREFIX", default_value = "archive")]
    pub archive_prefix: String,

    /// Protected archive configuration for explicitly isolated private playback and offline rebuild.
    #[arg(long = "private-archive-config", env = "MOTET_APPVIEW_PRIVATE_ARCHIVE_CONFIG")]
    pub private_archive_file: Option<PathBuf>,

    /// Allow plain HTTP and private addresses, including federation requests. Development only.
    #[arg(long, env = "MOTET_ALLOW_PRIVATE_NETWORK")]
    pub allow_private_network: bool,

    #[arg(long, env = "MOTET_PLC_DIRECTORY", default_value = "https://plc.directory")]
    pub plc_directory: String,
}

#[derive(Debug, Clone, Args)]
pub struct Serve {
    /// Trusted executable for limited, on-demand Typst previews.
    #[arg(
        long,
        env = "MOTET_APPVIEW_RENDER_WORKER",
        default_value = "/bin/motet-render-worker"
    )]
    pub render_worker: PathBuf,

    /// Maximum admitted HTTP requests before returning 503.
    #[arg(long, env = "MOTET_APPVIEW_MAX_IN_FLIGHT", default_value_t = 128)]
    pub max_in_flight: usize,
    /// Deadline for an ordinary HTTP request, in seconds.
    #[arg(long, env = "MOTET_APPVIEW_REQUEST_TIMEOUT_SECS", default_value_t = 30)]
    pub request_timeout_secs: u64,
    #[command(flatten)]
    pub config: Config,

    #[arg(long, env = "MOTET_APPVIEW_LISTEN", default_value = "127.0.0.1:2583")]
    pub listen: SocketAddr,

    /// Enable controlled members play on a loopback listener only.
    #[arg(long, env = "MOTET_MEMBERS_PLAY")]
    pub members_play: bool,

    /// Run invited play with this HTTPS origin as both signup host and consent provider.
    #[arg(long, env = "MOTET_INVITED_PLAYER_PDS")]
    pub invited_player_pds: Option<String>,

    /// The DID this AppView answers service auth for, with its fragment.
    #[arg(
        long,
        env = "MOTET_APPVIEW_SERVICE_DID",
        default_value = "did:web:localhost#motet_appview"
    )]
    pub service_did: String,
    /// Public HTTPS origin shared by the web app and AppView.
    #[arg(long, env = "MOTET_APPVIEW_PUBLIC_ORIGIN")]
    pub public_origin: String,

    /// HTTPS origin of the PDS or OAuth entryway used for account creation.
    #[arg(long, env = "MOTET_APPVIEW_DEFAULT_PDS")]
    pub default_pds: String,

    /// Enable explicit private consent only for this known-compatible PDS/AS origin.
    #[arg(long, env = "MOTET_APPVIEW_PRIVATE_CONSENT_PDS")]
    pub private_consent_pds: Option<String>,

    /// Default tenor for reserving and creating Worlds.
    #[arg(long, env = "MOTET_APPVIEW_TENOR_URL")]
    pub tenor_url: String,

    /// Bare service DID of the default tenor.
    #[arg(long, env = "MOTET_APPVIEW_TENOR_DID")]
    pub tenor_did: String,

    /// P-256 OAuth client signing key, as 32 raw bytes or standard base64.
    #[arg(long, env = "MOTET_APPVIEW_OAUTH_SIGNING_KEY_FILE")]
    pub oauth_signing_key_file: PathBuf,

    /// Independent 32-byte key used to seal pending logins and sessions.
    #[arg(long, env = "MOTET_APPVIEW_SESSION_KEY_FILE")]
    pub session_key_file: PathBuf,

    /// Directory with private `smtp-url` and `sender` files for opt-in Inbox reminders.
    #[arg(long, env = "MOTET_APPVIEW_INBOX_EMAIL_CONFIG")]
    pub inbox_email_config: Option<PathBuf>,

    /// Exact PLC DIDs allowed to manage player signup invitations.
    #[arg(long, env = "MOTET_ADMIN_DIDS", default_value = "")]
    pub admin_dids: String,

    /// Comma-separated player DIDs allowed to review reports made to Motet.
    #[arg(
        long,
        env = "MOTET_APPVIEW_MODERATOR_DIDS",
        default_value = "",
        hide_env_values = true
    )]
    pub moderator_dids: String,

    /// Dedicated invitation credential. Never set the PDS master password here.
    #[arg(long, env = "MOTET_INVITE_PASSWORD", hide_env_values = true)]
    pub invite_password: Option<String>,

    /// Tap HTTP(S) URL. Without it, only the API runs.
    #[arg(long, env = "MOTET_APPVIEW_TAP_URL")]
    pub tap_url: Option<String>,

    /// Tap administrator password for HTTP Basic authentication.
    #[arg(long, env = "MOTET_APPVIEW_TAP_ADMIN_PASSWORD", hide_env_values = true)]
    pub tap_admin_password: Option<String>,
}

impl Serve {
    /// Return whether to install the private routes, before touching the database or archive.
    pub fn validate_members_play(&self) -> anyhow::Result<bool> {
        if let Some(provider) = &self.invited_player_pds {
            ensure!(
                !self.members_play && self.private_consent_pds.is_none() && !self.config.allow_private_network,
                "invited play cannot use development networking or controlled play settings"
            );
            ensure!(provider == &self.default_pds, "invited play must use the signup PDS");
            for origin in [
                provider,
                &self.public_origin,
                &self.tenor_url,
                &self.config.plc_directory,
            ] {
                let parsed = Url::parse(origin).context("invalid invited play origin")?;
                ensure!(
                    parsed.scheme() == "https"
                        && parsed.port().is_none()
                        && parsed.origin().ascii_serialization() == *origin,
                    "invited play requires canonical HTTPS origins"
                );
                atproto_identity::validation::validate_service_endpoint(origin)
                    .context("invited play requires public DNS hostnames")?;
            }
        } else if self.members_play {
            ensure!(
                self.listen.ip().is_loopback(),
                "members play requires a loopback AppView listener"
            );
            ensure!(
                self.private_consent_pds.is_some(),
                "members play requires a configured private consent provider"
            );
        } else {
            return Ok(false);
        }
        ensure!(
            self.config.private_archive_file.is_some(),
            "members play requires protected archive configuration"
        );
        ensure!(
            self.request_timeout_secs >= 45,
            "members play requires an AppView request timeout of at least 45 seconds"
        );
        Ok(true)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtectedArchive {
    endpoint: String,
    bucket: String,
    access_key_id: String,
    #[serde(deserialize_with = "zeroized_string")]
    secret_access_key: Zeroizing<String>,
    region: String,
    master_key_file: PathBuf,
    namespace_file: PathBuf,
    #[serde(default)]
    allow_http: bool,
}

impl Config {
    /// Both serving and offline rebuild must open the same protected archive.
    /// Only the explicit file configures this client; it inherits no public defaults.
    pub async fn protected_store(&self) -> anyhow::Result<Option<Arc<PrivateStore>>> {
        let Some(path) = self.private_archive_file.as_deref() else {
            return Ok(None);
        };
        Ok(Some(ProtectedArchive::load(path, self).await?))
    }
}

impl ProtectedArchive {
    async fn load(path: &Path, public: &Config) -> anyhow::Result<Arc<PrivateStore>> {
        let bytes = read_protected_config(path).context("protected archive configuration")?;
        let config: Self =
            serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid protected archive configuration"))?;
        let endpoint = config.endpoint(public)?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let master = read_key(&parent.join(&config.master_key_file))?;
        let namespace = read_key(&parent.join(&config.namespace_file))?;
        ensure!(
            *master != [0; 32] && *namespace != [0; 32] && *master != *namespace,
            "protected archive master and namespace must be distinct, nonzero values"
        );
        let bucket = AmazonS3Builder::new()
            .with_endpoint(endpoint.as_str())
            .with_bucket_name(&config.bucket)
            .with_access_key_id(&config.access_key_id)
            .with_secret_access_key(config.secret_access_key.as_str())
            .with_region(&config.region)
            .with_allow_http(config.allow_http)
            .with_conditional_put(S3ConditionalPut::ETagMatch)
            .build()
            .map_err(|_| anyhow::anyhow!("invalid protected archive bucket configuration"))?;
        // Before starting the writer, confirm access without changing the store.
        let prefix = ObjectPath::from("startup-check");
        tokio::time::timeout(Duration::from_secs(5), bucket.list(Some(&prefix)).try_next())
            .await
            .map_err(|_| anyhow::anyhow!("protected archive startup check timed out"))?
            .map_err(|_| anyhow::anyhow!("protected archive bucket is unavailable"))?;
        Ok(Arc::new(PrivateStore::new(Arc::new(bucket), *namespace, master)))
    }

    fn endpoint(&self, public: &Config) -> anyhow::Result<Url> {
        ensure!(
            !self.bucket.eq_ignore_ascii_case(&public.s3_bucket)
                && self.access_key_id != public.s3_access_key
                && self.secret_access_key.as_str() != public.s3_secret_key.as_str(),
            "protected archive must use a separate bucket and credentials",
        );
        ensure!(
            !self.bucket.is_empty()
                && !self.access_key_id.is_empty()
                && !self.secret_access_key.is_empty()
                && !self.region.is_empty(),
            "protected archive requires explicit storage settings",
        );
        let endpoint = Url::parse(&self.endpoint).map_err(|_| anyhow::anyhow!("invalid protected archive endpoint"))?;
        let loopback = match endpoint.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        ensure!(
            endpoint.host().is_some()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.path() == "/"
                && endpoint.query().is_none()
                && endpoint.fragment().is_none()
                && (endpoint.scheme() == "https" || (self.allow_http && endpoint.scheme() == "http" && loopback)),
            "protected archive requires an HTTPS origin or explicit loopback HTTP",
        );
        Ok(endpoint)
    }
}

fn zeroized_string<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

pub(crate) fn read_protected_config(path: &Path) -> anyhow::Result<Zeroizing<Vec<u8>>> {
    const FILE_LIMIT: u64 = 8192;
    let mut bytes = Zeroizing::new(Vec::new());
    protected_file(path)?
        .take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .context("read protected configuration")?;
    ensure!(
        u64::try_from(bytes.len())? <= FILE_LIMIT,
        "protected configuration exceeded its size limit"
    );
    Ok(bytes)
}

#[cfg_attr(
    unix,
    expect(
        clippy::verbose_bit_mask,
        reason = "The octal mask names the Unix group and other permission bits."
    )
)]
fn protected_file(path: &Path) -> anyhow::Result<File> {
    ensure!(
        std::fs::metadata(path).context("inspect protected input")?.is_file(),
        "protected input must be a regular file"
    );
    let file = File::open(path).context("open protected input")?;
    let metadata = file.metadata().context("inspect protected input")?;
    ensure!(metadata.is_file(), "protected input must be a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "protected input must not be accessible to group or others"
        );
    }
    Ok(file)
}

fn read_key(path: &Path) -> anyhow::Result<Zeroizing<[u8; 32]>> {
    let mut file = protected_file(path)?;
    let mut key = Zeroizing::new([0; 32]);
    file.read_exact(key.as_mut())
        .context("protected archive key must contain 32 raw bytes")?;
    ensure!(
        file.read(&mut [0]).context("read protected archive key")? == 0,
        "protected archive key must contain 32 raw bytes"
    );
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public_config() -> Config {
        Config {
            database_url: "postgresql://127.0.0.1/motet".into(),
            s3_endpoint: "https://objects.example.test".into(),
            s3_bucket: "ordinary".into(),
            s3_access_key: "ordinary-access".into(),
            s3_secret_key: "ordinary-secret".into(),
            s3_region: "us-east-1".into(),
            s3_allow_http: true,
            archive_prefix: "archive".into(),
            private_archive_file: None,
            allow_private_network: true,
            plc_directory: "https://plc.example.test".into(),
        }
    }

    /// Even a development server that allows private networking must never
    /// accidentally use its ordinary bucket, principal, or external plaintext.
    #[test]
    fn protected_archive_does_not_inherit_public_permissions() {
        let public = public_config();
        let mut protected = ProtectedArchive {
            endpoint: "http://127.0.0.1:9010".into(),
            bucket: "members-only".into(),
            access_key_id: "members-access".into(),
            secret_access_key: Zeroizing::new("members-secret".into()),
            region: "us-east-1".into(),
            master_key_file: "master".into(),
            namespace_file: "namespace".into(),
            allow_http: false,
        };
        assert!(protected.endpoint(&public).is_err());
        protected.allow_http = true;
        assert!(protected.endpoint(&public).is_ok());
        protected.endpoint = "http://objects.example.test".into();
        assert!(protected.endpoint(&public).is_err());
        protected.endpoint = public.s3_endpoint.clone();
        protected.bucket = public.s3_bucket.clone();
        assert!(protected.endpoint(&public).is_err());
        "members-only".clone_into(&mut protected.bucket);
        protected.access_key_id = public.s3_access_key.clone();
        assert!(protected.endpoint(&public).is_err());
    }

    /// A valid ordinary CLI may not activate protected read without explicitly
    /// giving it local reachability, storage, issuer and request budget.
    #[test]
    fn members_play_rejects_an_incompatible_server_before_startup() {
        let mut args = Serve {
            render_worker: "/unused".into(),
            max_in_flight: 8,
            request_timeout_secs: 30,
            config: public_config(),
            listen: "0.0.0.0:2583".parse().expect("ordinary listener"),
            members_play: false,
            invited_player_pds: None,
            service_did: "did:web:app.example.test#motet_appview".into(),
            public_origin: "https://app.example.test".into(),
            default_pds: "https://pds.example.test".into(),
            private_consent_pds: None,
            tenor_url: "https://tenor.example.test".into(),
            tenor_did: "did:web:tenor.example.test".into(),
            oauth_signing_key_file: "oauth".into(),
            session_key_file: "session".into(),
            inbox_email_config: None,
            tap_url: None,
            tap_admin_password: None,
            admin_dids: String::new(),
            moderator_dids: String::new(),
            invite_password: None,
        };
        assert!(!args.validate_members_play().expect("ordinary server"));
        args.members_play = true;
        assert!(args.validate_members_play().is_err());
        args.listen = "127.0.0.1:2583".parse().expect("loopback listener");
        assert!(args.validate_members_play().is_err());
        args.private_consent_pds = Some(args.default_pds.clone());
        args.config.private_archive_file = Some("protected.json".into());
        assert!(args.validate_members_play().is_err());
        args.request_timeout_secs = 45;
        assert!(args.validate_members_play().expect("controlled play"));

        // A non-loopback listener must never inherit development consent or network access.
        args.listen = "0.0.0.0:2583".parse().expect("pod listener");
        assert!(args.validate_members_play().is_err());
        args.invited_player_pds = Some(args.default_pds.clone());
        assert!(args.validate_members_play().is_err());
        args.members_play = false;
        args.private_consent_pds = None;
        assert!(args.validate_members_play().is_err());
        args.config.allow_private_network = false;
        assert!(args.validate_members_play().expect("invited play"));
        args.invited_player_pds = Some("https://other.example.test".into());
        assert!(args.validate_members_play().is_err());
        args.default_pds = "http://pds.example.test".into();
        args.invited_player_pds = Some(args.default_pds.clone());
        assert!(args.validate_members_play().is_err());
    }
}
