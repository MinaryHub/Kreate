//! The bevel modifier: sharp edges chamfered, without touching the cage.
//!
//! The same chamfer as the edit-mode bevel (`Ctrl+B`), applied to every edge
//! whose faces meet at more than `angle` — Blender's default Angle limit, which
//! is what makes a hard-surface model catch the light at its corners while the
//! mesh the user edits stays simple.

use glam::{DVec2, Vec3};

use crate::arena::{ArenaIndex, EdgeId, FaceId, VertId};
use crate::attribute::names;
use crate::bmesh::BMesh;
use crate::MeshData;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BevelParams {
    /// How wide the chamfer is.
    pub width: f32,
    /// Edges whose faces turn by more than this, in radians, are bevelled.
    pub angle: f32,
    /// Strips across each edge: one is a flat chamfer, more round it.
    pub segments: u32,
}

impl Default for BevelParams {
    fn default() -> Self {
        Self {
            width: 0.1,
            angle: 30f32.to_radians(),
            segments: 1,
        }
    }
}

/// How many strips a fillet takes: enough that the round reads as round,
/// one more for every 15° of turn.
pub const FILLET_SEGMENTS: u32 = 6;

/// Every edge of a solid where its faces turn by more than 30° rounded to
/// `radius` — or, for a chamfer, cut back `radius` along each face. What a
/// machined part's "break all sharp edges" means; exact for edges at right
/// angles, which is what nearly every edge of one is.
pub fn round_edges(input: &MeshData, radius: f32, chamfer: bool) -> MeshData {
    if input.is_empty() || radius.is_nan() || radius <= 0.0 {
        return input.clone();
    }
    let strips = if chamfer { 1 } else { FILLET_SEGMENTS };
    round_picked(input, radius, strips, |bm| {
        turning_edges(bm, 30f32.to_radians())
    })
}

/// `input` with the edges `pick` finds rounded into `strips`.
///
/// What a boolean leaves inside a flat face — a point where two of its cuts
/// crossed, near an edge — is nothing of the part's, and stops a round short
/// all the same. When a round is stopped, it is done again without them.
fn round_picked(
    input: &MeshData,
    radius: f32,
    strips: u32,
    pick: impl Fn(&BMesh) -> Vec<EdgeId>,
) -> MeshData {
    let mut bm = BMesh::from_mesh_data(input);
    let edges = pick(&bm);
    if edges.is_empty() {
        return input.clone();
    }
    let Ok(first) = crate::edit::bevel_edges_segments(&mut bm, &edges, radius, strips) else {
        // A bevel that cannot be built leaves the part as it was.
        return input.clone();
    };
    if first.clamped {
        let mut plain = BMesh::from_mesh_data(input);
        if merge_flat_points(&mut plain) > 0 {
            let edges = pick(&plain);
            let again = crate::edit::bevel_edges_segments(&mut plain, &edges, radius, strips);
            if again.is_ok_and(|again| again.width > first.width) {
                return plain.to_mesh_data();
            }
        }
    }
    bm.to_mesh_data()
}

/// Takes away the vertices that lie inside one plane, of one material, each
/// onto a neighbour. Returns how many went.
///
/// Onto a neighbour rather than by merging the faces round it: beside a hole
/// those go round the hole, and no one face can.
fn merge_flat_points(bm: &mut BMesh) -> usize {
    let material = |bm: &BMesh, f: FaceId| {
        let layer = bm.attributes().get_i32(names::MATERIAL_INDEX);
        layer.and_then(|m| m.get(f.index() as usize).copied())
    };
    let mut gone = 0;
    for v in bm.vert_ids().collect::<Vec<_>>() {
        let faces = bm.vert_faces(v);
        let normals: Vec<Vec3> = faces
            .iter()
            .map(|f| bm.face_normal(*f).normalize_or_zero())
            .collect();
        let normal = normals.iter().sum::<Vec3>().normalize_or_zero();
        let flat = normal != Vec3::ZERO
            && normals
                .iter()
                .all(|n| *n == Vec3::ZERO || n.dot(normal) > 0.9999)
            && faces
                .iter()
                .all(|f| material(bm, *f) == material(bm, faces[0]))
            && bm.vert_edges(v).iter().all(|e| bm.edge_face_count(*e) == 2);
        if !flat {
            continue;
        }
        let at = bm.position(v).unwrap_or(Vec3::ZERO);
        let mut near: Vec<(f32, VertId)> = bm
            .vert_edges(v)
            .into_iter()
            .filter_map(|e| bm.edge_other_vert(e, v))
            .filter_map(|w| Some((bm.position(w)?.distance_squared(at), w)))
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        if near
            .into_iter()
            .any(|(_, w)| merge_flat_point(bm, v, w, &faces, normal))
        {
            gone += 1;
        }
    }
    gone
}

