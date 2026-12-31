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
