//! `cargo keep init` and `cargo keep uninstall`: switch automatic tidying on
//! or off for one project.
//!
//! Three things are touched, and each edit is marked so it can be undone:
//!
//! - git hooks in the project's hooks directory,
//! - the `rustc-wrapper` line in Cargo's user config,
//! - cargo-keep's own list of enabled projects.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const HOOK_NAMES: [&str; 3] = ["post-commit", "post-checkout", "post-merge"];
const HOOK_BEGIN: &str = "# >>> cargo-keep >>>";
const HOOK_END: &str = "# <<< cargo-keep <<<";

/// The script Cargo is told to use as `rustc-wrapper`, next to its config.
const SCRIPT_NAME: &str = "cargo-keep-rustc-wrapper";

/// Ends every line cargo-keep adds to Cargo's config.
const CONFIG_MARK: &str = "# cargo-keep";
/// Starts a line that holds the user's own setting while ours is active.
const CONFIG_SAVED: &str = "# cargo-keep-saved: ";

/// `$XDG_CONFIG_HOME/cargo-keep`, or `~/.config/cargo-keep`.
pub fn config_directory() -> Option<PathBuf> {
    let base = match env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        Some(directory) => PathBuf::from(directory),
        None => PathBuf::from(env::var_os("HOME")?).join(".config"),
    };
    Some(base.join("cargo-keep"))
}

/// `$CARGO_HOME`, or `~/.cargo`.
fn cargo_home() -> Option<PathBuf> {
    match env::var_os("CARGO_HOME").filter(|value| !value.is_empty()) {
        Some(directory) => Some(PathBuf::from(directory)),
        None => Some(PathBuf::from(env::var_os("HOME")?).join(".cargo")),
    }
}

