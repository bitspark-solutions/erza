//! Secret redaction for logs and tool output. Deliberately dependency-free:
//! scans for common credential shapes rather than trying to be a full entropy scanner.

const MARKERS: &[&str] = &[
    "sk-",
    "sk-ant-",
    "ghp_",
    "github_pat_",
    "akia",
    "bearer",
    "api_key",
    "api-key",
    "apikey",
    "password",
    "secret",
    "token",
];

/// Replace likely-secret spans with `[REDACTED]`. Conservative: lines containing a
/// marker have the token-like run around the marker redacted.
pub fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        out.push_str(&redact_line(line));
        out.push('\n');
    }
    if !input.ends_with('\n') {
        out.pop();
    }
    out
}

fn redact_line(line: &str) -> String {
    // One replacement per pass, rescanning from scratch so indices stay valid.
    let mut result = line.to_string();
    let mut from = 0usize;
    for _ in 0..16 {
        let lower = result.to_lowercase();
        let earliest = MARKERS
            .iter()
            .filter_map(|m| lower[from..].find(m).map(|pos| (pos + from, m.len())))
            .min_by_key(|(pos, _)| *pos);
        let Some((start, marker_len)) = earliest else {
            break;
        };
        let bytes = result.as_bytes();
        let mut i = start + marker_len;
        // Swallow `:`, `=`, spaces right after the marker (e.g. `api_key = xxx`).
        while i < bytes.len() && matches!(bytes[i], b':' | b'=' | b' ' | b'"' | b'\'') {
            i += 1;
        }
        let mut end = i;
        while end < bytes.len() && !matches!(bytes[end], b' ' | b',' | b'"' | b'\'' | b';') {
            end += 1;
        }
        if end <= start {
            break;
        }
        // Keep the marker word itself (e.g. `api_key:`) for readable logs, redact the value.
        let value_start = start + marker_len;
        if end > value_start && !result[value_start..end].contains("[REDACTED]") {
            result.replace_range(value_start..end, " [REDACTED]");
            from = value_start + " [REDACTED]".len();
        } else if result[value_start..end].contains("[REDACTED]") {
            from = end; // already redacted here; keep scanning for later markers
        } else {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_common_shapes() {
        let s =
            redact_secrets("api_key = abc123secret\nAuthorization: Bearer tok_xyz\nnormal line");
        assert!(!s.contains("abc123secret"));
        assert!(!s.contains("tok_xyz"));
        assert!(s.contains("normal line"));
    }

    #[test]
    fn leaves_plain_text_alone() {
        assert_eq!(redact_secrets("hello world"), "hello world");
    }
}
