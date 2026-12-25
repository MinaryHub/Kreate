//! Faces into triangles, triangles into quads, and a face into a fan about a
//! point in its middle: what a modeller tidies an imported or scanned mesh
//! with. UVs, colours, material and smoothing go along.

use kreate_math::Vec3;

use crate::arena::{ArenaIndex, EdgeId, FaceId, VertId};
use crate::attribute::{names, ElementValues};
use crate::bmesh::{BMesh, BmError};
use crate::tessellate::triangulate_polygon;
use crate::Domain;

/// A face's points, or `None` when one is missing.
fn points(mesh: &BMesh, ring: &[VertId]) -> Option<Vec<Vec3>> {
    ring.iter().map(|v| mesh.position(*v)).collect()
}

/// Cuts each face of more than three corners into triangles, the way it is
/// drawn. Returns the triangles made.
pub fn triangulate_faces(mesh: &mut BMesh, faces: &[FaceId]) -> Result<Vec<FaceId>, BmError> {
    let mut out = Vec::new();
    for &face in faces {
        let ring = mesh.face_verts(face);
        if ring.len() < 4 {
            continue;
        }
        let Some(points) = points(mesh, &ring) else {
            continue;
        };
        let mut tris = Vec::new();
        // One with no area has no triangles: it is left as it is.
        if triangulate_polygon(&points, &mut tris) == 0 {
            continue;
        }
        let values = mesh.face_values(face);
        let corners = mesh.face_corner_values(face);
        mesh.remove_face(face);
        for t in tris {
            let made = mesh.add_face(&t.map(|i| ring[i as usize]))?;
            mesh.set_face_values(made, &values);
            mesh.set_face_corner_values(made, &corners);
            out.push(made);
        }
    }
    Ok(out)
}

/// Replaces each face with a fan of triangles about a point in its middle,
/// raised by `offset` along the face's normal. Returns the triangles made.
pub fn poke_faces(mesh: &mut BMesh, faces: &[FaceId], offset: f32) -> Result<Vec<FaceId>, BmError> {
    let mut out = Vec::new();
    for &face in faces {
        let ring = mesh.face_verts(face);
        let n = ring.len();
        let Some(points) = points(mesh, &ring).filter(|p| p.len() >= 3) else {
            continue;
        };
        let middle = points.iter().sum::<Vec3>() / n as f32;
        let normal = mesh.face_normal(face).normalize_or_zero();
        let values = mesh.face_values(face);
        let corners = mesh.face_corner_values(face);
        let parts: Vec<(&ElementValues, f32)> = corners.iter().map(|(_, v)| (v, 1.0)).collect();
        let centre = ElementValues::blend(&parts);
        mesh.remove_face(face);
        let around: Vec<(VertId, f32)> = ring.iter().map(|v| (*v, 1.0)).collect();
        let apex = mesh.add_vert_from(middle + normal * offset, &around);
        for i in 0..n {
            let made = mesh.add_face(&[ring[i], ring[(i + 1) % n], apex])?;
            mesh.set_face_values(made, &values);
            mesh.set_face_corner_values(made, &corners);
            if let Some(l) = mesh.face_loop_at(made, apex) {
                mesh.set_loop_values(l, &centre);
            }
            out.push(made);
        }
    }
    Ok(out)
}

/// Two triangles that could be one quad, and how far from square it is.
struct Pair {
    edge: EdgeId,
    faces: [FaceId; 2],
    quad: [VertId; 4],
    score: f32,
}

