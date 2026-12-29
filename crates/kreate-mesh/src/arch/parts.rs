//! Parts that doors, windows and railings share: architraves, hinges,
//! handles, sheets of glass.

use kreate_math::{Vec2, Vec3};

use super::pieces::{exceeds, v, v2, within, Pieces};
use super::wall::TRIM;

/// How far an architrave starts from the edge of the opening it goes round.
const REVEAL: f32 = 0.006;
/// How far it stands off the wall.
pub(super) const ARCHITRAVE: f32 = 0.016;

/// An architrave round three sides of an opening `x0` to `x1`, from `z0` up
/// over `z1`, on the wall's face at `y`; `facing` is −1 on the front, 1 on
/// the back.
pub(super) fn architrave(
    p: &mut Pieces,
    (x0, x1): (f32, f32),
    (z0, z1): (f32, f32),
    y: f32,
    facing: f32,
    width: f32,
) {
    if !exceeds(width, 0.004) {
        return;
    }
    let (w, t) = (width, ARCHITRAVE);
    // Thin at the opening, a quirk, then a slow swell to the outer edge.
    let profile = [
        v2(0.0, 0.0),
        v2(0.0, t * 0.5),
        v2(0.002, t * 0.62),
        v2(w * 0.14, t * 0.62),
        v2(w * 0.17, t * 0.5),
        v2(w * 0.2, t * 0.62),
        v2(w * 0.55, t * 0.8),
        v2(w * 0.82, t * 0.98),
        v2(w * 0.93, t),
        v2(w * 0.985, t * 0.9),
        v2(w, t * 0.7),
        v2(w, 0.0),
    ];
    let (x0, x1, z1) = (x0 - REVEAL, x1 + REVEAL, z1 + REVEAL);
    let mut path = [v(x1, y, z0), v(x1, y, z1), v(x0, y, z1), v(x0, y, z0)];
    if facing > 0.0 {
        path.reverse();
    }
    p.moulding(&path, Vec3::Y * facing, &profile, false, TRIM);
}

/// The knuckle of a butt hinge, `height` high about `at`, its pin along
/// `axis`.
pub(super) fn hinge(p: &mut Pieces, at: Vec3, axis: Vec3, height: f32, radius: f32, slot: i32) {
    let h = height * 0.5;
    let profile = [
        (0.0, -h - radius * 0.7),
        (radius * 0.7, -h - radius * 0.5),
        (radius * 0.75, -h),
        (radius, -h),
        (radius, h),
        (radius * 0.75, h),
        (radius * 0.7, h + radius * 0.5),
        (0.0, h + radius * 0.7),
    ];
    p.turned(&profile, at, axis, 14, slot);
}

/// A round plate on a face: a handle's rose, a lock's, a railing's foot.
pub(super) fn rose(p: &mut Pieces, at: Vec3, out: Vec3, radius: f32, thick: f32, slot: i32) {
    let profile = [
        (0.0, -0.001),
        (radius, -0.001),
        (radius, thick * 0.6),
        (radius * 0.94, thick),
        (0.0, thick),
    ];
    p.turned(&profile, at, out, 24, slot);
}

/// A lever handle on a face at `at`: a rose, a neck standing `out` of it and
/// a bar toward `along`, its end turned back to the door so that a sleeve
/// does not catch on it.
pub(super) fn lever(p: &mut Pieces, at: Vec3, out: Vec3, along: Vec3, length: f32, slot: i32) {
    rose(p, at, out, 0.026, 0.008, slot);
    let (reach, bend) = (0.05, 0.014);
    let path = [
        at + out * 0.004,
        at + out * (reach - bend),
        at + out * (reach - bend * 0.3) + along * bend * 0.3,
        at + out * reach + along * bend,
        at + out * reach + along * (length - bend),
        at + out * (reach - bend * 0.3) + along * (length - bend * 0.3),
        at + out * (reach - bend) + along * length,
        at + out * 0.022 + along * length,
    ];
    p.tube(&path, 0.0095, 1, slot);
}

/// A lock's cylinder in its rose.
pub(super) fn cylinder_lock(p: &mut Pieces, at: Vec3, out: Vec3, slot: i32) {
    rose(p, at, out, 0.026, 0.008, slot);
    p.rod(at, at + out * 0.0105, 0.0085, slot);
}

/// A door knob on its rose.
pub(super) fn knob(p: &mut Pieces, at: Vec3, out: Vec3, slot: i32) {
    rose(p, at, out, 0.03, 0.007, slot);
    let profile = [
        (0.0, 0.0),
        (0.011, 0.0),
        (0.011, 0.02),
        (0.013, 0.026),
        (0.022, 0.032),
        (0.0265, 0.04),
        (0.0275, 0.047),
        (0.0255, 0.055), // srgb-exempt: metres
        (0.019, 0.061),
        (0.01, 0.0635),
        (0.0, 0.064),
    ];
    p.turned(&profile, at, out, 24, slot);
}

