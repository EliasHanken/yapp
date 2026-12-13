use std::collections::HashSet;

use yapp_load::deliveries::Deliveries;

#[test]
fn redelivery_is_counted_but_not_a_double_commit() {
    let mut d = Deliveries::default();
    assert!(d.record('a', 1, Some(7)));
    assert!(!d.record('a', 1, Some(7)), "same seq again");
    assert_eq!(d.redeliveries, 1);
    assert!(d.double_commits.is_empty());
}

#[test]
fn one_nonce_under_two_seqs_is_a_double_commit() {
    let mut d = Deliveries::default();
    d.record('a', 1, Some(7));
    d.record('a', 2, Some(7));
    d.record('b', 1, Some(7)); // other channel: separate send
    assert_eq!(d.double_commits, HashSet::from([('a', 7)]));
}

#[test]
fn missing_and_contiguous_cursor() {
    let mut d = Deliveries::default();
    for s in [1, 2, 4] {
        d.record('a', s, None);
    }
    assert_eq!(d.contiguous('a', 0), 2);
    assert_eq!(d.missing('a', &HashSet::from([1, 2, 3, 4, 5])), 2);
    assert_eq!(d.missing('z', &HashSet::from([1])), 1);
}
