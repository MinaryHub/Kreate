//! Mesh editing operations on [`BMesh`](crate::BMesh).
//!
//! These are the topology half of the operators the plan lists for v1. They take
//! a `&mut BMesh` and element handles and know nothing about documents, undo or
//! parameters — `kreate-ops` wraps each one in an [`Operator`] and supplies
//! those. The split is what lets the whole modelling toolset be tested without a
//! document, a GPU or a mouse.
//!
//! [`Operator`]: https://docs.rs/kreate-ops

pub mod bevel;
pub mod bridge;
pub mod delete;
pub mod extrude;
pub mod faces;
pub mod fill;
pub mod inset;
pub mod join;
pub mod knife;
pub mod limited;
pub mod loopcut;
pub mod merge;
pub mod normals;
pub mod region;
pub mod slide;
pub mod spin;
pub mod split;
pub mod subdivide;
pub mod symmetrize;
pub mod uv_edit;
pub mod uv_pack;
pub mod uv_project;
pub mod uv_unwrap;
pub mod walk;

pub use bevel::{
    bevel_edges, bevel_edges_segments, bevel_selected, bevel_selected_segments,
    bevel_selected_verts, bevel_verts, Bevel,
};
pub use bridge::{bridge_loops, bridge_selected, open_borders, Bridge, BridgeError};
pub use delete::{delete, dissolve_edges, dissolve_faces, dissolve_verts, DeleteMode, Dissolution};
pub use extrude::{
    extrude_edges_and_verts, extrude_faces, extrude_selected_faces,
    extrude_selected_faces_along_normals, Extrusion, WireExtrusion,
};
pub use faces::{join_triangles, poke_faces, triangulate_faces};
pub use fill::{fill, fill_selected, grid_fill, the_only_border, Fill, FillError};
pub use inset::{inset_individual, inset_region, inset_selected, Inset};
pub use join::{join, separate_selected, Part, Report as JoinReport};
pub use knife::{bisect, knife, knife_cut_through, BisectResult, Knife};
pub use limited::limited_dissolve;
pub use loopcut::{loop_cut, loop_cut_selected, LoopCut};
pub use merge::{
    merge_groups, merge_selected, weld_all, weld_by_distance, weld_onto, Merge, MergeTarget,
};
pub use normals::{
    auto_smooth, flip, recalculate, set_crease, set_shade_smooth, set_sharp, set_sharp_selected,
    Recalculation,
};
pub use region::Region;
pub use slide::{edge_slide, rails as slide_rails, vertex_slide, Rail};
pub use spin::{close_spin, spin, spin_selected, Spin};
pub use split::{rip_selected_edges, split_edges, split_region, split_selected_faces, Split};
pub use subdivide::{subdivide_faces, subdivide_selected, Subdivision};
pub use symmetrize::symmetrize;
pub use uv_edit::{islands as uv_islands, SelectAction as UvSelectAction, Transform2};
pub use uv_pack::{cluster_by_angle, face_stretch, pack as uv_pack, smart_project};
pub use uv_project::{project as uv_project, project_with as uv_project_with, Fit, Projection};
pub use walk::{edge_loop, edge_ring, face_loop};

/// How far `x` lies along the segment from `a` to `b`, `0..=1`: where a
/// vertex placed on an edge sits, for its corner values to be blended to.
pub(crate) fn along(
    mesh: &crate::BMesh,
    a: crate::VertId,
    b: crate::VertId,
    x: crate::VertId,
) -> f32 {
    let (Some(pa), Some(pb), Some(px)) = (mesh.position(a), mesh.position(b), mesh.position(x))
    else {
        return 0.5;
    };
    let d = pb - pa;
    let len2 = d.length_squared();
    if len2 < 1e-20 {
        return 0.5;
    }
    ((px - pa).dot(d) / len2).clamp(0.0, 1.0)
}

/// What a vertex put at `p` in face `f` carries: the weights and colour of the
/// face's own vertices, blended to where it lies.
pub(crate) fn vert_values_inside(
    mesh: &crate::BMesh,
    f: crate::FaceId,
    p: kreate_math::Vec3,
) -> crate::ElementValues {
    let placed: Vec<(kreate_math::Vec3, crate::ElementValues)> = mesh
        .face_verts(f)
        .into_iter()
        .filter_map(|v| Some((mesh.position(v)?, mesh.vert_values(v))))
        .collect();
    values_inside(&placed, mesh.face_normal(f).normalize_or_zero(), p)
}

