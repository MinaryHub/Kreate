//! A section: the mesh cut by a plane, one side kept, the cut capped.
//!
//! What a section view on a drawing shows, and what a designer looks at to
//! see a wall's thickness or a part's inside. Every face is clipped to the
//! kept side; where the plane passed through the solid, the cut's outline is
//! closed with a cap — holes and all, so a tube's section is a ring and not
//! a disc.
//!
//! The cap is found from the cut itself: each clipped face contributes the
//! segment it was cut along, the segments meet at the points they share (an
//! edge is cut once, so its point is one vertex), and they chain into loops.
//! With the surface wound outward, an outline's loops run one way and its
//! holes the other, which is how each hole finds its outline.

use std::collections::HashMap;

use kreate_math::{DVec2, Vec2, Vec3};

use crate::MeshData;

/// `mesh` with everything on the positive side of the plane (`normal`
/// pointing at it) removed, and the cut capped when `cap` is on.
pub fn section(mesh: &MeshData, point: Vec3, normal: Vec3, cap: bool) -> MeshData {
    let n = normal.normalize_or_zero();
    let Some((out, mut faces, segments)) = clip(mesh, point, n) else {
        return mesh.clone();
    };
    if cap {
        cap_faces(&out, &segments, n, &mut faces);
    }
    MeshData::from_faces(out, &faces)
}

/// The kept side of a mesh cut by a plane (`n` of unit length): its points,
/// its faces, and the cut's segments, each run the way a cap over it winds.
/// `None` when nothing is cut away.
type Clipped = (Vec<Vec3>, Vec<Vec<u32>>, Vec<(u32, u32)>);

fn clip(mesh: &MeshData, point: Vec3, n: Vec3) -> Option<Clipped> {
    if n == Vec3::ZERO {
        return None;
    }
    let positions = mesh.positions();
    let size = {
        let (lo, hi) = positions.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        );
        (hi - lo).length().max(1e-6)
    };
    // A vertex on the plane is taken as kept, a hair inside, so no cut point
    // lands exactly on an existing vertex.
    let tol = size * 1e-6;
    let side: Vec<f32> = positions
        .iter()
        .map(|p| {
            let d = (*p - point).dot(n);
            if d.abs() < tol {
                -tol
            } else {
                d
            }
        })
        .collect();
    if side.iter().all(|d| *d <= 0.0) {
        return None;
    }

    let mut out: Vec<Vec3> = Vec::new();
    let mut kept: Vec<Option<u32>> = vec![None; positions.len()];
    let mut keep = |v: u32, out: &mut Vec<Vec3>| -> u32 {
        *kept[v as usize].get_or_insert_with(|| {
            out.push(positions[v as usize]);
            out.len() as u32 - 1
        })
    };
    let mut cut_points: HashMap<(u32, u32), u32> = HashMap::new();
    let mut cut = |a: u32, b: u32, out: &mut Vec<Vec3>| -> u32 {
        let key = (a.min(b), a.max(b));
        *cut_points.entry(key).or_insert_with(|| {
            let (da, db) = (side[key.0 as usize], side[key.1 as usize]);
            let t = da / (da - db);
            let (pa, pb) = (positions[key.0 as usize], positions[key.1 as usize]);
            out.push(pa + (pb - pa) * t);
            out.len() as u32 - 1
        })
    };

    let mut faces: Vec<Vec<u32>> = Vec::new();
    // Directed along the cap's own winding: the reverse of the clipped face's
    // edge along the cut.
    let mut segments: Vec<(u32, u32)> = Vec::new();
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        let n = ring.len();
        let inside = |i: usize| side[ring[i % n] as usize] <= 0.0;
        let Some(start) = (0..n).find(|i| !inside(*i) && inside(i + 1)) else {
            if inside(0) {
                faces.push(ring.iter().map(|v| keep(*v, &mut out)).collect());
            }
            continue;
        };
        // Its stretches on the kept side, each from where it comes in to
        // where it goes out again.
        let mut kept_runs: Vec<Vec<u32>> = Vec::new();
        for i in start..start + n {
            let (a, b) = (ring[i % n], ring[(i + 1) % n]);
            if !inside(i) && inside(i + 1) {
                kept_runs.push(vec![cut(a, b, &mut out)]);
            } else if let (true, Some(run)) = (inside(i), kept_runs.last_mut()) {
                run.push(keep(a, &mut out));
                if !inside(i + 1) {
                    run.push(cut(a, b, &mut out));
                }
            }
        }
        // The face runs from an end to a start along the cut.
        let after = joined_across(&kept_runs, &out);
        let mut done = vec![false; kept_runs.len()];
        for first in 0..kept_runs.len() {
            let mut poly: Vec<u32> = Vec::new();
            let mut at = first;
            while !std::mem::replace(&mut done[at], true) {
                poly.extend(&kept_runs[at]);
                let next = after[at];
                segments.push((kept_runs[next][0], kept_runs[at][kept_runs[at].len() - 1]));
                at = next;
            }
            if poly.len() >= 3 {
                faces.push(poly);
            }
        }
    }

    Some((out, faces, segments))
}

