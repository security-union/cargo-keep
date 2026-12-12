//! Finds Cargo target directories and the profile directories inside them.

use std::fs;
use std::path::{Path, PathBuf};

/// One Cargo target directory and every profile directory under it
/// (`debug`, `release`, `wasm32-unknown-unknown/debug`, ...).
pub struct Target {
    pub root: PathBuf,
    pub profiles: Vec<PathBuf>,
}

const MAX_WALK_DEPTH: usize = 10;
const MAX_PROFILE_DEPTH: usize = 4;

/// Directories that never hold a project worth scanning.
const SKIPPED_NAMES: [&str; 7] = [
    "node_modules",
    "Library",
    "Applications",
    "Pictures",
    "Music",
    "Movies",
    "vendor",
];

/// Hidden directories are skipped, except the ones known to hold worktrees.
const HIDDEN_NAMES_TO_ENTER: [&str; 2] = [".claude", ".worktrees"];

pub fn discover(roots: &[PathBuf]) -> Vec<Target> {
    let mut targets = Vec::new();
    for root in roots {
        walk(root, 0, &mut targets);
    }
    targets
}

fn walk(directory: &Path, depth: usize, targets: &mut Vec<Target>) {
    if is_target_root(directory) {
        let mut profiles = Vec::new();
        find_profiles(directory, 0, &mut profiles);
        targets.push(Target {
            root: directory.to_path_buf(),
            profiles,
        });
        return;
    }
    if depth >= MAX_WALK_DEPTH {
        return;
    }
    for child in child_directories(directory) {
        let name = child
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let hidden = name.starts_with('.');
        if SKIPPED_NAMES.contains(&name) || (hidden && !HIDDEN_NAMES_TO_ENTER.contains(&name)) {
            continue;
        }
        walk(&child, depth + 1, targets);
    }
}

/// Cargo marks a target directory with `.rustc_info.json` and a `CACHEDIR.TAG`
/// that names cargo. Either one is enough.
pub fn is_target_root(directory: &Path) -> bool {
    if directory.join(".rustc_info.json").is_file() {
        return true;
    }
    fs::read_to_string(directory.join("CACHEDIR.TAG"))
        .map(|tag| tag.contains("cargo"))
        .unwrap_or(false)
}

/// A profile directory is the one holding both `deps/` and `.fingerprint/`.
fn find_profiles(directory: &Path, depth: usize, profiles: &mut Vec<PathBuf>) {
    if directory.join("deps").is_dir() && directory.join(".fingerprint").is_dir() {
        profiles.push(directory.to_path_buf());
        return;
    }
    if depth >= MAX_PROFILE_DEPTH {
        return;
    }
    for child in child_directories(directory) {
        find_profiles(&child, depth + 1, profiles);
    }
}

/// Real subdirectories only. Symlinks are never followed.
fn child_directories(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .map(|entry| entry.path())
        .collect();
    children.sort();
    children
}
