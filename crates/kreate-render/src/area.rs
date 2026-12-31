//! Area lights as surfaces, for the rasterised view.
//!
//! A lamp that is a panel was a point in its middle to the viewport: its light
//! fell off as a bulb's does right up to its face, and a polished part showed a
//! speck where the photograph has a bright rectangle. What is wanted is the
//! integral of the BRDF over the panel, which has no closed form — and Heitz,
//! Dupuy, Hill and Neubelt's answer ("Real-Time Polygonal-Light Shading with
//! Linearly Transformed Cosines", 2016) is that a plain cosine lobe does have
//! one, over any polygon, and that a cosine lobe stretched by a matrix is very
//! nearly the GGX one. So the panel is carried through the matrix's inverse and
//! integrated against the cosine.
//!
//! The matrices are fitted here, to this renderer's own GGX and Smith terms
//! ([`fit`]), and shipped as a table: the fit takes seconds and its answer does
//! not change until the BRDF does. How much light the lobe sends on in all, and
//! how that goes with the Fresnel term, is the DFG table's business and stays
//! there — what comes out of here is the light the lobe *sees*, as a share of
//! the panel's own, which is what a prefiltered environment is. The two then go
//! through the same arithmetic ([`crate::shading::ambient_from`]), so a panel
//! that fills the sky lights a surface exactly as a sky of its brightness does.

use glam::{Mat3, Vec3};

use crate::brdf::{self, ALBEDO_LUT};

/// Four numbers to a cell, a cell for each `(NoV, roughness)` the DFG table
/// has.
pub const LTC_ENTRIES: usize = ALBEDO_LUT * ALBEDO_LUT;

/// The fitted matrices: `(m00, m02, m20, m22)` of the inverse, over its `m11`.
///
/// Written by `the_table_is_fitted`, an ignored test.
static TABLE: &[u8] = include_bytes!("area_ltc.bin");

/// The table, as the shader's buffer has it.
pub fn table() -> Vec<[f32; 4]> {
    let numbers: Vec<f32> = (TABLE.as_chunks::<4>().0.iter())
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    numbers.as_chunks::<4>().0.to_vec()
}

/// The matrix a panel is carried through, in the frame whose X lies toward the
/// viewer along the surface and whose Z is the normal.
pub fn inverse_at(table: &[[f32; 4]], nov: f32, roughness: f32) -> Mat3 {
    let last = (ALBEDO_LUT - 1) as f32;
    let index = |t: f32| (t.clamp(0.0, 1.0) * ALBEDO_LUT as f32 - 0.5).clamp(0.0, last);
    let (x, y) = (index(nov), index(roughness));
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(ALBEDO_LUT - 1), (y0 + 1).min(ALBEDO_LUT - 1));
    let (fx, fy) = (x.fract(), y.fract());
    let at = |x: usize, y: usize| glam::Vec4::from_array(table[y * ALBEDO_LUT + x]);
    let near = at(x0, y0).lerp(at(x1, y0), fx);
    let far = at(x0, y1).lerp(at(x1, y1), fx);
    inverse_of(near.lerp(far, fy).to_array())
}

fn inverse_of(c: [f32; 4]) -> Mat3 {
    // By columns: m02 is in the first row and the last column.
    Mat3::from_cols(
        Vec3::new(c[0], 0.0, c[2]),
        Vec3::Y,
        Vec3::new(c[1], 0.0, c[3]),
    )
}

/// What an edge from `a` to `b`, both unit vectors, adds to the integral of the
/// cosine about Z: the edge's angle times the Z of the way it turns about.
fn edge(a: Vec3, b: Vec3) -> f32 {
    let c = a.cross(b);
    let sine = c.length();
    if sine < 1e-7 {
        return 0.0;
    }
    c.z / sine * sine.atan2(a.dot(b))
}

/// The share of a cosine lobe about Z that the polygon `corners` fills, seen
/// from the origin: one for all of the hemisphere. What is below the horizon is
/// cut away. Which way round the corners go does not matter.
pub fn seen_share(corners: &[Vec3]) -> f32 {
    let mut sum = 0.0;
    // Where the outline goes under the horizon and where it comes up again: a
    // convex one does each once, and the horizon between is an edge too.
    let (mut down, mut up) = (Vec3::ZERO, Vec3::ZERO);
    let mut cut = false;
    for (i, &a) in corners.iter().enumerate() {
        let b = corners[(i + 1) % corners.len()];
        if a.z <= 0.0 && b.z <= 0.0 {
            continue;
        }
        let (mut from, mut to) = (a, b);
        if a.z <= 0.0 || b.z <= 0.0 {
            let on = a + (b - a) * (a.z / (a.z - b.z));
            let on = Vec3::new(on.x, on.y, 0.0);
            if a.z <= 0.0 {
                from = on;
                up = on.normalize_or_zero();
            } else {
                to = on;
                down = on.normalize_or_zero();
            }
            cut = true;
        }
        sum += edge(from.normalize_or_zero(), to.normalize_or_zero());
    }
    if cut {
        sum += edge(down, up);
    }
    (sum.abs() / std::f32::consts::TAU).min(1.0)
}

