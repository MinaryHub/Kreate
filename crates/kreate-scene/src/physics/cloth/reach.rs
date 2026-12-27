//! How far apart two vertices of a cloth can get.
//!
//! A thread knows of its neighbours only. That the bottom of a curtain hangs
//! on its rail reaches the rail a thread at a time, and the finer the cloth
//! the longer that takes and the more it has stretched. So each vertex also
//! has a few long threads, to vertices some way off: two are never further
//! apart than the way from the one to the other across the cloth. That is
//! true of any cloth that does not stretch, however it lies, and as they do
//! nothing until it is broken they take nothing from how it folds.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use rayon::prelude::*;

use kreate_math::DVec3;

use super::Rows;

/// The way across the cloth is a little longer than what is measured.
const SLACK: f64 = 1.001;

/// The shape of a cloth at rest, to measure across.
pub struct Sheet<'a> {
    pub x: &'a [DVec3],
    pub tris: &'a [[u32; 3]],
    /// Each vertex's neighbours along an edge, and its triangles.
    pub near: &'a Rows<u32>,
    pub faces: &'a Rows<u32>,
}

/// A distance, ordered.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Far(pub f64);

impl Eq for Far {}
impl PartialOrd for Far {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Far {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// Each vertex's triangles.
pub fn faces_of(n: usize, tris: &[[u32; 3]]) -> Rows<u32> {
    let corners = tris.iter().enumerate();
    let corners: Vec<(u32, u32)> = corners
        .flat_map(|(f, t)| t.map(|i| (i, f as u32)))
        .collect();
    Rows::new(n, &corners)
}

/// How far `c` is from a point that is `da` from `a` and `db` from `b`, on
/// the other side of the edge between them, the way going through that edge.
pub(super) fn across(a: DVec3, da: f64, b: DVec3, db: f64, c: DVec3) -> Option<f64> {
    let ab = b - a;
    let long = ab.length();
    if long < 1e-12 {
        return None;
    }
    let e = ab / long;
    // In the face's plane, `a` at the origin and `b` along the first axis.
    let cx = (c - a).dot(e);
    let cy = (c - a - e * cx).length();
    let px = (da * da - db * db + long * long) / (2.0 * long);
    let py = -(da * da - px * px).max(0.0).sqrt();
    let cross = px + (cx - px) * (-py) / (cy - py).max(1e-12);
    // One that goes through an end of it, give or take the rounding, does.
    let give = long * 1e-3;
    (-give..=long + give)
        .contains(&cross)
        .then(|| (cx - px).hypot(cy - py))
}

/// The way across the cloth from one vertex to those round it.
pub(super) struct Ways {
    far: Vec<f64>,
    /// For which search what is in `far` was found, and whether it is final.
    of: Vec<u32>,
    done: Vec<u32>,
    search: u32,
    next: BinaryHeap<Reverse<(Far, u32)>>,
}

impl Ways {
    pub fn new(n: usize) -> Self {
        Self {
            far: vec![0.0; n],
            of: vec![0; n],
            done: vec![0; n],
            search: 0,
            next: BinaryHeap::new(),
        }
    }

    /// Goes out from `start`, nearest first, telling `met` of each vertex
    /// and how far it is, until that says it is enough.
    pub fn out(&mut self, sheet: &Sheet, start: u32, mut met: impl FnMut(u32, f64) -> bool) {
        self.search += 1;
        let search = self.search;
        self.next.clear();
        self.offer(start, 0.0);
        while let Some(Reverse((Far(far), i))) = self.next.pop() {
            let at = i as usize;
            if self.done[at] == search {
                continue;
            }
            self.done[at] = search;
            self.far[at] = far;
            if !met(i, far) {
                return;
            }
            let Sheet {
                x,
                tris,
                near,
                faces,
            } = sheet;
            for &j in near.row(at) {
                self.offer(j, far + x[at].distance(x[j as usize]));
            }
            for &f in faces.row(at) {
                let t = tris[f as usize];
                let k = usize::from(t[1] == i) + 2 * usize::from(t[2] == i);
                let (b, c) = (t[(k + 1) % 3], t[(k + 2) % 3]);
                for (other, to) in [(b, c), (c, b)] {
                    if self.done[other as usize] != search || self.done[to as usize] == search {
                        continue;
                    }
                    let (a, o) = (x[at], x[other as usize]);
                    if let Some(d) = across(a, far, o, self.far[other as usize], x[to as usize]) {
                        self.offer(to, d);
                    }
                }
            }
        }
    }

