//! OpenAI-compatible chat-completions adapter (also works for OpenRouter etc.
//! when their endpoint is configured). Handles non-streaming and SSE streaming.

use crate::error::{ProviderError, Result};
use crate::provider::{CompletionRequest, CompletionResponse, EventStream, LlmProvider};
use async_trait::async_trait;
use erza_core::{Config, Message, Role, StreamEvent, ToolCall, Usage};
use futures_util::StreamExt;
use serde::Deserialize;
use std::time::Duration;

pub struct OpenAiCompatProvider {
    client: reqwest::Client,
    base_url: String,
    model: String,
    api_key: Option<String>,
    timeout_secs: u64,
}

#[derive(Debug, Deserialize)]
struct ApiResponse {
    choices: Vec<ApiChoice>,
    #[serde(default)]
    usage: Option<ApiUsage>,
}
#[derive(Debug, Deserialize)]
struct ApiChoice {
    message: ApiMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}
#[derive(Debug, Deserialize)]
struct ApiMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ApiToolCall>,
}
#[derive(Debug, Deserialize, Default)]
struct ApiToolCall {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: ApiFunction,
}
#[derive(Debug, Deserialize, Default)]
struct ApiFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}
#[derive(Debug, Deserialize, Clone, Copy, Default)]
struct ApiUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
}
impl From<ApiUsage> for Usage {
    fn from(u: ApiUsage) -> Self {
        Usage {
            prompt_tokens: u.prompt_tokens,
            completion_tokens: u.completion_tokens,
            total_tokens: if u.total_tokens == 0 {
                u.prompt_tokens + u.completion_tokens
            } else {
                u.total_tokens
            },
        }
    }
}

impl OpenAiCompatProvider {
    pub fn new(config: &Config) -> Result<Self> {
        let timeout_secs = config.provider.timeout_secs.max(1);
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .build()
            .map_err(|e| ProviderError::Config(e.to_string()))?;
        Ok(Self {
            client,
            base_url: config.provider.base_url.trim_end_matches('/').to_string(),
            model: config.provider.model.clone(),
            api_key: config.api_key(),
            timeout_secs,
        })
    }

    fn endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    fn build_body(&self, req: &CompletionRequest, stream: bool) -> serde_json::Value {
        let mut body = serde_json::json!({
            "model": self.model,
            "messages": req.messages.iter().map(message_to_wire).collect::<Vec<_>>(),
            "max_tokens": req.max_tokens,
            "stream": stream,
        });
        if stream {
            body["stream_options"] = serde_json::json!({ "include_usage": true });
        }
        if let Some(t) = req.temperature {
            body["temperature"] = serde_json::json!(t);
        }
        if let Some(k) = &req.prompt_cache_key {
            body["prompt_cache_key"] = serde_json::json!(k);
        }
        if !req.tools.is_empty() {
            body["tools"] = serde_json::Value::Array(
                req.tools
                    .iter()
                    .map(|t| {
                        serde_json::json!({
                            "type": "function",
                            "function": { "name": t.name, "description": t.description, "parameters": t.input_schema },
                        })
                    })
                    .collect(),
            );
        }
        body
    }

    fn apply_auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(k) => rb.bearer_auth(k),
            None => rb,
        }
    }
}

fn message_to_wire(m: &Message) -> serde_json::Value {
    let mut v = serde_json::json!({ "role": m.role.as_str() });
    if let Some(c) = &m.content {
        v["content"] = serde_json::json!(c);
    }
    if m.role == Role::Tool {
        if let Some(id) = &m.tool_call_id {
            v["tool_call_id"] = serde_json::json!(id);
        }
        if let Some(n) = &m.name {
            v["name"] = serde_json::json!(n);
        }
    }
    if !m.tool_calls.is_empty() {
        v["tool_calls"] = serde_json::Value::Array(
            m.tool_calls
                .iter()
                .map(|tc| {
                    serde_json::json!({
                        "id": tc.id,
                        "type": "function",
                        "function": { "name": tc.name, "arguments": tc.arguments.to_string() },
                    })
                })
                .collect(),
        );
        if m.content.is_none() {
            v["content"] = serde_json::Value::Null;
        }
    }
    v
}

