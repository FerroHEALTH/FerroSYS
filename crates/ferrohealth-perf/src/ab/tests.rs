// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

mod order;

use super::judge::judge;
use super::*;
use crate::compare::Check;
use crate::compare::Outcome;
use crate::report::fixture;

/// An A/B report whose pair `i` measured the base at `base[i]` ms and the
/// head at `head[i]` ms, in alternating order, each arm on two instances.
fn ab(base: &[u64], head: &[u64]) -> AbReport {
    let run = fixture::report();
    let pairs = base
        .iter()
        .zip(head)
        .zip(0_u32..)
        .map(|((b, h), index)| {
            let instance = index.div_euclid(2) % 2;
            Pair {
                first: Arm::first_of(index),
                base_instance: instance,
                head_instance: instance,
                follower_start: 0,
                base: fixture::load(*b, 250),
                head: fixture::load(*h, 250),
            }
        })
        .collect();
    AbReport {
        schema: SCHEMA,
        tool: "0.0.0".to_owned(),
        started: run.started,
        finished: run.finished,
        host: run.host,
        plan: run.plan,
        tolerance: Tolerances::default(),
        base: vec![
            TargetInfo {
                process: "process 2".to_owned(),
                base_url: "http://127.0.0.1:8081".to_owned(),
                database: Some("base".to_owned()),
                mllp: None,
            },
            TargetInfo {
                process: "process 4".to_owned(),
                base_url: "http://127.0.0.1:8083".to_owned(),
                database: Some("base-2".to_owned()),
                mllp: None,
            },
        ],
        head: vec![
            run.target,
            TargetInfo {
                process: "process 3".to_owned(),
                base_url: "http://127.0.0.1:8082".to_owned(),
                database: Some("head-2".to_owned()),
                mllp: None,
            },
        ],
        idle: run.idle,
        pairs,
        wanted: 0,
        verdict: None,
    }
}

fn check<'a>(verdict: &'a Verdict, name: &str) -> &'a Check {
    verdict.checks.iter().find(|c| c.name == name).unwrap()
}

#[test]
fn equal_arms_pass() {
    let verdict = judge(&ab(&[10, 10, 10], &[10, 10, 10])).unwrap();
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
    let p50 = check(&verdict, "read.p50_ms");
    assert!((p50.ratio.unwrap() - 1.0).abs() < 1e-9, "{p50:?}");
    assert_eq!(Some(0.25), p50.tolerance);
    assert_eq!(Some(1.0), p50.floor);
    assert_eq!((3, 0), (p50.runs, p50.breached));
    assert!(verdict.warnings.is_empty(), "{:?}", verdict.warnings);
}

#[test]
fn a_real_slowdown_fails_in_every_pair() {
    let verdict = judge(&ab(&[10, 10, 10], &[14, 14, 14])).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
    assert_eq!(1, verdict.outcome.code());
    let p50 = check(&verdict, "read.p50_ms");
    assert!(!p50.passed, "{p50:?}");
    assert_eq!((3, 3), (p50.runs, p50.breached));
    assert!((p50.reference - 10.0).abs() < 0.05, "{p50:?}");
    assert!((p50.measured - 14.0).abs() < 0.05, "{p50:?}");
    assert!(
        (p50.threshold - p50.reference * 1.25).abs() < 1e-9,
        "{p50:?}"
    );
    assert!(
        p50.rule
            .starts_with("at most the base +25 % (noise floor 1.00); breached in 3 of 3"),
        "{}",
        p50.rule
    );
}

#[test]
fn a_slowdown_within_the_tolerance_passes() {
    let verdict = judge(&ab(&[10, 10, 10], &[12, 12, 12])).unwrap();
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
}

#[test]
fn noise_within_the_floor_passes() {
    // The base strays to 14 in one phase, so its floor is 1.4 and a head
    // 30 % slower stays within it.
    let verdict = judge(&ab(&[10, 10, 14], &[13, 13, 13])).unwrap();
    let p50 = check(&verdict, "read.p50_ms");
    assert!(p50.floor.unwrap() > 1.39, "{p50:?}");
    assert!(p50.passed, "{p50:?}");
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
}

