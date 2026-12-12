//! Reads one profile directory (`target/debug`, ...) into build variants.
//!
//! Cargo gives every build of a crate under one exact configuration a hash.
//! That build is a variant, and it is the unit this tool keeps or deletes as
//! a whole. Two layouts exist, and one directory can hold both:
//!
//! - Up to Cargo 1.99 a variant is spread out: `<name>-<hash>` files in
//!   `deps/` and `examples/`, and `<package>-<hash>/` directories in
//!   `.fingerprint/` and `build/`.
//! - From Cargo 1.100 a variant is one directory, `build/<package>/<hash>/`.
//!
//! `incremental/` is the same in both.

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
    /// The fingerprints of the units built here, as Cargo hashes them.
    pub provides: Vec<u64>,
    /// The fingerprints of the dependencies those units were built from.
    pub needs: Vec<u64>,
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
    provides: Vec<u64>,
    needs: Vec<u64>,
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
                "build" => {
                    scan_build_directory(&entry, &mut parts_by_hash, &mut variants, &mut unowned)
                }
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
                provides: parts.provides,
                needs: parts.needs,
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
        parts.fingerprint_kind = fingerprint_kind_in(&entry);
        read_fingerprints(&entry, &mut parts.provides, &mut parts.needs);
        collect_files(&entry, &mut parts.files, &mut parts.last_built);
        parts.paths.push(entry);
    }
}

/// `build/` differs by layout. Up to Cargo 1.99 it holds `<package>-<hash>/`:
/// a compiled build script, or the output of running one. From Cargo 1.100 it
/// holds `<package>/<hash>/`, one directory per variant.
fn scan_build_directory(
    directory: &Path,
    parts_by_hash: &mut HashMap<String, VariantParts>,
    variants: &mut Vec<Variant>,
    unowned: &mut Vec<FileRecord>,
) {
    for entry in entries_of(directory) {
        let name = file_name_of(&entry);
        if let Some((package, hash, "")) = split_hash(&name) {
            let parts = parts_by_hash.entry(hash.to_string()).or_default();
            if parts.package_name.is_none() {
                parts.package_name = Some(package.replace('-', "_"));
            }
            collect_files(&entry, &mut parts.files, &mut parts.last_built);
            parts.paths.push(entry);
        } else {
            scan_package_directory(&entry, &name, variants, unowned);
        }
    }
}

/// `build/<package>/` from Cargo 1.100: each `<hash>/` child is a whole
/// variant, with `fingerprint/`, `out/` and sometimes `run/` inside.
fn scan_package_directory(
    directory: &Path,
    package: &str,
    variants: &mut Vec<Variant>,
    unowned: &mut Vec<FileRecord>,
) {
    if !is_real_directory(directory) {
        let mut newest = 0;
        collect_files(directory, unowned, &mut newest);
        return;
    }
    let package = package.replace('-', "_");
    for entry in entries_of(directory) {
        let fingerprint = entry.join("fingerprint");
        if !is_hash(&file_name_of(&entry)) || !is_real_directory(&fingerprint) {
            let mut newest = 0;
            collect_files(&entry, unowned, &mut newest);
            continue;
        }
        let outputs: Vec<String> = entries_of(&entry.join("out"))
            .iter()
            .map(|file| file_name_of(file))
            .collect();
        let saw_metadata = outputs.iter().any(|file| file.ends_with(".rmeta"));
        let saw_object = outputs
            .iter()
            .any(|file| !file.ends_with(".rmeta") && !file.ends_with(".d"));

        let mut provides = Vec::new();
        let mut needs = Vec::new();
        read_fingerprints(&fingerprint, &mut provides, &mut needs);
        let mut files = Vec::new();
        let mut last_built = 0;
        collect_files(&entry, &mut files, &mut last_built);
        variants.push(Variant {
            group: group_label(
                &package,
                fingerprint_kind_in(&fingerprint).as_deref(),
                saw_metadata && !saw_object,
            ),
            paths: vec![entry],
            files,
            last_built,
            provides,
            needs,
        });
    }
}

/// A fingerprint directory holds a file like `lib-foo.json` or
/// `test-integration-test-bar.json`. Its stem is the kind of build.
fn fingerprint_kind_in(directory: &Path) -> Option<String> {
    entries_of(directory)
        .iter()
        .map(|file| file_name_of(file))
        .find_map(|file| file.strip_suffix(".json").map(str::to_string))
}

