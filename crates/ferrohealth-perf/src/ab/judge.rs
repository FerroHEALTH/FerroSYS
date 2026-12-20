// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The judgement of an A/B run: which pairs are judged, and each metric of
//! the head over the base.

use std::collections::{BTreeMap, BTreeSet};

use http::StatusCode;

use crate::baseline::across;
use crate::compare::{
    Check, Findings, Limit, Verdict, add_failures, lag_problem, stalled_failures, unsteady,
};
use crate::metric::{self, Interval, Metric};
use crate::report::ReportError;

use super::{AbReport, Arm, Pair};

/// The metrics of one phase, with the interval of each latency quantile.
type PhaseMetrics = (BTreeMap<Metric, f64>, BTreeMap<Metric, Interval>);

/// The metrics of every phase of `arm` that did not stall, and of each
/// pair, `None` for an arm whose phase stalled.
type Measured = (Vec<BTreeMap<Metric, f64>>, Vec<Option<PhaseMetrics>>);

fn measured(pairs: &[&Pair], arm: Arm) -> Result<Measured, ReportError> {
    let mut phases = Vec::new();
    let mut by_pair = Vec::new();
    for pair in pairs {
        let phase = pair.of(arm);
        if phase.stalled() {
            by_pair.push(None);
        } else {
            let metrics = metric::of(phase)?;
            let intervals = metric::latencies(phase)?
                .into_iter()
                .map(|(metric, (_, interval))| (metric, interval))
                .collect();
            phases.push(metrics.clone());
            by_pair.push(Some((metrics, intervals)));
        }
    }
    Ok((phases, by_pair))
}

/// What one pair shows of a metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shows {
    /// The head is worse than the base by more than the limit.
    Breach,
    /// The head's point estimate is worse by more than the limit, while
    /// the two 95 % intervals, scaled by it, overlap.
    Overlap,
    /// The base's interval is open above, so its upper bound is not known
    /// and no head can be shown above it.
    OpenBase,
    /// The head is within the limit.
    Within,
}

/// What a pair shows of a metric measured at `base` and `head`, with each
/// arm's interval when the metric is a latency quantile. A latency
/// quantile breaches only when the head's interval lies wholly above the
/// base's scaled by the limit.
// NOTE: Schenker and Gentleman, The American Statistician 55(3), 2001: two 95 % intervals that do not overlap show a difference at the 5 % level or stronger.
pub(crate) fn shows(
    limit: &Limit,
    (base, base_interval): (f64, Option<Interval>),
    (head, head_interval): (f64, Option<Interval>),
) -> Shows {
    if !limit.breached(base, head) {
        return Shows::Within;
    }
    match (base_interval, head_interval) {
        (Some(base), Some(_)) if base.open_above => Shows::OpenBase,
        (Some(base), Some(head)) if !limit.breached(base.high_ms, head.low_ms) => Shows::Overlap,
        _ => Shows::Breach,
    }
}