/// A face's corner values blended to a point inside it: the barycentric blend
/// in the fan triangle around the first corner that holds the point (or comes
/// nearest to), in the face's plane. Exact for anything that varies linearly
/// over a convex face, which is what a UV map does.
pub(crate) fn values_inside(
    corners: &[(kreate_math::Vec3, crate::ElementValues)],
    normal: kreate_math::Vec3,
    p: kreate_math::Vec3,
) -> crate::ElementValues {
    let n = corners.len();
    if n == 0 {
        return crate::ElementValues::default();
    }
    if n < 3 {
        return corners[0].1.clone();
    }
    let (o, _) = &corners[0];
    let mut best: Option<(f32, usize, [f32; 3])> = None;
    for i in 1..n - 1 {
        let (a, b) = (corners[i].0, corners[i + 1].0);
        let area = (a - *o).cross(b - *o).dot(normal);
        if area.abs() < 1e-12 {
            continue;
        }
        // Each corner's weight is the area of the triangle opposite it.
        let w_o = (b - a).cross(p - a).dot(normal) / area;
        let w_a = (*o - b).cross(p - b).dot(normal) / area;
        let w_b = 1.0 - w_o - w_a;
        let worst = w_o.min(w_a).min(w_b);
        if best.is_none_or(|(w, ..)| worst > w) {
            best = Some((worst, i, [w_o, w_a, w_b]));
        }
    }
    match best {
        Some((_, i, [wo, wa, wb])) => crate::ElementValues::blend(&[
            (&corners[0].1, wo),
            (&corners[i].1, wa),
            (&corners[i + 1].1, wb),
        ]),
        None => corners[0].1.clone(),
    }
}

/// What the operator tests check is carried onto rebuilt faces.
#[cfg(test)]
pub(crate) mod carried {
    use crate::attribute::{names, AttrType, Domain};
    use crate::{BMesh, FaceId};
    use kreate_math::Vec2;

    /// Material 3, smooth shading and a UV of (5 + x, 5 + y) on every face
    /// and corner of `mesh` — none of them a layer's default, so a face born
    /// without them shows.
    pub fn paint(mesh: &mut BMesh) {
        use crate::arena::ArenaIndex;
        let faces = mesh.slot_count(Domain::Face);
        let corners = mesh.slot_count(Domain::Corner);
        let a = mesh.attributes_mut();
        a.ensure(names::MATERIAL_INDEX, Domain::Face, AttrType::I32, faces);
        a.ensure(names::SHADE_SMOOTH, Domain::Face, AttrType::Bool, faces);
        a.ensure(names::UV, Domain::Corner, AttrType::F32x2, corners);
        a.make_mut_i32(names::MATERIAL_INDEX).unwrap().fill(3);
        a.make_mut_bool(names::SHADE_SMOOTH).unwrap().fill(true);
        let uv: Vec<(usize, Vec2)> = mesh
            .loop_ids()
            .filter_map(|l| {
                let p = mesh.position(mesh.loop_vert(l)?)?;
                Some((l.index() as usize, Vec2::new(5.0 + p.x, 5.0 + p.y)))
            })
            .collect();
        let layer = mesh.attributes_mut().make_mut_f32x2(names::UV).unwrap();
        for (i, v) in uv {
            layer[i] = v;
        }
    }

    /// Every corner's UV is still `paint`'s function of where its vertex
    /// is: true of an operator that cuts a face where it lies, whose new
    /// corners take UVs interpolated from the old ones.
    pub fn assert_uv_follows_position(mesh: &BMesh) {
        use crate::arena::ArenaIndex;
        let uv = mesh.attributes().get_f32x2(names::UV).unwrap();
        for l in mesh.loop_ids() {
            let p = mesh.position(mesh.loop_vert(l).unwrap()).unwrap();
            let want = Vec2::new(5.0 + p.x, 5.0 + p.y);
            let got = uv[l.index() as usize];
            assert!(
                got.distance(want) < 1e-4,
                "a corner at {p} has UV {got}, not {want}"
            );
        }
    }

