//! Windows: a lining as deep as the wall, a frame toward its outer face, and
//! fixed panes or sashes that open, with their glass in one sheet or more.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use kreate_math::{Quat, Vec3};

use super::parts::{architrave, bead, flush_pull, hinge, Glazing};
use super::pieces::{exceeds, turned_about, v, v2, within, Pieces};
use super::wall::TRIM;
use crate::mesh_data::MeshData;

/// Slots of a window: 0 the frame, 1 the glass, 2 its handles, hinges and
/// tracks, 3 the sill, the inner board and the architrave.
pub const WINDOW_SLOTS: [&str; 4] = ["Window Frame", "Glass", "Window Metal", "Window Trim"];
const FRAME: i32 = 0;
const GLASS: i32 = 1;
const METAL: i32 = 2;

/// How a window opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowStyle {
    /// It does not: panes in the frame.
    Fixed,
    /// Sashes hung at their sides.
    Casement,
    /// Sashes that slide past one another.
    Sliding,
    /// Sashes hung at the top; opening inward, tilted from the foot.
    Awning,
    /// Pairs of sashes, one over the other, the lower sliding up.
    Hung,
}

/// A window, as its parameters say it.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub width: f32,
    pub height: f32,
    /// The lining's depth — the wall's — and the frame's width.
    pub depth: f32,
    pub frame: f32,
    /// Its bottom's height above the floor.
    pub sill_height: f32,
    pub style: WindowStyle,
    /// Sashes side by side, where it opens.
    pub sashes: u32,
    /// How far it is open: 0 shut, 1 as far as it goes.
    pub open: f32,
    /// It opens into the room, toward +Y.
    pub swing_in: bool,
    /// Panes across and up, over the whole window.
    pub columns: u32,
    pub rows: u32,
    /// The mullions' and transoms' width.
    pub bar: f32,
    /// The glass's thickness, all its sheets together, and how many.
    pub glass: f32,
    pub sheets: u32,
    /// How far the sill stands out in front; zero for none.
    pub sill: f32,
    /// The architrave's width inside, over a board; zero for neither.
    pub casing: f32,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            width: 1.2,
            height: 1.4,
            depth: 0.15,
            frame: 0.06,
            sill_height: 0.9,
            style: WindowStyle::Casement,
            sashes: 2,
            open: 0.0,
            swing_in: false,
            columns: 2,
            rows: 1,
            bar: 0.036,
            glass: 0.008,
            sheets: 2,
            sill: 0.04,
            casing: 0.06,
        }
    }
}

/// How far a sash is clear of its frame.
const GAP: f32 = 0.003;

/// From side to side, and from foot to head.
type Hole = ((f32, f32), (f32, f32));

/// `hole` made `by` smaller all round.
fn inset((x, z): Hole, by: f32) -> Hole {
    ((x.0 + by, x.1 - by), (z.0 + by, z.1 - by))
}

/// The less of its width and its height.
fn small((x, z): Hole) -> f32 {
    (x.1 - x.0).min(z.1 - z.0)
}

