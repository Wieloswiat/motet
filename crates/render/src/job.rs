//! What goes to a worker and what comes back.

use serde::{Deserialize, Serialize};

/// Bump when anything that affects output changes without the compiler's or
/// renderer's version changing: the sandbox, fonts, limits that truncate.
pub const POLICY_VERSION: u32 = 1;

/// One post version to render.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    /// Typst source, as it is in the record.
    pub source: String,
    /// The date `datetime.today()` sees: the post's own `createdAt`, so a
    /// render never depends on when it happened.
    pub date: (i32, u8, u8),
    pub limits: Limits,
}

/// Old jobs omit `format` and still expect the paged SVG response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    #[default]
    Svg,
    Prose,
}

/// The supervisor borrows the source; the worker owns it.
#[derive(Serialize, Deserialize)]
pub(crate) struct WireJob<S> {
    pub source: S,
    pub date: (i32, u8, u8),
    pub limits: Limits,
    #[serde(default)]
    pub format: Format,
}

/// Starting limits from the backend plan, for all of a post's layouts
/// together. To be tuned with measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_field_names,
    reason = "max_ distinguishes upper resource bounds and preserves the job wire format"
)]
pub struct Limits {
    pub max_source_bytes: usize,
    pub max_memory_bytes: u64,
    pub max_cpu_seconds: u64,
    pub max_wall_millis: u64,
    pub max_output_bytes: usize,
}

impl Limits {
    /// Hard upper bounds that no job may exceed.
    ///
    /// The worker applies these OS limits before reading stdin and clamps every
    /// requested limit to them; the supervisor enforces the same ceiling.
    pub const CEILING: Self = Self {
        max_source_bytes: 64 * 1024,
        max_memory_bytes: 512 * 1024 * 1024,
        max_cpu_seconds: 2,
        max_wall_millis: 5_000,
        max_output_bytes: 8 * 1024 * 1024,
    };

    /// Maximum open file descriptors permitted in the worker process.
    pub const MAX_OPEN_FILES: u64 = 64;

    /// Maximum serialized [`Job`] size accepted on worker stdin.
    ///
    /// JSON escaping expands a UTF-8 byte by at most 6x (`\u00XX`), plus fixed
    /// framing for the other fields.
    pub const MAX_INPUT_BYTES: usize = Self::CEILING.max_source_bytes * 6 + 4096;

    /// Returns a copy with every bound capped at [`Self::CEILING`].
    #[must_use]
    pub fn clamp_to_ceiling(self) -> Self {
        Self {
            max_source_bytes: self.max_source_bytes.min(Self::CEILING.max_source_bytes),
            max_memory_bytes: self.max_memory_bytes.min(Self::CEILING.max_memory_bytes),
            max_cpu_seconds: self.max_cpu_seconds.min(Self::CEILING.max_cpu_seconds),
            max_wall_millis: self.max_wall_millis.min(Self::CEILING.max_wall_millis),
            max_output_bytes: self.max_output_bytes.min(Self::CEILING.max_output_bytes),
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::CEILING
    }
}

/// A successful render.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rendered {
    /// One SVG per page.
    pub pages: Vec<String>,
    pub warnings: Vec<String>,
}

/// A semantic preview. Text nodes are plain text, never markup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prose {
    pub nodes: Vec<Node>,
}

impl Prose {
    pub const MAX_BYTES: usize = 256 * 1024;
    pub const MAX_DEPTH: usize = 16;
    pub const MAX_NODES: usize = 2048;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Node {
    Text { text: String },
    Element { tag: Tag, children: Vec<Self> },
}

/// No arbitrary element names, attributes, styles or link destinations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tag {
    P,
    Strong,
    Em,
    Code,
    Pre,
    Blockquote,
    Ul,
    Ol,
    Li,
    Br,
    H2,
    H3,
}

/// Why a render failed. Deterministic failures (the source is wrong) are
/// cached like successes; the others may succeed on another try.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Failure {
    #[error("the source doesn't compile: {}", .0.join("; "))]
    Source(Vec<String>),
    #[error("the source is over {0} bytes")]
    TooLong(usize),
    #[error("the output is over {0} bytes")]
    TooLarge(usize),
    #[error("rendering took too long")]
    Timeout,
    #[error("the worker ran out of memory or crashed")]
    Crashed,
}

impl Failure {
    /// Whether the same job will fail the same way every time.
    #[must_use]
    pub fn is_deterministic(&self) -> bool {
        matches!(self, Self::Source(_) | Self::TooLong(_) | Self::TooLarge(_))
    }
}

pub type Outcome = Result<Rendered, Failure>;

/// What a render is cached under. Artifacts are only valid for the exact
/// versions that produced them, so a compiler upgrade means re-rendering
/// from source, never reusing old output.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RenderKey {
    /// The post version's CID: the source is part of the record.
    pub cid: String,
    pub compiler: String,
    pub policy: u32,
}

#[cfg(feature = "worker")]
impl RenderKey {
    pub fn new(cid: impl Into<String>) -> Self {
        Self {
            cid: cid.into(),
            compiler: compiler_version(),
            policy: POLICY_VERSION,
        }
    }
}

/// The Typst version this worker compiles with.
#[must_use]
#[cfg(feature = "worker")]
pub fn compiler_version() -> String {
    format!("typst {}", typst::utils::version().raw())
}
