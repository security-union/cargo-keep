//! Decides which variants stay and how much disk the rest would give back.

use std::collections::HashMap;

use crate::profile::{FileRecord, Profile};

pub struct Policy {
    /// How many of the newest variants to keep in each group.
    pub keep: usize,
    /// Anything built more recently than this is kept regardless of rank.
    pub grace_seconds: i64,
}

pub struct GroupSummary {
    pub group: String,
    pub variants: usize,
    pub superseded: usize,
    /// Sum of the superseded variants' file sizes. Hard-linked files are
    /// counted in every variant that links them, so this is an upper bound.
    pub superseded_bytes: u64,
}

pub struct Plan {
    /// One flag per variant in the profile, in the same order.
    pub superseded: Vec<bool>,
    pub total_bytes: u64,
    /// Bytes the disk gets back. A hard-linked file counts only when every
    /// one of its links is in a superseded variant.
    pub freed_bytes: u64,
    pub groups: Vec<GroupSummary>,
}

/// Plans every profile directory of one target directory together. A build
/// in `target/wasm32-unknown-unknown/debug` uses build scripts and proc
/// macros from `target/debug`, so what one directory keeps decides what
/// another has to keep.
pub fn plan_target(profiles: &[&Profile], policy: &Policy, now: i64) -> Vec<Plan> {
    let mut superseded: Vec<Vec<bool>> = profiles
        .iter()
        .map(|profile| rank(profile, policy, now))
        .collect();
    keep_what_kept_builds_need(profiles, &mut superseded);
    profiles
        .iter()
        .zip(superseded)
        .map(|(profile, superseded)| summarise(profile, superseded))
        .collect()
}

#[cfg(test)]
pub fn plan(profile: &Profile, policy: &Policy, now: i64) -> Plan {
    plan_target(&[profile], policy, now).remove(0)
}

/// The rule itself: in each group the newest `keep` variants stay, and so
/// does anything inside the grace period. Returns one flag per variant.
fn rank(profile: &Profile, policy: &Policy, now: i64) -> Vec<bool> {
    let mut members_by_group: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, variant) in profile.variants.iter().enumerate() {
        members_by_group
            .entry(&variant.group)
            .or_default()
            .push(index);
    }

    let mut superseded = vec![false; profile.variants.len()];
    for mut members in members_by_group.into_values() {
        members.sort_by_key(|&index| std::cmp::Reverse(profile.variants[index].last_built));
        for (rank, &index) in members.iter().enumerate() {
            let in_grace = now - profile.variants[index].last_built < policy.grace_seconds;
            if rank >= policy.keep && !in_grace {
                superseded[index] = true;
            }
        }
    }
    superseded
}

/// A variant that stays keeps everything it was built from. Cargo records
/// in each fingerprint which builds of its dependencies it used; following
/// those records from every kept variant un-marks what they still need.
///
/// Without this, a dependency built once, long ago, and used by every build
/// since would rank as old and go, and the next `cargo build` would have to
/// compile it again.
fn keep_what_kept_builds_need(profiles: &[&Profile], superseded: &mut [Vec<bool>]) {
    let mut owners: HashMap<u64, Vec<(usize, usize)>> = HashMap::new();
    let mut pending = Vec::new();
    for (profile_index, profile) in profiles.iter().enumerate() {
        for (variant_index, variant) in profile.variants.iter().enumerate() {
            for fingerprint in &variant.provides {
                owners
                    .entry(*fingerprint)
                    .or_default()
                    .push((profile_index, variant_index));
            }
            if !superseded[profile_index][variant_index] {
                pending.push((profile_index, variant_index));
            }
        }
    }

    while let Some((profile_index, variant_index)) = pending.pop() {
        for fingerprint in &profiles[profile_index].variants[variant_index].needs {
            for &(owner_profile, owner_variant) in owners.get(fingerprint).into_iter().flatten() {
                if superseded[owner_profile][owner_variant] {
                    superseded[owner_profile][owner_variant] = false;
                    pending.push((owner_profile, owner_variant));
                }
            }
        }
    }
}

