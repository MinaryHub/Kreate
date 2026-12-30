//! Walls, rooms and floor slabs, and the holes doors and windows need.

use kreate_math::{DVec2, Vec2, Vec3};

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

/// Slots of a wall: 0 the wall, 1 its skirting and cornice, 2 the front of
/// one whose faces are not of the same.
pub const WALL_SLOTS: [&str; 3] = ["Wall", "Skirting", "Outside Wall"];

/// A wall `length` long, `height` high and `thickness` thick, centred on
/// its origin along X, with the same trim on both its faces.
pub fn wall(length: f32, height: f32, thickness: f32, trim: WallTrim) -> MeshData {
    let l = length * 0.5;
    wall_along(
        &[v2(-l, 0.0), v2(l, 0.0)],
        false,
        height,
        thickness,
        trim,
        0,
    )
    .unwrap_or_else(|| Pieces::default().finish())
}

/// Points that lie on each other made one, and of a closed path the last
/// that is the first again.
fn told_once(path: &[Vec2], closed: bool) -> Vec<Vec2> {
    let mut path = path.to_vec();
    path.dedup_by(|a, b| a.distance(*b) < 1e-4);
    while closed && path.len() > 1 && path[0].distance(path[path.len() - 1]) < 1e-4 {
        path.pop();
    }
    path
}

/// Walls along a path that is their middle, their corners mitred, with the
/// same trim on both faces; the front is on the right of the way it runs, in
/// the slot `front`. `None` for a path of one point, or one that folds back on itself.
pub fn wall_along(
    path: &[Vec2],
    closed: bool,
    height: f32,
    thickness: f32,
    trim: WallTrim,
    front: i32,
) -> Option<MeshData> {
    let path = told_once(path, closed);
    let n = path.len();
    let sizes = [height, thickness];
    if n < 2 || !path.iter().all(|p| p.is_finite()) || sizes.iter().any(|v| v.is_nan() || *v <= 0.0)
    {
        return None;
    }
    let closed = closed && n > 2;
    let ways: Vec<Vec2> = (0..if closed { n } else { n - 1 })
        .map(|i| (path[(i + 1) % n] - path[i]).normalize())
        .collect();
    let corners = if closed { ways.len() } else { ways.len() - 1 };
    let folded = |i: usize| ways[i].dot(ways[(i + 1) % ways.len()]) < -0.95;
    if (0..corners).any(folded) {
        return None;
    }
    let mut p = Pieces::default();
    let t = thickness * 0.5;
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
        slots.push(if face[i - 1].1 { 1 } else { front });
    }
    let path: Vec<Vec3> = path.iter().map(|q| v(q.x, q.y, 0.0)).collect();
    p.moulding_of(&path, Vec3::Z, &profile, closed, &slots, true);
    Some(p.finish())
}

/// One stretch of a wall's middle, from one end to the other: straight, or
/// bent round an arc. Its front is on the right of the way it runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stretch {
    pub from: DVec2,
    pub to: DVec2,
    /// How far the middle of a bent one stands off the straight line between
    /// its ends, towards its front; below zero to its back.
    pub bow: f64,
}

impl Stretch {
    pub fn straight(from: DVec2, to: DVec2) -> Self {
        Self { from, to, bow: 0.0 }
    }

    /// The straight way from its start to its end.
    pub fn along(&self) -> DVec2 {
        (self.to - self.from).normalize_or(DVec2::X)
    }

    /// The arc it is bent round, `None` for a straight one: its middle, its
    /// radius, where on it the stretch starts and how far round it goes.
    pub fn arc(&self) -> Option<(DVec2, f64, f64, f64)> {
        let chord = self.from.distance(self.to);
        let bow = self.bow.abs();
        if bow < 1e-6 || chord < 1e-6 || !bow.is_finite() {
            return None;
        }
        let radius = (chord * chord * 0.25 + bow * bow) / (2.0 * bow);
        // The middle is on the other side of the line than the bow goes.
        let right = -self.along().perp();
        let side = self.bow.signum();
        let centre = (self.from + self.to) * 0.5 + right * side * (bow - radius);
        let turn = 4.0 * (2.0 * bow / chord).atan();
        let start = (self.from - centre).to_angle();
        Some((centre, radius, start, turn * side))
    }

    pub fn length(&self) -> f64 {
        match self.arc() {
            Some((_, radius, _, turn)) => radius * turn.abs(),
            None => self.from.distance(self.to),
        }
    }

