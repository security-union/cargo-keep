//! Reads one profile directory (`target/debug`, ...) into build variants.
//!
//! Cargo names everything it builds `<name>-<hash>`: the files in `deps/` and
//! `examples/`, and the directories in `.fingerprint/` and `build/`. The hash
//! identifies one build of one crate under one exact configuration. That is a
//! variant, and it is the unit this tool keeps or deletes as a whole.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// One file on disk. Hard links share an inode, so the same record can show up
/// under several variants; the space comes back only when every link is gone.
#[derive(Clone, Copy)]
pub struct FileRecord {
    pub device: u64,
    pub inode: u64,
    pub links: u64,
    pub bytes: u64,
}

pub struct Variant {
    /// Variants in the same group replace each other: same package, same
    /// target, same kind of build.
    pub group: String,
    /// Top-level files and directories that make up this variant.
    pub paths: Vec<PathBuf>,
    pub files: Vec<FileRecord>,
    /// Newest modification time of any file in the variant, in Unix seconds.
    pub last_built: i64,
}

pub struct Profile {
    pub path: PathBuf,
    pub variants: Vec<Variant>,
    /// Files that belong to no variant (final binaries, lock files). Never deleted.
    pub unowned: Vec<FileRecord>,
}

#[derive(Default)]
struct VariantParts {
    artifact_name: Option<String>,
    package_name: Option<String>,
    fingerprint_kind: Option<String>,
    saw_metadata: bool,
    saw_object: bool,
    paths: Vec<PathBuf>,
    files: Vec<FileRecord>,
    last_built: i64,
}

impl Profile {
    pub fn scan(path: &Path) -> Profile {
        let mut parts_by_hash: HashMap<String, VariantParts> = HashMap::new();
        let mut variants = Vec::new();
        let mut unowned = Vec::new();

        for entry in entries_of(path) {
            let name = file_name_of(&entry);
            match name.as_str() {
                "deps" | "examples" => scan_artifacts(&entry, &mut parts_by_hash, &mut unowned),
                ".fingerprint" => scan_fingerprints(&entry, &mut parts_by_hash, &mut unowned),
                "build" => scan_build_scripts(&entry, &mut parts_by_hash, &mut unowned),
                "incremental" => scan_incremental(&entry, &mut variants, &mut unowned),
                _ => {
                    let mut newest = 0;
                    collect_files(&entry, &mut unowned, &mut newest);
                }
            }
        }

        for parts in parts_by_hash.into_values() {
            variants.push(Variant {
                group: group_name(&parts),
                paths: parts.paths,
                files: parts.files,
                last_built: parts.last_built,
            });
        }

        Profile {
            path: path.to_path_buf(),
            variants,
            unowned,
        }
    }
}

/// `deps/` and `examples/`: `libfoo-<hash>.rlib`, `foo-<hash>.d`, `foo-<hash>`, ...
fn scan_artifacts(
    directory: &Path,
    parts_by_hash: &mut HashMap<String, VariantParts>,
    unowned: &mut Vec<FileRecord>,
) {
    for entry in entries_of(directory) {
        let name = file_name_of(&entry);
        let Some((stem, hash, rest)) = split_hash(&name) else {
            let mut newest = 0;
            collect_files(&entry, unowned, &mut newest);
            continue;
        };
        let parts = parts_by_hash.entry(hash.to_string()).or_default();
        if parts.artifact_name.is_none() {
            parts.artifact_name = Some(crate_name_of_artifact(stem, rest));
        }
        match rest {
            ".rmeta" => parts.saw_metadata = true,
            ".d" => {}
            _ => parts.saw_object = true,
        }
        collect_files(&entry, &mut parts.files, &mut parts.last_built);
        parts.paths.push(entry);
    }
}

/// `.fingerprint/<package>-<hash>/` holds a file like `lib-foo.json` or
/// `test-integration-test-bar.json`; its stem says what kind of build this is.
fn scan_fingerprints(
    directory: &Path,
    parts_by_hash: &mut HashMap<String, VariantParts>,
    unowned: &mut Vec<FileRecord>,
) {
    for entry in entries_of(directory) {
        let name = file_name_of(&entry);
        let Some((package, hash, "")) = split_hash(&name) else {
            let mut newest = 0;
            collect_files(&entry, unowned, &mut newest);
            continue;
        };
        let parts = parts_by_hash.entry(hash.to_string()).or_default();
        parts.package_name = Some(package.replace('-', "_"));
        parts.fingerprint_kind = entries_of(&entry)
            .iter()
            .map(|file| file_name_of(file))
            .find_map(|file| file.strip_suffix(".json").map(str::to_string));
        collect_files(&entry, &mut parts.files, &mut parts.last_built);
        parts.paths.push(entry);
    }
}

/// `build/<package>-<hash>/`: a compiled build script, or the output of running one.
fn scan_build_scripts(
    directory: &Path,
    parts_by_hash: &mut HashMap<String, VariantParts>,
    unowned: &mut Vec<FileRecord>,
) {
    for entry in entries_of(directory) {
        let name = file_name_of(&entry);
        let Some((package, hash, "")) = split_hash(&name) else {
            let mut newest = 0;
            collect_files(&entry, unowned, &mut newest);
            continue;
        };
        let parts = parts_by_hash.entry(hash.to_string()).or_default();
        if parts.package_name.is_none() {
            parts.package_name = Some(package.replace('-', "_"));
        }
        collect_files(&entry, &mut parts.files, &mut parts.last_built);
        parts.paths.push(entry);
    }
}