/// What of the polygon is above the horizon: its corners, and where its edges
/// cross it.
pub fn above(corners: &[Vec3]) -> Vec<Vec3> {
    let mut out = Vec::with_capacity(corners.len() + 1);
    for (i, &a) in corners.iter().enumerate() {
        let b = corners[(i + 1) % corners.len()];
        if a.z > 0.0 {
            out.push(a);
        }
        if (a.z > 0.0) != (b.z > 0.0) {
            let on = a + (b - a) * (a.z / (a.z - b.z));
            out.push(Vec3::new(on.x, on.y, 0.0));
        }
    }
    out
}

/// How much of a fitted lobe is above the surface: what is under it lights
/// nothing, so what is seen is a share of this.
///
/// The surface's plane is a plane through the lobe's own frame too, and half a
/// cosine lobe on one side of such a plane has a closed form.
fn over_the_surface(inverse: Mat3) -> f32 {
    let (a, c) = (inverse.x_axis.x, inverse.x_axis.z);
    0.5 + 0.5 * a / (a * a + c * c).sqrt().max(1e-12)
}

/// How many corners a round panel is given.
pub const ROUND_SIDES: usize = 8;
/// How much further out they are than the circle, for the same area.
pub const ROUND_REACH: f32 = 1.053_907;

/// The outline of a panel from the point it is seen from: `middle` to its
/// middle, `across` and `along` from there to the middles of two sides.
pub fn outline(middle: Vec3, across: Vec3, along: Vec3, round: bool) -> Vec<Vec3> {
    if !round {
        return vec![
            middle - across - along,
            middle + across - along,
            middle + across + along,
            middle - across + along,
        ];
    }
    (0..ROUND_SIDES)
        .map(|i| {
            let t = (i as f32 + 0.5) / ROUND_SIDES as f32 * std::f32::consts::TAU;
            middle + (across * t.cos() + along * t.sin()) * ROUND_REACH
        })
        .collect()
}

/// The frame the lobes are integrated in: X along the surface toward the
/// viewer, Z the normal. Its transpose carries a vector into it.
pub fn frame(n: Vec3, v: Vec3) -> Mat3 {
    let flat = v - n * n.dot(v);
    let x = flat
        .try_normalize()
        .unwrap_or_else(|| n.any_orthonormal_vector());
    Mat3::from_cols(x, n.cross(x), n)
}

/// How much of the panel's light a surface's mirror lobe sees: its luminance's
/// share, as a prefiltered environment's is.
pub fn gloss_share(table: &[[f32; 4]], corners: &[Vec3], n: Vec3, v: Vec3, roughness: f32) -> f32 {
    let into = frame(n, v).transpose();
    let here: Vec<Vec3> = corners.iter().map(|c| into * *c).collect();
    let lobe = inverse_at(table, n.dot(v).clamp(1e-4, 1.0), roughness);
    let seen: Vec<Vec3> = above(&here).iter().map(|c| lobe * *c).collect();
    (seen_share(&seen) / over_the_surface(lobe)).min(1.0)
}

/// How much of the cosine-weighted hemisphere the panel fills.
pub fn scatter_share(corners: &[Vec3], n: Vec3, v: Vec3) -> f32 {
    let into = frame(n, v).transpose();
    let seen: Vec<Vec3> = corners.iter().map(|c| into * *c).collect();
    seen_share(&seen)
}

/// How much of a panel's own light comes from its face as seen from a point,
/// where a grid in front of it lets less by aside.
///
/// Nine places on it, each by how large it looks from there: near one, what is
/// lit is lit by the part of it straight ahead, and its middle alone would leave
/// the ground under the edge of a softbox dark. `narrowness` is
/// [`crate::pathtrace::PtPanel`]'s, and `axis` the way it faces.
pub fn beam_over(middle: Vec3, across: Vec3, along: Vec3, axis: Vec3, narrowness: f32) -> f32 {
    if narrowness <= 0.0 {
        return 1.0;
    }
    let (mut through, mut whole) = (0.0f32, 0.0f32);
    for i in 0..9 {
        let u = ((i % 3) as f32 - 1.0) * (2.0 / 3.0);
        let v = ((i / 3) as f32 - 1.0) * (2.0 / 3.0);
        let way = middle + across * u + along * v;
        let d2 = way.length_squared().max(1e-12);
        let c = -way.dot(axis) / d2.sqrt();
        if c <= 0.0 {
            continue;
        }
        let weight = c / d2;
        whole += weight;
        through += weight * (1.0 - narrowness * (1.0 - c * c).max(0.0).sqrt() / c).max(0.0);
    }
    if whole > 0.0 {
        through / whole
    } else {
        0.0
    }
}