    /// The point `x` along it, and the way it runs there.
    pub fn at(&self, x: f64) -> (DVec2, DVec2) {
        match self.arc() {
            Some((centre, radius, start, turn)) => {
                let out = DVec2::from_angle(start + turn.signum() * x / radius);
                (centre + out * radius, out.perp() * turn.signum())
            }
            None => (self.from + self.along() * x, self.along()),
        }
    }

    /// How far along it a point is, past its ends too, and how far off.
    pub fn locate(&self, p: DVec2) -> (f64, f64) {
        let x = match self.arc() {
            Some((centre, radius, start, turn)) => {
                let middle = start + turn * 0.5;
                // From the middle of the arc, no further than half round.
                let off = DVec2::from_angle(middle).angle_to(p - centre);
                (turn.abs() * 0.5 + off * turn.signum()) * radius
            }
            None => (p - self.from).dot(self.along()),
        };
        let on = self.at(x.clamp(0.0, self.length())).0;
        (x, on.distance(p))
    }

    /// Points along it, close enough together that a bent one is smooth.
    pub fn points(&self) -> Vec<DVec2> {
        let Some((_, radius, _, turn)) = self.arc() else {
            return vec![self.from, self.to];
        };
        // No more than 5°, nor 2 mm off the arc.
        let each = (2.0 * (1.0 - 0.002 / radius).clamp(-1.0, 1.0).acos()).clamp(0.01, 0.0873);
        let n = ((turn.abs() / each).ceil() as usize).clamp(2, 256);
        (0..=n)
            .map(|k| self.at(self.length() * k as f64 / n as f64).0)
            .collect()
    }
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

    /// A path of walls is one solid with mitred corners: as much of it as its
    /// middle is long, whichever way it turns.
    #[test]
    fn walls_along_a_path_are_one_solid() {
        let path = [v2(0.0, 0.0), v2(4.0, 0.0), v2(4.0, 3.0), v2(6.0, 5.0)];
        let m = wall_along(&path, false, 2.5, 0.2, BARE, 0).expect("walls");
        let long = 4.0 + 3.0 + 8f64.sqrt();
        let vol = closed_with_volume(&m);
        assert!((vol - long * 2.5 * 0.2).abs() < 1e-3, "{vol}");
        // Closed, it goes round.
        let round = wall_along(&path[..3], true, 2.5, 0.2, BARE, 0).expect("walls");
        let vol = closed_with_volume(&round);
        assert!((vol - 12.0 * 2.5 * 0.2).abs() < 1e-3, "{vol}");
        assert!(wall_along(&path[..1], false, 2.5, 0.2, BARE, 0).is_none());
        let folded = [v2(0.0, 0.0), v2(4.0, 0.0), v2(0.0, 0.1)];
        assert!(wall_along(&folded, false, 2.5, 0.2, BARE, 0).is_none());
    }

    #[test]
    fn a_stretch_is_bent_round_an_arc() {
        let near = |a: DVec2, b: DVec2| a.distance(b) < 1e-9;
        for bow in [2.0, -2.0, 0.3, 3.5] {
            // Along X, so its front is towards −Y.
            let s = Stretch {
                from: DVec2::new(-2.0, 1.0),
                to: DVec2::new(2.0, 1.0),
                bow,
            };
            let long = s.length();
            assert!(
                near(s.at(0.0).0, s.from) && near(s.at(long).0, s.to),
                "{bow}"
            );
            let (middle, way) = s.at(long * 0.5);
            assert!(near(middle, DVec2::new(0.0, 1.0 - bow)), "{bow}: {middle}");
            assert!(near(way, DVec2::X), "{bow}: {way}");
            for x in [0.1, 0.4, 0.9] {
                let (p, _) = s.at(long * x);
                let (at, off) = s.locate(p + DVec2::Y * 1e-12);
                assert!((at - long * x).abs() < 1e-6 && off < 1e-6, "{bow}: {at}");
            }
            let points = s.points();
            assert!(near(points[0], s.from) && near(points[points.len() - 1], s.to));
        }
        let half = Stretch {
            from: DVec2::X * -2.0,
            to: DVec2::X * 2.0,
            bow: 2.0,
        };
        assert!((half.length() - 2.0 * std::f64::consts::PI).abs() < 1e-9);
        let straight = Stretch::straight(DVec2::ZERO, DVec2::X * 3.0);
        assert_eq!(straight.locate(DVec2::new(1.0, -2.0)), (1.0, 2.0));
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
