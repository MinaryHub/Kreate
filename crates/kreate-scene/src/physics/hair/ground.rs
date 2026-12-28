//! What hair grows on: where its roots are, and which way it leaves them.
//!
//! Roots are strewn over a mesh as it is before anything bends it, and are
//! then places on its triangles. A body that walks takes them along, and a
//! strand keeps the way it was combed as against the skin under it.

use std::sync::Arc;

use kreate_math::{DAffine3, DMat3, DQuat, DVec3, Vec2, Vec3};
use kreate_mesh::attribute::{names, AttrData, Domain};
use kreate_mesh::MeshData;

use super::strand;
use crate::physics::collide::{Beside, Collider, Sides};
use crate::physics::soft::group_weights;
use crate::physics::{ParticleSettings, Rng};

/// How far from the middle hair is wholly to one side of a parting, as a part
/// of how far the hair goes.
const PARTING: f64 = 0.06;

/// Where a strand grows: a triangle, and what each of its corners counts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Root {
    pub triangle: u32,
    pub weights: DVec3,
}

/// A mesh hair grows on, ready to be strewn over.
#[derive(Clone, Debug, Default)]
pub struct Ground {
    tris: Vec<[u32; 3]>,
    /// The corners of the mesh the triangles' are.
    corners: Vec<[u32; 3]>,
    /// As it is before it is bent.
    points: Vec<Vec3>,
    /// The triangles round each vertex: `round[start[v]..start[v + 1]]`.
    start: Vec<u32>,
    round: Vec<u32>,
    /// The running total of how much of the hair each triangle gets, and
    /// what of that a place on it has to be as thick as, to be kept.
    share: Vec<f64>,
    /// How much hair each vertex has round it, where that is painted.
    thick: Option<Vec<f32>>,
    /// The middle of it, and half its width: what a parting is measured by.
    middle: f64,
    half: f64,
    /// The highest place hair grows at.
    top: f64,
    /// What a comb goes over, where the hair is combed.
    skin: Option<Arc<Skin>>,
}

/// A mesh as something to comb hair along.
#[derive(Debug)]
struct Skin {
    collider: Collider,
    sides: Sides,
}

impl Skin {
    /// The skin next to `p`, and whether hair of the weights `thick` grows on
    /// it there. `last` is a triangle that may well be the one.
    fn under(
        &self,
        p: Vec3,
        reach: f32,
        thick: Option<&[f32]>,
        last: Option<u32>,
        near: &mut Vec<u32>,
    ) -> Option<(Beside, bool)> {
        let b = self.collider.beside(&self.sides, p, reach, last, near)?;
        let hairy = |w: &[f32]| {
            let corners = self.collider.corners(b.on.triangle);
            let by = corners.map(|i| w[i as usize]);
            Vec3::from_array(by).dot(b.on.weights) > 0.05
        };
        Some((b, thick.is_none_or(hairy)))
    }
}

