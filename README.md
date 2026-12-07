# Mantice

[![CI](https://github.com/Fornace/mantice-gateway/actions/workflows/ci.yml/badge.svg)](https://github.com/Fornace/mantice-gateway/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**An AI gateway that fits in one small binary and one SQLite file, built for coding agents and long multi-turn sessions.**

Mantice puts OpenAI, Anthropic, Gemini, OpenRouter, DeepSeek, Groq, Mistral and any OpenAI-compatible server behind one endpoint. It speaks both the OpenAI and Anthropic APIs, routes by weight with failover, enforces keys, quotas and budgets, and ships its own operations console. Routing, keys, budgets, sessions and usage all live in one SQLite database: no Postgres, Redis or sidecar.

The same core powers `llm.fornace.net`, the gateway behind Fornace's coding agents, media tools and customer credits.

## Why Mantice

**Nothing else to run.** The Rust crate has zero dependencies: `[dependencies]` is empty and the binary links only the system `libcurl` and `libsqlite3`. The whole gateway, console included, is one binary of a few megabytes. By comparison, [LiteLLM's proxy needs PostgreSQL](https://docs.litellm.ai/docs/proxy/virtual_keys) for virtual keys and budgets; Mantice keeps them in the same SQLite database as routing and usage, so one SQLite backup captures the gateway.

**Sessions stay on the provider that holds their cache.** Send `X-Mantice-Session-ID` with each conversation and Mantice keeps it on the last provider, account and model that fully succeeded, as long as that route stays eligible. Long agent sessions keep hitting a warm prompt cache instead of being load-balanced onto a cold one. New sessions follow current priorities. [Session contract](docs/session-failover-contract.md)

**Images go to a model that can read them.** When a request carries images or other non-text parts, routes known to reject that content move to the back of the whole failover chain, including fallback groups. The first attempt goes to a route that can read it. [Modality routing](docs/modality-bridge.md)

**Output limits are learned, never invented.** Mantice never adds `max_tokens` to a request that omitted it. When a provider rejects a request for exceeding its output limit, Mantice records that limit per provider and model, prefers capable routes, and clamps only after they are exhausted. [Model cards](docs/model-cards.md)

**Errors your agent can act on.** Context overflow, rate limits and retryable failures come back in shapes that agent clients such as Pi and Codex already classify, so the agent compacts, retries or stops instead of dying on an unfamiliar body. [Error contract](docs/client-error-contract.md)

**Costs match the provider invoice.** Cached input tokens from OpenAI, Anthropic and Gemini are billed at each deployment's cached rate and stored separately, and a failover is charged at the price of the deployment that actually answered. Callers can set a per-call `max_cost_usd` ceiling and receive a signed `mantice-cost-v1` receipt with the settled cost.

**Quota checks keep up with bursts.** Admission uses one persistent SQLite writer that commits waiting requests together, up to 48 per transaction, and never delays a lone request to fill a batch. In a replay of production quota traffic, this admitted 7.7 times as many requests per second as opening a SQLite connection for each one.

**Routing changes are atomic.** Saving a routing snapshot validates the full graph, rejects cycles and dangling fallbacks, and replaces it in one SQLite transaction. Concurrent editors are fenced by revision, and changes hot-reload without a restart.

## One endpoint for every modality

```text
GET  /v1/models
POST /v1/chat/completions
POST /v1/completions
POST /v1/responses
POST /v1/messages
POST /v1/embeddings
POST /v1/audio/speech
POST /v1/audio/transcriptions
POST /v1/images/generations
POST /v1/images/edits
POST /v1/videos/generations
GET  /v1/videos/generations/{id}
POST /v1/files
POST /v1/batches
```

Anthropic SDKs work unchanged: `/v1/messages` accepts the `x-api-key` header and translates to and from every OpenAI-compatible upstream, including streaming.

## Quick start

```bash
git clone https://github.com/Fornace/mantice-gateway.git
cd mantice-gateway
docker compose up --build -d
```

Open `http://localhost:8080`:

1. Create the admin account on `/setup`.
2. In **Providers**, add an upstream account and click **Verify**. Mantice lists the models it found.
3. In **Routes**, create public names such as `fast` or `deep`, assign weighted destinations and a fallback chain, and test them in place.
4. In **Access**, create API keys with model allowlists, request limits and spending budgets, or click **Connect Favilla** to pair [Favilla](https://fornace.app) with a single-use link.

Then send a request:

```bash
curl http://localhost:8080/v1/chat/completions \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "fast", "messages": [{"role": "user", "content": "Hello from Mantice"}]}'
```

The Compose service listens on `127.0.0.1:8080`. On a server, reach it through an SSH tunnel or an HTTPS reverse proxy. To publish on another interface, set `MANTICE_LISTEN_ADDRESS` in `.env` and set `MANTICE_SETUP_TOKEN` before first boot. Host bind mounts such as `-v /srv/mantice:/data` are given writable permissions on startup.

Health: `GET /healthz`, `GET /health/readiness`, `GET /health/liveliness`. Prometheus metrics: `GET /metrics`.

## Routing and failover

Clients ask for a clean group name or alias; raw provider model IDs stay private and `/v1/models` lists only what you publish.

- Healthy destinations in a group share traffic by weight, with per-deployment overrides and EWMA latency tracking.
- Transport errors and upstream `408`, `409`, `425`, `429`, `500`, `502`, `503` and `504` responses move to the next destination, then along the ordered fallback chain.
- A failing provider and model pair is quarantined for all workers, so one bad upstream doesn't take every request through a timeout first.

## Console

- **Routes**: every public route with its destinations, traffic split, aliases and fallbacks, editable in an inspector drawer with live tests.
- **Providers**: add, verify, discover models, enable or disable accounts. Keys can be environment-variable references, keeping secrets out of SQLite.
- **Access**: users, API keys, model allowlists, quotas and monetary budgets.
- **Activity**: live request log, usage, a playground and compatibility benchmarks.
- **Topology**: the load-balancing and failover graph as a canvas.

## Build from source

Requires Rust 1.85 or newer, `libcurl` and `libsqlite3`.

```bash
# Debian or Ubuntu
sudo apt-get install libcurl4-openssl-dev libsqlite3-dev

cargo build --release --locked
MANTICE_ALLOW_FRESH_INSTALL=1 DATABASE_PATH="$PWD/gateway.db" ./target/release/mantice
```

Run the checks with `./deploy/ci/run-ci.sh`.

## Configuration

For Docker Compose, copy `.env.example` to `.env` to set the published address and port, worker limits, admin credentials, or `MANTICE_PUBLIC_URL` for Favilla pairing links. Behind an HTTPS reverse proxy, set `MANTICE_ALLOW_FRESH_INSTALL=0` once the admin account, a provider and a route exist, then run `docker compose up -d`.

## Plugins

Install plugins from a repository or connect a running plugin server in **Providers**, under **Plugins**. See [External Plugins](docs/PLUGINS.md) and the [two-command plugin template](examples/plugin-template/README.md).

## Documentation

- [Session cache continuity](docs/session-failover-contract.md)
- [Modality routing](docs/modality-bridge.md)
- [Model cards and request normalization](docs/model-cards.md)
- [Client error contract](docs/client-error-contract.md)
- [Admin resource lifecycle](docs/admin-resource-lifecycle.md)
- [Security policy](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

## License

MIT. See [LICENSE](LICENSE).
