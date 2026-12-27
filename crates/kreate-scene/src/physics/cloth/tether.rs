//! How far a pinned cloth lets each of its vertices go.
//!
//! What hangs from a rail hangs from it by all the threads between, and it
//! takes as many times round as there are of them for the last to know of the
//! first. Until then the cloth has stretched. But a cloth that does not
//! stretch lets no vertex further from a pin than the way to it across the
//! cloth, and that each can be held to by itself (Kim et al., *Long Range
//! Attachments*, 2012).

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::reach::{across, Far, Sheet};
use super::Rows;

/// To how many pins a vertex is held. Pins beside one another count as one.
pub const MOST: usize = 4;

/// The way across the cloth is a little longer than what is measured.
const SLACK: f64 = 1.002;

/// A pin, and how far from it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tether {
    pub pin: u32,
    pub length: f64,
}

/// The pins nearest each vertex across the cloth at `x`, no two of them from
/// the same run of pins.
pub fn tethers(sheet: &Sheet, pinned: &[bool]) -> Rows<Tether> {
    let Sheet {
        x,
        tris,
        near,
        faces,
    } = sheet;
    let n = x.len();
    // The runs of pins: those joined to one another by an edge.
    let mut run = vec![u32::MAX; n];
    let mut runs = 0;
    for i in 0..n {
        if !pinned[i] || run[i] != u32::MAX {
            continue;
        }
        run[i] = runs;
        let mut stack = vec![i as u32];
        while let Some(i) = stack.pop() {
            for &j in near.row(i as usize) {
                if pinned[j as usize] && run[j as usize] == u32::MAX {
                    run[j as usize] = runs;
                    stack.push(j);
                }
            }
        }
        runs += 1;
    }
    if runs == 0 {
        return Rows::new(n, &[]);
    }
    // Outward from every pin at once, nearest first; each vertex keeps the
    // first few that come by.
    let mut kept: Vec<Vec<(f64, u32)>> = vec![Vec::new(); n];
    let mut next: BinaryHeap<Reverse<(Far, u32, u32)>> = (0..n as u32)
        .filter(|i| pinned[*i as usize])
        .map(|i| Reverse((Far(0.0), i, i)))
        .collect();
    while let Some(Reverse((Far(far), i, pin))) = next.pop() {
        let here = &mut kept[i as usize];
        let from = run[pin as usize];
        if here.len() >= MOST || here.iter().any(|(_, p)| run[*p as usize] == from) {
            continue;
        }
        here.push((far, pin));
        let at = |i: u32| x[i as usize];
        for &j in near.row(i as usize) {
            next.push(Reverse((Far(far + at(i).distance(at(j))), j, pin)));
        }
        // Straight across a face, once the pin has been to two corners of it.
        for &f in faces.row(i as usize) {
            for k in 0..3 {
                let [a, b, c] = [0, 1, 2].map(|s| tris[f as usize][(k + s) % 3]);
                for (other, to) in [(b, c), (c, b)] {
                    if a != i {
                        continue;
                    }
                    let Some((d, _)) = kept[other as usize].iter().find(|(_, p)| *p == pin) else {
                        continue;
                    };
                    if let Some(far) = across(at(i), far, at(other), *d, at(to)) {
                        next.push(Reverse((Far(far), to, pin)));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (i, kept) in kept.iter().enumerate() {
        if pinned[i] {
            continue;
        }
        for (far, pin) in kept {
            let length = far * SLACK;
            out.push((i as u32, Tether { pin: *pin, length }));
        }
    }
    Rows::new(n, &out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_math::DVec3;

    #[test]
    fn a_flat_sheet_is_as_far_from_a_pin_as_a_ruler_says() {
        let mesh = kreate_mesh::primitives::grid(2.0, 12, 12);
        let x: Vec<DVec3> = mesh.positions().iter().map(|p| p.as_dvec3()).collect();
        let tri = mesh.triangulate();
        let (tris, _) = tri.indices.as_chunks::<3>();
        let near: Vec<(u32, u32)> = mesh
            .edges()
            .iter()
            .flat_map(|[a, b]| [(*a, *b), (*b, *a)])
            .collect();
        let near = Rows::new(x.len(), &near);
        let pinned: Vec<bool> = x.iter().map(|p| p.x.abs() > 0.99 && p.y > 0.99).collect();
        let faces = super::super::reach::faces_of(x.len(), tris);
        let sheet = Sheet {
            x: &x,
            tris,
            near: &near,
            faces: &faces,
        };
        let found = tethers(&sheet, &pinned);
        for (i, p) in x.iter().enumerate() {
            if pinned[i] {
                continue;
            }
            let row = found.row(i);
            assert_eq!(row.len(), 2, "both corners hold it");
            for t in row {
                let true_ = p.distance(x[t.pin as usize]);
                let off = t.length / true_ - 1.0;
                assert!((0.0..0.01).contains(&off), "{p}: {off}");
            }
        }
    }
}
