//! Both halves of a private connection load operator keys before serving.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use anyhow::{Context as _, ensure};
use zeroize::Zeroizing;

#[cfg_attr(
    unix,
    expect(
        clippy::verbose_bit_mask,
        reason = "The octal mask names the Unix group and other permission bits."
    )
)]
/// Read a regular file accessible only by the service account.
pub fn protected_file(path: &Path) -> anyhow::Result<File> {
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

/// Read a fixed-width binary credential. Text formats are not interchangeable.
pub fn read_key(path: &Path) -> anyhow::Result<Zeroizing<[u8; 32]>> {
    let mut file = protected_file(path)?;
    let mut key = Zeroizing::new([0; 32]);
    file.read_exact(key.as_mut())
        .context("protected key must contain 32 raw bytes")?;
    ensure!(
        file.read(&mut [0]).context("read protected key")? == 0,
        "protected key must contain 32 raw bytes"
    );
    Ok(key)
}