/// Moves `v`, inside the plane of `faces`, onto its neighbour `w` — unless a
/// face would be turned over or cross itself, when nothing is done.
fn merge_flat_point(bm: &mut BMesh, v: VertId, w: VertId, faces: &[FaceId], normal: Vec3) -> bool {
    // Seen along the normal, counter-clockwise.
    let right = normal.any_orthonormal_vector().as_dvec3();
    let up = normal.as_dvec3().cross(right);
    let mut rings: Vec<Vec<VertId>> = Vec::with_capacity(faces.len());
    for f in faces {
        let was = bm.face_verts(*f);
        let mut ring = was.clone();
        if was.contains(&w) {
            ring.retain(|x| *x != v);
        } else {
            ring.iter_mut().filter(|x| **x == v).for_each(|x| *x = w);
        }
        let n = was.len();
        let beside = (0..n).any(|i| {
            let pair = [was[i], was[(i + 1) % n]];
            pair == [v, w] || pair == [w, v]
        });
        // `w` met twice: the face goes round something between the two.
        if was.contains(&w) && !beside {
            return false;
        }
        if ring.len() >= 3 {
            let at: Vec<DVec2> = ring
                .iter()
                .map(|x| bm.position(*x).unwrap_or(Vec3::ZERO).as_dvec3())
                .map(|p| DVec2::new(p.dot(right), p.dot(up)))
                .collect();
            let i = ring.iter().position(|x| *x == w).unwrap_or(0);
            if !sound_at(&at, i) {
                return false;
            }
        }
        rings.push(ring);
    }
    let values: Vec<_> = faces
        .iter()
        .map(|f| (bm.face_values(*f), bm.face_corner_values(*f)))
        .collect();
    // What `w` has in this plane, for the faces that did not reach it.
    let there = values
        .iter()
        .flat_map(|(_, corners)| corners)
        .find(|(x, _)| *x == w)
        .cloned();
    let edges = bm.vert_edges(v);
    for f in faces {
        bm.remove_face(*f);
    }
    for (ring, (face, corners)) in rings.iter().zip(&values) {
        if ring.len() < 3 {
            continue;
        }
        let Ok(made) = bm.add_face(ring) else {
            continue;
        };
        bm.set_face_values(made, face);
        bm.set_face_corner_values(made, there.as_slice());
        bm.set_face_corner_values(made, corners);
    }
    for e in edges {
        bm.remove_edge(e);
    }
    bm.remove_vert(v);
    true
}

/// Whether a face's outline is still one after its corner `i` moved: the
/// right way round, and neither edge at `i` on or across another.
fn sound_at(ring: &[DVec2], i: usize) -> bool {
    let n = ring.len();
    let side = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(c - a);
    let (mut area, mut around) = (0.0, 0.0);
    for k in 0..n {
        let (a, b) = (ring[k], ring[(k + 1) % n]);
        area += (a - ring[0]).perp_dot(b - ring[0]);
        around += a.distance(b);
    }
    if area <= 1e-6 * around * around {
        return false;
    }
    for e in [(i + n - 1) % n, i] {
        let (a, b) = (ring[e], ring[(e + 1) % n]);
        for k in 0..n {
            let (c, d) = (ring[k], ring[(k + 1) % n]);
            let meets = if k == e {
                false
            } else if (k + 1) % n == e {
                // Folded back along itself.
                side(c, d, b) == 0.0 && (c - d).dot(b - d) > 0.0
            } else if (e + 1) % n == k {
                side(a, b, d) == 0.0 && (a - b).dot(d - b) > 0.0
            } else {
                side(a, b, c) * side(a, b, d) <= 0.0 && side(c, d, a) * side(c, d, b) <= 0.0
            };
            if meets {
                return false;
            }
        }
    }
    true
}