fn parse_completion(resp: ApiResponse) -> Result<CompletionResponse> {
    let choice = resp
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| ProviderError::Parse("response contained no choices".into()))?;
    let tool_calls = choice
        .message
        .tool_calls
        .into_iter()
        .map(|tc| ToolCall {
            id: tc.id.unwrap_or_else(|| format!("call_{}", uuid_suffix())),
            name: tc.function.name.unwrap_or_default(),
            arguments: serde_json::from_str(tc.function.arguments.as_deref().unwrap_or("{}"))
                .unwrap_or(serde_json::Value::Null),
        })
        .collect();
    Ok(CompletionResponse {
        message: Message {
            role: Role::Assistant,
            content: choice.message.content,
            tool_calls,
            tool_call_id: None,
            name: None,
        },
        finish_reason: choice.finish_reason,
        usage: resp.usage.map(Into::into),
    })
}

fn uuid_suffix() -> String {
    // Avoids a uuid dependency here; uniqueness within a response is enough.
    format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

/// Parse one SSE `data:` payload (one chat-completion chunk) into normalized events.
pub fn parse_sse_chunk(payload: &str) -> Result<Vec<StreamEvent>> {
    if payload.trim() == "[DONE]" {
        return Ok(vec![StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: None,
        }]);
    }
    #[derive(Deserialize)]
    struct Chunk {
        #[serde(default)]
        choices: Vec<ChunkChoice>,
        #[serde(default)]
        usage: Option<ApiUsage>,
    }
    #[derive(Deserialize)]
    struct ChunkChoice {
        #[serde(default)]
        delta: ChunkDelta,
        #[serde(default)]
        finish_reason: Option<String>,
    }
    #[derive(Deserialize, Default)]
    struct ChunkDelta {
        #[serde(default)]
        content: Option<String>,
        #[serde(default)]
        tool_calls: Vec<ChunkToolCall>,
    }
    #[derive(Deserialize)]
    struct ChunkToolCall {
        #[serde(default)]
        index: usize,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        function: ChunkFunction,
    }
    #[derive(Deserialize, Default)]
    struct ChunkFunction {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        arguments: Option<String>,
    }
    let chunk: Chunk = serde_json::from_str(payload)
        .map_err(|e| ProviderError::Parse(format!("SSE chunk: {e}")))?;
    let mut events = Vec::new();
    for ch in &chunk.choices {
        if let Some(c) = &ch.delta.content {
            if !c.is_empty() {
                events.push(StreamEvent::TextDelta(c.clone()));
            }
        }
        for tc in &ch.delta.tool_calls {
            events.push(StreamEvent::ToolCallDelta {
                index: tc.index,
                id: tc.id.clone(),
                name: tc.function.name.clone(),
                arguments_fragment: tc.function.arguments.clone().unwrap_or_default(),
            });
        }
        if let Some(fr) = &ch.finish_reason {
            events.push(StreamEvent::Done {
                finish_reason: Some(fr.clone()),
                usage: chunk.usage.map(Into::into),
            });
        }
    }
    if events.is_empty() && chunk.usage.is_some() {
        events.push(StreamEvent::Done {
            finish_reason: None,
            usage: chunk.usage.map(Into::into),
        });
    }
    Ok(events)
}

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    fn name(&self) -> &str {
        "openai-compatible"
    }
    fn model(&self) -> &str {
        &self.model
    }

    async fn complete(&self, req: CompletionRequest) -> Result<CompletionResponse> {
        let resp = self
            .apply_auth(self.client.post(self.endpoint()))
            .json(&self.build_body(&req, false))
            .send()
            .await
            .map_err(map_reqwest_err)?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate(&body, 2000),
            });
        }
        let parsed: ApiResponse = resp
            .json()
            .await
            .map_err(|e| ProviderError::Parse(e.to_string()))?;
        parse_completion(parsed)
    }

    async fn stream(&self, req: CompletionRequest) -> Result<EventStream> {
        let resp = self
            .apply_auth(self.client.post(self.endpoint()))
            .json(&self.build_body(&req, true))
            .send()
            .await
            .map_err(map_reqwest_err)?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate(&body, 2000),
            });
        }
        let timeout = Duration::from_secs(self.timeout_secs);
        // State: (byte stream, SSE buffer, pending parsed events, deadline).
        // Each step drains one pending event, else reads/parses more input.
        let init = (
            resp.bytes_stream(),
            String::new(),
            std::collections::VecDeque::<StreamEvent>::new(),
            tokio::time::Instant::now() + timeout,
        );
        let stream = futures_util::stream::unfold(
            init,
            |(mut inner, mut buf, mut pending, deadline)| async move {
                loop {
                    if let Some(ev) = pending.pop_front() {
                        return Some((Ok(ev), (inner, buf, pending, deadline)));
                    }
                    if buf.contains("\n\n") || buf.contains("\r\n\r\n") {
                        match take_sse_block(&mut buf) {
                            Some(p) => {
                                match parse_sse_chunk(&p) {
                                    Ok(events) => pending.extend(events),
                                    Err(e) => {
                                        return Some((Err(e), (inner, buf, pending, deadline)))
                                    }
                                }
                                continue;
                            }
                            None => continue, // block without data: dropped; keep draining
                        }
                    }
                    match inner.next().await {
                        Some(Ok(bytes)) => {
                            buf.push_str(&String::from_utf8_lossy(&bytes));
                            if tokio::time::Instant::now() > deadline {
                                return Some((
                                    Err(ProviderError::Timeout),
                                    (inner, buf, pending, deadline),
                                ));
                            }
                        }
                        Some(Err(e)) => {
                            return Some((
                                Err(ProviderError::Transport(e.to_string())),
                                (inner, buf, pending, deadline),
                            ));
                        }
                        None => {
                            // EOF: flush a trailing unterminated block, if any.
                            if !buf.trim().is_empty() {
                                let rest = std::mem::take(&mut buf);
                                if let Some(p) = rest.lines().find_map(|l| {
                                    l.strip_prefix("data:").map(|s| s.trim().to_string())
                                }) {
                                    if let Ok(events) = parse_sse_chunk(&p) {
                                        pending.extend(events);
                                        continue;
                                    }
                                }
                            }
                            return None;
                        }
                    }
                }
            },
        );
        Ok(Box::pin(stream))
    }
}

