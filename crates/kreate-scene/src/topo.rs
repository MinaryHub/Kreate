//! Persistent topological naming (`FaceRef`, `EdgeRef`) for parametric CAD.
//!
//! Instead of binding fillets, chamfers, shells, or face-sketches to brittle
//! integer face/edge indices that shift whenever an upstream feature changes
//! topology, callers record a [`FaceRef`] or [`EdgeRef`] capturing the
//! entity's birth feature order and geometric invariants (normal/tangent,
//! surface/curve kind, centroid/midpoint, and area/length). On rebuild,
//! [`FaceRef::resolve`] and [`Edges::find`] match against either OCCT
//! B-rep signatures or tessellated `MeshData` signatures.

use kreate_math::DVec3;
use kreate_mesh::MeshData;
pub use kreate_occt::Sides;
use kreate_occt::{EdgeSignature, FaceSignature};

/// Persistent reference to a B-rep or mesh face across parametric rebuilds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceRef {
    /// Timeline order of the feature that birthed this face (0 if unknown).
    pub feature_order: u64,
    /// Outward unit normal in body space.
    pub normal: [f64; 3],
    /// Centroid in body space.
    pub center: [f64; 3],
    /// Reference surface area in square metres.
    pub area: f64,
    /// Surface classification (`0` = plane, `1` = cylinder, `2` = cone, `3` = sphere, `4` = torus, `255` = mesh).
    pub surface_kind: u8,
}

/// Persistent reference to a B-rep or mesh edge across parametric rebuilds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeRef {
    /// Timeline order of the feature that birthed this edge (0 if unknown).
    pub feature_order: u64,
    pub start: [f64; 3],
    pub mid: [f64; 3],
    pub end: [f64; 3],
    pub length: f64,
    /// Curve classification (`0` = line, `1` = circle/arc, `2` = ellipse, ..., `255` = mesh).
    pub curve_kind: u8,
    /// How it stood in the body; `None` in what Kreate up to 0.29 wrote.
    pub stood: Option<Stood>,
}

/// How an edge stood in its body when a reference to it was taken: what tells
/// the edge round the top of a part from the one round its bottom, and the top
/// of one step from the next, when the part's height changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stood {
    /// The faces beside it, at its middle.
    pub sides: Sides,
    /// Where its middle was in the box round the body, from 0 to 1 along each
    /// axis.
    pub place: [f64; 3],
}

impl FaceRef {
    pub fn from_signature(feature_order: u64, sig: FaceSignature) -> Self {
        Self {
            feature_order,
            normal: sig.normal,
            center: sig.center,
            area: sig.area,
            surface_kind: sig.surface_kind,
        }
    }

    /// Resolves this persistent reference against a freshly rebuilt set of
    /// face signatures, returning the best matching face.
    ///
    /// Prioritizes matching surface kind and outward normal alignment so a face
    /// shifted along its own normal (e.g. changing an extrude depth) resolves
    /// reliably even when other faces are added or reordered.
    pub fn resolve(&self, candidates: &[FaceSignature]) -> Option<FaceSignature> {
        if candidates.is_empty() {
            return None;
        }
        let want_n = DVec3::from_array(self.normal).normalize_or_zero();
        let want_c = DVec3::from_array(self.center);
        let scale = self.area.abs().sqrt().max(1e-3);

        let mut best: Option<(f64, FaceSignature)> = None;
        for &cand in candidates {
            let n = DVec3::from_array(cand.normal).normalize_or_zero();
            let c = DVec3::from_array(cand.center);
            let normal_err = (1.0 - want_n.dot(n)).clamp(0.0, 2.0);
            // Penalize perpendicular drift far more than drift along the face
            // normal (changing extrude depth translates a top face along `want_n`).
            let dc = c - want_c;
            let axial = dc.dot(want_n).abs();
            let lateral = (dc - want_n * dc.dot(want_n)).length();
            let dist_err = (lateral * 3.0 + axial * 0.35) / scale;
            let area_ratio = if self.area > 1e-12 && cand.area > 1e-12 {
                (self.area / cand.area).ln().abs()
            } else {
                0.0
            };
            let kind_penalty = if self.surface_kind == 255
                || cand.surface_kind == 255
                || self.surface_kind == cand.surface_kind
            {
                0.0
            } else {
                5.0
            };
            let score = kind_penalty + normal_err * 8.0 + dist_err + area_ratio * 0.5;
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, cand));
            }
        }
        best.map(|(_, sig)| sig)
    }
}

impl EdgeRef {
    /// How unlike the edge this was taken from another one is, in the body as
    /// it is now: nought for the same. `None` for one whose faces stand quite
    /// another way, as those on the far side of the body do.
    fn unlike(&self, other: &EdgeSignature, body: &Extent) -> Option<f64> {
        /// Turned this far, it is another edge: one of its faces the opposite
        /// way is 1.
        const ANOTHER: f64 = 0.9;
        /// What that counts, against a way as long as the body.
        const TURNED: f64 = 2.0;
        /// What another kind of curve counts, and quite another length.
        const MEASURE: f64 = 0.25;
        let Stood { sides, place } = self.stood?;
        // Along each axis it stayed where it was, or went with the body as
        // that grew.
        let was = DVec3::from_array(self.mid);
        let grown = body.at(place);
        let moved = |at: [f64; 3]| {
            let at = DVec3::from_array(at);
            let off = (at - was).abs().min((at - grown).abs());
            off.length() / body.size()
        };
        // Where it comes nearest to this one, or at its middle: a hole that
        // went aside further than it is wide is nearest on its other side.
        let places = [(other.near, other.near_sides), (other.mid, other.mid_sides)];
        let off = places
            .into_iter()
            .filter(|(_, there)| there.inside == sides.inside)
            .map(|(at, there)| (turned(&sides, &there), moved(at)))
            .filter(|(turned, _)| *turned < ANOTHER)
            .map(|(turned, moved)| turned * TURNED + moved)
            .min_by(f64::total_cmp)?;
        let kinds = (self.curve_kind, other.curve_kind);
        let another_kind = kinds.0 != kinds.1 && kinds.0 != MESH && kinds.1 != MESH;
        // A round edge is many short ones in a mesh, so their lengths say
        // nothing of it; a straight one is the same in both.
        let measured = match kinds {
            (MESH, kind) | (kind, MESH) => kind == MESH || kind == LINE,
            _ => true,
        };
        let (short, long) = (self.length.min(other.length), self.length.max(other.length));
        let another_length = match measured && long > 0.0 {
            true => 1.0 - short / long,
            false => 0.0,
        };
        Some(off + MEASURE * (f64::from(u8::from(another_kind)) + another_length))
    }