/// Reads what a fingerprint directory says about dependencies. For a unit
/// called `lib-foo`, Cargo writes two files:
///
/// - `lib-foo`: the unit's fingerprint, as 16 hex digits.
/// - `lib-foo.json`: what went into it, including a `deps` list with the
///   fingerprint of every dependency it was built from.
///
/// A unit is fresh only while its dependencies still have the fingerprints
/// listed, so the list says exactly which other variants this one uses.
fn read_fingerprints(directory: &Path, provides: &mut Vec<u64>, needs: &mut Vec<u64>) {
    for entry in entries_of(directory) {
        let Some(unit) = file_name_of(&entry)
            .strip_suffix(".json")
            .map(str::to_string)
        else {
            continue;
        };
        if let Ok(text) = fs::read_to_string(directory.join(&unit))
            && let Some(fingerprint) = parse_fingerprint(&text)
        {
            provides.push(fingerprint);
        }
        if let Ok(text) = fs::read_to_string(&entry) {
            needs.extend(parse_dependency_fingerprints(&text));
        }
    }
}

/// Cargo writes the 64-bit fingerprint as the hex of its bytes, lowest byte
/// first. The JSON files hold the same number in decimal.
fn parse_fingerprint(text: &str) -> Option<u64> {
    let text = text.trim();
    if !is_hash(text) {
        return None;
    }
    u64::from_str_radix(text, 16).ok().map(u64::swap_bytes)
}

/// Pulls the fingerprints out of `"deps":[[id,"name",public,fingerprint],...]`.
fn parse_dependency_fingerprints(json: &str) -> Vec<u64> {
    let mut found = Vec::new();
    let Some(start) = json.find("\"deps\":[") else {
        return found;
    };
    let mut rest = &json[start + "\"deps\":[".len()..];
    while let Some(inner) = rest.strip_prefix('[') {
        let Some(end) = inner.find(']') else {
            break;
        };
        if let Some(fingerprint) = inner[..end]
            .rsplit(',')
            .next()
            .and_then(|last| last.trim().parse().ok())
        {
            found.push(fingerprint);
        }
        rest = inner[end + 1..].trim_start_matches(',');
    }
    found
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
            provides: Vec::new(),
            needs: Vec::new(),
        });
    }
}

fn group_name(parts: &VariantParts) -> String {
    let package = parts
        .package_name
        .as_deref()
        .or(parts.artifact_name.as_deref())
        .unwrap_or("unknown");
    group_label(
        package,
        parts.fingerprint_kind.as_deref(),
        parts.saw_metadata && !parts.saw_object,
    )
}

/// The same package, kind and mode give the same label in both layouts, so a
/// build from a newer Cargo supersedes the ones an older Cargo left behind.
fn group_label(package: &str, kind: Option<&str>, check_only: bool) -> String {
    let kind = kind.unwrap_or("no-fingerprint");
    // `cargo check` and `cargo build` both stay live when someone alternates
    // them, so a metadata-only variant must not push out a full one.
    if check_only {
        format!("{package} {kind} (check)")
    } else {
        format!("{package} {kind}")
    }
}

