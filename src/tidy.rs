//! Deletes superseded variants from one profile directory.

use std::fs::{self, File, TryLockError};
use std::path::Path;

use crate::profile::Profile;

/// Cargo takes an exclusive lock on these files while it builds into a
/// profile directory. Which ones exist depends on the Cargo version.
const CARGO_LOCK_FILES: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

pub struct Outcome {
    pub removed_variants: usize,
    pub failures: Vec<String>,
}

/// Takes Cargo's own locks on the profile directory, without waiting.
/// While the returned files are alive, a `cargo build` there waits for us.
/// Fails if a build holds any of them.
pub fn lock_profile(profile_path: &Path) -> Result<Vec<File>, String> {
    let mut held = Vec::new();
    for name in CARGO_LOCK_FILES {
        let lock_path = profile_path.join(name);
        if !lock_path.is_file() {
            continue;
        }
        let file =
            File::open(&lock_path).map_err(|error| format!("cannot open {name}: {error}"))?;
        match file.try_lock() {
            Ok(()) => held.push(file),
            Err(TryLockError::WouldBlock) => {
                return Err("a cargo build is running here".to_string());
            }
            Err(TryLockError::Error(error)) => return Err(format!("cannot lock {name}: {error}")),
        }
    }
    Ok(held)
}

/// Removes every path of every superseded variant. A path outside the
/// profile directory is refused, never deleted.
pub fn remove_superseded(profile: &Profile, superseded: &[bool]) -> Outcome {
    let mut outcome = Outcome {
        removed_variants: 0,
        failures: Vec::new(),
    };
    for (variant, _) in profile
        .variants
        .iter()
        .zip(superseded)
        .filter(|(_, flag)| **flag)
    {
        let mut removed_all = true;
        for path in &variant.paths {
            if !path.starts_with(&profile.path) || path == &profile.path {
                outcome
                    .failures
                    .push(format!("refused, outside profile: {}", path.display()));
                removed_all = false;
                continue;
            }
            let result = match fs::symlink_metadata(path) {
                Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
                Ok(_) => fs::remove_file(path),
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                outcome
                    .failures
                    .push(format!("{}: {error}", path.display()));
                removed_all = false;
            }
        }
        if removed_all {
            outcome.removed_variants += 1;
        }
    }
    outcome
}
