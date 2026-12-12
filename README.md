# cargo-keep

Cargo never deletes anything from `target/`. cargo-keep does: for each crate it keeps the newest few builds and removes the ones they replaced.

Every time a crate is built under a different configuration (other features, another profile, a dependency that changed), Cargo writes a new copy next to the old one and stops looking at the old one. Nobody removes it. On one active workspace, a single `target/` reached 214 GiB in 19 days, and one crate had been built 486 different ways.

## Install

It is not on crates.io yet. From a checkout:

```sh
cargo install --path .
```

It needs Rust 1.89 or newer and a Unix system. It has only been run on macOS.

## Usage

Start with `status`. It only reads.

```console
$ cargo keep status ~/Documents/videocall-rs/target
     SIZE      KEEPS      FREES     VARIANTS  TARGET
214.0 GiB   50.2 GiB  163.8 GiB  18528/29510  ~/Documents/videocall-rs/target
```

`VARIANTS` is superseded over total. With no path, `status` looks under your home directory.

Then `tidy`, from inside a project. It is a dry run until you add `--apply`.

```sh
cargo keep tidy            # shows what would go
cargo keep tidy --apply    # deletes it
```

Add `--groups` to either command to see which crates hold the most.

## The rule

A variant is one build of one crate under one exact configuration. Cargo gives it a hash, and that hash is in the name of everything the build produced.

Variants that replace each other form a group: same package, same target, same kind of build. In each group cargo-keep keeps the newest four, plus anything built in the last 24 hours. The rest are superseded.

A superseded variant goes as a whole: its files in `deps/`, `.fingerprint/`, `build/` and `incremental/`. `cargo check` output is grouped apart from `cargo build` output, so switching between the two does not push live builds out.

The rule itself is about fifteen lines in [`src/policy.rs`](src/policy.rs).

## Options

| Flag | Meaning | Default |
|---|---|---|
| `-k`, `--keep <N>` | Newest variants to keep in each group | 4 |
| `--grace <HOURS>` | Never touch builds newer than this | 24 |
| `--groups` | List the crates with the most to free | off |
| `--apply` | With `tidy`: delete for real | off |

## What it leaves alone

- A directory where a build is running. cargo-keep takes Cargo's own lock files first, and skips the directory if Cargo holds them.
- Final binaries, such as `target/debug/my-app`.
- Anything outside the profile directory it scanned.

Everything it deletes is something Cargo can build again.

## Limits

Newest means newest built. Cargo does not record when it reuses a build, so cargo-keep cannot know either. An old variant that is still in use can therefore be removed. The cost is one rebuild of that crate, and then it is the newest.

Cargo treats the layout of its build directory as internal, and it changed in Cargo 1.100. cargo-keep reads the layout used up to 1.99.

Not implemented yet:

- Settings are flags only. There is no config file.
- Nothing runs it for you.
- It does not remove a whole `target/` from a project that went idle.
- There is no size budget.

## Other tools

- `cargo clean` removes the whole `target/`.
- [cargo-sweep](https://github.com/holmgr/cargo-sweep) removes builds by age or by toolchain. Its README says it is unmaintained.
- [kondo](https://github.com/tbillington/kondo) removes whole build directories from old projects, in many languages.
- Cargo cleans its own download cache in `~/.cargo` since 1.88. Cleaning `target/` is tracked in [rust-lang/cargo#5026](https://github.com/rust-lang/cargo/issues/5026).

## Development

```sh
nix-shell --run "cargo test"
nix-build release.nix -A cargo-keep
```

## License

MIT or Apache-2.0, at your option.
