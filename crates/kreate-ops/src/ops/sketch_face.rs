//! Where a sketch on a face goes: the plane of a flat face of a part, its
//! axes square to the face's longest edge and turned the way the world's are,
//! and the outline of the face — and of any hole in it — to draw against, as
//! Fusion projects a face's edges into a sketch made on it.
//!
//! "The face" is what a person means by it, not one polygon: a flat top
//! that a boolean or an import left as many triangles is all of those
//! triangles that lie in its plane and touch one another.

use kreate_math::{DAffine3, DMat3, DQuat, DVec2, DVec3, Vec3};
use kreate_mesh::MeshData;

/// Faces meeting at no more than this cosine's angle — thirty-one degrees,
/// a twelve-sided cylinder's — are one curved surface, not two flat ones.
const SMOOTH: f64 = 0.857;

/// A sketch plane on a face, in the world.
#[derive(Clone, Debug)]
pub struct FaceFrame {
    pub origin: DVec3,
    /// The sketch's X, Y and normal as the columns of its turn.
    pub rotation: DQuat,
    /// The face's outline and its holes' outlines, in the sketch's plane,
    /// the outer one first.
    pub loops: Vec<Vec<DVec2>>,
}

/// The flat face of `mesh` (placed in the world by `to_world`) that `face` is
/// part of, as a sketch plane. Its origin is `at` brought onto the plane, or
/// the middle of the outline when `at` is `None`. An error for a face that is
/// not flat — a cylinder's side — which no flat sketch lies on.
pub fn face_frame(
    mesh: &MeshData,
    to_world: DAffine3,
    face: u32,
    at: Option<DVec3>,
) -> Result<FaceFrame, String> {
    if face >= mesh.num_faces() {
        return Err(format!("the mesh has no face {face}"));
    }
    let world: Vec<DVec3> = mesh
        .positions()
        .iter()
        .map(|p| to_world.transform_point3(p.as_dvec3()))
        .collect();
    let (lo, hi) = world.iter().fold(
        (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    let tol = (hi - lo).length().max(1e-9) * 1e-6;
    let newell = |f: u32| {
        let ring = mesh.face_verts(f);
        let mut n = DVec3::ZERO;
        for i in 0..ring.len() {
            let (p, q) = (
                world[ring[i] as usize],
                world[ring[(i + 1) % ring.len()] as usize],
            );
            n += p.cross(q);
        }
        n
    };
    let normal = newell(face).normalize_or_zero();
    if normal == DVec3::ZERO {
        return Err(format!("face {face} has no area"));
    }
    let seed = world[mesh.face_verts(face)[0] as usize];
    let on_plane = |f: u32| {
        mesh.face_verts(f)
            .iter()
            .all(|v| (world[*v as usize] - seed).dot(normal).abs() <= tol)
    };
    if !on_plane(face) {
        return Err(format!(
            "face {face} is not flat: a sketch goes on a flat face (put the 3D cursor on a curved one and sketch on the cursor's plane)"
        ));
    }
    // The faces in this plane that touch the one picked, across edges.
    let mut owner: std::collections::HashMap<(u32, u32), Vec<u32>> = Default::default();
    for f in 0..mesh.num_faces() {
        let r = mesh.face_verts(f);
        for i in 0..r.len() {
            let (a, b) = (r[i], r[(i + 1) % r.len()]);
            owner.entry((a.min(b), a.max(b))).or_default().push(f);
        }
    }
    let mut patch = vec![false; mesh.num_faces() as usize];
    let mut work = vec![face];
    patch[face as usize] = true;
    while let Some(f) = work.pop() {
        let r = mesh.face_verts(f);
        for i in 0..r.len() {
            let (a, b) = (r[i], r[(i + 1) % r.len()]);
            for g in &owner[&(a.min(b), a.max(b))] {
                if !patch[*g as usize]
                    && newell(*g).normalize_or_zero().dot(normal) > 1.0 - 1e-6
                    && on_plane(*g)
                {
                    patch[*g as usize] = true;
                    work.push(*g);
                }
            }
        }
    }
    // A facet of a curved surface — a cylinder's side cut into strips — is
    // flat by itself but meets its neighbours at a slight angle: a sketch
    // on it would be a sketch on one strip of a round wall.
    let curved = (0..mesh.num_faces())
        .filter(|f| patch[*f as usize])
        .any(|f| {
            let r = mesh.face_verts(f);
            (0..r.len()).any(|i| {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                owner[&(a.min(b), a.max(b))].iter().any(|g| {
                    !patch[*g as usize] && {
                        let c = newell(*g).normalize_or_zero().dot(normal);
                        c > SMOOTH && c < 1.0 - 1e-6
                    }
                })
            })
        });
    if curved {
        return Err(format!(
            "face {face} is part of a curved surface: a sketch goes on a flat face (put the 3D cursor on a curved one and sketch on the cursor's plane)"
        ));
    }
    // Its rim: the edges of the patch no other face of it shares, chained. In
    // the mesh's own order: from a map that has none, the drawing came out
    // another way round each time, and again when it was redone.
    let mut next: std::collections::BTreeMap<u32, u32> = Default::default();
    for f in (0..mesh.num_faces()).filter(|f| patch[*f as usize]) {
        let r = mesh.face_verts(f);
        for i in 0..r.len() {
            let (a, b) = (r[i], r[(i + 1) % r.len()]);
            let inner = owner[&(a.min(b), a.max(b))]
                .iter()
                .filter(|g| patch[**g as usize])
                .count()
                > 1;
            if !inner {
                next.insert(a, b);
            }
        }
    }
    let mut loops: Vec<Vec<u32>> = Vec::new();
    while let Some(&start) = next.keys().next() {
        let mut ring = vec![start];
        let mut at_v = start;
        while let Some(b) = next.remove(&at_v) {
            if b == start {
                break;
            }
            ring.push(b);
            at_v = b;
        }
        if ring.len() >= 3 {
            loops.push(ring);
        }
    }
    if loops.is_empty() {
        return Err("the face has no outline".into());
    }
    // The outer outline is the longest way round.
    let length = |l: &Vec<u32>| {
        (0..l.len())
            .map(|i| world[l[i] as usize].distance(world[l[(i + 1) % l.len()] as usize]))
            .sum::<f64>()
    };
    loops.sort_by(|a, b| length(b).total_cmp(&length(a)));
    // Square to the outline's longest edge, laid in the plane, and of the four
    // ways that leaves, X the one nearest to where a plain work plane has it:
    // on a floor the world's X, on a wall level, with Y up. A round outline
    // has no edge to go by.
    let outer = &loops[0];
    let (mut longest, mut around) = (DVec3::ZERO, 0.0);
    for i in 0..outer.len() {
        let d = world[outer[(i + 1) % outer.len()] as usize] - world[outer[i] as usize];
        let d = d - normal * d.dot(normal);
        around += d.length();
        if d.length() > longest.length() {
            longest = d;
        }
    }
    let plain = level(normal);
    let mut x = plain;
    if longest.length() * 11.0 > around {
        let along = longest.normalize_or(plain);
        let across = normal.cross(along);
        let nearer = |a: DVec3, b: DVec3| if b.dot(plain) > a.dot(plain) { b } else { a };
        x = [-along, across, -across].into_iter().fold(along, nearer);
    }
    let y = normal.cross(x);
    let rotation = DQuat::from_mat3(&DMat3::from_cols(x, y, normal)).normalize();
    let middle = outer.iter().map(|v| world[*v as usize]).sum::<DVec3>() / outer.len() as f64;
    let origin = match at {
        Some(p) => p - normal * (p - seed).dot(normal),
        None => middle - normal * (middle - seed).dot(normal),
    };
    let to_plane = |p: DVec3| {
        let d = p - origin;
        DVec2::new(d.dot(x), d.dot(y))
    };
    // Each from its lower left on, so that a rectangle's sides come in the
    // order they have when one is drawn: bottom, right, top, left.
    let flat = |l: &Vec<u32>| {
        let mut l: Vec<DVec2> = l.iter().map(|v| to_plane(world[*v as usize])).collect();
        let low = |i: &usize| l[*i].x + l[*i].y;
        let first = (0..l.len()).min_by(|a, b| low(a).total_cmp(&low(b)));
        l.rotate_left(first.unwrap_or(0));
        l
    };
    Ok(FaceFrame {
        origin,
        rotation,
        loops: loops.iter().map(flat).collect(),
    })
}

/// One polygon's own normal, in the world.
pub fn facet_normal(mesh: &MeshData, to_world: DAffine3, face: u32) -> DVec3 {
    let ring = mesh.face_verts(face);
    let w: Vec<DVec3> = ring
        .iter()
        .map(|v| to_world.transform_point3(mesh.positions()[*v as usize].as_dvec3()))
        .collect();
    let mut n = DVec3::ZERO;
    for i in 0..w.len() {
        n += w[i].cross(w[(i + 1) % w.len()]);
    }
    n.normalize_or(DVec3::Z)
}

/// The X of a plane facing `normal`: level where the normal allows, as a work
/// plane on a wall reads, and the world's own on a floor.
fn level(normal: DVec3) -> DVec3 {
    let x = DVec3::Z.cross(normal);
    match x.length() < 1e-6 {
        true => DVec3::X,
        false => x.normalize(),
    }
}

/// The plane touching a surface at `at`, facing `normal`.
pub fn tangent_frame(at: DVec3, normal: DVec3) -> FaceFrame {
    let n = normal.normalize_or(DVec3::Z);
    let x = level(n);
    FaceFrame {
        origin: at,
        rotation: DQuat::from_mat3(&DMat3::from_cols(x, n.cross(x), n)).normalize(),
        loops: Vec::new(),
    }
}

/// The face of `mesh` (in the world by `to_world`) that `point` lies on: in
/// its plane and inside its outline. The nearest such face, when the point
/// is near an edge two share.
pub fn face_at(mesh: &MeshData, to_world: DAffine3, point: DVec3) -> Option<u32> {
    let world: Vec<DVec3> = mesh
        .positions()
        .iter()
        .map(|p| to_world.transform_point3(p.as_dvec3()))
        .collect();
    let (lo, hi) = world.iter().fold(
        (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    let tol = (hi - lo).length().max(1e-9) * 1e-4;
    let mut best: Option<(f64, u32)> = None;
    let mut tris = Vec::new();
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        let mut n = DVec3::ZERO;
        for i in 0..ring.len() {
            n += world[ring[i] as usize].cross(world[ring[(i + 1) % ring.len()] as usize]);
        }
        let n = n.normalize_or_zero();
        if n == DVec3::ZERO {
            continue;
        }
        let gap = (point - world[ring[0] as usize]).dot(n).abs();
        if gap > tol || best.is_some_and(|(g, _)| g <= gap) {
            continue;
        }
        // Inside: in one of the face's triangles, seen along its normal.
        let pts: Vec<Vec3> = ring.iter().map(|v| world[*v as usize].as_vec3()).collect();
        tris.clear();
        kreate_mesh::tessellate::triangulate_polygon(&pts, &mut tris);
        let p = point - n * (point - world[ring[0] as usize]).dot(n);
        let inside = tris.iter().any(|t| {
            let [a, b, c] = t.map(|i| world[ring[i as usize] as usize]);
            let s = |u: DVec3, v: DVec3| (v - u).cross(p - u).dot(n);
            let (s1, s2, s3) = (s(a, b), s(b, c), s(c, a));
            let e = -tol * tol;
            (s1 >= e && s2 >= e && s3 >= e) || (s1 <= -e && s2 <= -e && s3 <= -e)
        });
        if inside {
            best = Some((gap, f));
        }
    }
    best.map(|(_, f)| f)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The top of a box made of triangles is one face: its outline the
    /// box's square, the sketch's normal up, the origin where it was asked.
    #[test]
    fn a_triangulated_top_is_one_face_with_its_square_outline() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let tri = cube.triangulate();
        let (t, _) = tri.indices.as_chunks::<3>();
        let faces: Vec<Vec<u32>> = t.iter().map(|t| t.to_vec()).collect();
        let mesh = MeshData::from_faces(cube.positions().to_vec(), &faces);
        let up = DAffine3::from_translation(DVec3::new(5.0, 0.0, 0.0));
        let at = DVec3::new(5.5, 0.2, 1.0);
        let face = face_at(&mesh, up, at).expect("a face under the point");
        let frame = face_frame(&mesh, up, face, Some(at)).unwrap();
        assert!((frame.rotation * DVec3::Z - DVec3::Z).length() < 1e-9);
        assert!(frame.origin.distance(at) < 1e-9);
        assert_eq!(frame.loops.len(), 1);
        assert_eq!(frame.loops[0].len(), 4, "{:?}", frame.loops);
        // The square, two across, around (-0.5, -0.2) from the origin.
        let (lo, hi) = frame.loops[0].iter().fold(
            (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        );
        assert!(((hi - lo) - DVec2::splat(2.0)).length() < 1e-9, "{lo} {hi}");
    }

    /// The same way round every time, and the way a person takes for it: on a
    /// top the world's X, on a wall level with Y up, on a part that is turned
    /// along its edge, on a round top the world's again.
    #[test]
    fn a_faces_axes_go_the_way_the_worlds_do() {
        let mut plate = kreate_mesh::primitives::cube(1.0);
        for p in plate.positions_mut() {
            *p *= Vec3::new(4.0, 2.0, 1.0);
        }
        let round = kreate_mesh::primitives::cylinder(1.0, 1.0, 48);
        let turn = DQuat::from_rotation_z(0.5);
        let still = DAffine3::IDENTITY;
        let turned = DAffine3::from_quat(turn);
        let (x, y, z) = (DVec3::X, DVec3::Y, DVec3::Z);
        for (mesh, place, at, axes) in [
            (&plate, still, z * 0.5, [x, y]),
            (&plate, still, z * -0.5, [x, -y]),
            (&plate, still, y * -1.0, [x, z]),
            (&plate, still, y, [-x, z]),
            (&plate, still, x * 2.0, [y, z]),
            (&plate, still, x * -2.0, [-y, z]),
            (&plate, turned, z * 0.5, [turn * x, turn * y]),
            (&round, still, z * 0.5, [x, y]),
            (&round, turned, z * 0.5, [x, y]),
        ] {
            // The rim is chained through a map: once is no proof.
            for _ in 0..8 {
                let face = face_at(mesh, place, at).expect("a face");
                let frame = face_frame(mesh, place, face, Some(at)).unwrap();
                let [u, v] = [x, y].map(|a| frame.rotation * a);
                let off = u.distance(axes[0]).max(v.distance(axes[1]));
                assert!(off < 1e-6, "{at}: {u} {v}");
            }
        }
        // A side each, in the order a drawn rectangle has them.
        let top = face_at(&plate, still, z * 0.5).unwrap();
        let frame = face_frame(&plate, still, top, Some(z * 0.5)).unwrap();
        let corners = [(-2.0, -1.0), (2.0, -1.0), (2.0, 1.0), (-2.0, 1.0)];
        for (p, (x, y)) in frame.loops[0].iter().zip(corners) {
            assert!(p.distance(DVec2::new(x, y)) < 1e-6, "{:?}", frame.loops);
        }
    }

    /// A plate with a hole through it: the top is its outline and the
    /// hole's; the hole's wall is no flat face to sketch on.
    #[test]
    fn a_top_with_a_hole_has_both_outlines_and_a_round_wall_is_refused() {
        let mut plate = kreate_mesh::primitives::cube(1.0);
        for p in plate.positions_mut() {
            *p *= Vec3::new(0.06, 0.04, 0.003);
        }
        let hole = kreate_mesh::primitives::cylinder(0.005, 0.01, 24);
        let cut = kreate_mesh::modifiers::boolean::boolean(
            &plate,
            &hole,
            kreate_mesh::modifiers::BooleanOp::Difference,
        );
        let id = DAffine3::IDENTITY;
        let top = face_at(&cut, id, DVec3::new(0.02, 0.0, 0.0015)).unwrap();
        let frame = face_frame(&cut, id, top, None).unwrap();
        assert_eq!(frame.loops.len(), 2, "outline and hole");
        assert_eq!(frame.loops[1].len(), 24);
        let wall = face_at(&cut, id, DVec3::new(0.005, 0.0, 0.0)).expect("the hole's wall");
        assert!(face_frame(&cut, id, wall, None)
            .unwrap_err()
            .contains("curved"));
    }
}
