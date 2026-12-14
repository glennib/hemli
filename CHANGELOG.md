# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
