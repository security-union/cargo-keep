//! The compiler wrapper. Cargo runs `cargo-keep <rustc> <arguments>` instead
//! of `<rustc> <arguments>` once `cargo keep init` has set `rustc-wrapper`.
//!
//! The wrapper's job is to hand over to rustc. On the way it checks whether
//! the build belongs to an enabled project, and if a tidy has not been
//! checked for lately it starts one in the background. Nothing here may stop
//! a build: every failure falls through to running rustc.

use std::env;
use std::fs::OpenOptions;
use std::io::ErrorKind;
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
    if !claim_check(&target_root.join(CHECK_FILE)) {
        return;
    }
    start_detached(&["tidy".as_ref(), "--auto".as_ref(), target_root.as_os_str()]);
}

/// True for exactly one of the rustc calls that ask at about the same time,
/// when no check has been started in the last [`CHECK_EVERY`].
///
/// Cargo runs several rustc calls of one build in parallel, so looking at
/// the file and then writing it would let two of them start a tidy each.
/// A missing file is claimed by whoever creates it. An existing one is
/// claimed under an exclusive lock: the first caller to hold it sees the old
/// time and writes a new one, every later caller sees the new time. A caller
/// that finds the file locked leaves the check to the one holding it. Any
/// error means no claim, so the build goes on without a tidy.
fn claim_check(check_file: &Path) -> bool {
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(check_file)
    {
        Ok(_) => return true,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(_) => return false,
    }
    let Ok(file) = OpenOptions::new().write(true).open(check_file) else {
        return false;
    };
    if file.try_lock().is_err() {
        return false;
    }
    let checked_lately = file
        .metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < CHECK_EVERY);
    !checked_lately && file.set_modified(SystemTime::now()).is_ok()
}

/// Starts `cargo-keep <arguments>` as a process of its own that outlives
/// this one. Its output goes nowhere, so nothing waits on it.
pub fn start_detached<S: AsRef<std::ffi::OsStr>>(arguments: &[S]) {
    let Ok(executable) = env::current_exe() else {
        return;
    };
    let mut command = detached_command(executable);
    command.args(arguments).env(DETACHED_VARIABLE, "1");
    let _ = command.spawn();
}

unsafe extern "C" {
    fn close(descriptor: i32) -> i32;
}

/// A command whose process keeps nothing of ours but the environment.
///
/// Its standard streams are `/dev/null`, and every other file descriptor this
/// process holds is closed in it before it starts. A rustc wrapper can hold
/// descriptors that are not its own: Cargo's jobserver pipe, and on macOS,
/// where Cargo cannot create a pipe and mark it close-on-exec in one step,
/// the output pipe of another rustc call that Cargo started at the same
/// moment. Cargo reads that pipe until every writer has closed it. A
/// background tidy that kept it open while waiting for the build's lock
/// would wait for Cargo while Cargo waited for it.
fn detached_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let inherited = open_descriptors_above_standard_streams();
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    // SAFETY: the closure runs in the child between fork and exec, where only
    // async-signal-safe calls are allowed. It calls only close(2) and reads a
    // list made before the fork. A descriptor in the list that is already
    // gone makes close fail with EBADF, which is ignored.
    unsafe {
        command.pre_exec(move || {
            for &descriptor in &inherited {
                close(descriptor);
            }
            Ok(())
        });
    }
    command
}

/// The descriptors this process has open, other than 0, 1 and 2. The wrapper
/// runs on one thread, so the list is still right when the child is forked.
fn open_descriptors_above_standard_streams() -> Vec<i32> {
    let listing = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    std::fs::read_dir(listing)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&descriptor| descriptor > 2)
        .collect()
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

    fn scratch_directory(name: &str) -> PathBuf {
        let directory = env::temp_dir().join(format!("cargo-keep-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    /// Claims the check from many threads at once and counts the winners.
    fn racing_claims(check_file: &Path) -> usize {
        let barrier = std::sync::Barrier::new(16);
        std::thread::scope(|scope| {
            let claims: Vec<_> = (0..16)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        claim_check(check_file)
                    })
                })
                .collect();
            claims
                .into_iter()
                .map(|claim| claim.join().unwrap())
                .filter(|claimed| *claimed)
                .count()
        })
    }

    #[test]
    fn one_of_many_parallel_rustc_calls_claims_a_missing_check() {
        let directory = scratch_directory("claim-missing");
        let check_file = directory.join(CHECK_FILE);
        let winners = racing_claims(&check_file);
        let claimed_again = claim_check(&check_file);
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(winners, 1);
        assert!(!claimed_again, "a fresh check was claimed again");
    }

    #[test]
    fn one_of_many_parallel_rustc_calls_claims_a_stale_check() {
        let directory = scratch_directory("claim-stale");
        let check_file = directory.join(CHECK_FILE);
        std::fs::File::create(&check_file)
            .unwrap()
            .set_modified(SystemTime::now() - CHECK_EVERY - Duration::from_secs(60))
            .unwrap();
        let winners = racing_claims(&check_file);
        let claimed_again = claim_check(&check_file);
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(winners, 1);
        assert!(!claimed_again, "a fresh check was claimed again");
    }

    #[test]
    fn a_check_that_cannot_be_written_is_not_claimed() {
        assert!(!claim_check(Path::new(
            "/nonexistent-cargo-keep/.cargo-keep-check"
        )));
    }

    unsafe extern "C" {
        fn dup2(descriptor: i32, copy: i32) -> i32;
    }

    /// The descriptor numbers that a child started by `command` has open.
    fn descriptors_seen_by(mut command: Command) -> Vec<i32> {
        let output = command
            .args(["-c", "ls /dev/fd"])
            .stdout(Stdio::piped())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .filter_map(|name| name.parse().ok())
            .collect()
    }

    #[test]
    fn a_detached_process_inherits_no_descriptors_of_the_wrapper() {
        use std::os::fd::AsRawFd;
        let directory = scratch_directory("descriptors");
        let file = std::fs::File::create(directory.join("held-open")).unwrap();
        // A copy made by dup2(2) is not close-on-exec, like a pipe that Cargo
        // had not yet marked when it started the wrapper. The number is high
        // so that the child's own `ls` does not reuse it.
        let inheritable = 250;
        // SAFETY: dup2 copies a descriptor this test owns to a number that
        // nothing else in the test binary uses.
        assert_eq!(unsafe { dup2(file.as_raw_fd(), inheritable) }, inheritable);
        let seen_by_a_plain_child = descriptors_seen_by(Command::new("/bin/sh"));
        let seen_by_a_detached_child = descriptors_seen_by(detached_command("/bin/sh"));
        // SAFETY: closes the copy made above, which nothing else uses.
        unsafe { close(inheritable) };
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(
            seen_by_a_plain_child.contains(&inheritable),
            "the test is broken: a plain child did not inherit descriptor {inheritable}"
        );
        assert!(
            !seen_by_a_detached_child.contains(&inheritable),
            "the detached child kept descriptor {inheritable}: {seen_by_a_detached_child:?}"
        );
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
