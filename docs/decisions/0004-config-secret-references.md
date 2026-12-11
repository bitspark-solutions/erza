# ADR-0004: TOML config with env-var secret references

Status: Accepted (Milestone 1)

## Context

Config must cover agent/provider/runtime/logging (spec §7.7) while secret values never land in files that could be committed or logged. Hermes uses YAML + env-var registries per provider profile.

## Decision

TOML config (`config.toml` in the profile data dir) holds `provider.api_key_env` — the *name* of the environment variable to read at runtime. Overrides: `ERZA_PROVIDER_NAME`, `ERZA_BASE_URL`, `ERZA_MODEL`, `ERZA_WORKSPACE`, `ERZA_ALLOW_WRITE_TOOLS`, `ERZA_DATA_DIR`. `config show`/`doctor` report only `api_key_present`. Sana's environment is never read or copied.
