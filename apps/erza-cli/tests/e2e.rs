//! End-to-end CLI workflow with the offline mock provider:
//! init -> doctor -> run (tool demo) -> restart -> resume session -> memory.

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

#[test]
fn full_cli_vertical_slice() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let data_dir: PathBuf =
        std::env::temp_dir().join(format!("erza-e2e-{}-{nanos}", std::process::id()));
    let config = data_dir.join("config.toml");
    let mock = [("ERZA_PROVIDER_NAME", "mock")];

    // init (no --config: init creates the profile at data-dir)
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
    assert!(config.exists());

    // doctor passes with mock provider
    let out = run_ok(&["doctor"], &config, &mock);
    assert!(out.contains("all checks passed"), "doctor output:\n{out}");

    // tools list shows read tools, hides writes by default
    let out = run_ok(&["tools", "list"], &config, &mock);
    assert!(out.contains("list_directory"));
    assert!(out.contains("tools hidden"));

    // Run 1: TOOL_DEMO triggers a real list_directory call through the agent loop.
    // (stdout contains streamed text "tool result: ..." plus stderr stats)
    let sid_out = run_ok(&["session", "create", "--title", "e2e"], &config, &mock);
    let sid = sid_out.trim().to_string();
    assert!(!sid.is_empty());
    let out = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "TOOL_DEMO please list the workspace",
        ],
        &config,
        &mock,
    );
    assert!(out.contains("tool result:"), "run output:\n{out}");

    // Restart (new process) and resume the same session with a plain echo turn.
    let out = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "hello again",
        ],
        &config,
        &mock,
    );
    assert!(out.contains("echo: hello again"), "resume output:\n{out}");

    // Session history persisted across restarts.
    let out = run_ok(&["session", "show", &sid], &config, &mock);
    assert!(out.contains("TOOL_DEMO"), "show output:\n{out}");
    assert!(
        out.contains("[tool_call list_directory"),
        "show output:\n{out}"
    );
    assert!(out.contains("[tool]"), "show output:\n{out}");

    // Session list shows it.
    let out = run_ok(&["session", "list"], &config, &mock);
    assert!(out.contains(&sid), "list output:\n{out}");

    // Memory add + search.
    let _ = run_ok(
        &[
            "memory",
            "add",
            "The staging environment is on the small VPS",
            "--category",
            "fact",
        ],
        &config,
        &mock,
    );
    let out = run_ok(&["memory", "search", "staging VPS"], &config, &mock);
    assert!(out.contains("staging environment"), "memory search:\n{out}");

    // Config show never prints a secret value.
    let out = run_ok(&["config", "show"], &config, &mock);
    assert!(out.contains("api_key_present="));

    // Usage analytics command (Phase 6).
    let out = run_ok(&["usage"], &config, &mock);
    assert!(out.contains("total_tokens:"), "usage output:\n{out}");
    assert!(out.contains("sessions:"), "usage output:\n{out}");

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn storage_migrate_requires_postgres_url() {
    let out = erza()
        .args(["storage", "migrate"])
        .env_remove("POSTGRES_URL")
        .output()
        .expect("run erza");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("POSTGRES_URL is not set"),
        "stderr:\n{stderr}"
    );
}