// --- the fit -----------------------------------------------------------------

/// A cosine lobe stretched by a matrix.
#[derive(Clone, Copy)]
struct Lobe {
    /// The matrix, its inverse and its determinant.
    m: Mat3,
    inverse: Mat3,
    det: f32,
}

impl Lobe {
    /// Three numbers to stretch by, and how much further than `lean` from the
    /// normal it leans, all angles about Y.
    fn new(lean: f32, p: [f32; 4]) -> Self {
        let m = Mat3::from_rotation_y(lean + p[3])
            * Mat3::from_cols(
                Vec3::new(p[0], 0.0, 0.0),
                Vec3::new(0.0, p[1], 0.0),
                Vec3::new(p[2], 0.0, 1.0),
            );
        Self {
            m,
            inverse: m.inverse(),
            det: m.determinant().abs(),
        }
    }

    /// Its density at `l`.
    fn at(&self, l: Vec3) -> f32 {
        let from = (self.inverse * l).normalize();
        let stretched = self.m * from;
        let long = stretched.length();
        from.z.max(0.0) * std::f32::consts::FRAC_1_PI * long * long * long / self.det
    }

    fn sample(&self, u: [f32; 2]) -> Vec3 {
        let (r, phi) = (u[0].sqrt(), std::f32::consts::TAU * u[1]);
        let l = Vec3::new(r * phi.cos(), r * phi.sin(), (1.0 - u[0]).max(0.0).sqrt());
        (self.m * l).normalize()
    }
}

/// The GGX lobe the table is fitted to, its Fresnel term left out: what comes
/// back toward `v`, the cosine in it, and the chance `sample` has of `l`.
fn target(v: Vec3, l: Vec3, alpha: f32) -> (f32, f32) {
    if l.z <= 0.0 {
        return (0.0, 0.0);
    }
    let h = (v + l).normalize();
    let noh = h.z.clamp(0.0, 1.0);
    let d = brdf::distribution(noh, alpha);
    let value = d * brdf::visibility(v.z.max(1e-4), l.z, alpha) * l.z;
    (value, d * noh / (4.0 * v.dot(h).max(1e-6)))
}

fn target_sample(v: Vec3, alpha: f32, u: [f32; 2]) -> Vec3 {
    let phi = std::f32::consts::TAU * u[0];
    let r = alpha * (u[1] / (1.0 - u[1]).max(1e-9)).sqrt();
    let h = Vec3::new(r * phi.cos(), r * phi.sin(), 1.0).normalize();
    2.0 * v.dot(h) * h - v
}

/// Even points over the unit square, `n` a side.
fn points(n: u32) -> impl Iterator<Item = [f32; 2]> {
    (0..n * n).map(move |i| {
        [
            ((i % n) as f32 + 0.5) / n as f32,
            ((i / n) as f32 + 0.5) / n as f32,
        ]
    })
}

/// How far a lobe is from the one it stands for: over the surface, which is
/// where either is asked.
fn miss(lobe: &Lobe, v: Vec3, alpha: f32, all: f32) -> f64 {
    let mut error = 0.0f64;
    let over = over_the_surface(lobe.inverse).max(1e-3);
    for u in points(32) {
        for l in [lobe.sample(u), target_sample(v, alpha, u)] {
            if l.z <= 0.0 {
                continue;
            }
            let (value, chance) = target(v, l, alpha);
            let mine = lobe.at(l);
            let (want, have) = (value / all, mine / over);
            // Squared over what there is, not cubed as the paper has it: near
            // grazing the peak is held a little less tightly and the shares of
            // whole panels, which is what is asked for, come out a third nearer.
            let apart = f64::from(want - have).powi(2) / f64::from(want + have).max(1e-12);
            error += apart / f64::from(chance + mine).max(1e-12);
        }
    }
    error / (32.0 * 32.0)
}

