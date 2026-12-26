//! Bevel: replacing an edge with a face.
//!
//! The plan calls this the hardest of the core operators and pins its scope down
//! precisely: **edge bevel, simple miter**, now with any number of segments on
//! a round profile. A profile shape other than round, miter types and general
//! self-intersection handling are deferred. What is here has to be right for
//! the ordinary cases and honest about the rest.
//!
//! # Segments
//!
//! One segment is a flat chamfer: each bevelled edge becomes a quad. More
//! segments bend that quad into strips along an arc that leaves one face and
//! arrives at the other tangent to both — a rounded edge, which is what
//! furniture, a phone, a bar of soap have. See [`arc`] for the curve and why
//! neighbouring walls share theirs.
//!
//! # The vertex is the whole problem
//!
//! Placing the new quad along an edge is arithmetic. What makes bevel hard is
//! what happens where several edges meet, and the answer is not one rule but
//! three — chosen per *face corner*, by how many of **that face's own** two edges
//! at the vertex are being bevelled:
//!
//! - **Both** — the corner insets from both edges, `width` from each whatever
//!   the angle between them, and becomes one point. Chamfer every edge of a cube and this is every corner of every original face, which
//!   is why those faces stay quads instead of becoming octagons.
//! - **One** — the corner insets away from that edge only, along the other one,
//!   and becomes one point.
//! - **Neither, but some other edge at the vertex is bevelled** — the corner is
//!   *cut* into two points, one along each of its edges. This is the case that is
//!   easy to miss: bevel one edge of a cube and the third face at each end, whose
//!   own edges are untouched, still has to open up. Leaving it at the original
//!   vertex tears the mesh, because its neighbours have moved and no longer share
//!   an edge with it.
//!
//! An edge between two faces of one plane is not an edge of the shape: a face
//! with a hole in it is several faces, their seams running from the rim to the
//! outline. So at a vertex, faces of one plane between two bevelled edges are
//! one corner of one face, and it is the first rule that places it, however
//! many seams end there. Slid along its seam instead, a rim's point goes off to
//! the side, past the rim's next one.
//!
//! The three rules agree wherever they meet, which is what lets the pieces close
//! up: the two-point form of one face uses exactly the points its neighbours
//! arrived at by the one-point rule.
//!
//! # What v1 refuses
//!
//! Boundary and non-manifold edges. A bevel needs two faces to put the new quad
//! between; with one there is nothing on the other side, and with three there is
//! no single answer. Both are skipped and counted rather than guessed at.

use std::collections::{HashMap, HashSet};

use kreate_math::Vec3;

use crate::arena::{ArenaIndex, EdgeId, FaceId, VertId};
use crate::attribute::ElementValues;
use crate::bmesh::{BMesh, BmError, SelectMode};
use crate::Domain;

/// What a bevel produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bevel {
    /// The quads that replaced the edges. Part of the new selection.
    pub faces: Vec<FaceId>,
    /// The caps closing the corners where enough bevelled edges met to leave a
    /// hole.
    pub caps: Vec<FaceId>,
    /// Every vertex created.
    pub verts: Vec<VertId>,
    /// Edges skipped for want of exactly two faces.
    pub skipped: usize,
    /// True if the width had to be reduced to keep the offsets from crossing.
    pub clamped: bool,
    /// The width that was used.
    pub width: f32,
}

/// A new vertex offset from `vertex` along `along`.
///
/// Shared between every face that arrives at it, which is what makes the pieces
/// meet rather than merely touch.
struct EdgePoint {
    vertex: VertId,
    created: VertId,
}

/// A new vertex inset from `vertex` on both sides, belonging to one face,
/// whose normal is `normal`.
struct CornerPoint {
    vertex: VertId,
    created: VertId,
    normal: Vec3,
}

/// A corner of one plane made of several faces: between two bevelled edges at
/// `vertex`, with only flat `seams` between them.
struct Flat {
    vertex: VertId,
    seams: Vec<EdgeId>,
    /// The bevelled edges, the one walked into the vertex first.
    sides: [EdgeId; 2],
    /// Where the corner goes for one unit of width.
    offset: Vec3,
    normal: Vec3,
    /// The face the corner goes into.
    face: FaceId,
}

/// The corners at `v` that are one plane in several faces.
fn flat_corners(mesh: &BMesh, v: VertId, bevelled: &impl Fn(EdgeId) -> bool) -> Vec<Flat> {
    let mut out = Vec::new();
    let faces = mesh.vert_faces(v);
    let far = |g: EdgeId| mesh.edge_other_vert(g, v).and_then(|w| mesh.position(w));
    for &first in &faces {
        let Some((start, mut across)) = corner_edges(mesh, first, v) else {
            continue;
        };
        if !bevelled(start) || bevelled(across) {
            continue;
        }
        // Round the vertex from face to face, over each seam in turn.
        let mut fan = vec![first];
        let mut seams = Vec::new();
        let end = loop {
            if bevelled(across) {
                break Some(across);
            }
            let [a, b] = mesh.edge_faces(across)[..] else {
                break None;
            };
            let next = if Some(&a) == fan.last() { b } else { a };
            if fan.contains(&next) {
                break None;
            }
            // Wound the same way, it walks into the vertex by the seam.
            let Some((incoming, outgoing)) = corner_edges(mesh, next, v) else {
                break None;
            };
            if incoming != across {
                break None;
            }
            seams.push(across);
            fan.push(next);
            across = outgoing;
        };
        let Some(end) = end.filter(|e| *e != start) else {
            continue;
        };
        let normals: Vec<Vec3> = fan.iter().map(|f| mesh.face_normal(*f)).collect();
        let normal = normals.iter().sum::<Vec3>().normalize_or_zero();
        // A sliver with no plane of its own is in whichever its neighbours are.
        let flat = normal != Vec3::ZERO
            && normals
                .iter()
                .map(|n| n.normalize_or_zero())
                .all(|n| n == Vec3::ZERO || n.dot(normal) > 0.9999);
        let (Some(from), Some(here), Some(to)) = (far(start), mesh.position(v), far(end)) else {
            continue;
        };
        if !flat {
            continue;
        }
        let offset = super::inset::corner_offset(from, here, to, normal);
        let face = fan.iter().copied().find(|f| {
            let edges = corner_edges(mesh, *f, v);
            edges.is_some_and(|(incoming, outgoing)| {
                let (Some(a), Some(b)) = (far(outgoing), far(incoming)) else {
                    return false;
                };
                (a - here).cross(offset).dot(normal) >= 0.0
                    && offset.cross(b - here).dot(normal) >= 0.0
            })
        });
        out.push(Flat {
            vertex: v,
            seams,
            sides: [start, end],
            offset,
            normal,
            face: face.unwrap_or(first),
        });
    }
    out
}

/// Bevels the given edges by `width`, measured along the adjacent edges.
///
/// Where a bevelled edge ends at one that is not, the offset is measured *along
/// that edge* rather than as a perpendicular distance from the bevelled one.
/// The two agree wherever corners are square; on an oblique corner this reads
/// as a slightly wider chamfer than the number suggests. That is a v1
/// simplification, and the exact-distance variant belongs with the profile
/// work. Where two bevelled edges meet in a face the distance is exact:
/// measured along them, a corner of a many-sided cap — a cylinder's rim, whose
/// edges run on nearly straight — would hardly move at all.
pub fn bevel_edges(mesh: &mut BMesh, edges: &[EdgeId], width: f32) -> Result<Bevel, BmError> {
    bevel_edges_segments(mesh, edges, width, 1)
}

