//! The knife: cutting new edges along a path drawn over the surface.
//!
//! Blender's `K`. The user clicks points on the mesh; each pair of points is a
//! segment, and the segment cuts every face it passes over *as seen from the
//! view* — the cut runs through the plane that holds the segment and the view
//! direction, which is what makes a straight stroke on screen a straight cut
//! on the model however the surface curves under it.
//!
//! # A walk, not a slice
//!
//! The plane alone would also cut the back of the model, which the user never
//! drew over. So each segment is followed across the surface instead: from the
//! face the first point is on, over the edge the plane leaves it by, into the
//! next face, until the face the second point is on. Only the faces walked
//! through are cut.
//!
//! # What is made
//!
//! Every edge crossed gets a vertex where the plane meets it, and every face
//! walked through is split in two along the cut. A click inside a face (rather
//! than on an edge) is a bend in the cut: the path runs through it, and the
//! face is split along the bent line. A path that *ends* inside a face — its
//! first or last point not on an edge — leaves that last piece uncut: a face
//! cannot be split by a line that stops in its middle.

use std::collections::{HashMap, HashSet};

use kreate_math::{Vec2, Vec3};

use crate::arena::{EdgeId, FaceId, VertId};
use crate::attribute::ElementValues;
use crate::bmesh::{BMesh, BmError, SelectMode};

/// What a knife cut made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Knife {
    /// The vertices the cut runs through, new and old.
    pub verts: Vec<VertId>,
    /// The faces the cut split, as they are now.
    pub faces: Vec<FaceId>,
}

/// Where a path point is on the mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Loc {
    Vert(VertId),
    Edge(EdgeId),
    Face(FaceId),
}

#[derive(Clone, Copy, Debug)]
struct Pos {
    loc: Loc,
    at: Vec3,
}

/// Cuts along `path`, points on the surface in the mesh's own space, seen
/// along `view`.
pub fn knife(mesh: &mut BMesh, path: &[Vec3], view: Vec3) -> Result<Knife, BmError> {
    let mut out = Knife::default();
    if path.len() < 2 || view.length_squared() == 0.0 {
        return Ok(out);
    }
    let size = extent(mesh).max(1e-6);
    let near = size * 1e-4;

    // --- read: where each point is, and what each segment crosses ------------
    let located: Vec<Pos> = path.iter().filter_map(|p| locate(mesh, *p, near)).collect();
    // One entry per step across a face: the face and the two ends, in order.
    let mut steps: Vec<(FaceId, Pos, Pos)> = Vec::new();
    for pair in located.windows(2) {
        walk(mesh, pair[0], pair[1], view, near, &mut steps);
    }
    if steps.is_empty() {
        return Ok(out);
    }

    // What a bend inside a face takes from it, read before the faces are
    // rebuilt around their new edge vertices.
    let mut bends: Vec<(Vec3, ElementValues)> = Vec::new();
    for (_, a, b) in &steps {
        for p in [a, b] {
            if let Loc::Face(f) = p.loc {
                if !bends.iter().any(|(q, _)| q.distance(p.at) < near) {
                    bends.push((p.at, super::vert_values_inside(mesh, f, p.at)));
                }
            }
        }
    }

    // --- write: vertices on the crossed edges ---------------------------------
    // Grouped per edge, so an edge crossed twice is split once into three.
    let mut on_edges: Vec<(EdgeId, Vec<Vec3>)> = Vec::new();
    for (_, a, b) in &steps {
        for p in [a, b] {
            if let Loc::Edge(e) = p.loc {
                match on_edges.iter_mut().find(|(x, _)| *x == e) {
                    Some((_, list)) if list.iter().any(|q| q.distance(p.at) < near) => {}
                    Some((_, list)) => list.push(p.at),
                    None => on_edges.push((e, vec![p.at])),
                }
            }
        }
    }
    let mut made: Vec<(Vec3, VertId)> = Vec::new();
    for (e, points) in on_edges {
        for (at, v) in split_edge(mesh, e, &points)? {
            made.push((at, v));
        }
    }
    // Points inside faces get their vertex now; they are joined in below.
    let mut interior: Vec<(Vec3, VertId)> = Vec::new();
    let vert_of = |p: &Pos, mesh: &mut BMesh, interior: &mut Vec<(Vec3, VertId)>| -> VertId {
        match p.loc {
            Loc::Vert(v) => v,
            Loc::Edge(_) => made
                .iter()
                .min_by(|a, b| a.0.distance(p.at).total_cmp(&b.0.distance(p.at)))
                .map(|(_, v)| *v)
                .expect("every edge point was made a vertex"),
            Loc::Face(_) => match interior.iter().find(|(q, _)| q.distance(p.at) < near) {
                Some((_, v)) => *v,
                None => {
                    let v = mesh.add_vert(p.at);
                    if let Some((_, values)) = bends.iter().find(|(q, _)| q.distance(p.at) < near) {
                        mesh.set_vert_values(v, values);
                    }
                    interior.push((p.at, v));
                    v
                }
            },
        }
    };

    // --- write: split each face along its piece of the path ------------------
    // Consecutive steps in the same face are one piece: entry, bends, exit.
    let mut pieces: Vec<Vec<(VertId, bool)>> = Vec::new();
    let mut last_face: Option<FaceId> = None;
    for (face, a, b) in &steps {
        let va = vert_of(a, mesh, &mut interior);
        let vb = vert_of(b, mesh, &mut interior);
        let inner = |p: &Pos| matches!(p.loc, Loc::Face(_));
        match pieces.last_mut() {
            Some(piece) if last_face == Some(*face) && piece.last().map(|x| x.0) == Some(va) => {
                piece.push((vb, inner(b)));
            }
            _ => pieces.push(vec![(va, inner(a)), (vb, inner(b))]),
        }
        last_face = Some(*face);
    }
    for piece in pieces {
        // From the first point on the face's outline to the last; a piece that
        // does not reach the outline twice cannot split anything.
        let Some(first) = piece.iter().position(|(_, inner)| !inner) else {
            continue;
        };
        let Some(last) = piece.iter().rposition(|(_, inner)| !inner) else {
            continue;
        };
        if last <= first {
            continue;
        }
        let chain: Vec<VertId> = piece[first..=last].iter().map(|(v, _)| *v).collect();
        if let Some([fa, fb]) = split_face(mesh, &chain)? {
            out.faces.push(fa);
            out.faces.push(fb);
        }
        for v in chain {
            if !out.verts.contains(&v) {
                out.verts.push(v);
            }
        }
    }
    // Bends that no face took — the loose end of a path that stopped inside a
    // face — are not left behind as stray vertices.
    for (_, v) in interior {
        if mesh.vert_edge_count(v) == 0 {
            mesh.remove_vert(v);
            out.verts.retain(|x| *x != v);
        }
    }
    out.faces.retain(|f| mesh.face(*f).is_some());

    // The cut is selected, as edges, so the next key acts on it.
    mesh.select_none();
    for w in out.verts.windows(2) {
        if let Some(e) = mesh.edge_between(w[0], w[1]) {
            mesh.set_edge_selected(e, true);
        }
    }
    mesh.flush_selection(SelectMode::Edge);
    Ok(out)
}

