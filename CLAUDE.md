# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## About

hemli is a secret management CLI tool for local development. It fetches secrets on-demand from external providers via shell commands and caches them as age-encrypted files, keeping the private key in a configurable key store. Written in Rust (edition 2024).

## Build & Development Commands

This project uses `mise` for task orchestration and `cargo nextest` as the test runner.

- **Build:** `cargo build`
- **Format:** `cargo fmt --all` (nightly variant: `cargo +nightly fmt --all`)
- **Lint:** `cargo clippy --all-targets --all-features -- -D warnings`
- **Test (all):** `cargo nextest run --all-targets`
- **Test (single):** `cargo nextest run -E 'test(test_name)'`
- **Test (uses the real OS key stores):** `cargo nextest run -- --ignored`
- **Full CI pipeline:** `mise run ci` (runs format check, clippy, test, build in order)

## Architecture

The codebase follows a three-layer design:

**CLI Layer** (`src/cli.rs`) — Clap-based argument parsing. Six subcommands: `get`, `delete`, `list`, `inspect`, `edit`, `completions`. Global flags `--key-store`, `--key-file` and `--cache-dir` select where the private key and the cache live. The global `--log` flag sets the tracing filter. Several flags support env var fallbacks via clap's `env` attribute: `HEMLI_NAMESPACE`, `HEMLI_NO_STORE`, `HEMLI_FORCE_REFRESH`, `HEMLI_NO_REFRESH`, `HEMLI_KEY_STORE`, `HEMLI_KEY_FILE`, `HEMLI_CACHE_DIR`, `HEMLI_LOG`.

**Command Handlers** (`src/main.rs`) — Business logic for each subcommand:
- `cmd_get`: Load key and check cache → if expired/missing or given a different source, fetch from source command → store in cache (creating the key if needed) → print to stdout
- `cmd_delete`: Remove the cache file
- `cmd_list`: List cached secrets from their plaintext metadata, optionally filter by namespace
- `cmd_inspect`: Print metadata and, if it decrypts, the value as JSON
- `cmd_edit`: Modify metadata (TTL, source command) of a cached secret without re-fetching
- `completions`: Generate shell completion scripts (bash, zsh, fish, elvish, powershell) via `clap_complete`

Only `get` without `--no-store` creates a key. `list`, `edit` and `delete` never need one; `inspect` and `get` treat a missing or different key as "value not cached" and fall back to the stored metadata.

**Storage & Integration Layer:**
- `src/cache.rs` — One JSON file per secret under `<cache dir>/secrets/`, named by a SHA-256 of namespace and name: plaintext namespace, name and `SecretMeta`, plus the value as an armored age ciphertext of `SealedValue` (namespace, name, `created_at`, value), which binds the value to its metadata. A value that fails to decrypt or does not match is returned as `None`, not an error. The cache dir holds a `CACHEDIR.TAG`.
- `src/key.rs` — The age post-quantum identity and the key stores that hold it (`KeyStore`): Linux kernel user keyring (`@u`, via `linux-keyutils`), a file in `$XDG_RUNTIME_DIR`, the OS keystore (via `keyring`), or a file. `auto` picks kernel → runtime on Linux and keyring on macOS/Windows. `load` never writes; `load_or_create` generates a key under a file lock when the store is empty or holds garbage. A user-chosen `--key-file` is never overwritten.
- `src/fsutil.rs` — Private (0700/0600 on Unix) directory creation and atomic file writes.
- `src/source.rs` — Executes external commands via `sh -c` (SourceType::Sh) or direct execution (SourceType::Cmd).
- `src/model.rs` — Data structures: `SecretMeta` (everything about a cached secret except its value: timestamps, source, TTL, `recalculate_expires_at`), `SourceType`.
- `src/error.rs` — Error types via `thiserror`.

## Code Style

- Rust edition 2024 with `rustfmt.toml`: imports use `Item` granularity, `StdExternalCrate` grouping, Unix line endings.
- Clippy warnings are treated as errors (`-D warnings`).

## Logging

Uses `tracing`/`tracing-subscriber` to stderr, filtered by the global `--log` flag or the `HEMLI_LOG` env var (e.g., `HEMLI_LOG=debug hemli get ...`), in `EnvFilter` directive syntax. The default is `error`; `RUST_LOG` is not read.