    /// Resolves an edge reference that does not say how it stood against
    /// rebuilt edge signatures, as Kreate up to 0.29 did all of them.
    pub fn resolve(&self, candidates: &[EdgeSignature]) -> Option<EdgeSignature> {
        if candidates.is_empty() {
            return None;
        }
        let want_a = DVec3::from_array(self.start);
        let want_m = DVec3::from_array(self.mid);
        let want_b = DVec3::from_array(self.end);
        let want_dir = (want_b - want_a).normalize_or_zero();
        let scale = self.length.max(1e-3);

        let mut best: Option<(f64, EdgeSignature)> = None;
        for &cand in candidates {
            let a = DVec3::from_array(cand.start);
            let m = DVec3::from_array(cand.mid);
            let b = DVec3::from_array(cand.end);
            let dir = (b - a).normalize_or_zero();
            let dir_err = if want_dir != DVec3::ZERO && dir != DVec3::ZERO {
                1.0 - want_dir.dot(dir).abs()
            } else {
                0.0
            };
            let mid_err = m.distance(want_m) / scale;
            let len_err = if self.length > 1e-12 && cand.length > 1e-12 {
                (self.length / cand.length).ln().abs()
            } else {
                0.0
            };
            let kind_penalty = if self.curve_kind == 255
                || cand.curve_kind == 255
                || self.curve_kind == cand.curve_kind
            {
                0.0
            } else {
                4.0
            };
            let score = kind_penalty + dir_err * 6.0 + mid_err * 2.0 + len_err * 0.75;
            if best.is_none_or(|(s, _)| score < s) {
                best = Some((score, cand));
            }
        }
        best.map(|(_, sig)| sig)
    }
}

/// Extracts face signatures directly from a tessellated `MeshData` when the
/// OCCT B-rep kernel is not active.
pub fn face_signatures_from_mesh(mesh: &MeshData) -> Vec<FaceSignature> {
    let pos = mesh.positions();
    let mut out = Vec::with_capacity(mesh.num_faces() as usize);
    for f in 0..mesh.num_faces() {
        let verts = mesh.face_verts(f);
        if verts.len() < 3 {
            continue;
        }
        let mut center = DVec3::ZERO;
        for &v in verts {
            center += pos[v as usize].as_dvec3();
        }
        center /= verts.len() as f64;
        let p0 = pos[verts[0] as usize].as_dvec3();
        let mut area_vec = DVec3::ZERO;
        for i in 1..verts.len() - 1 {
            let a = pos[verts[i] as usize].as_dvec3() - p0;
            let b = pos[verts[i + 1] as usize].as_dvec3() - p0;
            area_vec += a.cross(b);
        }
        let area = 0.5 * area_vec.length();
        let normal = area_vec.normalize_or_zero();
        out.push(FaceSignature {
            index: f,
            center: center.to_array(),
            normal: normal.to_array(),
            area,
            surface_kind: 255,
        });
    }
    out
}

/// `curve_kind` of a straight edge.
const LINE: u8 = 0;
/// `curve_kind` of an edge of a mesh, which may be a piece of a round one.
const MESH: u8 = 255;

/// The edge of a mesh between two of its points, which nothing is known of
/// the faces of.
fn segment(index: usize, a: DVec3, b: DVec3) -> EdgeSignature {
    let mid = ((a + b) * 0.5).to_array();
    EdgeSignature {
        index: index as u32,
        start: a.to_array(),
        mid,
        end: b.to_array(),
        length: a.distance(b),
        curve_kind: MESH,
        mid_sides: Sides::default(),
        near: mid,
        near_sides: Sides::default(),
    }
}

/// Every edge of a tessellated `MeshData`, those inside a flat or a round face
/// too.
pub fn edge_signatures_from_mesh(mesh: &MeshData) -> Vec<EdgeSignature> {
    let at = |v: u32| mesh.positions()[v as usize].as_dvec3();
    let edges = mesh.edges().iter().enumerate();
    edges.map(|(i, &[a, b])| segment(i, at(a), at(b))).collect()
}