/// Result of slicing a mesh with a 3D plane via [`bisect`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BisectResult {
    /// Vertices lying on the cut plane (newly created + existing).
    pub cut_verts: Vec<VertId>,
    /// Edges lying on the cut plane.
    pub cut_edges: Vec<EdgeId>,
    /// Cap faces created when `fill` is true and one half was cleared.
    pub capped_faces: Vec<FaceId>,
}

/// Slices `mesh` along the plane through `plane_origin` with unit normal
/// `plane_normal`. Optionally clears vertices/faces on the negative
/// (`clear_inner`) or positive (`clear_outer`) side and caps resulting open
/// loops on the cut plane (`fill`).
pub fn bisect(
    mesh: &mut BMesh,
    plane_origin: Vec3,
    plane_normal: Vec3,
    clear_inner: bool,
    clear_outer: bool,
    fill: bool,
) -> Result<BisectResult, BmError> {
    let mut out = BisectResult::default();
    let n = plane_normal.normalize_or_zero();
    if n == Vec3::ZERO {
        return Ok(out);
    }
    let eps = (extent(mesh).max(1e-6)) * 1e-4;
    let signed_dist = |p: Vec3| (p - plane_origin).dot(n);

    // 1. Split every edge strictly crossing the plane.
    let edges: Vec<EdgeId> = mesh.edge_ids().collect();
    let mut cut_verts: Vec<VertId> = Vec::new();
    let mut known: HashSet<VertId> = HashSet::new();
    for e in edges {
        let Some([a, b]) = mesh.edge_verts(e) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (mesh.position(a), mesh.position(b)) else {
            continue;
        };
        let da = signed_dist(pa);
        let db = signed_dist(pb);
        if (da > eps && db < -eps) || (da < -eps && db > eps) {
            let t = da / (da - db);
            let hit = pa.lerp(pb, t);
            for (_, v) in split_edge(mesh, e, &[hit])? {
                cut_verts.push(v);
                known.insert(v);
            }
        }
    }
    // Include pre-existing vertices that already lie on the plane.
    for v in mesh.vert_ids() {
        if let Some(p) = mesh.position(v) {
            if signed_dist(p).abs() <= eps && known.insert(v) {
                cut_verts.push(v);
            }
        }
    }

    // 2. Split every face that has vertices on both sides of the plane.
    let faces: Vec<FaceId> = mesh.face_ids().collect();
    for f in faces {
        if mesh.face(f).is_none() {
            continue;
        }
        let ring = mesh.face_verts(f);
        let mut has_pos = false;
        let mut has_neg = false;
        let mut on_plane: Vec<VertId> = Vec::new();
        for &v in &ring {
            let Some(p) = mesh.position(v) else {
                continue;
            };
            let d = signed_dist(p);
            if d > eps {
                has_pos = true;
            } else if d < -eps {
                has_neg = true;
            } else {
                on_plane.push(v);
            }
        }
        if has_pos && has_neg && on_plane.len() >= 2 {
            // Order cut vertices along the plane's intersection line with the face
            // so even non-convex faces split cleanly pairwise.
            let fn_dir = mesh.face_normal(f).normalize_or_zero();
            let line_dir = fn_dir.cross(n).normalize_or_zero();
            if line_dir != Vec3::ZERO {
                on_plane.sort_by(|a, b| {
                    let pa = mesh.position(*a).unwrap_or(Vec3::ZERO).dot(line_dir);
                    let pb = mesh.position(*b).unwrap_or(Vec3::ZERO).dot(line_dir);
                    pa.total_cmp(&pb)
                });
            }
            for pair in on_plane.as_chunks::<2>().0 {
                let _ = split_face(mesh, &[pair[0], pair[1]])?;
            }
        }
    }

    // 3. Optionally clear inner (d < -eps) or outer (d > eps) half.
    if clear_inner || clear_outer {
        let drop_verts: Vec<VertId> = mesh
            .vert_ids()
            .filter(|&v| {
                mesh.position(v).is_some_and(|p| {
                    let d = signed_dist(p);
                    (clear_inner && d < -eps) || (clear_outer && d > eps)
                })
            })
            .collect();
        for v in drop_verts {
            mesh.remove_vert(v);
        }
    }

    // 4. Collect surviving cut vertices and cut edges on the plane.
    cut_verts.retain(|v| mesh.vert(*v).is_some());
    let mut cut_edges: Vec<EdgeId> = Vec::new();
    for e in mesh.edge_ids() {
        if let Some([a, b]) = mesh.edge_verts(e) {
            if let (Some(pa), Some(pb)) = (mesh.position(a), mesh.position(b)) {
                if signed_dist(pa).abs() <= eps && signed_dist(pb).abs() <= eps {
                    cut_edges.push(e);
                }
            }
        }
    }

    // 5. Optionally cap closed boundary loops lying on the cut plane: a face
    // over each outline, or the triangles between an outline and the holes in
    // it — a tube cut across is closed with a ring, not with two discs.
    if fill && (clear_inner ^ clear_outer) {
        let boundary: Vec<EdgeId> = cut_edges
            .iter()
            .copied()
            .filter(|&e| mesh.edge_face_count(e) == 1)
            .collect();
        let mut at: HashMap<VertId, Vec<usize>> = HashMap::new();
        for (i, &e) in boundary.iter().enumerate() {
            for v in mesh.edge_verts(e).into_iter().flatten() {
                at.entry(v).or_default().push(i);
            }
        }
        // Each vertex on the cut by a number of its own, for the filling.
        let mut verts: Vec<VertId> = Vec::new();
        let mut loops: Vec<Vec<u32>> = Vec::new();
        let mut used = vec![false; boundary.len()];
        for start_i in 0..boundary.len() {
            let Some([start, second]) = mesh.edge_verts(boundary[start_i]) else {
                continue;
            };
            if std::mem::replace(&mut used[start_i], true) {
                continue;
            }
            let mut chain = vec![start];
            let mut tail = second;
            let closed = loop {
                if tail == start {
                    break true;
                }
                chain.push(tail);
                let next = at.get(&tail).and_then(|l| l.iter().find(|i| !used[**i]));
                let Some(&i) = next else { break false };
                used[i] = true;
                let Some(other) = mesh.edge_other_vert(boundary[i], tail) else {
                    break false;
                };
                tail = other;
            };
            if closed && chain.len() >= 3 {
                let first = verts.len() as u32;
                loops.push((first..first + chain.len() as u32).collect());
                verts.extend(chain);
            }
        }
        // Seen from the cleared half, which the caps face.
        let up = if clear_outer { n } else { -n };
        let across = up.any_orthonormal_vector();
        let along = up.cross(across);
        let points: Vec<Vec2> = verts
            .iter()
            .map(|v| mesh.position(*v).unwrap_or(Vec3::ZERO) - plane_origin)
            .map(|p| Vec2::new(p.dot(across), p.dot(along)))
            .collect();
        let flat = |i: u32| points[i as usize];
        for region in crate::section::nest_loops(loops, &flat) {
            let rings: Vec<Vec<u32>> = if region.len() == 1 {
                region
            } else {
                let triangles = crate::section::fill_loops(region, &flat);
                triangles.into_iter().map(|t| t.to_vec()).collect()
            };
            // The caps take after the faces they close; one in the middle,
            // which touches none of them, after the caps beside it.
            let mut made: Vec<FaceId> = Vec::with_capacity(rings.len());
            for ring in rings {
                let ring: Vec<VertId> = ring.iter().map(|i| verts[*i as usize]).collect();
                made.extend(mesh.add_face(&ring));
            }
            let beside = made.iter().find_map(|f| {
                let edges = mesh.face_loops(*f).into_iter();
                edges
                    .filter_map(|l| mesh.loop_edge(l))
                    .flat_map(|e| mesh.edge_faces(e))
                    .find(|g| !made.contains(g))
            });
            for f in &made {
                mesh.carry_from_neighbours(*f, &made);
                if let Some(g) = beside {
                    let values = mesh.face_values(g);
                    mesh.set_face_values(*f, &values);
                }
            }
            out.capped_faces.extend(made);
        }
    }

    mesh.select_none();
    for &e in &cut_edges {
        if mesh.edge(e).is_some() {
            mesh.set_edge_selected(e, true);
        }
    }
    mesh.flush_selection(SelectMode::Edge);
    out.cut_verts = cut_verts;
    out.cut_edges = cut_edges;
    Ok(out)
}