/// Projects that ran `cargo keep init`, one absolute path per line.
pub fn enabled_projects() -> Vec<PathBuf> {
    let Some(directory) = config_directory() else {
        return Vec::new();
    };
    fs::read_to_string(directory.join("projects"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(PathBuf::from)
        .collect()
}

/// The `rustc-wrapper` that was configured before `init`, if any. The
/// cargo-keep wrapper hands over to it, so sccache keeps working.
pub fn previous_wrapper() -> Option<String> {
    let text = fs::read_to_string(config_directory()?.join("wrapper")).ok()?;
    let command = text.trim();
    (!command.is_empty()).then(|| command.to_string())
}

pub fn init() -> Result<(), String> {
    let executable = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|error| format!("cannot find the cargo-keep executable: {error}"))?;
    let executable = executable.to_string_lossy().into_owned();
    let project = project_root()?;

    match hooks_directory(&project) {
        HooksDirectory::Private(directory) => {
            fs::create_dir_all(&directory)
                .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
            let mut installed = Vec::new();
            for name in HOOK_NAMES {
                let path = directory.join(name);
                let existing = fs::read_to_string(&path).ok();
                match add_hook_block(existing.as_deref(), &executable) {
                    Ok(text) => {
                        write_executable(&path, &text)?;
                        installed.push(name);
                    }
                    Err(reason) => println!("  git hook     {name} left alone: {reason}"),
                }
            }
            println!(
                "  git hooks    {}  (in {})",
                installed.join(", "),
                directory.display()
            );
        }
        HooksDirectory::Tracked(directory) => println!(
            "  git hooks    not installed: {} is part of the repository. Add this line to the \
             hooks there:\n               \"{executable}\" tidy --auto",
            directory.display()
        ),
        HooksDirectory::NotARepository => {
            println!("  git hooks    not installed: this is not a git repository")
        }
    }

    let cargo_home = cargo_home().ok_or("cannot find Cargo's home directory: HOME is not set")?;
    let config_path = cargo_home.join("config.toml");
    let script_path = cargo_home.join(SCRIPT_NAME);
    let script = script_path.to_string_lossy().into_owned();
    let config = fs::read_to_string(&config_path).unwrap_or_default();
    let edit = add_wrapper(&config, &script).map_err(|reason| {
        format!(
            "{}: {reason}. Set `build.rustc-wrapper` to \"{executable}\" by hand.",
            config_path.display()
        )
    })?;
    let directory = config_directory().ok_or("HOME is not set")?;
    fs::create_dir_all(&directory)
        .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    match edit.previous_wrapper {
        Some(previous) if !previous.contains("cargo-keep") => {
            write_file(&directory.join("wrapper"), &format!("{previous}\n"))?;
            println!("  chained to   {previous}");
        }
        _ => {}
    }
    // The script goes in before the config that names it.
    write_executable(
        &script_path,
        &wrapper_script(&executable, previous_wrapper().as_deref()),
    )?;
    write_file(&config_path, &edit.text)?;
    println!(
        "  wrapper      rustc-wrapper = cargo-keep  (in {})",
        config_path.display()
    );
    let mut projects = enabled_projects();
    if !projects.contains(&project) {
        projects.push(project.clone());
    }
    write_projects(&directory, &projects)?;
    println!("  project      {} enabled", project.display());

    if env::var_os("RUSTC_WRAPPER").is_some() {
        println!(
            "note: RUSTC_WRAPPER is set in this shell and takes priority over Cargo's config, \
             so builds started here skip cargo-keep."
        );
    }
    println!("cargo-keep now tidies this project's target directories on its own.");
    println!(
        "To remove cargo-keep, run `cargo keep uninstall` in this project first. Builds keep \
         working either way."
    );
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    let project = project_root()?;

    if let HooksDirectory::Private(directory) = hooks_directory(&project) {
        for name in HOOK_NAMES {
            let path = directory.join(name);
            let Ok(existing) = fs::read_to_string(&path) else {
                continue;
            };
            if !existing.contains(HOOK_BEGIN) {
                continue;
            }
            match remove_hook_block(&existing) {
                Some(text) => write_executable(&path, &text)?,
                None => fs::remove_file(&path)
                    .map_err(|error| format!("cannot remove {}: {error}", path.display()))?,
            }
        }
        println!("  git hooks    removed  (in {})", directory.display());
    }

    let Some(directory) = config_directory() else {
        return Err("HOME is not set".to_string());
    };
    let mut projects = enabled_projects();
    projects.retain(|enabled| enabled != &project);
    write_projects(&directory, &projects)?;
    println!("  project      {} disabled", project.display());

    if projects.is_empty() {
        let cargo_home = cargo_home().ok_or("HOME is not set")?;
        let config_path = cargo_home.join("config.toml");
        if let Ok(config) = fs::read_to_string(&config_path) {
            write_file(&config_path, &remove_wrapper(&config))?;
            println!("  wrapper      removed  (in {})", config_path.display());
        }
        let _ = fs::remove_file(cargo_home.join(SCRIPT_NAME));
        let _ = fs::remove_file(directory.join("wrapper"));
    } else {
        println!(
            "  wrapper      kept: {} other project(s) still use it",
            projects.len()
        );
    }
    Ok(())
}

/// The `rustc-wrapper` script. It runs cargo-keep while that is installed,
/// and otherwise the wrapper that was there before, or the compiler itself,
/// so that removing cargo-keep never stops a build.
fn wrapper_script(executable: &str, previous: Option<&str>) -> String {
    let executable = shell_quote(executable);
    let fallback = previous.map_or_else(String::new, |previous| {
        let previous = shell_quote(previous);
        format!("if command -v {previous} >/dev/null 2>&1; then exec {previous} \"$@\"; fi\n")
    });
    format!(
        "#!/bin/sh\n# Written by cargo keep init. Cargo runs this in place of rustc.\n\
         if [ -x {executable} ]; then exec {executable} \"$@\"; fi\n\
         {fallback}exec \"$@\"\n"
    )
}

/// One word for the shell, whatever characters are in it.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn write_projects(directory: &Path, projects: &[PathBuf]) -> Result<(), String> {
    let mut text = String::new();
    for project in projects {
        text.push_str(&project.to_string_lossy());
        text.push('\n');
    }
    fs::create_dir_all(directory)
        .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    write_file(&directory.join("projects"), &text)
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn write_executable(path: &Path, text: &str) -> Result<(), String> {
    write_file(path, text)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|error| format!("cannot make {} executable: {error}", path.display()))
}

