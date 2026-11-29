// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The instances of one arm, which the pairs take in turn.
//!
//! Two instances of one build on one host can differ by 20 to 30 % on some
//! groups for a whole run, the slower one changing from run to run, while
//! the phases of one instance agree. Measured on one instance per arm, that
//! difference reads as a change of the code, and the spread of one arm's
//! phases never shows it. With two instances or more per arm the pairs take
//! them in turn, so each arm's phases and the head's ratio over the base
//! across the pairs carry the difference, and the noise floor holds it. An
//! instance is whatever the product starts for one arm: its server and
//! everything only that server uses. No specification governs this: our own
//! design.

/// At least one item, taken in turn by the pairs of a run.
#[derive(Debug, Clone)]
pub struct Instances<T> {
    first: T,
    more: Vec<T>,
}

impl<T> Instances<T> {
    /// `first`, then each of `more`.
    #[must_use]
    pub fn new(first: T, more: Vec<T>) -> Self {
        Self { first, more }
    }

    /// One instance.
    #[must_use]
    pub fn one(first: T) -> Self {
        Self::new(first, Vec::new())
    }

    /// Instances from `items`, none when it is empty.
    #[must_use]
    pub fn from_vec(mut items: Vec<T>) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let first = items.remove(0);
        Some(Self::new(first, items))
    }

    /// How many there are, at least one.
    #[must_use]
    pub fn count(&self) -> usize {
        self.more.len().saturating_add(1)
    }

    /// The first.
    #[must_use]
    pub fn first(&self) -> &T {
        &self.first
    }

    /// Each, in order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        std::iter::once(&self.first).chain(&self.more)
    }

    /// The index and the item pair `pair` takes: one instance for two pairs
    /// in a row, so each instance meets both arms leading, then the next.
    #[must_use]
    pub fn of_pair(&self, pair: u32) -> (u32, &T) {
        let turn = usize::try_from(pair.div_euclid(2)).unwrap_or(usize::MAX);
        let index = turn % self.count();
        match index.checked_sub(1).and_then(|at| self.more.get(at)) {
            Some(item) => (u32::try_from(index).unwrap_or(u32::MAX), item),
            None => (0, &self.first),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_pairs_in_a_row_take_one_instance() {
        let instances = Instances::new("a", vec!["b"]);
        let taken: Vec<(u32, &str)> = (0..6)
            .map(|pair| {
                let (index, item) = instances.of_pair(pair);
                (index, *item)
            })
            .collect();
        assert_eq!(
            vec![(0, "a"), (0, "a"), (1, "b"), (1, "b"), (0, "a"), (0, "a")],
            taken
        );
        assert_eq!(2, instances.count());
    }

    #[test]
    fn one_instance_takes_every_pair() {
        let instances = Instances::one(7);
        assert!((0..5).all(|pair| instances.of_pair(pair) == (0, &7)));
        assert!(Instances::<u8>::from_vec(Vec::new()).is_none());
    }
}
