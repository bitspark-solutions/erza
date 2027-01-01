//! P12.3 deferred-minor CLI failure tests: bad/missing `POSTGRES_URL` fails
//! fast (init/doctor/daemon/storage migrate) and never leaks its value.

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;

const FAKE_SECRET: &str = "super-secret-pw-do-not-print";
const BAD_PG_URL: &str = "postgres://erza:super-secret-pw-do-not-print@127.0.0.1:1/erza";

fn erza() -> Command {
    Command::new(env!("CARGO_BIN_EXE_erza"))
}

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "erza-storage-cli-{name}-{}-{nanos}",
        std::process::id()
    ))
}

fn init_sqlite_profile(data_dir: &PathBuf) -> PathBuf {
    let out = erza()
        .args(["init", "--data-dir"])
        .arg(data_dir)
        .env_remove("POSTGRES_URL")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    data_dir.join("config.toml")
}

fn assert_names_variable_without_secret(out: &std::process::Output, context: &str) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let combined = format!("{stdout}\n{stderr}");
    assert!(combined.contains("POSTGRES_URL"), "{context}: {combined}");
    assert!(
        !combined.contains(FAKE_SECRET),
        "{context} leaked secret: {combined}"
    );
}

#[test]
fn storage_migrate_fails_clearly_when_postgres_url_unset() {
    let dir = temp_dir("migrate-unset");
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite = dir.join("erza.db");
    let out = erza()
        .args(["storage", "migrate", "--sqlite"])
        .arg(&sqlite)
        .env_remove("POSTGRES_URL")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("POSTGRES_URL is not set"),
        "stderr: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_fails_fast_on_bad_postgres_url_without_leaking_secret() {
    let dir = temp_dir("init-bad");
    let out = erza()
        .args(["init", "--data-dir"])
        .arg(&dir)
        .env("POSTGRES_URL", BAD_PG_URL)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_names_variable_without_secret(&out, "init");
    assert!(
        !dir.join("erza.db").exists(),
        "init must not fall back to SQLite when POSTGRES_URL is set"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn doctor_fails_database_check_on_bad_postgres_url_without_leaking_secret() {
    let dir = temp_dir("doctor-bad");
    let config = init_sqlite_profile(&dir);
    let out = erza()
        .arg("--config")
        .arg(&config)
        .arg("doctor")
        .env("POSTGRES_URL", BAD_PG_URL)
        .env("ERZA_PROVIDER_NAME", "mock")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("[FAIL] database"),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_names_variable_without_secret(&out, "doctor");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn daemon_fails_fast_on_bad_postgres_url_without_leaking_secret() {
    let dir = temp_dir("daemon-bad");
    let config = init_sqlite_profile(&dir);
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let out = erza()
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &port.to_string()])
        .env("POSTGRES_URL", BAD_PG_URL)
        .env("ERZA_PROVIDER_NAME", "mock")
        .env("ERZA_DAEMON_TOKEN", "test-token")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_names_variable_without_secret(&out, "daemon");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_prints_sqlite_backend_and_path_without_postgres_url() {
    let dir = temp_dir("init-sqlite");
    let out = erza()
        .args(["init", "--data-dir"])
        .arg(&dir)
        .env_remove("POSTGRES_URL")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("database : sqlite ("), "stdout: {stdout}");
    assert!(
        stdout.contains(&dir.join("erza.db").display().to_string()),
        "stdout: {stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
