//! Walls, rooms and floor slabs, and the holes doors and windows need.

use kreate_math::{Vec2, Vec3};

use super::pieces::{v, v2, within, Pieces};
use crate::attribute::names;
use crate::mesh_data::MeshData;

/// What runs along a wall's foot and its head, by height; zero for none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WallTrim {
    pub skirting: f32,
    pub cornice: f32,
}

/// How far a skirting stands off its wall.
pub const SKIRTING_THICKNESS: f32 = 0.014;

/// One face of a wall from its foot to its head, as steps off the face and
/// heights, and whether what starts at each is trim.
fn face_of(height: f32, trim: WallTrim) -> Vec<(Vec2, bool)> {
    let skirting = within(trim.skirting, 0.0, height * 0.4);
    let cornice = within(trim.cornice, 0.0, height * 0.3);
    let mut points = Vec::new();
    if skirting > 0.005 {
        let (e, bevel) = (SKIRTING_THICKNESS, (skirting * 0.15).min(0.012));
        points.push((v2(e, 0.0), true));
        points.push((v2(e, skirting - bevel), true));
        points.push((v2(e * 0.45, skirting), true));
        points.push((v2(0.0, skirting), false));
    } else {
        points.push((v2(0.0, 0.0), false));
    }
    if cornice > 0.005 {
        // A cove between two small steps.
        let c = cornice;
        points.push((v2(0.0, height - c), true));
        points.push((v2(c * 0.12, height - c), true));
        points.push((v2(c * 0.12, height - c * 0.88), true));
        for i in 1..6 {
            let a = std::f32::consts::FRAC_PI_2 * i as f32 / 6.0;
            let (sin, cos) = a.sin_cos();
            points.push((
                v2(c * (0.8 - 0.68 * cos), height - c * (0.88 - 0.68 * sin)),
                true,
            ));
        }
        points.push((v2(c * 0.8, height - c * 0.2), true));
        points.push((v2(c * 0.92, height - c * 0.2), true));
        points.push((v2(c * 0.92, height), false));
    } else {
        points.push((v2(0.0, height), false));
    }
    points
}

/// Slots of a wall: 0 the wall, 1 its skirting and cornice.
pub const WALL_SLOTS: [&str; 2] = ["Wall", "Skirting"];

/// A wall `length` long, `height` high and `thickness` thick, centred on
/// its origin along X, with the same trim on both its faces.
pub fn wall(length: f32, height: f32, thickness: f32, trim: WallTrim) -> MeshData {
    let mut p = Pieces::default();
    if length <= 0.0 || height <= 0.0 || thickness <= 0.0 {
        return p.finish();
    }
    let (l, t) = (length * 0.5, thickness * 0.5);
    let face = face_of(height, trim);
    let mut profile = Vec::new();
    let mut slots = Vec::new();
    // Up one face and down the other, starting so that the foot is first.
    let last = face.len() - 1;
    slots.push(0);
    profile.push(v2(t, 0.0) + v2(face[0].0.x, 0.0));
    for (i, (q, _)) in face.iter().enumerate() {
        profile.push(v2(-t - q.x, q.y));
        slots.push(if i < last { i32::from(face[i].1) } else { 0 });
    }
    for (i, (q, _)) in face.iter().enumerate().skip(1).rev() {
        profile.push(v2(t + q.x, q.y));
        slots.push(i32::from(face[i - 1].1));
    }
    p.moulding_of(
        &[v(-l, 0.0, 0.0), v(l, 0.0, 0.0)],
        Vec3::Z,
        &profile,
        false,
        &slots,
        true,
    );
    p.finish()
}

/// A polygon's area, above zero when it runs anticlockwise.
pub fn signed_area(p: &[Vec2]) -> f32 {
    (0..p.len())
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f32>()
        * 0.5
}