fn take_sse_block(buf: &mut String) -> Option<String> {
    let sep_len = buf
        .find("\r\n\r\n")
        .map(|pos| (pos, 4usize))
        .or_else(|| buf.find("\n\n").map(|pos| (pos, 2usize)))?;
    let (pos, len) = sep_len;
    let block: String = buf.drain(..pos + len).collect();
    for line in block.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            return Some(rest.trim().to_string());
        }
    }
    None
}

fn map_reqwest_err(e: reqwest::Error) -> ProviderError {
    if e.is_timeout() {
        ProviderError::Timeout
    } else {
        ProviderError::Transport(e.to_string())
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…[truncated]", &s[..max])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_call_response() {
        let v: ApiResponse = serde_json::from_str(
            r#"{"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"list_directory","arguments":"{\"path\":\".\"}"}}]}}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#,
        )
        .unwrap();
        let r = parse_completion(v).unwrap();
        assert_eq!(r.message.tool_calls.len(), 1);
        assert_eq!(r.message.tool_calls[0].name, "list_directory");
        assert_eq!(r.usage.unwrap().total_tokens, 5);
    }

    #[test]
    fn build_body_includes_prompt_cache_key_only_when_set() {
        let cfg = Config::default_for(std::path::PathBuf::from("data"));
        let provider = OpenAiCompatProvider::new(&cfg).unwrap();
        let base = CompletionRequest {
            messages: vec![Message::user("hi")],
            tools: vec![],
            max_tokens: 16,
            temperature: None,
            prompt_cache_key: None,
        };
        let body = provider.build_body(&base, false);
        assert!(body.get("prompt_cache_key").is_none(), "body: {body}");
        let cached = CompletionRequest {
            prompt_cache_key: Some("erza-erza".into()),
            ..base
        };
        let body = provider.build_body(&cached, false);
        assert_eq!(body["prompt_cache_key"], serde_json::json!("erza-erza"));
    }

    #[test]
    fn parses_sse_text_and_done() {
        let ev = parse_sse_chunk(r#"{"choices":[{"delta":{"content":"hi"}}]}"#).unwrap();
        assert_eq!(ev, vec![StreamEvent::TextDelta("hi".into())]);
        let ev = parse_sse_chunk("[DONE]").unwrap();
        assert!(matches!(ev[0], StreamEvent::Done { .. }));
    }

    /// Full realistic OpenRouter/OpenAI streamed sequence with
    /// `stream_options.include_usage`: payload chunks, finish chunk,
    /// usage-only chunk (`choices: []`), then `[DONE]`. Folding the
    /// parsed events must yield the reported usage (regression: the
    /// synthetic `[DONE]` event used to overwrite it with `None`,
    /// recording 0 tokens for every live call).
    #[tokio::test]
    async fn sse_sequence_with_usage_only_chunk_folds_to_reported_usage() {
        let payloads = [
            r#"{"choices":[{"delta":{"content":"hi"},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":null}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":4,"total_tokens":15}}"#,
            "[DONE]",
        ];
        let mut events = Vec::new();
        for p in payloads {
            events.extend(parse_sse_chunk(p).unwrap());
        }
        let resp = crate::provider::collect_stream(Box::pin(futures_util::stream::iter(
            events.into_iter().map(Ok).collect::<Vec<_>>(),
        )))
        .await
        .unwrap();
        let u = resp.usage.expect("usage-only chunk must be captured");
        assert_eq!(
            (u.prompt_tokens, u.completion_tokens, u.total_tokens),
            (11, 4, 15)
        );
        assert_eq!(resp.finish_reason.as_deref(), Some("stop"));
        assert_eq!(resp.message.content.as_deref(), Some("hi"));
    }

    /// Some providers attach usage to the finish chunk itself instead of
    /// a separate usage-only chunk; `[DONE]` afterwards must not erase it.
    #[tokio::test]
    async fn sse_usage_on_finish_chunk_survives_done_marker() {
        let payloads = [
            r#"{"choices":[{"delta":{"content":"x"},"finish_reason":"stop"}],"usage":{"prompt_tokens":7,"completion_tokens":2,"total_tokens":9}}"#,
            "[DONE]",
        ];
        let mut events = Vec::new();
        for p in payloads {
            events.extend(parse_sse_chunk(p).unwrap());
        }
        let resp = crate::provider::collect_stream(Box::pin(futures_util::stream::iter(
            events.into_iter().map(Ok).collect::<Vec<_>>(),
        )))
        .await
        .unwrap();
        assert_eq!(resp.usage.unwrap().total_tokens, 9);
    }

    #[test]
    fn parses_sse_tool_delta() {
        let ev = parse_sse_chunk(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read_file","arguments":"{\"pa"}}]}}]}"#,
        )
        .unwrap();
        assert_eq!(ev.len(), 1);
        assert!(matches!(
            &ev[0],
            StreamEvent::ToolCallDelta { index: 0, .. }
        ));
    }
}
