# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.1](https://github.com/security-union/cargo-keep/compare/v1.0.0...v1.0.1) - 2026-12-12

### Other

- Start one automatic tidy per build, and run one at a time
- Add the MIT and Apache-2.0 license texts
- Keep builds working after cargo-keep is removed
- Accept another tool's workspace wrapper, and say to uninstall first
- Make --grace 0 protect nothing, and read the clock after the lock
- Fix a unit test that assumed /usr exists
- Automatic mode, Cargo 1.100 layout, and NixOS integration tests

## [1.0.0](https://github.com/security-union/cargo-keep/releases/tag/v1.0.0) - 2026-12-12

### Other

- Give the release job read access to pull requests
- Prepare 1.0.0: release-plz workflow, edition 2024, README for users
- Add cargo-keep: keep the newest build variants, drop the superseded ones