/// An upright bar to pull, on two posts, about `at`.
pub(super) fn pull(p: &mut Pieces, at: Vec3, out: Vec3, height: f32, slot: i32) {
    let (h, reach) = (Vec3::Z * height * 0.5, out * 0.055); // srgb-exempt: metres
    p.rod(at + reach - h, at + reach + h, 0.0125, slot);
    for s in [-0.72, 0.72] {
        let foot = at + h * s;
        p.rod(foot, foot + reach, 0.008, slot);
        rose(p, foot, out, 0.016, 0.004, slot);
    }
}

/// A finger pull let into a sliding leaf: a plate with a rim round it. It
/// faces `out` along Y.
pub(super) fn flush_pull(p: &mut Pieces, at: Vec3, out: f32, height: f32, slot: i32) {
    let (w, h) = (0.02, height * 0.5);
    let off = |y: f32| at + Vec3::Y * out * y;
    p.cuboid(off(-0.001) - v(w, 0.0, h), off(0.0006) + v(w, 0.0, h), slot);
    let rim = [
        v2(-0.005, 0.0),
        v2(-0.004, 0.002),
        v2(0.0, 0.0025),
        v2(0.001, 0.0),
    ];
    let (x, z) = ((at.x - w, at.x + w), (at.z - h, at.z + h));
    p.frame(x, z, at.y, out, &rim, slot);
}

/// How a unit of glass is made up.
#[derive(Clone, Copy, Debug)]
pub(super) struct Glazing {
    /// Sheets, and how thick each is.
    pub sheets: u32,
    pub sheet: f32,
    /// The slots of the glass and of the bar that holds the sheets apart.
    pub glass: i32,
    pub spacer: i32,
}

impl Glazing {
    /// `total` thickness of glass in one to three sheets.
    pub(super) fn new(sheets: u32, total: f32, glass: i32, spacer: i32) -> Self {
        let sheets = sheets.clamp(1, 3);
        Self {
            sheets,
            sheet: within(total, 0.001, 0.2) / sheets as f32,
            glass,
            spacer,
        }
    }

    /// Glazes an opening, the unit's middle at `y`, no thicker than `room`;
    /// its edges are set into what is round it. Cut flush, each edge lay in
    /// the face it met, and two faces in one plane are drawn in turn as the
    /// view moves: the frame's edge flickered through the glass. Gives how
    /// thick the unit came out.
    pub(super) fn fill(
        &self,
        p: &mut Pieces,
        (x0, x1): (f32, f32),
        (z0, z1): (f32, f32),
        y: f32,
        room: f32,
        set_in: f32,
    ) -> f32 {
        let n = self.sheets as f32;
        let room = room.max(0.001);
        let sheet = self.sheet.min(room / (n * 2.0 - 1.0));
        let gap = if self.sheets > 1 {
            ((room - sheet * n) / (n - 1.0)).min(0.016)
        } else {
            0.0
        };
        let whole = sheet * n + gap * (n - 1.0);
        for i in 0..self.sheets {
            let a = y - whole * 0.5 + (sheet + gap) * i as f32;
            p.cuboid_along(
                v(x0 - set_in, a, z0 - set_in),
                v(x1 + set_in, a + sheet, z1 + set_in),
                Vec3::X,
                self.glass,
            );
            if i > 0 && gap > 0.002 {
                // The bar between them, just showing past the rebate.
                let (inner, outer) = (-0.003, set_in * 0.6);
                let bar = [
                    v2(inner, 0.0002),
                    v2(outer, 0.0002),
                    v2(outer, gap - 0.0002),
                    v2(inner, gap - 0.0002),
                ];
                p.frame((x0, x1), (z0, z1), a, -1.0, &bar, self.spacer);
            }
        }
        whole
    }
}

/// A thin wedge that holds a pane in its rebate, round it on one face: `y`
/// is the pane's face, `size` how wide the wedge is on it and how far out it
/// goes from it.
pub(super) fn bead(
    p: &mut Pieces,
    x: (f32, f32),
    z: (f32, f32),
    y: f32,
    facing: f32,
    size: (f32, f32),
    slot: i32,
) {
    let (width, depth) = size;
    if !exceeds(width.min(depth), 0.0005) {
        return;
    }
    let profile: [Vec2; 5] = [
        v2(0.002, -0.0004),
        v2(0.002, depth),
        v2(-width * 0.25, depth),
        v2(-width, depth * 0.25),
        v2(-width, -0.0004),
    ];
    p.frame(x, z, y, facing, &profile, slot);
}
