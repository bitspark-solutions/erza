//! Phase 8 dry-run scenario tests: Erza coordinator identity exercised
//! end-to-end (mock provider, temp data/workspace) — safety defaults deny
//! writes/shell, explicit allow creates the jailed file, sessions resume,
//! and memory (keyword + semantic modes) recalls coordinator facts.

use std::path::{Path, PathBuf};
use std::process::Command;

fn erza() -> Command {
    Command::new(env!("CARGO_BIN_EXE_erza"))
}

fn run_ok(args: &[&str], config: &Path, extra_env: &[(&str, &str)]) -> String {
    let mut cmd = erza();
    cmd.arg("--config").arg(config).args(args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run erza");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "command {args:?} failed ({}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status
    );
    stdout
}

fn init_scenario(tag: &str) -> (PathBuf, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let data_dir: PathBuf = std::env::temp_dir().join(format!(
        "erza-scenario-{tag}-{}-{nanos}",
        std::process::id()
    ));
    let out = erza()
        .args(["init", "--data-dir"])
        .arg(&data_dir)
        .output()
        .expect("init");
    assert!(
        out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    (data_dir.clone(), data_dir.join("config.toml"))
}

const MOCK: [(&str, &str); 1] = [("ERZA_PROVIDER_NAME", "mock")];

#[test]
fn write_and_shell_denied_by_default() {
    let (data_dir, config) = init_scenario("write-denied");
    let sid = run_ok(&["session", "create", "--title", "s"], &config, &MOCK)
        .trim()
        .to_string();

    // WRITE_DEMO makes the (mock) model call write_file; defaults must deny.
    let out = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "WRITE_DEMO please save a note",
        ],
        &config,
        &MOCK,
    );
    assert!(out.contains("tool result:"), "run output:\n{out}");
    assert!(
        !data_dir.join("workspace/scenario-output.txt").exists(),
        "write_file must not create files under default deny policy"
    );
    let shown = run_ok(&["session", "show", &sid], &config, &MOCK);
    assert!(
        shown.contains("permission denied"),
        "expected permission-denied tool result:\n{shown}"
    );

    // SHELL_DEMO likewise: run_command denied before execution.
    let _ = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "SHELL_DEMO whoami",
        ],
        &config,
        &MOCK,
    );
    let shown = run_ok(&["session", "show", &sid], &config, &MOCK);
    assert!(
        shown.contains("permission denied"),
        "expected shell permission-denied result:\n{shown}"
    );

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn write_allowed_creates_jailed_file_and_session_resumes() {
    let (data_dir, config) = init_scenario("write-allowed");
    let sid = run_ok(&["session", "create", "--title", "s"], &config, &MOCK)
        .trim()
        .to_string();
    let allow = [
        ("ERZA_PROVIDER_NAME", "mock"),
        ("ERZA_ALLOW_WRITE_TOOLS", "1"),
    ];

    let out = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "WRITE_DEMO please save a note",
        ],
        &config,
        &allow,
    );
    assert!(out.contains("tool result:"), "run output:\n{out}");
    let written = data_dir.join("workspace/scenario-output.txt");
    assert!(written.exists(), "expected jailed file at {written:?}");
    assert_eq!(
        std::fs::read_to_string(&written).unwrap(),
        "written by scenario\n"
    );

    // Resume the same session in a fresh process.
    let out = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "continue please",
        ],
        &config,
        &allow,
    );
    assert!(out.contains("echo: continue please"), "resume:\n{out}");
    let shown = run_ok(&["session", "show", &sid], &config, &MOCK);
    assert!(shown.contains("WRITE_DEMO"), "show:\n{shown}");
    assert!(shown.contains("continue please"), "show:\n{shown}");

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn outbox_events_dispatch_to_file_and_collab_plan() {
    let (data_dir, config) = init_scenario("outbox");
    let sid = run_ok(&["session", "create", "--title", "s"], &config, &MOCK)
        .trim()
        .to_string();
    let _ = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "hello events",
        ],
        &config,
        &MOCK,
    );

    // Outbox: session.created + run.completed are pending.
    let out = run_ok(&["events", "list", "--pending"], &config, &MOCK);
    assert!(out.contains("session.created"), "pending:\n{out}");
    assert!(out.contains("run.completed"), "pending:\n{out}");

    // Dispatch to a JSONL file marks them sent.
    let events_file = data_dir.join("events.jsonl");
    let out = run_ok(
        &[
            "events",
            "dispatch",
            "--file",
            events_file.to_str().unwrap(),
        ],
        &config,
        &MOCK,
    );
    assert!(out.contains("sent=2"), "dispatch:\n{out}");
    let written = std::fs::read_to_string(&events_file).unwrap();
    assert!(written.contains("run.completed"), "file:\n{written}");
    assert!(
        !written.contains("hello events"),
        "event payloads must not carry prompt content:\n{written}"
    );
    let out = run_ok(&["events", "list", "--pending"], &config, &MOCK);
    assert!(out.contains("no events"), "pending after dispatch:\n{out}");

    // Collab plan: configure an endpoint in the temp config, print dry-run plan.
    let toml = std::fs::read_to_string(&config).unwrap();
    let toml = toml.replace(
        "clickup_endpoint = \"\"",
        "clickup_endpoint = \"https://example.invalid/list/task\"",
    );
    std::fs::write(&config, toml).unwrap();
    let out = run_ok(
        &[
            "collab",
            "plan",
            "clickup",
            "My task",
            "--description",
            "details",
        ],
        &config,
        &MOCK,
    );
    assert!(out.contains("planned_not_sent"), "plan:\n{out}");
    assert!(out.contains("My task"), "plan:\n{out}");

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn coordinator_memory_and_semantic_search_modes() {
    let (data_dir, config) = init_scenario("memory");

    // Coordinator fact: Erza delegates implementation, verifies evidence.
    let _ = run_ok(
        &[
            "memory",
            "add",
            "Sana handles implementation; Erza verifies evidence before marking done",
            "--category",
            "fact",
        ],
        &config,
        &MOCK,
    );
    let out = run_ok(
        &["memory", "search", "Sana implementation verifies"],
        &config,
        &MOCK,
    );
    assert!(out.contains("verifies evidence"), "keyword search:\n{out}");

    // Semantic mode ranks the strongest overlap first (Phase 6).
    let _ = run_ok(
        &["memory", "add", "alpha beta gamma", "--category", "fact"],
        &config,
        &MOCK,
    );
    let _ = run_ok(
        &[
            "memory",
            "add",
            "alpha delta epsilon zeta",
            "--category",
            "fact",
        ],
        &config,
        &MOCK,
    );
    let semantic = [
        ("ERZA_PROVIDER_NAME", "mock"),
        ("ERZA_MEMORY_SEARCH_MODE", "semantic"),
    ];
    let out = run_ok(
        &["memory", "search", "alpha beta gamma"],
        &config,
        &semantic,
    );
    let first = out.lines().next().unwrap_or("");
    assert!(
        first.contains("alpha beta gamma"),
        "semantic top hit should be the exact-overlap memory:\n{out}"
    );

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn daemon_runs_due_schedule() {
    use std::io::Write as _;
    use std::net::{TcpListener, TcpStream};
    use std::process::Stdio;

    let (data_dir, config) = init_scenario("scheduler");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();

    let mut child = erza()
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &port.to_string()])
        .env("ERZA_PROVIDER_NAME", "mock")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn daemon");

    // Wait until the daemon accepts connections.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut s) => {
                let _ = s.write_all(
                    b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
                );
                break;
            }
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            Err(e) => panic!("daemon never listened: {e}"),
        }
    }

    // Schedule a job due in 1s; the daemon tick (5s) must run it.
    let out = run_ok(
        &[
            "schedule",
            "add",
            "e2e-tick",
            "scheduled hello",
            "--every-secs",
            "1",
        ],
        &config,
        &MOCK,
    );
    assert!(!out.trim().is_empty(), "schedule add should print an id");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    let mut ran = false;
    while std::time::Instant::now() < deadline {
        let sessions = run_ok(&["session", "list"], &config, &MOCK);
        if sessions.contains("scheduled:e2e-tick") {
            ran = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    let _ = child.kill();
    let _ = child.wait();
    assert!(ran, "daemon scheduler never ran the due job within 25s");
    let _ = std::fs::remove_dir_all(&data_dir);
}