fn summarise(profile: &Profile, superseded: Vec<bool>) -> Plan {
    let mut summaries: HashMap<&str, GroupSummary> = HashMap::new();
    for (variant, &is_superseded) in profile.variants.iter().zip(&superseded) {
        let summary = summaries
            .entry(&variant.group)
            .or_insert_with(|| GroupSummary {
                group: variant.group.clone(),
                variants: 0,
                superseded: 0,
                superseded_bytes: 0,
            });
        summary.variants += 1;
        if is_superseded {
            summary.superseded += 1;
            summary.superseded_bytes += variant.files.iter().map(|file| file.bytes).sum::<u64>();
        }
    }
    let mut groups: Vec<GroupSummary> = summaries.into_values().collect();
    groups.sort_by(|left, right| {
        right
            .superseded_bytes
            .cmp(&left.superseded_bytes)
            .then_with(|| left.group.cmp(&right.group))
    });

    let (total_bytes, freed_bytes) = disk_usage(profile, &superseded);
    Plan {
        superseded,
        total_bytes,
        freed_bytes,
        groups,
    }
}

/// Bytes the disk got back once the variants flagged in `removed` are gone.
/// After a delete this is what to report, because a variant whose delete
/// failed gave nothing back, whatever the plan said.
pub fn freed_bytes(profile: &Profile, removed: &[bool]) -> u64 {
    disk_usage(profile, removed).1
}

struct InodeUse {
    bytes: u64,
    links: u64,
    superseded_links: u64,
}

