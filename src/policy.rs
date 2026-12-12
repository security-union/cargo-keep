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

pub fn plan(profile: &Profile, policy: &Policy, now: i64) -> Plan {
    let mut members_by_group: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, variant) in profile.variants.iter().enumerate() {
        members_by_group
            .entry(&variant.group)
            .or_default()
            .push(index);
    }

    let mut superseded = vec![false; profile.variants.len()];
    let mut groups = Vec::new();
    for (group, mut members) in members_by_group {
        members.sort_by_key(|&index| std::cmp::Reverse(profile.variants[index].last_built));
        let mut summary = GroupSummary {
            group: group.to_string(),
            variants: members.len(),
            superseded: 0,
            superseded_bytes: 0,
        };
        for (rank, &index) in members.iter().enumerate() {
            let variant = &profile.variants[index];
            let in_grace = now - variant.last_built <= policy.grace_seconds;
            if rank >= policy.keep && !in_grace {
                superseded[index] = true;
                summary.superseded += 1;
                summary.superseded_bytes +=
                    variant.files.iter().map(|file| file.bytes).sum::<u64>();
            }
        }
        groups.push(summary);
    }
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
