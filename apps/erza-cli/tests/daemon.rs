//! Phase 9 daemon e2e: spawn `erza daemon` (mock provider), raw HTTP checks:
//! /health open, /run rejects missing token (401), accepts valid token, and
//! the run persists (session visible via /sessions).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn http(port: u16, request: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut s) => {
                s.set_read_timeout(Some(Duration::from_secs(5))).ok();
                s.write_all(request.as_bytes()).unwrap();
                let mut buf = String::new();
                let _ = s.read_to_string(&mut buf);
                return buf;
            }
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => panic!("connect failed: {e}"),
        }
    }
}

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn daemon_health_auth_and_run() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let data_dir: PathBuf =
        std::env::temp_dir().join(format!("erza-daemon-e2e-{}-{nanos}", std::process::id()));
    let config = data_dir.join("config.toml");

    let init = Command::new(env!("CARGO_BIN_EXE_erza"))
        .args(["init", "--data-dir"])
        .arg(&data_dir)
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "init: {}",
        String::from_utf8_lossy(&init.stderr)
    );

    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_erza"))
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &port.to_string()])
        .env("ERZA_PROVIDER_NAME", "mock")
        .env("ERZA_DAEMON_TOKEN", "test-token-123")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _guard = Guard(child);

    // /health is public and reports ok.
    let resp = http(
        port,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(resp.contains("200"), "health resp:\n{resp}");
    assert!(
        resp.contains("\"status\":\"ok\"") || resp.contains("\"status\": \"ok\""),
        "health resp:\n{resp}"
    );
    assert!(resp.contains("\"limits\""), "health resp:\n{resp}");
    assert!(
        resp.contains("\"max_body_bytes\":1048576"),
        "health resp:\n{resp}"
    );
    assert!(
        resp.contains("\"max_prompt_chars\":20000"),
        "health resp:\n{resp}"
    );
    assert!(
        resp.contains("\"max_concurrent_runs\":4"),
        "health resp:\n{resp}"
    );

    // /run without token -> 401.
    let body = r#"{"prompt":"hello daemon"}"#;
    let req = format!(
        "POST /run HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let resp = http(port, &req);
    assert!(resp.contains("401"), "unauth resp:\n{resp}");

    // /run with token -> 200 echo (mock provider).
    let req = format!(
        "POST /run HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nx-erza-token: test-token-123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let resp = http(port, &req);
    assert!(resp.contains("200"), "run resp:\n{resp}");
    assert!(resp.contains("echo: hello daemon"), "run resp:\n{resp}");

    // /sessions with token lists the created session.
    let resp = http(
        port,
        "GET /sessions HTTP/1.1\r\nHost: 127.0.0.1\r\nx-erza-token: test-token-123\r\nConnection: close\r\n\r\n",
    );
    assert!(resp.contains("hello daemon"), "sessions resp:\n{resp}");
    let id = {
        let body = resp.split("\r\n\r\n").nth(1).unwrap_or("");
        let sessions: serde_json::Value = serde_json::from_str(body).unwrap();
        sessions["sessions"][0]["id"].as_str().unwrap().to_string()
    };

    // /sessions/{id}/messages without token -> 401.
    let resp = http(
        port,
        &format!(
            "GET /sessions/{id}/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        ),
    );
    assert!(resp.contains("401"), "messages unauth resp:\n{resp}");

    // /sessions/{id}/messages with token -> 200, messages in order: user then assistant.
    let resp = http(
        port,
        &format!(
            "GET /sessions/{id}/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nx-erza-token: test-token-123\r\nConnection: close\r\n\r\n",
        ),
    );
    assert!(resp.contains("200"), "messages resp:\n{resp}");
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("");
    let msgs: serde_json::Value = serde_json::from_str(body).unwrap();
    let arr = msgs["messages"].as_array().unwrap();
    assert!(
        arr.len() >= 2,
        "expected user + assistant messages:\n{body}"
    );
    assert!(
        arr.iter().any(|m| m["role"].as_str() == Some("user")),
        "missing user message"
    );
    assert!(
        arr.iter().any(|m| m["role"].as_str() == Some("assistant")),
        "missing assistant message"
    );
    let mut ordered = false;
    let mut seen_user = false;
    for m in arr {
        match m["role"].as_str() {
            Some("user") => seen_user = true,
            Some("assistant") if seen_user => ordered = true,
            _ => {}
        }
    }
    assert!(ordered, "messages not in user->assistant order:\n{body}");

    // /sessions/{id}/messages for unknown session -> 404.
    let resp = http(
        port,
        "GET /sessions/unknown-session-id/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nx-erza-token: test-token-123\r\nConnection: close\r\n\r\n",
    );
    assert!(resp.contains("404"), "unknown session resp:\n{resp}");

    // Phase 9 hardening: prompt over daemon_max_prompt_chars (20_000) -> 413.
    let big_prompt = "a".repeat(20_001);
    let body = format!(r#"{{"prompt":"{big_prompt}"}}"#);
    let req = format!(
        "POST /run HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nx-erza-token: test-token-123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let resp = http(port, &req);
    assert!(
        resp.contains("413"),
        "oversized prompt resp:\n{}",
        &resp[..resp.len().min(200)]
    );

    // Phase 9 hardening: body over daemon_max_body_bytes (1 MiB) -> 413.
    let huge_prompt = "b".repeat(1_100_000);
    let body = format!(r#"{{"prompt":"{huge_prompt}"}}"#);
    let req = format!(
        "POST /run HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nx-erza-token: test-token-123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let resp = http(port, &req);
    assert!(
        resp.contains("413"),
        "oversized body resp:\n{}",
        &resp[..resp.len().min(200)]
    );

    let _ = std::fs::remove_dir_all(&data_dir);
}

fn init_profile(tag: &str) -> (PathBuf, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let data_dir: PathBuf =
        std::env::temp_dir().join(format!("erza-daemon-{tag}-{}-{nanos}", std::process::id()));
    let init = Command::new(env!("CARGO_BIN_EXE_erza"))
        .args(["init", "--data-dir"])
        .arg(&data_dir)
        .env_remove("POSTGRES_URL")
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "init: {}",
        String::from_utf8_lossy(&init.stderr)
    );
    let config = data_dir.join("config.toml");
    (data_dir, config)
}

fn health_request() -> &'static str {
    "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
}

fn run_request(prompt: &str, token: &str) -> String {
    let body = format!(r#"{{"prompt":"{prompt}"}}"#);
    format!(
        "POST /run HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nx-erza-token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

fn wait_for_pending_approval(port: u16, token: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, json) = api(port, "GET", "/approvals", Some(token), None);
        if status == 200 {
            if let Some(id) = json["approvals"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|a| a["id"].as_str())
            {
                return id.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "approval did not appear: status={status} json={json}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn daemon_prompt_approval_queue_deny_then_approve() {
    let (data_dir, config) = init_profile("approval-queue");
    let toml = std::fs::read_to_string(&config).unwrap();
    assert!(
        toml.contains("approval_mode = \"deny\""),
        "unexpected config:\n{toml}"
    );
    let toml = toml
        .replace("approval_mode = \"deny\"", "approval_mode = \"prompt\"")
        .replace(
            "daemon_approval_timeout_secs = 60",
            "daemon_approval_timeout_secs = 10",
        );
    std::fs::write(&config, toml).unwrap();

    let port = free_port();
    let daemon = spawn_daemon(&config, port, &[("ERZA_PROVIDER_NAME", "mock")]);
    wait_health(port);

    // Approval routes require the daemon token.
    let (status, _) = api(port, "GET", "/approvals", None, None);
    assert_eq!(status, 401, "unauth /approvals must return 401");
    let (status, _) = api(
        port,
        "POST",
        "/approvals/unknown",
        None,
        Some(&serde_json::json!({"approved": true})),
    );
    assert_eq!(status, 401, "unauth approval resolve must return 401");
    // Auth must run before body extraction: missing/malformed body still 401.
    let (status, _) = api(port, "POST", "/approvals/unknown", None, None);
    assert_eq!(
        status, 401,
        "unauth malformed approval resolve must return 401, not 4xx body error"
    );
    let (status, _) = api(port, "POST", "/run", None, None);
    assert_eq!(
        status, 401,
        "unauth malformed /run must return 401, not 4xx body error"
    );

    // First run: operator denies -> tool denied, file not created.
    let req = run_request("WRITE_DEMO approve me", "test-token-123");
    let first_run = std::thread::spawn(move || http(port, &req));
    let id = wait_for_pending_approval(port, "test-token-123");
    let (status, resolved) = api(
        port,
        "POST",
        &format!("/approvals/{id}"),
        Some("test-token-123"),
        Some(&serde_json::json!({"approved": false})),
    );
    assert_eq!(status, 200, "resolve deny: {resolved}");
    assert_eq!(resolved["approved"], serde_json::json!(false));
    let resp = first_run.join().unwrap();
    assert!(resp.contains("200"), "denied run resp:\n{resp}");
    assert!(resp.contains("tool result:"), "denied run resp:\n{resp}");
    let workspace = data_dir.join("workspace");
    assert!(
        !workspace.join("scenario-output.txt").exists(),
        "denied write_file must not create the file"
    );

    // Unknown approval id -> 404.
    let (status, _) = api(
        port,
        "POST",
        "/approvals/not-a-real-id",
        Some("test-token-123"),
        Some(&serde_json::json!({"approved": true})),
    );
    assert_eq!(status, 404, "unknown approval id must 404");

    // Second run: operator approves -> file is written.
    let req = run_request("WRITE_DEMO approve me", "test-token-123");
    let second_run = std::thread::spawn(move || http(port, &req));
    let id = wait_for_pending_approval(port, "test-token-123");
    let (status, resolved) = api(
        port,
        "POST",
        &format!("/approvals/{id}"),
        Some("test-token-123"),
        Some(&serde_json::json!({"approved": true})),
    );
    assert_eq!(status, 200, "resolve approve: {resolved}");
    assert_eq!(resolved["approved"], serde_json::json!(true));
    let resp = second_run.join().unwrap();
    assert!(resp.contains("200"), "approved run resp:\n{resp}");
    let written = std::fs::read_to_string(workspace.join("scenario-output.txt"))
        .expect("approved write_file should create the file");
    assert_eq!(written, "written by scenario\n");

    drop(daemon);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn daemon_access_log_writes_structured_request_line() {
    let (data_dir, config) = init_profile("access-log");
    let port = free_port();
    let stderr_path = data_dir.join("daemon.stderr.log");
    let stderr_file = std::fs::File::create(&stderr_path).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_erza"))
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &port.to_string()])
        .env("ERZA_PROVIDER_NAME", "mock")
        .env("ERZA_LOG", "info")
        .env("ERZA_DAEMON_TOKEN", "log-token")
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .unwrap();
    let guard = Guard(child);

    let resp = http(port, health_request());
    assert!(resp.contains("200"), "health resp:\n{resp}");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut log = String::new();
    while Instant::now() < deadline {
        log = std::fs::read_to_string(&stderr_path).unwrap_or_default();
        if log.contains("daemon request") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        log.contains("daemon request"),
        "expected structured access log in stderr:\n{log}"
    );
    assert!(log.contains("method=GET"), "stderr log:\n{log}");
    assert!(log.contains("path=/health"), "stderr log:\n{log}");
    assert!(log.contains("status=200"), "stderr log:\n{log}");
    drop(guard);
    let _ = std::fs::remove_dir_all(&data_dir);
}

fn drain_http_request(stream: &mut TcpStream) {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if let Some(rel) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers_end = rel + 4;
                    let headers = String::from_utf8_lossy(&data[..headers_end]).to_lowercase();
                    let content_len = headers
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    while data.len() < headers_end + content_len {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => data.extend_from_slice(&buf[..n]),
                        }
                    }
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

fn spawn_slow_openai_server(
    delay: Duration,
) -> (
    u16,
    std::sync::mpsc::Receiver<()>,
    std::thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider request");
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        drain_http_request(&mut stream);
        tx.send(()).ok();
        std::thread::sleep(delay);
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"slow ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    });
    (port, rx, handle)
}

#[test]
fn daemon_throttles_concurrent_runs_with_429() {
    let (data_dir, config) = init_profile("throttle");
    let toml = std::fs::read_to_string(&config).unwrap();
    let toml = toml.replace(
        "daemon_max_concurrent_runs = 4",
        "daemon_max_concurrent_runs = 1",
    );
    assert!(
        toml.contains("daemon_max_concurrent_runs = 1"),
        "unexpected config:\n{toml}"
    );
    std::fs::write(&config, toml).unwrap();

    let (provider_port, request_seen, server) =
        spawn_slow_openai_server(Duration::from_millis(800));
    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_erza"))
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &port.to_string()])
        .env("ERZA_PROVIDER_NAME", "openai-compatible")
        .env(
            "ERZA_BASE_URL",
            format!("http://127.0.0.1:{provider_port}/v1"),
        )
        .env("ERZA_MODEL", "slow-model")
        .env("ERZA_DAEMON_TOKEN", "throttle-token")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let guard = Guard(child);

    let resp = http(port, health_request());
    assert!(resp.contains("200"), "health resp:\n{resp}");

    let req = run_request("slow run", "throttle-token");
    let first = std::thread::spawn(move || http(port, &req));
    request_seen
        .recv_timeout(Duration::from_secs(10))
        .expect("first run should reach the slow provider");

    let second = http(port, &run_request("second run", "throttle-token"));
    assert!(second.contains("429"), "expected 429, got:\n{second}");
    assert!(
        second.contains("too many concurrent runs"),
        "429 body:\n{second}"
    );

    let first_resp = first.join().unwrap();
    assert!(first_resp.contains("200"), "first resp:\n{first_resp}");
    assert!(first_resp.contains("slow ok"), "first resp:\n{first_resp}");
    let _ = server.join();
    drop(guard);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[cfg(unix)]
fn spawn_stalled_openai_server() -> (
    u16,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen_tx, seen_rx) = std::sync::mpsc::channel();
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider request");
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        drain_http_request(&mut stream);
        seen_tx.send(()).ok();
        let _ = stop_rx.recv_timeout(Duration::from_secs(10));
        let _ = stream.write_all(
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    });
    (port, seen_rx, stop_tx, handle)
}

#[cfg(unix)]
#[test]
fn daemon_graceful_shutdown_cancels_active_run() {
    let (data_dir, config) = init_profile("graceful-active");
    let (provider_port, request_seen, stop_provider, provider) = spawn_stalled_openai_server();
    let port = free_port();
    let stderr_path = data_dir.join("daemon.stderr.log");
    let stderr_file = std::fs::File::create(&stderr_path).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_erza"))
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &port.to_string()])
        .env("ERZA_PROVIDER_NAME", "openai-compatible")
        .env(
            "ERZA_BASE_URL",
            format!("http://127.0.0.1:{provider_port}/v1"),
        )
        .env("ERZA_MODEL", "slow-model")
        .env("ERZA_DAEMON_TOKEN", "cancel-token")
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .unwrap();
    let mut guard = Guard(child);

    let resp = http(port, health_request());
    assert!(resp.contains("200"), "health resp:\n{resp}");

    let req = run_request("slow run", "cancel-token");
    let first = std::thread::spawn(move || http(port, &req));
    request_seen
        .recv_timeout(Duration::from_secs(10))
        .expect("active run should reach the stalled provider");

    let pid = guard.0.id();
    let status = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .expect("send SIGTERM");
    assert!(status.success(), "kill -TERM failed");

    let deadline = Instant::now() + Duration::from_secs(5);
    let exit = loop {
        match guard.0.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            None => {
                let _ = guard.0.kill();
                let _ = guard.0.wait();
                let _ = stop_provider.send(());
                panic!("daemon with active /run did not exit within 5s of SIGTERM");
            }
        }
    };
    assert!(
        exit.success(),
        "graceful shutdown with active /run should exit successfully: {exit:?}"
    );
    let first_resp = first.join().unwrap();
    assert!(
        first_resp.is_empty() || first_resp.contains("503") || first_resp.contains("run cancelled"),
        "cancelled /run response:\n{first_resp}"
    );
    let _ = stop_provider.send(());
    let _ = provider.join();
    drop(guard);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[cfg(unix)]
#[test]
fn daemon_graceful_shutdown_on_sigterm() {
    let (data_dir, config) = init_profile("graceful");
    let port = free_port();
    let stdout_path = data_dir.join("daemon.stdout.log");
    let stderr_path = data_dir.join("daemon.stderr.log");
    let stdout_file = std::fs::File::create(&stdout_path).unwrap();
    let stderr_file = std::fs::File::create(&stderr_path).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_erza"))
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &port.to_string()])
        .env("ERZA_PROVIDER_NAME", "mock")
        .env("ERZA_DAEMON_TOKEN", "graceful-token")
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .unwrap();
    let mut guard = Guard(child);

    let resp = http(port, health_request());
    assert!(resp.contains("200"), "health resp:\n{resp}");

    let pid = guard.0.id();
    let status = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .expect("send SIGTERM");
    assert!(status.success(), "kill -TERM failed");

    let deadline = Instant::now() + Duration::from_secs(5);
    let exit = loop {
        match guard.0.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            None => {
                let _ = guard.0.kill();
                let _ = guard.0.wait();
                panic!("daemon did not exit within 5s of SIGTERM");
            }
        }
    };
    assert!(
        exit.success(),
        "graceful shutdown should exit successfully, got {exit:?}"
    );
    let stdout = std::fs::read_to_string(&stdout_path).unwrap_or_default();
    assert!(stdout.contains("graceful shutdown"), "stdout:\n{stdout}");
    drop(guard);
    let _ = std::fs::remove_dir_all(&data_dir);
}