/// The top of the git work tree, or the current directory outside git.
fn project_root() -> Result<PathBuf, String> {
    let current = env::current_dir()
        .map_err(|error| format!("cannot read the current directory: {error}"))?;
    let root = git(&current, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
        .unwrap_or(current);
    fs::canonicalize(&root).map_err(|error| format!("cannot resolve {}: {error}", root.display()))
}

enum HooksDirectory {
    /// Inside `.git`, or wherever `core.hooksPath` points outside the work tree.
    Private(PathBuf),
    /// Inside the work tree, so its files are shared through commits.
    Tracked(PathBuf),
    NotARepository,
}

fn hooks_directory(project: &Path) -> HooksDirectory {
    let Some(answer) = git(project, &["rev-parse", "--git-path", "hooks"]) else {
        return HooksDirectory::NotARepository;
    };
    let directory = project.join(answer);
    let inside_git_directory = directory
        .components()
        .any(|component| component.as_os_str() == ".git");
    if directory.starts_with(project) && !inside_git_directory {
        HooksDirectory::Tracked(directory)
    } else {
        HooksDirectory::Private(directory)
    }
}

fn git(directory: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let answer = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!answer.is_empty()).then_some(answer)
}

fn hook_block(executable: &str) -> String {
    format!(
        "{HOOK_BEGIN}\n[ -x \"{executable}\" ] && \"{executable}\" tidy --auto >/dev/null 2>&1 || true\n{HOOK_END}\n"
    )
}

/// The hook file's new contents with the cargo-keep block added or refreshed.
/// Whatever the hook already does stays, and runs first.
fn add_hook_block(existing: Option<&str>, executable: &str) -> Result<String, String> {
    let block = hook_block(executable);
    let Some(existing) = existing else {
        return Ok(format!("#!/bin/sh\n{block}"));
    };
    if existing.contains(HOOK_BEGIN) {
        let without = remove_hook_block(existing).unwrap_or_else(|| "#!/bin/sh\n".to_string());
        return Ok(format!("{without}{block}"));
    }
    let first_line = existing.lines().next().unwrap_or("");
    let is_shell =
        first_line.is_empty() || (first_line.starts_with("#!") && first_line.contains("sh"));
    if !is_shell {
        return Err("it is not a shell script".to_string());
    }
    let separator = if existing.ends_with('\n') { "" } else { "\n" };
    Ok(format!("{existing}{separator}{block}"))
}

/// The hook file without the cargo-keep block, or `None` when nothing but
/// the shebang is left and the file can go.
fn remove_hook_block(existing: &str) -> Option<String> {
    let mut kept = String::new();
    let mut inside = false;
    for line in existing.lines() {
        match line.trim() {
            HOOK_BEGIN => inside = true,
            HOOK_END => inside = false,
            _ if inside => {}
            _ => {
                kept.push_str(line);
                kept.push('\n');
            }
        }
    }
    let only_shebang = kept
        .lines()
        .all(|line| line.trim().is_empty() || line.starts_with("#!"));
    (!only_shebang).then_some(kept)
}

#[derive(Debug, PartialEq)]
struct ConfigEdit {
    text: String,
    previous_wrapper: Option<String>,
}

fn is_marked(line: &str) -> bool {
    line.trim_end().ends_with(CONFIG_MARK)
}

fn table_name(line: &str) -> Option<String> {
    let line = line.split('#').next().unwrap_or("").trim();
    let name = line.strip_prefix('[')?.strip_suffix(']')?;
    Some(name.trim().to_string())
}

fn quoted_value(line: &str) -> Option<String> {
    let value = line.split_once('=')?.1.trim();
    let quote = value
        .chars()
        .next()
        .filter(|first| matches!(first, '"' | '\''))?;
    let rest = &value[1..];
    Some(rest[..rest.find(quote)?].to_string())
}