/// Cuts straight through both front and back faces of `mesh` along each segment
/// of `path` extruded along `view` (Blender's Knife Cut-Through, `Z`).
pub fn knife_cut_through(mesh: &mut BMesh, path: &[Vec3], view: Vec3) -> Result<Knife, BmError> {
    let mut out = Knife::default();
    let v_dir = view.normalize_or_zero();
    if path.len() < 2 || v_dir == Vec3::ZERO {
        return Ok(out);
    }
    let eps = extent(mesh).max(1e-6) * 1e-4;
    // What is in `out.verts`.
    let mut known: HashSet<VertId> = HashSet::new();

    for pair in path.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let seg = b - a;
        // Project segment perpendicular to the view direction so the slab bounds
        // match the screen-space stroke segment regardless of depth differences.
        let seg_perp = seg - v_dir * seg.dot(v_dir);
        let seg_len = seg_perp.length();
        if seg_len <= eps {
            continue;
        }
        let seg_u = seg_perp / seg_len;
        let plane_n = seg_u.cross(v_dir).normalize_or_zero();
        if plane_n == Vec3::ZERO {
            continue;
        }
        let plane_d = |p: Vec3| (p - a).dot(plane_n);
        let slab_t = |p: Vec3| (p - a).dot(seg_u);

        let edges: Vec<EdgeId> = mesh.edge_ids().collect();
        for e in edges {
            let Some([v0, v1]) = mesh.edge_verts(e) else {
                continue;
            };
            let (Some(p0), Some(p1)) = (mesh.position(v0), mesh.position(v1)) else {
                continue;
            };
            let d0 = plane_d(p0);
            let d1 = plane_d(p1);
            if (d0 > eps && d1 < -eps) || (d0 < -eps && d1 > eps) {
                let t = d0 / (d0 - d1);
                let hit = p0.lerp(p1, t);
                let st = slab_t(hit);
                if st >= -eps && st <= seg_len + eps {
                    for (_, v) in split_edge(mesh, e, &[hit])? {
                        if known.insert(v) {
                            out.verts.push(v);
                        }
                    }
                }
            }
        }
        for v in mesh.vert_ids() {
            if let Some(p) = mesh.position(v) {
                let st = slab_t(p);
                if plane_d(p).abs() <= eps && st >= -eps && st <= seg_len + eps && known.insert(v) {
                    out.verts.push(v);
                }
            }
        }
        let faces: Vec<FaceId> = mesh.face_ids().collect();
        for f in faces {
            if mesh.face(f).is_none() {
                continue;
            }
            let ring = mesh.face_verts(f);
            let mut has_pos = false;
            let mut has_neg = false;
            let mut on_seg: Vec<VertId> = Vec::new();
            for &v in &ring {
                let Some(p) = mesh.position(v) else {
                    continue;
                };
                let d = plane_d(p);
                if d > eps {
                    has_pos = true;
                } else if d < -eps {
                    has_neg = true;
                } else if slab_t(p) >= -eps && slab_t(p) <= seg_len + eps {
                    on_seg.push(v);
                }
            }
            if has_pos && has_neg && on_seg.len() >= 2 {
                on_seg.sort_by(|va, vb| {
                    let ta = mesh.position(*va).map(slab_t).unwrap_or(0.0);
                    let tb = mesh.position(*vb).map(slab_t).unwrap_or(0.0);
                    ta.total_cmp(&tb)
                });
                for chunk in on_seg.as_chunks::<2>().0 {
                    if let Some([fa, fb]) = split_face(mesh, &[chunk[0], chunk[1]])? {
                        out.faces.push(fa);
                        out.faces.push(fb);
                    }
                }
            }
        }
    }

    out.faces.retain(|f| mesh.face(*f).is_some());
    mesh.select_none();
    let cut: Vec<EdgeId> = mesh
        .edge_ids()
        .filter(|e| {
            mesh.edge_verts(*e)
                .is_some_and(|ends| ends.iter().all(|v| known.contains(v)))
        })
        .collect();
    for e in cut {
        mesh.set_edge_selected(e, true);
    }
    mesh.flush_selection(SelectMode::Edge);
    Ok(out)
}

