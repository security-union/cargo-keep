# cargo-keep

[![crates.io](https://img.shields.io/crates/v/cargo-keep.svg)](https://crates.io/crates/cargo-keep)
[![license](https://img.shields.io/crates/l/cargo-keep.svg)](#license)

**Cargo never cleans `target/`. cargo-keep does, and the next build stays warm.**

cargo-keep is a Cargo subcommand that frees disk space in Rust `target/` directories without a full `cargo clean`. It works on one project or on every project on the machine.

```console
$ cargo keep status ~/Documents/videocall-rs/target
     SIZE      KEEPS      FREES     VARIANTS  TARGET
214.0 GiB   50.2 GiB  163.8 GiB  18528/29510  ~/Documents/videocall-rs/target
```

That is a real workspace after 19 days of work. Of its 214 GiB, 163.8 GiB are builds that newer builds have replaced. cargo-keep removes those and keeps the ones in use.

## Quick start

```sh
cargo install --locked cargo-keep

cargo keep status          # every target/ on the machine: size and what can go
cd my-project
cargo keep tidy            # preview
cargo keep tidy --apply    # reclaim the space
```

There is nothing to configure. cargo-keep has no dependencies, so it installs in seconds.

## Why the Rust target directory gets so large

Every time a crate is built under a different configuration (other features, another profile, a dependency that changed), Cargo writes a new copy next to the old one and stops looking at the old one. Nothing removes it. In the workspace above, one crate had been built 486 different ways.

Age-based cleanup misses this. Everything in that directory was less than 19 days old, so a "delete what is older than 30 days" rule frees nothing there.

## What it does

- **Finds every target directory.** `status` reports each one with its size on disk and what it can give back.
- **Keeps the builds in use.** For each crate target it keeps the newest four variants, plus anything built in the last 24 hours. After a `tidy`, `cargo build` finds them fresh and recompiles nothing.
- **Removes each superseded build completely.** A variant goes as one unit: its files in `deps/`, `.fingerprint/`, `build/` and `incremental/`. No orphans are left behind.
- **Tells `check` from `build`.** `cargo check` output and `cargo build` output are kept side by side, so rust-analyzer and the terminal do not push each other out.
- **Reports real numbers.** Cargo hard-links files between directories. cargo-keep counts a file as freed only when every link to it goes, so `FREES` is what the disk gets back.
- **Scans fast.** Sixteen target directories holding 278 GiB take 43 seconds.

## Safe by default

- `tidy` is a dry run until `--apply` is given.
- It takes Cargo's own lock files before it touches a directory. A directory with a build in progress is skipped.
- Final binaries, such as `target/debug/my-app`, stay where they are.
- It works only inside the directory it scanned.
- Everything it removes is something Cargo can build again. If a removed variant is needed later, Cargo rebuilds that one crate.

## Commands

| Command | What it does | Default path |
|---|---|---|
| `cargo keep status [PATH]...` | Reports sizes and what the rule frees. Read-only. | Home directory |
| `cargo keep tidy [PATH]...` | Shows what would be removed. | Current directory |
| `cargo keep tidy --apply [PATH]...` | Removes it. | Current directory |

| Option | Meaning | Default |
|---|---|---|
| `-k`, `--keep <N>` | Newest variants to keep per crate target | 4 |
| `--grace <HOURS>` | Builds newer than this always stay | 24 |
| `--groups` | List the crate targets holding the most | off |

`VARIANTS` in the report is superseded over total.

## cargo-keep vs cargo clean, cargo-sweep and kondo

| Tool | Removes | Next build |
|---|---|---|
| `cargo clean` | The whole `target/` | Starts from zero |
| [cargo-sweep](https://github.com/holmgr/cargo-sweep) | Builds older than a number of days, or from other toolchains | Warm |
| [cargo-clean-all](https://github.com/dnlmlr/cargo-clean-all) | The whole `target/` of every project that matches a filter | Starts from zero |
| [kondo](https://github.com/tbillington/kondo) | The whole `target/` of chosen projects | Starts from zero |
| cargo-keep | Superseded variants of each crate, whatever their age | Warm |

## Requirements

Rust 1.89 or newer on a Unix system. cargo-keep is developed on macOS.

## Development

```sh
nix-shell --run "cargo test"
nix-build release.nix -A cargo-keep
```

## License

MIT or Apache-2.0, at your option.
