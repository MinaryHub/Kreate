//! The eyeballs, which are made rather than stored: a ball with the bulge of
//! a cornea, its poles at the pupil and at the back, so that its rings are
//! the pupil's and the iris's own.

use std::f32::consts::TAU;

use glam::{Quat, Vec2, Vec3};

/// Segments round the eye.
const ROUND: usize = 32;
/// The rings, in degrees from the middle of the pupil. Close together over
/// the cornea, which is what catches the light.
const RINGS: [f32; 15] = [
    4.0, 8.0, 12.0, 16.0, 20.0, 24.0, 27.0, 31.0, 38.0, 48.0, 62.0, 80.0, 105.0, 135.0, 160.0,
];
/// The ring the eye's middle is found again from, wide of the cornea.
const WIDE: usize = 11;
/// Where the cornea meets the white, in degrees.
const CORNEA: f32 = 29.0;
/// How far the cornea stands out, of the eye's radius.
const BULGE: f32 = 0.055;
/// The points of one eye: its rings and its two poles.
pub const POINTS: usize = RINGS.len() * ROUND + 2;
/// How far round the eye its iris reaches, in degrees.
pub const IRIS: f32 = 24.5;
/// How far out the two rings are that say where an eye is, of its radius.
const RING_OUT: f32 = 14.665 / 14.955;

/// One eye's points: the pupil's, the rings', and the back's.
pub fn points(front: Vec3, back: Vec3, out: &mut Vec<Vec3>) {
    let centre = (front + back) * 0.5;
    let radius = (front - back).length() * 0.5 / RING_OUT;
    let ahead = (front - back).normalize_or(Vec3::NEG_Y);
    // Right and up across the eye, as it is looked at.
    let right = Vec3::Z.cross(ahead).normalize_or(Vec3::X);
    let up = ahead.cross(right);
    let at = |degrees: f32, turn: f32| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let t = (1.0 - (degrees / CORNEA).powi(2)).max(0.0);
        let r = radius * (1.0 + BULGE * t * (2.0 - t));
        centre + (ahead * cos + (right * turn.cos() + up * turn.sin()) * sin) * r
    };
    out.push(at(0.0, 0.0));
    for degrees in RINGS {
        out.extend((0..ROUND).map(|k| at(degrees, k as f32 / ROUND as f32 * TAU)));
    }
    out.push(at(180.0, 0.0));
}

/// The middle of the eye whose points these start with.
pub fn centre(points: &[Vec3]) -> Vec3 {
    // As far from the back pole as from a ring whose own middle is on the
    // same line.
    let first = 1 + WIDE * ROUND;
    let middle = points[first..first + ROUND].iter().sum::<Vec3>() / ROUND as f32;
    let back = points[POINTS - 1];
    let rim = (points[first] - middle).length();
    let along = (middle - back).length().max(1e-9);
    let radius = (along * along + rim * rim) / (2.0 * along);
    back + (middle - back).normalize_or(Vec3::NEG_Y) * radius
}

/// How far from the middle of the eye's picture a point is that is `degrees`
/// from the pupil's. The iris has the most of it, having the most to show.
fn picture_radius(degrees: f32) -> f32 {
    0.5 * (degrees / 180.0).sqrt()
}

/// The other way round.
pub fn picture_degrees(radius: f32) -> f32 {
    (radius * 2.0).powi(2) * 180.0
}

/// One eye's faces, its points starting at `first`.
pub fn faces(first: u32, offsets: &mut Vec<u32>, corners: &mut Vec<u32>, uvs: &mut Vec<Vec2>) {
    let uv = |degrees: f32, k: f32| {
        let (sin, cos) = (k / ROUND as f32 * TAU).sin_cos();
        Vec2::splat(0.5) + Vec2::new(cos, -sin) * picture_radius(degrees)
    };
    let mut face = |f: &[(u32, Vec2)]| {
        corners.extend(f.iter().map(|c| first + c.0));
        uvs.extend(f.iter().map(|c| c.1));
        offsets.push(corners.len() as u32);
    };
    let ring = |r: usize, k: usize| 1 + (r * ROUND + k % ROUND) as u32;
    let last = RINGS.len() - 1;
    for k in 0..ROUND {
        let (a, b) = (k as f32, k as f32 + 1.0);
        face(&[
            (0, Vec2::splat(0.5)),
            (ring(0, k), uv(RINGS[0], a)),
            (ring(0, k + 1), uv(RINGS[0], b)),
        ]);
        for r in 0..last {
            face(&[
                (ring(r, k), uv(RINGS[r], a)),
                (ring(r + 1, k), uv(RINGS[r + 1], a)),
                (ring(r + 1, k + 1), uv(RINGS[r + 1], b)),
                (ring(r, k + 1), uv(RINGS[r], b)),
            ]);
        }
        face(&[
            (ring(last, k + 1), uv(RINGS[last], b)),
            (ring(last, k), uv(RINGS[last], a)),
            (POINTS as u32 - 1, uv(180.0, a + 0.5)),
        ]);
    }
}

/// How the left or the right eye turns for an expression that looks
/// somewhere; `None` for one that does not turn it.
pub fn look(expression: &str, left: bool) -> Option<Quat> {
    let way = expression.strip_prefix("eyeLook")?;
    let way = way.strip_suffix(if left { "Left" } else { "Right" })?;
    // Both face -Y, so turned about +Z an eye looks to +X, which is outwards
    // for the left.
    let out = if left { 32f32 } else { -32.0 };
    Some(match way {
        "Up" => Quat::from_rotation_x(-25f32.to_radians()),
        "Down" => Quat::from_rotation_x(30f32.to_radians()),
        "Out" => Quat::from_rotation_z(out.to_radians()),
        "In" => Quat::from_rotation_z(-out.to_radians()),
        _ => return None,
    })
}