/// The edges of a mesh that its faces make a corner at, and how they stand.
fn corners(mesh: &MeshData) -> Vec<EdgeSignature> {
    let at = |v: u32| mesh.positions()[v as usize].as_dvec3();
    let sharp = kreate_mesh::modifiers::bevel::sharp_edges(mesh);
    let place: std::collections::HashMap<[u32; 2], usize> =
        sharp.iter().enumerate().map(|(i, e)| (*e, i)).collect();
    // The ways out that the faces of each face, and the way from it into the
    // first of them.
    let mut beside: Vec<(Vec<DVec3>, DVec3)> = vec![Default::default(); sharp.len()];
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        let sides = ring.iter().zip(ring.iter().cycle().skip(1));
        let mut out: Option<DVec3> = None;
        for (&a, &b) in sides {
            let Some(&i) = place.get(&[a.min(b), a.max(b)]) else {
                continue;
            };
            let out = *out.get_or_insert_with(|| {
                let first = at(ring[0]);
                let turns = ring[1..].windows(2);
                let square = turns.map(|p| (at(p[0]) - first).cross(at(p[1]) - first));
                square.sum::<DVec3>().normalize_or_zero()
            });
            let (faces, into) = &mut beside[i];
            if faces.is_empty() {
                *into = out.cross((at(b) - at(a)).normalize_or_zero());
            }
            faces.push(out);
        }
    }
    let told = sharp.iter().zip(beside).enumerate();
    told.map(|(i, (&[a, b], (faces, into)))| {
        let out = [faces[0], *faces.get(1).unwrap_or(&faces[0])];
        let sides = Sides {
            out: out.map(|v| v.to_array()),
            inside: into.dot(out[1]) > 1e-6,
        };
        EdgeSignature {
            mid_sides: sides,
            near_sides: sides,
            ..segment(i, at(a), at(b))
        }
    })
    .collect()
}

/// How far the faces beside an edge are turned from those beside another: 0
/// for not at all, 1 for a quarter turn of both or half a turn of one, 2 for
/// the opposite ways.
fn turned(a: &Sides, b: &Sides) -> f64 {
    let off = |i: usize, k: usize| 1.0 - DVec3::from(a.out[i]).dot(b.out[k].into());
    // Which of them is the first says nothing.
    let straight = off(0, 0) + off(1, 1);
    let crossed = off(0, 1) + off(1, 0);
    straight.min(crossed) * 0.5
}

/// The way an edge runs between two faces that make a corner; `None` where
/// one goes on smoothly in the other.
fn way_along(sides: &Sides) -> Option<DVec3> {
    /// What the faces turn by at least: one degree.
    const LEAST: f64 = 0.017;
    let along = DVec3::from(sides.out[0]).cross(sides.out[1].into());
    (along.length() > LEAST).then(|| along.normalize())
}

/// The box round a body.
struct Extent {
    min: DVec3,
    max: DVec3,
}

impl Extent {
    /// From one corner to the other.
    fn size(&self) -> f64 {
        (self.max - self.min).length().max(1e-9)
    }

    /// Where a point is in it, from 0 to 1 along each axis: halfway along one
    /// that it has no length in.
    fn place(&self, at: DVec3) -> [f64; 3] {
        let part = (at - self.min) / (self.max - self.min);
        part.to_array().map(|v| if v.is_finite() { v } else { 0.5 })
    }

    /// The point at such a place.
    fn at(&self, place: [f64; 3]) -> DVec3 {
        self.min + (self.max - self.min) * DVec3::from_array(place)
    }
}

/// The edges of a body as it is: what the references of a fillet are taken
/// from, and where they are found when the body has been built again.
pub struct Edges<'a> {
    of: Of<'a>,
    body: Extent,
}