/// Judges `report`: the head's idle limits, the requests the head answered
/// other than expected, and every load metric of the head over the base.
///
/// A base that answered any request other than expected leaves the run one
/// that cannot be judged, and the head's failures beside it are warnings.
/// A group the base answered only 404 is a route the change adds: its
/// latencies have no base to compare with, so it is held to the plan's
/// absolute budgets alone, its expected status and its timeout, and named
/// as new.
///
/// # Errors
///
/// [`ReportError::Histogram`] when a histogram of the report does not
/// decode.
pub fn judge(report: &AbReport) -> Result<Verdict, ReportError> {
    let Findings {
        mut checks,
        mut problems,
        mut warnings,
    } = Findings::idle(&report.idle);
    let head_failures = failures_of(report, Arm::Head, &mut warnings);
    let base_failures = failures_of(report, Arm::Base, &mut warnings);
    let new = new_routes(report, &base_failures, &mut warnings);
    let judged = judged_pairs(report, &mut problems, &mut warnings)?;
    saturation(report, &mut checks, &mut problems);
    let (base_phases, base_pairs) = measured(&judged, Arm::Base)?;
    let (head_phases, head_pairs) = measured(&judged, Arm::Head)?;
    let (base, base_noise) = across(&base_phases);
    let (head, head_noise) = across(&head_phases);
    for (metric, measured) in &head {
        if let Metric::Latency { group, .. } = metric
            && new.contains(group)
        {
            continue;
        }
        let Some(reference) = base.get(metric).copied() else {
            warnings.push(format!(
                "{metric} was not measured on the base, so it is not judged"
            ));
            continue;
        };
        let at = |phase: &Option<PhaseMetrics>| phase.as_ref()?.0.get(metric).copied();
        let ratios: Vec<BTreeMap<Metric, f64>> = base_pairs
            .iter()
            .zip(&head_pairs)
            .filter_map(|(b, h)| match (at(b), at(h)) {
                (Some(b), Some(h)) if b > 0.0 => Some(BTreeMap::from([(metric.clone(), h / b)])),
                _ => None,
            })
            .collect();
        let (pair_ratio, ratio_noise) = across(&ratios);
        let noise = |floors: &BTreeMap<Metric, f64>| floors.get(metric).copied().unwrap_or(1.0);
        let floor = noise(&base_noise)
            .max(noise(&head_noise))
            .max(noise(&ratio_noise));
        let tolerance = report.tolerance.of(metric.kind());
        let limit = Limit::new(metric.kind(), tolerance, floor);
        let Tally {
            runs,
            breached,
            unshown,
        } = tally(metric, &limit, &base_pairs, &head_pairs, &mut warnings);
        let ratio = pair_ratio
            .get(metric)
            .copied()
            .or_else(|| (reference > 0.0).then(|| measured / reference));
        let worse = ratio.is_some_and(|r| limit.breached(1.0, r));
        let passed = !(worse && breached.saturating_mul(2) > runs);
        checks.push(Check {
            name: metric.to_string(),
            measured: *measured,
            reference,
            threshold: limit.threshold(reference),
            rule: format!(
                "{}; breached in {breached} of {runs} pairs{unshown}",
                limit.rule("the base")
            ),
            passed,
            runs,
            breached,
            ratio,
            tolerance: Some(tolerance),
            floor: Some(floor),
        });
    }
    shape_warnings(report, &mut warnings);
    for metric in base.keys().filter(|metric| !head.contains_key(*metric)) {
        warnings.push(format!(
            "{metric} was measured on the base only, so it is not judged"
        ));
    }
    let failures = judged_failures(
        head_failures,
        base_failures,
        &new,
        &mut problems,
        &mut warnings,
    );
    Ok(Findings {
        checks,
        problems,
        warnings,
    }
    .verdict(failures))
}

/// The warnings of a run whose shape lets noise reach the verdict: an arm
/// on one instance, or a plan with an even count of items.
fn shape_warnings(report: &AbReport, warnings: &mut Vec<String>) {
    for (arm, targets) in [(Arm::Base, &report.base), (Arm::Head, &report.head)] {
        if targets.len() < 2 {
            warnings.push(format!(
                "the {arm} ran on one instance, so a difference between two instances of one \
                 build is not in the noise floor: give it two or more"
            ));
        }
    }
    let items = report.plan.requests;
    if items > 1 && items.is_multiple_of(2) {
        warnings.push(format!(
            "the plan sends {items} requests and messages, an even count, so the arm that \
             leads a pair meets the other arm's requests in another order than the one that \
             follows: give the plan an odd count"
        ));
    }
}

/// The pairs of one metric: those judged, those that breached, and the
/// rule's note on those worse on the point estimate that showed no breach.
struct Tally {
    runs: u32,
    breached: u32,
    unshown: String,
}