/// Joins triangles that share an edge into quads, the squarest first.
///
/// `flat` is how far the two may bend across the edge, and `square` how far
/// a corner of the quad may be from a right angle, both in radians. An edge
/// that means something — a seam, a sharp edge, one between two materials or
/// where the UVs are cut — stays. Returns the quads made.
pub fn join_triangles(
    mesh: &mut BMesh,
    faces: &[FaceId],
    flat: f32,
    square: f32,
) -> Result<Vec<FaceId>, BmError> {
    let mut wanted = vec![false; mesh.slot_count(Domain::Face)];
    for f in faces {
        if mesh.face(*f).is_some_and(|f| f.len() == 3) {
            wanted[f.index() as usize] = true;
        }
    }
    let marked = |name: &str, e: EdgeId| {
        mesh.attributes()
            .get_bool(name)
            .is_some_and(|m| m.get(e.index() as usize).copied().unwrap_or(false))
    };
    let mut pairs: Vec<Pair> = mesh
        .edge_ids()
        .filter(|e| !marked(names::SEAM, *e) && !marked(names::SHARP_EDGE, *e))
        .filter_map(|e| {
            let [a, b] = mesh.edge_faces(e)[..] else {
                return None;
            };
            if !wanted[a.index() as usize] || !wanted[b.index() as usize] {
                return None;
            }
            pair(mesh, e, a, b, flat, square)
        })
        .collect();
    pairs.sort_by(|a, b| a.score.total_cmp(&b.score));

    let mut out = Vec::new();
    for p in pairs {
        if !p.faces.iter().all(|f| wanted[f.index() as usize]) {
            continue;
        }
        for f in p.faces {
            wanted[f.index() as usize] = false;
        }
        let values = mesh.face_values(p.faces[0]);
        let mut corners = mesh.face_corner_values(p.faces[0]);
        corners.extend(mesh.face_corner_values(p.faces[1]));
        // Takes both faces with it.
        mesh.remove_edge(p.edge);
        let made = mesh.add_face(&p.quad)?;
        mesh.set_face_values(made, &values);
        mesh.set_face_corner_values(made, &corners);
        out.push(made);
    }
    Ok(out)
}

fn pair(mesh: &BMesh, edge: EdgeId, a: FaceId, b: FaceId, flat: f32, square: f32) -> Option<Pair> {
    // The first triangle from the shared edge on: u, v, then its own corner.
    let ends = mesh.edge_verts(edge)?;
    let from_edge = |f: FaceId| {
        let ring = mesh.face_verts(f);
        let apart = (0..3).find(|i| !ends.contains(&ring[*i]))?;
        Some((ring[(apart + 1) % 3], ring[(apart + 2) % 3], ring[apart]))
    };
    let (u, v, p) = from_edge(a)?;
    let (v2, u2, q) = from_edge(b)?;
    // Wound the same way, they pass their edge in opposite directions.
    if (u, v) != (u2, v2) || p == q || mesh.edge_between(p, q).is_some() {
        return None;
    }
    let (na, nb) = (
        mesh.face_normal(a).normalize_or_zero(),
        mesh.face_normal(b).normalize_or_zero(),
    );
    let bend = na.dot(nb).clamp(-1.0, 1.0).acos();
    if na == Vec3::ZERO || nb == Vec3::ZERO || bend > flat {
        return None;
    }
    if !same_surface(mesh, a, b, [u, v]) {
        return None;
    }
    let quad = [p, u, q, v];
    let at = points(mesh, &quad)?;
    let normal = na + nb;
    let mut worst = 0.0f32;
    let mut sum = 0.0;
    for i in 0..4 {
        let here = at[i];
        let to = (at[(i + 1) % 4] - here).normalize_or_zero();
        let back = (at[(i + 3) % 4] - here).normalize_or_zero();
        // A corner that turns the wrong way, or not at all.
        if to.cross(back).dot(normal) <= 1e-6 {
            return None;
        }
        let off = (to.dot(back).clamp(-1.0, 1.0).acos() - std::f32::consts::FRAC_PI_2).abs();
        worst = worst.max(off);
        sum += off;
    }
    (worst <= square).then_some(Pair {
        edge,
        faces: [a, b],
        quad,
        score: sum + bend,
    })
}

