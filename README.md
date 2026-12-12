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
cargo keep init            # from now on, this project tidies itself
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
- **Works across Cargo versions.** It reads the build layout used up to Cargo 1.99 and the one introduced in Cargo 1.100, including a `target/` that holds both. Builds from a newer Cargo supersede the ones an older Cargo left behind.
- **Scans fast.** Sixteen target directories holding 278 GiB take 43 seconds.

## Safe by default

- `tidy` is a dry run until `--apply` is given.
- It takes Cargo's own lock files before it touches a directory. A directory with a build in progress is skipped.
- Final binaries, such as `target/debug/my-app`, stay where they are.
- It works only inside the directory it scanned.
- Everything it removes is something Cargo can build again. If a removed variant is needed later, Cargo rebuilds that one crate.

## Set it up once

```sh
cd my-project
cargo keep init
```

After `init`, the project stays tidy without anyone running a command. It hooks into the two things a Rust developer already does all day:

- **`cargo build`, `check`, `test`, `run`.** cargo-keep registers itself as Cargo's `rustc-wrapper`. It hands every call straight to rustc and, when a tidy is due, starts one in the background.
- **`git commit`, `checkout`, `merge`.** Three git hooks start the same background tidy.

The tidy runs at most once a day per target directory, in a process of its own. It waits for Cargo's lock, so it never deletes in the middle of a build.

`init` is per project. Other projects on the machine build exactly as before. An existing `rustc-wrapper` such as sccache keeps working: cargo-keep calls it. Existing git hooks keep their content. `cargo keep uninstall` puts everything back the way it was.

Cargo's config points at a small script, `cargo-keep-rustc-wrapper` in the Cargo home, that runs cargo-keep while it is installed and plain rustc (or your previous wrapper) when it is not. Removing the binary never stops a build. To clean up completely, run `cargo keep uninstall` in each project that ran `init` first.

## Settings

The defaults suit most projects. A project that wants its builds around for longer says so in its `Cargo.toml`, where the whole team gets it:

```toml
[workspace.metadata.cargo-keep]
keep = 8             # newest variants kept per crate target
grace = "7 days"     # builds newer than this always stay
every = "12 hours"   # least time between automatic runs
```

`[package.metadata.cargo-keep]` works for a single crate. Times take `minutes`, `hours`, `days`, `weeks` or `months`. `every` also takes `always` and `never`. A setting cargo-keep cannot read stops it from deleting anything in that project.

Each setting can come from four places. The first one that has it wins:

1. A command-line option: `--keep`, `--grace`, `--every`.
2. An environment variable: `CARGO_KEEP_KEEP`, `CARGO_KEEP_GRACE`, `CARGO_KEEP_EVERY`.
3. The table in `Cargo.toml`.
4. The default.

## Commands

| Command | What it does | Default path |
|---|---|---|
| `cargo keep status [PATH]...` | Reports sizes and what the rule frees. Read-only. | Home directory |
| `cargo keep tidy [PATH]...` | Shows what would be removed. | Current directory |
| `cargo keep tidy --apply [PATH]...` | Removes it. | Current directory |
| `cargo keep tidy --auto [PATH]...` | Removes it in the background, when a run is due. | Current directory |
| `cargo keep init` | Turns on automatic tidying for the project. | Current project |
| `cargo keep uninstall` | Turns it off again. | Current project |

| Option | Meaning | Default |
|---|---|---|
| `-k`, `--keep <N>` | Newest variants to keep per crate target | 4 |
| `--grace <TIME>` | Builds newer than this always stay | 24 hours |
| `--every <TIME>` | With `--auto`: least time between runs | 1 day |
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
nix-shell --run "cargo test"               # unit tests
nix-build release.nix -A cargo-keep        # the package
nix-build release.nix -A integration       # integration tests
```

The integration tests boot NixOS virtual machines, one per Cargo build layout (Cargo 1.99.1 and 1.100.1), each with a real rustc, git and sccache. Inside, an ordinary user installs cargo-keep and runs every script in [`tests/integration/scenarios`](tests/integration/scenarios). Because the machine is thrown away afterwards, the scenarios do what nobody would do on a laptop: move the clock forward, fill a disk to the last byte, plant symlinks to outside files among the builds, and tidy `/` as root.

They need Linux, and KVM to be quick. On a Mac, Nix needs a Linux builder to run them.

## License

MIT or Apache-2.0, at your option.