    /// Every one of `faces` has the material, the smoothing and a UV on each
    /// corner that `paint` gave.
    pub fn assert_kept(mesh: &BMesh, faces: &[FaceId]) {
        use crate::arena::ArenaIndex;
        assert!(!faces.is_empty());
        let a = mesh.attributes();
        let material = a.get_i32(names::MATERIAL_INDEX).unwrap();
        let smooth = a.get_bool(names::SHADE_SMOOTH).unwrap();
        let uv = a.get_f32x2(names::UV).unwrap();
        for f in faces {
            let i = f.index() as usize;
            assert_eq!(material[i], 3, "face {i} lost its material");
            assert!(smooth[i], "face {i} lost its smooth shading");
            for l in mesh.face_loops(*f) {
                let u = uv[l.index() as usize];
                assert!(u != Vec2::ZERO, "a corner of face {i} lost its UV");
            }
        }
    }
}

/// That what is on the points and the edges — bone weights, creases, seams —
/// goes onto the ones an operator makes of them.
#[cfg(test)]
mod point_and_edge_layers {
    use super::*;
    use crate::arena::{ArenaIndex, EdgeId, FaceId, VertId};
    use crate::attribute::{names, AttrType, Domain};
    use crate::{primitives, BMesh};
    use kreate_math::Vec3;

    const WEIGHT: &str = "weight:Bone";

    fn weight_at(p: Vec3) -> f32 {
        0.5 + 0.1 * p.x + 0.05 * p.y
    }

    /// A flat grid, four squares each way over -2 to 2: a weight that follows
    /// the position, and the row of edges along y = 0 creased and a seam.
    fn grid() -> BMesh {
        let mut m = BMesh::from_mesh_data(&primitives::grid(4.0, 4, 4));
        let points = m.slot_count(Domain::Point);
        let edges = m.slot_count(Domain::Edge);
        let weights: Vec<(usize, f32)> = m
            .verts()
            .map(|(v, at)| (v.index() as usize, weight_at(at.co)))
            .collect();
        let row: Vec<usize> = m
            .edge_ids()
            .filter(|e| in_row(&m, *e))
            .map(|e| e.index() as usize)
            .collect();
        let a = m.attributes_mut();
        a.ensure(WEIGHT, Domain::Point, AttrType::F32, points);
        a.ensure(names::CREASE, Domain::Edge, AttrType::F32, edges);
        a.ensure(names::SEAM, Domain::Edge, AttrType::Bool, edges);
        for (i, w) in weights {
            a.make_mut_f32(WEIGHT).unwrap()[i] = w;
        }
        for i in row {
            a.make_mut_f32(names::CREASE).unwrap()[i] = 0.8;
            a.make_mut_bool(names::SEAM).unwrap()[i] = true;
        }
        m
    }

    fn in_row(m: &BMesh, e: EdgeId) -> bool {
        let [a, b] = m.edge_verts(e).unwrap().map(|v| m.position(v).unwrap());
        a.y.abs() < 1e-5 && b.y.abs() < 1e-5 && (a.z - b.z).abs() < 1e-5
    }

    fn weight(m: &BMesh, v: VertId) -> f32 {
        m.attributes().get_f32(WEIGHT).unwrap()[v.index() as usize]
    }

    /// Every weight is still the position's, and the row, and only the row,
    /// still creased and a seam.
    fn assert_as_painted(m: &BMesh, what: &str) {
        m.assert_valid();
        for (v, at) in m.verts() {
            let (got, want) = (weight(m, v), weight_at(at.co));
            assert!((got - want).abs() < 1e-4, "{what}: {got} at {}", at.co);
        }
        assert_row(m, what);
    }

    fn assert_row(m: &BMesh, what: &str) {
        let crease = m.attributes().get_f32(names::CREASE).unwrap();
        let seam = m.attributes().get_bool(names::SEAM).unwrap();
        let mut row = 0;
        for e in m.edge_ids() {
            let i = e.index() as usize;
            let on = in_row(m, e);
            row += on as usize;
            assert_eq!(crease[i], if on { 0.8 } else { 0.0 }, "{what}");
            assert_eq!(seam[i], on, "{what}");
        }
        assert!(row >= 4, "{what}: {row} edges left in the row");
    }

    fn vert_at(m: &BMesh, x: f32, y: f32) -> VertId {
        m.verts()
            .find(|(_, v)| (v.co - Vec3::new(x, y, 0.0)).length() < 1e-4)
            .unwrap()
            .0
    }

    fn above(m: &BMesh) -> Vec<FaceId> {
        m.face_ids()
            .filter(|f| {
                m.face_verts(*f)
                    .iter()
                    .all(|v| m.position(*v).unwrap().y > -1e-4)
            })
            .collect()
    }

