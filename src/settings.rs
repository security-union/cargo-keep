//! Where the keep rule's numbers come from.
//!
//! Highest priority first: a command-line flag, a `CARGO_KEEP_*` environment
//! variable, the `cargo-keep` metadata table in the `Cargo.toml` next to the
//! target directory, then the built-in default.

use std::env;
use std::fs;
use std::path::Path;

pub const DEFAULT_KEEP: usize = 4;
pub const DEFAULT_GRACE_SECONDS: i64 = 24 * 3600;
pub const DEFAULT_EVERY_SECONDS: i64 = 24 * 3600;

const METADATA_TABLES: [&str; 2] = [
    "workspace.metadata.cargo-keep",
    "package.metadata.cargo-keep",
];

/// How often an automatic tidy may run on one target directory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Frequency {
    Never,
    Always,
    Every(i64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Newest variants to keep in each group.
    pub keep: usize,
    /// Builds newer than this many seconds always stay.
    pub grace_seconds: i64,
    /// How often `tidy --auto` may run.
    pub every: Frequency,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            keep: DEFAULT_KEEP,
            grace_seconds: DEFAULT_GRACE_SECONDS,
            every: Frequency::Every(DEFAULT_EVERY_SECONDS),
        }
    }
}

/// Values given for one run. `None` means "not given here".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overrides {
    pub keep: Option<usize>,
    pub grace_seconds: Option<i64>,
    pub every: Option<Frequency>,
}

impl Overrides {
    /// `self` wins over `lower`.
    fn or(self, lower: Overrides) -> Overrides {
        Overrides {
            keep: self.keep.or(lower.keep),
            grace_seconds: self.grace_seconds.or(lower.grace_seconds),
            every: self.every.or(lower.every),
        }
    }

    fn is_empty(&self) -> bool {
        *self == Overrides::default()
    }
}

pub struct Resolved {
    pub settings: Settings,
    /// True when the project's `Cargo.toml` changed any value.
    pub from_manifest: bool,
}