fn is_hash(name: &str) -> bool {
    name.len() == 16
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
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

#[cfg(test)]
mod layout_tests {
    use super::*;

    /// An empty profile directory under the system temp dir, removed on drop.
    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let root =
                std::env::temp_dir().join(format!("cargo-keep-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Fixture { root }
        }

        fn file(&self, relative: &str) {
            let path = self.root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }

        fn groups(&self) -> Vec<String> {
            let profile = Profile::scan(&self.root);
            for variant in &profile.variants {
                for path in &variant.paths {
                    assert!(path.starts_with(&self.root));
                }
            }
            let mut groups: Vec<String> = profile
                .variants
                .into_iter()
                .map(|variant| variant.group)
                .collect();
            groups.sort();
            groups
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn reads_the_layout_from_cargo_1_100() {
        let fixture = Fixture::new("newer");
        fixture.file("build/demo/0282fb289a456fc4/fingerprint/bin-demo.json");
        fixture.file("build/demo/0282fb289a456fc4/out/demo");
        fixture.file("build/demo/c9bdc994b4587b8a/fingerprint/bin-demo.json");
        fixture.file("build/demo/c9bdc994b4587b8a/out/libdemo-c9bdc994b4587b8a.rmeta");
        fixture.file(
            "build/demo/0dc09acfc9cdaf84/fingerprint/run-build-script-build-script-build.json",
        );
        fixture.file("build/demo/0dc09acfc9cdaf84/run/stdout");
        fixture.file("build/my-helper/22b816ef63b15dc2/fingerprint/lib-my_helper.json");
        fixture.file("build/my-helper/22b816ef63b15dc2/out/libmy_helper-22b816ef63b15dc2.rlib");
        fixture.file("incremental/demo-0o7umd44e6ist/s-holcro3h0i/dep-graph.bin");
        fixture.file("demo");
        fixture.file(".cargo-lock");

        assert_eq!(
            fixture.groups(),
            vec![
                "demo bin-demo",
                "demo bin-demo (check)",
                "demo incremental",
                "demo run-build-script-build-script-build",
                "my_helper lib-my_helper",
            ]
        );
        assert_eq!(Profile::scan(&fixture.root).unowned.len(), 2);
    }

    #[test]
    fn a_newer_build_joins_the_group_of_an_older_layout_build() {
        let fixture = Fixture::new("mixed");
        fixture.file("deps/libhelper-1111111111111111.rlib");
        fixture.file("deps/helper-1111111111111111.d");
        fixture.file(".fingerprint/helper-1111111111111111/lib-helper.json");
        fixture.file("build/demo-2222222222222222/build_script_build-2222222222222222");
        fixture.file(".fingerprint/demo-2222222222222222/build-script-build-script-build.json");
        fixture.file("build/helper/3333333333333333/fingerprint/lib-helper.json");
        fixture.file("build/helper/3333333333333333/out/libhelper-3333333333333333.rlib");

        assert_eq!(
            fixture.groups(),
            vec![
                "demo build-script-build-script-build",
                "helper lib-helper",
                "helper lib-helper",
            ]
        );
    }

    #[test]
    fn leaves_unrecognised_build_entries_alone() {
        let fixture = Fixture::new("stray");
        fixture.file("build/notes.txt");
        fixture.file("build/demo/not-a-hash/fingerprint/bin-demo.json");
        fixture.file("build/demo/0282fb289a456fc4/out/demo");

        let profile = Profile::scan(&fixture.root);
        assert!(profile.variants.is_empty());
        assert_eq!(profile.unowned.len(), 3);
    }
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    // Copied from a target directory written by Cargo 1.99.1.
    const BINARY: &str = r#"{"rustc":13976775244188850736,"features":"[\"b\"]","declared_features":"[\"a\", \"b\"]","target":15167178706773621335,"profile":5964164100107276443,"path":4942398508502643691,"deps":[[2085560942386642520,"build_script_build",false,11000637562689205706],[9323895906575742972,"helper",false,9606230320008769238]],"local":[{"CheckDepInfo":{"dep_info":"debug/.fingerprint/demo-2675eca38e020a45/dep-bin-demo","checksum":false}}],"rustflags":[],"config":9396254390672932401,"compile_kind":0}"#;
    const RUN_BUILD_SCRIPT: &str = r#"{"rustc":13976775244188850736,"features":"","declared_features":"","target":0,"profile":0,"path":0,"deps":[[2085560942386642520,"build_script_build",false,7337233852537281182]],"local":[{"RerunIfEnvChanged":{"var":"DEMO_SLEEP","val":null}}],"rustflags":[],"config":0,"compile_kind":0}"#;
    const NO_DEPENDENCIES: &str = r#"{"rustc":1,"features":"[]","deps":[],"local":[{"CheckDepInfo":{"dep_info":"x","checksum":false}}],"rustflags":[]}"#;

    #[test]
    fn reads_the_dependency_fingerprints_of_a_unit() {
        assert_eq!(
            parse_dependency_fingerprints(BINARY),
            vec![11000637562689205706, 9606230320008769238]
        );
        assert_eq!(
            parse_dependency_fingerprints(RUN_BUILD_SCRIPT),
            vec![7337233852537281182]
        );
        assert_eq!(
            parse_dependency_fingerprints(NO_DEPENDENCIES),
            Vec::<u64>::new()
        );
        assert_eq!(parse_dependency_fingerprints("not json"), Vec::<u64>::new());
    }

    #[test]
    fn a_fingerprint_file_matches_the_number_its_dependents_record() {
        // The build script that RUN_BUILD_SCRIPT was made from had this in
        // its `build-script-build-script-build` file.
        assert_eq!(
            parse_fingerprint("9e9a74865017d365"),
            Some(7337233852537281182)
        );
        assert_eq!(parse_fingerprint("src/main.rs"), None);
    }
}