/// Bevels the given edges by `width` into `segments` strips on a round
/// profile. One segment is [`bevel_edges`]' flat chamfer.
pub fn bevel_edges_segments(
    mesh: &mut BMesh,
    edges: &[EdgeId],
    width: f32,
    segments: u32,
) -> Result<Bevel, BmError> {
    let segments = segments.clamp(1, 64);
    let mut out = Bevel::default();
    if width <= 0.0 {
        return Ok(out);
    }

    // --- what can be bevelled ----------------------------------------------
    let mut is_bevelled = vec![false; mesh.slot_count(Domain::Edge)];
    let mut chosen: Vec<EdgeId> = Vec::new();
    for &e in edges {
        if mesh.edge(e).is_none() {
            continue;
        }
        if mesh.edge_face_count(e) != 2 {
            out.skipped += 1;
            continue;
        }
        if !is_bevelled[e.index() as usize] {
            is_bevelled[e.index() as usize] = true;
            chosen.push(e);
        }
    }
    if chosen.is_empty() {
        return Ok(out);
    }
    let bevelled = |e: EdgeId| {
        is_bevelled
            .get(e.index() as usize)
            .copied()
            .unwrap_or(false)
    };

    let mut touched: Vec<VertId> = chosen
        .iter()
        .filter_map(|e| mesh.edge_verts(*e))
        .flatten()
        .collect();
    touched.sort_unstable_by_key(|v| v.index());
    touched.dedup();
    let mut is_touched = vec![false; mesh.slot_count(Domain::Point)];
    for v in &touched {
        is_touched[v.index() as usize] = true;
    }

    // --- the plan ------------------------------------------------------------
    // Read in full before anything is written: every rule below reads the loop
    // cycles, and those stop existing the moment the old faces are removed.
    let mut affected: Vec<FaceId> = touched.iter().flat_map(|v| mesh.vert_faces(*v)).collect();
    affected.sort_unstable_by_key(|f| f.index());
    affected.dedup();

    /// Which of a face's corner replacements a vertex needs.
    enum Corner {
        /// One point, inset along the named edge.
        Along(EdgeId),
        /// One point, inset from both of the face's edges at this vertex.
        Both,
        /// Two points, one along each edge, in traversal order.
        Split(EdgeId, EdgeId),
        /// Untouched.
        Keep,
    }

    let mut plan: Vec<(FaceId, Vec<(VertId, Corner)>)> = Vec::with_capacity(affected.len());
    for &f in &affected {
        let mut corners = Vec::new();
        for l in mesh.face_loops(f) {
            let Some(v) = mesh.loop_vert(l) else { continue };
            let Some((incoming, outgoing)) = corner_edges(mesh, f, v) else {
                corners.push((v, Corner::Keep));
                continue;
            };
            let corner = match (bevelled(incoming), bevelled(outgoing)) {
                (true, true) => Corner::Both,
                // Inset away from the bevelled edge, which is a step along the
                // other one.
                (true, false) => Corner::Along(outgoing),
                (false, true) => Corner::Along(incoming),
                (false, false) if is_touched[v.index() as usize] => {
                    Corner::Split(incoming, outgoing)
                }
                (false, false) => Corner::Keep,
            };
            corners.push((v, corner));
        }
        plan.push((f, corners));
    }

    // --- how far it can go --------------------------------------------------
    // One width for the whole operation, clamped by the tightest place: as
    // the width grows each edge of a rebuilt face shortens in proportion, by
    // how far the points at its two ends run along it towards each other —
    // the whole width each on a square corner, a little of it on a nearly
    // straight one. Past nothing left the two points pass and the face
    // between them is inside out. Only an edge something runs along counts: a
    // short edge elsewhere at the vertex limits nothing. A per-edge clamp
    // would keep the bevel legal and make it visibly uneven, which reads as a
    // bug rather than as a limit.
    let toward = |mesh: &BMesh, v: VertId, g: EdgeId| -> Vec3 {
        let ends = mesh
            .edge_other_vert(g, v)
            .and_then(|w| mesh.position(w))
            .zip(mesh.position(v));
        ends.map_or(Vec3::ZERO, |(to, from)| (to - from).normalize_or_zero())
    };
    // Where a `Both` corner of a face goes, for one unit of width.
    let inset = |mesh: &BMesh, f: FaceId, v: VertId| -> Vec3 {
        let Some((incoming, outgoing)) = corner_edges(mesh, f, v) else {
            return Vec3::ZERO;
        };
        let normal = mesh.face_normal(f).normalize_or_zero();
        if normal == Vec3::ZERO {
            // A face with no plane has no inside: along both its edges.
            return toward(mesh, v, incoming) + toward(mesh, v, outgoing);
        }
        let at = |w: Option<VertId>| w.and_then(|w| mesh.position(w)).unwrap_or(Vec3::ZERO);
        super::inset::corner_offset(
            at(mesh.edge_other_vert(incoming, v)),
            at(Some(v)),
            at(mesh.edge_other_vert(outgoing, v)),
            normal,
        )
    };
    // The corners of one plane in several faces, and which each seam ends at.
    let mut flats: Vec<Flat> = Vec::new();
    let mut flat_at: HashMap<(VertId, EdgeId), usize> = HashMap::new();
    for &v in &touched {
        for flat in flat_corners(mesh, v, &bevelled) {
            flat_at.extend(flat.seams.iter().map(|g| ((v, *g), flats.len())));
            flats.push(flat);
        }
    }
    let slide = |mesh: &BMesh, v: VertId, g: EdgeId| match flat_at.get(&(v, g)) {
        Some(i) => flats[*i].offset,
        None => toward(mesh, v, g),
    };
    let mut limit = f32::INFINITY;
    for (f, corners) in &plan {
        // Each corner's first point and its last, as offsets for one unit.
        let offsets: Vec<[Vec3; 2]> = corners
            .iter()
            .map(|(v, corner)| match corner {
                Corner::Keep => [Vec3::ZERO; 2],
                Corner::Along(g) => [slide(mesh, *v, *g); 2],
                Corner::Both => [inset(mesh, *f, *v); 2],
                Corner::Split(a, b) => [slide(mesh, *v, *a), slide(mesh, *v, *b)],
            })
            .collect();
        for i in 0..corners.len() {
            let j = (i + 1) % corners.len();
            let (Some(from), Some(to)) = (mesh.position(corners[i].0), mesh.position(corners[j].0))
            else {
                continue;
            };
            let length = (to - from).length();
            if length <= 1e-6 {
                continue;
            }
            let shrinks = (offsets[i][1] - offsets[j][0]).dot((to - from) / length);
            if shrinks > 1e-6 {
                limit = limit.min(length * 0.98 / shrinks);
            }
        }
    }
    let applied = width.min(limit);
    out.width = applied;
    if applied < width {
        out.clamped = true;
    }

    // --- the new vertices ---------------------------------------------------
    let mut edge_points: Vec<EdgePoint> = Vec::new();
    let mut corner_points: Vec<CornerPoint> = Vec::new();
    // The same points by what they are looked up by, and what each is: the
    // original vertex, moved with respect to these edges.
    let mut along_points: HashMap<(VertId, EdgeId), VertId> = HashMap::new();
    let mut both_points: HashMap<(VertId, FaceId), VertId> = HashMap::new();
    let mut basis: HashMap<VertId, (VertId, Vec<EdgeId>)> = HashMap::new();

    for flat in &flats {
        let Some(base) = mesh.position(flat.vertex) else {
            continue;
        };
        let at = base + flat.offset * applied;
        let values = super::vert_values_inside(mesh, flat.face, at);
        let created = mesh.add_vert(at);
        mesh.set_vert_values(created, &values);
        out.verts.push(created);
        corner_points.push(CornerPoint {
            vertex: flat.vertex,
            created,
            normal: flat.normal,
        });
        for g in &flat.seams {
            along_points.insert((flat.vertex, *g), created);
        }
        basis.insert(created, (flat.vertex, flat.sides.to_vec()));
    }

    for (f, corners) in &plan {
        for (v, corner) in corners {
            let along: Vec<EdgeId> = match corner {
                Corner::Keep => Vec::new(),
                Corner::Along(g) => vec![*g],
                Corner::Split(a, b) => vec![*a, *b],
                Corner::Both => {
                    let (Some((incoming, outgoing)), Some(base)) =
                        (corner_edges(mesh, *f, *v), mesh.position(*v))
                    else {
                        continue;
                    };
                    let at = base + inset(mesh, *f, *v) * applied;
                    let values = super::vert_values_inside(mesh, *f, at);
                    let normal = mesh.face_normal(*f).normalize_or_zero();
                    let created = mesh.add_vert(at);
                    mesh.set_vert_values(created, &values);
                    out.verts.push(created);
                    corner_points.push(CornerPoint {
                        vertex: *v,
                        created,
                        normal,
                    });
                    both_points.insert((*v, *f), created);
                    basis.insert(created, (*v, vec![incoming, outgoing]));
                    continue;
                }
            };
            for g in along {
                if along_points.contains_key(&(*v, g)) {
                    continue;
                }
                let step = toward(mesh, *v, g);
                let (Some(base), Some(other)) = (mesh.position(*v), mesh.edge_other_vert(g, *v))
                else {
                    continue;
                };
                let Some(far) = mesh.position(other).filter(|_| step != Vec3::ZERO) else {
                    continue;
                };
                let t = (applied / base.distance(far)).clamp(0.0, 1.0);
                let created =
                    mesh.add_vert_from(base + step * applied, &[(*v, 1.0 - t), (other, t)]);
                out.verts.push(created);
                edge_points.push(EdgePoint {
                    vertex: *v,
                    created,
                });
                along_points.insert((*v, g), created);
                basis.insert(created, (*v, vec![g]));
            }
        }
    }

    let along_point =
        |v: VertId, g: EdgeId| -> Option<VertId> { along_points.get(&(v, g)).copied() };
    let both_point = |v: VertId, f: FaceId| -> Option<VertId> { both_points.get(&(v, f)).copied() };

    // The edges that only lost an end or two, with where their ends are now:
    // what is left of one is a new edge, and its crease or seam goes on it.
    let mut shortened: Vec<EdgeId> = touched
        .iter()
        .flat_map(|v| mesh.vert_edges(*v))
        .filter(|g| !bevelled(*g))
        .collect();
    shortened.sort_unstable_by_key(|g| g.index());
    shortened.dedup();
    let shortened: Vec<([VertId; 2], ElementValues)> = shortened
        .into_iter()
        .filter_map(|g| {
            let ends = mesh.edge_verts(g)?;
            Some((
                ends.map(|v| along_point(v, g).unwrap_or(v)),
                mesh.edge_values(g),
            ))
        })
        .collect();

    // The rings for the rebuilt faces, and the single point each face presents
    // at each bevelled corner — which is what the walls are built from.
    let mut rebuilt: Vec<Vec<VertId>> = Vec::with_capacity(plan.len());
    for (f, corners) in &plan {
        let mut ring: Vec<VertId> = Vec::new();
        for (v, corner) in corners {
            match corner {
                Corner::Keep => ring.push(*v),
                Corner::Along(g) => ring.extend(along_point(*v, *g)),
                Corner::Both => ring.extend(both_point(*v, *f)),
                Corner::Split(a, b) => {
                    ring.extend(along_point(*v, *a));
                    ring.extend(along_point(*v, *b));
                }
            }
        }
        rebuilt.push(ring);
    }

    // A face with a bevelled edge at `v` presents exactly one point there, and
    // that is the wall's corner.
    let wall_corner = |mesh: &BMesh, f: FaceId, v: VertId, e: EdgeId| -> Option<VertId> {
        let (incoming, outgoing) = corner_edges(mesh, f, v)?;
        match (bevelled(incoming), bevelled(outgoing)) {
            (true, true) => both_point(v, f),
            (true, false) => along_point(v, outgoing),
            (false, true) => along_point(v, incoming),
            (false, false) => {
                let _ = e;
                None
            }
        }
    };

    /// Whether `face` walks `edge` from `from` toward its other end.
    fn walks_forward(mesh: &BMesh, face: FaceId, edge: EdgeId, from: VertId) -> bool {
        mesh.face_loops(face)
            .into_iter()
            .any(|l| mesh.loop_edge(l) == Some(edge) && mesh.loop_vert(l) == Some(from))
    }

    // The profile between two wall corners at one original vertex: the
    // points strictly between them, from `from` to `to`. Shared by every wall
    // that runs between the same two corners — where two bevelled edges turn
    // a corner together, both walls end on the same pair, and a curve of each
    // their own would leave a sliver open between them.
    let mut arcs: HashMap<(VertId, VertId), Vec<Vec3>> = HashMap::new();
    let mut profile = |mesh: &BMesh, from: VertId, to: VertId| -> Vec<Vec3> {
        if segments < 2 || from == to {
            return Vec::new();
        }
        if let Some(points) = arcs.get(&(from, to)) {
            return points.clone();
        }
        if let Some(points) = arcs.get(&(to, from)) {
            return points.iter().rev().copied().collect();
        }
        let points = (|| {
            let (v, a) = basis.get(&from)?;
            let (_, b) = basis.get(&to)?;
            let here = mesh.position(*v)?;
            let (start, end) = (mesh.position(from)?, mesh.position(to)?);
            // How far along the edges they share the two ends have gone: the
            // arc bends about the vertex moved that far — see `arc`.
            let gone = (start - here + (end - here)) * 0.5;
            let shared: Vec3 = a
                .iter()
                .filter(|g| b.contains(g))
                .map(|g| toward(mesh, *v, *g))
                .map(|d| d * gone.dot(d))
                .sum();
            Some(arc(here + shared, start, end, segments))
        })()
        .unwrap_or_default();
        arcs.insert((from, to), points.clone());
        points
    };

    let mut walls: Vec<([VertId; 4], FaceId, FaceId)> = Vec::new();
    /// A wall bent into strips: the corner pairs at each end of its edge.
    struct Strip {
        a: (VertId, VertId),
        b: (VertId, VertId),
        vertex_a: VertId,
        vertex_b: VertId,
        forward: FaceId,
        backward: FaceId,
    }
    let mut strips: Vec<Strip> = Vec::new();
    for &e in &chosen {
        let Some([a, b]) = mesh.edge_verts(e) else {
            continue;
        };
        let faces = mesh.edge_faces(e);
        let [f1, f2] = faces[..] else { continue };
        // Which face walks the edge forwards decides the wall's winding, and on
        // a consistently wound mesh exactly one of them does. Taking whichever
        // face the radial cycle happened to list first gives a wall that is
        // inside out half the time — and a wall lit from behind reads as a
        // shading fault, not a winding one.
        let (forward, backward) = if walks_forward(mesh, f1, e, a) {
            (f1, f2)
        } else {
            (f2, f1)
        };
        let (Some(near_a), Some(near_b), Some(far_a), Some(far_b)) = (
            wall_corner(mesh, forward, a, e),
            wall_corner(mesh, forward, b, e),
            wall_corner(mesh, backward, a, e),
            wall_corner(mesh, backward, b, e),
        ) else {
            continue;
        };
        // Against the forward face's direction along its own new edge, then with
        // the backward face's — which is what it means for all three to agree
        // across the edges they share.
        if segments < 2 {
            walls.push(([near_b, near_a, far_a, far_b], forward, backward));
            continue;
        }
        // The arcs at each end, as positions for now: vertices are made once
        // per arc, below, so two walls sharing one share its vertices too.
        let at_a = profile(mesh, near_a, far_a);
        let at_b = profile(mesh, near_b, far_b);
        if at_a.len() + 1 != segments as usize || at_b.len() + 1 != segments as usize {
            walls.push(([near_b, near_a, far_a, far_b], forward, backward));
            continue;
        }
        strips.push(Strip {
            a: (near_a, far_a),
            b: (near_b, far_b),
            vertex_a: a,
            vertex_b: b,
            forward,
            backward,
        });
    }

    // Each arc's vertices, made once.
    let mut arc_verts: Vec<(Vec<VertId>, VertId)> = Vec::new();
    let mut arc_at: HashMap<(VertId, VertId), usize> = HashMap::new();
    let mut rail = |mesh: &mut BMesh,
                    out: &mut Bevel,
                    ends: (VertId, VertId),
                    vertex: VertId|
     -> Vec<VertId> {
        if let Some(i) = arc_at.get(&ends) {
            return arc_verts[*i].0.clone();
        }
        if let Some(i) = arc_at.get(&(ends.1, ends.0)) {
            return arc_verts[*i].0.iter().rev().copied().collect();
        }
        let points: Vec<Vec3> = match (arcs.get(&ends), arcs.get(&(ends.1, ends.0))) {
            (Some(p), _) => p.clone(),
            (None, Some(p)) => p.iter().rev().copied().collect(),
            (None, None) => Vec::new(),
        };
        let made: Vec<VertId> = points
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let t = (i + 1) as f32 / segments as f32;
                mesh.add_vert_from(p, &[(ends.0, 1.0 - t), (ends.1, t)])
            })
            .collect();
        out.verts.extend(&made);
        arc_at.insert(ends, arc_verts.len());
        arc_verts.push((made.clone(), vertex));
        made
    };
    // With each strip ring, the faces either side and how far across the
    // round each of its two rails lies, `0` at the forward face's side.
    let mut strip_rings: Vec<(Vec<VertId>, FaceId, FaceId, [f32; 2])> = Vec::new();
    for strip in &strips {
        let mut at_a = vec![strip.a.0];
        at_a.extend(rail(mesh, &mut out, strip.a, strip.vertex_a));
        at_a.push(strip.a.1);
        let mut at_b = vec![strip.b.0];
        at_b.extend(rail(mesh, &mut out, strip.b, strip.vertex_b));
        at_b.push(strip.b.1);
        for k in 0..segments as usize {
            let across = [k as f32 / segments as f32, (k + 1) as f32 / segments as f32];
            strip_rings.push((
                vec![at_b[k], at_a[k], at_a[k + 1], at_b[k + 1]],
                strip.forward,
                strip.backward,
                across,
            ));
        }
    }

    // The face that a lone bevelled edge ends at is cut at both ends of the
    // round, which lies in it: it goes along that, and nothing is left open.
    for ring in &mut rebuilt {
        let mut whole = Vec::with_capacity(ring.len());
        for (i, &from) in ring.iter().enumerate() {
            let to = ring[(i + 1) % ring.len()];
            whole.push(from);
            if let Some(k) = arc_at.get(&(from, to)) {
                whole.extend(&arc_verts[*k].0);
            } else if let Some(k) = arc_at.get(&(to, from)) {
                whole.extend(arc_verts[*k].0.iter().rev());
            }
        }
        *ring = whole;
    }

    // The points made at each vertex, for the corners below.
    let mut made_at: HashMap<VertId, Vec<VertId>> = HashMap::new();
    let mut insets_at: HashMap<VertId, Vec<&CornerPoint>> = HashMap::new();
    for p in &edge_points {
        made_at.entry(p.vertex).or_default().push(p.created);
    }
    for p in &corner_points {
        made_at.entry(p.vertex).or_default().push(p.created);
        insets_at.entry(p.vertex).or_default().push(p);
    }
    for (made, vertex) in &arc_verts {
        made_at.entry(*vertex).or_default().extend(made);
    }

    // Where several faces meet across the end of a lone one, what is between
    // them and the round is as flat as they are.
    let lone: HashSet<VertId> = touched
        .iter()
        .copied()
        .filter(|v| {
            let around = mesh.vert_edges(*v).into_iter();
            around.filter(|g| bevelled(*g)).count() == 1
        })
        .collect();

    // Where each corner's round is centred: the ball that touches every face
    // at its inset corner. On a cube bevelled all round, every arc at the
    // corner lies on it — which is what lets the cap be bent onto it rather
    // than left flat. Where too few faces have such a corner to say, the
    // original vertex moved in along every bevelled edge does instead.
    let centres: HashMap<VertId, Vec3> = touched
        .iter()
        .filter_map(|&v| {
            let insets: Vec<(Vec3, Vec3)> = insets_at
                .get(&v)
                .into_iter()
                .flatten()
                .filter_map(|p| Some((mesh.position(p.created)?, p.normal)))
                .collect();
            if insets.len() >= 3 {
                return Some((v, ball_against(&insets)?));
            }
            let moved: Vec3 = mesh
                .vert_edges(v)
                .into_iter()
                .filter(|g| bevelled(*g))
                .map(|g| toward(mesh, v, g) * applied)
                .sum();
            Some((v, mesh.position(v)? + moved))
        })
        .collect();

    // What every affected face carries, read before it goes: the faces
    // rebuilt from it take its material, smoothing and UVs, and a new point
    // on it takes its UVs blended to where the point lies.
    let carried: Vec<Carried> = plan
        .iter()
        .map(|(f, _)| Carried {
            face: *f,
            values: mesh.face_values(*f),
            corners: mesh.face_corner_values(*f),
            placed: mesh
                .face_corner_values(*f)
                .into_iter()
                .filter_map(|(v, c)| Some((mesh.position(v)?, c)))
                .collect(),
            normal: mesh.face_normal(*f).normalize_or_zero(),
        })
        .collect();
    let carried_at: HashMap<FaceId, usize> = carried
        .iter()
        .enumerate()
        .map(|(i, c)| (c.face, i))
        .collect();
    let source = |f: FaceId| carried_at.get(&f).map(|i| &carried[*i]);
    // A vertex's values on face `f`: its own corner's, if `f` had one there,
    // or blended to where it lies in `f`.
    let on = |mesh: &BMesh, c: &Carried, v: VertId| -> ElementValues {
        if let Some((_, values)) = c.corners.iter().find(|(w, _)| *w == v) {
            return values.clone();
        }
        match mesh.position(v) {
            Some(p) => super::values_inside(&c.placed, c.normal, p),
            None => ElementValues::default(),
        }
    };

    // The rings with their values, worked out while the faces still stand.
    // A ring, its face's values, its corners', and whether it is new.
    type Out = (
        Vec<VertId>,
        ElementValues,
        Vec<(VertId, ElementValues)>,
        bool,
    );
    let mut rings_out: Vec<Out> = Vec::new();
    for (ring, c) in rebuilt.into_iter().zip(&carried) {
        let corners = ring.iter().map(|v| (*v, on(mesh, c, *v))).collect();
        rings_out.push((ring, c.values.clone(), corners, false));
    }
    // A strip or a wall runs from the forward face's side across to the
    // backward one's: its corners on each side take that face's values, and
    // those between them blend across.
    let across = |mesh: &BMesh, forward: FaceId, backward: FaceId, v: VertId, t: f32| match (
        source(forward),
        source(backward),
    ) {
        (Some(a), Some(b)) => ElementValues::lerp(&on(mesh, a, v), &on(mesh, b, v), t),
        (Some(a), None) => on(mesh, a, v),
        (None, Some(b)) => on(mesh, b, v),
        (None, None) => ElementValues::default(),
    };
    let face_of = |f: FaceId| source(f).map(|c| c.values.clone()).unwrap_or_default();
    for (ring, forward, backward, [t0, t1]) in strip_rings {
        // `[b_k, a_k, a_k+1, b_k+1]`: the first two on rail `k`, the rest on `k + 1`.
        let ts = [t0, t0, t1, t1];
        let corners = ring
            .iter()
            .zip(ts)
            .map(|(v, t)| (*v, across(mesh, forward, backward, *v, t)))
            .collect();
        rings_out.push((ring, face_of(forward), corners, true));
    }
    for (wall, forward, backward) in walls {
        // `[near_b, near_a, far_a, far_b]`: the near pair on the forward face.
        let ts = [0.0, 0.0, 1.0, 1.0];
        let corners = wall
            .iter()
            .zip(ts)
            .map(|(v, t)| (*v, across(mesh, forward, backward, *v, t)))
            .collect();
        rings_out.push((wall.to_vec(), face_of(forward), corners, true));
    }

    // --- write --------------------------------------------------------------
    for &f in &affected {
        mesh.remove_face(f);
    }
    for (ring, values, corners, is_new) in rings_out {
        let mut ring = ring;
        ring.dedup();
        if ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        if ring.len() >= 3 {
            let f = mesh.add_face(&ring)?;
            mesh.set_face_values(f, &values);
            mesh.set_face_corner_values(f, &corners);
            if is_new {
                out.faces.push(f);
            }
        }
    }

    for (ends, values) in &shortened {
        mesh.set_chain_values(ends, values);
    }

    // Whatever is left of the originals is litter.
    let mut stale: Vec<EdgeId> = touched
        .iter()
        .filter(|v| mesh.vert(**v).is_some())
        .flat_map(|v| mesh.vert_edges(*v))
        .collect();
    stale.sort_unstable_by_key(|e| e.index());
    stale.dedup();
    for e in stale {
        if mesh.edge(e).is_some() && mesh.is_wire_edge(e) {
            mesh.remove_edge(e);
        }
    }
    for &v in &touched {
        if mesh.vert(v).is_some() && mesh.vert_faces(v).is_empty() {
            mesh.remove_vert(v);
        }
    }

    // --- corners ------------------------------------------------------------
    // Where enough bevelled edges met, the walls and the shrunken faces leave a
    // hole. Found by chaining the border it left rather than constructed
    // directly: the border is already there, and `fill` knows how to wind a face
    // to agree with its neighbours. Two points leave no hole — a pair of points
    // is not a polygon — which is why bevelling one edge, or a ring of parallel
    // ones, needs no caps at all.
    for &v in &touched {
        let ring: Vec<VertId> = made_at
            .get(&v)
            .into_iter()
            .flatten()
            .copied()
            .filter(|w| mesh.vert(*w).is_some())
            .collect();
        if ring.len() < 3 {
            continue;
        }
        let mut border: Vec<EdgeId> = ring
            .iter()
            .flat_map(|w| mesh.vert_edges(*w))
            .filter(|e| {
                mesh.edge_face_count(*e) == 1
                    && mesh
                        .edge_verts(*e)
                        .is_some_and(|[x, y]| ring.contains(&x) && ring.contains(&y))
            })
            .collect();
        border.sort_unstable_by_key(|e| e.index());
        border.dedup();
        if border.len() < 3 {
            continue;
        }
        let Some(chains) = super::bridge::chain_borders(mesh, &border) else {
            continue;
        };
        let [cycle] = &chains[..] else { continue };
        if cycle.len() < 3 {
            continue;
        }
        let cycle = cycle.clone();
        if let Ok(cap) = super::fill::fill(mesh, &cycle) {
            if segments < 2 || lone.contains(&v) {
                out.caps.extend(cap.faces);
                continue;
            }
            // Rounded edges around a flat cap read as a cut corner. Where
            // three rounds meet with an even count of segments, a grid of
            // quads on the round; otherwise a fan to one point pushed out
            // onto it.
            let centre = centres.get(&v).copied();
            let corners: Vec<VertId> = insets_at
                .get(&v)
                .into_iter()
                .flatten()
                .map(|p| p.created)
                .collect();
            for face in cap.faces {
                let patched =
                    centre.and_then(|c| grid_onto_round(mesh, face, c, &corners, segments));
                match patched.or_else(|| centre.and_then(|c| poke_onto_round(mesh, face, c))) {
                    Some(made) => out.caps.extend(made),
                    None => out.caps.push(face),
                }
            }
        }
    }

    // The caps are made by fill and the round, with nothing on them: they
    // take what the faces around them carry.
    let caps = out.caps.clone();
    for f in &caps {
        mesh.carry_from_neighbours(*f, &caps);
    }

    mesh.select_none();
    for f in out.faces.iter().chain(&out.caps) {
        mesh.set_face_selected(*f, true);
    }
    mesh.flush_selection(SelectMode::Face);
    Ok(out)
}