/// Nelder and Mead's search for the least of `f` from `from`.
fn least(from: [f32; 4], step: f32, f: impl Fn([f32; 4]) -> f64) -> [f32; 4] {
    let mut simplex: Vec<([f32; 4], f64)> = (0..5)
        .map(|i| {
            let mut p = from;
            if i > 0 {
                p[i - 1] += step;
            }
            (p, f(p))
        })
        .collect();
    let mix = |a: [f32; 4], b: [f32; 4], t: f32| -> [f32; 4] {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    };
    for _ in 0..240 {
        simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (best, worst) = (simplex[0], simplex[4]);
        if (worst.1 - best.1).abs() <= 1e-6 * (worst.1.abs() + best.1.abs()) {
            break;
        }
        let middle: [f32; 4] =
            std::array::from_fn(|i| simplex[..4].iter().map(|p| p.0[i]).sum::<f32>() / 4.0);
        let told = |p: [f32; 4]| (p, f(p));
        let across = told(mix(worst.0, middle, 2.0));
        let next = if across.1 < best.1 {
            let further = told(mix(worst.0, middle, 3.0));
            if further.1 < across.1 {
                further
            } else {
                across
            }
        } else if across.1 < simplex[3].1 {
            across
        } else {
            let nearer = match across.1 < worst.1 {
                true => told(mix(worst.0, middle, 1.5)),
                false => told(mix(worst.0, middle, 0.5)),
            };
            if nearer.1 >= worst.1.min(across.1) {
                for p in &mut simplex[1..] {
                    *p = told(mix(best.0, p.0, 0.5));
                }
                continue;
            }
            nearer
        };
        simplex[4] = next;
    }
    simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
    simplex[0].0
}