#[test]
fn a_breach_in_one_pair_of_three_passes() {
    // One head phase strays: the floor widens, and one pair of three is no
    // majority.
    let verdict = judge(&ab(&[10, 10, 10], &[10, 20, 10])).unwrap();
    let p50 = check(&verdict, "read.p50_ms");
    assert!(p50.passed, "{p50:?}");
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
}

#[test]
fn the_alternation_order_is_recorded() {
    assert_eq!(
        vec![Arm::Base, Arm::Head, Arm::Base, Arm::Head],
        (0..4).map(Arm::first_of).collect::<Vec<_>>()
    );
    let report = ab(&[10, 10, 10], &[10, 10, 10]);
    let firsts: Vec<Arm> = report.pairs.iter().map(|pair| pair.first).collect();
    assert_eq!(vec![Arm::Base, Arm::Head, Arm::Base], firsts);
    let text = serde_json::to_string(&report).unwrap();
    assert!(text.contains("\"first\":\"head\""), "{text}");
    let summary = summary::ab_markdown(&report, &judge(&report).unwrap());
    assert!(
        summary.contains("(the base leads; the head leads; the base leads)"),
        "{summary}"
    );
}

#[test]
fn a_stalled_phase_cannot_be_judged_and_is_left_out() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[1].head = fixture::tailed(10, 500, 1000);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(2, verdict.outcome.code());
    assert!(
        verdict
            .problems
            .iter()
            .any(|p| p.starts_with("the head's phase of pair 2: the runner stalled")),
        "{:?}",
        verdict.problems
    );
    let p99 = check(&verdict, "read.p99_ms");
    assert_eq!(2, p99.runs, "the stalled pair is not judged: {p99:?}");
}

#[test]
fn a_window_that_moves_one_arm_cannot_be_judged() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    let mut slow_half = fixture::load(10, 250);
    let other = fixture::load(30, 250);
    let group = slow_half.groups.get_mut("read").unwrap();
    group
        .second_half
        .clone_from(&other.groups["read"].second_half);
    report.pairs[0].base = slow_half;
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert!(
        verdict
            .problems
            .iter()
            .any(|p| p.starts_with("pair 1: the comparison is not steady")),
        "{:?}",
        verdict.problems
    );
}

/// A load phase whose second half is `second` ms where its first is
/// `first` ms.
fn drifting(first: u64, second: u64) -> LoadReport {
    let mut phase = fixture::load(first, 250);
    let later = fixture::load(second, 250);
    let group = phase.groups.get_mut("read").unwrap();
    group
        .second_half
        .clone_from(&later.groups["read"].second_half);
    phase
}

#[test]
fn a_host_drift_that_reaches_both_arms_is_judged() {
    let mut report = ab(&[10, 10, 10, 10], &[10, 10, 10, 10]);
    report.pairs[1].base = drifting(10, 30);
    report.pairs[1].head = drifting(10, 31);
    let verdict = judge(&report).unwrap();
    assert!(
        !report.pairs[1].base.steadiness().unwrap().steady(),
        "each arm alone moved"
    );
    assert!(verdict.problems.is_empty(), "{:?}", verdict.problems);
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
}

#[test]
fn a_lag_over_the_phase_s_bound_cannot_be_judged() {
    let mut report = ab(&[10, 10], &[10, 10]);
    report.pairs[1].head.max_lag_ms = 25;
    report.pairs[1].head.lag_p99_ms = Some(25.5);
    report.pairs[0].base.max_lag_ms = 25;
    report.pairs[0].base.lag_p99_ms = Some(16.8);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(
        vec![
            "the head's phase of pair 2: the generator's lag p99 is 25.50 ms, over 25 ms: it \
             could not keep the schedule"
                .to_owned()
        ],
        verdict.problems
    );
}