/// The diagonal of the mesh's bounds: the yardstick for "close enough".
fn extent(mesh: &BMesh) -> f32 {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for v in mesh.vert_ids() {
        if let Some(p) = mesh.position(v) {
            lo = lo.min(p);
            hi = hi.max(p);
        }
    }
    (hi - lo).length()
}

/// Which vertex, edge or face `p` is on, trying them in that order.
fn locate(mesh: &BMesh, p: Vec3, near: f32) -> Option<Pos> {
    if let Some(v) = mesh
        .vert_ids()
        .find(|v| mesh.position(*v).is_some_and(|q| q.distance(p) < near))
    {
        return Some(Pos {
            loc: Loc::Vert(v),
            at: mesh.position(v)?,
        });
    }
    let mut best: Option<(f32, EdgeId, Vec3)> = None;
    for e in mesh.edge_ids() {
        let Some([a, b]) = mesh.edge_verts(e) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (mesh.position(a), mesh.position(b)) else {
            continue;
        };
        let q = closest_on_segment(p, pa, pb);
        let d = q.distance(p);
        if d < near && best.is_none_or(|(bd, _, _)| d < bd) {
            best = Some((d, e, q));
        }
    }
    if let Some((_, e, q)) = best {
        return Some(Pos {
            loc: Loc::Edge(e),
            at: q,
        });
    }
    // Inside a face: on one of its fan triangles, within reach of its plane.
    let mut best: Option<(f32, FaceId)> = None;
    for f in mesh.face_ids() {
        let ring: Vec<Vec3> = mesh
            .face_verts(f)
            .iter()
            .filter_map(|v| mesh.position(*v))
            .collect();
        for i in 1..ring.len().saturating_sub(1) {
            if let Some(d) = on_triangle(p, ring[0], ring[i], ring[i + 1], near * 10.0) {
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, f));
                }
            }
        }
    }
    best.map(|(_, f)| Pos {
        loc: Loc::Face(f),
        at: p,
    })
}