/// An affected face as read before the bevel rebuilds it.
struct Carried {
    face: FaceId,
    values: ElementValues,
    corners: Vec<(VertId, ElementValues)>,
    /// The corners again, by position, for a new point to be blended in.
    placed: Vec<(Vec3, ElementValues)>,
    normal: Vec3,
}

/// The centre of the ball touching each of several planes at a point of its
/// own, given as `(point, normal)`: the point that comes closest to lying one
/// distance in from all of them. `None` where there is no telling — planes
/// that hardly turn from one to the next, or a saddle, which has no one side
/// for a ball to lie on.
fn ball_against(touching: &[(Vec3, Vec3)]) -> Option<Vec3> {
    let n = touching.len() as f32;
    let point = touching.iter().map(|(p, _)| *p).sum::<Vec3>() / n;
    let normal = touching.iter().map(|(_, m)| *m).sum::<Vec3>() / n;
    let (mut turn, mut reach, mut spread) = (0.0, 0.0, 0.0f32);
    for (p, m) in touching {
        turn += (*m - normal).length_squared();
        reach += (*m - normal).dot(*p - point);
        spread = spread.max((*p - point).length());
    }
    if turn < 1e-6 * n {
        return None;
    }
    let radius = reach / turn;
    (radius.abs() > spread * 0.1).then(|| point - normal * radius)
}