/// Counts what each pair shows of `metric` against `limit`, and warns of
/// every interval open above.
fn tally(
    metric: &Metric,
    limit: &Limit,
    base_pairs: &[Option<PhaseMetrics>],
    head_pairs: &[Option<PhaseMetrics>],
    warnings: &mut Vec<String>,
) -> Tally {
    let at = |phase: &Option<PhaseMetrics>| phase.as_ref()?.0.get(metric).copied();
    let interval = |phase: &Option<PhaseMetrics>| phase.as_ref()?.1.get(metric).copied();
    let (mut runs, mut breached) = (0_u32, 0_u32);
    let mut unshown = BTreeMap::<&str, Vec<usize>>::new();
    let mut open = BTreeMap::<Arm, Vec<usize>>::new();
    for (index, (bp, hp)) in base_pairs.iter().zip(head_pairs).enumerate() {
        let (Some(b), Some(h)) = (at(bp), at(hp)) else {
            continue;
        };
        let number = index.saturating_add(1);
        runs = runs.saturating_add(1);
        for (arm, phase) in [(Arm::Base, bp), (Arm::Head, hp)] {
            if interval(phase).is_some_and(|i| i.open_above) {
                open.entry(arm).or_default().push(number);
            }
        }
        let why = match shows(limit, (b, interval(bp)), (h, interval(hp))) {
            Shows::Breach => {
                breached = breached.saturating_add(1);
                continue;
            }
            Shows::Within => continue,
            Shows::Overlap => "their intervals overlap",
            Shows::OpenBase => "the base's interval is open above",
        };
        unshown.entry(why).or_default().push(number);
    }
    for (arm, numbers) in &open {
        warnings.push(format!(
            "{metric}: the {arm}'s 95 % interval is open above in pair(s) {}: its upper rank \
             lies past the slowest sample, so that sample decides the quantile; run the phase \
             longer for a closed interval",
            list(numbers)
        ));
    }
    let mut note = String::new();
    for (why, numbers) in &unshown {
        note.push_str("; worse on the point estimate in pair(s) ");
        note.push_str(&list(numbers));
        note.push_str(" where ");
        note.push_str(why);
        note.push_str(", which show no breach");
    }
    Tally {
        runs,
        breached,
        unshown: note,
    }
}

/// Pair numbers as a reader lists them.
fn list(numbers: &[usize]) -> String {
    numbers
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Why `pair` cannot be judged, each problem with the arm whose phase it
/// is, or none for the comparison of the two: a generator that fell behind,
/// a runner that stalled, a comparison that moved within the window.
///
/// # Errors
///
/// [`ReportError::Histogram`] when a histogram of the pair does not decode.
pub(crate) fn pair_problems(pair: &Pair) -> Result<Vec<(Option<Arm>, String)>, ReportError> {
    let mut found = Vec::new();
    for arm in [pair.first, pair.first.other()] {
        let phase = pair.of(arm);
        found.extend(lag_problem(phase).map(|problem| (Some(arm), problem)));
        if phase.stalled() {
            found.push((
                Some(arm),
                format!(
                    "the runner stalled: every route's p99 is over {} times its p50 at once, so \
                     the phase is not judged; re-run the job on a fresh runner",
                    phase.stall_ratio.unwrap_or(0.0)
                ),
            ));
        }
    }
    // NOTE: no specification governs this: our own design (#357); a drift of the host reaches both arms at once and cancels in the head over the base.
    let steadiness = pair.head.steadiness()?.over(&pair.base.steadiness()?);
    found.extend(
        unsteady(
            &steadiness,
            "the comparison is not steady: the head's second half over its first, over the \
             base's, on p50 and p95,",
        )
        .map(|problem| (None, problem)),
    );
    Ok(found)
}

/// The pairs the metrics are judged on. When the run holds the pairs it
/// wanted that can be judged, half led by each arm, those are judged and
/// each other pair is left out with a warning; otherwise every pair is
/// judged and each problem makes the run one that cannot be judged.
fn judged_pairs<'a>(
    report: &'a AbReport,
    problems: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<Vec<&'a Pair>, ReportError> {
    let mut found = Vec::new();
    let mut kept = BTreeMap::from([(Arm::Base, 0_u32), (Arm::Head, 0_u32)]);
    for (index, pair) in report.pairs.iter().enumerate() {
        let problems = pair_problems(pair)?;
        if problems.is_empty()
            && let Some(count) = kept.get_mut(&pair.first)
        {
            *count = count.saturating_add(1);
        }
        found.push((index, pair, problems));
    }
    let half = report.wanted.div_euclid(2);
    let replaced = report.wanted > 0 && kept.values().all(|count| *count >= half);
    let mut judged = Vec::new();
    for (index, pair, found) in found {
        let number = index.saturating_add(1);
        let lines = found.into_iter().map(|(arm, problem)| match arm {
            Some(arm) => format!("the {arm}'s phase of pair {number}: {problem}"),
            None => format!("pair {number}: {problem}"),
        });
        if !replaced {
            problems.extend(lines);
            judged.push(pair);
        } else if lines.len() == 0 {
            judged.push(pair);
        } else {
            warnings.extend(lines.map(|line| {
                format!("{line}; the pair is left out and a later pair led by the {} judged in its place", pair.first)
            }));
        }
    }
    Ok(judged)
}