/// For each stretch of a cut face, the one its end goes on to along the cut.
/// A face with one is closed by it; one that is hollow along the cut, a wall
/// about a door, has several, which are in the face between the first and the
/// second of the places the cut crosses its edge, the third and the fourth.
fn joined_across(runs: &[Vec<u32>], points: &[Vec3]) -> Vec<usize> {
    let mut after: Vec<usize> = (0..runs.len()).collect();
    if runs.len() < 2 {
        return after;
    }
    let ends = |k: usize| [runs[k][0], runs[k][runs[k].len() - 1]].map(|v| points[v as usize]);
    let from = ends(0)[0];
    let far = (0..runs.len())
        .flat_map(ends)
        .max_by(|a, b| {
            a.distance_squared(from)
                .total_cmp(&b.distance_squared(from))
        })
        .unwrap_or(from);
    let way = (far - from).normalize_or_zero();
    // How far along the cut, whose, and whether it comes in there.
    let mut places: Vec<(f32, usize, bool)> = (0..runs.len())
        .flat_map(|k| {
            let [start, end] = ends(k).map(|p| (p - from).dot(way));
            [(start, k, true), (end, k, false)]
        })
        .collect();
    places.sort_by(|a, b| a.0.total_cmp(&b.0));
    for i in (0..places.len()).step_by(2) {
        // Two at one place, where an edge goes to a hole and back, come in
        // either order.
        if places[i].2 == places[i + 1].2 && i + 2 < places.len() {
            places.swap(i + 1, i + 2);
        }
        let (a, b) = (places[i], places[i + 1]);
        match (a.2, b.2) {
            (false, true) => after[a.1] = b.1,
            (true, false) => after[b.1] = a.1,
            // Not a face that lies in a plane: each on its own.
            _ => return (0..runs.len()).collect(),
        }
    }
    after
}

/// Where a plane cuts a mesh: each closed loop of the cut, in order, points
/// in the mesh's space. What a sketch's Intersect takes of a body. Empty
/// when the plane misses it.
pub fn section_loops(mesh: &MeshData, point: Vec3, normal: Vec3) -> Vec<Vec<Vec3>> {
    let Some((points, _, segments)) = clip(mesh, point, normal.normalize_or_zero()) else {
        return Vec::new();
    };
    chain_loops(&segments)
        .into_iter()
        .map(|l| l.iter().map(|i| points[*i as usize]).collect())
        .collect()
}

/// The cut's segments chained into closed loops; open chains (a cut
/// through an open surface) are left out.
fn chain_loops(segments: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let next: HashMap<u32, u32> = segments.iter().copied().collect();
    let mut used: HashMap<u32, bool> = HashMap::new();
    let mut loops: Vec<Vec<u32>> = Vec::new();
    for &(start, _) in segments {
        if used.get(&start).copied().unwrap_or(false) {
            continue;
        }
        let mut chain = vec![start];
        used.insert(start, true);
        let mut at = start;
        let closed = loop {
            let Some(&to) = next.get(&at) else {
                break false;
            };
            if to == start {
                break true;
            }
            if used.get(&to).copied().unwrap_or(false) {
                break false;
            }
            used.insert(to, true);
            chain.push(to);
            at = to;
        };
        if closed && chain.len() >= 3 {
            loops.push(chain);
        }
    }
    loops
}

