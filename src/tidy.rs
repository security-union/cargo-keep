//! Deletes superseded variants from one profile directory.

use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::profile::Profile;

/// Cargo takes an exclusive lock on these files while it builds into a
/// profile directory. Which ones exist depends on the Cargo version.
const CARGO_LOCK_FILES: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

const BUILD_RUNNING: &str = "a cargo build is running here";
const RETRY_EVERY: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(6 * 3600);

pub struct Outcome {
    pub removed_variants: usize,
    /// One flag per variant in the profile: true when every path of it was
    /// deleted.
    pub removed: Vec<bool>,
    pub failures: Vec<String>,
}

/// Takes Cargo's own locks on every profile directory of one target
/// directory. While the returned files are alive, a `cargo build` there
/// waits for us.
///
/// It is all or nothing, because a build in one profile directory uses
/// files from another. With `wait` false it fails at once if a build holds
/// any lock. With `wait` true it retries until the build is done, giving up
/// after [`LONGEST_WAIT`]. It never blocks while holding one lock and
/// wanting another, so it cannot deadlock with Cargo.
pub fn lock_profiles(profile_paths: &[PathBuf], wait: bool) -> Result<Vec<File>, String> {
    let started = Instant::now();
    loop {
        match try_lock_profiles(profile_paths) {
            Err(reason) if wait && reason == BUILD_RUNNING && started.elapsed() < LONGEST_WAIT => {
                thread::sleep(RETRY_EVERY);
            }
            outcome => return outcome,
        }
    }
}

fn try_lock_profiles(profile_paths: &[PathBuf]) -> Result<Vec<File>, String> {
    let mut held = Vec::new();
    for profile_path in profile_paths {
        held.extend(try_lock_profile(profile_path)?);
    }
    Ok(held)
}

fn try_lock_profile(profile_path: &Path) -> Result<Vec<File>, String> {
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
                return Err(BUILD_RUNNING.to_string());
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
        removed: vec![false; profile.variants.len()],
        failures: Vec::new(),
    };
    for (variant_index, (variant, _)) in profile
        .variants
        .iter()
        .zip(superseded)
        .enumerate()
        .filter(|(_, (_, flag))| **flag)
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
            outcome.removed[variant_index] = true;
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy;
    use crate::profile::{FileRecord, Variant};

    fn variant(path: PathBuf, inode: u64) -> Variant {
        Variant {
            group: "demo bin-demo".to_string(),
            paths: vec![path],
            files: vec![FileRecord {
                device: 1,
                inode,
                links: 1,
                bytes: 4096,
            }],
            last_built: 0,
            provides: Vec::new(),
            needs: Vec::new(),
        }
    }

    #[test]
    fn a_variant_that_could_not_be_deleted_frees_nothing() {
        let profile_path =
            std::env::temp_dir().join(format!("cargo-keep-{}-tidy", std::process::id()));
        fs::create_dir_all(&profile_path).unwrap();
        let deletable = profile_path.join("demo-0123456789abcdef");
        fs::write(&deletable, "build").unwrap();
        let profile = Profile {
            path: profile_path.clone(),
            variants: vec![
                variant(deletable.clone(), 1),
                // Outside the profile directory, so the delete is refused.
                variant(PathBuf::from("/elsewhere/demo-fedcba9876543210"), 2),
            ],
            unowned: Vec::new(),
        };

        let outcome = remove_superseded(&profile, &[true, true]);
        fs::remove_dir_all(&profile_path).unwrap();

        assert!(!deletable.exists());
        assert_eq!(outcome.removed, vec![true, false]);
        assert_eq!(outcome.removed_variants, 1);
        assert_eq!(outcome.failures.len(), 1);
        assert_eq!(policy::freed_bytes(&profile, &outcome.removed), 4096);
    }
}