/// Settings for one target directory. The manifest is the `Cargo.toml` in the
/// directory that holds the target directory.
pub fn resolve(flags: Overrides, target_root: &Path) -> Result<Resolved, String> {
    let manifest = match target_root.parent().map(|parent| parent.join("Cargo.toml")) {
        Some(path) if path.is_file() => {
            let text = fs::read_to_string(&path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            parse_manifest(&text).map_err(|error| format!("{}: {error}", path.display()))?
        }
        _ => Overrides::default(),
    };
    let chosen = flags.or(from_environment()?).or(manifest);
    let defaults = Settings::default();
    Ok(Resolved {
        settings: Settings {
            keep: chosen.keep.unwrap_or(defaults.keep),
            grace_seconds: chosen.grace_seconds.unwrap_or(defaults.grace_seconds),
            every: chosen.every.unwrap_or(defaults.every),
        },
        from_manifest: !manifest.is_empty(),
    })
}

fn from_environment() -> Result<Overrides, String> {
    let read = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    Ok(Overrides {
        keep: read("CARGO_KEEP_KEEP")
            .map(|value| parse_keep(&value).map_err(|error| format!("CARGO_KEEP_KEEP: {error}")))
            .transpose()?,
        grace_seconds: read("CARGO_KEEP_GRACE")
            .map(|value| parse_span(&value).map_err(|error| format!("CARGO_KEEP_GRACE: {error}")))
            .transpose()?,
        every: read("CARGO_KEEP_EVERY")
            .map(|value| {
                parse_frequency(&value).map_err(|error| format!("CARGO_KEEP_EVERY: {error}"))
            })
            .transpose()?,
    })
}

pub fn parse_keep(text: &str) -> Result<usize, String> {
    match text.trim().parse::<usize>() {
        Ok(0) => Err("keep must be at least 1".to_string()),
        Ok(count) => Ok(count),
        Err(_) => Err(format!("`{text}` is not a whole number")),
    }
}

/// A length of time in seconds. Accepts `36`, meaning hours, or a number with
/// a unit: `90 minutes`, `36 hours`, `7 days`, `2 weeks`, `3 months`, and the
/// short forms `36h`, `7d`, `2w`.
pub fn parse_span(text: &str) -> Result<i64, String> {
    let trimmed = text.trim();
    let digits_end = trimmed
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let (digits, unit) = trimmed.split_at(digits_end);
    let amount: i64 = digits
        .parse()
        .map_err(|_| format!("`{text}` does not start with a whole number"))?;
    let seconds_per_unit = match unit.trim() {
        "" | "h" | "hour" | "hours" => 3600,
        "second" | "seconds" => 1,
        "minute" | "minutes" => 60,
        "d" | "day" | "days" => 86_400,
        "w" | "week" | "weeks" => 7 * 86_400,
        "month" | "months" => 30 * 86_400,
        other => {
            return Err(format!(
                "`{other}` is not a unit; use minutes, hours, days, weeks or months"
            ));
        }
    };
    amount
        .checked_mul(seconds_per_unit)
        .ok_or_else(|| format!("`{text}` is too long a time"))
}

/// `never`, `always`, or a span as in [`parse_span`].
pub fn parse_frequency(text: &str) -> Result<Frequency, String> {
    match text.trim() {
        "never" => Ok(Frequency::Never),
        "always" => Ok(Frequency::Always),
        span => parse_span(span).map(Frequency::Every),
    }
}

pub fn describe_span(seconds: i64) -> String {
    let (amount, unit) = if seconds % 86_400 == 0 && seconds >= 86_400 {
        (seconds / 86_400, "day")
    } else if seconds % 3600 == 0 {
        (seconds / 3600, "hour")
    } else if seconds % 60 == 0 {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    if amount == 1 {
        format!("1 {unit}")
    } else {
        format!("{amount} {unit}s")
    }
}

/// Reads the `cargo-keep` metadata table out of a `Cargo.toml`.
///
/// Only a plain table is read, one `key = value` per line:
///
/// ```toml
/// [workspace.metadata.cargo-keep]
/// keep = 8
/// grace = "7 days"
/// every = "12 hours"
/// ```
///
/// The workspace table wins over the package table. An unknown key or a bad
/// value is an error, so a typo never falls back to deleting with defaults.
pub fn parse_manifest(text: &str) -> Result<Overrides, String> {
    let mut found: [Option<Overrides>; 2] = [None, None];
    let mut current: Option<usize> = None;
    let mut header_name = String::new();

    for (index, raw_line) in text.lines().enumerate() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let name: String = header
                .trim_end_matches(']')
                .chars()
                .filter(|character| !character.is_whitespace() && *character != '"')
                .collect();
            current = METADATA_TABLES.iter().position(|table| *table == name);
            if let Some(table) = current {
                found[table].get_or_insert_with(Overrides::default);
            }
            header_name = name;
            continue;
        }
        let Some(table) = current else {
            // The same settings written as an inline table or a dotted key
            // would be skipped silently, so name the supported form instead.
            let inline_in_metadata =
                header_name.ends_with(".metadata") && line.starts_with("cargo-keep");
            let dotted_in_parent = matches!(header_name.as_str(), "package" | "workspace")
                && line.starts_with("metadata.cargo-keep");
            if inline_in_metadata || dotted_in_parent {
                return Err(format!(
                    "line {}: cargo-keep settings must be in a [workspace.metadata.cargo-keep] \
                     or [package.metadata.cargo-keep] table",
                    index + 1
                ));
            }
            continue;
        };
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| format!("line {}: expected `key = value`", index + 1))?;
        let value = value.trim().trim_matches('"');
        let overrides = found[table].get_or_insert_with(Overrides::default);
        let outcome = match key.trim() {
            "keep" => parse_keep(value).map(|keep| overrides.keep = Some(keep)),
            "grace" => parse_span(value).map(|grace| overrides.grace_seconds = Some(grace)),
            "every" => parse_frequency(value).map(|every| overrides.every = Some(every)),
            other => Err(format!(
                "unknown cargo-keep setting `{other}`; the settings are keep, grace and every"
            )),
        };
        outcome.map_err(|error| format!("line {}: {error}", index + 1))?;
    }

    let [workspace, package] = found;
    Ok(workspace
        .unwrap_or_default()
        .or(package.unwrap_or_default()))
}

