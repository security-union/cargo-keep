//! cargo-keep: keep the newest build variants of each crate, drop the superseded ones.

mod discover;
mod policy;
mod profile;
mod settings;
mod setup;
mod tidy;
mod wrapper;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use policy::{GroupSummary, Policy};
use profile::Profile;
use settings::{Frequency, Overrides, Settings};

const GROUPS_SHOWN: usize = 15;

/// Written in a target directory each time an automatic tidy runs there.
/// Its age decides when the next one is due.
const STAMP_FILE: &str = ".cargo-keep-stamp";

/// Locked for the whole of an automatic run in a target directory, so a
/// second one there finds it taken and leaves.
const AUTO_LOCK_FILE: &str = ".cargo-keep-lock";

const HELP: &str = "\
cargo-keep: keep the newest build variants of each crate, drop the superseded ones.

USAGE:
    cargo keep status [OPTIONS] [PATH]...
    cargo keep tidy [OPTIONS] [--apply | --auto] [PATH]...
    cargo keep init
    cargo keep uninstall

COMMANDS:
    status      Report every Cargo target directory under each PATH (default:
                your home directory): its size and what the keep rule frees.
                Read-only.
    tidy        Remove superseded variants under each PATH (default: the
                current directory). A dry run unless --apply is given. A
                directory where a cargo build is running is skipped.
    init        Tidy this project automatically from now on: installs git
                hooks here and a rustc wrapper in Cargo's user config.
    uninstall   Undo `init` for this project.

OPTIONS:
    -k, --keep <N>       Newest variants to keep per crate target [default: 4]
        --grace <TIME>   Builds newer than this always stay [default: 24 hours]
        --every <TIME>   With --auto: least time between runs [default: 1 day]
        --groups         Also list the crate targets with the most to free
        --apply          tidy: delete for real
        --auto           tidy: delete in the background, when one is due
    -h, --help           Print this help
    -V, --version        Print the version

TIME is a number of hours, or a number with a unit: `90 minutes`, `36 hours`,
`7 days`, `2 weeks`. --every also takes `always` and `never`.

SETTINGS, highest priority first: the options above; the environment variables
CARGO_KEEP_KEEP, CARGO_KEEP_GRACE and CARGO_KEEP_EVERY; then this table in the
Cargo.toml next to the target directory:

    [workspace.metadata.cargo-keep]
    keep = 8
    grace = \"7 days\"
    every = \"12 hours\"
";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Status,
    DryRun,
    Apply,
    Auto,
}

struct Options {
    mode: Mode,
    flags: Overrides,
    show_groups: bool,
    paths: Vec<PathBuf>,
}

