# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.1.0](https://github.com/security-union/cargo-keep/compare/v1.0.0...v1.1.0) - 2026-12-12

### Added

- cargo-keep reads the build layout introduced in Cargo 1.100 next to the older one, including a target directory that holds both.
- `cargo keep init` turns on automatic tidying for one project through a rustc wrapper and git hooks, and `cargo keep uninstall` turns it off again.
- Automatic mode chains to an existing rustc wrapper such as sccache.
- Builds keep working if the cargo-keep binary is removed while automatic mode is on.
- `cargo keep tidy --auto` removes superseded builds in the background when a run is due.
- The settings `keep`, `grace` and `every` come from options, `CARGO_KEEP_*` variables, or a `[workspace.metadata.cargo-keep]` or `[package.metadata.cargo-keep]` table in `Cargo.toml`.
- Times take `minutes`, `hours`, `days`, `weeks` or `months`, and `every` also takes `always` and `never`.
- The `LICENSE-MIT` and `LICENSE-APACHE` files ship in the crate.
- Integration tests run the real binary against real Cargo builds, in NixOS virtual machines on Linux and on the host on macOS.

### Changed

- A kept build now keeps the builds it was made from, so tidy plans a whole target directory at once.
- Tidy skips the whole target directory while a build runs in any of its profile directories.

### Fixed

- Version 1.0.0 saw no builds in target directories written by Cargo 1.100.
- Walking from `/` no longer crawls system paths such as `/nix`, `/proc` and `/sys`.
- `--grace 0` no longer protects builds from the same second.

## [1.0.0](https://github.com/security-union/cargo-keep/releases/tag/v1.0.0) - 2026-12-12

### Other

- Give the release job read access to pull requests
- Prepare 1.0.0: release-plz workflow, edition 2024, README for users
- Add cargo-keep: keep the newest build variants, drop the superseded ones