/// Cuts a `#` comment off a line, leaving `#` inside double quotes alone.
fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    for (index, character) in line.char_indices() {
        match character {
            '"' => in_string = !in_string,
            '#' if !in_string => return &line[..index],
            _ => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_accept_hours_by_default_and_named_units() {
        assert_eq!(parse_span("24"), Ok(24 * 3600));
        assert_eq!(parse_span("0"), Ok(0));
        assert_eq!(parse_span("36 hours"), Ok(36 * 3600));
        assert_eq!(parse_span("1 day"), Ok(86_400));
        assert_eq!(parse_span("7d"), Ok(7 * 86_400));
        assert_eq!(parse_span("2 weeks"), Ok(14 * 86_400));
        assert_eq!(parse_span("3 months"), Ok(90 * 86_400));
        assert_eq!(parse_span("90 minutes"), Ok(5400));
        assert!(parse_span("soon").is_err());
        assert!(parse_span("3 fortnights").is_err());
        assert!(parse_span("-1").is_err());
    }

    #[test]
    fn frequency_accepts_never_always_and_spans() {
        assert_eq!(parse_frequency("never"), Ok(Frequency::Never));
        assert_eq!(parse_frequency("always"), Ok(Frequency::Always));
        assert_eq!(parse_frequency("12 hours"), Ok(Frequency::Every(43_200)));
    }

    #[test]
    fn describes_spans_in_the_largest_whole_unit() {
        assert_eq!(describe_span(86_400), "1 day");
        assert_eq!(describe_span(7 * 86_400), "7 days");
        assert_eq!(describe_span(36 * 3600), "36 hours");
        assert_eq!(describe_span(0), "0 hours");
        assert_eq!(describe_span(5400), "90 minutes");
    }

    #[test]
    fn reads_the_workspace_table() {
        let manifest = r#"
[workspace]
members = ["a", "b"]

[workspace.metadata.cargo-keep]
keep = 8            # more than the default
grace = "7 days"
every = "12 hours"

[workspace.dependencies]
keep = "1"
"#;
        assert_eq!(
            parse_manifest(manifest),
            Ok(Overrides {
                keep: Some(8),
                grace_seconds: Some(7 * 86_400),
                every: Some(Frequency::Every(43_200)),
            })
        );
    }

    #[test]
    fn workspace_table_wins_over_package_table() {
        let manifest = r#"
[package.metadata.cargo-keep]
keep = 2
grace = 48

[workspace.metadata.cargo-keep]
keep = 6
"#;
        assert_eq!(
            parse_manifest(manifest),
            Ok(Overrides {
                keep: Some(6),
                grace_seconds: Some(48 * 3600),
                every: None,
            })
        );
    }

    #[test]
    fn a_manifest_without_the_table_changes_nothing() {
        let manifest = "[package]\nname = \"demo\"\n[dependencies]\n";
        assert_eq!(parse_manifest(manifest), Ok(Overrides::default()));
    }

    #[test]
    fn typos_and_bad_values_are_errors() {
        assert!(parse_manifest("[workspace.metadata.cargo-keep]\nkep = 3\n").is_err());
        assert!(parse_manifest("[workspace.metadata.cargo-keep]\nkeep = 0\n").is_err());
        assert!(parse_manifest("[package.metadata.cargo-keep]\ngrace = \"later\"\n").is_err());
        assert!(parse_manifest("[package.metadata]\ncargo-keep = { keep = 3 }\n").is_err());
    }

    #[test]
    fn a_dependency_named_cargo_keep_is_not_a_setting() {
        let manifest = "[dev-dependencies]\ncargo-keep = \"1\"\n";
        assert_eq!(parse_manifest(manifest), Ok(Overrides::default()));
    }
}
