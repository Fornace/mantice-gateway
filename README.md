# Mantice

[![CI](https://github.com/Fornace/mantice-gateway/actions/workflows/ci.yml/badge.svg)](https://github.com/Fornace/mantice-gateway/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

> *mantice* is the bellows that feeds air into a forge, directing the flow that keeps the fire alive. Mantice does the same for AI traffic: one single-binary Rust gateway that routes, balances, fails over, meters, and secures LLM, image, audio, and video requests across your providers.

- **Zero Rust crate dependencies** (`[dependencies]` is empty; links only system `libcurl` and `libsqlite3`).
- **OpenAI and Anthropic compatible APIs** on a single endpoint (`/v1/chat/completions`, `/v1/responses`, `/v1/messages`, `/v1/embeddings`, `/v1/images/*`, `/v1/audio/*`, `/v1/videos/generations`, `/v1/batches`).
- **4-space embedded operations console**: **Routes**, **Providers**, **Access**, and **Activity** (plus a **Topology** canvas).
- **Zero-config fresh install**: boot once, open `/setup`, create your admin account, connect a provider, and add routes from the UI.

## Quick start (Docker)

```bash
docker run -d \
  --name mantice \
  -p 8080:8080 \
  -v mantice_data:/data \
  -e MANTICE_ALLOW_FRESH_INSTALL=1 \
  ghcr.io/fornace/mantice-gateway:latest
```

Open `http://localhost:8080` in your browser:

1. Create your admin account on `/setup`.
2. Open **Providers**, add an upstream account (OpenAI, Anthropic, Google Gemini, OpenRouter, DeepSeek, Groq, Mistral, or any OpenAI-compatible server), and click **Verify**.
3. Open **Routes** to create public route names (such as `fast`, `balanced`, `deep`), assign weighted destinations, aliases, and fallback chains, and test live in the Route Inspector Drawer.
4. Open **Access** to create API keys for clients, or click **Connect Favilla** in the top bar for one-click [Favilla](https://fornace.app) auto-configuration (`favilla://connect`, single-use 10-minute claim link).

### Bind mounts and log rotation

Host bind mounts (`-v /srv/mantice:/data`) are automatically initialized with writable permissions on startup. For long-running containers, add `--log-opt max-size=10m --log-opt max-file=3` to keep container logs bounded.

## Docker Compose

```bash
git clone https://github.com/Fornace/mantice-gateway.git
cd mantice-gateway
docker compose up -d
```

Open `http://localhost:8080/setup` to finish setup.

## Send your first request

```bash
curl http://localhost:8080/v1/chat/completions \
  -H "Authorization: Bearer YOUR_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "balanced",
    "messages": [{"role": "user", "content": "Hello from Mantice"}]
  }'
```

Health endpoints: `GET /healthz`, `GET /health/readiness`, `GET /health/liveliness`.

## Console layout

- **Routes** (`/routes`): unified table of routes with an inline Route Inspector Drawer to add, rename, enable/disable, or delete routes, manage weighted destinations, edit aliases and failover chains, and run quick tests.
- **Providers** (`/providers`): add, verify, discover models, toggle, edit, or delete upstream accounts. Supports env-var references (keeping secrets out of SQLite) or inline keys for quick local use.
- **Access** (`/access`): manage users, quotas, monetary budgets, and scoped API keys.
- **Activity** (`/activity`): live request logs, usage metering, interactive playground, and compatibility benchmarks.
- **Topology** (`/routing`): visual load-balancing and failover canvas for complex multi-provider graphs.

## Compatible APIs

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

## Routing and failover

All routing lives in SQLite (`routing_provider_accounts`, `routing_deployments`, `routing_model_groups`, `routing_aliases`, `routing_fallbacks`).

- Clients request clean group names or aliases; raw provider model IDs stay private.
- Healthy destinations within a group load-balance by weight with per-deployment overrides and EWMA latency tracking.
- Retryable transport errors and upstream `408`, `409`, `425`, `429`, `500`, `502`, `503`, `504` responses fail over to the next deployment and then the ordered fallback chain.
- Atomic routing saves use optimistic revision fencing (`if_revision`) and hot-reload without restarting.

## Build from source

Requires Rust 1.85+ (edition 2024), `libcurl`, and `libsqlite3`.

```bash
# Debian / Ubuntu
sudo apt-get install libcurl4-openssl-dev libsqlite3-dev

cargo build --release --locked
MANTICE_ALLOW_FRESH_INSTALL=1 DATABASE_PATH="$PWD/gateway.db" ./target/release/mantice
```

Run the test suite:

```bash
./deploy/ci/run-ci.sh
```

## Configuration

Copy `.env.example` to `.env` to customize bind address, database path, worker concurrency (`WORKERS`, default `clamp(cores * 8, 64, 256)`; `WORKER_QUEUE_CAPACITY`, default `256`), `MANTICE_PUBLIC_URL` (public base URL used in Favilla connect links), or optional pre-seeded admin credentials. For production behind a TLS reverse proxy, set `MANTICE_ALLOW_FRESH_INSTALL=0` after initial setup so `/setup` stays closed and session cookies use `__Host-` + `Secure`.

## External plugins

Install plugins from a repository or connect a running server in **Providers → Plugins**.
See [External Plugins](docs/PLUGINS.md) for the protocol and publishing guide.
Start with the [two-command plugin template](examples/plugin-template/README.md).

## Documentation

- [Admin Resource Lifecycle](docs/admin-resource-lifecycle.md)
- [Client Error Contract](docs/client-error-contract.md)
- [Modality Bridge](docs/modality-bridge.md)
- [Model Cards](docs/model-cards.md)
- [Session Failover Contract](docs/session-failover-contract.md)
- [Security Policy](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

## License

MIT. See [LICENSE](LICENSE).
