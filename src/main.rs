//! cargo-keep: keep the newest build variants of each crate, drop the superseded ones.

mod discover;
mod policy;
mod profile;
mod tidy;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use policy::{GroupSummary, Policy};
use profile::Profile;

const DEFAULT_KEEP: usize = 4;
const DEFAULT_GRACE_HOURS: i64 = 24;
const GROUPS_SHOWN: usize = 15;

const HELP: &str = "\
cargo-keep: keep the newest build variants of each crate, drop the superseded ones.

USAGE:
    cargo keep status [OPTIONS] [PATH]...
    cargo keep tidy [OPTIONS] [--apply] [PATH]...

COMMANDS:
    status    Report every Cargo target directory under each PATH (default:
              your home directory): its size and what the keep rule would free.
              Read-only.
    tidy      Delete superseded variants under each PATH (default: the current
              directory). A dry run unless --apply is given. A directory where
              a cargo build is running is skipped.

OPTIONS:
    -k, --keep <N>       Newest variants to keep per crate target [default: 4]
        --grace <HOURS>  Never touch builds newer than this [default: 24]
        --groups         Also list the crate targets with the most to free
        --apply          tidy only: delete for real
    -h, --help           Print this help
    -V, --version        Print the version
";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Status,
    DryRun,
    Apply,
}

struct Options {
    mode: Mode,
    policy: Policy,
    show_groups: bool,
    paths: Vec<PathBuf>,
}

fn main() -> ExitCode {
    // Cargo runs `cargo keep status` as `cargo-keep keep status`.
    let mut arguments: Vec<String> = env::args().skip(1).collect();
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
            Ok(options) => run(&options),
            Err(message) => fail(&message),
        },
        other => fail(&format!("unknown command `{other}`")),
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("error: {message}\n\nRun `cargo keep --help` for usage.");
    ExitCode::FAILURE
}

fn parse_options(command: &str, arguments: &[String]) -> Result<Options, String> {
    let is_tidy = command == "tidy";
    let mut keep = DEFAULT_KEEP;
    let mut grace_hours = DEFAULT_GRACE_HOURS;
    let mut show_groups = false;
    let mut apply = false;
    let mut paths = Vec::new();

    let mut remaining = arguments.iter();
    while let Some(argument) = remaining.next() {
        match argument.as_str() {
            "-k" | "--keep" => {
                let value = remaining.next().ok_or("--keep needs a number")?;
                keep = value
                    .parse()
                    .map_err(|_| format!("--keep: `{value}` is not a number"))?;
                if keep == 0 {
                    return Err("--keep must be at least 1".to_string());
                }
            }
            "--grace" => {
                let value = remaining.next().ok_or("--grace needs a number of hours")?;
                grace_hours = value
                    .parse()
                    .map_err(|_| format!("--grace: `{value}` is not a number"))?;
                if grace_hours < 0 {
                    return Err("--grace cannot be negative".to_string());
                }
            }
            "--groups" => show_groups = true,
            "--apply" if is_tidy => apply = true,
            "--apply" => return Err("--apply only works with `tidy`".to_string()),
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}`")),
            path => paths.push(PathBuf::from(path)),
        }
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

    let mode = match (is_tidy, apply) {
        (false, _) => Mode::Status,
        (true, false) => Mode::DryRun,
        (true, true) => Mode::Apply,
    };
    Ok(Options {
        mode,
        policy: Policy {
            keep,
            grace_seconds: grace_hours * 3600,
        },
        show_groups,
        paths,
    })
}

struct TargetReport {
    root: PathBuf,
    total_bytes: u64,
    freed_bytes: u64,
    variants: usize,
    superseded: usize,
    groups: Vec<GroupSummary>,
}

fn run(options: &Options) -> ExitCode {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);

    let targets = discover::discover(&options.paths);
    if targets.is_empty() {
        println!("No Cargo target directories found.");
        return ExitCode::SUCCESS;
    }

    let mut reports = Vec::new();
    let mut skipped = Vec::new();
    let mut failures = Vec::new();
    let mut removed_variants = 0;

    for target in &targets {
        eprintln!("scanning {}", display_path(&target.root));
        let mut report = TargetReport {
            root: target.root.clone(),
            total_bytes: 0,
            freed_bytes: 0,
            variants: 0,
            superseded: 0,
            groups: Vec::new(),
        };
        for profile_path in &target.profiles {
            // The locks are held from before the scan until the deletes are
            // done, so a build cannot start in between.
            let _locks = if options.mode == Mode::Apply {
                match tidy::lock_profile(profile_path) {
                    Ok(locks) => Some(locks),
                    Err(reason) => {
                        skipped.push(format!("{}: {reason}", display_path(profile_path)));
                        continue;
                    }
                }
            } else {
                None
            };

            let profile = Profile::scan(profile_path);
            let plan = policy::plan(&profile, &options.policy, now);
            if options.mode == Mode::Apply {
                let outcome = tidy::remove_superseded(&profile, &plan.superseded);
                removed_variants += outcome.removed_variants;
                failures.extend(outcome.failures);
            }

            report.total_bytes += plan.total_bytes;
            report.freed_bytes += plan.freed_bytes;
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
        reports.push(report);
    }
    reports.sort_by_key(|report| std::cmp::Reverse(report.total_bytes));

    print_reports(&reports, options);

    match options.mode {
        Mode::Status => println!("Nothing was deleted."),
        Mode::DryRun => println!("Dry run. Nothing was deleted. Run again with --apply to delete."),
        Mode::Apply => println!("Deleted {removed_variants} superseded variants."),
    }
    for line in &skipped {
        println!("skipped {line}");
    }
    for line in &failures {
        eprintln!("failed {line}");
    }
    if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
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
    println!(
        "Rule: keep the newest {} variants of each crate target, and anything built in the last {} hours.",
        options.policy.keep,
        options.policy.grace_seconds / 3600,
    );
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