pub fn window(s: &Window) -> MeshData {
    let mut p = Pieces::default();
    let (w, d, f) = (s.width * 0.5, s.depth * 0.5, s.frame);
    let (z0, z1) = (s.sill_height, s.sill_height + s.height);
    // The lining, through the whole wall: what the wall is opened for.
    let t = 0.018f32.min(f * 0.3);
    p.cuboid(v(-w, -d, z0), v(-w + t, d, z1), FRAME);
    p.cuboid(v(w - t, -d, z0), v(w, d, z1), FRAME);
    p.cuboid(v(-w + t, -d, z0), v(w - t, d, z0 + t), FRAME);
    p.cuboid(v(-w + t, -d, z1 - t), v(w - t, d, z1), FRAME);

    // The frame in it, a little in from the outer face.
    let sliding = matches!(s.style, WindowStyle::Sliding | WindowStyle::Hung);
    let deep = if sliding { 0.1f32 } else { 0.07 }.min(s.depth);
    let y0 = -d + ((s.depth - deep) * 0.5).clamp(0.0, 0.03);
    let hole = ((-w + f, w - f), (z0 + f, z1 - f));
    let (e, wide) = (0.002f32.min(deep * 0.1), f - t);
    let profile = [
        v2(e, 0.0),
        v2(wide, 0.0),
        v2(wide, deep),
        v2(e, deep),
        v2(0.0, deep - e),
        v2(0.0, e),
    ];
    p.frame(hole.0, hole.1, y0, 1.0, &profile, FRAME);

    let make = Make {
        s,
        y: (y0, y0 + deep),
        unit: Glazing::new(s.sheets, s.glass, GLASS, METAL),
        open: within(s.open, 0.0, 1.0),
    };
    if exceeds(small(hole), 0.0) {
        match s.style {
            WindowStyle::Fixed => make.fixed(&mut p, hole),
            WindowStyle::Sliding => make.sliding(&mut p, hole),
            _ => {
                for (i, cell) in make.cells(&mut p, hole).into_iter().enumerate() {
                    match s.style {
                        WindowStyle::Hung => make.hung(&mut p, cell),
                        WindowStyle::Awning => make.awning(&mut p, cell),
                        _ => make.casement(&mut p, cell, i % 2 == 0),
                    }
                }
            }
        }
    }
    outer_sill(&mut p, s, t, y0);
    inner_board(&mut p, s, t, y0 + deep);
    p.finish()
}

struct Make<'a> {
    s: &'a Window,
    /// The frame's outer and inner faces.
    y: (f32, f32),
    unit: Glazing,
    open: f32,
}