/// Whether two faces agree on material and smoothing, and on their UVs at
/// the two points they share.
fn same_surface(mesh: &BMesh, a: FaceId, b: FaceId, shared: [VertId; 2]) -> bool {
    let at = |f: FaceId| f.index() as usize;
    let layers = mesh.attributes();
    let material = layers
        .get_i32(names::MATERIAL_INDEX)
        .is_none_or(|m| m.get(at(a)) == m.get(at(b)));
    let smooth = layers
        .get_bool(names::SHADE_SMOOTH)
        .is_none_or(|m| m.get(at(a)) == m.get(at(b)));
    let uvs = layers.get_f32x2(names::UV).is_none_or(|uv| {
        shared.iter().all(|v| {
            let of = |f| {
                let l = mesh.face_loop_at(f, *v)?;
                uv.get(l.index() as usize).copied()
            };
            match (of(a), of(b)) {
                (Some(x), Some(y)) => (x - y).length_squared() < 1e-8,
                _ => true,
            }
        })
    });
    material && smooth && uvs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn all(m: &BMesh) -> Vec<FaceId> {
        m.face_ids().collect()
    }

    /// Every UV with the point it is at, in an order of its own.
    fn uvs(m: &BMesh) -> Vec<[i32; 5]> {
        let data = m.to_mesh_data();
        let uv = data.attributes().get_f32x2(names::UV).unwrap().to_vec();
        let mut out: Vec<[i32; 5]> = data
            .corner_verts()
            .iter()
            .zip(uv)
            .map(|(v, uv)| {
                let p = data.positions()[*v as usize];
                [p.x, p.y, p.z, uv.x, uv.y].map(|n| (n * 1000.0).round() as i32)
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    #[test]
    fn a_cube_goes_to_triangles_and_back() {
        let mut m = BMesh::from_mesh_data(&primitives::cube(2.0));
        let before = uvs(&m);
        let faces = all(&m);
        assert_eq!(triangulate_faces(&mut m, &faces).unwrap().len(), 12);
        m.assert_valid();
        assert_eq!((m.num_faces(), m.num_edges()), (12, 18));
        assert_eq!(uvs(&m), before);
        // Twice is once.
        let faces = all(&m);
        assert!(triangulate_faces(&mut m, &faces).unwrap().is_empty());

        let quads = join_triangles(&mut m, &faces, 0.7, 0.7).unwrap();
        m.assert_valid();
        assert_eq!(quads.len(), 6);
        assert_eq!((m.num_faces(), m.num_edges()), (6, 12));
        assert_eq!(uvs(&m), before);
    }

    #[test]
    fn triangles_across_a_seam_or_a_material_stay_apart() {
        for layer in [names::SEAM, names::SHARP_EDGE] {
            let mut m = BMesh::from_mesh_data(&primitives::plane(2.0));
            let faces = all(&m);
            triangulate_faces(&mut m, &faces).unwrap();
            let middle = m.edge_ids().find(|e| m.edge_face_count(*e) == 2).unwrap();
            let edges = m.slot_count(Domain::Edge);
            let layers = m.attributes_mut();
            layers.ensure(layer, Domain::Edge, crate::AttrType::Bool, edges);
            layers.make_mut_bool(layer).unwrap()[middle.index() as usize] = true;
            let faces = all(&m);
            assert!(join_triangles(&mut m, &faces, 0.7, 0.7).unwrap().is_empty());
        }
    }

    #[test]
    fn a_grid_of_triangles_becomes_the_grid_it_was() {
        let mut m = BMesh::from_mesh_data(&primitives::grid(2.0, 6, 6));
        let quads = m.num_faces();
        let faces = all(&m);
        triangulate_faces(&mut m, &faces).unwrap();
        let faces = all(&m);
        join_triangles(&mut m, &faces, 0.7, 0.7).unwrap();
        m.assert_valid();
        assert_eq!(m.num_faces(), quads);
        assert!(all(&m).iter().all(|f| m.face(*f).unwrap().len() == 4));
    }

    #[test]
    fn a_poked_cube_is_a_star() {
        let mut m = BMesh::from_mesh_data(&primitives::cube(2.0));
        let faces = all(&m);
        assert_eq!(poke_faces(&mut m, &faces, 0.5).unwrap().len(), 24);
        m.assert_valid();
        assert_eq!(m.num_verts(), 14);
        // Each face carries a pyramid half as high as the cube's half.
        let v = crate::measure::mass_properties(&m.to_mesh_data(), |p| p).volume;
        assert!((v - (8.0 + 6.0 * 4.0 * 0.5 / 3.0)).abs() < 1e-4, "{v}");
        let top = m.verts().map(|(_, v)| v.co.z).fold(f32::MIN, f32::max);
        assert_eq!(top, 1.5);
    }
}