/// Chains the cut's segments into loops and fills them, holes inside their
/// outlines, as triangles.
fn cap_faces(points: &[Vec3], segments: &[(u32, u32)], normal: Vec3, faces: &mut Vec<Vec<u32>>) {
    // An open chain is a cut through an open surface: nothing to close.
    let loops = chain_loops(segments);
    if loops.is_empty() {
        return;
    }
    // A basis in the plane, with the cap's normal as its up.
    let u = normal.any_orthonormal_vector();
    let v = normal.cross(u);
    let flat = |i: u32| {
        let p = points[i as usize];
        Vec2::new(p.dot(u), p.dot(v))
    };
    for [a, b, c] in fill_loops(loops, &flat) {
        faces.push(vec![a, b, c]);
    }
}

/// Fills closed loops lying in a plane, as triangles: loops running
/// counter-clockwise (as `flat` sees them) are outlines, the others holes,
/// each hole in the smallest outline around it.
pub(crate) fn fill_loops(loops: Vec<Vec<u32>>, flat: &impl Fn(u32) -> Vec2) -> Vec<[u32; 3]> {
    let mut out = Vec::new();
    for rings in group_loops(loops, flat) {
        let points: Vec<Vec<DVec2>> = rings
            .iter()
            .map(|r| r.iter().map(|i| flat(*i).as_dvec2()).collect())
            .collect();
        let index: Vec<u32> = rings.concat();
        for t in crate::earcut::triangulate(&points) {
            out.push(t.map(|i| index[i]));
        }
    }
    out
}

/// Twice a loop's area, positive when it runs counter-clockwise.
fn twice_area(points: &[Vec2]) -> f32 {
    (0..points.len())
        .map(|i| points[i].perp_dot(points[(i + 1) % points.len()]))
        .sum()
}

/// Closed loops in a plane sorted into regions: each an outline, which runs
/// counter-clockwise, followed by the holes in it, which run the other way.
/// A hole no outline is around is left out.
fn group_loops(loops: Vec<Vec<u32>>, flat: &impl Fn(u32) -> Vec2) -> Vec<Vec<Vec<u32>>> {
    let shape = |l: &[u32]| l.iter().map(|i| flat(*i)).collect::<Vec<Vec2>>();
    let mut outlines: Vec<(Vec<Vec2>, f32)> = Vec::new();
    let mut groups: Vec<Vec<Vec<u32>>> = Vec::new();
    let mut holes: Vec<(Vec<u32>, Vec2)> = Vec::new();
    for l in loops.into_iter().filter(|l| l.len() >= 3) {
        let points = shape(&l);
        let area = twice_area(&points);
        if area > 0.0 {
            outlines.push((points, area));
            groups.push(vec![l]);
        } else {
            holes.push((l, points[0]));
        }
    }
    for (hole, probe) in holes {
        let home = (0..groups.len())
            .filter(|i| contains(&outlines[*i].0, probe))
            .min_by(|a, b| outlines[*a].1.total_cmp(&outlines[*b].1));
        if let Some(i) = home {
            groups[i].push(hole);
        }
    }
    groups
}

/// Closed loops in a plane that run either way, sorted into regions as
/// [`group_loops`] does: which are holes is told by nesting — a loop inside
/// an odd number of others — and each is turned to run as its part wants.
pub(crate) fn nest_loops(
    mut loops: Vec<Vec<u32>>,
    flat: &impl Fn(u32) -> Vec2,
) -> Vec<Vec<Vec<u32>>> {
    loops.retain(|l| l.len() >= 3);
    let shapes: Vec<Vec<Vec2>> = loops
        .iter()
        .map(|l| l.iter().map(|i| flat(*i)).collect())
        .collect();
    for (i, l) in loops.iter_mut().enumerate() {
        let around = (0..shapes.len())
            .filter(|j| *j != i && contains(&shapes[*j], shapes[i][0]))
            .count();
        if (twice_area(&shapes[i]) > 0.0) != around.is_multiple_of(2) {
            l.reverse();
        }
    }
    group_loops(loops, flat)
}