impl Make<'_> {
    /// Panes set straight in the frame, bars between them.
    fn fixed(&self, p: &mut Pieces, hole: Hole) {
        let s = self.s;
        let (cols, rows) = (s.columns.clamp(1, 12), s.rows.clamp(1, 12));
        let ((x0, x1), (h0, h1)) = hole;
        let bar = within(s.bar, 0.001, small(hole) / cols.max(rows) as f32 * 0.6);
        let (step, rise) = ((x1 - x0 + bar) / cols as f32, (h1 - h0 + bar) / rows as f32);
        let deep = self.y.1 - self.y.0;
        let (a, b) = (self.y.0 + deep * 0.08, self.y.1 - deep * 0.08);
        for c in 1..cols {
            let x = x0 + step * c as f32;
            p.block(v(x - bar, a, h0), v(x, b, h1), 0.002, FRAME);
        }
        for c in 0..cols {
            let x = (x0 + step * c as f32, x0 + step * (c + 1) as f32 - bar);
            for r in 0..rows {
                let z = h0 + rise * r as f32;
                if r > 0 {
                    p.block(v(x.0, a, z - bar), v(x.1, b, z), 0.002, FRAME);
                }
                self.pane(p, (x, (z, z + rise - bar)), (a, b), bar * 0.3);
            }
        }
    }

    /// Glass filling a hole in something between `y.0` and `y.1`, with a
    /// bead round it on both faces.
    fn pane(&self, p: &mut Pieces, hole: Hole, y: (f32, f32), set_in: f32) {
        if !exceeds(small(hole), 0.004) {
            return;
        }
        let (mid, deep) = ((y.0 + y.1) * 0.5, y.1 - y.0);
        let set_in = within(set_in, 0.0002, 0.01);
        let whole = self.unit.fill(p, hole.0, hole.1, mid, deep * 0.6, set_in);
        let size = (
            0.012f32.min(small(hole) * 0.1),
            (deep - whole) * 0.5 - 0.002,
        );
        for side in [-1.0f32, 1.0] {
            let face = mid + side * whole * 0.5;
            bead(p, hole.0, hole.1, face, side, size, FRAME);
        }
    }

    /// The openings for sashes side by side, and the mullions between them.
    fn cells(&self, p: &mut Pieces, hole: Hole) -> Vec<Hole> {
        let ((x0, x1), z) = hole;
        let n = self.s.sashes.clamp(1, 6);
        let bar = within(self.s.bar.max(0.036), 0.001, (x1 - x0) / n as f32 * 0.5);
        let step = (x1 - x0 + bar) / n as f32;
        (0..n)
            .map(|i| {
                let x = x0 + step * i as f32;
                if i > 0 {
                    let (a, b) = (v(x - bar, self.y.0, z.0), v(x, self.y.1, z.1));
                    p.block(a, b, 0.002, FRAME);
                }
                ((x, x + step - bar), z)
            })
            .collect()
    }

    /// Panes across and up in one of `across` sashes side by side, `up` one
    /// over another.
    fn panes(&self, across: u32, up: u32) -> (u32, u32) {
        let share = |all: u32, of: u32| all.clamp(1, 24).div_ceil(of.max(1));
        (share(self.s.columns, across), share(self.s.rows, up))
    }

    /// A sash filling `hole` between the depths `y`: its stiles and rails,
    /// its glass, and the bars that divide it. Gives its stiles' width.
    fn sash(&self, p: &mut Pieces, hole: Hole, y: (f32, f32), panes: (u32, u32)) -> f32 {
        let deep = y.1 - y.0;
        let w = 0.055f32.min(small(hole) * 0.22); // srgb-exempt: metres
        if !exceeds(w, 0.002) || !exceeds(deep, 0.002) {
            return 0.0;
        }
        // The slope of the bead that holds the glass, on both faces.
        let (b, k) = (0.011f32.min(w * 0.3), (deep * 0.28).min(0.014));
        let profile = [
            v2(0.0, 0.0),
            v2(0.0, deep),
            v2(-w + b, deep),
            v2(-w, deep - k),
            v2(-w, k),
            v2(-w + b, 0.0),
        ];
        p.frame(hole.0, hole.1, y.0, 1.0, &profile, FRAME);
        let light = inset(hole, w);
        let mid = (y.0 + y.1) * 0.5;
        let room = deep - k * 2.0 + 0.002;
        self.unit
            .fill(p, light.0, light.1, mid, room, (w * 0.3).min(0.01));
        let ((x0, x1), (z0, z1)) = light;
        let half = deep * 0.36;
        let (cols, rows) = (panes.0.min(12), panes.1.min(12));
        let bar = self.s.bar.clamp(0.002, 0.026) * 0.5;
        for c in 1..cols {
            let x = x0 + (x1 - x0) * c as f32 / cols as f32;
            let (a, b) = (v(x - bar, mid - half, z0), v(x + bar, mid + half, z1));
            p.block(a, b, 0.004, FRAME);
        }
        for r in 1..rows {
            let z = z0 + (z1 - z0) * r as f32 / rows as f32;
            // A hair shallower, so that no two faces lie in one plane.
            let half = half - 0.0004;
            let (a, b) = (v(x0, mid - half, z - bar), v(x1, mid + half, z + bar));
            p.block(a, b, 0.004, FRAME);
        }
        w
    }

    /// Where a sash that swings lies in the frame's depth, and the rebate it
    /// shuts against planted round its hole on the other side.
    fn rebate(&self, p: &mut Pieces, cell: Hole) -> (f32, f32) {
        let deep = self.y.1 - self.y.0;
        let thick = 0.05f32.min(deep * 0.75);
        let rest = deep - thick - 0.002;
        let (sash, from) = if self.s.swing_in {
            ((self.y.1 - thick, self.y.1), self.y.0)
        } else {
            ((self.y.0, self.y.0 + thick), self.y.1 - rest)
        };
        let lip = 0.012f32.min(small(cell) * 0.05);
        if exceeds(rest, 0.003) {
            let stop = [v2(-lip, 0.0), v2(0.0, 0.0), v2(0.0, rest), v2(-lip, rest)];
            p.frame(cell.0, cell.1, from, 1.0, &stop, FRAME);
        }
        sash
    }

    fn side(&self) -> f32 {
        if self.s.swing_in {
            1.0
        } else {
            -1.0
        }
    }

    /// The face a sash that swings turns about: the one it opens toward.
    fn pivot(&self) -> f32 {
        if self.s.swing_in {
            self.y.1 + 0.004
        } else {
            self.y.0 - 0.004
        }
    }

    /// One sash hung at its side.
    fn casement(&self, p: &mut Pieces, cell: Hole, left: bool) {
        let sash = self.rebate(p, cell);
        let mark = p.mark();
        let hole = inset(cell, GAP);
        let stile = self.sash(p, hole, sash, self.panes(self.s.sashes, 1));
        let ((x0, x1), (z0, z1)) = cell;
        let lock = if left { 1.0 } else { -1.0 };
        let (hung, free) = if left { (x0, x1) } else { (x1, x0) };
        let at = v(
            free - lock * (GAP + stile * 0.55),
            sash.1,
            z0 + (z1 - z0) * 0.45,
        );
        // Down when it is shut, across when it is not.
        let along = if self.open > 0.0 {
            -Vec3::X * lock
        } else {
            -Vec3::Z
        };
        handle(p, at, along, Vec3::Z, small(hole));
        let pivot = v(hung, self.pivot(), 0.0);
        if self.open > 0.0 {
            let angle = self.open * FRAC_PI_2 * self.side() * lock;
            p.place(mark, |q| turned_about(q, pivot, angle));
        }
        let tall = z1 - z0;
        for at in [0.14, 0.86] {
            let at = pivot + Vec3::Z * (z0 + tall * at);
            hinge(p, at, Vec3::Z, 0.07f32.min(tall * 0.1), 0.0055, METAL);
        }
    }

    /// One sash hung at its head, or tilting in from its foot.
    fn awning(&self, p: &mut Pieces, cell: Hole) {
        let sash = self.rebate(p, cell);
        let mark = p.mark();
        let hole = inset(cell, GAP);
        let rail = self.sash(p, hole, sash, self.panes(self.s.sashes, 1));
        let ((x0, x1), (z0, z1)) = cell;
        let in_ = self.s.swing_in;
        let (hung, free, up) = if in_ { (z0, z1, 1.0) } else { (z1, z0, -1.0) };
        let at = v((x0 + x1) * 0.5, sash.1, free - up * (GAP + rail * 0.55));
        handle(p, at, Vec3::X, Vec3::X, small(hole));
        let pivot = v(0.0, self.pivot(), hung);
        if self.open > 0.0 {
            // Inward it is held by its stays, a little open.
            let most = if in_ { -0.3 } else { -FRAC_PI_4 };
            let turn = Quat::from_rotation_x(self.open * most);
            p.place(mark, |q| pivot + turn * (q - pivot));
        }
        let wide = x1 - x0;
        for at in [0.14, 0.86] {
            let at = pivot + Vec3::X * (x0 + wide * at);
            hinge(p, at, Vec3::X, 0.07f32.min(wide * 0.1), 0.0055, METAL);
        }
    }

    /// How deep a sash is that passes another in the frame, and where the
    /// outer and the inner one are.
    fn tracks(&self) -> [(f32, f32); 2] {
        let (a, b) = self.y;
        let deep = ((b - a - 0.008) * 0.5).clamp(0.0005, 0.042);
        let from = (a + b) * 0.5 - deep - 0.002;
        [
            (from, from + deep),
            (from + deep + 0.004, from + deep * 2.0 + 0.004),
        ]
    }

    /// Two sashes, the lower inside the upper, which slides up past it.
    fn hung(&self, p: &mut Pieces, cell: Hole) {
        let [outer, inner] = self.tracks();
        let ((x0, x1), (z0, z1)) = cell;
        let tall = z1 - z0;
        // They meet rail on rail.
        let lap = 0.055f32.min(small(cell) * 0.2); // srgb-exempt: metres
        let half = (tall + lap) * 0.5;
        let panes = self.panes(self.s.sashes, 2);
        let x = (x0 + 0.001, x1 - 0.001);
        self.sash(p, (x, (z1 - half, z1 - 0.001)), outer, panes);
        let lift = self.open * (tall - half);
        let z = (z0 + 0.001 + lift, z0 + half + lift);
        let rail = self.sash(p, (x, z), inner, panes);
        // A catch on the meeting rail, two lifts on the bottom one.
        let mid = (x0 + x1) * 0.5;
        if exceeds(rail, 0.02) {
            let at = v(mid, (inner.0 + inner.1) * 0.5, z.1);
            p.block(
                at - v(0.028, 0.01, 0.001),
                at + v(0.028, 0.01, 0.009),
                0.002,
                METAL,
            );
            p.turned(
                &[(0.0, 0.0), (0.011, 0.0), (0.011, 0.007), (0.0, 0.009)],
                at + Vec3::Z * 0.008,
                Vec3::Z,
                20,
                METAL,
            );
            for side in [-0.28, 0.28] {
                let at = v(mid + (x1 - x0) * side, inner.1, z.0 + rail * 0.5);
                p.block(
                    at - v(0.03, 0.001, 0.004),
                    at + v(0.03, 0.016, 0.004),
                    0.0015,
                    METAL,
                );
            }
        }
    }

    /// Sashes in two tracks, each inner one sliding over the outer beside it.
    fn sliding(&self, p: &mut Pieces, hole: Hole) {
        let ((x0, x1), (z0, z1)) = hole;
        let n = self.s.sashes.clamp(2, 6) as usize;
        let tracks = self.tracks();
        // Of an even number the two in the middle meet edge to edge, as a
        // pair of doors does; of an odd one they alternate.
        let inner = |i: usize| match n % 2 {
            0 => matches!(i % 4, 1 | 2),
            _ => i % 2 == 1,
        };
        let laps = (1..n).filter(|i| inner(*i) != inner(i - 1)).count();
        let lap = 0.055f32.min(small(hole) * 0.2); // srgb-exempt: metres
        let wide = (x1 - x0 + lap * laps as f32) / n as f32;
        let panes = self.panes(n as u32, 1);
        for (a, b) in tracks {
            // The rib each runs on.
            let mid = (a + b) * 0.5;
            p.cuboid(
                v(x0, mid - 0.0015, z0 - 0.001),
                v(x1, mid + 0.0015, z0 + 0.006),
                METAL,
            );
        }
        let mut x = x0;
        for i in 0..n {
            if i > 0 {
                x += wide - if inner(i) != inner(i - 1) { lap } else { 0.0 };
            }
            // Toward the outer sash it lies beside.
            let toward = if i > 0 && !inner(i - 1) { -1.0 } else { 1.0 };
            let slid = if inner(i) {
                toward * self.open * (wide - lap)
            } else {
                0.0
            };
            let y = tracks[usize::from(inner(i))];
            let a = x + slid;
            let z = (z0 + 0.003, z1 - 0.002);
            let stile = self.sash(p, ((a + 0.0005, a + wide - 0.0005), z), y, panes);
            if inner(i) && exceeds(stile, 0.02) {
                let edge = if toward < 0.0 { a + wide } else { a };
                let at = v(edge + toward * stile * 0.5, y.1, z0 + (z1 - z0) * 0.45);
                flush_pull(p, at, 1.0, 0.12f32.min((z1 - z0) * 0.2), METAL);
            }
        }
    }
}

