// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whether a load phase, or the head over the base, held steady from the
//! first half of its window to the second.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::quantile::Quantile;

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
    /// The lowest ratio the two halves' intervals allow.
    pub low: f64,
    /// The highest ratio the two halves' intervals allow.
    pub high: f64,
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
    /// The ratio of `later` over `earlier`, when both resolve and `earlier`
    /// is above zero.
    pub(crate) fn of(earlier: &Quantile, later: &Quantile) -> Option<Self> {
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
        ) = (earlier, later)
        else {
            return None;
        };
        (*a_low > 0.0).then(|| Self {
            value: b / a,
            low: b_low / a_high,
            high: b_high / a_low,
        })
    }

    /// `self` over `other`, its interval the widest the two allow.
    fn over(self, other: Self) -> Option<Self> {
        (other.low > 0.0).then(|| Self {
            value: self.value / other.value,
            low: self.low / other.high,
            high: self.high / other.low,
        })
    }

    /// Whether the interval lies wholly outside [`STEADY`].
    #[must_use]
    pub fn refuses(self) -> bool {
        self.high < STEADY.0 || self.low > STEADY.1
    }

    /// Whether the interval is no wider than [`STEADY`] itself, so it can
    /// tell a steady window from a drifting one.
    #[must_use]
    pub fn informative(self) -> bool {
        self.high <= self.low * (STEADY.1 / STEADY.0)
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
