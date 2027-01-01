//! Phase 10 live-send integration tests over loopback HTTP: `erza collab send`
//! (dry-run guard, token env resolution, bearer POST, redaction) and
//! `erza events dispatch --url` (success, retries, dead-letter, invalid endpoint).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MOCK: [(&str, &str); 1] = [("ERZA_PROVIDER_NAME", "mock")];

fn erza() -> Command {
    Command::new(env!("CARGO_BIN_EXE_erza"))
}

fn run_cmd(args: &[&str], config: &Path, env: &[(&str, &str)]) -> std::process::Output {
    let mut cmd = erza();
    cmd.arg("--config").arg(config).args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("run erza")
}

fn run_ok(args: &[&str], config: &Path, env: &[(&str, &str)]) -> String {
    let out = run_cmd(args, config, env);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "command {args:?} failed ({}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status
    );
    stdout
}

fn run_err(args: &[&str], config: &Path, env: &[(&str, &str)]) -> String {
    let out = run_cmd(args, config, env);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !out.status.success(),
        "command {args:?} unexpectedly succeeded:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    stderr
}

fn init_scenario(tag: &str) -> (PathBuf, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let data_dir: PathBuf =
        std::env::temp_dir().join(format!("erza-collab-{tag}-{}-{nanos}", std::process::id()));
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

fn patch_config(config: &Path, replacements: &[(&str, &str)]) {
    let mut toml = std::fs::read_to_string(config).unwrap();
    for (old, new) in replacements {
        assert!(toml.contains(old), "config missing {old:?}:\n{toml}");
        toml = toml.replace(old, new);
    }
    std::fs::write(config, toml).unwrap();
}

fn seed_event(config: &Path) {
    let _ = run_ok(&["session", "create", "--title", "s"], config, &MOCK);
}

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("body is not JSON ({e}): {}", self.body))
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn read_http_request(stream: &mut TcpStream) -> std::io::Result<CapturedRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed before request headers",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subsequence(&buf, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 1_000_000 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request headers too large",
            ));
        }
    }
    let headers_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = headers_text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut content_length = 0usize;
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let value = v.trim().to_string();
            if key == "content-length" {
                content_length = value.parse().unwrap_or(0);
            }
            headers.push((key, value));
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);
    Ok(CapturedRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// Minimal loopback HTTP server: captures each request and replies with a
/// fixed status/body, closing the connection after every response.
struct TestServer {
    port: u16,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(status: u16, response_body: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test server");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reqs = Arc::clone(&requests);
        let stop_thread = Arc::clone(&stop);
        let reason = if (200..300).contains(&status) {
            "OK"
        } else {
            "Error"
        };
        let body = response_body.to_string();
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        if let Ok(req) = read_http_request(&mut stream) {
                            reqs.lock().unwrap().push(req);
                        }
                        let response = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{}", self.port, path)
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn wait_for_requests(&self, count: usize) -> Vec<CapturedRequest> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let reqs = self.requests();
            if reqs.len() >= count || Instant::now() >= deadline {
                return reqs;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn collab_send_sana_posts_json_with_bearer_auth() {
    let server = TestServer::start(200, "accepted");
    let (data_dir, config) = init_scenario("send-sana");
    let endpoint = server.url("/handoff");
    let endpoint_line = format!("sana_endpoint = \"{endpoint}\"");
    patch_config(
        &config,
        &[
            ("dry_run = true", "dry_run = false"),
            ("sana_endpoint = \"\"", endpoint_line.as_str()),
            (
                "sana_token_env = \"ERZA_SANA_TOKEN\"",
                "sana_token_env = \"ERZA_TEST_SANA_TOKEN\"",
            ),
        ],
    );
    let token = "test-token-sana-not-real";
    let out = run_ok(
        &[
            "collab",
            "send",
            "sana",
            "Fix login redirect",
            "--description",
            "Users loop after SSO",
            "--criterion",
            "redirect works",
            "--criterion",
            "tests pass",
        ],
        &config,
        &[
            ("ERZA_PROVIDER_NAME", "mock"),
            ("ERZA_TEST_SANA_TOKEN", token),
        ],
    );
    assert!(out.contains("\"sent\":true"), "send output:\n{out}");
    assert!(out.contains("\"method\":\"POST\""), "send output:\n{out}");
    assert!(out.contains(&endpoint), "send output:\n{out}");
    assert!(out.contains("\"status\":200"), "send output:\n{out}");
    assert!(!out.contains(token), "CLI must not print token:\n{out}");

    let reqs = server.wait_for_requests(1);
    assert_eq!(reqs.len(), 1, "expected one request, got {reqs:?}");
    let req = &reqs[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/handoff");
    let expected_auth = format!("Bearer {token}");
    assert_eq!(req.header("authorization"), Some(expected_auth.as_str()));
    assert!(
        req.header("content-type")
            .unwrap_or("")
            .contains("application/json"),
        "headers: {:?}",
        req.headers
    );
    let body = req.json();
    assert_eq!(body["type"], "erza.handoff.v1");
    assert_eq!(body["title"], "Fix login redirect");
    assert_eq!(body["summary"], "Users loop after SSO");
    assert_eq!(
        body["acceptance_criteria"],
        serde_json::json!(["redirect works", "tests pass"])
    );
    assert_eq!(body["to"], "sana");

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn collab_send_clickup_and_github_use_their_token_envs() {
    let server = TestServer::start(200, "ok");
    let (data_dir, config) = init_scenario("send-multi");
    let clickup_ep = server.url("/clickup/task");
    let github_ep = server.url("/github/issues");
    let clickup_line = format!("clickup_endpoint = \"{clickup_ep}\"");
    let github_line = format!("github_endpoint = \"{github_ep}\"");
    patch_config(
        &config,
        &[
            ("dry_run = true", "dry_run = false"),
            ("clickup_endpoint = \"\"", clickup_line.as_str()),
            ("github_endpoint = \"\"", github_line.as_str()),
            (
                "clickup_token_env = \"ERZA_CLICKUP_TOKEN\"",
                "clickup_token_env = \"ERZA_TEST_CLICKUP_TOKEN\"",
            ),
            (
                "github_token_env = \"ERZA_GITHUB_TOKEN\"",
                "github_token_env = \"ERZA_TEST_GITHUB_TOKEN\"",
            ),
        ],
    );

    let clickup_token = "test-token-clickup-not-real";
    let out = run_ok(
        &[
            "collab",
            "send",
            "clickup",
            "My task",
            "--description",
            "details",
        ],
        &config,
        &[
            ("ERZA_PROVIDER_NAME", "mock"),
            ("ERZA_TEST_CLICKUP_TOKEN", clickup_token),
        ],
    );
    assert!(out.contains("\"sent\":true"), "clickup output:\n{out}");
    assert!(!out.contains(clickup_token), "leaked token:\n{out}");

    let github_token = "test-token-github-not-real";
    let out = run_ok(
        &[
            "collab",
            "send",
            "github",
            "Bug title",
            "--description",
            "body details",
        ],
        &config,
        &[
            ("ERZA_PROVIDER_NAME", "mock"),
            ("ERZA_TEST_GITHUB_TOKEN", github_token),
        ],
    );
    assert!(out.contains("\"sent\":true"), "github output:\n{out}");
    assert!(!out.contains(github_token), "leaked token:\n{out}");

    let reqs = server.wait_for_requests(2);
    assert_eq!(reqs.len(), 2, "expected two requests, got {reqs:?}");
    assert_eq!(reqs[0].path, "/clickup/task");
    let clickup_auth = format!("Bearer {clickup_token}");
    assert_eq!(reqs[0].header("authorization"), Some(clickup_auth.as_str()));
    let body = reqs[0].json();
    assert_eq!(body["name"], "My task");
    assert_eq!(body["description"], "details");
    assert_eq!(body["status"], "open");

    assert_eq!(reqs[1].path, "/github/issues");
    let github_auth = format!("Bearer {github_token}");
    assert_eq!(reqs[1].header("authorization"), Some(github_auth.as_str()));
    let body = reqs[1].json();
    assert_eq!(body["title"], "Bug title");
    assert_eq!(body["body"], "body details");

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn collab_send_refuses_when_dry_run_is_true() {
    let server = TestServer::start(200, "ok");
    let (data_dir, config) = init_scenario("send-dry-run");
    let endpoint = server.url("/handoff");
    let endpoint_line = format!("sana_endpoint = \"{endpoint}\"");
    patch_config(
        &config,
        &[
            ("sana_endpoint = \"\"", endpoint_line.as_str()),
            (
                "sana_token_env = \"ERZA_SANA_TOKEN\"",
                "sana_token_env = \"ERZA_TEST_SANA_TOKEN\"",
            ),
        ],
    );
    let token = "test-token-dry-run-not-real";
    let stderr = run_err(
        &["collab", "send", "sana", "Title"],
        &config,
        &[
            ("ERZA_PROVIDER_NAME", "mock"),
            ("ERZA_TEST_SANA_TOKEN", token),
        ],
    );
    assert!(stderr.contains("dry_run = false"), "stderr:\n{stderr}");
    assert!(stderr.contains("dry_run"), "stderr:\n{stderr}");
    assert!(!stderr.contains(token), "leaked token:\n{stderr}");
    assert!(
        server.requests().is_empty(),
        "dry_run must not send any request: {:?}",
        server.requests()
    );
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn collab_send_missing_token_names_env_var() {
    let server = TestServer::start(200, "ok");
    let (data_dir, config) = init_scenario("send-missing-token");
    let endpoint = server.url("/handoff");
    let endpoint_line = format!("sana_endpoint = \"{endpoint}\"");
    let env_name = format!("ERZA_TEST_MISSING_SANA_TOKEN_{}", std::process::id());
    let token_env_line = format!("sana_token_env = \"{env_name}\"");
    assert!(
        std::env::var(&env_name).is_err(),
        "test requires {env_name} to be unset"
    );
    patch_config(
        &config,
        &[
            ("dry_run = true", "dry_run = false"),
            ("sana_endpoint = \"\"", endpoint_line.as_str()),
            (
                "sana_token_env = \"ERZA_SANA_TOKEN\"",
                token_env_line.as_str(),
            ),
        ],
    );
    let stderr = run_err(
        &["collab", "send", "sana", "Title"],
        &config,
        &[("ERZA_PROVIDER_NAME", "mock")],
    );
    assert!(stderr.contains(&env_name), "stderr:\n{stderr}");
    assert!(stderr.contains("not set"), "stderr:\n{stderr}");
    assert!(
        server.requests().is_empty(),
        "missing token must not send any request: {:?}",
        server.requests()
    );
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn collab_send_non_2xx_reports_status_and_redacts_token() {
    let token = "test-token-non-2xx-not-real";
    let server = TestServer::start(500, &format!("upstream rejected token {token}"));
    let (data_dir, config) = init_scenario("send-non-2xx");
    let endpoint = server.url("/handoff");
    let endpoint_line = format!("sana_endpoint = \"{endpoint}\"");
    patch_config(
        &config,
        &[
            ("dry_run = true", "dry_run = false"),
            ("sana_endpoint = \"\"", endpoint_line.as_str()),
            (
                "sana_token_env = \"ERZA_SANA_TOKEN\"",
                "sana_token_env = \"ERZA_TEST_SANA_TOKEN\"",
            ),
        ],
    );
    let stderr = run_err(
        &["collab", "send", "sana", "Title"],
        &config,
        &[
            ("ERZA_PROVIDER_NAME", "mock"),
            ("ERZA_TEST_SANA_TOKEN", token),
        ],
    );
    assert!(stderr.contains("500"), "stderr:\n{stderr}");
    assert!(stderr.contains("upstream rejected"), "stderr:\n{stderr}");
    assert!(stderr.contains("[REDACTED]"), "stderr:\n{stderr}");
    assert!(!stderr.contains(token), "error leaked token:\n{stderr}");
    let reqs = server.wait_for_requests(1);
    assert_eq!(reqs.len(), 1, "expected one attempted request");
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn events_dispatch_http_posts_with_bearer_and_marks_sent() {
    let server = TestServer::start(200, "ok");
    let (data_dir, config) = init_scenario("dispatch-http-ok");
    seed_event(&config);
    let token = "test-token-outbox-not-real";
    let endpoint = server.url("/events");
    let out = run_ok(
        &[
            "events",
            "dispatch",
            "--url",
            &endpoint,
            "--token-env",
            "ERZA_TEST_OUTBOX_TOKEN",
        ],
        &config,
        &[
            ("ERZA_PROVIDER_NAME", "mock"),
            ("ERZA_TEST_OUTBOX_TOKEN", token),
        ],
    );
    assert!(out.contains("sent=1"), "dispatch:\n{out}");
    assert!(out.contains("failed=0"), "dispatch:\n{out}");
    assert!(!out.contains(token), "dispatch output leaked token:\n{out}");

    let reqs = server.wait_for_requests(1);
    assert_eq!(reqs.len(), 1, "expected one event POST, got {reqs:?}");
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/events");
    let expected_auth = format!("Bearer {token}");
    assert_eq!(
        reqs[0].header("authorization"),
        Some(expected_auth.as_str())
    );
    let body = reqs[0].json();
    assert_eq!(body["event_type"], "session.created");
    assert!(!body["id"].as_str().unwrap_or("").is_empty());

    let pending = run_ok(&["events", "list", "--pending"], &config, &MOCK);
    assert!(
        pending.contains("no events"),
        "pending after send:\n{pending}"
    );
    let all = run_ok(&["events", "list"], &config, &MOCK);
    assert!(all.contains("status=sent"), "sent events:\n{all}");
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn events_dispatch_http_errors_increment_attempts_and_dead_letter_at_five() {
    let server = TestServer::start(500, "down");
    let (data_dir, config) = init_scenario("dispatch-http-deadletter");
    seed_event(&config);
    let token = "test-token-outbox-dead-not-real";
    let endpoint = server.url("/events");
    let env = [
        ("ERZA_PROVIDER_NAME", "mock"),
        ("ERZA_TEST_OUTBOX_TOKEN", token),
    ];
    for attempt in 1..=5 {
        let out = run_ok(
            &[
                "events",
                "dispatch",
                "--url",
                &endpoint,
                "--token-env",
                "ERZA_TEST_OUTBOX_TOKEN",
            ],
            &config,
            &env,
        );
        assert!(
            out.contains("sent=0 failed=1 total=1"),
            "attempt {attempt} dispatch:\n{out}"
        );
        if attempt < 5 {
            let list = run_ok(&["events", "list", "--pending"], &config, &MOCK);
            assert!(
                list.contains(&format!("attempts={attempt}")),
                "after attempt {attempt}:\n{list}"
            );
            assert!(
                list.contains("status=pending"),
                "after attempt {attempt}:\n{list}"
            );
            assert!(
                list.contains("error=http 500"),
                "last_error not persisted after attempt {attempt}:\n{list}"
            );
        }
    }
    let pending = run_ok(&["events", "list", "--pending"], &config, &MOCK);
    assert!(
        pending.contains("no events"),
        "dead-lettered event must not be pending:\n{pending}"
    );
    let all = run_ok(&["events", "list"], &config, &MOCK);
    assert!(all.contains("status=failed"), "dead-letter status:\n{all}");
    assert!(all.contains("attempts=5"), "dead-letter attempts:\n{all}");
    assert!(
        all.contains("error=http 500"),
        "dead-letter last_error persistence:\n{all}"
    );
    let reqs = server.wait_for_requests(5);
    assert_eq!(reqs.len(), 5, "expected five failed attempts, got {reqs:?}");
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn events_dispatch_http_rejects_invalid_endpoint_without_marking_events() {
    let (data_dir, config) = init_scenario("dispatch-http-invalid");
    seed_event(&config);
    let stderr = run_err(
        &[
            "events",
            "dispatch",
            "--url",
            "http://example.com/events",
            "--token-env",
            "ERZA_TEST_OUTBOX_TOKEN",
        ],
        &config,
        &MOCK,
    );
    assert!(
        stderr.contains("https") || stderr.contains("loopback"),
        "invalid endpoint error:\n{stderr}"
    );
    let pending = run_ok(&["events", "list", "--pending"], &config, &MOCK);
    assert!(pending.contains("status=pending"), "pending:\n{pending}");
    assert!(pending.contains("attempts=0"), "pending:\n{pending}");
    let _ = std::fs::remove_dir_all(&data_dir);
}
