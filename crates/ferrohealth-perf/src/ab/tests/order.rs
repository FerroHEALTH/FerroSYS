// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The order in which the two arms of a pair send the plan's items.

use std::collections::BTreeSet;

use super::ab;
use crate::ab::follower_start;
use crate::ab::judge::judge;

/// For each arm, how many items further on in the cycle the other arm's
/// request half an interval before each of its own requests is.
fn met_before(items: usize) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let start = follower_start(items);
    let leader = (0..items)
        .map(|k| {
            let mine = k % items;
            let theirs = (k + items - 1 + start) % items;
            (theirs + items - mine) % items
        })
        .collect();
    let follower = (0..items)
        .map(|k| {
            let mine = (k + start) % items;
            let theirs = k % items;
            (theirs + items - mine) % items
        })
        .collect();
    (leader, follower)
}

#[test]
fn an_odd_plan_interleaves_the_same_from_either_arm() {
    assert_eq!(
        [0, 2, 3, 4],
        [1, 3, 5, 7].map(follower_start),
        "(n + 1) / 2, wrapped"
    );
    for items in (1..=11).step_by(2) {
        let (leader, follower) = met_before(items);
        assert_eq!(1, leader.len(), "{items} items: one offset for the leader");
        assert_eq!(leader, follower, "{items} items");
    }
}

#[test]
fn an_even_plan_keeps_the_leaders_start_and_the_verdict_warns() {
    for items in [2, 4, 6] {
        assert_eq!(0, follower_start(items));
        let (leader, follower) = met_before(items);
        assert_ne!(leader, follower, "{items} items cannot be symmetric");
    }
    let mut report = ab(&[10, 10, 10, 10], &[10, 10, 10, 10]);
    let odd = judge(&report).unwrap();
    assert!(
        !odd.warnings.iter().any(|w| w.contains("even count")),
        "{:?}",
        odd.warnings
    );
    report.plan.requests = 4;
    let even = judge(&report).unwrap();
    assert!(
        even.warnings
            .iter()
            .any(|w| w.contains("4 requests and messages, an even count")),
        "{:?}",
        even.warnings
    );
}