impl Ground {
    /// `mesh`, on which the hair of `settings` grows only where the vertex
    /// group of its name is painted, if there is one.
    pub fn new(mesh: &MeshData, settings: &ParticleSettings) -> Self {
        let tri = mesh.triangulate_corners();
        let (corners, _) = tri.corners.as_chunks::<3>();
        let corners = corners.to_vec();
        let of = mesh.corner_verts();
        let tris: Vec<[u32; 3]> = corners.iter().map(|t| t.map(|c| of[c as usize])).collect();
        let points = mesh.positions().to_vec();
        let mut start = vec![0u32; points.len() + 1];
        for v in tris.iter().flatten() {
            start[*v as usize + 1] += 1;
        }
        for i in 1..start.len() {
            start[i] += start[i - 1];
        }
        let mut next = start.clone();
        let mut round = vec![0u32; tris.len() * 3];
        for (t, v) in tris.iter().enumerate().flat_map(|(t, c)| c.map(|v| (t, v))) {
            round[next[v as usize] as usize] = t as u32;
            next[v as usize] += 1;
        }
        let thick = group_weights(mesh, &settings.name).map(<[f32]>::to_vec);
        let mut total = 0.0;
        let share = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| points[i as usize].as_dvec3());
                let most = thick.as_ref().map_or(1.0, |w| most_of(w, t));
                total += 0.5 * (b - a).cross(c - a).length() * most;
                total
            })
            .collect();
        // Of the part that has hair, not of the whole: a head's parting is
        // in the middle of the head.
        let hairy = points
            .iter()
            .enumerate()
            .filter(|(i, _)| thick.as_ref().is_none_or(|w| w[*i] > 0.0));
        let top = hairy.clone().map(|(_, p)| p.z).fold(f32::MIN, f32::max);
        let (low, high) = hairy.fold((f32::MAX, f32::MIN), |(a, b), (_, p)| {
            (a.min(p.x), b.max(p.x))
        });
        let (middle, half) = if low <= high {
            (f64::from(low + high) * 0.5, f64::from(high - low) * 0.5)
        } else {
            (0.0, 0.0)
        };
        let combed = settings.hair_comb != [0.0; 3] || settings.hair_part != 0.0;
        let skin = combed.then(|| {
            let collider = Collider::new(mesh, DAffine3::IDENTITY, 0.0, 0.0, 0.0);
            Arc::new(Skin {
                sides: collider.sides(),
                collider,
            })
        });
        Self {
            skin,
            tris,
            corners,
            points,
            start,
            round,
            share,
            thick,
            middle,
            half,
            top: f64::from(top),
        }
    }

    /// The highest place hair grows at, along the mesh's own Z.
    pub fn top(&self) -> f64 {
        self.top
    }

    /// As it is before it is bent.
    pub fn points(&self) -> &[Vec3] {
        &self.points
    }

    /// How much surface the hair is spread over.
    pub fn area(&self) -> f64 {
        let Some(w) = &self.thick else {
            return self.share.last().copied().unwrap_or(0.0);
        };
        let part = |t: &[u32; 3]| t.iter().map(|i| f64::from(w[*i as usize])).sum::<f64>() / 3.0;
        let of = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| self.points[i as usize].as_dvec3());
            0.5 * (b - a).cross(c - a).length()
        };
        self.tris.iter().map(|t| of(t) * part(t)).sum()
    }

    /// `count` roots, strewn by area from a sequence that begins with `seed`.
    /// `even` spreads them more evenly than chance does.
    pub fn roots(&self, count: u32, seed: u64, even: bool) -> Vec<Root> {
        let total = self.share.last().copied().unwrap_or(0.0);
        if total <= 0.0 {
            return Vec::new();
        }
        let mut rng = Rng::new(seed);
        let mut out = Vec::with_capacity(count as usize);
        let tries = u64::from(count) * 8;
        for i in 0..tries {
            if out.len() == count as usize {
                break;
            }
            let pick = if even {
                // Each its own part of the surface, one after another; what
                // is left out of it is made up for on the next time round.
                let part = (i % u64::from(count)) as f64;
                (part + rng.unit()) / f64::from(count) * total
            } else {
                rng.unit() * total
            };
            let t = self
                .share
                .partition_point(|c| *c < pick)
                .min(self.tris.len() - 1);
            let (mut u, mut v) = (rng.unit(), rng.unit());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            let root = Root {
                triangle: t as u32,
                weights: DVec3::new(1.0 - u - v, u, v),
            };
            if let Some(w) = &self.thick {
                let tri = &self.tris[t];
                let here: f64 = tri
                    .iter()
                    .zip(root.weights.to_array())
                    .map(|(i, by)| f64::from(w[*i as usize]) * by)
                    .sum();
                if rng.unit() * most_of(w, tri) >= here {
                    continue;
                }
            }
            out.push(root);
        }
        out
    }

    /// Where a root is on the mesh bent to `points`.
    pub fn place(&self, root: &Root, points: &[Vec3]) -> DVec3 {
        let [a, b, c] = self.tris[root.triangle as usize].map(|i| points[i as usize].as_dvec3());
        a * root.weights.x + b * root.weights.y + c * root.weights.z
    }

    /// The frame a strand grows in there: across the skin, across it the
    /// other way, and out of it. It turns with the triangle.
    pub fn frame(&self, root: &Root, points: &[Vec3]) -> DQuat {
        let tri = self.tris[root.triangle as usize];
        let flat = |t: usize| {
            let [a, b, c] = self.tris[t].map(|i| points[i as usize].as_dvec3());
            (b - a).cross(c - a)
        };
        let own = flat(root.triangle as usize).normalize_or(DVec3::Z);
        // Skin is round where the mesh has corners. A real edge, as a box
        // has, stays one: a face that turns away sharply is left out.
        let mut out = DVec3::ZERO;
        for (v, by) in tri.iter().zip(root.weights.to_array()) {
            let run = self.start[*v as usize] as usize..self.start[*v as usize + 1] as usize;
            let mut n = DVec3::ZERO;
            for t in &self.round[run] {
                let wide = flat(*t as usize);
                let along = wide.normalize_or_zero().dot(own);
                n += wide * ((along - 0.3) / 0.4).clamp(0.0, 1.0);
            }
            out += n.normalize_or(own) * by;
        }
        let z = out.normalize_or(own);
        let [a, b, _] = tri.map(|i| points[i as usize].as_dvec3());
        let x = b - a;
        let x = (x - z * x.dot(z))
            .try_normalize()
            .unwrap_or_else(|| z.any_orthonormal_vector());
        DQuat::from_mat3(&DMat3::from_cols(x, z.cross(x), z)).normalize()
    }

    /// How the pieces of a strand from `root` are turned from one another as
    /// `settings` has it combed: see [`strand::at_rest`].
    ///
    /// A comb goes along the skin, and so does what it combs: over the crown
    /// and down the back of a head. Past where hair grows the strand goes on
    /// the way it went, along what skin it still has under it and else
    /// straight.
    pub fn combed(&self, root: &Root, settings: &ParticleSettings) -> Vec<DQuat> {
        let frame = self.frame(root, &self.points);
        let pieces = pieces(settings);
        let up = strand::way(frame);
        let mut at = self.place(root, &self.points);
        let mut comb = DVec3::from_array(settings.hair_comb);
        if settings.hair_part != 0.0 && self.half > 0.0 {
            let side = (at.x - self.middle) / (self.half * PARTING);
            // It ends where the back of the head begins.
            let top = (up.z / 0.35).clamp(0.0, 1.0);
            comb.x += settings.hair_part * side.clamp(-1.0, 1.0) * top * top * (3.0 - 2.0 * top);
        }
        let much = comb.length();
        let Some(skin) = self
            .skin
            .as_ref()
            .filter(|_| comb.is_finite() && much > 0.0)
        else {
            return strand::at_rest(frame, (0..pieces).map(|_| up)).collect();
        };
        let piece = settings.hair_length.max(0.0) / pieces as f64;
        // How high over the skin it no longer rises.
        let level = (settings.hair_length / (much * much)).max(1e-6);
        let reach = (level + piece * 2.0) as f32;
        let (mut near, mut last) = (Vec::new(), None);
        let (mut normal, mut high) = (up, 0.0);
        let (mut lies, mut hairy) = (true, true);
        let mut going = up;
        let way = |k: usize| {
            if lies {
                let on_skin = |v: DVec3| v - normal * v.dot(normal);
                let along = if hairy {
                    // As flat wherever that is. Where the skin faces the way
                    // it is combed there is no way along it, and it falls;
                    // where it faces the way that comes from, it rises.
                    let along = on_skin(comb);
                    let there = (along.length() / much / 0.4).min(1.0);
                    let there = there * there * (3.0 - 2.0 * there);
                    let falls = on_skin(DVec3::NEG_Z * comb.dot(normal).signum());
                    along.normalize_or_zero() * there + falls * (1.0 - there)
                } else {
                    on_skin(going)
                };
                let along = along.clamp_length_max(1.0) * much;
                let by = if k == 0 { 0.5 } else { 1.0 };
                let rise = (1.0 - high / level).clamp(-0.3, 1.0);
                going = (normal * rise + along * by).normalize_or(going);
            }
            at += going * piece;
            let thick = self.thick.as_deref();
            let under = skin.under(at.as_vec3(), reach, thick, last, &mut near);
            lies = under.is_some();
            last = under.map(|(b, _)| b.on.triangle);
            if let Some((b, grows)) = under {
                (normal, high) = (b.normal.as_dvec3(), f64::from(b.apart));
                hairy &= grows;
            }
            going
        };
        strand::at_rest(frame, (0..pieces).map(way)).collect()
    }

    /// What the mesh's own picture is laid by at a root.
    pub fn uv(&self, root: &Root, layer: &[Vec2]) -> Vec2 {
        let [a, b, c] = self.corners[root.triangle as usize].map(|i| layer[i as usize]);
        let w = root.weights.as_vec3();
        a * w.x + b * w.y + c * w.z
    }
}

/// The largest of what a triangle's corners have.
fn most_of(w: &[f32], tri: &[u32; 3]) -> f64 {
    let most = tri.iter().map(|i| w[*i as usize]).fold(0.0, f32::max);
    f64::from(most)
}

/// A mesh's UVs, one a corner.
pub fn uvs(mesh: &MeshData) -> Option<&[Vec2]> {
    let layer = mesh.attributes().get(names::UV)?;
    match (&layer.domain, &layer.data) {
        (Domain::Corner, AttrData::F32x2(uv)) if uv.len() == mesh.num_corners() as usize => {
            Some(uv)
        }
        _ => None,
    }
}

/// How many pieces a strand has.
pub fn pieces(settings: &ParticleSettings) -> usize {
    settings.hair_segments.clamp(1, 64) as usize
}