/// A window's handle on the inside of a sash: a plate long `up` the member it
/// is on, and a lever.
fn handle(p: &mut Pieces, at: Vec3, along: Vec3, up: Vec3, room: f32) {
    if !exceeds(room, 0.25) {
        return;
    }
    let across = up.cross(Vec3::Y).abs();
    let half = up.abs() * 0.034 + across * 0.013;
    p.block(
        at - half - Vec3::Y * 0.001,
        at + half + Vec3::Y * 0.01,
        0.002,
        METAL,
    );
    let out = Vec3::Y;
    let path = [
        at + out * 0.008,
        at + out * 0.036,
        at + out * 0.042 + along * 0.006,
        at + out * 0.043 + along * 0.02,
        at + out * 0.046 + along * 0.115,
    ];
    p.tube(&path, 0.0075, 1, METAL);
}

/// The sill in front: sloped from the frame out past the wall's face, wider
/// than the hole there, with a groove under its nose that water drips from.
fn outer_sill(p: &mut Pieces, s: &Window, t: f32, frame: f32) {
    if !exceeds(s.sill, 0.0) || !exceeds(s.sill_height, 0.03) {
        return;
    }
    let (w, d, z0) = (s.width * 0.5, s.depth * 0.5, s.sill_height);
    let fall = 0.12;
    let top = z0 + t + 0.004;
    if exceeds(frame + d, 0.002) {
        let profile = [
            v2(-d, z0 + t * 0.5),
            v2(-d, top),
            v2(frame, top + (frame + d) * fall),
            v2(frame, z0 + t * 0.5),
        ];
        p.prism_x(&profile, -w + t, w - t, TRIM);
    }
    let (nose, under) = (-d - s.sill, z0 - 0.022);
    let lip = top - s.sill * fall;
    let mut profile = vec![
        v2(-d, top),
        v2(nose + 0.002, lip),
        v2(nose, lip - 0.002),
        v2(nose, under),
    ];
    if s.sill > 0.03 {
        profile.extend([
            v2(nose + 0.01, under),
            v2(nose + 0.01, under + 0.005),
            v2(nose + 0.016, under + 0.005),
            v2(nose + 0.016, under),
        ]);
    }
    profile.push(v2(-d, under));
    p.prism_x(&profile, -w - 0.03, w + 0.03, TRIM);
}