/// The two edges of `face` that meet at `vertex`, as `(incoming, outgoing)`.
fn corner_edges(mesh: &BMesh, face: FaceId, vertex: VertId) -> Option<(EdgeId, EdgeId)> {
    let l = mesh
        .face_loops(face)
        .into_iter()
        .find(|&l| mesh.loop_vert(l) == Some(vertex))?;
    let previous = mesh.loop_prev(l)?;
    Some((mesh.loop_edge(previous)?, mesh.loop_edge(l)?))
}

/// Replaces a corner's cap with a grid of quads on the round about `centre`,
/// when the cap is three rounds of `segments` strips meeting — a cube's
/// corner bevelled all round — and `segments` is even. `None`, leaving the
/// face, otherwise.
///
/// The cap is cut into three four-sided pieces at the middle of each round
/// and a point in the middle of the cap; each piece is filled as a Coons
/// patch of its four sides and every point carried out onto the round. Even
/// only because the pieces meet at the rounds' middles, which an odd count
/// does not have a vertex at.
fn grid_onto_round(
    mesh: &mut BMesh,
    face: FaceId,
    centre: Vec3,
    corners: &[VertId],
    segments: u32,
) -> Option<Vec<FaceId>> {
    let n = segments as usize;
    if n < 2 || !n.is_multiple_of(2) || corners.len() != 3 {
        return None;
    }
    let ring = mesh.face_verts(face);
    if ring.len() != 3 * n {
        return None;
    }
    // Where the rounds meet, spaced a round apart round the ring.
    let first = ring.iter().position(|v| corners.contains(v))?;
    if !(0..3).all(|k| corners.contains(&ring[(first + k * n) % ring.len()])) {
        return None;
    }
    let at = |i: usize| ring[(first + i) % ring.len()];
    let position = |mesh: &BMesh, v: VertId| mesh.position(v);
    let points: Vec<Vec3> = ring.iter().filter_map(|v| position(mesh, *v)).collect();
    if points.len() != ring.len() {
        return None;
    }
    let radius = points.iter().map(|p| (*p - centre).length()).sum::<f32>() / points.len() as f32;
    let onto = |p: Vec3| centre + (p - centre).normalize_or_zero() * radius;
    let middle = points.iter().copied().sum::<Vec3>() / points.len() as f32;
    if (middle - centre).length() < 1e-9 || radius <= 0.0 {
        return None;
    }

    let m = n / 2;
    mesh.remove_face(face);
    let around: Vec<(VertId, f32)> = corners.iter().map(|v| (*v, 1.0)).collect();
    let apex = mesh.add_vert_from(onto(middle), &around);
    // The three spokes, from each round's middle to the apex, `m` steps.
    let mut spokes: Vec<Vec<VertId>> = Vec::with_capacity(3);
    for k in 0..3 {
        let from = at(k * n + m);
        let (a, b) = (position(mesh, from)?, position(mesh, apex)?);
        let mut spoke = vec![from];
        for j in 1..m {
            let t = j as f32 / m as f32;
            spoke.push(mesh.add_vert_from(onto(a.lerp(b, t)), &[(from, 1.0 - t), (apex, t)]));
        }
        spoke.push(apex);
        spokes.push(spoke);
    }

    let mut made = Vec::new();
    for k in 0..3 {
        // Corners (0,0) the round's start, (m,0) its middle, (m,m) the apex,
        // (0,m) the previous round's middle.
        let bottom: Vec<VertId> = (0..=m).map(|u| at(k * n + u)).collect();
        let left: Vec<VertId> = (0..=m).map(|v| at((k * n + 3 * n - v) % (3 * n))).collect();
        let right = spokes[k].clone();
        let top = spokes[(k + 2) % 3].clone();
        let side = |mesh: &BMesh, vs: &[VertId]| -> Option<Vec<Vec3>> {
            vs.iter().map(|v| position(mesh, *v)).collect()
        };
        let (pb, pl, pr, pt) = (
            side(mesh, &bottom)?,
            side(mesh, &left)?,
            side(mesh, &right)?,
            side(mesh, &top)?,
        );
        let mut grid = vec![vec![apex; m + 1]; m + 1];
        for u in 0..=m {
            for v in 0..=m {
                grid[u][v] = if v == 0 {
                    bottom[u]
                } else if u == 0 {
                    left[v]
                } else if u == m {
                    right[v]
                } else if v == m {
                    top[u]
                } else {
                    let (s, t) = (u as f32 / m as f32, v as f32 / m as f32);
                    let p = pl[v] * (1.0 - s) + pr[v] * s + pb[u] * (1.0 - t) + pt[u] * t
                        - (pb[0] * (1.0 - s) * (1.0 - t)
                            + pb[m] * s * (1.0 - t)
                            + pt[m] * s * t
                            + pt[0] * (1.0 - s) * t);
                    mesh.add_vert_from(
                        onto(p),
                        &[
                            (left[v], 1.0 - s),
                            (right[v], s),
                            (bottom[u], 1.0 - t),
                            (top[u], t),
                        ],
                    )
                };
            }
        }
        for u in 0..m {
            for v in 0..m {
                made.push(
                    mesh.add_face(&[
                        grid[u][v],
                        grid[u + 1][v],
                        grid[u + 1][v + 1],
                        grid[u][v + 1],
                    ])
                    .ok()?,
                );
            }
        }
    }
    Some(made)
}