    fn offer(&mut self, i: u32, far: f64) {
        let at = i as usize;
        if self.done[at] == self.search || (self.of[at] == self.search && self.far[at] <= far) {
            return;
        }
        self.of[at] = self.search;
        self.far[at] = far;
        self.next.push(Reverse((Far(far), i)));
    }
}

/// The long threads of a sheet: from every vertex two, opposite ways, to
/// some that are about `steps` edges off, and how long they are.
pub fn long_threads(sheet: &Sheet, steps: usize) -> Vec<([u32; 2], f64)> {
    let n = sheet.x.len();
    let found: Vec<Vec<([u32; 2], f64)>> = (0..n.div_ceil(256))
        .into_par_iter()
        .map_init(
            || (Ways::new(n), Vec::new()),
            |(ways, ring), run| {
                let mut out = Vec::new();
                for i in run * 256..((run + 1) * 256).min(n) {
                    let near = sheet.near.row(i);
                    if near.is_empty() {
                        continue;
                    }
                    let edges = near
                        .iter()
                        .map(|j| sheet.x[i].distance(sheet.x[*j as usize]));
                    let edge = edges.sum::<f64>() / near.len() as f64;
                    let reach = edge * steps as f64;
                    // Not for ever, where one with long edges has a great
                    // many small ones beside it.
                    let mut left = steps * steps * 8;
                    ring.clear();
                    ways.out(sheet, i as u32, |j, far| {
                        if far > reach * 0.8 {
                            ring.push((j, far));
                        }
                        left -= 1;
                        far < reach && left > 0
                    });
                    if ring.is_empty() {
                        continue;
                    }
                    // Another way each time, and then as nearly the opposite
                    // way as there is.
                    let one = ring[(i * 7919) % ring.len()];
                    let from = sheet.x[one.0 as usize];
                    let apart = |r: &&(u32, f64)| Far(sheet.x[r.0 as usize].distance(from));
                    let two = *ring.iter().max_by_key(apart).unwrap_or(&one);
                    for (j, far) in [one, two] {
                        out.push(([i as u32, j], far * SLACK));
                    }
                }
                out
            },
        )
        .collect();
    let mut out: Vec<([u32; 2], f64)> = found.concat();
    for (e, _) in &mut out {
        e.sort_unstable();
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    out.dedup_by_key(|t| t.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_thread_of_a_flat_sheet_is_as_long_as_a_ruler_says() {
        let mesh = kreate_mesh::primitives::grid(2.0, 30, 30);
        let x: Vec<DVec3> = mesh.positions().iter().map(|p| p.as_dvec3()).collect();
        let tri = mesh.triangulate();
        let (tris, _) = tri.indices.as_chunks::<3>();
        let both = |[a, b]: &[u32; 2]| [(*a, *b), (*b, *a)];
        let near: Vec<(u32, u32)> = mesh.edges().iter().flat_map(both).collect();
        let near = Rows::new(x.len(), &near);
        let sheet = Sheet {
            x: &x,
            tris,
            near: &near,
            faces: &faces_of(x.len(), tris),
        };
        let long = long_threads(&sheet, 5);
        assert!(long.len() > x.len() * 3 / 2, "{} threads", long.len());
        let edge = 2.0 / 30.0;
        for ([a, b], length) in long {
            let apart = x[a as usize].distance(x[b as usize]);
            assert!((3.0..6.5).contains(&(apart / edge)), "{}", apart / edge);
            let off = length / apart;
            assert!((1.0..1.01).contains(&off), "{off}");
        }
    }
}
