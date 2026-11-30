# Contributing to Mantice

Thanks for your interest in improving Mantice. This guide covers how to build,
test, and submit changes.

## Design principles

Please keep contributions aligned with what makes Mantice what it is:

1. **No third-party crates.** The gateway compiles with an empty `[dependencies]`
   table and links only the system `libcurl` and `libsqlite3`. Do not add crates
   to `Cargo.toml`. If a task seems to need one, open an issue to discuss first.
2. **One binary, fast startup.** Keep the request path allocation-light and the
   startup free of blocking network calls.
3. **No secrets in the tree.** Credentials come from environment variables or the
   admin API, never from committed files.

## Prerequisites

- Rust 1.85 or newer (edition 2024).
- `libcurl` and `libsqlite3` development headers.
  - Debian or Ubuntu: `sudo apt-get install libcurl4-openssl-dev libsqlite3-dev`
  - macOS: both ship with the system, though the binary links Linux `.so` names
    and is intended to run on Linux. Use `cargo check` locally and build the
    release binary in Docker or on a Linux host.

## Build and verify

```bash
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo build --release --locked   # Linux or Docker
cargo test --locked
```

The CI workflow runs the same steps on every pull request. Changes must be
formatted, clippy-clean, and pass tests before they merge.

## Pull requests

1. Fork the repository and create a topic branch.
2. Make focused commits with clear messages.
3. Add or update tests for behavior changes.
4. Open a pull request describing the motivation and the approach.

## Reporting bugs

Open a GitHub issue with steps to reproduce, the expected result, and the actual
result. For security-sensitive reports, follow [SECURITY.md](SECURITY.md)
instead of opening a public issue.