/// Cargo's config with `build.rustc-wrapper` pointing at cargo-keep. A
/// wrapper that was already set is kept in a comment and reported, so it can
/// be chained to now and restored by [`remove_wrapper`].
fn add_wrapper(config: &str, executable: &str) -> Result<ConfigEdit, String> {
    let clean = remove_wrapper(config);
    let mut lines: Vec<String> = clean.lines().map(str::to_string).collect();
    let escaped = executable.replace('\\', "\\\\").replace('"', "\\\"");

    let mut table: Option<String> = None;
    let mut build_header = None;
    let mut last_dotted_build_key = None;
    let mut existing = None;
    for (index, line) in lines.iter().enumerate() {
        if let Some(name) = table_name(line) {
            if name == "build" {
                build_header = Some(index);
            }
            table = Some(name);
            continue;
        }
        let key = line.split('=').next().unwrap_or("").trim();
        match (table.as_deref(), key) {
            (Some("build"), "rustc-wrapper") | (None, "build.rustc-wrapper") => {
                existing = Some(index)
            }
            (None, "build") => {
                return Err("`build` is written as an inline table".to_string());
            }
            (None, dotted) if dotted.starts_with("build.") => last_dotted_build_key = Some(index),
            _ => {}
        }
    }

    let mut previous_wrapper = None;
    if let Some(index) = existing {
        let key = lines[index]
            .split('=')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        previous_wrapper = quoted_value(&lines[index]);
        let ours = format!("{key} = \"{escaped}\" {CONFIG_MARK}");
        lines[index] = format!("{CONFIG_SAVED}{}", lines[index]);
        lines.insert(index + 1, ours);
    } else if let Some(index) = build_header {
        lines.insert(
            index + 1,
            format!("rustc-wrapper = \"{escaped}\" {CONFIG_MARK}"),
        );
    } else if let Some(index) = last_dotted_build_key {
        lines.insert(
            index + 1,
            format!("build.rustc-wrapper = \"{escaped}\" {CONFIG_MARK}"),
        );
    } else {
        if lines.last().is_some_and(|line| !line.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[build] {CONFIG_MARK}"));
        lines.push(format!("rustc-wrapper = \"{escaped}\" {CONFIG_MARK}"));
    }

    Ok(ConfigEdit {
        text: lines.join("\n") + "\n",
        previous_wrapper,
    })
}

/// Cargo's config with every cargo-keep line gone and the user's own
/// `rustc-wrapper`, if one was saved, back in place.
fn remove_wrapper(config: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in config.lines() {
        if let Some(saved) = line.strip_prefix(CONFIG_SAVED) {
            lines.push(saved.to_string());
        } else if is_marked(line) && table_name(line).is_none() {
            // Our key line: drop it.
        } else {
            lines.push(line.to_string());
        }
    }

    // A `[build]` header we added goes too, unless the user has since put
    // their own keys under it.
    let mut kept: Vec<String> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !(is_marked(line) && table_name(line).is_some()) {
            kept.push(line.clone());
            continue;
        }
        let next = lines[index + 1..]
            .iter()
            .find(|later| !later.trim().is_empty());
        let has_own_keys = next.is_some_and(|later| table_name(later).is_none());
        if has_own_keys {
            kept.push("[build]".to_string());
        }
    }
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    if kept.is_empty() {
        String::new()
    } else {
        kept.join("\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEP: &str = "/home/dev/.cargo/bin/cargo-keep";

    #[test]
    fn adds_a_build_table_to_an_empty_config() {
        let edit = add_wrapper("", KEEP).unwrap();
        assert_eq!(
            edit.text,
            "[build] # cargo-keep\nrustc-wrapper = \"/home/dev/.cargo/bin/cargo-keep\" # cargo-keep\n"
        );
        assert_eq!(edit.previous_wrapper, None);
        assert_eq!(remove_wrapper(&edit.text), "");
    }

    #[test]
    fn adds_the_key_under_an_existing_build_table() {
        let config = "[build]\njobs = 8\n\n[net]\nretry = 3\n";
        let edit = add_wrapper(config, KEEP).unwrap();
        assert_eq!(
            edit.text,
            "[build]\nrustc-wrapper = \"/home/dev/.cargo/bin/cargo-keep\" # cargo-keep\njobs = 8\n\n[net]\nretry = 3\n"
        );
        assert_eq!(remove_wrapper(&edit.text), config);
    }

    #[test]
    fn saves_and_restores_an_existing_wrapper() {
        let config = "[build]\nrustc-wrapper = \"sccache\"\n";
        let edit = add_wrapper(config, KEEP).unwrap();
        assert_eq!(edit.previous_wrapper.as_deref(), Some("sccache"));
        assert_eq!(
            edit.text,
            "[build]\n# cargo-keep-saved: rustc-wrapper = \"sccache\"\nrustc-wrapper = \"/home/dev/.cargo/bin/cargo-keep\" # cargo-keep\n"
        );
        assert_eq!(remove_wrapper(&edit.text), config);
    }

    #[test]
    fn follows_dotted_keys_instead_of_opening_a_second_build_table() {
        let config = "build.jobs = 8\n\n[net]\nretry = 3\n";
        let edit = add_wrapper(config, KEEP).unwrap();
        assert_eq!(
            edit.text,
            "build.jobs = 8\nbuild.rustc-wrapper = \"/home/dev/.cargo/bin/cargo-keep\" # cargo-keep\n\n[net]\nretry = 3\n"
        );
        assert_eq!(remove_wrapper(&edit.text), config);
    }

    #[test]
    fn running_init_twice_changes_nothing_more() {
        let config = "[build]\nrustc-wrapper = \"sccache\"\n";
        let once = add_wrapper(config, KEEP).unwrap();
        let twice = add_wrapper(&once.text, KEEP).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn keeps_a_build_table_the_user_started_using() {
        let installed = add_wrapper("[net]\nretry = 3\n", KEEP).unwrap().text;
        let edited_by_user = format!("{installed}jobs = 8\n");
        assert_eq!(
            remove_wrapper(&edited_by_user),
            "[net]\nretry = 3\n\n[build]\njobs = 8\n"
        );
    }

    #[test]
    fn refuses_an_inline_build_table() {
        assert!(add_wrapper("build = { jobs = 8 }\n", KEEP).is_err());
    }

    #[test]
    fn the_wrapper_script_falls_back_when_cargo_keep_is_gone() {
        let plain = wrapper_script(KEEP, None);
        assert!(plain.starts_with("#!/bin/sh\n"));
        assert!(plain.ends_with("exec \"$@\"\n"));
        assert!(plain.contains(&format!("if [ -x '{KEEP}' ]; then exec '{KEEP}'")));

        let chained = wrapper_script(KEEP, Some("sccache"));
        assert!(chained.contains("then exec 'sccache' \"$@\"; fi\n"));
        assert_eq!(shell_quote("it's here"), r"'it'\''s here'");
    }

    #[test]
    fn creates_a_hook_and_removes_it_again() {
        let hook = add_hook_block(None, KEEP).unwrap();
        assert!(hook.starts_with("#!/bin/sh\n# >>> cargo-keep >>>\n"));
        assert!(hook.contains("\"/home/dev/.cargo/bin/cargo-keep\" tidy --auto"));
        assert_eq!(remove_hook_block(&hook), None);
    }

    #[test]
    fn appends_to_an_existing_hook_and_leaves_it_as_it_was() {
        let existing = "#!/bin/bash\nnpm test\n";
        let hook = add_hook_block(Some(existing), KEEP).unwrap();
        assert!(hook.starts_with(existing));
        assert_eq!(remove_hook_block(&hook).as_deref(), Some(existing));
        assert_eq!(add_hook_block(Some(&hook), KEEP).unwrap(), hook);
    }

    #[test]
    fn leaves_a_hook_that_is_not_a_shell_script() {
        assert!(add_hook_block(Some("#!/usr/bin/env python3\nprint(1)\n"), KEEP).is_err());
    }
}