enum Of<'a> {
    Solid(&'a kreate_occt::Shape),
    /// With its [`corners`].
    Mesh(&'a MeshData, Vec<EdgeSignature>),
}

impl<'a> Edges<'a> {
    pub fn of_solid(solid: &'a kreate_occt::Shape) -> Self {
        let (min, max) = solid.bbox().unwrap_or_default();
        Self {
            of: Of::Solid(solid),
            body: Extent {
                min: min.into(),
                max: max.into(),
            },
        }
    }

    pub fn of_mesh(mesh: &'a MeshData) -> Self {
        let bounds = mesh.bounds();
        Self {
            of: Of::Mesh(mesh, corners(mesh)),
            body: Extent {
                min: bounds.min.as_dvec3(),
                max: bounds.max.as_dvec3(),
            },
        }
    }

    /// The edges that come within `within` of a point, as they are met from
    /// there.
    fn near(&self, at: DVec3, within: f64) -> Vec<EdgeSignature> {
        match &self.of {
            Of::Solid(solid) => solid.edges_near(at.to_array(), within),
            Of::Mesh(_, corners) => {
                let met = corners.iter().map(|e| {
                    let (a, b) = (DVec3::from(e.start), DVec3::from(e.end));
                    let way = (at - a).dot(b - a) / (b - a).length_squared();
                    let near = match way.is_finite() {
                        true => a.lerp(b, way.clamp(0.0, 1.0)),
                        false => a,
                    };
                    EdgeSignature {
                        near: near.to_array(),
                        ..*e
                    }
                });
                met.filter(|e| at.distance(e.near.into()) <= within)
                    .collect()
            }
        }
    }

    /// A reference to the edge at a point, or to the one nearest to it. An
    /// edge that its faces go on smoothly over is none.
    pub fn take(&self, feature_order: u64, at: [f64; 3]) -> Option<EdgeRef> {
        let at = DVec3::from_array(at);
        let size = self.body.size();
        let nearest = |within: f64| {
            let mut found = self.near(at, within);
            found.retain(|e| {
                way_along(&e.near_sides)
                    .or(way_along(&e.mid_sides))
                    .is_some()
            });
            let far = |e: &EdgeSignature| at.distance(e.near.into());
            let least = found.iter().map(far).min_by(f64::total_cmp)?;
            // Several are as near from a corner of the body: the one whose
            // middle is nearest too.
            let as_near = found.iter().filter(|e| far(e) <= least + size * 1e-6);
            let middle = |e: &EdgeSignature| at.distance(e.mid.into());
            as_near
                .min_by(|a, b| middle(a).total_cmp(&middle(b)))
                .copied()
        };
        // Beside it first: a large part has thousands.
        let edge = nearest(size * 1e-2).or_else(|| nearest(f64::INFINITY))?;
        Some(EdgeRef {
            feature_order,
            start: edge.start,
            mid: edge.mid,
            end: edge.end,
            length: edge.length,
            curve_kind: edge.curve_kind,
            stood: Some(Stood {
                sides: edge.mid_sides,
                place: self.body.place(edge.mid.into()),
            }),
        })
    }

    /// The middle of the edge that a reference was taken from, where it is
    /// now. `None` when the body has no such edge any more.
    pub fn find(&self, r: &EdgeRef) -> Option<[f64; 3]> {
        /// As unlike as an edge may be that needs no other looked at.
        const THERE: f64 = 1e-3;
        if r.stood.is_none() {
            return self.find_by_measure(r);
        }
        let likest = |within: f64| {
            let all = self.near(r.mid.into(), within).into_iter();
            all.filter_map(|e| Some((r.unlike(&e, &self.body)?, e.mid)))
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        // Nothing before the fillet has changed, most often, and it is there.
        let there = likest(self.body.size() * THERE).filter(|(unlike, _)| *unlike < THERE);
        let found = there.or_else(|| likest(f64::INFINITY));
        found.map(|(_, mid)| mid)
    }

    /// [`Self::find`] for a reference of Kreate up to 0.29. It was taken from
    /// the body's triangles, so of a round edge it has one short straight
    /// piece, which resembles any other edge more than the round one.
    fn find_by_measure(&self, r: &EdgeRef) -> Option<[f64; 3]> {
        /// How far the middle of such a piece may be from the edge.
        const OFF: f64 = 1.5e-5;
        if let Of::Mesh(mesh, _) = &self.of {
            let found = r.resolve(&edge_signatures_from_mesh(mesh));
            return found.map(|e| e.mid);
        }
        let mid = DVec3::from_array(r.mid);
        let way = (DVec3::from(r.end) - DVec3::from(r.start)).normalize_or_zero();
        let along = |e: &EdgeSignature| {
            way_along(&e.near_sides).is_some_and(|along| along.dot(way).abs() > 0.9)
        };
        let on = self.near(mid, OFF + self.body.size() * 1e-6);
        let far = |e: &EdgeSignature| mid.distance(e.near.into());
        let on = on
            .into_iter()
            .filter(along)
            .min_by(|a, b| far(a).total_cmp(&far(b)));
        on.or_else(|| r.resolve(&self.near(mid, f64::INFINITY)))
            .map(|e| e.mid)
    }
}

/// The face of a body that is at a point, or nearest to it: of the solid the
/// kernel makes of it, or of its mesh.
pub fn face_of(body: &Body<'_>, at: DVec3) -> Option<FaceSignature> {
    match body {
        Body::Solid(solid) => {
            let place = solid.face_at(at.to_array())?;
            solid.face_signatures().get(place as usize).copied()
        }
        Body::Mesh(mesh) => {
            let pos = mesh.positions();
            let far = |f: u32| {
                let ring = mesh.face_verts(f);
                let first = pos[ring[0] as usize].as_dvec3();
                ring[1..]
                    .windows(2)
                    .map(|p| {
                        let [a, b] = [p[0], p[1]].map(|v| pos[v as usize].as_dvec3());
                        nearest_on([first, a, b], at).distance(at)
                    })
                    .fold(f64::INFINITY, f64::min)
            };
            let faces = (0..mesh.num_faces()).filter(|f| mesh.face_verts(*f).len() >= 3);
            let place = faces.min_by(|a, b| far(*a).total_cmp(&far(*b)))?;
            let found = face_signatures_from_mesh(mesh);
            found.into_iter().find(|s| s.index == place)
        }
    }
}

/// A body as one of the two kernels has it.
pub enum Body<'a> {
    Solid(&'a kreate_occt::Shape),
    Mesh(&'a MeshData),
}

/// The point of a triangle nearest to `p`.
pub(crate) fn nearest_on([a, b, c]: [DVec3; 3], p: DVec3) -> DVec3 {
    let n = (b - a).cross(c - a);
    let size = n.length_squared();
    if size > 0.0 {
        let over = p - n * ((p - a).dot(n) / size);
        let inside = |u: DVec3, v: DVec3| (v - u).cross(over - u).dot(n) >= -1e-12 * size;
        if inside(a, b) && inside(b, c) && inside(c, a) {
            return over;
        }
    }
    let on = |u: DVec3, v: DVec3| {
        let way = (p - u).dot(v - u) / (v - u).length_squared();
        u.lerp(
            v,
            if way.is_finite() {
                way.clamp(0.0, 1.0)
            } else {
                0.0
            },
        )
    };
    [on(a, b), on(b, c), on(c, a)]
        .into_iter()
        .min_by(|u, v| u.distance(p).total_cmp(&v.distance(p)))
        .unwrap_or(a)
}

/// Faces of a mesh, and all that go on from them in the same plane: a flat
/// face with a hole in it is several.
pub fn level_with(mesh: &MeshData, faces: &[u32]) -> Vec<u32> {
    let told = face_signatures_from_mesh(mesh);
    let told: std::collections::HashMap<u32, FaceSignature> =
        told.into_iter().map(|s| (s.index, s)).collect();
    let mut beside: std::collections::HashMap<[u32; 2], Vec<u32>> = Default::default();
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            beside.entry([a.min(b), a.max(b)]).or_default().push(f);
        }
    }
    let size = {
        let b = mesh.bounds();
        f64::from((b.max - b.min).length())
    };
    let mut out: Vec<u32> = Vec::new();
    for &start in faces {
        let Some(from) = told.get(&start) else {
            continue;
        };
        let (at, way) = (DVec3::from(from.center), DVec3::from(from.normal));
        let mut next = vec![start];
        while let Some(f) = next.pop() {
            if out.contains(&f) {
                continue;
            }
            out.push(f);
            let ring = mesh.face_verts(f);
            for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                next.extend(beside[&[a.min(b), a.max(b)]].iter().filter(|g| {
                    told.get(g).is_some_and(|s| {
                        way.dot(s.normal.into()) > 1.0 - 1e-6
                            && (DVec3::from(s.center) - at).dot(way).abs() < size * 1e-6
                    })
                }));
            }
        }
    }
    out
}