/// A closed outline moved `by` outwards, its corners mitred: a room's inside
/// to its outside. Anticlockwise, whichever way it came; `None` for one that
/// has no inside, or a corner folded back on itself.
pub fn offset_outline(outline: &[Vec2], by: f32) -> Option<(Vec<Vec2>, Vec<Vec2>)> {
    let mut inner = outline.to_vec();
    inner.dedup_by(|a, b| a.distance(*b) < 1e-4);
    if inner.len() > 1 && inner[0].distance(inner[inner.len() - 1]) < 1e-4 {
        inner.pop();
    }
    let area = signed_area(&inner);
    if inner.len() < 3 || !area.is_finite() || area.abs() < 1e-4 {
        return None;
    }
    if area < 0.0 {
        inner.reverse();
    }
    let n = inner.len();
    let mut outer = Vec::with_capacity(n);
    for i in 0..n {
        let before = (inner[i] - inner[(i + n - 1) % n]).normalize();
        let after = (inner[(i + 1) % n] - inner[i]).normalize();
        let out = |d: Vec2| Vec2::new(d.y, -d.x);
        let (a, b) = (out(before), out(after));
        // The corner lies `by` off both walls.
        let along = 1.0 + a.dot(b);
        if along < 0.05 {
            return None;
        }
        outer.push(inner[i] + (a + b) * (by / along));
    }
    Some((inner, outer))
}

/// Slots of a room's walls: 0 the inside, 1 the outside, 2 the skirting and
/// the cornice.
pub const ROOM_SLOTS: [&str; 3] = ["Wall", "Outside Wall", "Skirting"];

/// The walls round a room, one closed ring with mitred corners: `outline` is
/// the inside of the room, which is what is measured in one. The trim is on
/// the inside, in one piece with the walls, so a door set in them cuts it.
pub fn room(outline: &[Vec2], height: f32, thickness: f32, trim: WallTrim) -> Option<MeshData> {
    let (inner, _) = offset_outline(outline, thickness)?;
    let mut p = Pieces::default();
    let face = face_of(height, trim);
    let mut profile = Vec::new();
    let mut slots = Vec::new();
    let last = face.len() - 1;
    for (i, (q, trim)) in face.iter().enumerate() {
        profile.push(v2(-q.x, q.y));
        slots.push(if *trim && i < last { 2 } else { 0 });
    }
    profile.push(v2(thickness, height));
    slots.push(1);
    profile.push(v2(thickness, 0.0));
    slots.push(0);
    let path: Vec<Vec3> = inner.iter().map(|q| v(q.x, q.y, 0.0)).collect();
    p.moulding_of(&path, Vec3::Z, &profile, true, &slots, true);
    Some(p.finish())
}

/// The slot of a door's or a window's trim: its architrave and its boards,
/// which lie over the wall round the hole and are not in it.
pub const TRIM: i32 = 3;

/// The hole a door or a window needs in its wall, in its own space: the box
/// round its frame, without the architrave, the sill or the handles that
/// stand out of it.
///
/// Read off the mesh, so one stretched or edited by hand has the hole it
/// shows: the frame's head is the highest thing in it but the architrave,
/// and its first jamb goes down as far as the hole does.
pub fn opening(mesh: &MeshData) -> Option<(Vec3, Vec3)> {
    const NEAR: f32 = 1e-4;
    let points = mesh.positions();
    let slots = mesh.attributes().get_i32(names::MATERIAL_INDEX);
    let mut inside = vec![slots.is_none(); points.len()];
    if let Some(slots) = slots {
        for (corners, _) in mesh.faces().zip(slots).filter(|(_, s)| **s != TRIM) {
            for c in corners {
                inside[*c as usize] = true;
            }
        }
    }
    let frame = || {
        points
            .iter()
            .zip(&inside)
            .filter(|(_, i)| **i)
            .map(|(p, _)| p)
    };
    let top = frame().map(|p| p.z).reduce(f32::max)?;
    let head = || frame().filter(|p| top - p.z < NEAR);
    let lo = head().copied().reduce(Vec3::min)?;
    let hi = head().copied().reduce(Vec3::max)?;
    let bottom = frame()
        .filter(|p| (p.x - lo.x).abs() < NEAR)
        .map(|p| p.z)
        .reduce(f32::min)?;
    let (lo, hi) = (Vec3::new(lo.x, lo.y, bottom), hi);
    ((hi - lo).min_element() > NEAR).then_some((lo, hi))
}