fn closest_on_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 == 0.0 {
        return a;
    }
    a + ab * ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
}

/// How far `p` is from the triangle's plane, if it is over the triangle and
/// within `reach` of it.
fn on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3, reach: f32) -> Option<f32> {
    let n = (b - a).cross(c - a);
    let area2 = n.length_squared();
    if area2 == 0.0 {
        return None;
    }
    let dist = (p - a).dot(n) / area2.sqrt();
    if dist.abs() > reach {
        return None;
    }
    let q = p - n * ((p - a).dot(n) / area2);
    let u = (b - q).cross(c - q).dot(n) / area2;
    let v = (c - q).cross(a - q).dot(n) / area2;
    let w = 1.0 - u - v;
    let slack = -1e-4;
    (u >= slack && v >= slack && w >= slack).then_some(dist.abs())
}

/// The faces a position is on.
fn faces_at(mesh: &BMesh, loc: Loc) -> Vec<FaceId> {
    match loc {
        Loc::Vert(v) => mesh.vert_faces(v),
        Loc::Edge(e) => mesh.edge_faces(e),
        Loc::Face(f) => vec![f],
    }
}

/// Follows the segment `a → b` across the surface, appending one step per
/// face walked through.
fn walk(mesh: &BMesh, a: Pos, b: Pos, view: Vec3, near: f32, steps: &mut Vec<(FaceId, Pos, Pos)>) {
    let d = b.at - a.at;
    let len2 = d.length_squared();
    let normal = d.cross(view);
    if len2 == 0.0 || normal.length_squared() == 0.0 {
        return;
    }
    let normal = normal.normalize();
    let target = faces_at(mesh, b.loc);
    let mut here = a;
    let mut s_here = 0.0f32;
    let mut came_from: Option<FaceId> = None;
    // A walk crosses at most every face once; a bound, not an expectation.
    for _ in 0..mesh.num_faces() + 1 {
        let around: Vec<FaceId> = faces_at(mesh, here.loc)
            .into_iter()
            .filter(|f| Some(*f) != came_from)
            .collect();
        if let Some(f) = around.iter().find(|f| target.contains(f)) {
            steps.push((*f, here, b));
            return;
        }
        // The nearest edge ahead, among the faces here, where the plane
        // crosses it.
        let mut best: Option<(f32, FaceId, Pos)> = None;
        for &f in &around {
            for l in mesh.face_loops(f) {
                let Some(e) = mesh.loop_edge(l) else { continue };
                let touches = match here.loc {
                    Loc::Edge(x) => x == e,
                    Loc::Vert(v) => mesh.edge_verts(e).is_some_and(|ends| ends.contains(&v)),
                    Loc::Face(_) => false,
                };
                if touches {
                    continue;
                }
                let Some([p, q]) = mesh.edge_verts(e) else {
                    continue;
                };
                let (Some(pp), Some(pq)) = (mesh.position(p), mesh.position(q)) else {
                    continue;
                };
                let (sp, sq) = (normal.dot(pp - a.at), normal.dot(pq - a.at));
                if (sp > 0.0 && sq > 0.0) || (sp < 0.0 && sq < 0.0) || sp == sq {
                    continue;
                }
                let t = sp / (sp - sq);
                let x = pp.lerp(pq, t);
                let s = d.dot(x - a.at) / len2;
                if s <= s_here + 1e-6 || s > 1.0 + 1e-4 {
                    continue;
                }
                let loc = if x.distance(pp) < near {
                    Pos {
                        loc: Loc::Vert(p),
                        at: pp,
                    }
                } else if x.distance(pq) < near {
                    Pos {
                        loc: Loc::Vert(q),
                        at: pq,
                    }
                } else {
                    Pos {
                        loc: Loc::Edge(e),
                        at: x,
                    }
                };
                if best.as_ref().is_none_or(|(bs, _, _)| s < *bs) {
                    best = Some((s, f, loc));
                }
            }
        }
        let Some((s, f, next)) = best else { return };
        steps.push((f, here, next));
        came_from = Some(f);
        here = next;
        s_here = s;
    }
}