/// Resolves persistent [`FaceRef`]s to the places of the faces among `sigs`:
/// a mesh's, or a solid's as `kreate_occt` lists them.
pub fn resolve_face_indices(refs: &[FaceRef], sigs: &[FaceSignature]) -> Vec<u32> {
    if refs.is_empty() || sigs.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(refs.len());
    for r in refs {
        if let Some(s) = r.resolve(sigs) {
            if !out.contains(&s.index) {
                out.push(s.index);
            }
        }
    }
    out
}

/// Where a face has gone.
#[derive(Clone, Copy, Debug)]
pub struct Under {
    /// Which of the mesh's faces it is.
    pub face: u32,
    /// What of its plane is under the point asked for.
    pub at: DVec3,
    pub normal: DVec3,
    pub area: f64,
    /// How far beside the face that point of its plane lies: nought on it.
    pub beside: f64,
}

/// The face of `mesh` that is under `at`, along the way it was `facing`: the
/// one that `at` lies on, or where that face has gone.
///
/// `any_part` is for a mesh that nothing says the making of. There the plane
/// is held to as long as any of the mesh lies in it: what is under `at` itself
/// may have been covered or cut away.
pub fn face_under(mesh: &MeshData, at: DVec3, facing: DVec3, any_part: bool) -> Option<Under> {
    /// Turned further from it than this, it is another face: 60°.
    const ANOTHER: f64 = 0.5;
    /// What a way along the face counts, against one off it: a face goes up
    /// and down with what it is made by, and seldom to the side.
    const ALONG: f64 = 3.0;
    const OFF: f64 = 0.35;
    const TURNED: f64 = 2.0;
    let size = extent(mesh);
    let point = |v: u32| mesh.positions()[v as usize].as_dvec3();
    let mut best: Option<(f64, Under)> = None;
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        if ring.len() < 3 {
            continue;
        }
        let first = point(ring[0]);
        let pairs = ring[1..].windows(2);
        let square = pairs.map(|p| (point(p[0]) - first).cross(point(p[1]) - first));
        let square: DVec3 = square.sum();
        let normal = square.normalize_or_zero();
        let straight = normal.dot(facing);
        if straight < ANOTHER {
            continue;
        }
        // Where the way through `at` meets its plane.
        let off = (first - at).dot(normal) / straight;
        let found = Under {
            face: f,
            at: at + facing * off,
            normal,
            area: square.length() * 0.5,
            beside: 0.0,
        };
        if any_part && still(size, at, facing, &found) {
            return Some(found);
        }
        let least = off.abs() * OFF + (1.0 - straight) * size * TURNED;
        if best.is_some_and(|(b, _)| b <= least) {
            continue;
        }
        let along = beside(found.at, normal, ring.iter().map(|v| point(*v)));
        let score = least + along * ALONG;
        if best.is_none_or(|(b, _)| score < b) {
            let beside = along;
            best = Some((score, Under { beside, ..found }));
        }
    }
    best.map(|(_, found)| found)
}

/// From one corner of the box round a mesh to the other.
fn extent(mesh: &MeshData) -> f64 {
    let bounds = mesh.bounds();
    match bounds.is_empty() {
        true => 0.0,
        false => (bounds.max - bounds.min).as_dvec3().length(),
    }
}

/// Whether a face found is where it was, to what single precision holds of a
/// thing of this `size`.
fn still(size: f64, at: DVec3, facing: DVec3, found: &Under) -> bool {
    at.distance(found.at) <= size * 1e-6 && facing.dot(found.normal) > 1.0 - 1e-9
}

