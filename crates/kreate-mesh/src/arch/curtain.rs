//! Curtain walls: glass hung in a grid of metal bars before the floors, with
//! solid panels where something is behind it that is not to be seen.

use kreate_math::Vec3;

use super::pieces::{exceeds, v, within, Pieces};
use crate::mesh_data::MeshData;

/// Slots of a curtain wall: 0 its bars, 1 the glass, 2 the solid panels.
pub const CURTAIN_SLOTS: [&str; 3] = ["Curtain Wall Frame", "Glass", "Spandrel Panel"];

/// A curtain wall, as its parameters say it.
#[derive(Clone, Copy, Debug)]
pub struct CurtainWall {
    pub length: f32,
    pub height: f32,
    /// How wide and how high a pane is at the most, bar to bar.
    pub pane_width: f32,
    pub pane_height: f32,
    /// The bars, seen from the front, and from front to back.
    pub bar: f32,
    pub depth: f32,
    pub glass: f32,
    /// How high the solid panels along its foot are, and along its head.
    pub foot: f32,
    pub head: f32,
}

impl Default for CurtainWall {
    fn default() -> Self {
        Self {
            length: 6.0,
            height: 3.0,
            pane_width: 1.2,
            pane_height: 2.4,
            bar: 0.05,
            depth: 0.15,
            glass: 0.028,
            foot: 0.0,
            head: 0.0,
        }
    }
}

/// How far a pane goes into the bars about it.
const REBATE: f32 = 0.012;

/// How many bays, none wider than `most`, go into `length`.
fn bays(length: f32, most: f32) -> u32 {
    // A hair more than a whole number is that number.
    ((length / most.max(0.1) - 1e-3).ceil().clamp(1.0, 200.0)) as u32
}

/// Where the middles of the bars across are, from the lowest up.
fn levels(c: &CurtainWall, bar: f32) -> Vec<f32> {
    let (lo, hi) = (bar * 0.5, c.height - bar * 0.5);
    let least = bar * 1.5;
    // The solid panels' edges, where there is room for them.
    let mut marks = vec![lo];
    if exceeds(c.foot, least) && c.foot < hi - least {
        marks.push(c.foot);
    }
    if exceeds(c.head, least) && c.height - c.head > marks[marks.len() - 1] + least {
        marks.push(c.height - c.head);
    }
    marks.push(hi);
    let mut out = vec![lo];
    for w in marks.windows(2) {
        let n = bays(w[1] - w[0], c.pane_height);
        out.extend((1..=n).map(|k| w[0] + (w[1] - w[0]) * k as f32 / n as f32));
    }
    out
}

/// A curtain wall `length` long about its origin, along X, its foot on the
/// ground and its front, where the glass is, facing −Y.
pub fn curtain_wall(c: &CurtainWall) -> MeshData {
    let mut p = Pieces::default();
    let bar = within(c.bar, 0.005, c.length.min(c.height) * 0.3);
    let depth = within(c.depth, 0.01, 2.0);
    let glass = within(c.glass, 0.002, depth * 0.5);
    let (front, back) = (-depth * 0.5, depth * 0.5);
    let cut = (bar * 0.04).min(0.0015);
    let n = bays(c.length - bar, c.pane_width);
    let at = |k: u32| (bar - c.length) * 0.5 + (c.length - bar) * k as f32 / n as f32;
    for k in 0..=n {
        let x = at(k);
        p.block(
            v(x - bar * 0.5, front, 0.0),
            v(x + bar * 0.5, back, c.height),
            cut,
            0,
        );
    }
    let up = levels(c, bar);
    // The glass is held at the front, a cap over its edges.
    let cap = (depth * 0.12).min(0.02);
    let seat = front + cap;
    let into = REBATE.min(bar * 0.4);
    for k in 0..n {
        let (a, b) = (at(k) + bar * 0.5, at(k + 1) - bar * 0.5);
        for z in &up {
            // A little short of the uprights' faces, and not as deep: the
            // uprights run through.
            p.block(
                v(a, front, z - bar * 0.5),
                v(b, back - depth * 0.08, z + bar * 0.5),
                cut,
                0,
            );
        }
        for w in up.windows(2) {
            let (lo, hi) = (w[0] + bar * 0.5, w[1] - bar * 0.5);
            if hi - lo < 1e-3 || b - a < 1e-3 {
                continue;
            }
            let middle = (lo + hi) * 0.5;
            let solid = (exceeds(c.foot, bar * 1.5) && middle < c.foot && c.foot < c.height)
                || (exceeds(c.head, bar * 1.5) && middle > c.height - c.head);
            let thick = if solid {
                glass.max(depth * 0.25)
            } else {
                glass
            };
            let slot = if solid { 2 } else { 1 };
            p.cuboid_along(
                v(a - into, seat, lo - into),
                v(b + into, seat + thick, hi + into),
                Vec3::X,
                slot,
            );
        }
    }
    p.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::mass_properties;

    #[test]
    fn its_panes_are_no_larger_than_asked() {
        let c = CurtainWall::default();
        let m = curtain_wall(&c);
        let b = m.bounds();
        assert!((b.max - b.min - v(6.0, 0.15, 3.0)).length() < 1e-4, "{b:?}");
        assert!(b.min.z.abs() < 1e-5);
        let whole = mass_properties(&m, |p| p);
        assert!(whole.closed && whole.volume > 0.0);
        // 5.95 m between the end bars' middles: five bays of 1.19.
        assert_eq!(bays(c.length - c.bar, c.pane_width), 5);
        assert_eq!(levels(&c, c.bar).len(), 3);
    }

    #[test]
    fn solid_panels_stand_where_they_are_asked() {
        let c = CurtainWall {
            foot: 0.9,
            head: 0.5,
            ..Default::default()
        };
        let up = levels(&c, c.bar);
        assert!(up.iter().any(|z| (z - 0.9).abs() < 1e-5), "{up:?}");
        assert!(up.iter().any(|z| (z - 2.5).abs() < 1e-5), "{up:?}");
        let m = curtain_wall(&c);
        let slots = m
            .attributes()
            .get_i32(crate::attribute::names::MATERIAL_INDEX);
        assert!(slots.unwrap().contains(&2));
        // Nonsense makes something, or nothing, and does not stop.
        for bad in [f32::NAN, -1.0, 0.0, 1e9] {
            let _ = curtain_wall(&CurtainWall {
                bar: bad,
                foot: bad,
                head: bad,
                depth: bad,
                glass: bad,
                pane_width: bad.min(5.0),
                pane_height: bad.min(5.0),
                ..c
            });
        }
    }
}