/// `incremental/<crate>-<id>/`. The id is not the variant hash, so each
/// directory is its own variant, grouped by crate.
fn scan_incremental(directory: &Path, variants: &mut Vec<Variant>, unowned: &mut Vec<FileRecord>) {
    for entry in entries_of(directory) {
        let name = file_name_of(&entry);
        let Some((crate_name, _id)) = name.rsplit_once('-') else {
            let mut newest = 0;
            collect_files(&entry, unowned, &mut newest);
            continue;
        };
        let mut files = Vec::new();
        let mut last_built = 0;
        collect_files(&entry, &mut files, &mut last_built);
        variants.push(Variant {
            group: format!("{crate_name} incremental"),
            paths: vec![entry],
            files,
            last_built,
        });
    }
}

fn group_name(parts: &VariantParts) -> String {
    let package = parts
        .package_name
        .as_deref()
        .or(parts.artifact_name.as_deref())
        .unwrap_or("unknown");
    let kind = parts
        .fingerprint_kind
        .as_deref()
        .unwrap_or("no-fingerprint");
    // `cargo check` and `cargo build` both stay live when someone alternates
    // them, so a metadata-only variant must not push out a full one.
    let check_only = parts.saw_metadata && !parts.saw_object;
    if check_only {
        format!("{package} {kind} (check)")
    } else {
        format!("{package} {kind}")
    }
}

/// Splits `<stem>-<16 hex digits><rest>` at the last hash in the name.
/// `rest` is empty or starts with a dot.
pub fn split_hash(file_name: &str) -> Option<(&str, &str, &str)> {
    let bytes = file_name.as_bytes();
    let mut search_end = file_name.len();
    while let Some(dash) = file_name[..search_end].rfind('-') {
        let start = dash + 1;
        let end = start + 16;
        let is_hash = end <= bytes.len()
            && bytes[start..end]
                .iter()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        let ends_cleanly = is_hash && (end == bytes.len() || bytes[end] == b'.');
        if dash > 0 && ends_cleanly {
            return Some((
                &file_name[..dash],
                &file_name[start..end],
                &file_name[end..],
            ));
        }
        search_end = dash;
    }
    None
}

/// Library files carry a `lib` prefix that the crate name does not have:
/// `libserde-<hash>.rlib` and `serde-<hash>.d` are the same crate.
pub fn crate_name_of_artifact(stem: &str, rest: &str) -> String {
    let is_library = [".rlib", ".rmeta", ".dylib", ".so", ".a"]
        .iter()
        .any(|extension| rest == *extension || rest.starts_with(&format!("{extension}.")));
    let stem = if is_library {
        stem.strip_prefix("lib").unwrap_or(stem)
    } else {
        stem
    };
    stem.replace('-', "_")
}

/// Records every file under `path` without following symlinks.
fn collect_files(path: &Path, files: &mut Vec<FileRecord>, newest: &mut i64) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.is_dir() {
        for entry in entries_of(path) {
            collect_files(&entry, files, newest);
        }
        return;
    }
    *newest = (*newest).max(metadata.mtime());
    files.push(FileRecord {
        device: metadata.dev(),
        inode: metadata.ino(),
        links: metadata.nlink(),
        bytes: metadata.blocks() * 512,
    });
}

fn entries_of(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect()
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_library_file() {
        assert_eq!(
            split_hash("libvideocall_cli-57bdee2d3b801848.rmeta"),
            Some(("libvideocall_cli", "57bdee2d3b801848", ".rmeta"))
        );
    }

    #[test]
    fn splits_executable_and_object_file() {
        assert_eq!(
            split_hash("basic_usage-19ff73771891d158"),
            Some(("basic_usage", "19ff73771891d158", ""))
        );
        assert_eq!(
            split_hash("basic_usage-19ff73771891d158.09qgar1e0mein5r3oi32rohxd.11jsvke.rcgu.o"),
            Some((
                "basic_usage",
                "19ff73771891d158",
                ".09qgar1e0mein5r3oi32rohxd.11jsvke.rcgu.o"
            ))
        );
    }

    #[test]
    fn splits_package_name_with_dashes() {
        assert_eq!(
            split_hash("videocall-cli-57bdee2d3b801848"),
            Some(("videocall-cli", "57bdee2d3b801848", ""))
        );
    }

    #[test]
    fn rejects_names_without_a_hash() {
        assert_eq!(split_hash("libmeeting_api.rlib"), None);
        assert_eq!(split_hash("build-script-build"), None);
        assert_eq!(split_hash("foo-0123456789abcdefX"), None);
        assert_eq!(split_hash("-0123456789abcdef"), None);
    }

    #[test]
    fn strips_lib_prefix_only_from_libraries() {
        assert_eq!(crate_name_of_artifact("liblibc", ".rlib"), "libc");
        assert_eq!(crate_name_of_artifact("libc", ".d"), "libc");
        assert_eq!(
            crate_name_of_artifact("libserde_derive", ".dylib"),
            "serde_derive"
        );
        assert_eq!(crate_name_of_artifact("libfoo", ".dylib.dSYM"), "foo");
        assert_eq!(crate_name_of_artifact("library_tool", ""), "library_tool");
    }
}
