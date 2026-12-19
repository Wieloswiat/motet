//! The worker process under its limits: a post that never ends, or eats
//! memory, is stopped, and the supervisor says so.

#![cfg(feature = "worker")]

use std::path::Path;
use std::process::{Output, Stdio};

use motet_render::job::{Failure, Job, Limits, Outcome, Prose};
use motet_render::supervisor::Supervisor;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

fn supervisor() -> Supervisor {
    Supervisor::new(env!("CARGO_BIN_EXE_motet-render-worker"), None)
}

fn job(source: &str) -> Job {
    Job {
        source: source.into(),
        date: (2026, 10, 19),
        limits: Limits::default(),
    }
}

async fn run_raw_worker(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_motet-render-worker"))
        .env_clear()
        .current_dir(Path::new("/"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("worker starts");
    let mut stdin = child.stdin.take().expect("stdin was piped");
    // The worker closes stdin once it refuses an oversize payload.
    match stdin.write_all(input).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => {}
        Err(err) => panic!("writing worker stdin failed: {err}"),
    }
    drop(stdin);
    child.wait_with_output().await.expect("worker finishes")
}

#[tokio::test]
async fn a_post_renders_through_the_worker() {
    let outcome = supervisor()
        .render(&job("Hello, *World*."))
        .await
        .expect("worker starts");
    assert_eq!(outcome.map(|r| r.pages.len()), Ok(1));
}

/// Preserve Typst semantics and literal angle brackets without handing the
/// client HTML to interpret. Escaping twice would display entities instead.
#[tokio::test]
async fn prose_preserves_emphasis_and_markup_as_literal_text() {
    let source = "The *door* opens. `</script>`";
    let prose = supervisor()
        .render_prose(&job(source))
        .await
        .expect("worker starts")
        .expect("prose");
    let tree = serde_json::to_value(prose).expect("preview JSON");
    assert_eq!(
        tree,
        serde_json::json!({"nodes": [{"tag": "p", "children": [
            {"text": "The "}, {"tag": "strong", "children": [{"text": "door"}]},
            {"text": " opens. "}, {"tag": "code", "children": [{"text": "</script>"}]}
        ]}]})
    );
}

/// The supported prefix must not become a misleading preview if the rest
/// contains a link, frame, attribute, forbidden file or ignored element.
#[tokio::test]
async fn unsupported_prose_refuses_the_whole_preview() {
    for source in [
        r#"Hello #link("https://example.com")[here]"#,
        r#"Hello #html.elem("script")[alert]"#,
        r#"Hello #html.elem("em", attrs: (style: "color:red"))[there]"#,
        "Hello #html.frame[there]",
        "Hello #h(2cm) there",
        r#"Hello #read("/etc/hostname")"#,
    ] {
        let result = supervisor().render_prose(&job(source)).await.expect("worker starts");
        assert!(matches!(result, Err(Failure::Source(_))), "{source}: {result:?}");
    }
}

/// Expansion can consume the whole output budget from a short source. A
/// text-only byte count misses deep trees, wide trees and JSON escaping.
#[tokio::test]
async fn prose_bounds_tree_shape_and_wire_bytes() {
    let nested = format!("{}x{}", "#strong[".repeat(17), "]".repeat(17));
    for source in [nested, "*x* ".repeat(1025)] {
        let result = supervisor().render_prose(&job(&source)).await.expect("worker starts");
        assert!(result.is_err(), "oversize tree accepted");
    }
    let mut expanded = job(r#"#("x" * 262145)"#);
    expanded.limits.max_output_bytes = usize::MAX;
    assert_eq!(
        supervisor().render_prose(&expanded).await.expect("worker starts"),
        Err(Failure::TooLarge(Prose::MAX_BYTES))
    );
    let mut tiny = job(&format!("`{}`", "\"".repeat(32)));
    tiny.limits.max_output_bytes = 100;
    assert_eq!(
        supervisor().render_prose(&tiny).await.expect("worker starts"),
        Err(Failure::TooLarge(100))
    );
}

#[tokio::test]
async fn endless_loops_are_stopped() {
    let mut endless = job("#for i in range(100000) { for j in range(100000) { } }");
    endless.limits.max_cpu_seconds = 1;
    endless.limits.max_wall_millis = 3_000;
    let outcome = supervisor().render(&endless).await.expect("worker starts");
    assert_eq!(outcome, Err(Failure::Timeout));
}

#[tokio::test]
async fn memory_hogs_are_stopped() {
    let mut hog = job("#let s = \"x\"\n#for i in range(40) { s = s + s }\n#s.len()");
    hog.limits.max_memory_bytes = 256 * 1024 * 1024;
    let outcome = supervisor().render(&hog).await.expect("worker starts");
    // Whichever limit it meets first (memory or CPU), it never renders.
    assert!(
        matches!(outcome, Err(Failure::Crashed | Failure::Timeout)),
        "{outcome:?}"
    );
}

/// Property: the worker accepts stdin up to `Limits::MAX_INPUT_BYTES` and
/// refuses any larger payload before parsing JSON.
/// Bug: unbounded `read_to_end` or silent `take(cap)` truncation lets a valid
/// JSON job padded past `MAX_INPUT_BYTES` with trailing spaces parse and render,
/// or reports a JSON syntax error on oversize non-JSON input.
#[tokio::test]
async fn oversize_stdin_is_refused_before_parsing() {
    let valid_json = serde_json::to_vec(&job("Hello.")).expect("job serializes");

    let mut at_cap = valid_json.clone();
    at_cap.resize(Limits::MAX_INPUT_BYTES, b' ');
    let ok = run_raw_worker(&at_cap).await;
    assert!(
        ok.status.success(),
        "input at cap must succeed: {:?}",
        std::str::from_utf8(&ok.stderr)
    );
    let outcome: Outcome = serde_json::from_slice(&ok.stdout).expect("valid outcome json");
    assert_eq!(outcome.map(|r| r.pages.len()), Ok(1));

    let mut over_cap = valid_json;
    over_cap.resize(Limits::MAX_INPUT_BYTES + 1, b' ');
    let refused = run_raw_worker(&over_cap).await;
    assert!(!refused.status.success(), "input one byte over cap must be refused");
    assert!(refused.stdout.is_empty(), "refused input must not emit an outcome");
    let stderr = std::str::from_utf8(&refused.stderr).expect("utf-8 stderr");
    assert!(
        stderr.contains("job input exceeds"),
        "expected size refusal before parse, got: {stderr}"
    );

    let bad_json = vec![b'{'; Limits::MAX_INPUT_BYTES + 4096];
    let refused_bad = run_raw_worker(&bad_json).await;
    assert!(!refused_bad.status.success());
    let stderr_bad = std::str::from_utf8(&refused_bad.stderr).expect("utf-8 stderr");
    assert!(
        stderr_bad.contains("job input exceeds"),
        "oversize invalid JSON must fail on size before parsing, got: {stderr_bad}"
    );
}

/// Property: `Supervisor::render` enforces `Limits::CEILING` even when a caller
/// passes larger limits.
/// Bug: forwarding unclamped `job.limits` allows oversize sources or lets an
/// endless loop outlast the ceiling wall and CPU bounds.
#[tokio::test]
async fn supervisor_clamps_limits_above_ceiling() {
    let mut oversize = job(&"a".repeat(Limits::CEILING.max_source_bytes + 1));
    oversize.limits.max_source_bytes = usize::MAX;
    let outcome = supervisor().render(&oversize).await.expect("supervisor runs");
    assert_eq!(outcome, Err(Failure::TooLong(Limits::CEILING.max_source_bytes)));

    let mut endless = job("#for i in range(100000) { for j in range(100000) { } }");
    endless.limits.max_cpu_seconds = 60;
    endless.limits.max_wall_millis = 60_000;
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), supervisor().render(&endless))
        .await
        .expect("clamped ceiling stops the loop well before 60s")
        .expect("worker starts");
    assert_eq!(outcome, Err(Failure::Timeout));
}

