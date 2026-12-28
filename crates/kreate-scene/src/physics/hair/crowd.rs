//! Strands among one another.
//!
//! Hair is thousands of strands to every one that is worked out, and they
//! take up room: a head of it is centimetres thick because no strand can be
//! where another is. Each worked-out strand stands for a bundle, whose hair
//! is spread over a grid of cells; where a cell holds more than fits, the
//! strands are pushed to where there is less. And strands that lie together
//! hold on to one another, so that a lock swings as one: each is drawn
//! towards how fast the hair round it goes.

use kreate_math::DVec3;
use rayon::prelude::*;

/// No more cells than this: hair spread wide has larger ones.
const MOST_CELLS: usize = 1 << 18;

/// In how many parts the hair is spread, each by itself. Fixed, so that the
/// sums come out the same however many cores there are.
const PARTS: usize = 8;

/// The hair in a cell's corner: how much of the room there it takes, 1 being
/// all of it, and that times how fast it goes.
type Node = [f64; 4];

/// The grid.
#[derive(Clone, Debug, Default)]
pub struct Crowd {
    cell: f64,
    low: DVec3,
    size: [usize; 3],
    nodes: Vec<Node>,
    parts: Vec<Vec<Node>>,
}

/// What the hair round a place does to a strand there.
#[derive(Clone, Copy, Debug, Default)]
pub struct Among {
    /// Which way it is less so, and by how much a metre, past being full.
    pub out: DVec3,
    /// How fast the hair goes there.
    pub flow: DVec3,
}

impl Crowd {
    /// Spreads strands of `per` points each, a point standing for `room`
    /// cubic metres of hair, over cells about as large as `cell`.
    pub fn spread(&mut self, x: &[DVec3], v: &[DVec3], per: usize, room: f64, cell: f64) {
        let start = (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN));
        let (low, high) = x.iter().fold(start, |(a, b), p| (a.min(*p), b.max(*p)));
        self.nodes.clear();
        if !(low.is_finite() && high.is_finite()) || cell <= 0.0 {
            return;
        }
        let mut cell = cell;
        loop {
            self.size = ((high - low) / cell)
                .to_array()
                .map(|n| (n.min(1e6) as usize) + 3);
            if self.size.iter().product::<usize>() <= MOST_CELLS {
                break;
            }
            cell *= 1.25;
        }
        self.cell = cell;
        self.low = low - DVec3::splat(cell);
        let count = self.size.iter().product::<usize>();
        let part = x.len().div_ceil(per).div_ceil(PARTS).max(1) * per;
        self.parts.resize(PARTS, Vec::new());
        let (origin, size) = (self.low, self.size);
        let each = room / (cell * cell * cell);
        self.parts.par_iter_mut().enumerate().for_each(|(k, own)| {
            own.clear();
            let run = (k * part).min(x.len())..((k + 1) * part).min(x.len());
            if run.is_empty() {
                return;
            }
            own.resize(count, [0.0; 4]);
            for i in run {
                let (at, f) = place(x[i], origin, cell, size);
                for (n, w) in corners(at, f, size) {
                    let w = w * each;
                    let node = &mut own[n];
                    node[0] += w;
                    node[1] += w * v[i].x;
                    node[2] += w * v[i].y;
                    node[3] += w * v[i].z;
                }
            }
        });
        let parts = &self.parts;
        self.nodes.resize(count, [0.0; 4]);
        self.nodes
            .par_chunks_mut(4096)
            .enumerate()
            .for_each(|(k, run)| {
                for part in parts.iter().filter(|p| !p.is_empty()) {
                    for (n, by) in run.iter_mut().zip(&part[k * 4096..]) {
                        for (n, by) in n.iter_mut().zip(by) {
                            *n += by;
                        }
                    }
                }
            });
    }

    /// What there is round `p`.
    pub fn at(&self, p: DVec3) -> Among {
        if self.nodes.is_empty() {
            return Among::default();
        }
        let (at, f) = place(p, self.low, self.cell, self.size);
        let mut sum = [0.0; 4];
        let mut over = [0.0; 8];
        for (k, (n, w)) in corners(at, f, self.size).enumerate() {
            let node = &self.nodes[n];
            for (s, v) in sum.iter_mut().zip(node) {
                *s += v * w;
            }
            over[k] = (node[0] - 1.0).clamp(0.0, 3.0);
        }
        // The slope along each axis, of the four edges that go that way.
        let side = |t: f64, bit: usize| if bit == 0 { 1.0 - t } else { t };
        let slope = |axis: usize| -> f64 {
            let (b, c) = ((axis + 1) % 3, (axis + 2) % 3);
            let along = (0..4).map(|k| {
                let (kb, kc) = (k & 1, k >> 1);
                let low = (kb << b) | (kc << c);
                side(f[b], kb) * side(f[c], kc) * (over[low | (1 << axis)] - over[low])
            });
            along.sum::<f64>() / self.cell
        };
        let full = sum[0];
        Among {
            out: -DVec3::new(slope(0), slope(1), slope(2)),
            flow: DVec3::new(sum[1], sum[2], sum[3]) / full.max(1e-12),
        }
    }

    pub fn cell(&self) -> f64 {
        self.cell
    }
}

/// The cell `p` is in, and how far through it.
fn place(p: DVec3, low: DVec3, cell: f64, size: [usize; 3]) -> ([usize; 3], [f64; 3]) {
    let g = ((p - low) / cell).to_array();
    let mut at = [0; 3];
    let mut f = [0.0; 3];
    for k in 0..3 {
        let g = g[k].clamp(0.0, (size[k] - 1) as f64);
        at[k] = (g as usize).min(size[k] - 2);
        f[k] = g - at[k] as f64;
    }
    (at, f)
}

/// The eight corners of a cell, and what each counts.
fn corners(at: [usize; 3], f: [f64; 3], size: [usize; 3]) -> impl Iterator<Item = (usize, f64)> {
    let base = at[0] + size[0] * (at[1] + size[1] * at[2]);
    (0..8usize).map(move |k| {
        let bit = |b: usize| (k >> b) & 1;
        let n = base + bit(0) + size[0] * (bit(1) + size[1] * bit(2));
        let w = |b: usize| if bit(b) == 0 { 1.0 - f[b] } else { f[b] };
        (n, w(0) * w(1) * w(2))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_spread_is_all_there_and_pushes_from_where_it_is_thick() {
        // Three strands of points in one place, one point of them off to a
        // side.
        let x: Vec<DVec3> = (0..30)
            .map(|i| DVec3::new(0.01 * (i % 3) as f64, 0.0, 0.002 * i as f64))
            .collect();
        let v = vec![DVec3::X * 2.0; 30];
        let mut crowd = Crowd::default();
        let (room, cell) = (1e-6, 0.02);
        crowd.spread(&x, &v, 10, room, cell);
        let all: f64 = crowd.nodes.iter().map(|n| n[0]).sum();
        let of = 30.0 * room / cell.powi(3);
        assert!((all - of).abs() < 1e-9 * of, "{all} of {of}");
        let there = crowd.at(DVec3::new(0.01, 0.0, 0.03));
        assert!(there.flow.distance(DVec3::X * 2.0) < 1e-9);
        // So much of it that it does not fit.
        crowd.spread(&x, &v, 10, 1e-4, cell);
        let beside = crowd.at(DVec3::new(0.035, 0.0, 0.03));
        assert!(beside.out.x > 0.0, "{beside:?}");
        assert!(crowd.at(DVec3::splat(9.0)).out.length() < 1e3);
    }
}
