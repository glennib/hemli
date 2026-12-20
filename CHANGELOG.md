# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0](https://github.com/glennib/hemli/compare/v0.2.2...v0.3.0) - 2026-12-20

### Fixed

- [**breaking**] split --source-cmd into arguments like a shell
- apply a changed --ttl from get to the cached secret
- fetch again when get is given a different source
- reject TTLs that are zero, negative or too large

### Other

- say that hemli runs a stored source command without checking it

## [0.2.2](https://github.com/glennib/hemli/compare/v0.2.1...v0.2.2) - 2026-12-15

### Added

- log why `get` fetches, and where its source and TTL come from

### Fixed

- keep ANSI colour codes out of logs written to a pipe or file

## [0.2.1](https://github.com/glennib/hemli/compare/v0.2.0...v0.2.1) - 2026-12-15

### Added

- take the log filter from --log / HEMLI_LOG instead of RUST_LOG
- add --version and a repository link to the help output

### Other

- rewrite the README as an introduction to hemli

## [0.2.0](https://github.com/glennib/hemli/compare/v0.1.7...v0.2.0) - 2026-12-14

hemli no longer stores secrets in the OS keyring.
Cached secrets are now files in the OS cache directory with each value encrypted using
[age](https://age-encryption.org), and only the private key goes in a key store.
On Linux that key store defaults to the kernel keyring, so hemli no longer needs a Secret Service provider
(gnome-keyring, KWallet, KeePassXC) to be running.

### Upgrading

- Secrets cached by 0.1.x are not migrated.
  The first `hemli get` of each secret fetches it again, so pass `--source-sh` or `--source-cmd` that one time.
- 0.2.0 neither reads nor removes what 0.1.x left behind:
  the `hemli:<namespace>` entries in the OS keyring and `~/.local/share/hemli/index.json`.
  Delete them by hand if you want them gone.
- Source commands are now stored in plain text.
  If a source command contains a secret itself, rather than fetching one, move that secret out of the command.

### Changed

- [**breaking**] Each cached secret is a JSON file in `~/.cache/hemli` (Linux),
  `~/Library/Caches/hemli` (macOS) or `%LOCALAPPDATA%\hemli` (Windows).
  The value is age-encrypted; namespace, name, source command and TTL are plain text.
- [**breaking**] On Linux the private key lives in the kernel's per-user keyring by default,
  or in `$XDG_RUNTIME_DIR/hemli/key.txt` where the kernel keyring is unavailable
  (Docker's default seccomp profile blocks it).
  Both are cleared on reboot; afterwards `hemli get` fetches each value again with its stored source command. macOS
  and Windows keep the key in the Keychain or Credential Manager.
- `hemli list` reads the cache directory instead of an index, and prints secrets sorted by namespace and name.
- `hemli list`, `hemli edit` and `hemli delete` work without the private key.
  `hemli inspect` prints the metadata without the value when the value cannot be decrypted.

### Added

- `--key-store` (`HEMLI_KEY_STORE`) chooses where the private key lives: `auto` (default), `kernel`, `runtime`,
  `keyring` or `file`.
- `--key-file` (`HEMLI_KEY_FILE`) uses a key file of your choice. hemli creates it if it does not exist
  and never overwrites it.
- `--cache-dir` (`HEMLI_CACHE_DIR`) moves the cache directory.
- The cache directory carries a `CACHEDIR.TAG`, so `tar`, `borg` and `restic` skip it with `--exclude-caches`.

### Fixed

- On Linux, hemli works without a running Secret Service provider, unless you choose `--key-store keyring`.
- On Windows, large secrets such as a GCP service-account key can be cached.
  0.1.x stored each secret with its metadata as one Credential Manager entry, which holds at most 2560 bytes of UTF-16
  (about 1280 characters); now that entry holds only the key.

### Removed

- The secret index at `~/.local/share/hemli/index.json`.

## [0.1.7](https://github.com/glennib/hemli/compare/v0.1.6...v0.1.7) - 2026-12-14

### Fixed

- name the cause when the OS keyring cannot be reached

### Other

- stop Renovate from updating the cargo-dist release workflow
- upgrade actions/checkout to v7 in hand-written workflows
- upgrade cargo-dist to 0.34.0
- *(deps)* upgrade keyring to 4
- *(deps)* upgrade jiff to 1.1
- *(deps)* upgrade dirs to 7
- *(deps)* bump compatible dependency requirements and lockfile
- Merge pull request #34 from glennib/renovate/serde_json-1.x-lockfile
- *(deps)* update actions/cache action to v6

## [0.1.6](https://github.com/glennib/hemli/compare/v0.1.5...v0.1.6) - 2026-04-16

### Added

- add file locking and atomic writes for index

### Other

- Merge pull request #28 from glennib/renovate/clap_complete-4.x-lockfile
- Merge pull request #29 from glennib/renovate/clap-4.x-lockfile
- upgrade dist

## [0.1.5](https://github.com/glennib/hemli/compare/v0.1.4...v0.1.5) - 2026-03-07

### Other

- update Cargo.lock dependencies

## [0.1.4](https://github.com/glennib/hemli/compare/v0.1.3...v0.1.4) - 2026-03-01

### Other

- update Cargo.lock dependencies

## [0.1.3](https://github.com/glennib/hemli/compare/v0.1.2...v0.1.3) - 2026-02-23

### Added

- accept human-readable durations for --ttl (e.g. 2h, 30m, 1d12h)

### Other

- Merge pull request #13 from glennib/renovate/clap-4.x-lockfile
- Merge pull request #15 from glennib/renovate/anyhow-1.x-lockfile
- Merge pull request #16 from glennib/renovate/jiff-0.x-lockfile
- fmt
- *(deps)* update actions/cache action to v5
- Add renovate.json

## [0.1.2](https://github.com/glennib/hemli/compare/v0.1.1...v0.1.2) - 2026-02-13

### Added

- add completions subcommand for shell completion scripts
- parse environment variables in addition to CLI flags

### Other

- auto-generate CLI help sections in README.md
- add CLAUDE.md
- add long-form help text at cli --help
- update docs with inspect and edit features

## [0.1.1](https://github.com/glennib/hemli/compare/v0.1.0...v0.1.1) - 2026-02-13

### Added

- add edit command with `--ttl`, `--clear-ttl`, `--source-sh`, and `--source-cmd` flags
- add inspect command

## [0.1.0](https://github.com/glennib/hemli/releases/tag/v0.1.0) - 2026-02-13

### Added

- implement CLI with keyring-backed secret caching

### Other

- repo scaffolding