fn main() -> ExitCode {
    let mut arguments: Vec<String> = env::args().skip(1).collect();
    // Cargo calls a rustc wrapper as `cargo-keep <rustc> <arguments>`.
    if wrapper::is_wrapper_call(&arguments) {
        return wrapper::run(&arguments);
    }
    // Cargo runs `cargo keep status` as `cargo-keep keep status`.
    if arguments.first().map(String::as_str) == Some("keep") {
        arguments.remove(0);
    }

    let command = arguments
        .first()
        .cloned()
        .unwrap_or_else(|| "status".to_string());
    let rest = arguments.get(1..).unwrap_or(&[]);
    match command.as_str() {
        "-h" | "--help" | "help" => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        "-V" | "--version" => {
            println!("cargo-keep {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        "status" | "tidy" => match parse_options(&command, rest) {
            Ok(options) if options.mode == Mode::Auto => run_auto(&options),
            Ok(options) => run(&options),
            Err(message) => fail(&message),
        },
        "init" | "uninstall" if !rest.is_empty() => fail(&format!(
            "`{command}` takes no arguments; run it inside the project"
        )),
        "init" => finish(setup::init()),
        "uninstall" => finish(setup::uninstall()),
        other => fail(&format!("unknown command `{other}`")),
    }
}

fn finish(outcome: Result<(), String>) -> ExitCode {
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("error: {message}\n\nRun `cargo keep --help` for usage.");
    ExitCode::FAILURE
}

fn parse_options(command: &str, arguments: &[String]) -> Result<Options, String> {
    let is_tidy = command == "tidy";
    let mut flags = Overrides::default();
    let mut show_groups = false;
    let mut apply = false;
    let mut auto = false;
    let mut paths = Vec::new();

    let mut remaining = arguments.iter();
    while let Some(argument) = remaining.next() {
        let mut value = |name: &str| {
            remaining
                .next()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match argument.as_str() {
            "-k" | "--keep" => {
                let text = value("--keep")?;
                flags.keep =
                    Some(settings::parse_keep(text).map_err(|error| format!("--keep: {error}"))?);
            }
            "--grace" => {
                let text = value("--grace")?;
                flags.grace_seconds =
                    Some(settings::parse_span(text).map_err(|error| format!("--grace: {error}"))?);
            }
            "--every" => {
                let text = value("--every")?;
                flags.every = Some(
                    settings::parse_frequency(text).map_err(|error| format!("--every: {error}"))?,
                );
            }
            "--groups" => show_groups = true,
            "--apply" if is_tidy => apply = true,
            "--auto" if is_tidy => auto = true,
            "--apply" | "--auto" => return Err(format!("{argument} only works with `tidy`")),
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}`")),
            path => paths.push(PathBuf::from(path)),
        }
    }
    if apply && auto {
        return Err("--apply and --auto cannot be used together".to_string());
    }

    if paths.is_empty() {
        // Reading the whole machine is harmless. Deleting should start from
        // where the user is standing.
        let default_path = if is_tidy {
            env::current_dir()
                .map_err(|error| format!("cannot read the current directory: {error}"))?
        } else {
            PathBuf::from(env::var_os("HOME").ok_or("HOME is not set; pass a path to scan")?)
        };
        paths.push(default_path);
    }
    for path in &paths {
        if !path.is_dir() {
            return Err(format!("`{}` is not a directory", path.display()));
        }
    }

    let mode = match (is_tidy, apply, auto) {
        (false, _, _) => Mode::Status,
        (true, _, true) => Mode::Auto,
        (true, true, false) => Mode::Apply,
        (true, false, false) => Mode::DryRun,
    };
    Ok(Options {
        mode,
        flags,
        show_groups,
        paths,
    })
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

struct TargetReport {
    root: PathBuf,
    settings: Settings,
    from_manifest: bool,
    total_bytes: u64,
    freed_bytes: u64,
    variants: usize,
    superseded: usize,
    removed_variants: usize,
    groups: Vec<GroupSummary>,
    skipped: Vec<String>,
    failures: Vec<String>,
}

/// Scans one target directory and, when `delete` is set, removes what the
/// rule marks. `wait` decides what happens when a build holds Cargo's lock:
/// wait for it, or leave the target directory alone this time.
fn process_target(
    target: &discover::Target,
    settings: Settings,
    delete: bool,
    wait: bool,
) -> TargetReport {
    let policy = Policy {
        keep: settings.keep,
        grace_seconds: settings.grace_seconds,
    };
    let mut report = TargetReport {
        root: target.root.clone(),
        settings,
        from_manifest: false,
        total_bytes: 0,
        freed_bytes: 0,
        variants: 0,
        superseded: 0,
        removed_variants: 0,
        groups: Vec::new(),
        skipped: Vec::new(),
        failures: Vec::new(),
    };
    // The locks are held from before the scan until the deletes are done,
    // so a build cannot start in between.
    let _locks = if delete {
        match tidy::lock_profiles(&target.profiles, wait) {
            Ok(locks) => Some(locks),
            Err(reason) => {
                report
                    .skipped
                    .push(format!("{}: {reason}", display_path(&target.root)));
                None
            }
        }
    } else {
        None
    };
    let skipped = !report.skipped.is_empty();
    // Read the clock after any wait for a build, so what that build wrote is
    // not dated in the future.
    let now = now();

    let profiles: Vec<Profile> = target
        .profiles
        .iter()
        .map(|path| Profile::scan(path))
        .collect();
    let plans = policy::plan_target(&profiles.iter().collect::<Vec<_>>(), &policy, now);
    for (profile, plan) in profiles.iter().zip(plans) {
        // A dry run reports what the plan would free. A delete reports only
        // what was really deleted, and a skipped target directory freed nothing.
        let freed_bytes = if !delete {
            plan.freed_bytes
        } else if skipped {
            0
        } else {
            let outcome = tidy::remove_superseded(profile, &plan.superseded);
            report.removed_variants += outcome.removed_variants;
            report.failures.extend(outcome.failures);
            policy::freed_bytes(profile, &outcome.removed)
        };

        report.total_bytes += plan.total_bytes;
        report.freed_bytes += freed_bytes;
        report.variants += profile.variants.len();
        report.superseded += plan.superseded.iter().filter(|&&flag| flag).count();
        let profile_label = profile
            .path
            .strip_prefix(&target.root)
            .unwrap_or(&profile.path)
            .display()
            .to_string();
        report
            .groups
            .extend(plan.groups.into_iter().map(|mut summary| {
                summary.group = format!("{profile_label}: {}", summary.group);
                summary
            }));
    }
    report
}

fn run(options: &Options) -> ExitCode {
    let targets = discover::discover(&options.paths);
    if targets.is_empty() {
        println!("No Cargo target directories found.");
        return ExitCode::SUCCESS;
    }

    let delete = options.mode == Mode::Apply;
    let mut reports = Vec::new();
    let mut problems = Vec::new();
    for target in &targets {
        eprintln!("scanning {}", display_path(&target.root));
        // A project whose settings cannot be read is left untouched.
        match settings::resolve(options.flags, &target.root) {
            Ok(resolved) => {
                let mut report = process_target(target, resolved.settings, delete, false);
                report.from_manifest = resolved.from_manifest;
                reports.push(report);
            }
            Err(error) => problems.push(error),
        }
    }
    reports.sort_by_key(|report| std::cmp::Reverse(report.total_bytes));

    print_reports(&reports, options);

    let removed: usize = reports.iter().map(|report| report.removed_variants).sum();
    match options.mode {
        Mode::Apply => println!("Deleted {removed} superseded variants."),
        Mode::DryRun => println!("Dry run. Nothing was deleted. Run again with --apply to delete."),
        _ => println!("Nothing was deleted."),
    }
    for line in reports.iter().flat_map(|report| &report.skipped) {
        println!("skipped {line}");
    }
    for line in &problems {
        eprintln!("skipped, settings not usable: {line}");
    }
    let failures: Vec<&String> = reports.iter().flat_map(|report| &report.failures).collect();
    for line in &failures {
        eprintln!("failed {line}");
    }
    if failures.is_empty() && problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `tidy --auto`: returns at once and does the work in a process of its own.
/// For each target directory it runs only when one is due, and it waits for
/// a running build instead of skipping.
fn run_auto(options: &Options) -> ExitCode {
    if env::var_os(wrapper::DETACHED_VARIABLE).is_none() {
        // The same command again, flags and all, as the background process.
        let arguments: Vec<String> = env::args().skip(1).collect();
        wrapper::start_detached(&arguments);
        return ExitCode::SUCCESS;
    }

    for target in discover::discover(&options.paths) {
        let Ok(resolved) = settings::resolve(options.flags, &target.root) else {
            continue;
        };
        // One automatic run per target directory at a time. The wrapper and
        // the git hooks can both start one, and a run can wait hours for a
        // build, so a second run that finds the lock taken leaves at once.
        let Ok(_auto_lock) = lock_automatic_runs(&target.root) else {
            continue;
        };
        let stamp = target.root.join(STAMP_FILE);
        if !is_due(resolved.settings.every, &stamp) {
            continue;
        }
        // Says a run is under way, for anyone looking.
        let _ = fs::write(&stamp, "running\n");
        let report = process_target(&target, resolved.settings, true, true);
        let _ = fs::write(
            &stamp,
            format!(
                "removed {} variants, freed {}\n",
                report.removed_variants,
                human(report.freed_bytes)
            ),
        );
    }
    ExitCode::SUCCESS
}

/// Takes the lock on [`AUTO_LOCK_FILE`]. Err means another automatic run
/// holds it. Ok(None) means the file cannot be made or locked, as on a full
/// disk; the run then goes ahead without it, since freeing space is what it
/// is for.
fn lock_automatic_runs(target_root: &Path) -> Result<Option<fs::File>, ()> {
    let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(target_root.join(AUTO_LOCK_FILE))
    else {
        return Ok(None);
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Err(()),
        Err(fs::TryLockError::Error(_)) => Ok(None),
    }
}

fn is_due(every: Frequency, stamp: &Path) -> bool {
    match every {
        Frequency::Never => false,
        Frequency::Always => true,
        Frequency::Every(seconds) => fs::metadata(stamp)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_none_or(|age| age.as_secs() as i64 >= seconds),
    }
}

fn describe_rule(settings: &Settings) -> String {
    let newest = if settings.keep == 1 {
        "keep the newest variant of each crate target".to_string()
    } else {
        format!(
            "keep the newest {} variants of each crate target",
            settings.keep
        )
    };
    if settings.grace_seconds == 0 {
        return newest;
    }
    format!(
        "{newest}, and anything built in the last {}",
        settings::describe_span(settings.grace_seconds)
    )
}

fn print_reports(reports: &[TargetReport], options: &Options) {
    let (size_header, freed_header) = match options.mode {
        Mode::Apply => ("WAS", "FREED"),
        _ => ("SIZE", "FREES"),
    };
    println!();
    println!(
        "{:>9}  {:>9}  {:>9}  {:>11}  TARGET",
        size_header, "KEEPS", freed_header, "VARIANTS"
    );
    for report in reports {
        println!(
            "{:>9}  {:>9}  {:>9}  {:>11}  {}",
            human(report.total_bytes),
            human(report.total_bytes - report.freed_bytes),
            human(report.freed_bytes),
            format!("{}/{}", report.superseded, report.variants),
            display_path(&report.root),
        );
    }
    let total: u64 = reports.iter().map(|report| report.total_bytes).sum();
    let freed: u64 = reports.iter().map(|report| report.freed_bytes).sum();
    println!(
        "{:>9}  {:>9}  {:>9}  {:>11}  {} target directories",
        human(total),
        human(total - freed),
        human(freed),
        "",
        reports.len(),
    );
    println!();

    // Projects without their own settings all share one rule.
    let shared = reports
        .iter()
        .find(|report| !report.from_manifest)
        .map(|report| report.settings);
    if let Some(settings) = shared {
        println!("Rule: {}.", describe_rule(&settings));
    }
    for report in reports.iter().filter(|report| report.from_manifest) {
        println!(
            "Rule for {}, from its Cargo.toml: {}.",
            display_path(&report.root),
            describe_rule(&report.settings)
        );
    }
    println!("VARIANTS is superseded/total.");

    if !options.show_groups {
        return;
    }
    for report in reports {
        let mut groups: Vec<&GroupSummary> = report
            .groups
            .iter()
            .filter(|summary| summary.superseded > 0)
            .collect();
        if groups.is_empty() {
            continue;
        }
        groups.sort_by_key(|summary| std::cmp::Reverse(summary.superseded_bytes));
        println!();
        println!("{}", display_path(&report.root));
        println!("{:>9}  {:>11}  CRATE TARGET", "UP TO", "VARIANTS");
        for summary in groups.iter().take(GROUPS_SHOWN) {
            println!(
                "{:>9}  {:>11}  {}",
                human(summary.superseded_bytes),
                format!("{}/{}", summary.superseded, summary.variants),
                summary.group,
            );
        }
    }
}

fn display_path(path: &Path) -> String {
    if let Some(home) = env::var_os("HOME")
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_automatic_run_in_one_target_directory_leaves() {
        let target_root =
            env::temp_dir().join(format!("cargo-keep-{}-auto-lock", std::process::id()));
        fs::create_dir_all(&target_root).unwrap();
        let first = lock_automatic_runs(&target_root);
        let first_held = matches!(first, Ok(Some(_)));
        let second_while_first_runs = lock_automatic_runs(&target_root);
        drop(first);
        let after_first_is_done = lock_automatic_runs(&target_root);
        fs::remove_dir_all(&target_root).unwrap();

        assert!(first_held);
        assert!(second_while_first_runs.is_err());
        assert!(matches!(after_first_is_done, Ok(Some(_))));
        assert!(matches!(
            lock_automatic_runs(Path::new("/nonexistent-cargo-keep")),
            Ok(None)
        ));
    }
}