fn create_session(config: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_erza"))
        .arg("--config")
        .arg(config)
        .args(["session", "create", "--title", "idem"])
        .env("ERZA_PROVIDER_NAME", "mock")
        .env_remove("POSTGRES_URL")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "session create: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn spawn_daemon(config: &Path, port: u16, extra_env: &[(&str, &str)]) -> Guard {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_erza"));
    cmd.arg("--config")
        .arg(config)
        .args(["daemon", "--port", &port.to_string()])
        .env("ERZA_DAEMON_TOKEN", "test-token-123")
        .env_remove("POSTGRES_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    Guard(cmd.spawn().unwrap())
}

fn api(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&serde_json::Value>,
) -> (u16, serde_json::Value) {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n");
    if let Some(t) = token {
        req.push_str(&format!("x-erza-token: {t}\r\n"));
    }
    if !body.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
    }
    req.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    ));
    let resp = http(port, &req);
    let status = resp
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body_text = resp.split("\r\n\r\n").nth(1).unwrap_or("");
    let json = serde_json::from_str(body_text).unwrap_or(serde_json::Value::Null);
    (status, json)
}

fn wait_health(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn message_count(port: u16, sid: &str) -> usize {
    let (status, json) = api(
        port,
        "GET",
        &format!("/sessions/{sid}/messages"),
        Some("test-token-123"),
        None,
    );
    assert_eq!(status, 200, "messages resp: {json}");
    json["messages"].as_array().map(|a| a.len()).unwrap_or(0)
}

#[test]
fn daemon_run_turn_seq_idempotency_replay_validation_and_restart() {
    let (data_dir, config) = init_profile("idem");
    let sid = create_session(&config);
    let port = free_port();
    let daemon = spawn_daemon(&config, port, &[("ERZA_PROVIDER_NAME", "mock")]);
    wait_health(port);

    // First turn_seq=1 executes the turn and stores the response.
    let first_body = serde_json::json!({
        "session_id": sid,
        "prompt": "turn one",
        "turn_seq": 1,
    });
    let (status, first) = api(
        port,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&first_body),
    );
    assert_eq!(status, 200, "first run: {first}");
    assert_eq!(first["session_id"].as_str(), Some(sid.as_str()));
    assert_eq!(first["final_text"].as_str(), Some("echo: turn one"));
    assert!(first.get("turns_used").is_some());
    assert!(first.get("tool_calls_made").is_some());
    assert!(first["usage"].is_object());
    assert_eq!(message_count(port, &sid), 2, "user + assistant");

    // Replay same (session_id, turn_seq): identical JSON, no new messages.
    let (status, replay) = api(
        port,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&first_body),
    );
    assert_eq!(status, 200, "replay run: {replay}");
    assert_eq!(replay, first);
    assert_eq!(message_count(port, &sid), 2, "replay must not append");

    // A differing prompt on replay still returns the original result.
    let differing = serde_json::json!({
        "session_id": sid,
        "prompt": "different prompt on replay",
        "turn_seq": 1,
    });
    let (status, replay2) = api(
        port,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&differing),
    );
    assert_eq!(status, 200, "differing replay: {replay2}");
    assert_eq!(replay2, first);
    assert_eq!(message_count(port, &sid), 2);

    // A new turn_seq appends a new turn.
    let second_body = serde_json::json!({
        "session_id": sid,
        "prompt": "turn two",
        "turn_seq": 2,
    });
    let (status, second) = api(
        port,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&second_body),
    );
    assert_eq!(status, 200, "second run: {second}");
    assert_eq!(second["final_text"].as_str(), Some("echo: turn two"));
    assert_eq!(message_count(port, &sid), 4);

    // Validation: turn_seq requires session_id and must be > 0.
    let (status, err) = api(
        port,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&serde_json::json!({"prompt": "no session", "turn_seq": 1})),
    );
    assert_eq!(status, 400, "missing session_id: {err}");
    let (status, err) = api(
        port,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&serde_json::json!({"session_id": sid, "prompt": "zero", "turn_seq": 0})),
    );
    assert_eq!(status, 400, "zero turn_seq: {err}");
    let (status, err) = api(
        port,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&serde_json::json!({"session_id": sid, "prompt": "neg", "turn_seq": -2})),
    );
    assert_eq!(status, 400, "negative turn_seq: {err}");
    assert_eq!(message_count(port, &sid), 4);

    // Omitted turn_seq behavior unchanged: appends a turn as before.
    let legacy = serde_json::json!({"session_id": sid, "prompt": "legacy turn"});
    let (status, legacy_resp) = api(port, "POST", "/run", Some("test-token-123"), Some(&legacy));
    assert_eq!(status, 200, "legacy run: {legacy_resp}");
    assert_eq!(
        legacy_resp["final_text"].as_str(),
        Some("echo: legacy turn")
    );
    assert_eq!(message_count(port, &sid), 6);

    // Results persist across daemon restart.
    drop(daemon);
    let port2 = free_port();
    let daemon2 = spawn_daemon(&config, port2, &[("ERZA_PROVIDER_NAME", "mock")]);
    wait_health(port2);
    let (status, replay_after_restart) = api(
        port2,
        "POST",
        "/run",
        Some("test-token-123"),
        Some(&first_body),
    );
    assert_eq!(status, 200, "restart replay: {replay_after_restart}");
    assert_eq!(replay_after_restart, first);
    assert_eq!(message_count(port2, &sid), 6);
    drop(daemon2);
    let _ = std::fs::remove_dir_all(&data_dir);
}

