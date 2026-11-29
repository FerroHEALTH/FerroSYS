// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The judgement of an A/B run: which pairs are judged, and each metric of
//! the head over the base.

use std::collections::BTreeMap;

use crate::baseline::across;
use crate::compare::{Check, Findings, Limit, Verdict, add_failures, lag_problem, unsteady};
use crate::metric::{self, Metric};
use crate::report::ReportError;

use super::{AbReport, Arm, Pair};

/// The metrics of every phase of `arm` that did not stall, and of each
/// pair, `None` for an arm whose phase stalled.
type Measured = (
    Vec<BTreeMap<Metric, f64>>,
    Vec<Option<BTreeMap<Metric, f64>>>,
);

fn measured(pairs: &[&Pair], arm: Arm) -> Result<Measured, ReportError> {
    let mut phases = Vec::new();
    let mut by_pair = Vec::new();
    for pair in pairs {
        let phase = pair.of(arm);
        if phase.stalled() {
            by_pair.push(None);
        } else {
            let metrics = metric::of(phase)?;
            phases.push(metrics.clone());
            by_pair.push(Some(metrics));
        }
    }
    Ok((phases, by_pair))
}

/// Judges `report`: the head's idle limits, the requests the head answered
/// other than expected, and every load metric of the head over the base.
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
    let judged = judged_pairs(report, &mut problems, &mut warnings)?;
    saturation(report, &mut checks, &mut problems);
    let (base_phases, base_pairs) = measured(&judged, Arm::Base)?;
    let (head_phases, head_pairs) = measured(&judged, Arm::Head)?;
    let (base, base_noise) = across(&base_phases);
    let (head, head_noise) = across(&head_phases);
    for (metric, measured) in &head {
        let Some(reference) = base.get(metric).copied() else {
            warnings.push(format!(
                "{metric} was not measured on the base, so it is not judged"
            ));
            continue;
        };
        let at = |phase: &Option<BTreeMap<Metric, f64>>| phase.as_ref()?.get(metric).copied();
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
        let (mut runs, mut breached) = (0_u32, 0_u32);
        for (b, h) in base_pairs.iter().zip(&head_pairs) {
            if let (Some(b), Some(h)) = (at(b), at(h)) {
                runs = runs.saturating_add(1);
                breached = breached.saturating_add(u32::from(limit.breached(b, h)));
            }
        }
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
                "{}; breached in {breached} of {runs} pairs",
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
    for (arm, targets) in [(Arm::Base, &report.base), (Arm::Head, &report.head)] {
        if targets.len() < 2 {
            warnings.push(format!(
                "the {arm} ran on one instance, so a difference between two instances of one \
                 build is not in the noise floor: give it two or more"
            ));
        }
    }
    for metric in base.keys().filter(|metric| !head.contains_key(*metric)) {
        warnings.push(format!(
            "{metric} was measured on the base only, so it is not judged"
        ));
    }
    let failures = failures_of(report, Arm::Head);
    for (group, kinds) in failures_of(report, Arm::Base) {
        for (kind, count) in kinds {
            warnings.push(format!(
                "the base answered {count} {group} request(s) other than expected ({kind})"
            ));
        }
    }
    Ok(Findings {
        checks,
        problems,
        warnings,
    }
    .verdict(failures))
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

/// The requests `arm` answered other than expected over all its phases, by
/// group and kind.
fn failures_of(report: &AbReport, arm: Arm) -> BTreeMap<String, BTreeMap<String, u64>> {
    let mut failures = BTreeMap::new();
    for pair in &report.pairs {
        add_failures(&mut failures, &pair.of(arm).failures);
    }
    failures
}