/// The arms' saturation over every pair: a head that fell behind its
/// schedule where the base kept it fails, and a base that fell behind
/// cannot be compared with.
fn saturation(report: &AbReport, checks: &mut Vec<Check>, problems: &mut Vec<String>) {
    let mut saturated = BTreeMap::from([(Arm::Base, 0_u32), (Arm::Head, 0_u32)]);
    for pair in &report.pairs {
        for arm in [Arm::Base, Arm::Head] {
            if pair.of(arm).saturated
                && let Some(count) = saturated.get_mut(&arm)
            {
                *count = count.saturating_add(1);
            }
        }
    }
    let count = |arm| saturated.get(&arm).copied().unwrap_or(0);
    let pairs = u32::try_from(report.pairs.len()).unwrap_or(u32::MAX);
    if count(Arm::Base) > 0 {
        problems.push(format!(
            "the base fell behind the schedule in {} of {pairs} phases: the rate is too high \
             for this runner",
            count(Arm::Base)
        ));
    } else if count(Arm::Head) > 0 {
        checks.push(Check {
            name: "load.saturation".to_owned(),
            measured: f64::from(count(Arm::Head)),
            reference: 0.0,
            threshold: 0.0,
            rule: "an arrival waited past the saturation limit on the head and never on the base"
                .to_owned(),
            passed: false,
            runs: pairs,
            breached: count(Arm::Head),
            ratio: None,
            tolerance: None,
            floor: None,
        });
    }
}

/// The requests `arm` answered other than expected over its phases that did
/// not stall, by group and kind. A stalled phase is not judged, so its
/// failures are left out as its latencies are, each named in `warnings`.
fn failures_of(
    report: &AbReport,
    arm: Arm,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, BTreeMap<String, u64>> {
    let mut failures = BTreeMap::new();
    for (index, pair) in report.pairs.iter().enumerate() {
        let phase = pair.of(arm);
        if phase.stalled() {
            let at = format!(
                "the {arm}'s stalled phase of pair {}",
                index.saturating_add(1)
            );
            warnings.extend(stalled_failures(&at, &phase.failures));
        } else {
            add_failures(&mut failures, &phase.failures);
        }
    }
    failures
}

/// The groups the base answered with 404 and nothing else, none of them as
/// expected, in any phase: the routes the change adds. Each is named in
/// `warnings`.
// NOTE: no specification governs this: our own design (#693); a route the base does not serve has no base to compare with, so only the plan's absolute budgets judge it.
fn new_routes(
    report: &AbReport,
    base: &BTreeMap<String, BTreeMap<String, u64>>,
    warnings: &mut Vec<String>,
) -> BTreeSet<String> {
    let not_found = format!("status {}", StatusCode::NOT_FOUND.as_u16());
    let answered = |group: &str| {
        report.pairs.iter().any(|pair| {
            pair.base
                .groups
                .get(group)
                .is_some_and(|found| found.answered > 0)
        })
    };
    let new: BTreeSet<String> = base
        .iter()
        .filter(|(group, kinds)| kinds.keys().all(|kind| *kind == not_found) && !answered(group))
        .map(|(group, _)| group.clone())
        .collect();
    for group in &new {
        warnings.push(format!(
            "{group} is a new route: the base answered each of its requests 404, so it is \
             judged on the plan's absolute budgets alone, its status and its timeout, and its \
             latencies are not compared"
        ));
    }
    new
}

/// The head's requests answered other than expected that fail the run. A
/// base that answered any request other than expected outside the `new`
/// routes leaves the run one that cannot be judged: each of those failures
/// is a problem, and the head's failures beside it are warnings, so none is
/// returned.
// NOTE: no specification governs this: our own design (#690); a base that fails under load shows the runner failed, so the head's failures beside it are no breach.
fn judged_failures(
    head: BTreeMap<String, BTreeMap<String, u64>>,
    mut base: BTreeMap<String, BTreeMap<String, u64>>,
    new: &BTreeSet<String>,
    problems: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, BTreeMap<String, u64>> {
    base.retain(|group, _| !new.contains(group));
    if base.is_empty() {
        return head;
    }
    for (group, kinds) in &base {
        for (kind, count) in kinds {
            problems.push(format!(
                "the base answered {count} {group} request(s) other than expected ({kind}), \
                 so the head is not judged against it; re-run the job on a fresh runner"
            ));
        }
    }
    for (group, kinds) in &head {
        for (kind, count) in kinds {
            warnings.push(format!(
                "the head answered {count} {group} request(s) other than expected ({kind}); \
                 the base did too, so they are not counted"
            ));
        }
    }
    BTreeMap::new()
}