#[test]
fn a_pair_measured_in_place_of_an_unjudgeable_one_is_judged() {
    let mut report = ab(&[10, 10, 10, 10, 10], &[10, 10, 10, 10, 10]);
    report.wanted = 4;
    report.pairs[1].head = drifting(10, 30);
    report.pairs[4].first = Arm::Head;
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
    assert!(verdict.problems.is_empty(), "{:?}", verdict.problems);
    assert!(
        verdict
            .warnings
            .iter()
            .any(|w| w.starts_with("pair 2: the comparison is not steady")
                && w.ends_with("a later pair led by the head judged in its place")),
        "{:?}",
        verdict.warnings
    );
    assert_eq!(
        4,
        check(&verdict, "read.p50_ms").runs,
        "the left-out pair is not judged"
    );
}

#[test]
fn a_replacement_led_by_the_other_arm_does_not_stand_in() {
    let mut report = ab(&[10, 10, 10, 10, 10], &[10, 10, 10, 10, 10]);
    report.wanted = 4;
    report.pairs[1].head = drifting(10, 30);
    report.pairs[4].first = Arm::Base;
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
    assert_eq!(
        5,
        check(&verdict, "read.p50_ms").runs,
        "every pair is judged"
    );
}

#[test]
fn a_breach_outranks_pairs_that_could_not_be_judged() {
    let mut report = ab(&[10, 10, 10, 10, 10, 10], &[14, 14, 14, 14, 14, 14]);
    report.wanted = 4;
    for pair in [0, 1, 4] {
        report.pairs[pair].head.lag_p99_ms = Some(40.0);
    }
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
}

#[test]
fn the_idle_check_is_absolute_against_the_head() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.idle.transactions_per_second = Some(8_000.0);
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome);
    let idle = check(&verdict, "idle.transactions_per_second");
    assert_eq!("absolute limit", idle.rule);
    assert!(idle.tolerance.is_none(), "{idle:?}");
}

#[test]
fn a_head_failure_fails_and_a_base_failure_is_a_note() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[0].base.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("status 404".to_owned(), 3)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
    assert!(
        verdict
            .warnings
            .iter()
            .any(|w| w.contains("the base answered 3 read request(s)")),
        "{:?}",
        verdict.warnings
    );
    report.pairs[2].head.failures.insert(
        "read".to_owned(),
        BTreeMap::from([("status 500".to_owned(), 1)]),
    );
    let verdict = judge(&report).unwrap();
    assert_eq!(Outcome::Fail, verdict.outcome);
    assert_eq!(Some(&1), verdict.failures["read"].get("status 500"));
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

#[test]
fn a_saturated_head_fails_and_a_saturated_base_cannot_be_judged() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.pairs[0].head.saturated = true;
    let verdict = judge(&report).unwrap();
    assert!(!check(&verdict, "load.saturation").passed);
    assert_eq!(Outcome::Fail, verdict.outcome);
    report.pairs[1].base.saturated = true;
    let verdict = judge(&report).unwrap();
    assert!(verdict.checks.iter().all(|c| c.name != "load.saturation"));
    assert_eq!(Outcome::Invalid, verdict.outcome, "{verdict:?}");
}

#[test]
fn a_metric_one_arm_lacks_is_a_note() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    for pair in &mut report.pairs {
        let group = pair.head.groups.remove("read").unwrap();
        pair.head.groups.insert("new".to_owned(), group);
    }
    let verdict = judge(&report).unwrap();
    assert!(
        verdict
            .warnings
            .iter()
            .any(|w| w == "new.p50_ms was not measured on the base, so it is not judged"),
        "{:?}",
        verdict.warnings
    );
    assert!(
        verdict
            .warnings
            .iter()
            .any(|w| w == "read.p50_ms was measured on the base only, so it is not judged"),
        "{:?}",
        verdict.warnings
    );
}

