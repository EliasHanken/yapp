//! Every migration has its own number. Two branches can each add the next one under
//! different names (`0036_a.sql` and `0036_b.sql`): git merges them without a conflict,
//! and only the database refuses them later. No database is needed for this check.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::PathBuf;

#[test]
fn no_two_migrations_share_a_number() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut by_number: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if !name.ends_with(".sql") {
            continue;
        }
        let number = name
            .split('_')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{name} doesn't start with its number"));
        by_number.entry(number).or_default().push(name);
    }
    let shared: Vec<String> = by_number
        .values()
        .filter(|names| names.len() > 1)
        .map(|names| names.join(" and "))
        .collect();
    assert!(
        shared.is_empty(),
        "renumber one of each: {}",
        shared.join("; ")
    );
    let numbers: Vec<u32> = by_number.keys().copied().collect();
    let expected: Vec<u32> = (1..=u32::try_from(numbers.len()).unwrap()).collect();
    assert_eq!(numbers, expected, "numbered 1, 2, 3, … with no gaps");
}

/// A migration that lets the audit log record something new writes the whole list again.
/// Two branches that each add to the same list would leave the later one without the
/// other's, and what those record would fail.
#[test]
fn what_the_audit_log_may_record_only_grows() {
    let mut files: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let mut before = std::collections::BTreeSet::new();
    let mut lists = 0;
    for file in files {
        let sql = std::fs::read_to_string(&file).unwrap();
        let added = "ADD CONSTRAINT audit_log_action_check CHECK (action IN (";
        let Some((_, rest)) = sql.split_once(added) else {
            continue;
        };
        let (list, _) = rest.split_once("))").unwrap();
        let now: std::collections::BTreeSet<String> = list
            .split(',')
            .map(|name| name.trim().trim_matches('\'').to_owned())
            .collect();
        let lost: Vec<_> = before.difference(&now).collect();
        assert!(lost.is_empty(), "{} drops {lost:?}", file.display());
        before = now;
        lists += 1;
    }
    assert!(lists > 3, "the lists are found");
}
