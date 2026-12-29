//! Columns: plain, moulded or fluted in stone, round or square, and steel
//! sections on a base plate.

use std::f32::consts::{FRAC_PI_2, TAU};

use kreate_math::{Vec2, Vec3};

use super::pieces::{exceeds, v, v2, within, Pieces};
use crate::mesh_data::MeshData;

/// How a column is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnStyle {
    /// A shaft between two slabs.
    Plain,
    /// A shaft that thins as it rises, on a moulded base, under a moulded
    /// capital: a Tuscan column.
    Moulded,
    /// The same, its shaft fluted.
    Fluted,
    /// A steel H-section, bolted down.
    Steel,
}

/// A column, as its parameters say it.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub style: ColumnStyle,
    pub diameter: f32,
    pub height: f32,
    /// Round, or square. A steel one is neither.
    pub round: bool,
    /// A base and a capital, and how much wider than the shaft they are.
    pub base: bool,
    pub base_scale: f32,
    /// How much thinner a moulded shaft is at its top, as a part of it.
    pub taper: f32,
    /// Sides round a round shaft.
    pub segments: u32,
}

impl Default for Column {
    fn default() -> Self {
        Self {
            style: ColumnStyle::Moulded,
            diameter: 0.3,
            height: 2.7,
            round: true,
            base: true,
            base_scale: 1.35,
            taper: 0.14,
            segments: 48,
        }
    }
}

pub fn column(c: &Column) -> MeshData {
    let mut p = Pieces::default();
    if !exceeds(c.diameter.min(c.height), 0.0) {
        return p.finish();
    }
    match c.style {
        ColumnStyle::Steel => steel(&mut p, c),
        ColumnStyle::Plain => plain(&mut p, c),
        _ => moulded(&mut p, c),
    }
    p.finish()
}

/// One turn round a shaft of radius `r` — or of half that width, for a square
/// one, its corners a little cut — at the height `z`.
fn ring(c: &Column, r: f32, z: f32) -> Vec<Vec3> {
    if c.round {
        let n = c.segments.clamp(3, 256);
        return (0..n)
            .map(|i| {
                let (sin, cos) = (TAU * i as f32 / n as f32).sin_cos();
                v(r * cos, r * sin, z)
            })
            .collect();
    }
    let k = r - (c.diameter * 0.03).min(r * 0.3);
    [
        (r, k),
        (k, r),
        (-k, r),
        (-r, k),
        (-r, -k),
        (-k, -r),
        (k, -r),
        (r, -k),
    ]
    .map(|(x, y)| v(x, y, z))
    .to_vec()
}

fn slab(p: &mut Pieces, half: f32, z0: f32, z1: f32) {
    let ease = (half * 0.02).min((z1 - z0) * 0.1);
    p.block(v(-half, -half, z0), v(half, half, z1), ease, 0);
}

fn plain(p: &mut Pieces, c: &Column) {
    let r = c.diameter * 0.5;
    let foot = if c.base {
        (c.diameter * 0.25).min(c.height * 0.1)
    } else {
        0.0
    };
    if c.base {
        let half = r * c.base_scale.max(1.0);
        slab(p, half, 0.0, foot);
        slab(p, half, c.height - foot, c.height);
    }
    p.loft(&[ring(c, r, foot), ring(c, r, c.height - foot)], 0);
}

/// How thick a moulded shaft is `t` of the way up it: straight for a third,
/// then drawn in along a curve, as a straight taper looks pinched.
fn swell(c: &Column, t: f32) -> f32 {
    let up = ((t - 0.33) / 0.67).clamp(0.0, 1.0);
    1.0 - within(c.taper, 0.0, 0.6) * up.powf(1.6)
}

