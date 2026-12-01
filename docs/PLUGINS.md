# External plugins

Add plugin servers from **Providers → Plugins**. **Add Repo** browses a versioned catalogue. **Connect Server** connects a running HTTP service directly. After installation, choose the plugin's provider type in **Add a provider**, sign in if prompted, and add discovered models to routing.

## Repository manifest

Serve `mantice-repo.json` over HTTP(S). A directory URL resolves to `mantice-repo.json` beneath it. The repository document has a 2 MiB limit. IDs match `[a-z0-9][a-z0-9_-]{0,63}` and must be unique within their respective lists.

```json
{
  "schemaVersion": 1,
  "id": "example",
  "name": "Example Plugins",
  "description": "Provider catalogue",
  "homepage": "https://plugins.example.com/",
  "plugins": [{
    "id": "echo",
    "name": "Echo",
    "version": "1.0.0",
    "description": "Echoes a text request",
    "icon": "",
    "capabilities": ["models", "execute"],
    "providerTypes": [{
      "id": "example_echo",
      "name": "Echo",
      "authMode": "none",
      "supportsShapes": ["openai_chat"]
    }],
    "runtime": { "remoteUrl": "https://echo.example.com" }
  }]
}
```

A runtime can declare any combination of:

| Field | Value |
| --- | --- |
| `remoteUrl` | HTTP(S) base URL of a running plugin server. |
| `binaries` | Platform keys (`linux-x86_64`, `linux-aarch64`, `macos-aarch64`, `macos-x86_64`) mapped to `{ "url": "…", "sha256": "…", "entry": "…" }`. The SHA-256 is 64 hex digits over the downloaded bytes. `entry` is required for `.tar.gz` or `.tgz`; omit for a standalone executable. Archives use ustar with relative regular files and directories only. |
| `oci` | `{ "image": "ghcr.io/owner/plugin:version" }`. Run the image separately and connect its URL. Mantice does not need a Docker socket. |

Mantice verifies the digest before running a binary, extracts it into its own working directory, and starts it on loopback with `HOST`, `PORT`, `MANTICE_PLUGIN_SECRET`, and `MANTICE_PLUGIN_DATA_DIR`. Data lives in `<MANTICE_DATA_DIR>/plugins/<id>/data`, defaulting to the database's parent directory when `MANTICE_DATA_DIR` is unset. Disable and restart preserve data; uninstall deletes it. A native plugin runs with the gateway user's permissions: install binaries only from publishers you trust. Use an isolated remote service when you need a separate trust boundary. For remote services, use HTTPS on public networks and configure a strong token.

A repository page can link to `/providers?addRepo=<percent-encoded-repository-url>` on the gateway. The link opens a prefilled dialog and fetches nothing until the operator selects Add. The link also survives first-run setup. Repository and artifact downloads require public addresses at every redirect hop. Set `MANTICE_ALLOW_LOCAL_PLUGIN_REPOS=1` only for local development. This restriction does not apply to a directly connected plugin server.

Subscriptions and installed plugins are independent. Refreshing or removing a subscription does not change installed code. Provider accounts carry an immutable `plugin_id`; uninstalling the owner disables its accounts and clears their credentials. Legacy external accounts without an owner must be recreated and reauthenticated.

## Plugin Server Protocol v1

The server manifest contains `protocolVersion: 1`, `id`, `name`, `version`, `description`, `icon`, `capabilities`, and `providerTypes` as above, without `runtime`. The installed server's manifest determines the provider types and must return the expected plugin ID. An optional provider type `baseUrl` supplies the default provider setting. Supported shape IDs are `openai_chat`, `openai_responses`, `anthropic_messages`, `openai_images`, and `openai_images_edit`. `authMode` is `none` (default), `credential` (operator-provided credential), or `interactive` (plugin-managed sign-in).

Mantice sends the configured secret in `X-Mantice-Plugin-Secret`. Remote requests also send `Authorization: Bearer <token>` if configured. Except for SSE and assets, return JSON with `Content-Type: application/json`. Use non-2xx HTTP status codes for errors, with `{"error":{"message":"…"}}` where applicable. Do not return secrets in messages, URLs, manifest metadata, or discovery output.