/// Property: invoking the worker directly with limits above `Limits::CEILING`
/// clamps every limit to the ceiling instead of raising OS limits or skipping
/// source bounds.
/// Bug: passing unclamped limits to `setrlimit` fails with `EPERM` after
/// ceiling limits are set, or lets a direct caller exceed the CPU or source
/// ceilings.
#[tokio::test]
async fn worker_clamps_limits_above_ceiling_directly() {
    let inflated = Limits {
        max_source_bytes: usize::MAX,
        max_memory_bytes: u64::MAX,
        max_cpu_seconds: 60,
        max_wall_millis: 60_000,
        max_output_bytes: usize::MAX,
    };

    let ok_job = Job {
        source: "Hello.".into(),
        date: (2026, 10, 19),
        limits: inflated,
    };
    let ok = run_raw_worker(&serde_json::to_vec(&ok_job).expect("job serializes")).await;
    assert!(
        ok.status.success(),
        "valid job with inflated limits must clamp cleanly: {:?}",
        std::str::from_utf8(&ok.stderr)
    );
    let outcome: Outcome = serde_json::from_slice(&ok.stdout).expect("valid outcome json");
    assert_eq!(outcome.map(|r| r.pages.len()), Ok(1));

    let long_job = Job {
        source: "a".repeat(Limits::CEILING.max_source_bytes + 1),
        date: (2026, 10, 19),
        limits: inflated,
    };
    let long = run_raw_worker(&serde_json::to_vec(&long_job).expect("job serializes")).await;
    assert!(long.status.success(), "deterministic refusal returns an outcome");
    let outcome: Outcome = serde_json::from_slice(&long.stdout).expect("valid outcome json");
    assert_eq!(outcome, Err(Failure::TooLong(Limits::CEILING.max_source_bytes)));

    let loop_job = Job {
        source: "#for i in range(100000) { for j in range(100000) { } }".into(),
        date: (2026, 10, 19),
        limits: inflated,
    };
    let loop_payload = serde_json::to_vec(&loop_job).expect("job serializes");
    let stopped = tokio::time::timeout(std::time::Duration::from_secs(10), run_raw_worker(&loop_payload))
        .await
        .expect("CPU ceiling stops endless loop well before 60s");
    assert!(
        !stopped.status.success(),
        "endless loop with inflated CPU limit must be killed at the ceiling"
    );
}

