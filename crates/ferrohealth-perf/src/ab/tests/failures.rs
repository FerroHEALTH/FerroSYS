// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The requests each arm answered other than expected, and the outcome
//! they draw.

use std::collections::BTreeMap;

use super::ab;
use crate::ab::AbReport;
use crate::ab::judge::judge;
use crate::compare::Outcome;
use crate::histogram;
use crate::report::GroupReport;
use crate::report::fixture;

#[test]
fn a_run_with_no_failure_on_either_arm_passes() {
    let report = ab(&[10, 10, 10], &[10, 10, 10]);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
    assert_eq!(0, verdict.outcome.code());
    assert!(verdict.failures.is_empty(), "{:?}", verdict.failures);
    assert!(verdict.problems.is_empty(), "{:?}", verdict.problems);
}

#[test]
fn a_head_failure_alone_fails() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[2].head.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("status 500".to_owned(), 1)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
    assert_eq!(1, verdict.outcome.code());
    assert_eq!(Some(&1), verdict.failures["read"].get("status 500"));
}

#[test]
fn a_base_failure_leaves_the_run_unjudged() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[0].base.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("status 404".to_owned(), 3)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(2, verdict.outcome.code());
    assert!(
        verdict.problems.iter().any(|p| p.starts_with(
            "the base answered 3 read request(s) other than expected \
                 (status 404)"
        )),
        "{:?}",
        verdict.problems
    );
}

#[test]
fn failures_on_both_arms_leave_the_run_unjudged() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[0].base.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("timeout".to_owned(), 68)]),
    );
    report.pairs[1].head.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("timeout".to_owned(), 70)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(2, verdict.outcome.code());
    assert!(verdict.failures.is_empty(), "{:?}", verdict.failures);
    assert!(
        verdict
            .problems
            .iter()
            .any(|p| p.starts_with("the base answered 68 read request(s)")),
        "{:?}",
        verdict.problems
    );
    assert!(
        verdict
            .warnings
            .iter()
            .any(|w| w.starts_with("the head answered 70 read request(s)")),
        "{:?}",
        verdict.warnings
    );
}

#[test]
fn a_base_failure_never_hides_a_metric_breach() {
    let mut report = ab(&[10, 10, 10], &[30, 30, 30]);
    report.pairs[0].base.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("timeout".to_owned(), 2)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
    assert_eq!(1, verdict.outcome.code());
}

/// The rate limiter's refusals a catch-up burst draws, `count` of them.
fn refusals(count: u64) -> BTreeMap<String, BTreeMap<String, u64>> {
    BTreeMap::from([(
        "read".to_owned(),
        BTreeMap::from([("status 403".to_owned(), count)]),
    )])
}

#[test]
fn the_failures_of_a_stalled_phase_leave_the_run_unjudged() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[1].head = fixture::tailed(10, 500, 1000);
    report.pairs[1].head.failures = refusals(7);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(2, verdict.outcome.code());
    assert!(verdict.failures.is_empty(), "{:?}", verdict.failures);
    assert!(
        verdict.warnings.iter().any(|w| w.starts_with(
            "the head's stalled phase of pair 2 answered 7 read request(s) other than expected \
             (status 403)"
        )),
        "{:?}",
        verdict.warnings
    );
}

#[test]
fn a_failure_in_a_phase_that_did_not_stall_still_fails_beside_a_stall() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[1].head = fixture::tailed(10, 500, 1000);
    report.pairs[1].head.failures = refusals(7);
    report.pairs[2].head.failures = refusals(2);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
    assert_eq!(1, verdict.outcome.code());
    assert_eq!(
        Some(&2),
        verdict.failures["read"].get("status 403"),
        "only the phase that did not stall is counted"
    );
}

