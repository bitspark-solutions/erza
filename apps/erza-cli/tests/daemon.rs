//! Phase 9 daemon e2e: spawn `erza daemon` (mock provider), raw HTTP checks:
//! /health open, /run rejects missing token (401), accepts valid token, and
//! the run persists (session visible via /sessions).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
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

#[test]
fn daemon_rejects_prompt_approval_without_stdin_block() {
    let (data_dir, config) = init_profile("approval-guard");
    let toml = std::fs::read_to_string(&config).unwrap();
    assert!(
        toml.contains("approval_mode = \"deny\""),
        "unexpected config:\n{toml}"
    );
    std::fs::write(
        &config,
        toml.replace("approval_mode = \"deny\"", "approval_mode = \"prompt\""),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_erza"))
        .arg("--config")
        .arg(&config)
        .args(["daemon", "--port", &free_port().to_string()])
        .env("ERZA_PROVIDER_NAME", "mock")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("daemon hung on approval_mode=prompt instead of failing fast");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        !status.success(),
        "daemon must exit non-zero for approval_mode=prompt"
    );
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("approval_mode"),
        "stderr should name approval_mode:\n{stderr}"
    );
    assert!(stderr.contains("deny"), "stderr:\n{stderr}");
    assert!(stderr.contains("allow_write_tools"), "stderr:\n{stderr}");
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
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf);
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
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf);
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
