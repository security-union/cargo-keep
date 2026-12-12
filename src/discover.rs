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

/// Top-level directories of a machine that never hold a project, skipped when
/// a walk starts at `/`. The kernel's pseudo-filesystems, runtime state and
/// the read-only Nix store are large, slow to list, or both, and walking them
/// from `/` would take hours on a Nix machine.
const SKIPPED_SYSTEM_PATHS: [&str; 6] = ["/proc", "/sys", "/dev", "/run", "/nix", "/System"];

pub fn discover(roots: &[PathBuf]) -> Vec<Target> {
    let mut targets = Vec::new();
    for root in roots {
        walk(&normalize_filesystem_root(root), 0, &mut targets);
    }
    targets
}

/// `/.`, `/..` or a relative path that leads to `/` become `/`, so the
/// system paths are recognised however the walk was asked to start there.
fn normalize_filesystem_root(root: &Path) -> PathBuf {
    match fs::canonicalize(root) {
        Ok(canonical) if canonical == Path::new("/") => canonical,
        _ => root.to_path_buf(),
    }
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
        if is_skipped_system_path(&child) {
            continue;
        }
        walk(&child, depth + 1, targets);
    }
}

fn is_skipped_system_path(directory: &Path) -> bool {
    SKIPPED_SYSTEM_PATHS
        .iter()
        .any(|skipped| directory == Path::new(skipped))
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

/// A profile directory holds `deps/` and `.fingerprint/` (Cargo up to 1.99),
/// or Cargo's build lock next to `build/` (Cargo 1.100 and later).
fn find_profiles(directory: &Path, depth: usize, profiles: &mut Vec<PathBuf>) {
    let older_layout = directory.join("deps").is_dir() && directory.join(".fingerprint").is_dir();
    let newer_layout = directory.join(".cargo-lock").is_file() && directory.join("build").is_dir();
    if older_layout || newer_layout {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_paths_are_skipped_only_at_the_top_of_the_filesystem() {
        assert!(is_skipped_system_path(Path::new("/proc")));
        assert!(is_skipped_system_path(Path::new("/nix")));
        assert!(!is_skipped_system_path(Path::new("/home/alice/nix")));
        assert!(!is_skipped_system_path(Path::new("/home/alice/proc")));
        assert!(!is_skipped_system_path(Path::new("/nixos")));
    }

    #[test]
    fn a_path_that_leads_to_the_filesystem_root_becomes_the_root() {
        assert_eq!(normalize_filesystem_root(Path::new("/.")), Path::new("/"));
        // Climbs out of the temp directory, the one directory that exists
        // everywhere, including the Nix build sandbox, which has no `/usr`.
        let elsewhere = fs::canonicalize(std::env::temp_dir()).unwrap();
        let mut climbing_out = elsewhere.clone();
        for _ in elsewhere.components().skip(1) {
            climbing_out.push("..");
        }
        assert_eq!(normalize_filesystem_root(&climbing_out), Path::new("/"));
        assert_eq!(normalize_filesystem_root(&elsewhere), elsewhere);
    }
}