/// Inside: the board from the frame out over the wall's face, the skirt
/// under it and the architrave standing on it.
fn inner_board(p: &mut Pieces, s: &Window, t: f32, frame: f32) {
    if !exceeds(s.casing, 0.004) {
        return;
    }
    let (w, d) = (s.width * 0.5, s.depth * 0.5);
    let (z0, z1) = (s.sill_height, s.sill_height + s.height);
    let top = z0 + t + 0.006;
    let (a, b) = (w - t, w + s.casing + 0.015);
    let out = d + 0.04;
    let plan = if exceeds(d - frame, 0.002) {
        vec![
            v2(-a, frame),
            v2(a, frame),
            v2(a, d),
            v2(b, d),
            v2(b, out),
            v2(-b, out),
            v2(-b, d),
            v2(-a, d),
        ]
    } else {
        vec![v2(-b, d), v2(b, d), v2(b, out), v2(-b, out)]
    };
    p.prism_z(&plan, top - 0.022, top, TRIM);
    if exceeds(z0, 0.12) {
        let (e, under) = (w + s.casing, top - 0.022);
        p.block(v(-e, d, under - 0.06), v(e, d + 0.012, under), 0.002, TRIM);
    }
    architrave(p, (-a, a), (top, z1 - t), d, 1.0, s.casing);
}

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::{closed_with_volume, part, reach};
    use super::super::wall::opening;
    use super::*;

    const STYLES: [WindowStyle; 5] = [
        WindowStyle::Fixed,
        WindowStyle::Casement,
        WindowStyle::Sliding,
        WindowStyle::Awning,
        WindowStyle::Hung,
    ];

    /// Whatever kind it is and however far it is open, it is solid, and its
    /// hole is what it is said to be, through the whole wall.
    #[test]
    fn a_window_of_any_kind_is_solid_and_has_its_hole() {
        for style in STYLES {
            for sashes in 1..=6 {
                for (open, swing_in, sheets) in [(0.0, false, 1), (0.5, true, 2), (1.0, false, 3)] {
                    let m = window(&Window {
                        style,
                        sashes,
                        open,
                        swing_in,
                        sheets,
                        rows: 2,
                        columns: 4,
                        width: 2.4,
                        depth: 0.2,
                        ..Window::default()
                    });
                    closed_with_volume(&m);
                    let (lo, hi) = opening(&m).unwrap();
                    let what = format!("{style:?} {sashes} {open}: {lo} {hi}");
                    assert!((hi - lo - v(2.4, 0.2, 1.4)).length() < 1e-4, "{what}");
                    assert!((lo.z - 0.9).abs() < 1e-5, "{what}");
                }
            }
        }
    }

    #[test]
    fn a_window_has_its_panes_and_sits_on_its_sill() {
        let fixed = Window {
            style: WindowStyle::Fixed,
            sheets: 1,
            rows: 2,
            ..Window::default()
        };
        let panes = |s: &Window| part(&window(s), GLASS).len() / 24;
        assert_eq!(panes(&fixed), 4);
        assert_eq!(panes(&Window { sheets: 2, ..fixed }), 8);
        // Two sashes, two sheets each.
        assert_eq!(panes(&Window::default()), 4);
        let front = |sill| {
            window(&Window {
                sill,
                ..Window::default()
            })
            .bounds()
            .min
            .y
        };
        assert!((front(0.04) + 0.075 + 0.04).abs() < 1e-5);
        assert!((front(0.0) + 0.075).abs() < 1e-5, "{}", front(0.0));
    }

    /// No pane's edge lies in a face of the frame or a bar: each is set into
    /// them, or the two would flicker.
    #[test]
    fn panes_are_set_into_what_holds_them() {
        for style in STYLES {
            let m = window(&Window {
                style,
                rows: 2,
                columns: 4,
                ..Window::default()
            });
            let frame = part(&m, FRAME);
            for q in part(&m, GLASS) {
                let on = |a: f32, b: f32| (a - b).abs() < 1e-5;
                assert!(
                    frame.iter().all(|f| !on(f.x, q.x) && !on(f.z, q.z)),
                    "{style:?}: a pane's edge in a frame's face at {q}"
                );
            }
        }
    }

    /// Sashes go the way they are said to: out over the sill, into the room,
    /// or past one another in the frame.
    #[test]
    fn a_window_opens_the_way_it_is_hung() {
        let glass = |style, open, swing_in| {
            let s = Window {
                style,
                open,
                swing_in,
                ..Window::default()
            };
            reach(&part(&window(&s), GLASS))
        };
        for style in [WindowStyle::Casement, WindowStyle::Awning] {
            let (lo, hi) = glass(style, 0.0, false);
            assert!(lo.y > -0.075 && hi.y < 0.075);
            let (lo, _) = glass(style, 1.0, false);
            assert!(lo.y < -0.4, "{style:?} out: {lo}");
            let (_, hi) = glass(style, 1.0, true);
            assert!(hi.y > 0.2, "{style:?} in: {hi}");
        }
        let (lo, hi) = glass(WindowStyle::Sliding, 0.0, false);
        let (slid, end) = glass(WindowStyle::Sliding, 1.0, false);
        assert!((slid.x - lo.x).abs() < 1e-3 && end.x < 0.1 && hi.x > 0.4);
        let (lo, hi) = glass(WindowStyle::Hung, 1.0, false);
        assert!(lo.z > 1.5 && hi.z < 2.3, "{lo} {hi}");
    }

    #[test]
    fn sizes_that_leave_no_room_do_not_crash() {
        let nan = f32::NAN;
        for style in STYLES {
            for (width, height, depth, frame, bar, glass) in [
                (1.2, 1.4, 0.0001, 0.06, 0.036, 1.0),
                (1.2, 1.4, nan, nan, nan, nan),
                (0.13, 0.13, 0.02, 0.06, 0.2, 0.05),
                (nan, nan, 0.15, 0.06, 0.036, 0.008),
                (30.0, 20.0, 1.0, 0.3, 0.2, 0.05),
            ] {
                for swing_in in [true, false] {
                    let m = window(&Window {
                        width,
                        height,
                        depth,
                        frame,
                        bar,
                        glass,
                        style,
                        swing_in,
                        sheets: 3,
                        sashes: 6,
                        rows: 12,
                        columns: 12,
                        open: 0.7,
                        ..Window::default()
                    });
                    assert!(m.positions().iter().all(|p| p.is_finite()));
                }
            }
        }
        window(&Window {
            casing: nan,
            sill: nan,
            open: nan,
            sill_height: nan,
            ..Window::default()
        });
    }
}
