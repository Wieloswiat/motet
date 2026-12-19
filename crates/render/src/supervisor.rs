//! The parent's side: one worker process per job, killed if it overruns.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::job::{Failure, Format, Job, Node, Outcome, Prose, WireJob};

#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    #[error("can't start the render worker: {0}")]
    Spawn(#[from] std::io::Error),
}

/// Runs jobs in worker processes.
#[derive(Clone, Debug)]
pub struct Supervisor {
    worker: PathBuf,
    packages: Option<PathBuf>,
}

impl Supervisor {
    /// `worker` is the `motet-render-worker` binary. It runs with an empty
    /// environment, no arguments but the package mirror, and `/` as its
    /// working directory.
    pub fn new(worker: impl Into<PathBuf>, packages: Option<PathBuf>) -> Self {
        Self {
            worker: worker.into(),
            packages,
        }
    }

    /// # Panics
    ///
    /// Panics only if a `Job` cannot serialize or a spawned child lacks its
    /// configured pipes. Jobs contain only JSON-serializable strings and
    /// integers, and both pipes are requested before spawning.
    pub async fn render(&self, job: &Job) -> Result<Outcome, SupervisorError> {
        self.request(job, Format::Svg).await
    }

    /// Preview only supported prose. Any failure means the caller should show source.
    /// No package mirror is available in this mode.
    ///
    /// # Panics
    ///
    /// The same pipe and serialization invariants as [`Self::render`] apply.
    pub async fn render_prose(&self, job: &Job) -> Result<Result<Prose, Failure>, SupervisorError> {
        let result = self.request::<Prose>(job, Format::Prose).await?;
        Ok(result.and_then(|prose| {
            let mut remaining = Prose::MAX_NODES;
            if prose.nodes.is_empty() || !bounded(&prose.nodes, 1, &mut remaining) {
                return Err(Failure::Crashed);
            }
            Ok(prose)
        }))
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        job: &Job,
        format: Format,
    ) -> Result<Result<T, Failure>, SupervisorError> {
        let Job { source, date, limits } = job;
        let limits = limits.clamp_to_ceiling();
        if source.len() > limits.max_source_bytes {
            return Ok(Err(Failure::TooLong(limits.max_source_bytes)));
        }
        let mut command = Command::new(&self.worker);
        command
            .env_clear()
            .current_dir(Path::new("/"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if format == Format::Svg
            && let Some(packages) = &self.packages
        {
            command.arg(packages);
        }
        let mut child = command.spawn()?;
        let wire = WireJob {
            source,
            date: *date,
            limits,
            format,
        };
        let input = serde_json::to_vec(&wire).expect("jobs always serialize");
        let mut stdin = child.stdin.take().expect("stdin was piped");
        let mut stdout = child.stdout.take().expect("stdout was piped");

        // SVG limits count unescaped pages; prose limits count serialized JSON.
        let cap = match format {
            Format::Svg => limits.max_output_bytes * 2 + 4096,
            Format::Prose => limits.max_output_bytes.min(Prose::MAX_BYTES),
        };
        let exchange = async {
            stdin.write_all(&input).await?;
            drop(stdin);
            let mut output = Vec::new();
            (&mut stdout).take(cap as u64 + 1).read_to_end(&mut output).await?;
            // Do not wait on a worker blocked on a full pipe.
            if output.len() > cap {
                return Ok(Err(Failure::TooLarge(cap)));
            }
            let status = child.wait().await?;
            Ok::<_, std::io::Error>(if status.success() {
                serde_json::from_slice(&output).unwrap_or(Err(Failure::Crashed))
            } else {
                Err(cpu_or_crash(status))
            })
        };
        let wall = Duration::from_millis(limits.max_wall_millis);
        let Ok(result) = tokio::time::timeout(wall, exchange).await else {
            // Dropping the child kills it (kill_on_drop).
            return Ok(Err(Failure::Timeout));
        };
        Ok(result.unwrap_or(Err(Failure::Crashed)))
    }
}

fn bounded(nodes: &[Node], depth: usize, remaining: &mut usize) -> bool {
    if nodes.len() > *remaining || (depth > Prose::MAX_DEPTH && !nodes.is_empty()) {
        return false;
    }
    *remaining -= nodes.len();
    nodes.iter().all(|node| match node {
        Node::Text { .. } => true,
        Node::Element { children, .. } => bounded(children, depth + 1, remaining),
    })
}

#[cfg(unix)]
fn cpu_or_crash(status: std::process::ExitStatus) -> Failure {
    use std::os::unix::process::ExitStatusExt;
    // SIGXCPU (24 on Linux and macOS) or SIGKILL at the hard CPU limit.
    match status.signal() {
        Some(24 | 9) => Failure::Timeout,
        _ => Failure::Crashed,
    }
}

#[cfg(not(unix))]
fn cpu_or_crash(_status: std::process::ExitStatus) -> Failure {
    Failure::Crashed
}