    #[test]
    fn a_cut_carries_them() {
        // Across the row, so its own edges are the ones cut in two.
        let mut m = grid();
        let (a, b) = (vert_at(&m, 0.0, 0.0), vert_at(&m, 1.0, 0.0));
        let seed = m.edge_between(a, b).unwrap();
        loop_cut(&mut m, seed, 2, 0.3).unwrap();
        assert_as_painted(&m, "loop cut");

        let mut m = grid();
        let all: Vec<FaceId> = m.face_ids().collect();
        subdivide_faces(&mut m, &all).unwrap();
        assert_as_painted(&m, "subdivide");

        // With a bend inside a face.
        let mut m = grid();
        knife::knife(
            &mut m,
            &[
                Vec3::new(-1.4, -2.0, 0.0),
                Vec3::new(-0.6, 0.4, 0.0),
                Vec3::new(1.3, 2.0, 0.0),
            ],
            Vec3::NEG_Z,
        )
        .unwrap();
        assert!(m.num_verts() > 25);
        assert_as_painted(&m, "knife");
    }

    #[test]
    fn a_bevel_beside_the_row_carries_them() {
        let mut m = grid();
        let (a, b) = (vert_at(&m, 0.0, 1.0), vert_at(&m, 0.0, 0.0));
        let e = m.edge_between(a, b).unwrap();
        let out = bevel::bevel_edges(&mut m, &[e], 0.2).unwrap();
        assert_eq!(out.faces.len(), 1);
        m.assert_valid();
        for (v, at) in m.verts() {
            let (got, want) = (weight(&m, v), weight_at(at.co));
            assert!((got - want).abs() < 1e-4, "{got} at {}", at.co);
        }
    }

    #[test]
    fn a_split_and_a_merge_carry_them() {
        let mut m = grid();
        let part = above(&m);
        split::split_region(&mut m, &part).unwrap();
        assert_eq!(m.num_verts(), 30, "the row is there twice");
        assert_as_painted(&m, "split");
        merge::weld_all(&mut m, 1e-4).unwrap();
        assert_eq!(m.num_verts(), 25);
        assert_as_painted(&m, "weld");
    }

    #[test]
    fn a_grid_fill_carries_them() {
        let mut m = grid();
        let centre = vert_at(&m, 0.0, 0.0);
        m.remove_vert(centre);
        let ring: Vec<VertId> = [
            (-1.0, -1.0),
            (0.0, -1.0),
            (1.0, -1.0),
            (1.0, 0.0),
            (1.0, 1.0),
            (0.0, 1.0),
            (-1.0, 1.0),
            (-1.0, 0.0),
        ]
        .map(|(x, y)| vert_at(&m, x, y))
        .to_vec();
        fill::grid_fill(&mut m, &ring, 2).unwrap();
        m.assert_valid();
        let v = vert_at(&m, 0.0, 0.0);
        assert!((weight(&m, v) - 0.5).abs() < 1e-4, "{}", weight(&m, v));
    }

    #[test]
    fn what_an_extrude_or_an_inset_lifts_keeps_them() {
        let mut m = grid();
        let part = above(&m);
        let out = extrude::extrude_faces(&mut m, &part, Vec3::Z).unwrap();
        for v in &out.new_verts {
            let p = m.position(*v).unwrap();
            assert!((weight(&m, *v) - weight_at(p)).abs() < 1e-4);
        }
        // The row is the lifted region's edge: creased where it was, and
        // along the top of the wall that stands on it.
        assert_row(&m, "extrude");

        let mut m = grid();
        let part = above(&m);
        let out = inset::inset_region(&mut m, &part, 0.2, 0.1).unwrap();
        assert!(!out.inner_verts.is_empty());
        for v in &out.inner_verts {
            assert!(weight(&m, *v) > 0.2, "{}", weight(&m, *v));
        }
        for f in m.face_ids().collect::<Vec<_>>() {
            let out = inset::inset_individual(&mut m, &[f], 0.05, 0.0).unwrap();
            assert!(out.inner_verts.iter().all(|v| weight(&m, *v) > 0.2));
        }

        let mut m = grid();
        m.select_none();
        let v = vert_at(&m, 2.0, 2.0);
        m.set_vert_selected(v, true);
        let out = extrude::extrude_edges_and_verts(&mut m).unwrap();
        assert_eq!(out.new_verts.len(), 1);
        assert!((weight(&m, out.new_verts[0]) - 0.8).abs() < 1e-4);
    }
}