/// Replaces `face` with a fan of triangles to a new point on the round about
/// `centre`: the face's own middle, carried out from `centre` to the average
/// distance its corners are. `None`, leaving the face, if it cannot be done.
fn poke_onto_round(mesh: &mut BMesh, face: FaceId, centre: Vec3) -> Option<Vec<FaceId>> {
    let ring = mesh.face_verts(face);
    let points: Vec<Vec3> = ring.iter().filter_map(|v| mesh.position(*v)).collect();
    if points.len() != ring.len() || ring.len() < 4 {
        return None;
    }
    let middle = points.iter().copied().sum::<Vec3>() / points.len() as f32;
    let radius = points.iter().map(|p| (*p - centre).length()).sum::<f32>() / points.len() as f32;
    let outward = (middle - centre).normalize_or_zero();
    if outward == Vec3::ZERO || radius <= 0.0 {
        return None;
    }
    mesh.remove_face(face);
    let around: Vec<(VertId, f32)> = ring.iter().map(|v| (*v, 1.0)).collect();
    let apex = mesh.add_vert_from(centre + outward * radius, &around);
    let mut fan = Vec::with_capacity(ring.len());
    for i in 0..ring.len() {
        fan.push(
            mesh.add_face(&[ring[i], ring[(i + 1) % ring.len()], apex])
                .ok()?,
        );
    }
    Some(fan)
}

/// Bevels the selected edges.
pub fn bevel_selected(mesh: &mut BMesh, width: f32) -> Result<Bevel, BmError> {
    bevel_selected_segments(mesh, width, 1)
}

/// Bevels the selected edges into `segments` strips on a round profile.
pub fn bevel_selected_segments(
    mesh: &mut BMesh,
    width: f32,
    segments: u32,
) -> Result<Bevel, BmError> {
    let edges = mesh.selected_edges();
    bevel_edges_segments(mesh, &edges, width, segments)
}

/// Bevels the selected vertices (`Ctrl+Shift+B` / Vertex Bevel), replacing each
/// manifold vertex of valence >= 3 with a flat polygon cap while trimming its
/// incident faces and preserving face/corner attributes.
pub fn bevel_selected_verts(mesh: &mut BMesh, width: f32) -> Result<Bevel, BmError> {
    let verts = mesh.selected_verts();
    bevel_verts(mesh, &verts, width)
}

/// Bevels the given vertices by `width` measured along each incident edge.
pub fn bevel_verts(mesh: &mut BMesh, verts: &[VertId], width: f32) -> Result<Bevel, BmError> {
    let mut out = Bevel::default();
    if width <= 0.0 || !width.is_finite() || verts.is_empty() {
        return Ok(out);
    }

    // Keep only manifold interior vertices of valence >= 3 (every incident edge
    // has 2 faces and the vertex has at least 3 incident faces).
    let mut valid_set: HashSet<VertId> = HashSet::new();
    let mut valid_verts: Vec<VertId> = Vec::new();
    for &v in verts {
        if valid_set.contains(&v) || mesh.position(v).is_none() {
            continue;
        }
        let edges = mesh.vert_edges(v);
        if edges.len() < 3 || edges.iter().any(|&e| mesh.edge_faces(e).len() != 2) {
            out.skipped += 1;
            continue;
        }
        valid_set.insert(v);
        valid_verts.push(v);
    }
    if valid_verts.is_empty() {
        return Ok(out);
    }

    // Clamp width so cut points never cross on shared edges.
    let mut eff_width = width;
    for &v in &valid_verts {
        let pv = mesh.position(v).unwrap();
        for e in mesh.vert_edges(v) {
            let Some(other) = mesh.edge_other_vert(e, v) else {
                continue;
            };
            let Some(po) = mesh.position(other) else {
                continue;
            };
            let len = pv.distance(po);
            let limit = if valid_set.contains(&other) {
                len * 0.45
            } else {
                len * 0.90
            };
            if limit < eff_width {
                eff_width = limit;
                out.clamped = true;
            }
        }
    }
    if eff_width <= 1e-6 {
        return Ok(out);
    }

    // Snapshot every face touching at least one bevelled vertex.
    struct SavedFace {
        face: FaceId,
        verts: Vec<VertId>,
        edges: Vec<EdgeId>,
        face_vals: ElementValues,
        placed: Vec<(Vec3, ElementValues)>,
        normal: Vec3,
    }
    let mut touched_set: HashSet<FaceId> = HashSet::new();
    let mut saved_faces: Vec<SavedFace> = Vec::new();
    for &v in &valid_verts {
        for f in mesh.vert_faces(v) {
            if !touched_set.insert(f) {
                continue;
            }
            let loops = mesh.face_loops(f);
            let mut fverts = Vec::with_capacity(loops.len());
            let mut fedges = Vec::with_capacity(loops.len());
            for l in loops {
                if let (Some(lv), Some(le)) = (mesh.loop_vert(l), mesh.loop_edge(l)) {
                    fverts.push(lv);
                    fedges.push(le);
                }
            }
            let placed = mesh
                .face_corner_values(f)
                .into_iter()
                .filter_map(|(cv, vals)| Some((mesh.position(cv)?, vals)))
                .collect();
            saved_faces.push(SavedFace {
                face: f,
                verts: fverts,
                edges: fedges,
                face_vals: mesh.face_values(f),
                placed,
                normal: mesh.face_normal(f).normalize_or_zero(),
            });
        }
    }

    // Create one cut vertex per (bevelled vertex, incident edge).
    let mut cut_vert: HashMap<(VertId, EdgeId), VertId> = HashMap::new();
    let mut vert_cap_pairs: HashMap<VertId, Vec<(VertId, VertId)>> = HashMap::new();
    let mut stale_edges: Vec<EdgeId> = Vec::new();
    for &v in &valid_verts {
        let pv = mesh.position(v).unwrap();
        for e in mesh.vert_edges(v) {
            stale_edges.push(e);
            let Some(other) = mesh.edge_other_vert(e, v) else {
                continue;
            };
            let Some(po) = mesh.position(other) else {
                continue;
            };
            let dir = (po - pv).normalize_or_zero();
            let t = eff_width / pv.distance(po);
            let nv = mesh.add_vert_from(pv + dir * eff_width, &[(v, 1.0 - t), (other, t)]);
            cut_vert.insert((v, e), nv);
            out.verts.push(nv);
        }
    }

    // Record cyclic cap edges around each bevelled vertex from its original
    // incident face corners: in face `f`, corner `v` has incoming edge `e_in`
    // and outgoing edge `e_out`, so reversing `cut(v, e_in) -> cut(v, e_out)`
    // walks the cap boundary with consistent outward winding.
    for sf in &saved_faces {
        let n = sf.verts.len();
        for i in 0..n {
            let v = sf.verts[i];
            if !valid_set.contains(&v) {
                continue;
            }
            let e_in = sf.edges[(i + n - 1) % n];
            let e_out = sf.edges[i];
            if let (Some(&c_in), Some(&c_out)) =
                (cut_vert.get(&(v, e_in)), cut_vert.get(&(v, e_out)))
            {
                vert_cap_pairs.entry(v).or_default().push((c_out, c_in));
            }
        }
    }

    // What is left of each edge is a new one between its cuts, and has its
    // crease and seam.
    stale_edges.sort_unstable_by_key(|e| e.index());
    stale_edges.dedup();
    let shortened: Vec<([VertId; 2], ElementValues)> = stale_edges
        .iter()
        .filter_map(|&e| {
            let ends = mesh.edge_verts(e)?;
            Some((
                ends.map(|v| cut_vert.get(&(v, e)).copied().unwrap_or(v)),
                mesh.edge_values(e),
            ))
        })
        .collect();

    // Remove the original touched faces, stale wire edges, and old vertices.
    for sf in &saved_faces {
        mesh.remove_face(sf.face);
    }
    for e in stale_edges {
        if mesh.edge(e).is_some() && mesh.is_wire_edge(e) {
            mesh.remove_edge(e);
        }
    }
    for &v in &valid_verts {
        if mesh.vert(v).is_some() && mesh.vert_faces(v).is_empty() {
            mesh.remove_vert(v);
        }
    }

    // Rebuild trimmed original faces with barycentrically interpolated corner UVs.
    for sf in &saved_faces {
        let n = sf.verts.len();
        let mut new_ring: Vec<VertId> = Vec::with_capacity(n + 2);
        for i in 0..n {
            let v = sf.verts[i];
            if valid_set.contains(&v) {
                let prev_i = (i + n - 1) % n;
                let e_in = sf.edges[prev_i];
                let e_out = sf.edges[i];
                new_ring.push(cut_vert[&(v, e_in)]);
                new_ring.push(cut_vert[&(v, e_out)]);
            } else {
                new_ring.push(v);
            }
        }
        if new_ring.len() >= 3 {
            let corners: Vec<(VertId, ElementValues)> = new_ring
                .iter()
                .map(|&rv| {
                    let vals = mesh
                        .position(rv)
                        .map(|p| super::values_inside(&sf.placed, sf.normal, p))
                        .unwrap_or_default();
                    (rv, vals)
                })
                .collect();
            let nf = mesh.add_face(&new_ring)?;
            mesh.set_face_values(nf, &sf.face_vals);
            mesh.set_face_corner_values(nf, &corners);
        }
    }

    for (ends, values) in &shortened {
        mesh.set_chain_values(ends, values);
    }

    // Build cap polygon for each bevelled vertex by chaining directed pairs.
    for &v in &valid_verts {
        let Some(pairs) = vert_cap_pairs.get(&v) else {
            continue;
        };
        if pairs.len() < 3 {
            continue;
        }
        let mut next_map: HashMap<VertId, VertId> = HashMap::with_capacity(pairs.len());
        for &(a, b) in pairs {
            next_map.insert(a, b);
        }
        let start = pairs[0].0;
        let mut ring = Vec::with_capacity(pairs.len());
        let mut cur = start;
        for _ in 0..pairs.len() {
            ring.push(cur);
            match next_map.get(&cur) {
                Some(&nxt) if nxt != start => cur = nxt,
                _ => break,
            }
        }
        if ring.len() < 3 {
            continue;
        }
        // Wound as it stands: against the faces around it, by the pairs. Its
        // own shape says nothing — the first three points of a cap over a
        // saddle or a dent turn either way.
        let cap = mesh.add_face(&ring)?;
        out.caps.push(cap);
        out.faces.push(cap);
    }

    let caps = out.caps.clone();
    for f in &caps {
        mesh.carry_from_neighbours(*f, &caps);
    }

    mesh.select_none();
    for &f in &out.faces {
        mesh.set_face_selected(f, true);
    }
    mesh.flush_selection(SelectMode::Face);
    Ok(out)
}

