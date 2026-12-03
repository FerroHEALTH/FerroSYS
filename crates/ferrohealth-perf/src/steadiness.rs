// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whether a load phase, or the head over the base, held steady from the
//! first half of its window to the second.

use std::collections::BTreeMap;

use hdrhistogram::Histogram;
use serde::{Deserialize, Serialize};

use crate::quantile::{Quantile, QuantileName, open_above, quantile};

/// The band within which the second half's p50 and p95 must lie, as a
/// share of the first half's.
pub const STEADY: (f64, f64) = (0.8, 1.25);

/// The second half's p50 and p95 over the first's, of each group, each with
/// the interval the halves' 95 % intervals bound it to.
///
/// Each group is judged on its own, so how a plan weights its groups cannot
/// move the verdict: the median of a mix of fast and slow groups in about
/// equal shares falls between them and moves from half to half while every
/// group holds steady. A group refuses the window only when its interval
/// lies wholly outside [`STEADY`], so the p95 of a few dozen samples, whose
/// interval reaches the largest of them, cannot refuse it on noise; and the
/// window is steady only when the group carrying the most samples is judged
/// steady on an interval narrow enough to say so. No specification governs
/// this: our own design.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Steadiness {
    /// The steadiness of each group, by name.
    pub groups: BTreeMap<String, GroupSteadiness>,
}

/// One group's ratios and the samples they rest on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GroupSteadiness {
    /// The samples of the group's halves; over another arm, the fewer of
    /// the two arms'.
    pub samples: u64,
    /// The p50 ratio, when both halves resolve it.
    pub p50: Option<Ratio>,
    /// The p95 ratio, when both halves resolve it.
    pub p95: Option<Ratio>,
}

/// One quantile's second half over its first.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ratio {
    /// The ratio of the point estimates.
    pub value: f64,
    /// The lowest ratio the two halves' intervals allow; 0 when the
    /// earlier half's interval is open above, whose upper bound is not
    /// known ([`open_above`]).
    pub low: f64,
    /// The highest ratio the two halves' intervals allow; none when the
    /// later half's interval is open above.
    pub high: Option<f64>,
}

/// What a group's ratios say about the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judgement {
    /// A ratio's interval lies wholly outside [`STEADY`].
    Refuses,
    /// Every ratio narrow enough to judge lies within [`STEADY`], and one
    /// does.
    Steady,
    /// No ratio is narrow enough to judge, or one narrow enough straddles
    /// the edge of [`STEADY`].
    Unjudged,
}

impl Ratio {
    /// Quantile `name` of the `later` half over the `earlier`, when both
    /// resolve and the earlier half's lower bound is above zero. The upper
    /// end of an interval open above bounds nothing, so it never narrows
    /// the ratio's interval.
    pub(crate) fn of(
        earlier: &Histogram<u64>,
        later: &Histogram<u64>,
        name: QuantileName,
    ) -> Option<Self> {
        let (
            Quantile::Resolved {
                value_ms: a,
                low_ms: a_low,
                high_ms: a_high,
                ..
            },
            Quantile::Resolved {
                value_ms: b,
                low_ms: b_low,
                high_ms: b_high,
                ..
            },
        ) = (quantile(earlier, name), quantile(later, name))
        else {
            return None;
        };
        (a_low > 0.0).then(|| Self {
            value: b / a,
            low: if open_above(earlier.len(), name) {
                0.0
            } else {
                b_low / a_high
            },
            high: (!open_above(later.len(), name)).then(|| b_high / a_low),
        })
    }

    /// `self` over `other`, its interval the widest the two allow.
    fn over(self, other: Self) -> Option<Self> {
        (other.value > 0.0).then(|| Self {
            value: self.value / other.value,
            low: other.high.map_or(0.0, |high| self.low / high),
            high: self
                .high
                .filter(|_| other.low > 0.0)
                .map(|high| high / other.low),
        })
    }

    /// Whether the interval lies wholly outside [`STEADY`].
    #[must_use]
    pub fn refuses(self) -> bool {
        self.high.is_some_and(|high| high < STEADY.0) || self.low > STEADY.1
    }

    /// Whether the interval is no wider than [`STEADY`] itself, so it can
    /// tell a steady window from a drifting one.
    #[must_use]
    pub fn informative(self) -> bool {
        self.high
            .is_some_and(|high| high <= self.low * (STEADY.1 / STEADY.0))
    }

    /// Whether the interval is informative and its point lies within
    /// [`STEADY`].
    #[must_use]
    pub fn steady(self) -> bool {
        self.informative() && (STEADY.0..=STEADY.1).contains(&self.value)
    }
}

impl GroupSteadiness {
    /// The ratios that exist.
    fn ratios(self) -> impl Iterator<Item = Ratio> {
        [self.p50, self.p95].into_iter().flatten()
    }

    /// What the group's ratios say about the window.
    #[must_use]
    pub fn judgement(self) -> Judgement {
        if self.ratios().any(Ratio::refuses) {
            Judgement::Refuses
        } else if self.ratios().any(Ratio::steady)
            && self.ratios().all(|r| r.steady() || !r.informative())
        {
            Judgement::Steady
        } else {
            Judgement::Unjudged
        }
    }

    /// Each ratio of `self` over the same ratio of `other`.
    fn over(self, other: Self) -> Self {
        let over = |a: Option<Ratio>, b: Option<Ratio>| a?.over(b?);
        Self {
            samples: self.samples.min(other.samples),
            p50: over(self.p50, other.p50),
            p95: over(self.p95, other.p95),
        }
    }
}