/// Even-odd containment.
fn contains(polygon: &[Vec2], p: Vec2) -> bool {
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::mass_properties;
    use crate::primitives;

    fn volume(m: &MeshData) -> f64 {
        mass_properties(m, |p| p).volume
    }

    #[test]
    fn half_a_cube_is_half_its_volume_and_closed() {
        let m = section(&primitives::cube(2.0), Vec3::ZERO, Vec3::X, true);
        assert!((volume(&m) - 4.0).abs() < 1e-4, "{}", volume(&m));
        assert!(crate::measure::is_closed(&m));
        assert!(m.positions().iter().all(|p| p.x <= 1e-4));
        assert_eq!(m.validate(), Vec::new());
    }

    #[test]
    fn without_a_cap_the_cut_is_open() {
        let m = section(&primitives::cube(2.0), Vec3::ZERO, Vec3::X, false);
        assert!(!crate::measure::is_closed(&m));
    }

    #[test]
    fn a_plane_that_misses_leaves_the_mesh_alone() {
        let cube = primitives::cube(2.0);
        let m = section(&cube, Vec3::new(5.0, 0.0, 0.0), Vec3::X, true);
        assert_eq!(m.num_faces(), cube.num_faces());
    }

    #[test]
    fn a_tubes_section_is_a_ring_not_a_disc() {
        // A thick-walled tube: a torus cut through its middle has two round
        // holes' worth of cap, and a ring's cap where it is cut across the
        // ring. Here: a torus cut by the plane through its axis gives two
        // discs; cut across (normal along the axis) through the middle it
        // gives a ring, whose cap must leave the middle open.
        let torus = primitives::torus(1.0, 0.3, 48, 24);
        let full = volume(&torus);
        let half = section(&torus, Vec3::ZERO, Vec3::Z, true);
        assert!(
            crate::measure::is_closed(&half),
            "the ring is capped all round"
        );
        assert!(
            (volume(&half) - full * 0.5).abs() / full < 0.01,
            "{} of {full}",
            volume(&half)
        );
        // Nothing of the cap reaches the hole in the middle.
        let middle = half
            .positions()
            .iter()
            .filter(|p| p.z.abs() < 1e-4)
            .map(|p| (p.x * p.x + p.y * p.y).sqrt())
            .fold(f32::MAX, f32::min);
        assert!(middle > 0.6, "the cap stays on the ring: {middle}");
        let m = half.triangulate();
        let covered_hole = m.indices.as_chunks::<3>().0.iter().any(|t| {
            let c = t
                .iter()
                .map(|i| half.positions()[*i as usize])
                .sum::<Vec3>()
                / 3.0;
            c.z.abs() < 1e-4 && (c.x * c.x + c.y * c.y).sqrt() < 0.6
        });
        assert!(!covered_hole, "a triangle of the cap lies over the hole");
    }

    /// Plates with round holes away from the middle: what is filled is the
    /// plate less its holes, however long the plate and wherever they are.
    #[test]
    fn a_plate_is_filled_right_up_to_its_holes() {
        // Width, height, and each hole's radius and centre.
        type Plate = (f32, f32, &'static [(f32, f32, f32)]);
        let plates: [Plate; 4] = [
            (10.0, 1.0, &[(0.4, 3.0, 0.5)]),
            (4.0, 1.0, &[(0.25, 1.0, 0.5)]),
            (4.0, 4.0, &[(0.5, 1.0, 1.0)]),
            (4.0, 1.0, &[(0.25, 1.0, 0.5), (0.25, 3.0, 0.5)]),
        ];
        for (w, h, holes) in plates {
            let mut points = vec![
                Vec2::ZERO,
                Vec2::new(w, 0.0),
                Vec2::new(w, h),
                Vec2::new(0.0, h),
            ];
            let mut loops = vec![vec![0u32, 1, 2, 3]];
            let mut want = w * h;
            for (r, x, y) in holes {
                let start = points.len() as u32;
                let n = 32;
                // Clockwise, as a hole runs.
                points.extend((0..n).map(|i| {
                    let a = -std::f32::consts::TAU * i as f32 / n as f32;
                    Vec2::new(x + r * a.cos(), y + r * a.sin())
                }));
                loops.push((start..start + n).collect());
                want -= 0.5 * n as f32 * r * r * (std::f32::consts::TAU / n as f32).sin();
            }
            let tris = fill_loops(loops, &|i| points[i as usize]);
            let got: f32 = tris
                .iter()
                .map(|t| twice_area(&t.map(|i| points[i as usize])) * 0.5)
                .sum();
            assert!(
                (got - want).abs() < 1e-3,
                "{w} x {h} with {holes:?}: {got}, not {want}"
            );
        }
    }

    /// A wall with a doorway, whose faces go round the door in one ring: cut
    /// across the door it is two pieces, not one with a hole its size.
    #[test]
    fn a_hollow_face_is_cut_where_it_is() {
        // Seen from the front, 4 wide and 3 high, the door 1 by 2.
        let front = [
            (0.0, 0.0),
            (1.5, 0.0),
            (1.5, 2.0),
            (2.5, 2.0),
            (2.5, 0.0),
            (4.0, 0.0),
            (4.0, 3.0),
            (0.0, 3.0),
        ];
        let n = front.len() as u32;
        let points: Vec<Vec3> = [0.0, 0.5]
            .iter()
            .flat_map(|y| front.iter().map(|(x, z)| Vec3::new(*x, *y, *z)))
            .collect();
        let mut faces: Vec<Vec<u32>> = vec![(0..n).collect(), (n..2 * n).rev().collect()];
        for i in 0..n {
            let j = (i + 1) % n;
            faces.push(vec![j, i, i + n, j + n]);
        }
        let wall = MeshData::from_faces(points, &faces);
        assert!((volume(&wall) - 5.0).abs() < 1e-4, "{}", volume(&wall));
        for normal in [Vec3::Z, -Vec3::Z] {
            let at = Vec3::new(0.0, 0.0, 1.0);
            let loops = section_loops(&wall, at, normal);
            assert_eq!(loops.len(), 2, "{loops:?}");
            for l in &loops {
                let wide = l.iter().map(|p| p.x).fold(f32::MIN, f32::max)
                    - l.iter().map(|p| p.x).fold(f32::MAX, f32::min);
                assert!((wide - 1.5).abs() < 1e-5, "{l:?}");
            }
            let part = section(&wall, at, normal, true);
            assert!(crate::measure::is_closed(&part));
            let want = if normal.z > 0.0 { 1.5 } else { 3.5 };
            assert!((volume(&part) - want).abs() < 1e-4, "{}", volume(&part));
        }
    }

    #[test]
    fn a_long_bar_with_an_off_centre_bore_is_capped_when_cut_across_it() {
        // Cut across the bore, which is not in the middle of the bar: the
        // cap over the cut is where the filling went wrong.
        let mut bar = primitives::cube(1.0);
        for p in bar.positions_mut() {
            p.x *= 10.0;
        }
        let mut bore = primitives::cylinder(0.3, 2.0, 32);
        for p in bore.positions_mut() {
            p.x -= 2.0;
        }
        let bored = crate::modifiers::boolean(&bar, &bore, crate::modifiers::BooleanOp::Difference);
        let half = section(&bored, Vec3::ZERO, Vec3::Z, true);
        assert!(crate::measure::is_closed(&half), "the cap has gaps");
        assert!(
            (volume(&half) - volume(&bored) * 0.5).abs() < 1e-3,
            "{} of {}",
            volume(&half),
            volume(&bored)
        );
    }
}
