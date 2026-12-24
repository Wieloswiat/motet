//! The worker process: limits first, then one job, then exit.

use std::io::{Read, Write};
use std::path::PathBuf;

use typst_layout::PagedDocument;

use crate::job::{Failure, Format, Job, Limits, Outcome, Rendered, WireJob};
use crate::world::Sandbox;

mod prose;

/// Runs one job from stdin and writes its outcome to stdout as JSON.
///
/// Applies hard-ceiling OS resource limits before reading stdin, bounds stdin
/// to [`Limits::MAX_INPUT_BYTES`], and tightens address-space and CPU limits
/// to the clamped job limits before compiling. Exceeding the CPU limit kills
/// the process; exceeding the memory limit makes allocation fail, which aborts
/// it. The supervisor reports either as a failure.
pub fn run(packages: Option<PathBuf>) -> std::io::Result<()> {
    apply_ceiling_limits()?;
    let input = read_bounded_input(std::io::stdin().lock(), Limits::MAX_INPUT_BYTES)?;
    let wire: WireJob<String> = serde_json::from_slice(&input).map_err(std::io::Error::other)?;
    let job = Job {
        source: wire.source,
        date: wire.date,
        limits: wire.limits.clamp_to_ceiling(),
    };
    apply_job_limits(job.limits)?;
    // Each process renders one post. A pool sized for the host can exhaust
    // the job's address space on thread stacks before Typst sees the post.
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build_global()
        .map_err(std::io::Error::other)?;
    let mut stdout = std::io::stdout().lock();
    match wire.format {
        Format::Svg => serde_json::to_writer(&mut stdout, &render(&job, packages)).map_err(std::io::Error::other)?,
        Format::Prose => prose::write(&mut stdout, job)?,
    }
    stdout.flush()
}

fn read_bounded_input(reader: impl Read, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    // Read one byte past the cap so oversize payloads fail explicitly instead
    // of silently truncating.
    let limit = u64::try_from(max_bytes).unwrap_or(u64::MAX).saturating_add(1);
    let mut input = Vec::new();
    reader.take(limit).read_to_end(&mut input)?;
    if input.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("job input exceeds {max_bytes} bytes"),
        ));
    }
    Ok(input)
}

#[cfg(unix)]
fn lower_rlimit(resource: rlimit::Resource, limit: u64) -> std::io::Result<()> {
    let (soft, hard) = rlimit::getrlimit(resource)?;
    let next_hard = hard.min(limit);
    let next_soft = soft.min(next_hard);
    rlimit::setrlimit(resource, next_soft, next_hard)
}

#[cfg(unix)]
fn apply_ceiling_limits() -> std::io::Result<()> {
    lower_rlimit(rlimit::Resource::AS, Limits::CEILING.max_memory_bytes)?;
    lower_rlimit(rlimit::Resource::CPU, Limits::CEILING.max_cpu_seconds)?;
    lower_rlimit(rlimit::Resource::NOFILE, Limits::MAX_OPEN_FILES)?;
    lower_rlimit(rlimit::Resource::CORE, 0)
}

#[cfg(unix)]
fn apply_job_limits(limits: Limits) -> std::io::Result<()> {
    let limits = limits.clamp_to_ceiling();
    lower_rlimit(rlimit::Resource::AS, limits.max_memory_bytes)?;
    lower_rlimit(rlimit::Resource::CPU, limits.max_cpu_seconds)
}

#[cfg(not(unix))]
fn apply_ceiling_limits() -> std::io::Result<()> {
    Err(std::io::Error::other("the render worker needs OS resource limits"))
}

#[cfg(not(unix))]
fn apply_job_limits(_limits: Limits) -> std::io::Result<()> {
    Err(std::io::Error::other("the render worker needs OS resource limits"))
}

/// Compiles in this process. The worker calls it after applying limits;
/// tests call it directly to check the sandbox itself.
pub fn render(job: &Job, packages: Option<PathBuf>) -> Outcome {
    let limits = job.limits.clamp_to_ceiling();
    if job.source.len() > limits.max_source_bytes {
        return Err(Failure::TooLong(limits.max_source_bytes));
    }
    let world = Sandbox::new(job.source.clone(), job.date, packages);
    let warned = typst::compile::<PagedDocument>(&world);
    let warnings = warned.warnings.iter().map(|w| w.message.to_string()).collect();
    let document = warned
        .output
        .map_err(|errors| Failure::Source(errors.iter().map(|e| e.message.to_string()).collect()))?;
    let options = typst_svg::SvgOptions::default();
    let mut size = 0;
    let mut pages = Vec::with_capacity(document.pages().len());
    for page in document.pages() {
        let svg = typst_svg::svg(page, &options);
        size += svg.len();
        if size > limits.max_output_bytes {
            return Err(Failure::TooLarge(limits.max_output_bytes));
        }
        pages.push(svg);
    }
    Ok(Rendered { pages, warnings })
}
