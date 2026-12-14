use crate::error::{ProviderError, Result};
use async_trait::async_trait;
use erza_core::{Config, Message, StreamEvent, ToolCall, Usage};
use futures_util::Stream;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;

/// Tool definition as presented to the model (provider-neutral).
#[derive(Debug, Clone)]
pub struct ModelToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<ModelToolDef>,
    pub max_tokens: u32,
    pub temperature: Option<f64>,
    /// Stable per-profile key enabling provider prefix caching (Phase 6).
    /// `None` = do not send any cache hint. Adapters that support the field
    /// (OpenAI-compatible `prompt_cache_key`) include it verbatim.
    pub prompt_cache_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CompletionResponse {
    pub message: Message,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
}

pub type EventStream = Pin<Box<dyn Stream<Item = Result<StreamEvent>> + Send>>;

/// Provider-independent LLM interface. Adapters must normalize responses,
/// tool calls, streaming events, usage, and errors into these types.
#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn name(&self) -> &str;
    fn model(&self) -> &str;
    async fn complete(&self, req: CompletionRequest) -> Result<CompletionResponse>;
    async fn stream(&self, req: CompletionRequest) -> Result<EventStream>;
}

/// Fold a normalized event stream into a single `CompletionResponse`.
pub async fn collect_stream(mut stream: EventStream) -> Result<CompletionResponse> {
    use futures_util::StreamExt;
    let mut text = String::new();
    let mut calls: BTreeMap<usize, (Option<String>, Option<String>, String)> = BTreeMap::new();
    let (mut finish_reason, mut usage) = (None, None);
    while let Some(ev) = stream.next().await {
        match ev? {
            StreamEvent::TextDelta(d) => text.push_str(&d),
            StreamEvent::ToolCallDelta {
                index,
                id,
                name,
                arguments_fragment,
            } => {
                let e = calls.entry(index).or_default();
                if id.is_some() {
                    e.0 = id;
                }
                if name.is_some() {
                    e.1 = name;
                }
                e.2.push_str(&arguments_fragment);
            }
            StreamEvent::Done {
                finish_reason: fr,
                usage: u,
            } => {
                // Providers emit several terminal events in sequence: a
                // finish_reason chunk, an optional usage-only chunk
                // (`choices: []` + `usage`, enabled via
                // `stream_options.include_usage`), then the synthetic
                // `[DONE]` marker. The `[DONE]` event carries
                // `usage: None` and a guessed finish reason, so it must
                // never clobber a real finish reason or reported usage
                // seen earlier. Keep the first finish reason and the
                // last usage actually reported.
                if finish_reason.is_none() {
                    finish_reason = fr;
                }
                if u.is_some() {
                    usage = u;
                }
            }
        }
    }
    let tool_calls: Vec<ToolCall> = calls
        .into_iter()
        .map(|(idx, (id, name, args))| ToolCall {
            id: id.unwrap_or_else(|| format!("call_{idx}")),
            name: name.unwrap_or_default(),
            arguments: serde_json::from_str(&args).unwrap_or(serde_json::Value::Null),
        })
        .collect();
    Ok(CompletionResponse {
        message: Message {
            role: erza_core::Role::Assistant,
            content: if text.is_empty() { None } else { Some(text) },
            tool_calls,
            tool_call_id: None,
            name: None,
        },
        finish_reason,
        usage,
    })
}

/// Factory: select an adapter from configuration. The agent loop never sees this choice.
pub fn build_provider(config: &Config) -> Result<Arc<dyn LlmProvider>> {
    match config.provider.name.as_str() {
        "mock" => Ok(Arc::new(crate::mock::EchoMock::new())),
        "openai-compatible" | "openrouter" | "openai" => Ok(Arc::new(
            crate::openai_compat::OpenAiCompatProvider::new(config)?,
        )),
        other => Err(ProviderError::Config(format!(
            "unknown provider '{other}' (expected 'openai-compatible' or 'mock')"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(prompt: u64, completion: u64, total: u64) -> Usage {
        Usage {
            prompt_tokens: prompt,
            completion_tokens: completion,
            total_tokens: total,
        }
    }

    fn stream_of(events: Vec<StreamEvent>) -> EventStream {
        Box::pin(futures_util::stream::iter(
            events.into_iter().map(Ok).collect::<Vec<_>>(),
        ))
    }

    /// Regression: OpenRouter/OpenAI send, with `include_usage`, a
    /// finish_reason chunk (no usage), then a usage-only chunk, then the
    /// synthetic `[DONE]` event (`usage: None`, guessed reason "stop").
    /// Folding must keep the reported usage and the real finish reason.
    #[tokio::test]
    async fn collect_preserves_usage_before_synthetic_done() {
        let resp = collect_stream(stream_of(vec![
            StreamEvent::TextDelta("hi".into()),
            StreamEvent::Done {
                finish_reason: Some("stop".into()),
                usage: None,
            },
            StreamEvent::Done {
                finish_reason: None,
                usage: Some(usage(11, 4, 15)),
            },
            StreamEvent::Done {
                finish_reason: Some("stop".into()),
                usage: None,
            },
        ]))
        .await
        .unwrap();
        let u = resp.usage.expect("usage must survive the [DONE] event");
        assert_eq!(
            (u.prompt_tokens, u.completion_tokens, u.total_tokens),
            (11, 4, 15)
        );
        assert_eq!(resp.finish_reason.as_deref(), Some("stop"));
        assert_eq!(resp.message.content.as_deref(), Some("hi"));
    }

    #[tokio::test]
    async fn collect_preserves_tool_finish_reason_over_synthetic_done() {
        let resp = collect_stream(stream_of(vec![
            StreamEvent::Done {
                finish_reason: Some("tool_calls".into()),
                usage: None,
            },
            StreamEvent::Done {
                finish_reason: None,
                usage: Some(usage(20, 3, 23)),
            },
            StreamEvent::Done {
                finish_reason: Some("stop".into()),
                usage: None,
            },
        ]))
        .await
        .unwrap();
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(resp.usage.unwrap().total_tokens, 23);
    }

    #[tokio::test]
    async fn collect_keeps_single_done_usage() {
        let resp = collect_stream(stream_of(vec![StreamEvent::Done {
            finish_reason: Some("stop".into()),
            usage: Some(usage(1, 2, 3)),
        }]))
        .await
        .unwrap();
        assert_eq!(resp.usage.unwrap().total_tokens, 3);
    }
}
