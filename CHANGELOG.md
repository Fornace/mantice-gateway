# Changelog

All notable changes to Mantice are documented in this file.

## Unreleased

- README leads with what Mantice does differently: one dependency-free binary and SQLite file, session cache continuity, modality-aware routing, learned output limits, agent-readable errors, invoice-accurate cost tracking and batched quota admission.

- Ordinary API quota admissions reuse one SQLite writer per gateway process. It commits up to 48 already-queued requests together, without waiting to fill a batch. Quota decisions return after commit; background response and batch submissions retain their own atomic accounting. `/metrics` exposes writer requests, batches and storage errors.

- Gemini chat accepts OpenAI prompt cache hints without forwarding unsupported fields to Google. Gemini 4 uses [implicit prefix caching](https://ai.google.dev/gemini-api/docs/caching); messages and tool declarations are unchanged by this fix.

## [0.1.0] - 2026-11-30

### Added

- Initial public open-source release of Mantice, a dependency-free Rust AI gateway linking only system `libcurl` and `libsqlite3`.
- Zero-config fresh-install flow with browser-based `/setup` admin account creation, SQLite bootstrap, and 3-step guided onboarding strip.
- Consolidated 4-space operations console (**Routes**, **Providers**, **Access**, **Activity**) plus secondary **Topology** canvas.
- Unified Route Inspector Drawer for atomic route creation, live renaming (with automatic destination, alias, and fallback rewrites), enable/disable toggles, safe deletion, destination management, aliases, failover chains, and inline route testing.
- OpenAI-compatible (`/v1/chat/completions`, `/v1/responses`, `/v1/embeddings`, `/v1/images/*`, `/v1/audio/*`, `/v1/batches`) and Anthropic-compatible (`/v1/messages`) request translation and streaming failover.
- Official multi-stage `Dockerfile`, `docker-compose.yml`, and GitHub Container Registry (`ghcr.io/fornace/mantice-gateway`) publishing workflow.