fn init_data_dir(tag: &str) -> (PathBuf, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let data_dir = std::env::temp_dir().join(format!("erza-{tag}-{}-{nanos}", std::process::id()));
    let out = erza()
        .args(["init", "--data-dir"])
        .arg(&data_dir)
        .env_remove("POSTGRES_URL")
        .output()
        .expect("init");
    assert!(
        out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let config = data_dir.join("config.toml");
    (data_dir, config)
}

#[test]
fn audit_list_and_prune_cli() {
    let (data_dir, config) = init_data_dir("audit-cli");
    let mock = [("ERZA_PROVIDER_NAME", "mock")];
    let sid = run_ok(&["session", "create", "--title", "audit"], &config, &mock)
        .trim()
        .to_string();
    let _ = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "TOOL_DEMO audit me",
        ],
        &config,
        &mock,
    );

    let out = run_ok(&["audit", "list", "--json"], &config, &mock);
    let rows: serde_json::Value = serde_json::from_str(out.trim()).expect("audit json");
    let arr = rows.as_array().expect("audit array");
    assert!(!arr.is_empty(), "expected audit rows: {out}");
    let tool_call = arr
        .iter()
        .find(|r| r["event_type"].as_str() == Some("tool.call"))
        .expect("tool.call audit row");
    assert_eq!(tool_call["tool_name"].as_str(), Some("list_directory"));
    assert_eq!(tool_call["session_id"].as_str(), Some(sid.as_str()));

    let pruned = run_ok(
        &["audit", "prune", "--older-than-days", "0"],
        &config,
        &mock,
    );
    assert!(pruned.contains("pruned"), "prune output:\n{pruned}");
    let out = run_ok(&["audit", "list", "--json"], &config, &mock);
    let rows: serde_json::Value = serde_json::from_str(out.trim()).expect("audit json");
    assert!(
        rows.as_array().is_some_and(|a| a.is_empty()),
        "prune should remove rows: {out}"
    );
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn delegate_task_runs_child_session() {
    let (data_dir, config) = init_data_dir("subagent-e2e");
    let mock = [("ERZA_PROVIDER_NAME", "mock")];
    let sid = run_ok(&["session", "create", "--title", "parent"], &config, &mock)
        .trim()
        .to_string();

    let out = run_ok(
        &[
            "run",
            "--no-stream",
            "--session",
            &sid,
            "--prompt",
            "DELEGATE_DEMO please delegate",
        ],
        &config,
        &mock,
    );
    assert!(
        out.contains("tool result: subagent completed (session "),
        "run output:\n{out}"
    );

    let tools = run_ok(&["tools", "list"], &config, &mock);
    assert!(tools.contains("delegate_task"), "tools output:\n{tools}");

    let list = run_ok(&["session", "list"], &config, &mock);
    let child_line = list
        .lines()
        .find(|l| l.contains("subagent: echo child task"))
        .unwrap_or_else(|| panic!("child session missing from list:\n{list}"));
    let child_id = child_line
        .split_whitespace()
        .next()
        .expect("session id")
        .to_string();
    let child_shown = run_ok(&["session", "show", &child_id], &config, &mock);
    assert!(
        child_shown.contains("echo child task"),
        "child transcript:\n{child_shown}"
    );
    assert!(
        child_shown.contains("echo: echo child task"),
        "child transcript:\n{child_shown}"
    );
    assert!(
        !child_shown.contains("DELEGATE_DEMO"),
        "child must not see parent prompt:\n{child_shown}"
    );

    let parent_shown = run_ok(&["session", "show", &sid], &config, &mock);
    assert!(
        parent_shown.contains("subagent completed (session "),
        "parent transcript:\n{parent_shown}"
    );
    assert!(
        parent_shown.contains("echo: echo child task"),
        "parent transcript should contain child summary:\n{parent_shown}"
    );

    let audit = run_ok(
        &[
            "audit",
            "list",
            "--event-type",
            "subagent.complete",
            "--json",
        ],
        &config,
        &mock,
    );
    let rows: serde_json::Value = serde_json::from_str(audit.trim()).expect("audit json");
    let row = rows
        .as_array()
        .and_then(|a| a.first())
        .unwrap_or_else(|| panic!("missing subagent.complete audit row:\n{audit}"));
    assert_eq!(row["session_id"].as_str(), Some(child_id.as_str()));
    assert_eq!(
        row["detail"]["child_session_id"].as_str(),
        Some(child_id.as_str())
    );
    assert_eq!(row["detail"]["error"], serde_json::json!(false));
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn storage_migrate_unreachable_postgres_fails_without_panic() {
    let (data_dir, config) = init_data_dir("migrate-unreachable");
    let out = erza()
        .arg("--config")
        .arg(&config)
        .args(["storage", "migrate"])
        .env(
            "POSTGRES_URL",
            "postgres://erza:supersecret@127.0.0.1:1/erza",
        )
        .output()
        .expect("run erza");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "expected failure:\nstderr:\n{stderr}"
    );
    assert!(!stderr.contains("panicked"), "stderr:\n{stderr}");
    assert!(
        !stderr.contains("Cannot start a runtime from within a runtime"),
        "stderr:\n{stderr}"
    );
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn storage_migrate_unreachable_postgres_names_env_without_leaking_secret() {
    let (data_dir, config) = init_data_dir("migrate-error-context");
    let out = erza()
        .arg("--config")
        .arg(&config)
        .args(["storage", "migrate"])
        .env(
            "POSTGRES_URL",
            "postgres://erza:supersecret@127.0.0.1:1/erza",
        )
        .output()
        .expect("run erza");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "expected failure:\nstderr:\n{stderr}"
    );
    assert!(stderr.contains("POSTGRES_URL"), "stderr:\n{stderr}");
    assert!(!stderr.contains("supersecret"), "leaked secret:\n{stderr}");
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[cfg(unix)]
fn spawn_stalled_openai_server() -> (
    u16,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<()>,
) {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let provider_port = listener.local_addr().unwrap().port();
    let (seen_tx, seen_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider request");
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf);
        seen_tx.send(()).ok();
        let _ = stop_rx.recv_timeout(Duration::from_secs(10));
        let _ = stream.write_all(
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    });
    (provider_port, seen_rx, stop_tx, server)
}