/// The points strictly between `from` and `to` on a round profile about
/// `corner`, for `segments` strips.
///
/// `from - corner` and `to - corner` are the two offsets the bevel made, one
/// in each face; the curve leaves `from` heading back along the first and
/// arrives at `to` along the second, so it meets both faces tangentially. On
/// a square corner with equal offsets it is a quarter circle; on any other it
/// is the same quarter circle carried by the affine map that takes the axes
/// to the two offsets, which keeps both tangencies.
///
/// `corner` is the original vertex moved along whatever edges the two ends
/// share: nothing for a single edge's wall, the bevelled edge itself where its
/// neighbours are bevelled too, as on a cube bevelled all round. It depends
/// only on the two ends, which is what lets two walls ending on the same pair
/// agree on the curve between them.
fn arc(corner: Vec3, from: Vec3, to: Vec3, segments: u32) -> Vec<Vec3> {
    let (u, v) = (from - corner, to - corner);
    (1..segments)
        .map(|i| {
            let t = std::f32::consts::FRAC_PI_2 * i as f32 / segments as f32;
            corner + u * (1.0 - t.sin()) + v * (1.0 - t.cos())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn cube() -> BMesh {
        BMesh::from_mesh_data(&primitives::cube(2.0))
    }

    /// Every edge has two faces, i.e. the solid is still closed.
    fn watertight(mesh: &BMesh) -> bool {
        mesh.edge_ids().all(|e| mesh.edge_face_count(e) == 2)
    }

    fn euler(mesh: &BMesh) -> i64 {
        mesh.num_verts() as i64 - mesh.num_edges() as i64 + mesh.num_faces() as i64
    }

    #[test]
    fn every_face_after_a_bevel_keeps_the_uvs_material_and_shading() {
        // One edge, and every edge (with caps at the corners), flat and round.
        for (all, segments) in [(false, 1), (false, 3), (true, 1), (true, 2), (true, 3)] {
            let mut m = cube();
            crate::edit::carried::paint(&mut m);
            let edges: Vec<EdgeId> = if all {
                m.edge_ids().collect()
            } else {
                m.edge_ids().take(1).collect()
            };
            bevel_edges_segments(&mut m, &edges, 0.2, segments).unwrap();
            let faces: Vec<FaceId> = m.face_ids().collect();
            crate::edit::carried::assert_kept(&m, &faces);
        }
    }

    #[test]
    fn bevelling_one_edge_chamfers_it() {
        // A plane cut across one edge. The two faces along it keep four corners;
        // the face at each *end* opens from a corner into an edge, becoming a
        // pentagon — that is the third rule, and the case that tears the mesh if
        // it is missed.
        let mut m = cube();
        let e = m.edge_ids().next().unwrap();
        let out = bevel_edges(&mut m, &[e], 0.3).unwrap();
        m.assert_valid();

        assert_eq!(out.skipped, 0);
        assert!(!out.clamped);
        assert_eq!(out.faces.len(), 1, "one edge, one quad");
        assert!(out.caps.is_empty(), "a single chamfer leaves no hole");
        assert_eq!(m.num_faces(), 7, "six faces plus the chamfer");
        assert_eq!(m.num_verts(), 10, "each end became two points");
        assert_eq!(m.num_edges(), 15);
        assert!(watertight(&m));
        assert_eq!(euler(&m), 2);

        let pentagons = m
            .face_ids()
            .filter(|f| m.face(*f).unwrap().len() == 5)
            .count();
        assert_eq!(pentagons, 2, "the face at each end opened up");
    }

    #[test]
    fn the_new_quad_sits_where_the_edge_was_and_faces_outward() {
        // A reversed chamfer still draws and still validates; it is lit from
        // inside, which the user reports as a shading bug.
        let mut m = cube();
        let e = m.edge_ids().next().unwrap();
        let [a, b] = m.edge_verts(e).unwrap();
        let midpoint = (m.position(a).unwrap() + m.position(b).unwrap()) * 0.5;

        let out = bevel_edges(&mut m, &[e], 0.3).unwrap();
        let ring: Vec<Vec3> = m
            .face_verts(out.faces[0])
            .iter()
            .filter_map(|v| m.position(*v))
            .collect();
        let centre: Vec3 = ring.iter().copied().sum::<Vec3>() / ring.len() as f32;
        assert!(
            (centre - midpoint).length() < 0.4,
            "the quad centre {centre:?} is nowhere near the old edge at {midpoint:?}"
        );
        let normal = m.face_normal(out.faces[0]).normalize_or_zero();
        assert!(
            normal.dot(centre) > 0.0,
            "the quad at {centre:?} faces {normal:?}, which is inward"
        );
    }

    #[test]
    fn bevelling_every_edge_of_a_cube_keeps_the_faces_square() {
        // The case that decides whether the first rule is right. Both of each
        // original face's edges at every corner are bevelled, so each corner
        // insets on both sides into *one* point — and the faces stay quads. Get
        // that wrong and they come out as octagons, with twice the vertices and
        // a hexagonal cap on every corner.
        let mut m = cube();
        let all: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges(&mut m, &all, 0.25).unwrap();
        m.assert_valid();

        assert_eq!(out.faces.len(), 12, "one quad per edge");
        assert_eq!(out.caps.len(), 8, "one cap per corner");
        assert_eq!(m.num_verts(), 24, "three per original corner");
        assert_eq!(m.num_faces(), 6 + 12 + 8);
        assert_eq!(m.num_edges(), 48);
        assert!(watertight(&m));
        assert_eq!(euler(&m), 2);

        let quads = m
            .face_ids()
            .filter(|f| m.face(*f).unwrap().len() == 4)
            .count();
        let triangles = m
            .face_ids()
            .filter(|f| m.face(*f).unwrap().len() == 3)
            .count();
        assert_eq!(quads, 18, "six originals and twelve chamfers");
        assert_eq!(triangles, 8, "the corner caps");
    }

    #[test]
    fn a_chamfered_cube_is_convex() {
        // The strongest cheap check that nothing folded: every face of a convex
        // solid faces away from its centre.
        let mut m = cube();
        let all: Vec<EdgeId> = m.edge_ids().collect();
        bevel_edges(&mut m, &all, 0.25).unwrap();

        for f in m.face_ids() {
            let ring: Vec<Vec3> = m
                .face_verts(f)
                .iter()
                .filter_map(|v| m.position(*v))
                .collect();
            let mid: Vec3 = ring.iter().copied().sum::<Vec3>() / ring.len() as f32;
            assert!(
                m.face_normal(f)
                    .normalize_or_zero()
                    .dot(mid.normalize_or_zero())
                    > 0.5,
                "a face at {mid:?} is turned the wrong way"
            );
        }
    }

    #[test]
    fn bevelling_a_ring_of_parallel_edges_needs_no_caps() {
        // The third rule again, from the other side. The cube's top face has
        // neither of its own edges bevelled at any corner, yet every corner is
        // touched — so it opens from a quad into an octagon, and the two points
        // it opens into are the ones its neighbours already arrived at.
        let mut m = cube();
        let waist: Vec<EdgeId> = m
            .edge_ids()
            .filter(|&e| {
                let [a, b] = m.edge_verts(e).unwrap();
                let (pa, pb) = (m.position(a).unwrap(), m.position(b).unwrap());
                (pa.z - pb.z).abs() > 1.0
            })
            .collect();
        assert_eq!(waist.len(), 4, "the four vertical edges");

        let out = bevel_edges(&mut m, &waist, 0.3).unwrap();
        m.assert_valid();

        assert_eq!(out.faces.len(), 4);
        assert!(out.caps.is_empty(), "two points leave no hole to cap");
        assert_eq!(m.num_faces(), 10, "six plus four");
        assert_eq!(m.num_verts(), 16, "two per original corner");
        assert!(watertight(&m));
        assert_eq!(euler(&m), 2);

        let octagons = m
            .face_ids()
            .filter(|f| m.face(*f).unwrap().len() == 8)
            .count();
        assert_eq!(octagons, 2, "the top and bottom opened at all four corners");
    }

    #[test]
    fn too_wide_a_bevel_is_clamped_rather_than_folded() {
        let mut m = cube();
        let all: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges(&mut m, &all, 50.0).unwrap();
        m.assert_valid();

        assert!(out.clamped);
        for f in m.face_ids() {
            assert!(
                m.face_normal(f).length() > 1e-9,
                "a bevel produced a zero-area face"
            );
        }
        assert_eq!(m.to_mesh_data().validate(), Vec::new());
    }

    /// A bevel goes as far as the edges it slides along allow: on a two-unit
    /// cube, nearly half an edge with every edge bevelled, nearly a whole one
    /// with one edge — not a quarter of the shortest edge anywhere near.
    #[test]
    fn a_bevel_goes_as_far_as_the_edges_it_slides_along_allow() {
        let mut m = cube();
        let all: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges(&mut m, &all, 0.9).unwrap();
        m.assert_valid();
        assert!(!out.clamped, "0.9 of a 2-unit cube's edges fits");
        assert_eq!(m.to_mesh_data().validate(), Vec::new());
        let mut m = cube();
        let one = m.edge_ids().next().unwrap();
        let out = bevel_edges(&mut m, &[one], 1.8).unwrap();
        m.assert_valid();
        assert!(!out.clamped, "one edge slides along edges two long");
        assert!(watertight(&m));
        let mut m = cube();
        let out = bevel_edges(&mut m, &[one], 2.5).unwrap();
        m.assert_valid();
        assert!(out.clamped, "past the length of the edge it slides along");
    }

    #[test]
    fn the_width_is_the_same_everywhere() {
        // Clamping per edge would keep the bevel legal and make it visibly
        // uneven, which reads as a bug rather than as a limit.
        let mut m = cube();
        for v in m.vert_ids().collect::<Vec<_>>() {
            let p = m.position(v).unwrap();
            m.set_position(v, Vec3::new(p.x, p.y, p.z * 0.15));
        }
        let all: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges(&mut m, &all, 0.5).unwrap();
        m.assert_valid();
        assert!(out.clamped, "the short edges must set the limit");

        let widths: Vec<f32> = out
            .faces
            .iter()
            .map(|f| {
                let ring: Vec<Vec3> = m
                    .face_verts(*f)
                    .iter()
                    .filter_map(|v| m.position(*v))
                    .collect();
                (ring[0] - ring[ring.len() - 1]).length()
            })
            .collect();
        let first = widths[0];
        for w in &widths {
            assert!((w - first).abs() < 1e-4, "the bevel is uneven: {widths:?}");
        }
    }

    #[test]
    fn a_boundary_edge_is_skipped_and_counted() {
        // A bevel needs two faces to put the quad between. Doing something else
        // silently would be worse than doing nothing.
        let mut m = BMesh::from_mesh_data(&primitives::plane(2.0));
        let all: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges(&mut m, &all, 0.2).unwrap();
        assert_eq!(out.skipped, 4);
        assert!(out.faces.is_empty());
        assert_eq!(m.num_faces(), 1, "nothing was changed");
        m.assert_valid();
    }

    #[test]
    fn a_non_manifold_edge_is_skipped() {
        let mut m = BMesh::from_mesh_data(&primitives::grid(4.0, 2, 1));
        let shared = m.edge_ids().find(|&e| m.edge_face_count(e) == 2).unwrap();
        let [a, b] = m.edge_verts(shared).unwrap();
        let c = m.add_vert(Vec3::new(0.0, 0.0, 2.0));
        let d = m.add_vert(Vec3::new(1.0, 0.0, 2.0));
        m.add_face(&[a, b, d, c]).unwrap();
        assert_eq!(m.edge_face_count(shared), 3);

        let out = bevel_edges(&mut m, &[shared], 0.2).unwrap();
        assert_eq!(out.skipped, 1);
        assert!(out.faces.is_empty());
        m.assert_valid();
    }

    #[test]
    fn a_zero_or_negative_width_is_a_no_op() {
        let mut m = cube();
        let all: Vec<EdgeId> = m.edge_ids().collect();
        let before = (m.num_verts(), m.num_edges(), m.num_faces());
        assert_eq!(bevel_edges(&mut m, &all, 0.0).unwrap(), Bevel::default());
        assert_eq!(bevel_edges(&mut m, &all, -1.0).unwrap(), Bevel::default());
        assert_eq!(bevel_edges(&mut m, &[], 0.3).unwrap(), Bevel::default());
        assert_eq!((m.num_verts(), m.num_edges(), m.num_faces()), before);
        m.assert_valid();
    }

    #[test]
    fn the_new_faces_are_what_ends_up_selected() {
        let mut m = cube();
        let all: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges(&mut m, &all, 0.25).unwrap();
        let mut selected = m.selected_faces();
        let mut expected: Vec<FaceId> = out.faces.iter().chain(&out.caps).copied().collect();
        selected.sort_unstable();
        expected.sort_unstable();
        assert_eq!(selected, expected);
    }

    #[test]
    fn bevelling_the_selection_goes_through_the_same_path() {
        let mut m = cube();
        m.select_none();
        let e = m.edge_ids().next().unwrap();
        m.set_edge_selected(e, true);
        m.flush_selection(SelectMode::Edge);

        let out = bevel_selected(&mut m, 0.3).unwrap();
        assert_eq!(out.faces.len(), 1);
        m.assert_valid();
    }

    #[test]
    fn every_primitive_survives_an_aggressive_bevel() {
        // The clamp is what makes this safe without knowing the scale of the
        // geometry. What must not happen is a degenerate face or an invalid
        // mesh; the shape itself is allowed to look extreme.
        for mesh in [
            primitives::cube(2.0),
            primitives::grid(4.0, 3, 3),
            primitives::uv_sphere(1.0, 10, 5),
            primitives::ico_sphere(1.0, 1),
            primitives::cylinder(1.0, 2.0, 7),
            primitives::cone(1.0, 2.0, 6),
            primitives::torus(1.0, 0.4, 8, 6),
        ] {
            let mut m = BMesh::from_mesh_data(&mesh);
            let interior: Vec<EdgeId> = m
                .edge_ids()
                .filter(|&e| m.edge_face_count(e) == 2)
                .collect();
            let out = bevel_edges(&mut m, &interior, 100.0).unwrap();
            m.assert_valid();
            let _ = out;
            for f in m.face_ids() {
                assert!(
                    m.face_normal(f).length() > 1e-12,
                    "a bevel produced a zero-area face"
                );
            }
            assert_eq!(m.to_mesh_data().validate(), Vec::new());
        }
    }

    #[test]
    fn a_bevelled_mesh_still_bakes_to_storage_form() {
        let mut m = cube();
        let all: Vec<EdgeId> = m.edge_ids().collect();
        bevel_edges(&mut m, &all, 0.3).unwrap();
        assert_eq!(m.to_mesh_data().validate(), Vec::new());
    }

    /// Every new strip faces away from the cube's centre.
    fn strips_face_out(mesh: &BMesh, faces: &[FaceId]) -> bool {
        faces.iter().all(|f| {
            let ring: Vec<Vec3> = mesh
                .face_verts(*f)
                .iter()
                .filter_map(|v| mesh.position(*v))
                .collect();
            let centre: Vec3 = ring.iter().copied().sum::<Vec3>() / ring.len() as f32;
            mesh.face_normal(*f).dot(centre) > 0.0
        })
    }

    #[test]
    fn segments_round_one_edge_into_a_quarter_cylinder() {
        let mut m = cube();
        let e = m.edge_ids().next().unwrap();
        let [a, b] = m.edge_verts(e).unwrap();
        let (pa, pb) = (m.position(a).unwrap(), m.position(b).unwrap());
        let out = bevel_edges_segments(&mut m, &[e], 0.4, 4).unwrap();
        m.assert_valid();
        assert!(!out.clamped);
        assert_eq!(out.faces.len(), 4, "four strips");
        assert!(watertight(&m));
        assert_eq!(euler(&m), 2);
        assert!(strips_face_out(&m, &out.faces));

        // Every point on the round lies half a width from the axis the round
        // turns about: the old edge moved in by the width along both faces.
        let along = (pb - pa).normalize();
        let inward = -(pa + pb) * 0.5;
        let inward = (inward - along * inward.dot(along)).normalize();
        let axis_point = pa + inward * (0.4 * std::f32::consts::SQRT_2);
        for v in out.verts.iter().filter_map(|v| m.position(*v)) {
            let d = v - axis_point;
            let radial = (d - along * d.dot(along)).length();
            assert!(
                (radial - 0.4).abs() < 1e-4,
                "{v:?} is {radial} from the axis"
            );
        }
    }

    #[test]
    fn a_lone_round_edge_ends_flat() {
        // The faces it ends at go along the round and stay as flat as they
        // were: nothing is put between the two, and nothing stands out.
        for segments in 2..7 {
            let mut m = cube();
            let e = m.edge_ids().next().unwrap();
            let out = bevel_edges_segments(&mut m, &[e], 0.5, segments).unwrap();
            m.assert_valid();
            assert!(watertight(&m));
            assert!(out.caps.is_empty(), "{segments}");
            assert_eq!(m.num_faces(), 6 + segments as usize);
            let reach = m.vert_ids().filter_map(|v| m.position(v));
            let reach = reach.map(|p| p.abs().max_element()).fold(0.0, f32::max);
            assert!(reach < 1.0 + 1e-6, "{segments}: out to {reach}");
        }
        // With the top cut from the corner that the edge comes up to: there
        // is something between, and it is flat.
        let points = primitives::cube(2.0).positions().to_vec();
        let at = |x: f32, y: f32, z: f32| {
            let corner = Vec3::new(x, y, z);
            points.iter().position(|p| *p == corner).unwrap() as u32
        };
        let ring = |ring: &[[f32; 3]]| ring.iter().map(|[x, y, z]| at(*x, *y, *z)).collect();
        let (i, o) = (-1.0, 1.0);
        let faces: [Vec<u32>; 7] = [
            ring(&[[i, i, o], [o, i, o], [o, o, o]]),
            ring(&[[i, i, o], [o, o, o], [i, o, o]]),
            ring(&[[i, i, i], [i, o, i], [o, o, i], [o, i, i]]),
            ring(&[[i, i, i], [o, i, i], [o, i, o], [i, i, o]]),
            ring(&[[o, i, i], [o, o, i], [o, o, o], [o, i, o]]),
            ring(&[[o, o, i], [i, o, i], [i, o, o], [o, o, o]]),
            ring(&[[i, o, i], [i, i, i], [i, i, o], [i, o, o]]),
        ];
        for segments in 2..7 {
            let mut m = BMesh::from_mesh_data(&crate::MeshData::from_faces(points.clone(), &faces));
            let up = m.edge_ids().find(|e| {
                let ends = m.edge_verts(*e).unwrap().map(|v| m.position(v).unwrap());
                ends.iter().all(|p| p.x == 1.0 && p.y == 1.0)
            });
            bevel_edges_segments(&mut m, &[up.unwrap()], 0.5, segments).unwrap();
            m.assert_valid();
            assert!(watertight(&m));
            assert_eq!(euler(&m), 2);
            let high = m.vert_ids().filter_map(|v| m.position(v)).map(|p| p.z);
            let high = high.fold(0.0, f32::max);
            assert!(high < 1.0 + 1e-6, "{segments}: up to {high}");
        }
    }

    #[test]
    fn segments_round_every_edge_of_a_cube_and_close_the_corners() {
        let mut m = cube();
        let edges: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges_segments(&mut m, &edges, 0.3, 3).unwrap();
        m.assert_valid();
        assert_eq!(out.faces.len(), 12 * 3);
        // Each corner: three arcs of three strips meet, nine points round a
        // fan of nine triangles bent onto the sphere.
        assert_eq!(out.caps.len(), 8 * 9, "a fan on every corner");
        for f in &out.caps {
            for v in m.face_verts(*f) {
                let p = m.position(v).unwrap();
                let centre = p.signum() * (1.0 - 0.3);
                assert!(
                    ((p - centre).length() - 0.3).abs() < 0.02,
                    "{p:?} is off the round"
                );
            }
        }
        assert!(watertight(&m), "a corner was left open");
        assert_eq!(euler(&m), 2);
        assert!(strips_face_out(&m, &out.faces));
    }

    #[test]
    fn an_even_count_of_segments_caps_each_corner_with_a_grid_of_quads() {
        let mut m = cube();
        let edges: Vec<EdgeId> = m.edge_ids().collect();
        let out = bevel_edges_segments(&mut m, &edges, 0.3, 4).unwrap();
        m.assert_valid();
        // Three pieces of two by two at each corner.
        assert_eq!(out.caps.len(), 8 * 12);
        assert!(
            out.caps.iter().all(|f| m.face_verts(*f).len() == 4),
            "the caps are not all quads"
        );
        assert!(watertight(&m), "a corner was left open");
        assert_eq!(euler(&m), 2);
        for f in &out.caps {
            let ring: Vec<Vec3> = m
                .face_verts(*f)
                .iter()
                .filter_map(|v| m.position(*v))
                .collect();
            for p in &ring {
                let centre = p.signum() * (1.0 - 0.3);
                assert!(
                    ((*p - centre).length() - 0.3).abs() < 0.02,
                    "{p:?} is off the round"
                );
            }
            // And facing out of the cube.
            let mid: Vec3 = ring.iter().copied().sum::<Vec3>() / 4.0;
            assert!(m.face_normal(*f).dot(mid) > 0.0, "a cap quad faces in");
        }
    }

    #[test]
    fn segments_round_a_rim_with_the_walls_meeting_at_its_corners() {
        // The top four edges, as on a table top: at each corner two rounded
        // walls turn together, and must share their profile rather than leave
        // a sliver between them.
        let mut m = cube();
        let top: Vec<EdgeId> = m
            .edge_ids()
            .filter(|e| {
                let [a, b] = m.edge_verts(*e).unwrap();
                m.position(a).unwrap().z > 0.5 && m.position(b).unwrap().z > 0.5
            })
            .collect();
        assert_eq!(top.len(), 4);
        let out = bevel_edges_segments(&mut m, &top, 0.4, 5).unwrap();
        m.assert_valid();
        assert_eq!(out.faces.len(), 4 * 5);
        assert!(
            out.caps.is_empty(),
            "the walls meet; nothing is left to cap"
        );
        assert!(watertight(&m));
        assert_eq!(euler(&m), 2);
        assert!(strips_face_out(&m, &out.faces));
    }

    #[test]
    fn vertex_bevel_cuts_one_corner_and_all_corners_watertight() {
        // Single corner of a cube becomes a watertight triangle cap + 3 pentagons.
        let mut one = cube();
        let v0 = one.vert_ids().next().unwrap();
        let out = bevel_verts(&mut one, &[v0], 0.3).unwrap();
        one.assert_valid();
        assert_eq!(out.caps.len(), 1);
        assert_eq!(one.num_verts(), 10);
        assert_eq!(one.num_faces(), 7);
        assert!(watertight(&one));
        assert_eq!(euler(&one), 2);
        let cap_mid: Vec3 = one
            .face_verts(out.caps[0])
            .iter()
            .filter_map(|v| one.position(*v))
            .sum::<Vec3>()
            / 3.0;
        assert!(one.face_normal(out.caps[0]).dot(cap_mid) > 0.0);

        // All 8 corners become a watertight truncated cube (6 octagons + 8 triangles).
        let mut all = cube();
        let verts: Vec<VertId> = all.vert_ids().collect();
        let out_all = bevel_verts(&mut all, &verts, 0.3).unwrap();
        all.assert_valid();
        assert_eq!(out_all.caps.len(), 8);
        assert_eq!(all.num_verts(), 24);
        assert_eq!(all.num_faces(), 14);
        assert!(watertight(&all));
        assert_eq!(euler(&all), 2);
    }

    /// An L standing on the ground, one unit high, its inward corner at (1, 1).
    fn ell() -> BMesh {
        let outline = [
            (0.0, 0.0),
            (2.0, 0.0),
            (2.0, 1.0),
            (1.0, 1.0),
            (1.0, 2.0),
            (0.0, 2.0),
        ];
        let points = [0.0, 1.0]
            .iter()
            .flat_map(|z| outline.iter().map(|(x, y)| Vec3::new(*x, *y, *z)))
            .collect();
        let mut faces = vec![vec![5, 4, 3, 2, 1, 0], vec![6, 7, 8, 9, 10, 11]];
        for i in 0..6 {
            let j = (i + 1) % 6;
            faces.push(vec![i, j, j + 6, i + 6]);
        }
        BMesh::from_mesh_data(&crate::MeshData::from_faces(points, &faces))
    }

    /// The edges along the top of a mesh whose highest point is at `z`.
    fn rim(m: &BMesh, z: f32) -> Vec<EdgeId> {
        m.edge_ids()
            .filter(|e| {
                let ends = m.edge_verts(*e).unwrap();
                ends.iter()
                    .all(|v| (m.position(*v).unwrap().z - z).abs() < 1e-5)
            })
            .collect()
    }

    #[test]
    fn an_inward_corner_is_set_in_by_the_width_like_the_rest() {
        let mut m = ell();
        let edges = rim(&m, 1.0);
        assert_eq!(edges.len(), 6);
        let out = bevel_edges(&mut m, &edges, 0.1).unwrap();
        m.assert_valid();
        assert!(!out.clamped);
        assert!(watertight(&m));
        let top: Vec<Vec3> = m
            .verts()
            .map(|(_, v)| v.co)
            .filter(|p| (p.z - 1.0).abs() < 1e-5)
            .collect();
        assert_eq!(top.len(), 6);
        for (x, y) in [
            (0.1, 0.1),
            (1.9, 0.1),
            (1.9, 0.9),
            (0.9, 0.9),
            (0.9, 1.9),
            (0.1, 1.9),
        ] {
            let want = Vec3::new(x, y, 1.0);
            assert!(
                top.iter().any(|p| p.distance(want) < 1e-4),
                "nothing at {want}: {top:?}"
            );
        }
    }

    #[test]
    fn a_round_rim_is_chamfered_by_the_whole_width() {
        // The rim's corners are nearly straight: moved the width along the
        // two edges' sum, they went in by next to nothing.
        for n in [8, 32, 96] {
            let mut m = BMesh::from_mesh_data(&primitives::cylinder(1.0, 2.0, n));
            let edges = rim(&m, 1.0);
            assert_eq!(edges.len(), n as usize);
            let out = bevel_edges(&mut m, &edges, 0.2).unwrap();
            m.assert_valid();
            assert!(!out.clamped, "{n} sides");
            assert!(watertight(&m));
            let apothem = (std::f32::consts::PI / n as f32).cos();
            let want = (apothem - 0.2) / apothem;
            for (_, v) in m.verts() {
                if (v.co.z - 1.0).abs() < 1e-5 {
                    let r = v.co.truncate().length();
                    assert!((r - want).abs() < 1e-3, "{n} sides: {r}, not {want}");
                }
            }
        }
    }

    #[test]
    fn the_cap_of_a_vertex_on_a_saddle_is_wound_with_its_neighbours() {
        // At the L's inward corner the faces round the vertex do not all look
        // the way it points, which the cap was turned by.
        let mut m = ell();
        for v in m.vert_ids().collect::<Vec<_>>() {
            let p = m.position(v).unwrap();
            if (p.x - 1.0).abs() < 1e-5 && (p.y - 1.0).abs() < 1e-5 {
                bevel_verts(&mut m, &[v], 0.2).unwrap();
            }
        }
        m.assert_valid();
        assert_eq!(m.num_faces(), 10, "both corners cut");
        for e in m.edge_ids() {
            let loops = m.edge_loops(e);
            assert_eq!(loops.len(), 2);
            assert_ne!(m.loop_vert(loops[0]), m.loop_vert(loops[1]));
        }
    }
}
