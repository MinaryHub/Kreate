//! Many short pieces of work, one stage after another, shared out across the
//! cores.
//!
//! A step of a cloth is hundreds of stages of a few microseconds each, none
//! of which may begin before the last is done. Waking the cores for each and
//! putting them to sleep again takes longer than the work. Here they stay
//! awake for the whole run: each has a part of every stage, and waits until
//! all of a stage is done before it goes on to the next.
//!
//! Which core does which piece makes no difference to what comes out, as long
//! as no piece reads what another of its own stage writes.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use kreate_math::DVec3;

/// Points that several cores read and write, though never the same one at
/// the same time: plain loads and stores, as far as a processor is concerned.
#[derive(Debug, Default)]
pub struct Points(Vec<[AtomicU64; 3]>);

impl Points {
    pub fn new(from: &[DVec3]) -> Self {
        Self(from.iter().map(|p| of(*p)).collect())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[inline]
    pub fn at(&self, i: usize) -> DVec3 {
        let [x, y, z] = &self.0[i];
        let get = |v: &AtomicU64| f64::from_bits(v.load(Ordering::Relaxed));
        DVec3::new(get(x), get(y), get(z))
    }

    #[inline]
    pub fn put(&self, i: usize, p: DVec3) {
        let [x, y, z] = &self.0[i];
        x.store(p.x.to_bits(), Ordering::Relaxed);
        y.store(p.y.to_bits(), Ordering::Relaxed);
        z.store(p.z.to_bits(), Ordering::Relaxed);
    }

    pub fn iter(&self) -> impl Iterator<Item = DVec3> + '_ {
        (0..self.len()).map(|i| self.at(i))
    }
}

impl Clone for Points {
    fn clone(&self) -> Self {
        Self(self.iter().map(of).collect())
    }
}

fn of(p: DVec3) -> [AtomicU64; 3] {
    p.to_array().map(|v| AtomicU64::new(v.to_bits()))
}

/// The work of a run: stage after stage, each over a run of things that is
/// split evenly between the cores.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    stages: Vec<Range<usize>>,
    /// A stage whose things have to be done in order, on one core.
    whole: Vec<bool>,
}

/// How long a core that waits for the others keeps looking before it lets
/// another program have its place.
const PATIENCE: u32 = 4000;

/// In how many pieces a core has its part of a stage: what a slower one has
/// not got to, a faster one can do for it.
const PIECES: usize = 4;

impl Plan {
    /// Adds a stage that goes over `run`, whose things may be done in any
    /// order and at once.
    pub fn stage(&mut self, run: Range<usize>) {
        self.stages.push(run);
        self.whole.push(false);
    }

    /// Adds a stage whose things are done one after another.
    pub fn in_order(&mut self, run: Range<usize>) {
        self.stages.push(run);
        self.whole.push(true);
    }

    /// Does `work` for every stage, which it is told the number of, and all
    /// of what it goes over, on so many `cores`.
    ///
    /// A core begins with the same part of every stage, so that what it works
    /// on is already in its own cache, and then helps the others with theirs.
    pub fn run(&self, cores: usize, work: impl Fn(usize, Range<usize>) + Sync) {
        if cores < 2 {
            for (stage, run) in self.stages.iter().enumerate() {
                work(stage, run.clone());
            }
            return;
        }
        let all = cores * PIECES;
        // The next piece of each core's part, counted through the stages.
        let next: Vec<Lone<AtomicUsize>> = (0..cores).map(|_| Lone::default()).collect();
        let done: Lone<AtomicUsize> = Lone::default();
        let piece = |stage: usize, k: usize| {
            let run = &self.stages[stage];
            if self.whole[stage] {
                return if k == 0 {
                    run.clone()
                } else {
                    run.end..run.end
                };
            }
            let long = run.len();
            run.start + long * k / all..run.start + long * (k + 1) / all
        };
        // Does what is left of core `k`'s part of a stage; how many pieces.
        let help = |stage: usize, k: usize| {
            let (from, end) = (stage * PIECES, (stage + 1) * PIECES);
            let mut count = 0;
            loop {
                let mut at = next[k].0.load(Ordering::Relaxed);
                loop {
                    if at >= end {
                        return count;
                    }
                    match next[k].0.compare_exchange_weak(
                        at,
                        at + 1,
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => break,
                        Err(now) => at = now,
                    }
                }
                work(stage, piece(stage, k * PIECES + at - from));
                count += 1;
            }
        };
        let each = |me: usize| {
            for stage in 0..self.stages.len() {
                let count: usize = (0..cores).map(|k| help(stage, (me + k) % cores)).sum();
                if count > 0 {
                    done.0.fetch_add(count, Ordering::AcqRel);
                }
                let mut tries = 0u32;
                while done.0.load(Ordering::Acquire) < (stage + 1) * all {
                    tries += 1;
                    if tries < PATIENCE {
                        std::hint::spin_loop();
                    } else {
                        std::thread::yield_now();
                    }
                }
            }
        };
        rayon::scope(|s| {
            for k in 1..cores {
                let each = &each;
                s.spawn(move |_| each(k));
            }
            each(0);
        });
    }
}

/// Something with a cache line to itself.
#[derive(Debug, Default)]
#[repr(align(128))]
struct Lone<T>(T);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_piece_begins_before_the_stages_before_it_are_done() {
        let mut plan = Plan::default();
        for _ in 0..200 {
            plan.stage(0..97);
        }
        for cores in [1, 2, 7] {
            // Each stage adds one to all; a piece that began too early would
            // see one that is behind.
            let at: Vec<AtomicUsize> = (0..97).map(|_| AtomicUsize::new(0)).collect();
            plan.run(cores, |stage, run| {
                for i in run {
                    let beside = at[(i + 13) % 97].load(Ordering::Relaxed);
                    assert!(
                        beside == stage || beside == stage + 1,
                        "{beside} at {stage}"
                    );
                    assert_eq!(at[i].fetch_add(1, Ordering::Relaxed), stage);
                }
            });
            assert!(at.iter().all(|a| a.load(Ordering::Relaxed) == 200));
        }
    }
}