#[test]
fn the_summary_shows_base_head_ratio_tolerance_and_floor() {
    let report = ab(&[10, 10, 10], &[14, 14, 14]);
    let verdict = judge(&report).unwrap();
    let text = summary::ab_markdown(&report, &verdict);
    assert!(
        text.starts_with("## ferrohealth-perf: the A/B run failed\n"),
        "{text}"
    );
    assert!(
        text.contains(
            "| Metric | Base | Head | Ratio | Tolerance | Floor | Threshold | Breached | Result |"
        ),
        "{text}"
    );
    assert!(
        text.contains("| read.p50_ms | 10.007 | 14.007 | 1.40 | 25 % | 1.00 |"),
        "{text}"
    );
    assert!(text.contains("| 3 of 3 pairs | FAIL |"), "{text}");
    assert!(text.contains("| idle.cpu_percent |"), "{text}");
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_report_round_trips_through_its_file() {
    let mut report = ab(&[10, 10, 10], &[10, 10, 10]);
    report.verdict = Some(judge(&report).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = crate::report::write(&report, dir.path(), "20261108T100000Z").unwrap();
    assert_eq!(report, AbReport::read(&path).unwrap());
    assert_eq!(
        report,
        AbReport::read(&dir.path().join("latest.json")).unwrap()
    );
    let mut newer = serde_json::to_value(&report).unwrap();
    newer["schema"] = serde_json::Value::from(9);
    std::fs::write(&path, newer.to_string()).unwrap();
    assert!(matches!(AbReport::read(&path), Err(ReportError::Schema(9))));
}

// NOTE: no specification governs this: our own design; one instance of a build can sit 30 %
// slower than another for a whole run, which alternating instances keeps out of the verdict.
#[test]
fn an_offset_on_one_head_instance_does_not_breach() {
    let report = ab(&[10, 10, 10, 10], &[10, 10, 13, 13]);
    assert_eq!(
        vec![(0, 0), (0, 0), (1, 1), (1, 1)],
        report
            .pairs
            .iter()
            .map(|p| (p.base_instance, p.head_instance))
            .collect::<Vec<_>>()
    );
    let verdict = judge(&report).unwrap();
    let p50 = check(&verdict, "read.p50_ms");
    assert!((p50.ratio.unwrap() - 1.15).abs() < 0.01, "{p50:?}");
    assert!(p50.floor.unwrap() > 1.12, "{p50:?}");
    assert!(p50.passed, "{p50:?}");
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
    let verdict = judge(&ab(&[10, 10, 13, 13], &[10, 10, 10, 10])).unwrap();
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
}

#[test]
fn a_regression_on_every_head_instance_breaches_beside_an_instance_offset() {
    let verdict = judge(&ab(&[10, 10, 10, 10], &[14, 14, 18, 18])).unwrap();
    let p50 = check(&verdict, "read.p50_ms");
    assert!((p50.ratio.unwrap() - 1.6).abs() < 0.01, "{p50:?}");
    assert!(!p50.passed, "{p50:?}");
    assert_eq!((4, 4), (p50.runs, p50.breached));
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
}

#[test]
fn the_median_of_the_pair_ratios_is_judged() {
    // The host slows both arms in the last two pairs; each pair holds the
    // head 20 % over the base, and the ratio of the medians would say 1.13.
    let verdict = judge(&ab(&[10, 10, 30, 30], &[12, 12, 36, 36])).unwrap();
    let p50 = check(&verdict, "read.p50_ms");
    assert!((p50.ratio.unwrap() - 1.2).abs() < 0.01, "{p50:?}");
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
}

#[test]
fn an_arm_on_one_instance_is_a_note() {
    let mut report = ab(&[10, 10], &[10, 10]);
    report.base.truncate(1);
    let verdict = judge(&report).unwrap();
    assert_eq!(
        vec![
            "the base ran on one instance, so a difference between two instances of one build \
             is not in the noise floor: give it two or more"
                .to_owned()
        ],
        verdict.warnings
    );
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test's fixtures and wire assertions are JSON"
)]
fn a_report_of_schema_1_reads_as_one_instance_per_arm() {
    let report = ab(&[10, 10], &[10, 10]);
    let mut old = serde_json::to_value(&report).unwrap();
    old["schema"] = serde_json::Value::from(1);
    old["base"] = old["base"][0].clone();
    old["head"] = old["head"][0].clone();
    for pair in old["pairs"].as_array_mut().unwrap() {
        let pair = pair.as_object_mut().unwrap();
        pair.remove("base_instance");
        pair.remove("head_instance");
    }
    old["values"] = serde_json::json!({"base": {"ITEM_ID": "b-1"}, "head": {"ITEM_ID": "h-1"}});
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.json");
    std::fs::write(&path, old.to_string()).unwrap();
    let read = AbReport::read(&path).unwrap();
    assert_eq!((1, 1, 1), (read.schema, read.base.len(), read.head.len()));
    assert_eq!(report.base[0], read.base[0]);
    assert!(
        read.pairs
            .iter()
            .all(|p| p.base_instance == 0 && p.head_instance == 0)
    );
    let values = recorded_values(&path).unwrap();
    assert_eq!(Some("b-1"), values.base[0].get("ITEM_ID"));
    assert_eq!(Some("h-1"), values.head[0].get("ITEM_ID"));
}

#[test]
fn a_run_measures_an_even_count_of_pairs() {
    assert_eq!(
        vec![2, 2, 2, 4, 4, 6, 6],
        [0, 1, 2, 3, 4, 5, 6].map(even_pairs).to_vec()
    );
    assert_eq!(u32::MAX - 1, even_pairs(u32::MAX));
    assert!(DEFAULT_PAIRS.is_multiple_of(2));
}

/// A load phase whose group `read` holds the latencies `half(i)` µs for
/// `i` in `1..=n` in each half, so the whole window holds each value twice.
fn shaped(n: u64, half: impl Fn(u64) -> u64) -> LoadReport {
    let mut phase = fixture::load(1, n);
    let mut samples = crate::histogram::empty();
    for i in 1..=n {
        crate::histogram::record(&mut samples, Duration::from_micros(half(i)));
    }
    phase.groups.insert(
        "read".to_owned(),
        crate::report::GroupReport::new(2 * n, &samples, &samples).unwrap(),
    );
    phase
}

/// The base's tail: 1 ms up to sample 492 of 500, then one more
/// millisecond a sample, so over the 1,000 of the window the p99 (rank
/// 990) is 4 ms and its interval (ranks 983 to 997) 1 to 8 ms.
fn base_tail(i: u64) -> u64 {
    1_000 + i.saturating_sub(492) * 1_000
}

/// A report of four pairs, each arm measured by `base` and `head`.
fn shaped_ab(base: &dyn Fn() -> LoadReport, head: &dyn Fn() -> LoadReport) -> AbReport {
    let mut report = ab(&[1, 1, 1, 1], &[1, 1, 1, 1]);
    for pair in &mut report.pairs {
        pair.base = base();
        pair.head = head();
    }
    report
}

#[test]
fn a_p99_worse_on_its_point_estimate_with_overlapping_intervals_passes() {
    // The head's p99 is 7 ms against the base's 4 ms, a ratio of 1.75, but
    // its interval, 2.5 to 13 ms, overlaps the base's 1 to 8 ms scaled by
    // +25 %, as in every pair of FerroTERM run 46862804585.
    let head_tail = |i: u64| 1_000 + i.saturating_sub(491) * 1_500;
    let report = shaped_ab(&|| shaped(500, base_tail), &|| shaped(500, head_tail));
    let verdict = judge(&report).unwrap();
    let p99 = check(&verdict, "read.p99_ms");
    assert!(p99.ratio.unwrap() > 1.7, "{p99:?}");
    assert_eq!((4, 0), (p99.runs, p99.breached), "{p99:?}");
    assert!(p99.passed, "{p99:?}");
    assert!(
        p99.rule.ends_with(
            "breached in 0 of 4 pairs; worse on the point estimate in pair(s) 1, 2, 3, 4 where \
             their intervals overlap, which show no breach"
        ),
        "{}",
        p99.rule
    );
    assert_eq!(Outcome::Pass, verdict.outcome, "{verdict:?}");
    assert!(
        verdict.warnings.is_empty(),
        "closed: {:?}",
        verdict.warnings
    );
}

#[test]
fn a_p99_whose_interval_lies_above_the_base_s_fails() {
    // Every head sample is 10 ms slower: its p99 interval, 11 to 18 ms,
    // lies above the base's 1 to 8 ms scaled by +25 %.
    let head_tail = |i: u64| base_tail(i) + 10_000;
    let report = shaped_ab(&|| shaped(500, base_tail), &|| shaped(500, head_tail));
    let verdict = judge(&report).unwrap();
    let p99 = check(&verdict, "read.p99_ms");
    assert_eq!((4, 4), (p99.runs, p99.breached), "{p99:?}");
    assert!(!p99.passed, "{p99:?}");
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
}

#[test]
fn an_interval_open_above_decides_no_breach_and_is_reported() {
    // 333 samples a window, as in the issue: the p99's upper rank, 334,
    // lies past the slowest sample on both arms.
    let report = shaped_ab(&|| shaped_window(333, 1_000), &|| {
        shaped_window(333, 50_000)
    });
    let verdict = judge(&report).unwrap();
    let p99 = check(&verdict, "read.p99_ms");
    assert_eq!((4, 0), (p99.runs, p99.breached), "{p99:?}");
    assert!(
        p99.rule.ends_with(
            "worse on the point estimate in pair(s) 1, 2, 3, 4 where the base's interval is open \
             above, which show no breach"
        ),
        "{}",
        p99.rule
    );
    for arm in ["base", "head"] {
        assert!(
            verdict.warnings.iter().any(|w| w.starts_with(&format!(
                "read.p99_ms: the {arm}'s 95 % interval is open above in pair(s) 1, 2, 3, 4"
            ))),
            "{:?}",
            verdict.warnings
        );
    }
    // The head is fifty times slower on every quantile, so the closed p50
    // and p95 intervals still fail the run.
    assert_eq!((4, 4), {
        let p50 = check(&verdict, "read.p50_ms");
        (p50.runs, p50.breached)
    });
    assert_eq!(Outcome::Fail, verdict.outcome, "{verdict:?}");
}

/// A load phase of `n` samples over the window at `ms` µs each, its five
/// slowest one more millisecond each, split between the halves in turn.
fn shaped_window(n: u64, us: u64) -> LoadReport {
    let mut phase = fixture::load(1, n);
    let (mut first, mut second) = (crate::histogram::empty(), crate::histogram::empty());
    for i in 1..=n {
        let value = us + i.saturating_sub(n - 5) * 1_000;
        let half = if i % 2 == 0 { &mut second } else { &mut first };
        crate::histogram::record(half, Duration::from_micros(value));
    }
    phase.groups.insert(
        "read".to_owned(),
        crate::report::GroupReport::new(n, &first, &second).unwrap(),
    );
    phase
}

#[test]
fn a_pair_shows_a_breach_only_past_the_scaled_interval() {
    use super::judge::{Shows, shows};
    use crate::compare::Limit;
    use crate::metric::{Interval, Kind};
    let limit = Limit::new(Kind::Latency, 0.25, 1.0);
    let closed = |low_ms, high_ms| {
        Some(Interval {
            low_ms,
            high_ms,
            open_above: false,
        })
    };
    let base = (4.0, closed(1.0, 8.0));
    assert_eq!(
        Shows::Within,
        shows(&limit, base, (5.0, closed(11.0, 12.0))),
        "point within"
    );
    assert_eq!(
        Shows::Overlap,
        shows(&limit, base, (7.0, closed(10.0, 13.0))),
        "at the edge"
    );
    assert_eq!(
        Shows::Breach,
        shows(&limit, base, (7.0, closed(10.001, 13.0))),
        "past it"
    );
    assert_eq!(
        Shows::Breach,
        shows(&limit, (4.0, None), (7.0, None)),
        "no interval"
    );
    let open = Some(Interval {
        low_ms: 1.0,
        high_ms: 8.0,
        open_above: true,
    });
    assert_eq!(
        Shows::OpenBase,
        shows(&limit, (4.0, open), (70.0, closed(60.0, 80.0)))
    );
    assert_eq!(
        Shows::Within,
        shows(&limit, (4.0, open), (4.0, closed(1.0, 8.0)))
    );
    let head_open = Some(Interval {
        low_ms: 11.0,
        high_ms: 12.0,
        open_above: true,
    });
    assert_eq!(
        Shows::Breach,
        shows(&limit, base, (11.5, head_open)),
        "head's low decides"
    );
}
