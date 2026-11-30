# Security Policy

Mantice sits on the request path for LLM traffic and stores provider credentials,
so we take security reports seriously.

## Reporting a vulnerability

Please do not open a public issue for security problems.

Report privately through GitHub Security Advisories: open the repository's
**Security** tab and choose **Report a vulnerability**. Include:

- A description of the issue and its impact.
- Steps to reproduce or a proof of concept.
- Affected versions or commit hashes.

We aim to acknowledge a report within three business days and to agree on a
disclosure timeline once the issue is confirmed.

## Handling of credentials

- Provider API keys are stored in the SQLite database and are never returned by
  the admin API or embedded in served pages.
- Admin tokens are compared against a SHA-256 digest; the plaintext is never
  persisted.
- Treat the database file and any environment file as secret-bearing assets.

## Supported versions

Mantice is pre-1.0. Security fixes land on the `main` branch and in the next
tagged release. Pin to a commit or tag you have reviewed for production use.
