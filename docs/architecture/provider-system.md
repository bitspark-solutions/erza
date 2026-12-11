# Provider system

## Abstraction

`erza-llm::LlmProvider` (async trait):

- `complete(req) -> CompletionResponse { message, finish_reason, usage }`
- `stream(req) -> EventStream` of normalized `StreamEvent`
  (`TextDelta`, `ToolCallDelta{index,id,name,fragment}`, `Done{usage}`)

`collect_stream` folds normalized events into a `CompletionResponse`, so the
agent loop treats streaming and non-streaming identically. `build_provider`
(factory in `erza-llm`) chooses the adapter from config; the loop never does.

## Milestone 1 adapter: OpenAI-compatible Chat Completions

`openai_compat.rs`: POST `{base_url}/chat/completions` with bearer auth from
the env var named by `provider.api_key_env`. Supports any compatible endpoint
(OpenAI, OpenRouter, …) purely by configuration. Features: tool definitions +
tool-call parsing (arguments JSON-string → `serde_json::Value`), SSE streaming
with `stream_options.include_usage`, timeouts, typed errors
(`Http{status,body≤2000c}` / `Transport` / `Parse` / `Timeout`).

SSE parsing is an explicit unfold state machine (byte stream → buffer →
complete `data:` blocks → pending event queue), unit-tested on text chunks,
tool-call deltas, and `[DONE]`.

## Mock providers (tests/offline)

- `MockProvider`: queue-scripted responses for unit/integration tests.
- `EchoMock`: stateless; derives behaviour from the conversation (TOOL_DEMO →
  `list_directory` call → summarizes tool result; otherwise echoes). Enables
  the CLI e2e test and offline demos with zero credentials/network.

## Future adapters (not in Milestone 1)

Anthropic Messages, OpenAI Responses (Hermes has `anthropic`/`codex`/`bedrock`
transports). Each plugs in behind the same trait without loop changes.