/// How far a point of a polygon's plane lies beside the polygon: nought in it.
fn beside(p: DVec3, normal: DVec3, ring: impl Iterator<Item = DVec3> + Clone) -> f64 {
    // Seen along the axis that it faces most.
    let (u, v) = match normal.abs().max_position() {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    let sides = ring.clone().zip(ring.cycle().skip(1));
    let mut inside = false;
    let mut nearest = f64::INFINITY;
    for (a, b) in sides {
        if (a[v] > p[v]) != (b[v] > p[v]) {
            let crossed = a[u] + (p[v] - a[v]) / (b[v] - a[v]) * (b[u] - a[u]);
            inside ^= p[u] < crossed;
        }
        let side = b - a;
        let way = (p - a).dot(side) / side.length_squared().max(f64::MIN_POSITIVE);
        nearest = nearest.min(p.distance(a + side * way.clamp(0.0, 1.0)));
    }
    match inside {
        true => 0.0,
        false => nearest,
    }
}

/// A drawing on a face, in the space of what it hangs from: the point of the
/// face's plane under its origin, the way the plane faces, and how far off the
/// plane it stands itself.
fn on_its_face(doc: &crate::Document, id: crate::ObjectId) -> Option<(DVec3, DVec3, f64)> {
    let o = doc.object(id)?;
    let face = o.host_face?;
    let to_host = doc.world_transform(o.parent?).inverse();
    let origin = to_host.transform_point3(doc.world_transform(id).translation);
    let facing = DVec3::from_array(face.normal).normalize_or_zero();
    if facing == DVec3::ZERO || !origin.is_finite() {
        return None;
    }
    let off = (origin - DVec3::from_array(face.center)).dot(facing);
    Some((origin - facing * off, facing, off))
}

/// What [`seat`] goes by: a drawing it has put in its place, asked for again
/// with the same mesh, is there still.
pub fn seat_of(doc: &crate::Document, id: crate::ObjectId) -> Option<[f64; 6]> {
    let (at, facing, _) = on_its_face(doc, id)?;
    Some([at.x, at.y, at.z, facing.x, facing.y, facing.z])
}

/// Puts a drawing that was made on a face of its parent, [`crate::Object`]'s
/// `host_face`, back on that face, where `mesh` has it now. Whether it moved.
///
/// It goes off the face's old plane or with its turn, and never along it: what
/// was drawn stays over the same spot of the part. See [`face_under`] for
/// `any_part`.
pub fn seat(
    doc: &mut crate::Document,
    id: crate::ObjectId,
    mesh: &MeshData,
    any_part: bool,
) -> bool {
    let Some((at, facing, off)) = on_its_face(doc, id) else {
        return false;
    };
    let size = extent(mesh);
    let found = face_under(mesh, at, facing, any_part);
    let Some(found) = found.filter(|f| !still(size, at, facing, f)) else {
        return false;
    };
    let host = doc.object(id).and_then(|o| o.parent);
    let host = host.map(|h| doc.world_transform(h)).unwrap_or_default();
    // A way in the host's space, as a plane's normal is one in the world.
    let upright = host.matrix3.inverse().transpose();
    let old = (upright * facing).normalize_or_zero();
    let new = (upright * found.normal).normalize_or_zero();
    let turned = old.dot(new) < 1.0 - 1e-9;
    let (_, mut rotation, _) = doc.world_transform(id).to_scale_rotation_translation();
    if turned {
        rotation = kreate_math::DQuat::from_rotation_arc(old, new) * rotation;
    }
    let place = host.transform_point3(found.at + found.normal * off);
    let above = doc.above(id);
    let (_, frame, _) = above.to_scale_rotation_translation();
    let Some(drawing) = doc.object_mut(id) else {
        return false;
    };
    drawing.transform.translation = above.inverse().transform_point3(place);
    if turned {
        drawing.transform.rotation = (frame.inverse() * rotation).normalize();
        drawing.keep_angles();
    }
    if let Some(face) = &mut drawing.host_face {
        face.center = found.at.to_array();
        face.normal = if turned { found.normal } else { facing }.to_array();
        face.area = found.area;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_ref_tracks_top_face_after_extrude_height_and_topology_change() {
        let box_before = kreate_mesh::primitives::cube(2.0);
        let sigs_before = face_signatures_from_mesh(&box_before);
        let top = sigs_before
            .iter()
            .copied()
            .find(|s| s.normal[2] > 0.9)
            .expect("top face");
        let face_ref = FaceRef::from_signature(1, top);

        // Simulate rebuilding the part with doubled Z height and shifted face ordering.
        let mut taller = kreate_mesh::primitives::cube(2.0);
        for p in taller.positions_mut() {
            if p.z > 0.0 {
                p.z += 3.0;
            }
        }
        let mut sigs_after = face_signatures_from_mesh(&taller);
        sigs_after.reverse();
        let resolved = face_ref.resolve(&sigs_after).expect("resolved");
        assert!(resolved.normal[2] > 0.99);
        assert!((resolved.center[2] - 4.0).abs() < 1e-5);
    }

    #[test]
    fn edge_ref_tracks_target_edge_when_edge_order_reverses() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let sigs = edge_signatures_from_mesh(&cube);
        let picked = sigs[3];
        let eref = as_before(&picked);
        let mut shuffled = sigs.clone();
        shuffled.reverse();
        let resolved = eref.resolve(&shuffled).expect("resolved");
        assert_eq!(resolved.index, picked.index);
    }

    /// A reference to an edge as Kreate up to 0.29 took it.
    fn as_before(edge: &EdgeSignature) -> EdgeRef {
        EdgeRef {
            feature_order: 1,
            start: edge.start,
            mid: edge.mid,
            end: edge.end,
            length: edge.length,
            curve_kind: edge.curve_kind,
            stood: None,
        }
    }

    /// A bar along Y, 2 long from the origin, of this outline seen from the
    /// front, anticlockwise with X to the right and Z up.
    fn bar(outline: &[[f32; 2]]) -> MeshData {
        let n = outline.len() as u32;
        let points = [0.0, 2.0]
            .iter()
            .flat_map(|y| {
                outline
                    .iter()
                    .map(|[x, z]| kreate_math::Vec3::new(*x, *y, *z))
            })
            .collect();
        let mut faces = vec![(0..n).collect(), (n..2 * n).rev().collect()];
        for i in 0..n {
            let k = (i + 1) % n;
            faces.push(vec![k, i, i + n, k + n]);
        }
        MeshData::from_faces(points, &faces)
    }

    /// A low step on the right and a high one on the left.
    fn steps(low: f32, high: f32, wide: f32) -> MeshData {
        bar(&[
            [0.0, 0.0],
            [wide, 0.0],
            [wide, low],
            [2.0, low],
            [2.0, high],
            [0.0, high],
        ])
    }

    fn found(mesh: &MeshData, r: &EdgeRef) -> Option<[f64; 3]> {
        let at = Edges::of_mesh(mesh).find(r)?;
        Some(at.map(|v| (v * 1e4).round() / 1e4))
    }

    /// Of a long edge and a short one that meet, the one that the point is
    /// on: not the one whose middle is nearer to it.
    #[test]
    fn a_point_near_the_end_of_an_edge_takes_that_edge() {
        let block = steps(1.0, 3.0, 40.0);
        let edges = Edges::of_mesh(&block);
        let took = |x: f64, y: f64, z: f64| edges.take(7, [x, y, z]).unwrap();
        let long = took(39.5, 0.0, 1.0);
        assert_eq!((long.mid, long.feature_order), ([21.0, 0.0, 1.0], 7));
        assert_eq!(took(40.0, 0.0, 0.8).mid, [40.0, 0.0, 0.5]);
        // Well off all of them it is the nearest still.
        assert_eq!(took(20.0, -3.0, 1.5).mid, [21.0, 0.0, 1.0]);
        // From a corner, the one with the nearest middle.
        assert_eq!(took(40.0, 0.0, 1.0).mid, [40.0, 0.0, 0.5]);
        // Where nothing changed, each is found where it is.
        for at in [[39.5, 0.0, 1.0], [40.0, 0.0, 0.8], [2.0, 1.9, 1.0]] {
            let r = edges.take(0, at).unwrap();
            assert_eq!(edges.find(&r), Some(r.mid));
        }
    }

    /// An edge is the same one when the part it is of grows: the top of a step
    /// is not its foot, nor the top of the other.
    #[test]
    fn an_edge_is_found_again_in_a_part_that_grew() {
        let was = steps(1.0, 3.0, 4.0);
        let edges = Edges::of_mesh(&was);
        let took = |x: f64, z: f64| edges.take(0, [x, 1.0, z]).unwrap();
        let (low, high, corner) = (took(4.0, 1.0), took(2.0, 3.0), took(2.0, 1.0));
        assert!(corner.stood.unwrap().sides.inside);
        assert!(!low.stood.unwrap().sides.inside);
        for (a, b, wide) in [
            (1.0, 3.0, 4.0),
            (1.0, 9.0, 4.0),
            (2.5, 3.0, 4.0),
            (0.2, 1.4, 4.0),
            (4.0, 9.0, 4.0),
            (1.0, 3.0, 12.0),
            (3.0, 9.0, 12.0),
        ] {
            let now = steps(a, b, wide);
            let (a, b, wide) = (f64::from(a), f64::from(b), f64::from(wide));
            let round = |v: f64| (v * 1e4).round() / 1e4;
            let said = format!("{a} {b} {wide}");
            assert_eq!(found(&now, &low), Some([wide, 1.0, round(a)]), "{said}");
            assert_eq!(found(&now, &high), Some([2.0, 1.0, round(b)]), "{said}");
            assert_eq!(found(&now, &corner), Some([2.0, 1.0, round(a)]), "{said}");
        }
        // What is under it stays there when its top goes up.
        let foot = edges.take(0, [1.0, 0.0, 0.0]).unwrap();
        assert_eq!(found(&steps(1.0, 9.0, 4.0), &foot), Some([2.0, 0.0, 0.0]));
        // Without the high step there is no inside corner left.
        let plain = bar(&[[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [0.0, 1.0]]);
        assert_eq!(found(&plain, &corner), None);
        assert_eq!(found(&MeshData::empty(), &low), None);
    }

    /// The references of older documents go to the edges they went to.
    #[test]
    fn a_reference_that_does_not_say_how_it_stood_goes_by_its_measures() {
        let was = steps(1.0, 3.0, 4.0);
        for edge in corners(&was) {
            assert_eq!(found(&was, &as_before(&edge)), Some(edge.mid));
        }
        let top = Edges::of_mesh(&was).take(0, [2.0, 1.0, 3.0]).unwrap();
        let top = EdgeRef { stood: None, ..top };
        assert_eq!(found(&steps(1.0, 3.5, 4.0), &top), Some([2.0, 1.0, 3.5]));
    }

    #[test]
    fn face_attached_sketch_follows_extrude_height_change() {
        let mut doc = crate::Document::new();
        // Host block extruded 10 mm high: z in [0, 0.01].
        let mut mesh_10 = kreate_mesh::primitives::cube(1.0);
        for p in mesh_10.positions_mut() {
            p.x *= 0.04;
            p.y *= 0.02;
            p.z = (p.z + 0.5) * 0.01;
        }
        let host = doc.add_mesh_object("Plate", mesh_10);

        // Sketch attached to the top face (+Z at z = 0.01).
        let mut sketch = crate::Object::new("TopSketch", crate::ObjectData::Empty);
        sketch.transform.translation = DVec3::new(0.0, 0.0, 0.01);
        sketch.host_face = Some(FaceRef {
            feature_order: 1,
            normal: [0.0, 0.0, 1.0],
            center: [0.0, 0.0, 0.01],
            area: 0.04 * 0.02,
            surface_kind: 0,
        });
        let sketch_id = doc.add_object(sketch);
        doc.set_parent(sketch_id, Some(host)).unwrap();

        // Extrude height changes from 10 mm to 25 mm.
        let mut mesh_25 = kreate_mesh::primitives::cube(1.0);
        for p in mesh_25.positions_mut() {
            p.x *= 0.04;
            p.y *= 0.02;
            p.z = (p.z + 0.5) * 0.025;
        }
        assert!(seat(&mut doc, sketch_id, &mesh_25, false));
        assert!(!seat(&mut doc, sketch_id, &mesh_25, false), "there");
        let z = doc.world_transform(sketch_id).translation.z;
        assert!(
            (z - 0.025).abs() < 1e-5,
            "top-face sketch did not follow extrude height to 0.025: got {z}"
        );
    }

    /// A block 4 wide, 2 deep and `high`, its top going up by `rise` from one
    /// end of X to the other.
    fn block(high: f32, rise: f32) -> MeshData {
        let mut mesh = kreate_mesh::primitives::cube(1.0);
        for p in mesh.positions_mut() {
            let up = if p.z > 0.0 {
                high + rise * (p.x + 0.5)
            } else {
                0.0
            };
            *p = kreate_math::Vec3::new(p.x * 4.0, p.y * 2.0, up);
        }
        mesh
    }

    #[test]
    fn a_point_beside_a_polygon_is_told_how_far() {
        let ring = [
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [1.0, 1.0],
            [1.0, 3.0],
            [0.0, 3.0],
        ];
        let ring = ring.map(|[x, y]| DVec3::new(x, y, 5.0));
        for (x, y, far) in [
            (0.5, 2.0, 0.0),
            (1.5, 0.5, 0.0),
            (1.5, 2.0, 0.5),
            (3.0, 0.5, 1.0),
            (-3.0, -4.0, 5.0),
        ] {
            let p = DVec3::new(x, y, 5.0);
            let told = beside(p, DVec3::Z, ring.iter().copied());
            assert!((told - far).abs() < 1e-12, "{p}: {told}");
        }
    }

    /// Over the same spot of the part, on a host that is moved, turned and
    /// sized, and as far off the face as it stood.
    #[test]
    fn a_drawing_goes_with_its_face_up_and_round() {
        let mut doc = crate::Document::new();
        let host = doc.add_mesh_object("Block", block(1.0, 0.0));
        let place = &mut doc.object_mut(host).unwrap().transform;
        place.translation = DVec3::new(3.0, -2.0, 7.0);
        place.rotation = kreate_math::DQuat::from_rotation_z(0.6);
        place.scale = DVec3::splat(2.0);
        let turned = place.rotation;
        let world = doc.world_transform(host);
        let mut drawing = crate::Object::new("Drawing", crate::ObjectData::Empty);
        // A tenth off the face, at x = 1 of it.
        drawing.transform.translation = world.transform_point3(DVec3::new(1.0, 0.5, 1.1));
        drawing.transform.rotation = turned;
        drawing.host_face = Some(FaceRef {
            feature_order: 0,
            normal: [0.0, 0.0, 1.0],
            center: [-1.0, 0.0, 1.0],
            area: 0.0,
            surface_kind: 0,
        });
        let id = doc.add_object(drawing);
        doc.set_parent(id, Some(host)).unwrap();
        let there = |doc: &crate::Document| {
            let own = doc.world_transform(host).inverse() * doc.world_transform(id);
            let way = own.transform_vector3(DVec3::Z).normalize();
            (own.translation, way)
        };
        assert!(!seat(&mut doc, id, &block(1.0, 0.0), false), "it is there");
        assert!(seat(&mut doc, id, &block(3.0, 0.0), false));
        let (at, way) = there(&doc);
        assert!(at.distance(DVec3::new(1.0, 0.5, 3.1)) < 1e-6, "{at}");
        assert!(way.distance(DVec3::Z) < 1e-9, "{way}");
        // Tilted: three quarters of the way up the slope.
        assert!(seat(&mut doc, id, &block(3.0, 1.0), false));
        let (at, way) = there(&doc);
        let up = DVec3::new(-0.25, 0.0, 1.0).normalize();
        assert!(way.distance(up) < 1e-6, "{way}");
        let on = DVec3::new(1.0, 0.5, 3.75) + up * 0.1;
        assert!(at.distance(on) < 1e-6, "{at} {on}");
        // And back.
        assert!(seat(&mut doc, id, &block(1.0, 0.0), false));
        assert!(!seat(&mut doc, id, &block(1.0, 0.0), false));
        let (_, way) = there(&doc);
        assert!(way.distance(DVec3::Z) < 1e-6, "{way}");
    }

    /// What is under a drawing on a mesh of no making is held to while any of
    /// the plane is left; a body's own steps say which face it was.
    #[test]
    fn a_covered_face_is_still_there() {
        // The middle of a plate at 1, covered up to 2, and what is left of
        // the plate beside it.
        let corner = |x: f32, y: f32, z: f32| kreate_math::Vec3::new(x, y, z);
        let points = vec![
            corner(-0.5, -0.5, 2.0),
            corner(0.5, -0.5, 2.0),
            corner(0.5, 0.5, 2.0),
            corner(-0.5, 0.5, 2.0),
            corner(-2.0, -1.0, 1.0),
            corner(-0.5, -1.0, 1.0),
            corner(-0.5, 1.0, 1.0),
            corner(-2.0, 1.0, 1.0),
        ];
        let mesh = MeshData::from_faces(points, &[vec![0, 1, 2, 3], vec![4, 5, 6, 7]]);
        let at = DVec3::new(0.0, 0.0, 1.0);
        let held = face_under(&mesh, at, DVec3::Z, true).unwrap();
        assert!(held.at.distance(at) < 1e-9, "{held:?}");
        let raised = face_under(&mesh, at, DVec3::Z, false).unwrap();
        assert!((raised.at.z - 2.0).abs() < 1e-6, "{raised:?}");
        assert!(face_under(&mesh, at, DVec3::NEG_Z, true).is_none());
        assert!(face_under(&MeshData::empty(), at, DVec3::Z, false).is_none());
    }
}