/// The table, worked out: a few seconds.
pub fn fit() -> Vec<[f32; 4]> {
    use rayon::prelude::*;
    let mut out = vec![[0.0f32; 4]; LTC_ENTRIES];
    out.par_chunks_mut(ALBEDO_LUT)
        .enumerate()
        .for_each(|(y, row)| {
            let roughness = ((y as f32 + 0.5) / ALBEDO_LUT as f32).max(brdf::MIN_ROUGHNESS);
            let alpha = roughness * roughness;
            let mut held = [alpha.max(0.01), alpha.max(0.01), 0.0, 0.0];
            // From straight on toward grazing, each from the one before.
            for x in (0..ALBEDO_LUT).rev() {
                let nov = (x as f32 + 0.5) / ALBEDO_LUT as f32;
                let v = Vec3::new((1.0 - nov * nov).sqrt(), 0.0, nov);
                let (mut all, mut lean) = (0.0f32, Vec3::ZERO);
                for u in points(64) {
                    let l = target_sample(v, alpha, u);
                    let (value, chance) = target(v, l, alpha);
                    if chance > 0.0 {
                        all += value / chance;
                        lean += l * (value / chance);
                    }
                }
                all /= 64.0 * 64.0;
                lean.y = 0.0;
                let lean = lean.x.atan2(lean.z);
                let held_to = |p: [f32; 4]| [p[0].max(1e-3), p[1].max(1e-3), p[2], p[3]];
                held = held_to(least(held, 0.05, |p| {
                    miss(&Lobe::new(lean, held_to(p)), v, alpha, all.max(1e-6))
                }));
                let i = Lobe::new(lean, held).inverse;
                let over = 1.0 / i.y_axis.y;
                row[x] = [
                    i.x_axis.x * over,
                    i.z_axis.x * over,
                    i.x_axis.z * over,
                    i.z_axis.z * over,
                ];
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes the table. Run when the BRDF's distribution or shadowing changes:
    /// `cargo test -p kreate-render --release the_table_is_fitted -- --ignored`.
    #[test]
    #[ignore = "writes src/area_ltc.bin"]
    fn the_table_is_fitted() {
        let bytes: Vec<u8> = fit()
            .iter()
            .flatten()
            .flat_map(|v: &f32| v.to_le_bytes())
            .collect();
        let to = concat!(env!("CARGO_MANIFEST_DIR"), "/src/area_ltc.bin");
        std::fs::write(to, bytes).expect("written");
    }

    /// What the mirror lobe sees of a panel, added up direction by direction.
    fn summed(corners: &[Vec3], n: Vec3, v: Vec3, roughness: f32) -> f32 {
        let alpha = roughness * roughness;
        let into = frame(n, v).transpose();
        let local: Vec<Vec3> = corners.iter().map(|c| into * *c).collect();
        let v = into * v;
        let inside = |l: Vec3| {
            let sides: Vec<f32> = (0..local.len())
                .map(|i| local[i].cross(local[(i + 1) % local.len()]).dot(l))
                .collect();
            sides.iter().all(|s| *s > 0.0) || sides.iter().all(|s| *s < 0.0)
        };
        let ahead = |l: Vec3| local.iter().any(|c| c.dot(l) > 0.0);
        let (mut all, mut seen) = (0.0f64, 0.0f64);
        for u in points(400) {
            let l = target_sample(v, alpha, u);
            let (value, chance) = target(v, l, alpha);
            if chance > 0.0 {
                let w = f64::from(value / chance);
                all += w;
                if ahead(l) && inside(l) {
                    seen += w;
                }
            }
        }
        (seen / all) as f32
    }

    #[test]
    fn a_panel_all_round_is_all_that_is_seen() {
        // A sky by another name: the share of a panel so near and so large
        // that there is nothing else is one, whatever the surface.
        let table = table();
        let corners = outline(
            Vec3::new(0.0, 0.0, 0.001),
            Vec3::X * 100.0,
            Vec3::Y * 100.0,
            false,
        );
        let n = Vec3::Z;
        for nov in [0.2f32, 0.6, 1.0] {
            let v = Vec3::new((1.0 - nov * nov).sqrt(), 0.0, nov);
            assert!((scatter_share(&corners, n, v) - 1.0).abs() < 1e-3);
            for roughness in [0.1, 0.4, 0.9] {
                let share = gloss_share(&table, &corners, n, v, roughness);
                assert!((share - 1.0).abs() < 0.01, "{nov} {roughness}: {share}");
            }
        }
    }

    #[test]
    fn a_far_panel_lights_as_a_point_of_its_candela_does() {
        // A square metre at twenty metres, square on: its share of the
        // hemisphere is A/(π d²), which is the inverse square law.
        for round in [false, true] {
            let half = if round {
                (1.0 / std::f32::consts::PI).sqrt()
            } else {
                0.5
            };
            let corners = outline(Vec3::Z * 20.0, Vec3::X * half, Vec3::Y * half, round);
            let share = scatter_share(&corners, Vec3::Z, Vec3::Z);
            let want = 1.0 / (std::f32::consts::PI * 400.0);
            assert!((share / want - 1.0).abs() < 0.01, "{round}: {share} {want}");
        }
    }

    #[test]
    fn what_is_below_the_horizon_gives_nothing() {
        let v = Vec3::new(0.5, 0.0, 0.8).normalize();
        let under = outline(Vec3::new(2.0, 0.0, -1.0), Vec3::Y, Vec3::Z * 0.5, false);
        assert_eq!(scatter_share(&under, Vec3::Z, v), 0.0);
        // Half of it above: as much as the half that is.
        let half = outline(Vec3::new(2.0, 0.0, 0.0), Vec3::Y, Vec3::Z, false);
        let top = outline(Vec3::new(2.0, 0.0, 0.5), Vec3::Y, Vec3::Z * 0.5, false);
        let (a, b) = (
            scatter_share(&half, Vec3::Z, v),
            scatter_share(&top, Vec3::Z, v),
        );
        assert!(a > 0.01 && (a - b).abs() < 1e-5, "{a} {b}");
    }

    #[test]
    fn a_panels_reflection_is_what_the_lobe_adds_up_to() {
        // The fit, held to the integral it stands for: panels beside, above and
        // cut by the horizon, seen from high and low, over surfaces from nearly
        // polished to rough.
        let table = table();
        let n = Vec3::Z;
        let panels = [
            outline(
                Vec3::new(-1.5, 0.0, 1.5),
                Vec3::Y,
                Vec3::new(0.5, 0.0, 0.5),
                false,
            ),
            outline(Vec3::new(0.0, 0.5, 1.0), Vec3::X, Vec3::Y * 0.3, true),
            outline(Vec3::new(-2.0, 0.3, 0.4), Vec3::Y, Vec3::Z, false),
        ];
        let (mut worst, mut total, mut count) = (0.0f32, 0.0f32, 0);
        for corners in &panels {
            for nov in [0.25f32, 0.5, 0.75, 0.95] {
                let v = Vec3::new((1.0 - nov * nov).sqrt(), 0.0, nov);
                for roughness in [0.15f32, 0.3, 0.5, 0.8] {
                    let fitted = gloss_share(&table, corners, n, v, roughness);
                    let summed = summed(corners, n, v, roughness);
                    let apart = (fitted - summed).abs();
                    worst = worst.max(apart);
                    total += apart;
                    count += 1;
                }
            }
        }
        let mean = total / count as f32;
        assert!(worst < 0.05, "the worst is {worst} out");
        assert!(mean < 0.01, "and on the whole {mean}");
    }
}