/// The edges of `bm` whose two faces turn by more than `angle`.
fn turning_edges(bm: &BMesh, angle: f32) -> Vec<EdgeId> {
    let cos_limit = angle.clamp(0.0, std::f32::consts::PI).cos();
    bm.edge_ids()
        .filter(|e| {
            let faces = bm.edge_faces(*e);
            let [a, b] = faces[..] else { return false };
            let (na, nb) = (
                bm.face_normal(a).normalize_or_zero(),
                bm.face_normal(b).normalize_or_zero(),
            );
            na.dot(nb) < cos_limit
        })
        .collect()
}

/// The edges of `mesh` where its faces turn by more than 30°, as its
/// vertices' pairs: what a CAD part calls its edges, the facets of a round
/// left out. An edge on one face only is one too.
pub fn sharp_edges(mesh: &MeshData) -> Vec<[u32; 2]> {
    let p = mesh.positions();
    let mut normals: std::collections::HashMap<(u32, u32), Vec<Vec3>> = Default::default();
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        let mut n = Vec3::ZERO;
        for i in 0..ring.len() {
            n += p[ring[i] as usize].cross(p[ring[(i + 1) % ring.len()] as usize]);
        }
        let n = n.normalize_or_zero();
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            normals.entry((a.min(b), a.max(b))).or_default().push(n);
        }
    }
    let cos_limit = 30f32.to_radians().cos();
    let mut out: Vec<[u32; 2]> = normals
        .into_iter()
        .filter(|(_, ns)| match ns.as_slice() {
            [a, b] => a.dot(*b) < cos_limit,
            _ => true,
        })
        .map(|((a, b), _)| [a, b])
        .collect();
    out.sort_unstable();
    out
}

/// The sharp edges that run on from `start` — through each vertex to the
/// one that carries on its way, turning by less than 30° — both ways: a
/// round edge's facets, a slot's straight and round edges, taken as one, as
/// a click on any of them takes the whole in Fusion. Indices into `edges`.
pub fn tangent_chain(mesh: &MeshData, edges: &[[u32; 2]], start: usize) -> Vec<usize> {
    let p = mesh.positions();
    let mut at: std::collections::HashMap<u32, Vec<usize>> = Default::default();
    for (i, [a, b]) in edges.iter().enumerate() {
        at.entry(*a).or_default().push(i);
        at.entry(*b).or_default().push(i);
    }
    let cos_limit = 30f32.to_radians().cos();
    let mut chain = vec![start];
    let mut seen: std::collections::HashSet<usize> = [start].into_iter().collect();
    for end in [edges[start][1], edges[start][0]] {
        // Walk on from this end, the way the edge leaves it.
        let (mut edge, mut v) = (start, end);
        loop {
            let [a, b] = edges[edge];
            let from = if b == v { a } else { b };
            let along = (p[v as usize] - p[from as usize]).normalize_or_zero();
            let next = at.get(&v).and_then(|list| {
                list.iter()
                    .copied()
                    .filter(|e| *e != edge && !seen.contains(e))
                    .map(|e| {
                        let [c, d] = edges[e];
                        let to = if c == v { d } else { c };
                        (
                            e,
                            to,
                            (p[to as usize] - p[v as usize])
                                .normalize_or_zero()
                                .dot(along),
                        )
                    })
                    .filter(|(_, _, cos)| *cos > cos_limit)
                    .max_by(|x, y| x.2.total_cmp(&y.2))
            });
            let Some((e, to, _)) = next else { break };
            seen.insert(e);
            chain.push(e);
            edge = e;
            v = to;
        }
    }
    chain
}