/// Splits edge `e` at `points`, one new vertex each, and puts them into every
/// face along it. Returns each point with its vertex.
fn split_edge(
    mesh: &mut BMesh,
    e: EdgeId,
    points: &[Vec3],
) -> Result<Vec<(Vec3, VertId)>, BmError> {
    let Some([p, q]) = mesh.edge_verts(e) else {
        return Ok(Vec::new());
    };
    let Some(pp) = mesh.position(p) else {
        return Ok(Vec::new());
    };
    let mut sorted: Vec<Vec3> = points.to_vec();
    sorted.sort_by(|a, b| a.distance(pp).total_cmp(&b.distance(pp)));
    let faces = mesh.edge_faces(e);
    // With each ring, what the face and its corners carry: the faces are
    // rebuilt, and a rebuilt face is born with no UVs or material otherwise.
    let rings: Vec<_> = faces
        .iter()
        .map(|f| {
            (
                mesh.face_verts(*f),
                mesh.face_values(*f),
                mesh.face_corner_values(*f),
            )
        })
        .collect();
    for f in &faces {
        mesh.remove_face(*f);
    }
    let edge_values = mesh.edge_values(e);
    let end = mesh.position(q).unwrap_or(pp);
    let length = pp.distance(end).max(f32::MIN_POSITIVE);
    mesh.remove_edge(e);
    let new: Vec<VertId> = sorted
        .iter()
        .map(|at| {
            let t = (at.distance(pp) / length).clamp(0.0, 1.0);
            mesh.add_vert_from(*at, &[(p, 1.0 - t), (q, t)])
        })
        .collect();
    for (ring, values, mut corners) in rings {
        let n = ring.len();
        let mut patched = Vec::with_capacity(n + new.len());
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            patched.push(a);
            if (a == p && b == q) || (a == q && b == p) {
                let at = |v: VertId| {
                    corners
                        .iter()
                        .find(|(w, _)| *w == v)
                        .map(|(_, c)| c.clone())
                };
                if let (Some(ca), Some(cb)) = (at(a), at(b)) {
                    // Each new corner blended to where it lies along the edge,
                    // from this face's own corners — a seam keeps both sides.
                    for x in &new {
                        let t = super::along(mesh, a, b, *x);
                        corners.push((*x, ElementValues::lerp(&ca, &cb, t)));
                    }
                }
                if a == p {
                    patched.extend(new.iter().copied());
                } else {
                    patched.extend(new.iter().rev().copied());
                }
            }
        }
        let f = mesh.add_face(&patched)?;
        mesh.set_face_values(f, &values);
        mesh.set_face_corner_values(f, &corners);
    }
    if faces.is_empty() {
        // A wire edge: a chain of wire edges through the new vertices.
        let mut prev = p;
        for v in new.iter().copied().chain(std::iter::once(q)) {
            mesh.add_edge(prev, v)?;
            prev = v;
        }
    }
    // The pieces are the edge still: a crease or a seam runs on through them.
    let mut chain = vec![p];
    chain.extend(&new);
    chain.push(q);
    mesh.set_chain_values(&chain, &edge_values);
    Ok(sorted.into_iter().zip(new).collect())
}

