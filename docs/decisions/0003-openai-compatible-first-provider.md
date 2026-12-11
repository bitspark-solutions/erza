# ADR-0003: OpenAI-compatible Chat Completions as the first provider adapter

Status: Accepted (Milestone 1)

## Context

Hermes ships chat_completions, anthropic, codex, and bedrock transports behind declarative provider profiles. For Erza's vertical slice we need exactly one real wire format that also covers OpenRouter-style gateways by configuration alone.

## Decision

Implement one adapter: OpenAI-compatible `/chat/completions` (non-streaming + SSE, tools, usage), endpoint/model/key-env fully configurable. Behind it, `LlmProvider` trait + `build_provider` factory keep the loop provider-agnostic. Mock providers implement the same trait for all automated tests; no test needs network or credentials. Native Anthropic/Responses adapters come later behind the trait.