#[cfg(unix)]
#[test]
fn run_is_cancelled_by_sigint_without_dangling_tasks() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let (data_dir, config) = init_data_dir("cancel-run");
    let (provider_port, seen_rx, stop_tx, server) = spawn_stalled_openai_server();
    let mut child = erza()
        .arg("--config")
        .arg(&config)
        .args(["run", "--no-stream", "--prompt", "cancel me"])
        .env("ERZA_PROVIDER_NAME", "openai-compatible")
        .env(
            "ERZA_BASE_URL",
            format!("http://127.0.0.1:{provider_port}/v1"),
        )
        .env("ERZA_MODEL", "slow-model")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn erza run");

    seen_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("erza run should reach the slow provider");
    let pid = child.id();
    let status = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .expect("send SIGINT");
    assert!(status.success(), "kill -INT failed");

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(
                status.success(),
                "run should exit cleanly after cancellation: {status:?}"
            );
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stop_tx.send(());
            panic!("erza run did not cancel within 5s of SIGINT");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("[cancelled]"), "stderr:\n{stderr}");
    let _ = stop_tx.send(());
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[cfg(unix)]
#[test]
fn chat_cancels_active_turn_and_stays_usable() {
    use std::io::Write as _;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let (data_dir, config) = init_data_dir("chat-cancel-turn");
    let (provider_port, seen_rx, stop_tx, server) = spawn_stalled_openai_server();
    let stdout_path = data_dir.join("chat.stdout.log");
    let stderr_path = data_dir.join("chat.stderr.log");
    let stdout_file = std::fs::File::create(&stdout_path).unwrap();
    let stderr_file = std::fs::File::create(&stderr_path).unwrap();
    let mut child = erza()
        .arg("--config")
        .arg(&config)
        .args(["chat", "--no-stream"])
        .env("ERZA_PROVIDER_NAME", "openai-compatible")
        .env(
            "ERZA_BASE_URL",
            format!("http://127.0.0.1:{provider_port}/v1"),
        )
        .env("ERZA_MODEL", "slow-model")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn erza chat");

    // Wait for the first prompt, then submit a turn that stalls at the provider.
    let started = Instant::now();
    loop {
        let out = std::fs::read_to_string(&stdout_path).unwrap_or_default();
        if out.contains("> ") {
            break;
        }
        if started.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("erza chat never reached the prompt; stdout:\n{out}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"cancel this turn\n")
        .unwrap();
    child.stdin.as_mut().unwrap().flush().unwrap();
    seen_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("chat turn should reach the slow provider");

    let pid = child.id();
    let status = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .expect("send SIGINT");
    assert!(status.success(), "kill -INT failed");

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let err = std::fs::read_to_string(&stderr_path).unwrap_or_default();
        let out = std::fs::read_to_string(&stdout_path).unwrap_or_default();
        if err.contains("[cancelled]") && out.matches("> ").count() >= 2 {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stop_tx.send(());
            panic!("chat did not cancel and re-prompt; stdout:\n{out}\nstderr:\n{err}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    // The loop must still be usable after the cancelled turn.
    child.stdin.as_mut().unwrap().write_all(b"/exit\n").unwrap();
    child.stdin.as_mut().unwrap().flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let exit = loop {
        match child.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            None => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stop_tx.send(());
                panic!("erza chat did not exit after /exit");
            }
        }
    };
    assert!(
        exit.success(),
        "chat should exit cleanly after /exit: {exit:?}"
    );
    let _ = stop_tx.send(());
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[cfg(unix)]
#[test]
fn chat_exits_cleanly_on_sigint_when_idle() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let (data_dir, config) = init_data_dir("chat-idle");
    let stdout_path = data_dir.join("chat.stdout.log");
    let stdout_file = std::fs::File::create(&stdout_path).unwrap();
    let mut child = erza()
        .arg("--config")
        .arg(&config)
        .args(["chat"])
        .env("ERZA_PROVIDER_NAME", "mock")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn erza chat");

    // Wait until the chat loop has printed its prompt (handlers installed).
    let started = Instant::now();
    loop {
        let out = std::fs::read_to_string(&stdout_path).unwrap_or_default();
        if out.contains("> ") {
            break;
        }
        if started.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("erza chat never reached the prompt; output:\n{out}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let pid = child.id();
    let status = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .expect("send SIGINT");
    assert!(status.success(), "kill -INT failed");

    let deadline = Instant::now() + Duration::from_secs(5);
    let exit = loop {
        match child.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("erza chat did not exit within 5s of idle SIGINT");
            }
        }
    };
    assert!(
        exit.success(),
        "chat should exit cleanly on idle SIGINT: {exit:?}"
    );
    let out = std::fs::read_to_string(&stdout_path).unwrap_or_default();
    assert!(out.contains("[chat] exiting"), "stdout:\n{out}");
    let _ = std::fs::remove_dir_all(&data_dir);
}
