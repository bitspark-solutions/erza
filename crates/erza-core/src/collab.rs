//! Collaboration integrations (Phase 10): pure planners that build the exact
//! HTTP requests for Sana handoff / ClickUp task / GitHub issue creation.
//! Erza-core stays network-free (dependency-light): planners validate the
//! endpoint and shape the payload; the CLI performs any actual send, and
//! only when `collab.dry_run = false` plus a token env var are configured.
//! Live activation is parked on resources (endpoints/credentials/VPS access)
//! per project plan — the development seams are complete and tested here.

use crate::error::{CoreError, Result};

/// A fully planned outbound request (not yet sent).
#[derive(Debug, Clone)]
pub struct PlannedRequest {
    pub method: String,
    pub url: String,
    pub body: serde_json::Value,
}

/// Endpoints must be HTTPS, except loopback HTTP (local Sana/dev servers).
/// This enforces "no unauthenticated/plaintext network API" for tokens.
pub fn validate_http_endpoint(endpoint: &str) -> Result<()> {
    let ep = endpoint.trim();
    if ep.is_empty() {
        return Err(CoreError::Config(
            "collab endpoint is not configured".into(),
        ));
    }
    if let Some(rest) = ep.strip_prefix("https://") {
        if host_of(rest).is_empty() {
            return Err(CoreError::Config(format!(
                "collab endpoint '{ep}' has no host"
            )));
        }
        return Ok(());
    }
    if let Some(rest) = ep.strip_prefix("http://") {
        let host = host_of(rest);
        let host_only = host.trim_start_matches('[').trim_end_matches(']');
        let bare = host_only.split(':').next().unwrap_or("");
        if bare == "127.0.0.1" || bare == "localhost" || bare == "::1" {
            return Ok(());
        }
        return Err(CoreError::Config(format!(
            "collab endpoint '{ep}' must use https (plain http is loopback-only)"
        )));
    }
    Err(CoreError::Config(format!(
        "collab endpoint '{ep}' must start with https:// (or http:// loopback)"
    )))
}

fn host_of(after_scheme: &str) -> &str {
    after_scheme.split('/').next().unwrap_or("")
}

fn planned(endpoint: &str, body: serde_json::Value) -> Result<PlannedRequest> {
    validate_http_endpoint(endpoint)?;
    Ok(PlannedRequest {
        method: "POST".to_string(),
        url: endpoint.trim().to_string(),
        body,
    })
}

/// Sana handoff v1: Erza (coordinator) delegates a task with acceptance
/// criteria; Sana (Hermes-based agent on the VPS) consumes it. Shape is
/// Erza-defined (the local outbox event protocol); the live Sana endpoint
/// contract is confirmed at deployment time without changing this planner.
pub fn sana_handoff(
    endpoint: &str,
    title: &str,
    summary: &str,
    acceptance_criteria: &[&str],
) -> Result<PlannedRequest> {
    planned(
        endpoint,
        serde_json::json!({
            "type": "erza.handoff.v1",
            "title": title,
            "summary": summary,
            "acceptance_criteria": acceptance_criteria,
            "from": "erza",
            "to": "sana",
        }),
    )
}

/// ClickUp task creation payload (POST to the configured list endpoint).
pub fn clickup_task(endpoint: &str, name: &str, description: &str) -> Result<PlannedRequest> {
    planned(
        endpoint,
        serde_json::json!({
            "name": name,
            "description": description,
            "status": "open",
        }),
    )
}

/// GitHub issue creation payload (POST to /repos/{owner}/{repo}/issues).
pub fn github_issue(endpoint: &str, title: &str, body: &str) -> Result<PlannedRequest> {
    planned(
        endpoint,
        serde_json::json!({
            "title": title,
            "body": body,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_validation_rules() {
        assert!(validate_http_endpoint("https://api.example.com/x").is_ok());
        assert!(validate_http_endpoint("http://127.0.0.1:4319/hook").is_ok());
        assert!(validate_http_endpoint("http://localhost:9000/hook").is_ok());
        assert!(validate_http_endpoint("http://api.example.com/x").is_err());
        assert!(validate_http_endpoint("").is_err());
        assert!(validate_http_endpoint("ftp://example.com").is_err());
        assert!(validate_http_endpoint("https://").is_err());
    }

    #[test]
    fn planners_shape_payloads() {
        let sana = sana_handoff(
            "https://sana.internal/handoff",
            "Fix login redirect",
            "Users loop after SSO",
            &["redirect works", "tests pass"],
        )
        .unwrap();
        assert_eq!(sana.method, "POST");
        assert_eq!(sana.body["type"], "erza.handoff.v1");
        assert_eq!(sana.body["to"], "sana");
        assert_eq!(sana.body["acceptance_criteria"][0], "redirect works");

        let cu = clickup_task("https://api.clickup.com/api/v2/list/123/task", "T", "D").unwrap();
        assert_eq!(cu.body["name"], "T");
        assert_eq!(cu.body["status"], "open");

        let gh = github_issue("https://api.github.com/repos/o/r/issues", "Bug", "details").unwrap();
        assert_eq!(gh.body["title"], "Bug");
        assert_eq!(gh.body["body"], "details");

        // Unconfigured endpoints fail planning instead of sending anywhere.
        assert!(clickup_task("", "T", "D").is_err());
    }
}
