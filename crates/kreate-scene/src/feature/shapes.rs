//! The solids a sweep and a loft make, in the world: shared by the features
//! (`Shape::Sweep`, `Shape::Loft`) and by the Mechanical menu's one-off
//! operators, so the two make the same shape of the same sketches.

use kreate_math::{DAffine3, DMat3, DVec2, DVec3, Vec2, Vec3};
use kreate_mesh::along::{self, Along, Leg};
use kreate_mesh::MeshData;

use crate::document::ObjectId;
use crate::Document;

/// A closed region of a sketch, in its own plane: its outline and its holes.
pub type Region2 = (Vec<Vec2>, Vec<Vec<Vec2>>);

/// The largest region of a sketch: what a loft passes through, and what a
/// sweep carries when no region is picked. `None` for an object with no
/// closed region.
pub fn largest_region(doc: &Document, id: ObjectId) -> Option<Region2> {
    super::sketch_regions(doc, id)
        .into_iter()
        .max_by(|a, b| {
            a.area()
                .abs()
                .partial_cmp(&b.area().abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|r| (r.outline, r.holes))
}

/// The regions of a sketch a feature's seeds pick, outline and holes each.
pub fn picked_regions(doc: &Document, id: ObjectId, seeds: &[[f64; 2]]) -> Vec<Region2> {
    let all = super::sketch_regions(doc, id);
    super::picked(&all, seeds)
        .into_iter()
        .map(|i| (all[i].outline.clone(), all[i].holes.clone()))
        .collect()
}

/// An object's lines as one path, in the world: a curve object's first
/// spline, a sketch's lines, or a mesh's edges — the longest chain through
/// them — and whether it closes.
pub fn object_path(doc: &Document, id: ObjectId) -> Option<(Vec<DVec3>, bool)> {
    let o = doc.object(id)?;
    if let Some((pts, closed)) = o
        .curve
        .as_ref()
        .and_then(|c| c.sampled().into_iter().next())
    {
        let world = doc.world_transform(id);
        let points: Vec<DVec3> = pts
            .iter()
            .map(|s| world.transform_point3(s.position))
            .collect();
        return (points.len() >= 2).then_some((points, closed));
    }
    let mesh = doc.mesh(o.mesh()?)?;
    let mut edges: Vec<[u32; 2]> = mesh.edges().to_vec();
    edges.extend(o.sketch_lines.iter().copied());
    let (points, closed) =
        kreate_mesh::modifiers::path_array::path_chain(mesh.positions(), &edges)?;
    let world = doc.world_transform(id);
    let points: Vec<DVec3> = points
        .iter()
        .map(|p| world.transform_point3(p.as_dvec3()))
        .collect();
    (points.len() >= 2).then_some((points, closed))
}

/// A sketch's regions as a sweep sets out with them.
pub struct SetOut {
    /// The path, from where the regions are.
    pub path: Vec<DVec3>,
    /// Where the sketch's space is in the world there, square to the path.
    pub place: DAffine3,
    /// The regions seen along the path there, about where it starts: what
    /// [`sweep_world`] carries.
    pub profiles: Vec<Region2>,
}

/// How a sweep along `path` sets out with a sketch's `regions`.
///
/// Drawn across the path, they stay turned as they are drawn; drawn along it,
/// they are stood up in it, their x up, or along X where it goes up itself.
/// Drawn where it starts, they stay where they are too, about the path or
/// beside it; and that is at either end, or at any corner of a closed one, for
/// nobody sees where a line starts. Drawn anywhere else, or about their
/// sketch's origin with the path outside of them, they go on the path's start
/// by that origin.
///
/// `None` when there is nothing to carry, or nowhere to go.
pub fn set_out(
    doc: &Document,
    sketch: ObjectId,
    regions: &[Region2],
    mut path: Vec<DVec3>,
    closed: bool,
) -> Option<SetOut> {
    let drawn = doc.world_transform(sketch);
    let (u, v) = (drawn.matrix3.x_axis, drawn.matrix3.y_axis);
    let size = DVec2::new(u.length(), v.length());
    let normal = u.cross(v).try_normalize()?;
    let points = || {
        let outlines = regions.iter().flat_map(|(outline, _)| outline);
        outlines.map(|p| p.as_dvec2())
    };
    let (lo, hi) = (points().reduce(DVec2::min)?, points().reduce(DVec2::max)?);
    // Drawn by hand, or a long way off, a start is nearly there.
    let slack = (hi - lo).length() * 1e-2;
    let within = |p: DVec2| p.cmpge(lo - slack).all() && p.cmple(hi + slack).all();
    let reach = points().fold(0.0f64, |far, p| far.max((p * size).length()));

    // Where the path starts in the sketch, if it is drawn there.
    let n = path.len();
    let way = |i: usize, back: bool| {
        let next = |k: usize| if back { i + n - k } else { i + k } % n;
        let mut legs = (1..n).map(|k| path[next(k)] - path[i]);
        legs.find(|leg| leg.length() > reach * 1e-3)
    };
    let starts: Vec<(usize, bool)> = if closed {
        (0..n).flat_map(|i| [(i, false), (i, true)]).collect()
    } else {
        vec![(0, false), (n.checked_sub(1)?, true)]
    };
    let to_sketch = drawn.inverse();
    let here = starts.into_iter().filter_map(|(i, back)| {
        let at = to_sketch.transform_point3(path[i]).truncate();
        let off = (path[i] - drawn.translation).dot(normal).abs();
        let there = off <= (slack * size.max_element()).max(1e-5);
        let there = there && (within(at) || !within(DVec2::ZERO));
        let across = there && way(i, back)?.normalize().dot(normal).abs() >= along::ALIKE;
        across.then_some((i, back, at))
    });
    let far = |at: &DVec2| at.distance((lo + hi) * 0.5);
    let at = match here.min_by(|a, b| far(&a.2).total_cmp(&far(&b.2))) {
        Some((i, back, at)) => {
            if back {
                path.reverse();
            }
            path.rotate_left(if back { n - 1 - i } else { i });
            at
        }
        None => DVec2::ZERO,
    };

    let Leg { way, x } = Along::new(&path, closed, reach, along::up)?.start();
    let y = way.cross(x);
    let across = normal.dot(way);
    let (u, v) = if across.abs() >= along::ALIKE {
        let u = along::square_to(u, way);
        (u, way.cross(u) * across.signum())
    } else {
        (x, y)
    };
    let square = DMat3::from_cols(u * size.x, v * size.y, u.cross(v));
    let seen = |ring: &Vec<Vec2>| -> Vec<Vec2> {
        let mut ring: Vec<Vec2> = ring
            .iter()
            .map(|p| square * (p.as_dvec2() - at).extend(0.0))
            .map(|p| DVec2::new(p.dot(x), p.dot(y)).as_vec2())
            .collect();
        // Seen from behind, they go round the other way.
        if u.cross(v).dot(way) < 0.0 {
            ring.reverse();
        }
        ring
    };
    let profiles = regions
        .iter()
        .map(|(outline, holes)| (seen(outline), holes.iter().map(seen).collect()))
        .collect();
    Some(SetOut {
        place: DAffine3::from_mat3_translation(square, path[0] - square * at.extend(0.0)),
        path,
        profiles,
    })
}

/// `solid` with each of `holes` taken out of it.
fn cut_out(mut solid: MeshData, holes: Vec<MeshData>) -> Result<MeshData, String> {
    for hole in holes {
        solid = kreate_mesh::modifiers::boolean::try_boolean(
            &solid,
            &hole,
            kreate_mesh::modifiers::BooleanOp::Difference,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(solid)
}

/// One outline carried along `path`, about where the path starts.
fn carried(path: &[DVec3], closed: bool, outline: &[Vec2], scale_end: f64, caps: bool) -> MeshData {
    let start = path.first().copied().unwrap_or_default();
    let local: Vec<Vec3> = path.iter().map(|p| (*p - start).as_vec3()).collect();
    kreate_mesh::primitives::sweep(&kreate_mesh::primitives::Sweep {
        path: &local,
        profile: outline,
        resolution: 1,
        closed,
        scale: (1.0, scale_end as f32),
        caps,
    })
}

fn volume(mesh: &MeshData) -> f64 {
    kreate_mesh::measure::mass_properties(mesh, |p| p)
        .volume
        .abs()
}

/// How much there is in what [`sweep_world`] makes of these at an even size,
/// in cubic metres, without making it.
pub fn swept_volume(path: &[DVec3], closed: bool, profiles: &[Region2]) -> f64 {
    let of = |ring: &[Vec2]| volume(&carried(path, closed, ring, 1.0, true));
    profiles
        .iter()
        .map(|(outline, holes)| of(outline) - holes.iter().map(|h| of(h)).sum::<f64>())
        .sum()
}

/// Each profile carried along `path` (in the world) — as [`set_out`] has it,
/// about the path and square to its start — its size going from one to
/// `scale_end`, the ends closed when `caps` (a closed path has none); each
/// profile's holes swept the same way and taken out. The solid in the world,
/// or why there is none.
pub fn sweep_world(
    path: &[DVec3],
    closed: bool,
    profiles: &[Region2],
    scale_end: f64,
    caps: bool,
) -> Result<MeshData, String> {
    let Some(&start) = path.first() else {
        return Err("the path has no points".into());
    };
    let swept = |profile: &[Vec2]| carried(path, closed, profile, scale_end, caps);
    let mut out = MeshData::empty();
    for (outline, holes) in profiles {
        let mesh = swept(outline);
        if mesh.num_faces() == 0 || !mesh.validate().is_empty() {
            return Err("the profile cannot be swept along this path".into());
        }
        // A profile with holes — a tube, a channel with slots — is hollow
        // all along, when its ends are closed for the cut to have a solid.
        let mesh = if holes.is_empty() || !caps && !closed {
            mesh
        } else {
            cut_out(mesh, holes.iter().map(|h| swept(h)).collect())?
        };
        out = if out.num_faces() == 0 {
            mesh
        } else {
            kreate_mesh::modifiers::boolean::boolean(
                &out,
                &mesh,
                kreate_mesh::modifiers::BooleanOp::Union,
            )
        };
    }
    for p in out.positions_mut() {
        *p = (p.as_dvec3() + start).as_vec3();
    }
    Ok(out)
}

/// A closed outline in the world, and its holes.
pub type Section = (Vec<DVec3>, Vec<Vec<DVec3>>);

/// The middle of an outline's points.
pub fn middle(ring: &[DVec3]) -> DVec3 {
    ring.iter().copied().sum::<DVec3>() / ring.len().max(1) as f64
}

/// The order a loft goes through sections with these middles: as they were
/// picked, unless that turns back on itself somewhere, and then from the one
/// furthest from them all, each next the nearest left. The nearest is not
/// always the next: in a hairpin it is on the other leg.
pub fn loft_order(middles: &[DVec3]) -> Vec<usize> {
    let back = |w: &[DVec3]| (w[1] - w[0]).dot(w[2] - w[1]) < 0.0;
    let mut left: Vec<usize> = (0..middles.len()).collect();
    if !middles.windows(3).any(back) {
        return left;
    }
    let all = middle(middles);
    let far = |i: usize| middles[i].distance(all);
    let Some(first) = (0..left.len()).max_by(|a, b| far(*a).total_cmp(&far(*b))) else {
        return left;
    };
    let mut order = vec![left.swap_remove(first)];
    while !left.is_empty() {
        let here = middles[order[order.len() - 1]];
        let away = |k: usize| middles[left[k]].distance(here);
        let next = (0..left.len())
            .min_by(|a, b| away(*a).total_cmp(&away(*b)))
            .expect("one left");
        order.push(left.swap_remove(next));
    }
    order
}

/// The holes a loft runs through its sections, in their order: for each, its
/// place among every section's holes, by where it sits in its section.
/// `sections` are the middles of each one's outline and of its holes. None
/// unless every section has as many: a hole in some and not others has
/// nothing to run to.
pub fn loft_holes(sections: &[(DVec3, Vec<DVec3>)]) -> Vec<Vec<usize>> {
    let count = sections.first().map_or(0, |(_, holes)| holes.len());
    if sections.iter().any(|(_, holes)| holes.len() != count) {
        return Vec::new();
    }
    (0..count)
        .map(|first| {
            let mut run = vec![first];
            for pair in sections.windows(2) {
                let [(from, before), (to, holes)] = pair else {
                    unreachable!("pairs");
                };
                let want = before[run[run.len() - 1]] - *from;
                let off = |k: usize| (holes[k] - *to).distance(want);
                run.push(
                    (0..count)
                        .min_by(|a, b| off(*a).total_cmp(&off(*b)))
                        .expect("as many holes"),
                );
            }
            run
        })
        .collect()
}

/// The solids a loft is made of, about where it starts: the one through its
/// sections' outlines, and those through their holes, to be taken out.
fn lofted(sections: &[Section]) -> Option<(MeshData, Vec<MeshData>, DVec3)> {
    let order = loft_order(&sections.iter().map(|s| middle(&s.0)).collect::<Vec<_>>());
    let sections: Vec<&Section> = order.iter().map(|i| &sections[*i]).collect();
    let start = middle(&sections.first()?.0);
    let through = |rings: Vec<&Vec<DVec3>>| {
        let local: Vec<Vec<Vec3>> = rings
            .iter()
            .map(|s| s.iter().map(|p| (*p - start).as_vec3()).collect())
            .collect();
        kreate_mesh::mech::loft(&local)
    };
    let middles: Vec<(DVec3, Vec<DVec3>)> = sections
        .iter()
        .map(|(outline, holes)| (middle(outline), holes.iter().map(|h| middle(h)).collect()))
        .collect();
    let holes = loft_holes(&middles)
        .iter()
        .map(|run| through(run.iter().zip(&sections).map(|(k, s)| &s.1[*k]).collect()))
        .collect();
    let outside = through(sections.iter().map(|s| &s.0).collect());
    Some((outside, holes, start))
}

/// How much there is in what [`loft_world`] makes of these, in cubic metres,
/// without taking its holes out one by one.
pub fn lofted_volume(sections: &[Section]) -> f64 {
    lofted(sections).map_or(0.0, |(outside, holes, _)| {
        volume(&outside) - holes.iter().map(volume).sum::<f64>()
    })
}

/// A solid through outlines in the world, each with its holes, in order
/// through space (see [`loft_order`]), and the holes lofted through the
/// sections that each have as many and taken out. The solid in the world, or
/// why there is none.
pub fn loft_world(sections: &[Section]) -> Result<MeshData, String> {
    if sections.len() < 2 {
        return Err("a loft needs two or more closed outlines".into());
    }
    let (mesh, holes, start) = lofted(sections).expect("two or more");
    if mesh.num_faces() == 0 || !mesh.validate().is_empty() {
        return Err("these outlines cannot be lofted".into());
    }
    let mut mesh = cut_out(mesh, holes)?;
    for p in mesh.positions_mut() {
        *p = (p.as_dvec3() + start).as_vec3();
    }
    Ok(mesh)
}

/// A sketch's largest region placed in the world: what a loft takes of it.
pub fn section_world(doc: &Document, id: ObjectId) -> Option<Section> {
    let (outline, holes) = largest_region(doc, id)?;
    let world = doc.world_transform(id);
    let place = |ring: &[Vec2]| -> Vec<DVec3> {
        ring.iter()
            .map(|p| world.transform_point3(DVec3::new(p.x as f64, p.y as f64, 0.0)))
            .collect()
    };
    Some((place(&outline), holes.iter().map(|h| place(h)).collect()))
}