#[test]
fn a_stall_with_no_failure_names_none() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[1].head = fixture::tailed(10, 500, 1000);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert!(verdict.failures.is_empty(), "{:?}", verdict.failures);
    assert!(
        !verdict
            .warnings
            .iter()
            .any(|w| w.contains("other than expected")),
        "{:?}",
        verdict.warnings
    );
}

/// `report` with a `create` group the change adds: the head answers it as
/// expected in every phase, and the base answers each of its requests 404.
fn with_new_route(mut report: AbReport) -> AbReport {
    let empty = histogram::empty();
    for pair in &mut report.pairs {
        let served = pair.head.groups["read"].clone();
        pair.head.groups.insert("create".to_owned(), served);
        pair.base.groups.insert(
            "create".to_owned(),
            GroupReport::new(0, &empty, &empty).unwrap(),
        );
        pair.base.failures.insert(
            "create".to_owned(),
            BTreeMap::from([("status 404".to_owned(), 250)]),
        );
    }
    report
}

#[test]
fn a_route_the_base_answers_404_is_judged_as_new() {
    let report = with_new_route(ab(&[10, 10, 10], &[10, 10, 10]));
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
    assert_eq!(0, verdict.outcome.code());
    assert!(verdict.problems.is_empty(), "{:?}", verdict.problems);
    assert!(
        verdict
            .warnings
            .iter()
            .any(|w| w.starts_with("create is a new route")),
        "{:?}",
        verdict.warnings
    );
    assert!(
        !verdict.checks.iter().any(|c| c.name.starts_with("create.")),
        "a new route's latencies have no base to compare with: {:?}",
        verdict.checks
    );
    assert!(
        verdict.checks.iter().any(|c| c.name.starts_with("read.")),
        "the other routes are judged as before: {:?}",
        verdict.checks
    );
}

#[test]
fn a_head_failure_on_a_new_route_is_a_breach() {
    let mut report = with_new_route(ab(&[10, 10, 10], &[10, 10, 10]));
    report.pairs[1].head.failures.insert(
        "create".to_owned(),
        BTreeMap::from([("timeout".to_owned(), 4)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
    assert_eq!(1, verdict.outcome.code());
    assert_eq!(Some(&4), verdict.failures["create"].get("timeout"));
}

#[test]
fn a_new_route_the_head_answers_404_too_is_a_breach() {
    let mut report = with_new_route(ab(&[10, 10, 10], &[10, 10, 10]));
    for pair in &mut report.pairs {
        pair.head.failures.insert(
            "create".to_owned(),
            BTreeMap::from([("status 404".to_owned(), 250)]),
        );
    }
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
    assert_eq!(Some(&750), verdict.failures["create"].get("status 404"));
}

#[test]
fn a_base_failure_beside_a_new_route_leaves_the_run_unjudged() {
    let mut report = with_new_route(ab(&[10, 10, 10], &[10, 10, 10]));
    report.pairs[2].base.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("timeout".to_owned(), 1)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(2, verdict.outcome.code());
    assert!(
        verdict
            .problems
            .iter()
            .any(|p| p.starts_with("the base answered 1 read request(s)")),
        "{:?}",
        verdict.problems
    );
}

#[test]
fn a_404_beside_another_base_failure_of_its_route_leaves_the_run_unjudged() {
    let mut report = with_new_route(ab(&[10, 10, 10], &[10, 10, 10]));
    report.pairs[0]
        .base
        .failures
        .get_mut("create")
        .unwrap()
        .insert("status 500".to_owned(), 1);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert!(
        !verdict.warnings.iter().any(|w| w.contains("new route")),
        "{:?}",
        verdict.warnings
    );
}

#[test]
fn a_404_on_a_route_the_base_also_served_leaves_the_run_unjudged() {
    let mut report = with_new_route(ab(&[10, 10, 10], &[10, 10, 10]));
    let served = report.pairs[1].head.groups["read"].clone();
    report.pairs[1]
        .base
        .groups
        .insert("create".to_owned(), served);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(2, verdict.outcome.code());
}