fn moulded(p: &mut Pieces, c: &Column) {
    let (d, h) = (c.diameter, c.height);
    let r = d * 0.5;
    let top = r * swell(c, 1.0);
    let wide = c.base_scale.max(1.02);
    // Half a diameter each, less on a short one.
    let (base, head) = if c.base {
        ((d * 0.5).min(h * 0.16), (d * 0.5).min(h * 0.14))
    } else {
        (0.0, 0.0)
    };
    let (z0, z1) = (base, h - head);
    if c.base {
        // A square plinth, a round cushion, a fillet, a curve in to the
        // shaft.
        slab(p, r * wide, 0.0, base * 0.45);
        let mut rings = Vec::new();
        let (low, high, out) = (base * 0.449, base * 0.8, r * wide * 0.97);
        let round = (high - low) * 0.5;
        for i in 0..=10 {
            let a = -FRAC_PI_2 + std::f32::consts::PI * i as f32 / 10.0;
            let (sin, cos) = a.sin_cos();
            rings.push(ring(
                c,
                out - round + round * cos,
                low + round + round * sin,
            ));
        }
        let fillet = r + (r * wide - r) * 0.35;
        rings.push(ring(c, fillet, high));
        rings.push(ring(c, fillet, base * 0.88));
        for i in 0..=4 {
            let (sin, cos) = (FRAC_PI_2 * i as f32 / 4.0).sin_cos();
            rings.push(ring(
                c,
                r + (fillet - r) * 0.8 * (1.0 - sin),
                base * (1.0 - 0.12 * cos) + 0.0004,
            ));
        }
        p.loft(&rings, 0);

        // Up from the shaft: a necking under a bead, a quarter round, the
        // square slab that carries what is on it.
        let out = top * (1.0 + (wide - 1.0) * 1.15);
        slab(p, out, h - head * 0.34, h);
        let mut rings = Vec::new();
        let bead = head * 0.09;
        for i in 0..=6 {
            let a = -FRAC_PI_2 + std::f32::consts::PI * i as f32 / 6.0;
            let (sin, cos) = a.sin_cos();
            rings.push(ring(c, top + bead * (0.25 + cos), z1 + bead * (1.0 + sin)));
        }
        rings.push(ring(c, top, z1 + bead * 2.0));
        rings.push(ring(c, top, z1 + head * 0.36));
        rings.push(ring(c, top + head * 0.05, z1 + head * 0.36));
        let (from, to) = (z1 + head * 0.4, h - head * 0.339);
        rings.push(ring(c, top + head * 0.05, from));
        let reach = out * 0.96 - top - head * 0.05;
        for i in 1..=6 {
            let (sin, cos) = (FRAC_PI_2 * i as f32 / 6.0).sin_cos();
            rings.push(ring(
                c,
                top + head * 0.05 + reach * sin,
                from + (to - from) * (1.0 - cos),
            ));
        }
        p.loft(&rings, 0);
    }
    if c.style == ColumnStyle::Fluted && c.round {
        fluted(p, c, z0, z1);
        return;
    }
    let steps = if c.taper > 0.0 { 12 } else { 1 };
    let rings: Vec<Vec<Vec3>> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            ring(c, r * swell(c, t), z0 + (z1 - z0) * t)
        })
        .collect();
    p.loft(&rings, 0);
}

/// A round shaft with hollows cut up it, flat fillets between them, each
/// ending round short of the base and the capital.
fn fluted(p: &mut Pieces, c: &Column, z0: f32, z1: f32) {
    const FLUTES: usize = 20;
    const ACROSS: usize = 8;
    let r = c.diameter * 0.5;
    let tall = z1 - z0;
    if !exceeds(tall, 0.0) {
        return;
    }
    // A flute's half width, and the plain shaft left at either end.
    let half = r * TAU / FLUTES as f32 * 0.4;
    let (margin, end) = ((half * 0.9).min(tall * 0.05), half.min(tall * 0.1));
    let mut heights = vec![(0.0, 0.0), (margin, 0.0)];
    for i in 1..=4 {
        // Round ends: a quarter circle in from nothing to full depth.
        let (sin, cos) = (FRAC_PI_2 * i as f32 / 4.0).sin_cos();
        heights.push((margin + end * (1.0 - cos), sin));
    }
    for i in 1..10 {
        let from = margin + end;
        heights.push((from + (tall - from * 2.0) * i as f32 / 10.0, 1.0));
    }
    let ends: Vec<(f32, f32)> = heights[..6]
        .iter()
        .rev()
        .map(|(z, k)| (tall - z, *k))
        .collect();
    heights.extend(ends);
    let rings: Vec<Vec<Vec3>> = heights
        .iter()
        .map(|(z, cut)| {
            let out = r * swell(c, z / tall);
            (0..FLUTES * ACROSS)
                .map(|i| {
                    let (flute, k) = (i / ACROSS, i % ACROSS);
                    // The first point is the fillet's edge, the rest go over
                    // the hollow.
                    let x = -1.0 + 2.0 * k as f32 / (ACROSS - 1) as f32;
                    let angle = TAU / FLUTES as f32 * (flute as f32 + 0.5 + x * 0.4);
                    let deep = half * 0.85 * (1.0 - x * x).max(0.0).sqrt() * cut;
                    let (sin, cos) = angle.sin_cos();
                    v((out - deep) * cos, (out - deep) * sin, z0 + z)
                })
                .collect()
        })
        .collect();
    p.loft(&rings, 0);
}