impl Steadiness {
    /// Whether no group refuses the window and a group carrying the most
    /// samples is judged steady.
    #[must_use]
    pub fn steady(&self) -> bool {
        self.refusing().next().is_none()
            && self
                .largest()
                .any(|(_, group)| group.judgement() == Judgement::Steady)
    }

    /// The groups that refuse the window, by name.
    pub fn refusing(&self) -> impl Iterator<Item = (&str, &GroupSteadiness)> {
        self.groups
            .iter()
            .filter(|(_, group)| group.judgement() == Judgement::Refuses)
            .map(|(name, group)| (name.as_str(), group))
    }

    /// The groups carrying the most samples, by name.
    pub fn largest(&self) -> impl Iterator<Item = (&str, &GroupSteadiness)> {
        let most = self.groups.values().map(|g| g.samples).max().unwrap_or(0);
        self.groups
            .iter()
            .filter(move |(_, group)| group.samples == most)
            .map(|(name, group)| (name.as_str(), group))
    }

    /// The steadiness of one arm over another's measured at the same time:
    /// each group's ratios of `self` over the same group's of `other`. A
    /// drift of the host reaches both arms and cancels; what is left is how
    /// far the comparison of the two moved from the first half to the
    /// second. A group only one arm holds is left out.
    #[must_use]
    pub fn over(&self, other: &Self) -> Self {
        Self {
            groups: self
                .groups
                .iter()
                .filter_map(|(name, group)| {
                    other
                        .groups
                        .get(name)
                        .map(|base| (name.clone(), group.over(*base)))
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::histogram;
    use std::time::Duration;

    /// `n` samples of `ms` milliseconds.
    fn flat(n: u64, ms: u64) -> Histogram<u64> {
        let mut samples = histogram::empty();
        for _ in 0..n {
            histogram::record(&mut samples, Duration::from_millis(ms));
        }
        samples
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn an_earlier_half_open_above_bounds_the_ratio_by_nothing_below() {
        // A p95 over 20 samples has its upper rank at 21: open above.
        assert!(open_above(20, QuantileName::P95));
        let ratio = Ratio::of(&flat(20, 10), &flat(1_000, 14), QuantileName::P95).unwrap();
        assert!(close(ratio.value, 1.4), "{ratio:?}");
        assert!(ratio.low.abs() < f64::EPSILON, "{ratio:?}");
        assert!(close(ratio.high.unwrap(), 1.4), "{ratio:?}");
        assert!(!ratio.refuses(), "the open half cannot refuse: {ratio:?}");
        assert!(!ratio.informative(), "{ratio:?}");
    }

    #[test]
    fn a_later_half_open_above_has_no_upper_bound() {
        let faster = Ratio::of(&flat(1_000, 10), &flat(20, 5), QuantileName::P95).unwrap();
        assert_eq!(None, faster.high, "{faster:?}");
        assert!(!faster.refuses(), "no known upper bound lies below 0.8");
        assert!(!faster.informative(), "{faster:?}");
        // A later half slower on its known lower bound still refuses: the
        // refusal rests on two closed ends.
        let slower = Ratio::of(&flat(1_000, 10), &flat(20, 20), QuantileName::P95).unwrap();
        assert!(close(slower.low, 2.0), "{slower:?}");
        assert!(slower.refuses(), "{slower:?}");
    }

    #[test]
    fn both_halves_open_above_never_refuse() {
        for later_ms in [1, 10, 100] {
            let ratio = Ratio::of(&flat(20, 10), &flat(20, later_ms), QuantileName::P95).unwrap();
            assert!(ratio.low.abs() < f64::EPSILON, "{ratio:?}");
            assert_eq!(None, ratio.high, "{ratio:?}");
            assert!(!ratio.refuses(), "{later_ms} ms: {ratio:?}");
        }
    }

    #[test]
    fn closed_halves_keep_their_bounds() {
        let ratio = Ratio::of(&flat(1_000, 10), &flat(1_000, 20), QuantileName::P95).unwrap();
        assert!(
            close(ratio.low, 2.0) && close(ratio.high.unwrap(), 2.0),
            "{ratio:?}"
        );
        assert!(ratio.refuses() && ratio.informative(), "{ratio:?}");
        let steady = Ratio::of(&flat(1_000, 10), &flat(1_000, 11), QuantileName::P95).unwrap();
        assert!(steady.steady() && !steady.refuses(), "{steady:?}");
    }

    #[test]
    fn an_unknown_bound_carries_through_the_head_over_the_base() {
        let closed = Ratio {
            value: 2.0,
            low: 1.9,
            high: Some(2.1),
        };
        let open_high = Ratio {
            value: 1.0,
            low: 0.9,
            high: None,
        };
        let open_low = Ratio {
            value: 1.0,
            low: 0.0,
            high: Some(1.1),
        };
        let over_open_high = closed.over(open_high).unwrap();
        assert!(
            over_open_high.low.abs() < f64::EPSILON,
            "{over_open_high:?}"
        );
        assert!(!over_open_high.refuses(), "{over_open_high:?}");
        let over_open_low = closed.over(open_low).unwrap();
        assert_eq!(None, over_open_low.high, "{over_open_low:?}");
        assert!(over_open_low.low > 1.7, "{over_open_low:?}");
        assert!(
            over_open_low.refuses(),
            "closed ends still refuse: {over_open_low:?}"
        );
        let open_over_closed = open_high.over(closed).unwrap();
        assert_eq!(None, open_over_closed.high, "{open_over_closed:?}");
        assert!(!open_over_closed.refuses(), "{open_over_closed:?}");
        let both = closed.over(closed).unwrap();
        assert!(close(both.low, 1.9 / 2.1) && close(both.high.unwrap(), 2.1 / 1.9));
        assert!(both.steady(), "{both:?}");
    }
}