fn start_fail_then_success_provider() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for i in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut buf = [0u8; 4096];
            let mut data = Vec::new();
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        data.extend_from_slice(&buf[..n]);
                        if let Some(rel) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                            let headers_end = rel + 4;
                            let headers =
                                String::from_utf8_lossy(&data[..headers_end]).to_lowercase();
                            let content_len = headers
                                .lines()
                                .find_map(|l| {
                                    l.strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            while data.len() < headers_end + content_len {
                                match stream.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => data.extend_from_slice(&buf[..n]),
                                }
                            }
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let response = if i == 0 {
                let body = r#"{"error":"boom"}"#;
                format!(
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
            } else {
                let body = r#"{"choices":[{"message":{"content":"recovered"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
            };
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    port
}

#[test]
fn daemon_run_turn_seq_failed_turn_is_not_cached_and_retry_succeeds() {
    let (data_dir, config) = init_profile("idem-fail");
    // Use non-streaming openai-compatible responses from the local mock server.
    let text = std::fs::read_to_string(&config).unwrap();
    let edited = text.replacen("streaming = true", "streaming = false", 1);
    assert!(edited != text, "expected streaming = true in config.toml");
    std::fs::write(&config, edited).unwrap();
    let sid = create_session(&config);

    let provider_port = start_fail_then_success_provider();
    let base_url = format!("http://127.0.0.1:{provider_port}");
    let port = free_port();
    let daemon = spawn_daemon(
        &config,
        port,
        &[
            ("ERZA_PROVIDER_NAME", "openai-compatible"),
            ("ERZA_BASE_URL", &base_url),
            ("ERZA_API_KEY", "test-key"),
        ],
    );
    wait_health(port);

    let body = serde_json::json!({
        "session_id": sid,
        "prompt": "retry me",
        "turn_seq": 1,
    });
    // First attempt fails (provider 500) and must release the pending claim:
    // the user message from the failed attempt remains, but no result cached.
    let (status, failed) = api(port, "POST", "/run", Some("test-token-123"), Some(&body));
    assert_eq!(status, 500, "failed attempt: {failed}");
    assert_eq!(message_count(port, &sid), 1);

    // Retry with the same turn_seq executes again and succeeds.
    let (status, ok) = api(port, "POST", "/run", Some("test-token-123"), Some(&body));
    assert_eq!(status, 200, "retry: {ok}");
    assert_eq!(ok["final_text"].as_str(), Some("recovered"));
    assert_eq!(message_count(port, &sid), 3);

    // Now the successful result is cached: replay does not call provider again.
    let (status, replay) = api(port, "POST", "/run", Some("test-token-123"), Some(&body));
    assert_eq!(status, 200, "cached replay: {replay}");
    assert_eq!(replay, ok);
    assert_eq!(message_count(port, &sid), 3);

    drop(daemon);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn daemon_run_turn_seq_concurrent_duplicate_returns_409_without_reexecuting() {
    let (data_dir, config) = init_profile("idem-409");
    let text = std::fs::read_to_string(&config).unwrap();
    let edited = text.replacen("streaming = true", "streaming = false", 1);
    assert!(edited != text, "expected streaming = true in config.toml");
    std::fs::write(&config, edited).unwrap();
    let sid = create_session(&config);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let provider_port = listener.local_addr().unwrap().port();
    let (received_tx, received_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut buf = [0u8; 4096];
        let mut data = Vec::new();
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    data.extend_from_slice(&buf[..n]);
                    if let Some(rel) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers_end = rel + 4;
                        let headers = String::from_utf8_lossy(&data[..headers_end]).to_lowercase();
                        let content_len = headers
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        while data.len() < headers_end + content_len {
                            match stream.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => data.extend_from_slice(&buf[..n]),
                            }
                        }
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = received_tx.send(());
        let _ = release_rx.recv();
        let body = r#"{"choices":[{"message":{"content":"concurrent"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });

    let base_url = format!("http://127.0.0.1:{provider_port}");
    let port = free_port();
    let daemon = spawn_daemon(
        &config,
        port,
        &[
            ("ERZA_PROVIDER_NAME", "openai-compatible"),
            ("ERZA_BASE_URL", &base_url),
            ("ERZA_API_KEY", "test-key"),
        ],
    );
    wait_health(port);

    let body = serde_json::json!({
        "session_id": sid,
        "prompt": "slow turn",
        "turn_seq": 1,
    });
    let first_body = body.clone();
    let first = std::thread::spawn(move || {
        api(
            port,
            "POST",
            "/run",
            Some("test-token-123"),
            Some(&first_body),
        )
    });
    received_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("provider was not called");

    // While the first request owns the pending claim, a duplicate is rejected
    // with 409 and does not execute the agent a second time.
    let (status, conflict) = api(port, "POST", "/run", Some("test-token-123"), Some(&body));
    assert_eq!(status, 409, "concurrent duplicate: {conflict}");

    let _ = release_tx.send(());
    let (status, ok) = first.join().unwrap();
    assert_eq!(status, 200, "first run: {ok}");
    assert_eq!(ok["final_text"].as_str(), Some("concurrent"));
    assert_eq!(message_count(port, &sid), 2);

    // Replay now returns the cached original result.
    let (status, replay) = api(port, "POST", "/run", Some("test-token-123"), Some(&body));
    assert_eq!(status, 200, "cached replay: {replay}");
    assert_eq!(replay, ok);
    assert_eq!(message_count(port, &sid), 2);

    drop(daemon);
    let _ = std::fs::remove_dir_all(&data_dir);
}