/// The sharp edge of `mesh` nearest `point`, within `within`: an index into
/// `edges`.
pub fn nearest_edge(
    mesh: &MeshData,
    edges: &[[u32; 2]],
    point: Vec3,
    within: f32,
) -> Option<usize> {
    let p = mesh.positions();
    edges
        .iter()
        .enumerate()
        .map(|(i, [a, b])| {
            let (a, b) = (p[*a as usize], p[*b as usize]);
            let ab = b - a;
            let t = ((point - a).dot(ab) / ab.length_squared().max(1e-30)).clamp(0.0, 1.0);
            (i, (a + ab * t).distance(point))
        })
        .filter(|(_, d)| *d <= within)
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .map(|(i, _)| i)
}

/// The edges a fillet on `points` takes: each point's nearest sharp edge
/// and the chain it runs on in, as segments. Nothing for a point on none.
pub fn chosen_edges(mesh: &MeshData, points: &[Vec3]) -> Vec<[Vec3; 2]> {
    chosen_among(mesh, &sharp_edges(mesh), points)
}

/// [`chosen_edges`] of a mesh whose [`sharp_edges`] are known already, for
/// who asks with every move of the pointer.
pub fn chosen_among(mesh: &MeshData, edges: &[[u32; 2]], points: &[Vec3]) -> Vec<[Vec3; 2]> {
    if points.is_empty() {
        return Vec::new();
    }
    let p = mesh.positions();
    let size = mesh.bounds().size().length().max(1e-9);
    let mut taken: std::collections::BTreeSet<usize> = Default::default();
    for point in points {
        if let Some(start) = nearest_edge(mesh, edges, *point, size * 1e-3) {
            taken.extend(tangent_chain(mesh, edges, start));
        }
    }
    taken
        .into_iter()
        .map(|i| [p[edges[i][0] as usize], p[edges[i][1] as usize]])
        .collect()
}

/// `input` with only the edges at `points` rounded to `radius` — or cut
/// back, for a chamfer — each with the chain of edges it runs on in. The
/// chosen-edges fillet of a CAD program; with no points, [`round_edges`].
pub fn round_chosen(input: &MeshData, radius: f32, chamfer: bool, points: &[Vec3]) -> MeshData {
    if points.is_empty() {
        return round_edges(input, radius, chamfer);
    }
    if input.is_empty() || radius.is_nan() || radius <= 0.0 {
        return input.clone();
    }
    let segments = chosen_edges(input, points);
    if segments.is_empty() {
        return input.clone();
    }
    let size = input.bounds().size().length().max(1e-9);
    let same = |a: Vec3, b: Vec3| a.distance(b) <= size * 1e-6;
    let strips = if chamfer { 1 } else { FILLET_SEGMENTS };
    round_picked(input, radius, strips, |bm| {
        bm.edge_ids()
            .filter(|e| {
                let Some([a, b]) = bm.edge_verts(*e) else {
                    return false;
                };
                let (Some(pa), Some(pb)) = (bm.position(a), bm.position(b)) else {
                    return false;
                };
                segments
                    .iter()
                    .any(|[x, y]| (same(pa, *x) && same(pb, *y)) || (same(pa, *y) && same(pb, *x)))
            })
            .collect()
    })
}

