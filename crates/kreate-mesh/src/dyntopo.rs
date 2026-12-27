//! Dynamic topology: a sculpt stroke that cuts the surface finer where the
//! brush goes — Blender's Dyntopo.
//!
//! Before each dab touches the surface, the edges under it longer than the
//! detail size are split and those much shorter are collapsed, so the brush
//! always has about the same density of triangles to work with: a crease cut
//! into a coarse ball is a crease, not a jagged line between its few
//! vertices. Then the dab moves the vertices as any stroke does
//! ([`crate::sculpt::displace`]).
//!
//! The surface becomes triangles, as Blender's does. What a brush respects
//! goes with it: the mask, hidden faces and face sets are carried through
//! every cut, and what is masked or hidden is neither moved nor cut. The rest
//! — UVs, materials, weights, shape keys — is not carried through a surface
//! that is being re-cut (see [`loses`]).
//!
//! Like [`crate::sculpt::StrokeCache`] a [`DynCache`] picks up where the
//! stroke stopped, so a growing stroke costs its new dabs.

use std::collections::HashMap;
use std::sync::Arc;

use kreate_math::{Mat3, Vec3};

use crate::attribute::{names, AttrData, Domain};
use crate::sculpt::{self, displace, Brush, Dab, Posed, Stroke};
use crate::MeshData;

/// Edges shorter than this fraction of the detail size are collapsed.
const COLLAPSE: f32 = 0.4;
/// At most this many vertices are made by one dab, so a detail size set
/// absurdly small slows the stroke rather than eating the memory.
const MAX_NEW: usize = 20_000;
/// Triangles spanning more than this many hash cells go into `oversized` so a
/// huge coarse face never floods the spatial grid.
const MAX_CELLS_PER_TRI: i64 = 64;
/// A vertex masked this much is held: its edges are not cut, and nothing is
/// merged away from under it.
const HELD: f32 = 0.999;

/// What a stroke with dynamic topology would throw away from `mesh`, by
/// layer name: its UVs, colours and materials — and its weights and its shape
/// keys, each said once, however many there are. Empty when it has nothing
/// but its shape, and what a brush respects of it: when cutting it is free.
pub fn loses(mesh: &MeshData) -> Vec<String> {
    let attributes = mesh.attributes();
    let mut out = Vec::new();
    for layer in attributes.iter() {
        let name: &str = &layer.name;
        if name == names::POSITION || names::is_internal(name) {
            continue;
        }
        // Every face on the first material is no material to lose.
        if name == names::MATERIAL_INDEX
            && attributes
                .get_i32(name)
                .is_some_and(|v| v.iter().all(|m| *m == 0))
        {
            continue;
        }
        let said = match name.split_once(':') {
            Some(("weight", _)) => "weights",
            Some(("shape" | "shape-basis", _)) => "shape keys",
            _ => name,
        };
        if !out.iter().any(|o| o == said) {
            out.push(said.to_string());
        }
    }
    out
}

/// The layers a brush respects, as a mesh has them: what a stroke has to have
/// begun with to be picked up again.
#[derive(Default)]
struct Respected([Option<AttrData>; 4]);

impl Respected {
    fn of(mesh: &MeshData) -> Self {
        let layers = [
            sculpt::MASK,
            sculpt::FACE_SET,
            names::HIDE_VERT,
            names::HIDE_FACE,
        ];
        Self(layers.map(|name| mesh.attributes().get(name).map(|l| l.data.clone())))
    }

    fn same(&self, mesh: &MeshData) -> bool {
        let now = Self::of(mesh);
        self.0.iter().zip(&now.0).all(|pair| match pair {
            (None, None) => true,
            (Some(a), Some(b)) => a.same_bits_as(b),
            _ => false,
        })
    }
}

/// What a triangle carries through the cuts: the face set it is in, and
/// whether it is hidden.
#[derive(Clone, Copy, Default)]
struct Carried {
    face_set: i32,
    hidden: bool,
}

/// A stroke with dynamic topology, part-way through.
pub struct DynCache {
    original: Vec<Vec3>,
    corners: Vec<u32>,
    respected: Respected,
    key: (Stroke, u32),
    applied: Vec<Dab>,
    /// The pose the mesh stands in, when it stands in one.
    posed: Option<Posed>,
    pos: Vec<Vec3>,
    /// Where each vertex was when it was made — at the stroke's start, or
    /// when an edge was split — which the layer brush measures from.
    born: Vec<Vec3>,
    /// How much each vertex is held, 0 to 1.
    mask: Vec<f32>,
    tris: Vec<[u32; 3]>,
    carried: Vec<Carried>,
    alive: Vec<bool>,
    /// The triangles at each vertex.
    vtris: Vec<Vec<u32>>,
    /// The triangles splits have changed or made since it was last taken.
    changed: Vec<u32>,
    /// Spatial hash grid accelerating local brush queries from O(N) to O(k).
    cell_size: f32,
    grid: HashMap<(i32, i32, i32), Vec<u32>>,
    /// Per-triangle indexed cell span (`None` if dead or in `oversized`).
    tri_cells: Vec<Option<([i32; 3], [i32; 3])>>,
    /// Large triangles spanning more than `MAX_CELLS_PER_TRI` grid cells.
    oversized: Vec<u32>,
    /// Whether `t` is currently listed in `oversized`.
    in_oversized: Vec<bool>,
}