/// Property: hard-ceiling OS rlimits are active while the worker waits on stdin,
/// before any job bytes arrive.
/// Bug: applying rlimits only after reading and parsing stdin leaves `RLIMIT_AS`,
/// `RLIMIT_CPU`, `RLIMIT_NOFILE`, and `RLIMIT_CORE` at inherited parent limits
/// during stdin reads and JSON parsing.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn ceiling_rlimits_apply_before_stdin_is_read() {
    let child = Command::new(env!("CARGO_BIN_EXE_motet-render-worker"))
        .env_clear()
        .current_dir(Path::new("/"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("worker starts");
    let pid = child.id().expect("running worker has pid");
    let limits_path = format!("/proc/{pid}/limits");

    // Keep stdin open so the worker remains blocked before parsing any job.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut last_contents = String::new();
    loop {
        if let Ok(contents) = std::fs::read_to_string(&limits_path) {
            let as_ok = parse_proc_limit(&contents, "Max address space")
                .is_some_and(|(s, h)| s <= Limits::CEILING.max_memory_bytes && h <= Limits::CEILING.max_memory_bytes);
            let cpu_ok = parse_proc_limit(&contents, "Max cpu time")
                .is_some_and(|(s, h)| s <= Limits::CEILING.max_cpu_seconds && h <= Limits::CEILING.max_cpu_seconds);
            let nofile_ok = parse_proc_limit(&contents, "Max open files")
                .is_some_and(|(s, h)| s <= Limits::MAX_OPEN_FILES && h <= Limits::MAX_OPEN_FILES);
            let core_ok = parse_proc_limit(&contents, "Max core file size").is_some_and(|(s, h)| s == 0 && h == 0);
            if as_ok && cpu_ok && nofile_ok && core_ok {
                break;
            }
            last_contents = contents;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "ceiling rlimits were not active before stdin closed:\n{last_contents}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    drop(child);
}

#[cfg(target_os = "linux")]
fn parse_proc_limit(contents: &str, name: &str) -> Option<(u64, u64)> {
    let line = contents.lines().find(|line| line.starts_with(name))?;
    let rest = line.strip_prefix(name)?;
    let mut fields = rest.split_whitespace();
    let soft = fields.next()?.parse().ok()?;
    let hard = fields.next()?.parse().ok()?;
    Some((soft, hard))
}