fn disk_usage(profile: &Profile, superseded: &[bool]) -> (u64, u64) {
    let mut inodes: HashMap<(u64, u64), InodeUse> = HashMap::new();
    let mut record = |file: &FileRecord, is_superseded: bool| {
        let usage = inodes.entry((file.device, file.inode)).or_insert(InodeUse {
            bytes: file.bytes,
            links: file.links,
            superseded_links: 0,
        });
        if is_superseded {
            usage.superseded_links += 1;
        }
    };
    for (variant, &is_superseded) in profile.variants.iter().zip(superseded) {
        for file in &variant.files {
            record(file, is_superseded);
        }
    }
    for file in &profile.unowned {
        record(file, false);
    }

    let total = inodes.values().map(|usage| usage.bytes).sum();
    let freed = inodes
        .values()
        .filter(|usage| usage.superseded_links >= usage.links)
        .map(|usage| usage.bytes)
        .sum();
    (total, freed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Variant;
    use std::path::PathBuf;

    const DAY: i64 = 86_400;
    const NOW: i64 = 100 * DAY;

    fn variant(group: &str, age_days: i64, files: Vec<FileRecord>) -> Variant {
        Variant {
            group: group.to_string(),
            paths: Vec::new(),
            files,
            last_built: NOW - age_days * DAY,
            provides: Vec::new(),
            needs: Vec::new(),
        }
    }

    fn file(inode: u64, links: u64, bytes: u64) -> FileRecord {
        FileRecord {
            device: 1,
            inode,
            links,
            bytes,
        }
    }

    fn profile(variants: Vec<Variant>, unowned: Vec<FileRecord>) -> Profile {
        Profile {
            path: PathBuf::new(),
            variants,
            unowned,
        }
    }

    #[test]
    fn keeps_the_newest_variants_of_each_group() {
        let profile = profile(
            vec![
                variant("app lib-app", 9, vec![file(1, 1, 100)]),
                variant("app lib-app", 3, vec![file(2, 1, 100)]),
                variant("app lib-app", 5, vec![file(3, 1, 100)]),
                variant("tokio lib-tokio", 9, vec![file(4, 1, 100)]),
            ],
            Vec::new(),
        );
        let policy = Policy {
            keep: 2,
            grace_seconds: DAY,
        };
        let plan = plan(&profile, &policy, NOW);
        assert_eq!(plan.superseded, vec![true, false, false, false]);
        assert_eq!(plan.total_bytes, 400);
        assert_eq!(plan.freed_bytes, 100);
    }

    #[test]
    fn no_grace_protects_nothing_even_within_the_same_second() {
        let profile = profile(
            vec![
                variant("app lib-app", 0, vec![file(1, 1, 100)]),
                variant("app lib-app", 1, vec![file(2, 1, 100)]),
            ],
            Vec::new(),
        );
        let policy = Policy {
            keep: 1,
            grace_seconds: 0,
        };
        // The older build is aged one day; look at it from the second it was made.
        let plan = plan(&profile, &policy, NOW - DAY);
        assert_eq!(plan.superseded, vec![false, true]);
    }

    #[test]
    fn grace_period_protects_recent_builds() {
        let profile = profile(
            vec![
                variant("app lib-app", 0, vec![file(1, 1, 100)]),
                variant("app lib-app", 0, vec![file(2, 1, 100)]),
                variant("app lib-app", 0, vec![file(3, 1, 100)]),
            ],
            Vec::new(),
        );
        let policy = Policy {
            keep: 1,
            grace_seconds: DAY,
        };
        let plan = plan(&profile, &policy, NOW);
        assert_eq!(plan.superseded, vec![false, false, false]);
        assert_eq!(plan.freed_bytes, 0);
    }

    #[test]
    fn a_kept_build_keeps_the_builds_it_was_made_from() {
        // The newest binary was built from a build script compiled long ago,
        // which itself needed an even older helper. A newer build script
        // exists, but nothing kept uses the oldest one.
        let mut binary = variant("app bin-app", 1, vec![file(1, 1, 100)]);
        binary.needs = vec![20];
        let mut script_in_use = variant("app build-script", 8, vec![file(2, 1, 100)]);
        script_in_use.provides = vec![20];
        script_in_use.needs = vec![30];
        let mut helper_in_use = variant("helper lib-helper", 9, vec![file(3, 1, 100)]);
        helper_in_use.provides = vec![30];
        let mut script_newest = variant("app build-script", 2, vec![file(4, 1, 100)]);
        script_newest.provides = vec![21];
        let mut script_unused = variant("app build-script", 9, vec![file(5, 1, 100)]);
        script_unused.provides = vec![22];
        let helper_newest = variant("helper lib-helper", 2, vec![file(6, 1, 100)]);

        let profile = profile(
            vec![
                binary,
                script_in_use,
                helper_in_use,
                script_newest,
                script_unused,
                helper_newest,
            ],
            Vec::new(),
        );
        let policy = Policy {
            keep: 1,
            grace_seconds: DAY,
        };
        let plan = plan(&profile, &policy, NOW);
        assert_eq!(
            plan.superseded,
            vec![false, false, false, false, true, false]
        );
        assert_eq!(plan.freed_bytes, 100);
    }

    #[test]
    fn what_one_profile_keeps_protects_what_it_needs_in_another() {
        let mut cross_compiled = variant("app lib-app", 1, vec![file(1, 1, 100)]);
        cross_compiled.needs = vec![40];
        let mut macro_in_use = variant("derive lib-derive", 9, vec![file(2, 1, 100)]);
        macro_in_use.provides = vec![40];
        let macro_newest = variant("derive lib-derive", 2, vec![file(3, 1, 100)]);

        let target_profile = profile(vec![cross_compiled], Vec::new());
        let host_profile = profile(vec![macro_in_use, macro_newest], Vec::new());
        let policy = Policy {
            keep: 1,
            grace_seconds: DAY,
        };
        let plans = plan_target(&[&target_profile, &host_profile], &policy, NOW);
        assert_eq!(plans[0].superseded, vec![false]);
        assert_eq!(plans[1].superseded, vec![false, false]);
    }

    #[test]
    fn hard_linked_file_is_freed_only_when_every_link_goes() {
        // inode 7 is linked from an old variant and from its incremental twin.
        let shared = file(7, 2, 1000);
        let both_superseded = profile(
            vec![
                variant("app lib-app", 9, vec![shared]),
                variant("app lib-app", 1, vec![file(8, 1, 10)]),
                variant("app incremental", 9, vec![shared]),
                variant("app incremental", 1, vec![file(9, 1, 10)]),
            ],
            Vec::new(),
        );
        let policy = Policy {
            keep: 1,
            grace_seconds: DAY,
        };
        assert_eq!(plan(&both_superseded, &policy, NOW).freed_bytes, 1000);

        // Same file, but the second link is a final binary nobody deletes.
        let one_link_kept = profile(
            vec![
                variant("app lib-app", 9, vec![shared]),
                variant("app lib-app", 1, vec![file(8, 1, 10)]),
            ],
            vec![shared],
        );
        let plan = plan(&one_link_kept, &policy, NOW);
        assert_eq!(plan.superseded, vec![true, false]);
        assert_eq!(plan.freed_bytes, 0);
        assert_eq!(plan.total_bytes, 1010);
    }
}