/// An H-section with its root radii, on a bolted plate, a plate over it.
fn steel(p: &mut Pieces, c: &Column) {
    let half = c.diameter * 0.5;
    let flange = (c.diameter * 0.05).max(0.002);
    let web = flange * 0.62 * 0.5;
    let root = (flange * 1.0).min(half * 0.3);
    let inner = half - flange;
    // One quarter, from the tip of a flange to the middle of the web, then
    // the others by symmetry.
    let mut quarter = vec![v2(half, half), v2(half, inner)];
    for i in 0..=4 {
        let (sin, cos) = (FRAC_PI_2 * i as f32 / 4.0).sin_cos();
        quarter.push(v2(web + root * (1.0 - sin), inner - root * (1.0 - cos)));
    }
    let mut plan: Vec<Vec2> = quarter.clone();
    plan.extend(quarter.iter().rev().map(|q| v2(q.x, -q.y)));
    plan.extend(quarter.iter().map(|q| -*q));
    plan.extend(quarter.iter().rev().map(|q| v2(-q.x, q.y)));
    let (foot, cap) = if c.base {
        (0.025f32.min(c.height * 0.05), 0.015f32.min(c.height * 0.05))
    } else {
        (0.0, 0.0)
    };
    p.prism_z(&plan, foot, c.height - cap, 0);
    if !c.base {
        return;
    }
    let plate = half * c.base_scale.max(1.0);
    p.block(v(-plate, -plate, 0.0), v(plate, plate, foot), 0.002, 0);
    let over = half * 1.08;
    p.block(
        v(-over, -over, c.height - cap),
        v(over, over, c.height),
        0.002,
        0,
    );
    // Studs and nuts, in from the plate's corners between the flanges.
    let bolt = (c.diameter * 0.045).clamp(0.004, 0.02);
    let (x, y) = (half * 0.62, half * 0.55);
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let at = v(sx * x, sy * y, foot);
        let out = Vec3::Z;
        p.turned(
            &[
                (0.0, -0.001),
                (bolt * 1.9, -0.001),
                (bolt * 1.9, bolt * 0.25),
                (0.0, bolt * 0.25),
            ],
            at,
            out,
            20,
            0,
        );
        p.turned(
            &[
                (0.0, 0.0),
                (bolt * 1.6, 0.0),
                (bolt * 1.6, bolt * 1.6),
                (0.0, bolt * 1.6),
            ],
            at + out * bolt * 0.24,
            out,
            6,
            0,
        );
        p.rod(at, at + out * bolt * 3.4, bolt * 0.9, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::closed_with_volume;
    use super::*;

    const STYLES: [ColumnStyle; 4] = [
        ColumnStyle::Plain,
        ColumnStyle::Moulded,
        ColumnStyle::Fluted,
        ColumnStyle::Steel,
    ];

    #[test]
    fn a_column_of_any_kind_is_solid_and_as_high_as_asked() {
        for style in STYLES {
            for round in [true, false] {
                for base in [true, false] {
                    let m = column(&Column {
                        style,
                        round,
                        base,
                        ..Column::default()
                    });
                    let vol = closed_with_volume(&m);
                    let b = m.bounds();
                    let what = format!("{style:?} {round} {base}: {} {}", b.min, b.max);
                    assert!(b.min.z.abs() < 0.002, "{what}");
                    assert!((b.max.z - 2.7).abs() < 1e-4, "{what}");
                    let wide = b.max.x - b.min.x;
                    if base {
                        assert!(wide > 0.32 && wide < 0.42, "{what}");
                    } else {
                        assert!((wide - 0.3).abs() < 2e-3, "{what}");
                    }
                    assert!(vol < 0.3 * 0.3 * 2.7 * 1.1, "{what}: {vol}");
                }
            }
        }
    }

    /// A moulded shaft is thinner at its top, and flutes are cut out of it.
    #[test]
    fn a_shaft_tapers_and_its_flutes_are_hollow() {
        let of = |style, taper| {
            closed_with_volume(&column(&Column {
                style,
                taper,
                base: false,
                segments: 160,
                ..Column::default()
            }))
        };
        let full = std::f64::consts::PI * 0.15 * 0.15 * 2.7;
        let straight = of(ColumnStyle::Moulded, 0.0);
        assert!((straight - full).abs() < 0.002 * full, "{straight}");
        let tapered = of(ColumnStyle::Moulded, 0.14);
        assert!(tapered < 0.95 * full && tapered > 0.8 * full, "{tapered}");
        assert!(of(ColumnStyle::Fluted, 0.14) < tapered * 0.98);
        // Steel is mostly air.
        assert!(of(ColumnStyle::Steel, 0.0) < 0.25 * full);
    }

    #[test]
    fn sizes_that_leave_no_room_do_not_crash() {
        let nan = f32::NAN;
        for style in STYLES {
            for (diameter, height, base_scale) in [
                (nan, nan, nan),
                (2.0, 0.01, 1.0),
                (0.001, 20.0, 3.0),
                (0.3, 2.7, nan),
            ] {
                let m = column(&Column {
                    style,
                    diameter,
                    height,
                    base_scale,
                    taper: nan,
                    segments: 0,
                    ..Column::default()
                });
                assert!(m.positions().iter().all(|p| p.is_finite()));
            }
        }
    }
}
