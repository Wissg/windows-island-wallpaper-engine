//! The shuffle bag and the history stack. Pure logic, no Windows calls.
//!
//! Instead of storing a shuffled queue, we store what has been *played* this
//! cycle and draw at random from what is left. The result is the same as a
//! shuffled bag, but it stays correct when filters, favorites, subscriptions or
//! the removed list change halfway through a cycle.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Draws the next wallpaper and marks one copy as played.
///
/// * `pool`   eligible ids with their number of copies in the bag
/// * `recent` newest first; `recent[0]` is what is on screen now
pub fn draw(
    pool: &[(u64, u8)],
    played: &mut HashMap<u64, u8>,
    recent: &[u64],
    rng: &mut fastrand::Rng,
) -> Option<u64> {
    if pool.is_empty() {
        return None;
    }
    let current = recent.first().copied();
    // Bag empty (or only a second copy of the current one left): new cycle.
    if pool
        .iter()
        .all(|&(id, n)| left(played, id, n) == 0 || Some(id) == current)
    {
        for (id, _) in pool {
            played.remove(id);
        }
    }
    // Prefer something not seen in the last few turns, so extra copies of a
    // favorite are spread out. Fall back to "anything but the current one".
    let spacing = &recent[..recent.len().min(5).min(pool.len() / 2)];
    let id = weighted(pool, played, rng, |id| !spacing.contains(&id))
        .or_else(|| weighted(pool, played, rng, |id| Some(id) != current))
        .or_else(|| weighted(pool, played, rng, |_| true))?;
    mark(played, id);
    Some(id)
}

pub fn mark(played: &mut HashMap<u64, u8>, id: u64) {
    let n = played.entry(id).or_insert(0);
    *n = n.saturating_add(1);
}

/// (played, total) turns of the current cycle.
pub fn progress(pool: &[(u64, u8)], played: &HashMap<u64, u8>) -> (usize, usize) {
    pool.iter().fold((0, 0), |(p, t), &(id, n)| {
        (p + (n - left(played, id, n)) as usize, t + n as usize)
    })
}

fn left(played: &HashMap<u64, u8>, id: u64, copies: u8) -> u8 {
    copies.saturating_sub(played.get(&id).copied().unwrap_or(0))
}

fn weighted(
    pool: &[(u64, u8)],
    played: &HashMap<u64, u8>,
    rng: &mut fastrand::Rng,
    ok: impl Fn(u64) -> bool,
) -> Option<u64> {
    let weight = |&(id, n): &(u64, u8)| {
        if ok(id) {
            left(played, id, n) as usize
        } else {
            0
        }
    };
    let total: usize = pool.iter().map(weight).sum();
    if total == 0 {
        return None;
    }
    let mut roll = rng.usize(..total);
    for item in pool {
        let w = weight(item);
        if roll < w {
            return Some(item.0);
        }
        roll -= w;
    }
    None
}

/// Browser-style history: Previous walks back, Skip walks forward again before
/// drawing anything new.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct History {
    items: Vec<u64>,
    pos: usize,
}

impl History {
    const MAX: usize = 50;

    pub fn current(&self) -> Option<u64> {
        self.items.get(self.pos).copied()
    }

    pub fn push(&mut self, id: u64) {
        if self.current() == Some(id) {
            return;
        }
        self.items.truncate(self.pos + 1);
        self.items.push(id);
        if self.items.len() > Self::MAX {
            self.items.remove(0);
        }
        self.pos = self.items.len() - 1;
    }

    pub fn back(&mut self, ok: impl Fn(u64) -> bool) -> Option<u64> {
        let p = (0..self.pos.min(self.items.len()))
            .rev()
            .find(|&i| ok(self.items[i]))?;
        self.pos = p;
        self.current()
    }

    pub fn forward(&mut self, ok: impl Fn(u64) -> bool) -> Option<u64> {
        let p = (self.pos + 1..self.items.len()).find(|&i| ok(self.items[i]))?;
        self.pos = p;
        self.current()
    }

    pub fn can_go_back(&self, ok: impl Fn(u64) -> bool) -> bool {
        self.items.iter().take(self.pos).any(|&i| ok(i))
    }

    /// Newest first, starting with the current one.
    pub fn recent(&self, n: usize) -> Vec<u64> {
        self.items
            .iter()
            .take(self.pos + 1)
            .rev()
            .take(n)
            .copied()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn run(pool: &[(u64, u8)], turns: usize, seed: u64) -> Vec<u64> {
        let (mut played, mut out) = (HashMap::new(), Vec::<u64>::new());
        let mut rng = fastrand::Rng::with_seed(seed);
        for _ in 0..turns {
            let recent: Vec<u64> = out.iter().rev().take(5).copied().collect();
            out.push(draw(pool, &mut played, &recent, &mut rng).unwrap());
        }
        out
    }

    #[test]
    fn full_library_plays_before_any_repeat() {
        let pool: Vec<_> = (1..=3017).map(|i| (i, 1)).collect();
        let out = run(&pool, 3017 * 2, 1);
        for cycle in out.chunks(3017) {
            assert_eq!(cycle.iter().collect::<HashSet<_>>().len(), 3017);
        }
        assert_ne!(out[..3017], out[3017..], "second cycle has a new order");
    }

    #[test]
    fn weighted_favorites_appear_three_times_and_never_back_to_back() {
        let pool: Vec<_> = (1..=100)
            .map(|i| (i, if i <= 10 { 3 } else { 1 }))
            .collect();
        for seed in 0..50 {
            let out = run(&pool, 120, seed);
            assert!(out.windows(2).all(|w| w[0] != w[1]));
            let favs = out.iter().filter(|&&i| i <= 10).count();
            assert!((28..=32).contains(&favs), "got {favs}");
        }
    }

    #[test]
    fn tiny_pools_work() {
        assert_eq!(run(&[(5, 1)], 3, 0), [5, 5, 5]);
        assert!(
            run(&[(1, 3), (2, 1)], 40, 0)
                .windows(2)
                .all(|w| w[0] != w[1])
        );
        assert_eq!(
            draw(&[], &mut HashMap::new(), &[], &mut fastrand::Rng::new()),
            None
        );
    }

    #[test]
    fn changing_the_pool_mid_cycle_keeps_progress() {
        let mut played = HashMap::new();
        let mut rng = fastrand::Rng::with_seed(3);
        let mut seen = HashSet::new();
        let mut recent = vec![];
        for size in [10, 20] {
            let pool: Vec<_> = (1..=size).map(|i| (i, 1)).collect();
            for _ in 0..10 {
                let id = draw(&pool, &mut played, &recent, &mut rng).unwrap();
                recent.insert(0, id);
                assert!(seen.insert(id), "{id} repeated");
            }
            assert_eq!(progress(&pool, &played), (size as usize, size as usize));
        }
    }

    #[test]
    fn history_goes_back_then_forward_and_skips_removed() {
        let mut h = History::default();
        assert_eq!(h.back(|_| true), None);
        for i in 1..=4 {
            h.push(i);
        }
        assert_eq!(h.back(|i| i != 3), Some(2));
        assert_eq!(h.forward(|_| true), Some(3));
        h.push(9);
        assert_eq!(h.forward(|_| true), None);
        assert_eq!(h.recent(3), [9, 3, 2]);
        for i in 100..200 {
            h.push(i);
        }
        assert_eq!(h.recent(500).len(), 50);
    }
}