/// Splits the face that has both ends of `chain` on its outline, along the
/// chain. `None` when no face has, or when the chain is already an edge.
fn split_face(mesh: &mut BMesh, chain: &[VertId]) -> Result<Option<[FaceId; 2]>, BmError> {
    let (first, last) = (chain[0], chain[chain.len() - 1]);
    if first == last {
        return Ok(None);
    }
    let inner = &chain[1..chain.len() - 1];
    let Some(face) = mesh
        .vert_faces(first)
        .into_iter()
        .find(|f| mesh.face_verts(*f).contains(&last))
    else {
        return Ok(None);
    };
    let ring = mesh.face_verts(face);
    let n = ring.len();
    let a = ring
        .iter()
        .position(|v| *v == first)
        .expect("the face has it");
    let b = ring
        .iter()
        .position(|v| *v == last)
        .expect("the face has it");
    if inner.is_empty() && ((a + 1) % n == b || (b + 1) % n == a) {
        return Ok(None);
    }
    // Round the outline from `a` to `b`, back along the chain; and from `b`
    // to `a`, forward along it. Both keep the face's winding.
    let mut one: Vec<VertId> = Vec::new();
    let mut i = a;
    loop {
        one.push(ring[i]);
        if i == b {
            break;
        }
        i = (i + 1) % n;
    }
    one.extend(inner.iter().rev().copied());
    let mut two: Vec<VertId> = Vec::new();
    let mut i = b;
    loop {
        two.push(ring[i]);
        if i == a {
            break;
        }
        i = (i + 1) % n;
    }
    two.extend(inner.iter().copied());
    if one.len() < 3 || two.len() < 3 {
        return Ok(None);
    }
    // Both halves take the face's material and smoothing, and its corners'
    // UVs; a chain vertex inside the face takes them blended to where it is.
    let values = mesh.face_values(face);
    let mut corners = mesh.face_corner_values(face);
    let normal = mesh.face_normal(face).normalize_or_zero();
    let placed: Vec<(Vec3, ElementValues)> = corners
        .iter()
        .filter_map(|(v, c)| Some((mesh.position(*v)?, c.clone())))
        .collect();
    for v in inner {
        if let Some(p) = mesh.position(*v) {
            corners.push((*v, super::values_inside(&placed, normal, p)));
        }
    }
    mesh.remove_face(face);
    let fa = mesh.add_face(&one)?;
    let fb = mesh.add_face(&two)?;
    for f in [fa, fb] {
        mesh.set_face_values(f, &values);
        mesh.set_face_corner_values(f, &corners);
    }
    Ok(Some([fa, fb]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    /// A 2-unit plane in XY, seen from above.
    fn plane() -> BMesh {
        BMesh::from_mesh_data(&primitives::plane(2.0))
    }

    #[test]
    fn the_cut_faces_keep_the_uvs_material_and_shading() {
        // Across a grid's middle row, with a bend inside one face: the edges
        // it splits, the faces it halves and the vertex inside a face.
        let mut m = BMesh::from_mesh_data(&primitives::grid(3.0, 3, 3));
        crate::edit::carried::paint(&mut m);
        knife(
            &mut m,
            &[
                Vec3::new(-1.5, 0.1, 0.0),
                Vec3::new(0.2, 0.3, 0.0),
                Vec3::new(1.5, -0.2, 0.0),
            ],
            Vec3::NEG_Z,
        )
        .unwrap();
        m.assert_valid();
        let all: Vec<FaceId> = m.face_ids().collect();
        crate::edit::carried::assert_kept(&m, &all);
        crate::edit::carried::assert_uv_follows_position(&m);
    }

    #[test]
    fn a_stroke_from_edge_to_edge_splits_the_face_in_two() {
        let mut m = plane();
        let out = knife(
            &mut m,
            &[Vec3::new(-1.0, 0.2, 0.0), Vec3::new(1.0, -0.3, 0.0)],
            Vec3::NEG_Z,
        )
        .unwrap();
        m.assert_valid();
        assert_eq!(m.num_faces(), 2);
        assert_eq!(m.num_verts(), 6);
        assert_eq!(out.faces.len(), 2);
        assert_eq!(out.verts.len(), 2);
        // Both halves face the way the plane did.
        for f in m.face_ids() {
            assert!(m.face_normal(f).z > 0.0);
        }
    }

    #[test]
    fn a_stroke_across_a_grid_cuts_every_face_it_passes_over_and_only_those() {
        let mut m = BMesh::from_mesh_data(&primitives::grid(3.0, 3, 3));
        let before = m.num_faces();
        // Along y = 0.1, across the middle row of three quads.
        knife(
            &mut m,
            &[Vec3::new(-1.5, 0.1, 0.0), Vec3::new(1.5, 0.1, 0.0)],
            Vec3::NEG_Z,
        )
        .unwrap();
        m.assert_valid();
        assert_eq!(m.num_faces(), before + 3);
    }

    #[test]
    fn a_bend_inside_a_face_is_part_of_the_cut() {
        let mut m = plane();
        knife(
            &mut m,
            &[
                Vec3::new(-1.0, 0.0, 0.0),
                Vec3::new(0.0, 0.5, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
            ],
            Vec3::NEG_Z,
        )
        .unwrap();
        m.assert_valid();
        assert_eq!(m.num_faces(), 2);
        assert_eq!(m.num_verts(), 7, "two on the edges and the bend");
    }

    #[test]
    fn a_stroke_that_stops_inside_a_face_cuts_nothing_and_leaves_nothing() {
        let mut m = plane();
        knife(
            &mut m,
            &[Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.2, 0.1, 0.0)],
            Vec3::NEG_Z,
        )
        .unwrap();
        m.assert_valid();
        assert_eq!(m.num_faces(), 1);
        // The crossed edge keeps its new vertex; the stray end does not.
        assert_eq!(m.num_verts(), 5);
    }

    #[test]
    fn a_cube_is_cut_on_the_side_that_was_drawn_over_and_not_behind() {
        // Seen from the front (-Y), a stroke across the front face from its
        // left edge to its right edge. The back face is in the same plane of
        // the cut and must not be touched.
        let mut m = BMesh::from_mesh_data(&primitives::cube(2.0));
        knife(
            &mut m,
            &[Vec3::new(-1.0, -1.0, 0.3), Vec3::new(1.0, -1.0, 0.3)],
            Vec3::Y,
        )
        .unwrap();
        m.assert_valid();
        assert_eq!(m.num_faces(), 7);
        // The side faces had their shared edges split, so they are pentagons
        // now; the back face is still a quad.
        let back = m
            .face_ids()
            .find(|f| m.face_normal(*f).normalize().y > 0.9)
            .expect("a back face");
        assert_eq!(m.face_verts(back).len(), 4);
    }

    #[test]
    fn a_stroke_around_a_corner_follows_the_surface() {
        // From the front face over the top edge onto the top face: the cut
        // walks both.
        let mut m = BMesh::from_mesh_data(&primitives::cube(2.0));
        let before = m.num_faces();
        knife(
            &mut m,
            &[
                Vec3::new(-1.0, -1.0, 0.5),
                Vec3::new(0.0, -1.0, 1.0),
                Vec3::new(1.0, 0.0, 1.0),
            ],
            (Vec3::Y - Vec3::Z).normalize(),
        )
        .unwrap();
        m.assert_valid();
        assert!(m.num_faces() >= before + 2, "{}", m.num_faces());
    }

    #[test]
    fn bisect_splits_cube_clears_outer_and_caps_manifold_hole() {
        let mut m = BMesh::from_mesh_data(&primitives::cube(2.0));
        let res = bisect(&mut m, Vec3::ZERO, Vec3::Z, false, true, true).unwrap();
        m.assert_valid();
        assert_eq!(res.cut_verts.len(), 4);
        assert_eq!(res.cut_edges.len(), 4);
        assert_eq!(res.capped_faces.len(), 1);
        // Half-cube has 6 closed manifold faces (bottom, 4 side halves, 1 cap)
        // and all vertices have z <= 1e-4.
        assert_eq!(m.num_faces(), 6);
        for v in m.vert_ids() {
            assert!(m.position(v).unwrap().z <= 1e-3);
        }
    }

    #[test]
    fn knife_cut_through_slices_front_and_back_of_cube() {
        let mut m = BMesh::from_mesh_data(&primitives::cube(2.0));
        let before = m.num_faces();
        // Cut horizontally across the cube looking along +Y: must slice front, back, left, right!
        let res = knife_cut_through(
            &mut m,
            &[Vec3::new(-1.5, -1.0, 0.0), Vec3::new(1.5, -1.0, 0.0)],
            Vec3::Y,
        )
        .unwrap();
        m.assert_valid();
        assert!(
            m.num_faces() == before + 4,
            "expected all 4 side faces (front, back, left, right) split, got {} -> {}",
            before,
            m.num_faces()
        );
        assert!(res.verts.len() >= 4);
    }

    #[test]
    fn a_tube_cut_across_is_closed_with_a_ring() {
        // Its bore to one side, so the wall is thick here and thin there.
        let n = 16u32;
        let round = |r: f32, x: f32, z: f32| {
            (0..n).map(move |i| {
                let a = i as f32 * std::f32::consts::TAU / n as f32;
                Vec3::new(x + r * a.cos(), r * a.sin(), z)
            })
        };
        let points: Vec<Vec3> = round(1.0, 0.0, -1.0)
            .chain(round(1.0, 0.0, 1.0))
            .chain(round(0.4, 0.5, -1.0))
            .chain(round(0.4, 0.5, 1.0))
            .collect();
        let mut faces = Vec::new();
        for i in 0..n {
            let j = (i + 1) % n;
            faces.push(vec![i, j, j + n, i + n]);
            faces.push(vec![j + 2 * n, i + 2 * n, i + 3 * n, j + 3 * n]);
            faces.push(vec![i + n, j + n, j + 3 * n, i + 3 * n]);
            faces.push(vec![j, i, i + 2 * n, j + 2 * n]);
        }
        let tube = crate::MeshData::from_faces(points, &faces);
        let volume = |m: &crate::MeshData| crate::measure::mass_properties(m, |p| p).volume;
        assert!(crate::measure::is_closed(&tube));
        let whole = volume(&tube);
        assert!(whole > 0.0);
        for clear_inner in [false, true] {
            let mut m = BMesh::from_mesh_data(&tube);
            bisect(&mut m, Vec3::ZERO, Vec3::Z, clear_inner, !clear_inner, true).unwrap();
            m.assert_valid();
            let half = m.to_mesh_data();
            assert!(crate::measure::is_closed(&half));
            let got = volume(&half);
            assert!(
                (got - whole * 0.5).abs() < 1e-4,
                "{got}, not half of {whole}"
            );
        }
    }
}
