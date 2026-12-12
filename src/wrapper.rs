//! The compiler wrapper. Cargo runs `cargo-keep <rustc> <arguments>` instead
//! of `<rustc> <arguments>` once `cargo keep init` has set `rustc-wrapper`.
//!
//! The wrapper's job is to hand over to rustc. On the way it checks whether
//! the build belongs to an enabled project, and if a tidy has not been
//! checked for lately it starts one in the background. Nothing here may stop
//! a build: every failure falls through to running rustc.

use std::env;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, SystemTime};

use crate::setup;

/// Touched in the target directory when the wrapper starts a background
/// check, so the other rustc calls of the same build do not start more.
const CHECK_FILE: &str = ".cargo-keep-check";
const CHECK_EVERY: Duration = Duration::from_secs(10 * 60);

/// What may follow `cargo-keep` when a person, not Cargo, is calling.
const COMMANDS: [&str; 6] = ["keep", "status", "tidy", "init", "uninstall", "help"];

/// Set on the background process so it knows not to detach again.
pub const DETACHED_VARIABLE: &str = "CARGO_KEEP_DETACHED";

/// True when Cargo is calling us as its `rustc-wrapper`.
///
/// The first argument is then a program to run: the compiler, or another
/// tool's `rustc-workspace-wrapper` with the compiler after it. That tool can
/// have any name, so it is recognised by being a path, or by the compiler
/// that follows it.
pub fn is_wrapper_call(arguments: &[String]) -> bool {
    let Some(first) = arguments.first() else {
        return false;
    };
    if first.starts_with('-') || COMMANDS.contains(&first.as_str()) {
        return false;
    }
    first.contains(std::path::MAIN_SEPARATOR)
        || is_compiler(first)
        || arguments.get(1).is_some_and(|second| is_compiler(second))
}

fn is_compiler(program: &str) -> bool {
    let name = Path::new(program)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(name, "rustc" | "clippy-driver")
}

/// Runs the compiler, by replacing this process with it.
pub fn run(arguments: &[String]) -> ExitCode {
    maybe_start_tidy(arguments);

    let mut command = match setup::previous_wrapper() {
        Some(previous) => {
            let mut command = Command::new(previous);
            command.args(arguments);
            command
        }
        None => {
            let mut command = Command::new(&arguments[0]);
            command.args(&arguments[1..]);
            command
        }
    };
    let error = command.exec();
    eprintln!(
        "cargo-keep: cannot run {:?}: {error}",
        command.get_program()
    );
    ExitCode::FAILURE
}

fn maybe_start_tidy(arguments: &[String]) {
    let Some(out_directory) = out_directory(arguments) else {
        return;
    };
    if !belongs_to_enabled_project(&out_directory) {
        return;
    }
    let Some(target_root) = target_root_of(&out_directory) else {
        return;
    };
    let check_file = target_root.join(CHECK_FILE);
    let checked_lately = fs::metadata(&check_file)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < CHECK_EVERY);
    if checked_lately || fs::write(&check_file, b"").is_err() {
        return;
    }
    start_detached(&["tidy".as_ref(), "--auto".as_ref(), target_root.as_os_str()]);
}

/// Starts `cargo-keep <arguments>` as a process of its own that outlives
/// this one. Its output goes nowhere, so nothing waits on it.
pub fn start_detached<S: AsRef<std::ffi::OsStr>>(arguments: &[S]) {
    let Ok(executable) = env::current_exe() else {
        return;
    };
    let _ = Command::new(executable)
        .args(arguments)
        .env(DETACHED_VARIABLE, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}

/// The value of rustc's `--out-dir`, which Cargo always passes.
fn out_directory(arguments: &[String]) -> Option<PathBuf> {
    let mut remaining = arguments.iter();
    while let Some(argument) = remaining.next() {
        if argument == "--out-dir" {
            return remaining.next().map(PathBuf::from);
        }
        if let Some(value) = argument.strip_prefix("--out-dir=") {
            return Some(PathBuf::from(value));
        }
    }
    None
}

fn belongs_to_enabled_project(out_directory: &Path) -> bool {
    let manifest_directory = env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from);
    setup::enabled_projects().iter().any(|project| {
        out_directory.starts_with(project)
            || manifest_directory
                .as_deref()
                .is_some_and(|directory| directory.starts_with(project))
    })
}

/// Cargo puts a `CACHEDIR.TAG` at the top of every target directory.
fn target_root_of(out_directory: &Path) -> Option<PathBuf> {
    out_directory
        .ancestors()
        .take(8)
        .find(|ancestor| ancestor.join("CACHEDIR.TAG").is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(list: &[&str]) -> Vec<String> {
        list.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn recognises_a_compiler_as_first_argument() {
        assert!(is_wrapper_call(&arguments(&["rustc", "-vV"])));
        assert!(is_wrapper_call(&arguments(&[
            "/home/dev/.rustup/toolchains/stable/bin/rustc",
            "--crate-name",
            "demo"
        ])));
        assert!(is_wrapper_call(&arguments(&["/usr/bin/clippy-driver"])));
        assert!(!is_wrapper_call(&arguments(&["keep", "status"])));
        assert!(!is_wrapper_call(&arguments(&["tidy", "--apply"])));
        assert!(!is_wrapper_call(&arguments(&[])));
        // Another tool's workspace wrapper, under any name.
        assert!(is_wrapper_call(&arguments(&[
            "/opt/tools/my-wrapper",
            "/usr/bin/rustc",
            "-vV"
        ])));
        assert!(is_wrapper_call(&arguments(&["my-wrapper", "rustc", "-vV"])));
        assert!(!is_wrapper_call(&arguments(&["status", "/work/rustc"])));
        assert!(!is_wrapper_call(&arguments(&["--help"])));
        assert!(!is_wrapper_call(&arguments(&["frobnicate"])));
    }

    #[test]
    fn finds_the_out_directory_in_both_spellings() {
        assert_eq!(
            out_directory(&arguments(&[
                "rustc",
                "--out-dir",
                "/work/target/debug/deps",
                "-g"
            ])),
            Some(PathBuf::from("/work/target/debug/deps"))
        );
        assert_eq!(
            out_directory(&arguments(&["rustc", "--out-dir=/work/target/debug/deps"])),
            Some(PathBuf::from("/work/target/debug/deps"))
        );
        assert_eq!(out_directory(&arguments(&["rustc", "-vV"])), None);
    }
}