/// Chamfers `input`'s sharp edges.
pub fn bevel(input: &MeshData, params: &BevelParams) -> MeshData {
    if input.is_empty() || params.width.is_nan() || params.width <= 0.0 {
        return input.clone();
    }
    let mut bm = BMesh::from_mesh_data(input);
    let edges = turning_edges(&bm, params.angle);
    if edges.is_empty() {
        return input.clone();
    }
    match crate::edit::bevel_edges_segments(&mut bm, &edges, params.width, params.segments) {
        Ok(_) => bm.to_mesh_data(),
        // A bevel that cannot be built draws the cage rather than nothing.
        Err(_) => input.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    #[test]
    fn a_cube_gets_its_twelve_edges_chamfered_and_a_plane_nothing() {
        let cube = primitives::cube(2.0);
        let out = bevel(&cube, &BevelParams::default());
        assert!(out.num_faces() > cube.num_faces(), "{}", out.num_faces());
        // Still inside the cube's bounds: a chamfer cuts, it does not grow.
        assert!(out.bounds().max.x <= 1.0 + 1e-5);
        let plane = primitives::plane(2.0);
        assert_eq!(bevel(&plane, &BevelParams::default()).num_faces(), 1);
    }

    /// A cube's twelve edges are its sharp ones; a click on one top edge
    /// takes that edge alone (the next turns 90°); a cylinder's rim is
    /// taken whole from a click on one facet of it.
    #[test]
    fn a_click_takes_an_edge_and_the_edges_it_runs_on_in() {
        let cube = primitives::cube(2.0);
        assert_eq!(sharp_edges(&cube).len(), 12);
        let top = chosen_edges(&cube, &[glam::Vec3::new(0.0, 1.0, 1.0)]);
        assert_eq!(top.len(), 1, "{top:?}");
        let rounded = round_chosen(&cube, 0.2, false, &[glam::Vec3::new(0.0, 1.0, 1.0)]);
        assert!(rounded.num_faces() > cube.num_faces());
        assert!(crate::measure::is_closed(&rounded));
        // Only that edge: the opposite top edge's corner is still there.
        assert!(rounded
            .positions()
            .iter()
            .any(|p| p.distance(glam::Vec3::new(1.0, -1.0, 1.0)) < 1e-5));
        assert!(!rounded
            .positions()
            .iter()
            .any(|p| p.distance(glam::Vec3::new(0.0, 1.0, 1.0)) < 1e-3
                && (p.y - 1.0).abs() < 1e-5
                && (p.z - 1.0).abs() < 1e-5));

        let cylinder = primitives::cylinder(1.0, 2.0, 32);
        let rim = chosen_edges(&cylinder, &[glam::Vec3::new(1.0, 0.0, 1.0)]);
        assert_eq!(rim.len(), 32, "the whole top rim");
        // No points: every sharp edge, as before.
        assert_eq!(
            round_chosen(&cube, 0.2, true, &[]).num_faces(),
            round_edges(&cube, 0.2, true).num_faces()
        );
    }

    /// A drilled plate's faces are in pieces round the hole, their seams run
    /// from its rim to the outline: the rim and the outline are rounded by the
    /// whole radius all the same, not by what is left of a seam's way past the
    /// next of the rim's short facets.
    #[test]
    fn a_drilled_plate_is_rounded_by_the_whole_radius() {
        use crate::measure::{is_closed, mass_properties};
        use crate::modifiers::boolean::{boolean, BooleanOp};
        let mut plate = primitives::cube(1.0);
        for p in plate.positions_mut() {
            *p = *p * glam::Vec3::new(0.04, 0.02, 0.01) + glam::Vec3::new(0.02, 0.01, 0.005);
        }
        let cut = |body: &MeshData, x: f32, r: f32, from: f32| {
            let mut drill = primitives::cylinder(r, 0.02, 48);
            for p in drill.positions_mut() {
                *p += glam::Vec3::new(x, 0.01, from + 0.01);
            }
            boolean(body, &drill, BooleanOp::Difference)
        };
        let volume = |m: &MeshData| mass_properties(m, |p| p).volume * 1e9;
        // A hole through, and a pocket four deep.
        let drilled = cut(&cut(&plate, 0.02, 0.005, -0.005), 0.03, 0.003, 0.006);
        assert!(is_closed(&drilled));
        // What a round or a chamfer of `r` takes off a millimetre of edge, and
        // the edges' lengths, the ring round the pocket's floor added to.
        let tau = std::f64::consts::TAU;
        for r in [0.0005f64, 0.001] {
            for (chamfer, off) in [(false, 1.0 - tau / 8.0), (true, 0.5)] {
                let out = round_edges(&drilled, r as f32, chamfer);
                assert!(out.validate().is_empty());
                assert!(is_closed(&out), "r {r}, chamfer {chamfer}");
                let gone = volume(&drilled) - volume(&out);
                let length = 280.0 + tau * (5.0 + 5.0 + 3.0) - tau * 3.0;
                let want = off * (r * 1e3).powi(2) * length;
                assert!(
                    (gone - want).abs() < want * 0.08,
                    "r {r}, chamfer {chamfer}: {gone} mm3 off, not about {want}"
                );
                // Nothing pushed out of the plate.
                let (was, is) = (drilled.bounds(), out.bounds());
                assert!((was.min - is.min).length() < 1e-7);
                assert!((was.max - is.max).length() < 1e-7);
            }
        }
    }
}