| Method and path | Request and response |
| --- | --- |
| `GET /healthz` | Return 2xx when ready. |
| `GET /v1/manifest` | Return the server manifest. |
| `POST /v1/models` | Account object in; return `{"models":[{"id":"model-id"}]}`. Model objects may include `reasoning` metadata. |
| `POST /v1/auth/refresh` | Account object in; return `{"credentials":{…}}`. Include Unix `expires_at` (seconds) in expiring credentials to trigger refresh. |
| `POST /v1/auth/start` | Account identity in; return the flow described below. |
| `GET /v1/auth/status` | Read `providerId` and `flowId` from the query; return pending or completion status. |
| `POST /v1/auth/callback` | Account identity plus `flowId` and a `fields` object; return completion status. |
| `GET /v1/quotas` | Return plugin quota data, for example `{"quotas":[]}`. |
| `POST /v1/execute` | Execution envelope in; return the requested client protocol, JSON or SSE. |
| `ANY /v1/admin/<subpath>` | Optional authenticated plugin-specific operations. Mantice does not forward upstream redirects. |
| `GET /v1/ui/<asset>` | Optional public JS, CSS, font, or image asset. Use simple relative paths; Mantice serves them at `/ui/ext/<id>/<asset>` with a controlled content type. Do not put secrets in assets. |

The account object is `{"providerId":"echo-account","providerType":"example_echo","baseUrl":"plugin://example_echo","credentials":{}}`. Mantice stores credentials with the provider and sends them only to the owning server. The execution envelope extends the account object with `model` (upstream model), `shape`, `stream` (boolean), `config` (provider settings without credentials), and `request` (the client-protocol body with its routed model). When available, `sessionKey` is an opaque 64-digit hexadecimal affinity key, stable for this conversation and gateway caller. Mantice also sends `X-Mantice-Shape` and `X-Mantice-Stream`. With `stream: false`, return a buffered response in the requested shape. With `stream: true`, send `text/event-stream` incrementally and emit the shape's terminal event (`[DONE]`, `response.completed`, or `message_stop`, for example). Mantice relays events without waiting for the whole response.

For a multipart `openai_images_edit` request, `request.images` is an ordered array of `{ "filename": "input.png", "content_type": "image/png", "b64_json": "…" }` objects and `request.mask`, if present, is one such object. Other multipart fields are strings, except that `request.model` is replaced with the routed model. JSON image edit bodies keep their JSON shape.

For browser sign-in, `auth/start` returns `{"status":"pending","mode":"form","flowId":"…"}` and mode-specific fields. Bind flows to a provider, expire them, and make callback completion single-use.

| `mode` | Extra fields |
| --- | --- |
| `redirect` | `authorizeUrl`. The external flow completes at a callback managed by the plugin; the UI polls status. |
| `device` | `userCode`, `verificationUrl`. The UI displays the code and polls status. |
| `form` | `fields`: entries with `name`, `label`, `type` (`text`, `password`, `email`, or `url`), and optional `required`. Mantice sends submitted values to the callback. |
| `native` | `instructions`. The plugin drives local/native sign-in; the UI polls status. |

Polling flows may return `pollInterval` and `expiresIn` in seconds. Return `{"status":"connected","providerId":"echo-account","credentials":{…}}` from callback or status to persist credentials for that provider. Mantice strips `credentials` from the response to the browser. Flow errors may use `expired`, `denied`, or `error` and a `message`.

## Publish a plugin

Start with the [two-command template](../examples/plugin-template/README.md). Use GitHub Pages for the catalogue and landing page, GitHub Releases for hashed native archives, and GHCR for the image. Codeberg Pages and Cloudflare Pages can host the same generated `dist/` output. Run a remote server or image on Fly.io, Railway, Render, or your VPS. For a container next to Mantice, attach it to the shared Docker network and connect using its service name. Environment variable `MANTICE_PLUGIN_SECRET` in the template enables server-side token verification.

To propose a listing for a community `plugins-directory.json`, submit a PR adding an entry with `id`, `name`, `description`, `homepage`, and `repoUrl` (the public manifest URL) to its `repositories` array. The directory indexes repositories, not individual executable artifacts:

```json
{
  "schemaVersion": 1,
  "repositories": [{
    "id": "example",
    "name": "Example Plugins",
    "description": "Provider catalogue",
    "homepage": "https://plugins.example.com/",
    "repoUrl": "https://plugins.example.com/mantice-repo.json"
  }]
}
```
