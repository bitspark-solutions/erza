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