/// A floor slab `width` × `length`, `thickness` thick, its top at the
/// origin — the level it is the floor of.
pub fn slab(width: f32, length: f32, thickness: f32) -> MeshData {
    let mut p = Pieces::default();
    p.cuboid(
        v(-width * 0.5, -length * 0.5, -thickness),
        v(width * 0.5, length * 0.5, 0.0),
        0,
    );
    p.finish()
}

/// A floor slab of any outline, its top at the origin.
pub fn slab_of(outline: &[Vec2], thickness: f32) -> MeshData {
    let mut p = Pieces::default();
    p.prism_z(outline, -thickness, 0.0, 0);
    p.finish()
}

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::closed_with_volume;
    use super::*;

    const BARE: WallTrim = WallTrim {
        skirting: 0.0,
        cornice: 0.0,
    };
    const DRESSED: WallTrim = WallTrim {
        skirting: 0.1,
        cornice: 0.08,
    };

    fn slots(m: &MeshData) -> &[i32] {
        m.attributes().get_i32(names::MATERIAL_INDEX).unwrap()
    }

    #[test]
    fn a_wall_is_its_box() {
        let m = wall(4.0, 2.7, 0.2, BARE);
        let vol = closed_with_volume(&m);
        assert!((vol - 4.0 * 2.7 * 0.2).abs() < 1e-4, "{vol}");
        let b = m.bounds();
        assert!(b.min.z.abs() < 1e-6 && (b.max.z - 2.7).abs() < 1e-5);
        assert_eq!(m.num_faces(), 6);
        assert!(slots(&m).iter().all(|s| *s == 0));
    }

    /// The skirting and the cornice stand off both faces of a wall and the
    /// inside of a room, in a slot of their own, and the solid is still one.
    #[test]
    fn a_wall_and_a_room_have_their_trim() {
        let m = wall(4.0, 2.7, 0.2, DRESSED);
        assert!(closed_with_volume(&m) > 4.0 * 2.7 * 0.2);
        let b = m.bounds();
        assert!((b.max.y - (0.1 + 0.08 * 0.92)).abs() < 1e-5, "{}", b.max.y);
        assert!((b.max.y + b.min.y).abs() < 1e-6);
        for f in 0..m.num_faces() {
            let ring = m.face_verts(f);
            let mid = ring
                .iter()
                .map(|c| m.positions()[*c as usize])
                .sum::<Vec3>()
                / ring.len() as f32;
            let foot = mid.z > 1e-3 && mid.z < 0.1 - 1e-4;
            if foot && mid.x.abs() < 1.9 {
                assert_eq!(slots(&m)[f as usize], 1, "{mid}");
            }
            if mid.z > 0.11 && mid.z < 2.6 {
                assert_eq!(slots(&m)[f as usize], 0, "{mid}");
            }
        }
        let plan = [v2(-2., -1.), v2(2., -1.), v2(2., 1.), v2(-2., 1.)];
        let plain = room(&plan, 2.4, 0.15, BARE).unwrap();
        let bare = closed_with_volume(&plain);
        assert!((bare - (4.3 * 2.3 - 8.0) * 2.4).abs() < 1e-4, "{bare}");
        let dressed = room(&plan, 2.4, 0.15, DRESSED).unwrap();
        assert!(closed_with_volume(&dressed) > bare);
        assert_eq!(plain.bounds().max, dressed.bounds().max, "only inside");
        assert!(slots(&dressed).contains(&2) && !slots(&plain).contains(&2));
        let outside = slots(&dressed).iter().filter(|s| **s == 1).count();
        assert_eq!(outside, 4);
    }

    #[test]
    fn a_slab_has_its_top_at_the_floor() {
        let m = slab(4.0, 5.0, 0.2);
        closed_with_volume(&m);
        assert!(m.bounds().max.z.abs() < 1e-6);
        closed_with_volume(&slab_of(&[v2(0., 0.), v2(0., 1.), v2(1., 0.)], 0.2));
    }
}