impl DynCache {
    pub fn new(mesh: &MeshData, stroke: &Stroke, detail: f32) -> Self {
        let tri = mesh.triangulate();
        let (t, _) = tri.indices.as_chunks::<3>();
        let pos = mesh.positions().to_vec();
        let mut vtris = vec![Vec::new(); pos.len()];
        for (i, tri) in t.iter().enumerate() {
            for v in tri {
                vtris[*v as usize].push(i as u32);
            }
        }
        // Choose a cell size proportional to the brush detail & mesh extent so
        // typical brush spheres touch a small constant number of cells.
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for &p in &pos {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        let diag = if pos.is_empty() {
            1.0
        } else {
            (hi - lo).length().max(1e-3)
        };
        let target_cells = (t.len().max(1) as f32).cbrt().clamp(4.0, 64.0);
        let cell_size = (detail * 6.0).max(diag / target_cells).max(1e-3);
        let n_tris = t.len();
        let sets = sculpt::face_sets_of(mesh);
        let hidden = crate::selection::hidden_flags(mesh, Domain::Face);
        let of_face = |f: &u32| Carried {
            face_set: sets[*f as usize],
            hidden: hidden[*f as usize],
        };
        let mut cache = Self {
            original: pos.clone(),
            corners: mesh.corner_verts().to_vec(),
            respected: Respected::of(mesh),
            key: (Self::key(stroke), detail.to_bits()),
            applied: Vec::new(),
            posed: None,
            mask: sculpt::mask_of(mesh),
            carried: tri.tri_to_face.iter().map(of_face).collect(),
            born: pos.clone(),
            pos,
            alive: vec![true; n_tris],
            tris: t.to_vec(),
            vtris,
            changed: Vec::new(),
            cell_size,
            grid: HashMap::new(),
            tri_cells: vec![None; n_tris],
            oversized: Vec::new(),
            in_oversized: vec![false; n_tris],
        };
        for i in 0..n_tris as u32 {
            cache.reindex_tri(i);
        }
        cache
    }

    /// The same stroke on a mesh that is a body in a pose.
    pub fn posed(mut self, posed: Option<Posed>) -> Self {
        self.posed = posed;
        self
    }

    #[inline]
    fn cell_of(&self, p: Vec3) -> [i32; 3] {
        let inv = 1.0 / self.cell_size;
        [
            (p.x * inv).floor() as i32,
            (p.y * inv).floor() as i32,
            (p.z * inv).floor() as i32,
        ]
    }

    fn unindex_tri(&mut self, t: u32) {
        let ti = t as usize;
        if let Some((lo, hi)) = self.tri_cells[ti].take() {
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    for z in lo[2]..=hi[2] {
                        if let Some(bucket) = self.grid.get_mut(&(x, y, z)) {
                            if let Some(pos) = bucket.iter().position(|&id| id == t) {
                                bucket.swap_remove(pos);
                            }
                        }
                    }
                }
            }
        }
        if self.in_oversized[ti] {
            if let Some(pos) = self.oversized.iter().position(|&id| id == t) {
                self.oversized.swap_remove(pos);
            }
            self.in_oversized[ti] = false;
        }
    }

    fn reindex_tri(&mut self, t: u32) {
        let ti = t as usize;
        if ti >= self.tri_cells.len() {
            self.tri_cells.resize(ti + 1, None);
            self.in_oversized.resize(ti + 1, false);
        }
        if !self.alive[ti] {
            self.unindex_tri(t);
            return;
        }
        let [a, b, c] = self.tris[ti].map(|v| self.pos[v as usize]);
        let lo = self.cell_of(a.min(b).min(c));
        let hi = self.cell_of(a.max(b).max(c));
        if self.tri_cells[ti] == Some((lo, hi)) && !self.in_oversized[ti] {
            return;
        }
        self.unindex_tri(t);
        let span = (i64::from(hi[0]) - i64::from(lo[0]) + 1)
            .saturating_mul(i64::from(hi[1]) - i64::from(lo[1]) + 1)
            .saturating_mul(i64::from(hi[2]) - i64::from(lo[2]) + 1);
        if span <= 0 || span > MAX_CELLS_PER_TRI {
            self.oversized.push(t);
            self.in_oversized[ti] = true;
            return;
        }
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    self.grid.entry((x, y, z)).or_default().push(t);
                }
            }
        }
        self.tri_cells[ti] = Some((lo, hi));
    }

    /// Returns deduplicated candidate living triangles overlapping the sphere
    /// `(centre, radius)`.
    fn query_candidates(&self, centre: Vec3, radius: f32) -> Vec<u32> {
        let r = Vec3::splat(radius);
        let lo = self.cell_of(centre - r);
        let hi = self.cell_of(centre + r);
        let span = (i64::from(hi[0]) - i64::from(lo[0]) + 1)
            .saturating_mul(i64::from(hi[1]) - i64::from(lo[1]) + 1)
            .saturating_mul(i64::from(hi[2]) - i64::from(lo[2]) + 1);
        // If the brush sphere is huge relative to the grid, fall back to a
        // linear pass instead of iterating thousands of empty cells.
        if span <= 0 || span > 4096 {
            return (0..self.tris.len() as u32)
                .filter(|&t| self.alive[t as usize])
                .collect();
        }
        let mut out = Vec::with_capacity(self.oversized.len() + 64);
        out.extend_from_slice(&self.oversized);
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    if let Some(bucket) = self.grid.get(&(x, y, z)) {
                        out.extend_from_slice(bucket);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    fn key(stroke: &Stroke) -> Stroke {
        Stroke {
            grab: Vec3::ZERO,
            ..stroke.clone()
        }
    }

    /// Whether `dabs` on `mesh` continues what this has done.
    pub fn fits(&self, mesh: &MeshData, stroke: &Stroke, detail: f32, dabs: &[Dab]) -> bool {
        self.key == (Self::key(stroke), detail.to_bits())
            && dabs.starts_with(&self.applied)
            && mesh.corner_verts() == self.corners.as_slice()
            && mesh.positions() == self.original.as_slice()
            && self.respected.same(mesh)
    }

    /// Applies the new dabs, re-cutting under each, and replaces `mesh` with
    /// the result. `detail` is the edge length aimed at.
    pub fn run(&mut self, mesh: &mut MeshData, dabs: &[Dab], stroke: &Stroke, detail: f32) -> bool {
        let start = self.applied.len().min(dabs.len());
        let mut any = false;
        let mut before = start
            .checked_sub(1)
            .map(|p| stroke.copies_at(dabs[p].centre, self.posed.as_ref()));
        for d in &dabs[start..] {
            let copies = stroke.copies_at(d.centre, self.posed.as_ref());
            for (k, (centre, turn)) in copies.iter().enumerate() {
                let dab = Dab {
                    centre: *centre,
                    ..*d
                };
                let from = before.as_ref().map(|b| b[k].0);
                any |= self.dab(dab, from, stroke, *turn, detail.max(1e-5));
            }
            before = Some(copies);
        }
        self.applied = dabs.to_vec();
        if any {
            *mesh = self.to_mesh();
        }
        any
    }

    fn edge_tris(&self, a: u32, b: u32) -> Vec<u32> {
        self.vtris[a as usize]
            .iter()
            .copied()
            .filter(|t| self.alive[*t as usize] && self.tris[*t as usize].contains(&b))
            .collect()
    }

    fn split(&mut self, a: u32, b: u32) -> bool {
        let shared = self.edge_tris(a, b);
        if shared.is_empty() {
            return false;
        }
        let m = self.pos.len() as u32;
        self.pos
            .push((self.pos[a as usize] + self.pos[b as usize]) * 0.5);
        self.born
            .push((self.born[a as usize] + self.born[b as usize]) * 0.5);
        self.mask
            .push((self.mask[a as usize] + self.mask[b as usize]) * 0.5);
        self.vtris.push(Vec::new());
        for t in shared {
            let tri = self.tris[t as usize];
            let first = tri.map(|v| if v == b { m } else { v });
            let second = tri.map(|v| if v == a { m } else { v });
            self.tris[t as usize] = first;
            self.vtris[b as usize].retain(|x| *x != t);
            self.vtris[m as usize].push(t);
            let new = self.tris.len() as u32;
            self.changed.extend([t, new]);
            self.tris.push(second);
            self.carried.push(self.carried[t as usize]);
            self.alive.push(true);
            for v in second {
                self.vtris[v as usize].push(new);
            }
            self.reindex_tri(t);
            self.reindex_tri(new);
        }
        true
    }

    fn neighbours(&self, v: u32) -> Vec<u32> {
        let mut out: Vec<u32> = self.vtris[v as usize]
            .iter()
            .filter(|t| self.alive[**t as usize])
            .flat_map(|t| self.tris[*t as usize])
            .filter(|w| *w != v)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    fn on_border(&self, v: u32) -> bool {
        self.neighbours(v)
            .iter()
            .any(|w| self.edge_tris(v, *w).len() != 2)
    }

    fn normal_of(&self, t: [u32; 3]) -> Vec3 {
        let [a, b, c] = t.map(|i| self.pos[i as usize]);
        (b - a).cross(c - a)
    }

    /// Whether a hidden triangle meets at `v`.
    fn by_hidden(&self, v: u32) -> bool {
        let mut around = self.vtris[v as usize].iter();
        around.any(|t| self.alive[*t as usize] && self.carried[*t as usize].hidden)
    }

    /// Whether `v` is out of sight: on triangles, and all of them hidden.
    fn hidden(&self, v: u32) -> bool {
        self.by_hidden(v)
            && self.vtris[v as usize]
                .iter()
                .all(|t| !self.alive[*t as usize] || self.carried[*t as usize].hidden)
    }

    /// Merges `b` into `a`, when that leaves the surface a surface: an inside
    /// edge, the two triangles either side the only shared neighbours, and no
    /// triangle turned over. At their middle — or nearer the one the mask
    /// holds more, and at it when it is held wholly.
    fn collapse(&mut self, a: u32, b: u32) -> bool {
        let free = |v: u32| 1.0 - self.mask[v as usize].clamp(0.0, 1.0);
        let (fa, fb) = (free(a), free(b));
        if (fa <= 1.0 - HELD && fb <= 1.0 - HELD) || self.by_hidden(a) || self.by_hidden(b) {
            return false;
        }
        let along = fa / (fa + fb);
        let shared = self.edge_tris(a, b);
        if shared.len() != 2 || self.on_border(a) || self.on_border(b) {
            return false;
        }
        let (na, nb) = (self.neighbours(a), self.neighbours(b));
        let common = na.iter().filter(|v| nb.contains(v)).count();
        if common != 2 {
            return false;
        }
        let mid = self.pos[a as usize].lerp(self.pos[b as usize], along);
        // Every triangle that keeps going must not flip.
        for v in [a, b] {
            for t in &self.vtris[v as usize] {
                if !self.alive[*t as usize] || shared.contains(t) {
                    continue;
                }
                let before = self.normal_of(self.tris[*t as usize]);
                let after_tri =
                    self.tris[*t as usize].map(|x| if x == a || x == b { u32::MAX } else { x });
                let [p, q, r] = after_tri.map(|x| {
                    if x == u32::MAX {
                        mid
                    } else {
                        self.pos[x as usize]
                    }
                });
                let after = (q - p).cross(r - p);
                if before.dot(after) <= 0.0 {
                    return false;
                }
            }
        }
        for t in &shared {
            self.alive[*t as usize] = false;
            self.unindex_tri(*t);
        }
        let moving: Vec<u32> = self.vtris[b as usize]
            .iter()
            .copied()
            .filter(|t| self.alive[*t as usize])
            .collect();
        for t in moving {
            for v in self.tris[t as usize].iter_mut() {
                if *v == b {
                    *v = a;
                }
            }
            self.vtris[a as usize].push(t);
        }
        self.vtris[b as usize].clear();
        self.born[a as usize] = self.born[a as usize].lerp(self.born[b as usize], along);
        self.mask[a as usize] = self.mask[a as usize].max(self.mask[b as usize]);
        self.pos[a as usize] = mid;
        let affected: Vec<u32> = self.vtris[a as usize]
            .iter()
            .copied()
            .filter(|t| self.alive[*t as usize])
            .collect();
        for t in affected {
            self.reindex_tri(t);
        }
        true
    }

    /// The edges of the living triangles in sight touching `verts`, once each.
    fn edges_near(&self, verts: &[u32]) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for v in verts {
            for t in &self.vtris[*v as usize] {
                if !self.alive[*t as usize] || self.carried[*t as usize].hidden {
                    continue;
                }
                let tri = self.tris[*t as usize];
                for k in 0..3 {
                    let (x, y) = (tri[k], tri[(k + 1) % 3]);
                    out.push((x.min(y), x.max(y)));
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The living triangles that come within `radius` of `centre`: a box
    /// test first, the exact distance only for what it lets through.
    fn reaching(&self, tris: impl Iterator<Item = u32>, centre: Vec3, radius: f32) -> Vec<u32> {
        tris.filter(|t| {
            if !self.alive[*t as usize] {
                return false;
            }
            let [a, b, c] = self.tris[*t as usize].map(|v| self.pos[v as usize]);
            let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
            centre.clamp(lo, hi).distance_squared(centre) < radius * radius
                && triangle_distance(a, b, c, centre) < radius
        })
        .collect()
    }

    /// The corners of `tris`, once each, in order.
    fn corners_of(&self, tris: &[u32]) -> Vec<u32> {
        let mut out: Vec<u32> = tris
            .iter()
            .filter(|t| self.alive[**t as usize])
            .flat_map(|t| self.tris[*t as usize])
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The vertices of `tris` within `radius` of `centre`.
    fn within(&self, tris: &[u32], centre: Vec3, radius: f32) -> Vec<u32> {
        let mut out = self.corners_of(tris);
        out.retain(|v| self.pos[*v as usize].distance(centre) < radius);
        out
    }

    fn dab(
        &mut self,
        dab: Dab,
        from: Option<Vec3>,
        stroke: &Stroke,
        turn: Mat3,
        detail: f32,
    ) -> bool {
        // Re-cut under the brush: long edges split, longest first, a few
        // rounds over; then short ones collapsed.
        let reach = dab.radius * 1.1;
        let made = self.pos.len();
        // The whole surface is looked through once a dab. Nothing outside
        // the brush's reach comes into it while cutting: a split leaves
        // the parts of a far triangle inside the triangle, as far, and the
        // new ones are looked at as they come. Every later look is over
        // those alone — on a dense surface it was all of a frame's cost.
        let first = self.tris.len() as u32;
        let candidates = self.query_candidates(dab.centre, reach);
        let mut nearby = self.reaching(candidates.into_iter(), dab.centre, reach);
        // A round splits every long edge in reach, so the next has only
        // the triangles those splits changed to look at.
        let mut look = nearby.clone();
        self.changed.clear();
        for _ in 0..6 {
            // The triangles the brush touches, not only those with a corner
            // inside it: on a coarse mesh — a cube, a few big faces — the
            // brush lands in the middle of a face with no corner near, and
            // went on without cutting anything.
            let near = self.corners_of(&look);
            let mut long: Vec<(f32, u32, u32)> = self
                .edges_near(&near)
                .into_iter()
                // What the mask holds stays as it is, cuts and all.
                .filter(|(a, b)| self.mask[*a as usize].min(self.mask[*b as usize]) < HELD)
                .filter_map(|(a, b)| {
                    let (pa, pb) = (self.pos[a as usize], self.pos[b as usize]);
                    let len = pa.distance(pb);
                    (len > detail && segment_distance(pa, pb, dab.centre) < reach)
                        .then_some((len, a, b))
                })
                .collect();
            if long.is_empty() || self.pos.len() - made > MAX_NEW {
                break;
            }
            long.sort_by(|x, y| y.0.total_cmp(&x.0));
            for (_, a, b) in long {
                if self.pos.len() - made > MAX_NEW {
                    break;
                }
                // Still an edge, still long: an earlier split may have cut it.
                if self.pos[a as usize].distance(self.pos[b as usize]) > detail {
                    self.split(a, b);
                }
            }
            let mut changed = std::mem::take(&mut self.changed);
            changed.sort_unstable();
            changed.dedup();
            look = self.reaching(changed.into_iter(), dab.centre, reach);
        }
        nearby.retain(|t| self.alive[*t as usize]);
        // Collapsing moves only corners inside the brush, onto the middle
        // of an edge inside it.
        let fresh: Vec<u32> = nearby
            .iter()
            .copied()
            .chain(first..self.tris.len() as u32)
            .collect();
        let near = self.within(&fresh, dab.centre, dab.radius);
        for (a, b) in self.edges_near(&near) {
            if self.vtris[a as usize].is_empty() || self.vtris[b as usize].is_empty() {
                continue;
            }
            if self.pos[a as usize].distance(self.pos[b as usize]) < detail * COLLAPSE {
                self.collapse(a, b);
            }
        }
        // The brush, on the surface as it now is.
        let near = if stroke.brush == Brush::SnakeHook {
            (0..self.pos.len() as u32)
                .filter(|v| !self.vtris[*v as usize].is_empty())
                .collect()
        } else {
            let fresh: Vec<u32> = fresh
                .iter()
                .copied()
                .chain(first..self.tris.len() as u32)
                .collect();
            self.within(&fresh, dab.centre, dab.radius)
        };
        let mut under: Vec<(usize, f32)> = near
            .iter()
            .map(|v| {
                let d = self.pos[*v as usize].distance(dab.centre);
                let free = 1.0 - self.mask[*v as usize].clamp(0.0, 1.0);
                (
                    *v as usize,
                    falloff_weight(stroke, d, dab.radius) * dab.pressure.clamp(0.0, 1.0) * free,
                )
            })
            .filter(|(v, w)| *w > 0.0 && !self.hidden(*v as u32))
            .collect();
        let mut normal = vec![Vec3::ZERO; self.pos.len()];
        for (v, _) in &under {
            let n = self.vtris[*v]
                .iter()
                .filter(|t| self.alive[**t as usize])
                .fold(Vec3::ZERO, |s, t| {
                    s + self.normal_of(self.tris[*t as usize])
                });
            normal[*v] = n.normalize_or_zero();
        }
        if stroke.front_only || stroke.alpha.is_some() {
            for (v, w) in &mut under {
                let from = self.born[*v] - dab.centre;
                *w *= sculpt::seen(stroke, turn, normal[*v], from, dab.radius);
            }
            under.retain(|(_, w)| *w > 0.0);
        }
        if under.is_empty() {
            return self.pos.len() != made;
        }
        let neighbours: std::collections::HashMap<usize, Vec<u32>> =
            if matches!(stroke.brush, Brush::Smooth) || stroke.auto_smooth > 0.0 {
                under
                    .iter()
                    .map(|(v, _)| (*v, self.neighbours(*v as u32)))
                    .collect()
            } else {
                Default::default()
            };
        let empty: &[u32] = &[];
        displace(
            stroke,
            dab,
            from,
            &under,
            &mut self.pos,
            &self.born,
            &normal,
            |i| neighbours.get(&i).map_or(empty, |n| n.as_slice()),
        );
        // Keep the spatial grid synced with every triangle whose vertex moved.
        let mut moved_tris: Vec<u32> = Vec::with_capacity(under.len() * 6);
        for (v, _) in &under {
            for &t in &self.vtris[*v] {
                if self.alive[t as usize] {
                    moved_tris.push(t);
                }
            }
        }
        moved_tris.sort_unstable();
        moved_tris.dedup();
        for t in moved_tris {
            self.reindex_tri(t);
        }
        true
    }

    /// The surface as a mesh: the living triangles, over the vertices they
    /// use. Built straight into the mesh's own arrays — a list per triangle
    /// was most of a frame's cost on a dense surface.
    fn to_mesh(&self) -> MeshData {
        let mut map = vec![u32::MAX; self.pos.len()];
        let mut positions = Vec::with_capacity(self.pos.len());
        let mut mask = Vec::with_capacity(self.pos.len());
        let mut sets = Vec::with_capacity(self.tris.len());
        let mut hidden = Vec::with_capacity(self.tris.len());
        let mut corners = Vec::with_capacity(self.tris.len() * 3);
        for (t, tri) in self.tris.iter().enumerate() {
            if !self.alive[t] {
                continue;
            }
            for v in tri {
                if map[*v as usize] == u32::MAX {
                    map[*v as usize] = positions.len() as u32;
                    positions.push(self.pos[*v as usize]);
                    mask.push(self.mask[*v as usize]);
                }
                corners.push(map[*v as usize]);
            }
            sets.push(self.carried[t].face_set);
            hidden.push(self.carried[t].hidden);
        }
        let offsets: Vec<u32> = (0..=corners.len() as u32 / 3).map(|f| f * 3).collect();
        let mut mesh = MeshData::from_csr(positions.len() as u32, offsets, corners, Vec::new())
            .expect("every corner names a vertex just made");
        mesh.positions_mut().copy_from_slice(&positions);
        let layers = mesh.attributes_mut();
        if mask.iter().any(|m| *m != 0.0) {
            let mask = AttrData::F32(Arc::new(mask));
            layers.insert(sculpt::MASK, Domain::Point, mask);
        }
        if sets.iter().any(|s| *s != 0) {
            let sets = AttrData::I32(Arc::new(sets));
            layers.insert(sculpt::FACE_SET, Domain::Face, sets);
        }
        if hidden.iter().any(|h| *h) {
            crate::selection::hide_faces(&mut mesh, hidden);
        }
        mesh
    }
}

/// The falloff a stroke uses, for dynamic topology's own search.
fn falloff_weight(stroke: &Stroke, distance: f32, radius: f32) -> f32 {
    crate::sculpt::falloff_of(stroke.falloff, distance, radius)
}

/// How far `p` is from the segment `a b`.
fn segment_distance(a: Vec3, b: Vec3, p: Vec3) -> f32 {
    let d = b - a;
    let t = ((p - a).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0);
    (a + d * t).distance(p)
}

/// How far `p` is from the triangle `a b c`: the nearest point of it, inside
/// or on an edge or a corner (Ericson's closest point on a triangle).
fn triangle_distance(a: Vec3, b: Vec3, c: Vec3, p: Vec3) -> f32 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return p.distance(a);
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return p.distance(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return segment_distance(a, b, p);
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return p.distance(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return segment_distance(a, c, p);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return segment_distance(b, c, p);
    }
    let denom = 1.0 / (va + vb + vc).max(1e-30);
    let (v, w) = (vb * denom, vc * denom);
    (a + ab * v + ac * w).distance(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn stroke(brush: Brush) -> Stroke {
        Stroke {
            brush,
            strength: 1.0,
            ..Stroke::default()
        }
    }

    fn edges(m: &MeshData) -> Vec<f32> {
        m.edges()
            .iter()
            .map(|[a, b]| m.positions()[*a as usize].distance(m.positions()[*b as usize]))
            .collect()
    }

    #[test]
    fn a_dab_cuts_the_surface_under_it_to_the_detail_size() {
        let base = primitives::grid(2.0, 4, 4);
        let mut m = base.clone();
        let mut cache = DynCache::new(&m, &stroke(Brush::Draw), 0.1);
        assert!(cache.run(
            &mut m,
            &[Dab::new(Vec3::ZERO, 0.5)],
            &stroke(Brush::Draw),
            0.1
        ));
        assert!(
            m.num_faces() > base.num_faces() * 4,
            "{} faces",
            m.num_faces()
        );
        // Under the brush the edges are near the detail size; far away the
        // grid is as it was.
        let fine = m
            .edges()
            .iter()
            .filter(|[a, b]| {
                let mid = (m.positions()[*a as usize] + m.positions()[*b as usize]) * 0.5;
                mid.truncate().length() < 0.2
            })
            .map(|[a, b]| m.positions()[*a as usize].distance(m.positions()[*b as usize]))
            .fold(0.0f32, f32::max);
        assert!(fine <= 0.15, "the longest edge under the brush: {fine}");
        assert!(
            edges(&m).iter().any(|l| *l > 0.45),
            "the far grid untouched"
        );
        assert!(
            m.positions().iter().map(|p| p.z).fold(f32::MIN, f32::max) > 0.02,
            "and drawn"
        );
    }

    /// The default cube: eight corners, the brush in the middle of a face
    /// with none of them near. The face is cut there and drawn out.
    #[test]
    fn a_brush_in_the_middle_of_a_big_face_cuts_and_draws() {
        let base = primitives::cube(2.0);
        let mut m = base.clone();
        let centre = Vec3::new(0.0, 0.0, 1.0);
        let mut cache = DynCache::new(&m, &stroke(Brush::Draw), 0.06);
        let mut dabs = Vec::new();
        for _ in 0..4 {
            dabs.push(Dab::new(centre, 0.3));
            cache.run(&mut m, &dabs, &stroke(Brush::Draw), 0.06);
        }
        assert!(m.num_verts() > 50, "{} vertices", m.num_verts());
        let top = m.positions().iter().map(|p| p.z).fold(f32::MIN, f32::max);
        assert!(top > 1.01, "drawn out of the face: {top}");
    }

    #[test]
    fn a_bare_shape_loses_nothing_and_a_textured_one_its_uvs() {
        // Whatever the primitive is made with — UVs, say — taken off.
        let mut bare = primitives::cube(2.0);
        for name in loses(&primitives::cube(2.0)) {
            bare.attributes_mut().remove(&name);
        }
        assert!(loses(&bare).is_empty());
        let mut textured = bare.clone();
        let corners = textured.corner_verts().len();
        textured.attributes_mut().insert(
            crate::attribute::names::UV,
            crate::attribute::Domain::Corner,
            crate::attribute::AttrData::F32x2(std::sync::Arc::new(vec![
                kreate_math::Vec2::ZERO;
                corners
            ])),
        );
        assert_eq!(loses(&textured), vec!["uv".to_string()]);
        // A body's bones and expressions are said as what they are, once.
        let n = bare.num_verts() as usize;
        for name in ["weight:Arm", "weight:Leg", "shape:Smile", "shape:Frown"] {
            let nothing = match name.starts_with("weight") {
                true => AttrData::F32(Arc::new(vec![0.0; n])),
                false => AttrData::F32x3(Arc::new(vec![Vec3::ZERO; n])),
            };
            bare.attributes_mut().insert(name, Domain::Point, nothing);
        }
        assert_eq!(loses(&bare), ["shape keys", "weights"]);
    }

    /// A sheet, its left half masked, in two face sets by the sign of Y.
    fn half_held() -> MeshData {
        let mut m = primitives::grid(2.0, 8, 8);
        let held = |p: &Vec3| if p.x < -0.01 { 1.0 } else { 0.0 };
        let mask: Vec<f32> = m.positions().iter().map(held).collect();
        let sets: Vec<i32> = (0..m.num_faces())
            .map(|f| {
                let ring = m.face_verts(f);
                let y: f32 = ring.iter().map(|v| m.positions()[*v as usize].y).sum();
                if y > 0.0 {
                    7
                } else {
                    3
                }
            })
            .collect();
        let layers = m.attributes_mut();
        layers.insert(sculpt::MASK, Domain::Point, AttrData::F32(Arc::new(mask)));
        layers.insert(
            sculpt::FACE_SET,
            Domain::Face,
            AttrData::I32(Arc::new(sets)),
        );
        m
    }

    fn cut(base: &MeshData, s: &Stroke, dabs: &[Dab], detail: f32) -> (MeshData, bool) {
        let mut m = base.clone();
        let any = DynCache::new(base, s, detail).run(&mut m, dabs, s, detail);
        (m, any)
    }

    #[test]
    fn what_the_mask_holds_is_neither_moved_nor_cut() {
        let base = half_held();
        assert!(loses(&base).iter().all(|l| l == "uv"), "{:?}", loses(&base));
        for brush in [Brush::Draw, Brush::Smooth, Brush::Pinch, Brush::SnakeHook] {
            // Coarser than the sheet as well, which merges what is short.
            for detail in [0.06, 0.8] {
                let dabs: Vec<Dab> = (0..5)
                    .map(|i| Dab::new(Vec3::new(i as f32 * 0.05, 0.0, 0.0), 0.7))
                    .collect();
                let (m, _) = cut(&base, &stroke(brush), &dabs, detail);
                let held: Vec<Vec3> = {
                    let mask = sculpt::mask_of(&m);
                    let all = m.positions().iter().zip(&mask);
                    all.filter(|(_, m)| **m >= 1.0).map(|(p, _)| *p).collect()
                };
                let before: Vec<Vec3> = {
                    let all = base.positions().iter();
                    all.filter(|p| p.x < -0.01).copied().collect()
                };
                assert_eq!(held.len(), before.len(), "{brush:?} {detail}");
                for p in &before {
                    assert!(held.contains(p), "{brush:?} {detail} moved {p}");
                }
            }
        }
        // The open half is drawn on, and fades into the held one.
        let (m, _) = cut(
            &base,
            &stroke(Brush::Draw),
            &[Dab::new(Vec3::ZERO, 0.7)],
            0.06,
        );
        assert!(m.num_faces() > base.num_faces() * 4);
        assert!(m.positions().iter().any(|p| p.z > 0.02));
        let mask = sculpt::mask_of(&m);
        assert!(mask.iter().any(|m| *m > 0.1 && *m < 0.9), "the edge blends");

        // All of it held, there is nothing to do.
        let mut all = base.clone();
        sculpt::edit_mask(&mut all, sculpt::MaskAction::Fill);
        let (m, any) = cut(
            &all,
            &stroke(Brush::Draw),
            &[Dab::new(Vec3::ZERO, 0.7)],
            0.06,
        );
        assert!(!any && m.num_faces() == all.num_faces());
    }

    #[test]
    fn face_sets_and_what_is_hidden_come_through_the_cuts() {
        let mut base = half_held();
        base.attributes_mut().remove(sculpt::MASK);
        // The upper face set hidden.
        let hide: Vec<bool> = sculpt::face_sets_of(&base)
            .iter()
            .map(|s| *s == 7)
            .collect();
        crate::selection::hide_faces(&mut base, hide);
        let (m, any) = cut(
            &base,
            &stroke(Brush::Draw),
            &[Dab::new(Vec3::ZERO, 0.7)],
            0.06,
        );
        assert!(any);
        let sets = sculpt::face_sets_of(&m);
        let hidden = crate::selection::hidden_flags(&m, Domain::Face);
        let gone = crate::selection::hidden_flags(&m, Domain::Point);
        let mut area = [0.0f32; 2];
        for f in 0..m.num_faces() {
            let ring = m.face_verts(f);
            let [a, b, c] = [0, 1, 2].map(|k| m.positions()[ring[k] as usize]);
            let up = (a.y + b.y + c.y) > 0.0;
            assert_eq!(sets[f as usize], if up { 7 } else { 3 });
            assert_eq!(hidden[f as usize], up);
            area[usize::from(up)] += (b - a).cross(c - a).z * 0.5;
        }
        assert!((area[1] - 2.0).abs() < 1e-4, "the hidden half is whole");
        // Out of sight, nothing moved, and it is as coarse as it was away
        // from the line the two halves share.
        let of_sight: Vec<Vec3> = m
            .positions()
            .iter()
            .zip(&gone)
            .filter(|(_, g)| **g)
            .map(|(p, _)| *p)
            .collect();
        assert_eq!(of_sight.len(), 9 * 4);
        assert!(of_sight.iter().all(|p| p.z == 0.0));
        assert!(m.positions().iter().any(|p| p.z > 0.02));
    }

    #[test]
    fn a_picture_and_front_faces_only_shape_a_cut_surface_too() {
        // A picture that is white on its right half alone.
        let alpha = crate::sculpt::Alpha {
            width: 32,
            height: 1,
            values: (0..32).map(|i| if i < 16 { 0.0 } else { 1.0 }).collect(),
        };
        let base = primitives::grid(2.0, 8, 8);
        let s = Stroke {
            alpha: Some(Arc::new(alpha)),
            view: -Vec3::Z,
            ..stroke(Brush::Draw)
        };
        let (m, _) = cut(&base, &s, &[Dab::new(Vec3::ZERO, 0.6)], 0.05);
        let raised = |side: f32| {
            let on = m.positions().iter().filter(|p| p.x * side > 0.1);
            on.map(|p| p.z).fold(0.0f32, f32::max)
        };
        let (l, r) = (raised(-1.0), raised(1.0));
        assert!(l < 1e-3 && r > 0.02, "{l} and {r}");

        // Looked at from below, the sheet has its back to the brush.
        let s = Stroke {
            view: Vec3::Z,
            front_only: true,
            ..stroke(Brush::Draw)
        };
        let (m, _) = cut(&base, &s, &[Dab::new(Vec3::ZERO, 0.6)], 0.05);
        assert!(m.positions().iter().all(|p| p.z == 0.0));
    }

    #[test]
    #[ignore]
    fn cost() {
        let base = primitives::uv_sphere(1.0, 128, 64);
        let s = stroke(Brush::Draw);
        let mut cache = DynCache::new(&base, &s, 0.03);
        let mut dabs = Vec::new();
        let (mut run, mut out) = (0.0, 0.0);
        for i in 0..40 {
            let a = i as f32 * 0.03;
            dabs.push(Dab::new(Vec3::new(a.cos(), a.sin(), 0.0), 0.15));
            let start = cache.applied.len();
            let t = std::time::Instant::now();
            for d in &dabs[start..] {
                for (centre, turn) in s.copies_at(d.centre, None) {
                    cache.dab(Dab { centre, ..*d }, None, &s, turn, 0.03);
                }
            }
            cache.applied = dabs.clone();
            run += t.elapsed().as_secs_f64();
            let t = std::time::Instant::now();
            let _ = cache.to_mesh();
            out += t.elapsed().as_secs_f64();
        }
        eprintln!(
            "per frame: dabs {:.2} ms, to_mesh {:.2} ms",
            run * 25.0,
            out * 25.0
        );
    }

    #[test]
    fn the_surface_stays_a_surface() {
        // A closed ball, cut and collapsed under a long stroke: every edge
        // between two triangles still.
        let base = primitives::ico_sphere(1.0, 2);
        let mut m = base.clone();
        let s = stroke(Brush::Draw);
        let dabs: Vec<Dab> = (0..12)
            .map(|i| {
                let a = i as f32 * 0.2;
                Dab::new(Vec3::new(a.cos(), a.sin(), 0.0), 0.4)
            })
            .collect();
        let mut cache = DynCache::new(&base, &s, 0.08);
        cache.run(&mut m, &dabs, &s, 0.08);
        let mut count = std::collections::HashMap::new();
        for f in 0..m.num_faces() {
            let ring = m.face_verts(f);
            for k in 0..3 {
                let (a, b) = (ring[k], ring[(k + 1) % 3]);
                *count.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(count.values().all(|c| *c == 2), "closed and manifold");
    }

    #[test]
    fn a_continued_stroke_matches_one_run_whole() {
        let base = primitives::uv_sphere(1.0, 16, 8);
        let s = stroke(Brush::Inflate);
        let dabs: Vec<Dab> = (0..6)
            .map(|i| Dab::new(Vec3::new(0.0, (i as f32 * 0.3).sin(), 1.0), 0.4))
            .collect();
        let mut whole = base.clone();
        DynCache::new(&base, &s, 0.1).run(&mut whole, &dabs, &s, 0.1);
        let mut cache = DynCache::new(&base, &s, 0.1);
        let mut last = base.clone();
        for n in [1, 3, 6] {
            let mut m = base.clone();
            assert!(cache.fits(&m, &s, 0.1, &dabs[..n]));
            cache.run(&mut m, &dabs[..n], &s, 0.1);
            last = m;
        }
        assert_eq!(last.positions(), whole.positions());
        assert!(
            !cache.fits(&base, &s, 0.2, &dabs),
            "another detail size is another stroke"
        );
    }
}
