//! Doors: a frame with its stop and architrave, and one leaf or more hung or
//! sliding in it, made as joiners make them.

use std::f32::consts::FRAC_PI_2;

use kreate_math::Vec3;

use super::parts::{
    architrave, bead, cylinder_lock, flush_pull, hinge, knob, lever, pull, Glazing,
};
use super::pieces::{count, exceeds, turned_about, v, v2, within, Pieces};
use crate::mesh_data::MeshData;

/// Slots of a door: 0 the leaf, 1 the frame, 2 the handles and hinges, 3 the
/// architrave, 4 the glass.
pub const DOOR_SLOTS: [&str; 5] = [
    "Door Wood",
    "Door Frame",
    "Door Metal",
    "Door Trim",
    "Glass",
];
const WOOD: i32 = 0;
const FRAME: i32 = 1;
const METAL: i32 = 2;
const GLASS: i32 = 4;

/// How a leaf is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafStyle {
    /// Stiles and rails round raised panels.
    Panelled,
    /// One smooth board.
    Flush,
    /// Stiles and rails round glass.
    Glazed,
    /// Glass above, panels below.
    HalfGlazed,
    /// Stiles and rails round slats.
    Louvred,
}

/// What a leaf is opened by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Lever,
    Knob,
    Pull,
    None,
}

/// A door, as its parameters say it.
#[derive(Clone, Copy, Debug)]
pub struct Door {
    /// The opening.
    pub width: f32,
    pub height: f32,
    /// The frame's depth (the wall's thickness) and width round the opening.
    pub depth: f32,
    pub frame: f32,
    /// The leaf's own thickness.
    pub leaf: f32,
    pub style: LeafStyle,
    /// Panels, or panes, up each leaf and across it; none up a panelled one
    /// is a flush door.
    pub panels: u32,
    pub panel_columns: u32,
    /// How many leaves share the opening: up to two hung, up to four
    /// sliding.
    pub leaves: u32,
    /// Sliding along the wall, not hung on hinges.
    pub sliding: bool,
    /// How far it is open: 0 shut, 1 square to the wall or slid right back.
    pub open: f32,
    /// It opens away from the front, toward +Y.
    pub swing_in: bool,
    pub handle: Handle,
    /// The handles' height above the floor.
    pub handle_height: f32,
    /// The handles on the right (seen from the front), or the left.
    pub handle_right: bool,
    /// The architrave's width on both faces of the wall; zero for none.
    pub casing: f32,
    /// A sill across the floor.
    pub threshold: bool,
}

impl Default for Door {
    fn default() -> Self {
        Self {
            width: 0.9,
            height: 2.1,
            depth: 0.2,
            frame: 0.06,
            leaf: 0.04,
            style: LeafStyle::Panelled,
            panels: 2,
            panel_columns: 1,
            leaves: 1,
            sliding: false,
            open: 0.0,
            swing_in: true,
            handle: Handle::Lever,
            handle_height: 1.0,
            handle_right: true,
            casing: 0.07,
            threshold: false,
        }
    }
}

/// How far a leaf is clear of its frame.
const GAP: f32 = 0.003;

/// A door in its frame.
pub fn door(d: &Door) -> MeshData {
    let mut p = Pieces::default();
    let (w, dd, f, height) = (d.width * 0.5, d.depth * 0.5, d.frame, d.height);
    // The frame: two jambs and a head between them.
    p.cuboid(v(-w - f, -dd, 0.0), v(-w, dd, height + f), FRAME);
    p.cuboid(v(w, -dd, 0.0), v(w + f, dd, height + f), FRAME);
    p.cuboid(v(-w, -dd, height), v(w, dd, height + f), FRAME);
    let foot = if d.threshold && height > 0.1 {
        let edge = 0.012f32.min(dd * 0.5);
        let profile = [
            v2(-dd, 0.0),
            v2(-dd, 0.004),
            v2(-dd + edge, 0.015),
            v2(dd - edge, 0.015),
            v2(dd, 0.004),
            v2(dd, 0.0),
        ];
        p.prism_x(&profile, -w, w, FRAME);
        0.018
    } else {
        0.008f32.min(height * 0.1)
    };
    if d.sliding {
        sliding(&mut p, d, foot);
    } else {
        hung(&mut p, d, foot);
    }
    for side in [-1.0f32, 1.0] {
        architrave(&mut p, (-w, w), (0.0, height), side * dd, side, d.casing);
    }
    p.finish()
}

/// One leaf, standing where it is when the door is shut.
struct Leaf {
    /// From edge to edge, and from its foot to its head.
    x: (f32, f32),
    z: (f32, f32),
    /// The middle of its thickness, and half of that.
    y: f32,
    half: f32,
    /// Toward the edge with the handle: 1 or −1 along X.
    lock: f32,
}

impl Leaf {
    /// The edge with the handle.
    fn edge(&self) -> f32 {
        if self.lock > 0.0 {
            self.x.1
        } else {
            self.x.0
        }
    }

    fn handle_height(&self, d: &Door) -> f32 {
        within(d.handle_height, self.z.0 + 0.05, self.z.1 - 0.05)
    }
}

/// Leaves on hinges, flush with the side they open to.
fn hung(p: &mut Pieces, d: &Door, foot: f32) {
    let (w, dd) = (d.width * 0.5, d.depth * 0.5);
    let side = if d.swing_in { 1.0 } else { -1.0 };
    let half = within(d.leaf, 0.005, d.depth) * 0.5;
    let y = side * (dd - half);
    stop(p, d, side, dd - half * 2.0 - 0.002, foot);

    let z = (foot, d.height - GAP);
    let hand = if d.handle_right { 1.0 } else { -1.0 };
    let one = |x: (f32, f32), lock: f32| Leaf {
        x,
        z,
        y,
        half,
        lock,
    };
    let leaves = if d.leaves >= 2 {
        vec![
            one((-w + GAP, -GAP * 0.5), 1.0),
            one((GAP * 0.5, w - GAP), -1.0),
        ]
    } else {
        vec![one((-w + GAP, w - GAP), hand)]
    };
    let tall = z.1 - z.0;
    for leaf in &leaves {
        let mark = p.mark();
        make_leaf(p, d, leaf);
        // The latch's plate in the edge.
        let (edge, at) = (leaf.edge(), leaf.handle_height(d));
        let plate = 0.08f32.min(tall * 0.2);
        p.cuboid(
            v(edge - 0.0006, y - half * 0.5, at - plate),
            v(edge + 0.0006, y + half * 0.5, at + plate),
            METAL,
        );
        if leaves.len() == 2 && leaf.lock == hand {
            // The strip that covers the gap between the two.
            let face = y - side * half;
            let (from, to) = (edge - leaf.lock * 0.022, edge + leaf.lock * 0.02);
            p.block(
                v(from, face, z.0),
                v(to, face - side * 0.01, z.1),
                0.002,
                WOOD,
            );
        }
        let pivot = v(-leaf.lock * w, side * (dd + 0.004), 0.0);
        let open = within(d.open, 0.0, 1.0);
        if open > 0.0 {
            let angle = open * FRAC_PI_2 * side * leaf.lock;
            p.place(mark, |q| turned_about(q, pivot, angle));
        }
        // Three hinges, more for a tall door, none for a hatch.
        if tall > 0.4 {
            let n = count(tall, 0.75, 2);
            let (low, high) = (0.22f32.min(tall * 0.2), 0.2f32.min(tall * 0.2));
            for i in 0..n {
                let up = i as f32 / (n - 1) as f32;
                let at = z.0 + low + (tall - low - high) * up;
                let size = 0.09f32.min(tall * 0.1);
                hinge(p, pivot + Vec3::Z * at, Vec3::Z, size, 0.0065, METAL);
            }
        }
    }
}

/// The stop the leaves shut against, planted on the frame: its near face
/// `from` off the middle of the wall on the side they open to.
fn stop(p: &mut Pieces, d: &Door, side: f32, from: f32, foot: f32) {
    let (w, dd) = (d.width * 0.5, d.depth * 0.5);
    let deep = (from + dd).min(0.035);
    if !exceeds(deep, 0.004) {
        return;
    }
    let thick = 0.012f32.min(w * 0.2);
    let (y0, y1, top) = (side * from, side * (from - deep), d.height);
    let ease = 0.0015;
    p.block(v(-w, y0, foot), v(-w + thick, y1, top), ease, FRAME);
    p.block(v(w, y0, foot), v(w - thick, y1, top), ease, FRAME);
    let (a, b) = (-w + thick, w - thick);
    p.block(v(a, y0, top), v(b, y1, top - thick), ease, FRAME);
}

/// Leaves that slide: one into the wall beside it, more past one another.
fn sliding(p: &mut Pieces, d: &Door, foot: f32) {
    let (w, dd) = (d.width * 0.5, d.depth * 0.5);
    let n = d.leaves.clamp(1, 4);
    let hand = if d.handle_right { 1.0 } else { -1.0 };
    let open = within(d.open, 0.0, 1.0);
    let clear = 0.008;
    // Leaves abreast have to fit in the frame's depth.
    let most = (d.depth * 0.94 / n as f32 - clear) * 0.5;
    let half = (within(d.leaf, 0.005, d.depth) * 0.5).min(most).max(0.001);
    let pitch = half * 2.0 + clear;
    let head = 0.02f32.min(d.height * 0.05);
    // The track they hang from and the guide in the floor.
    let deep = (pitch * n as f32 * 0.5).min(dd * 0.98);
    p.cuboid(v(-w, -deep, d.height - head), v(w, deep, d.height), METAL);
    p.cuboid(v(-w, -deep, 0.0), v(w, deep, foot * 0.6), METAL);

    let lap = if n > 1 {
        0.05f32.min(d.width * 0.1)
    } else {
        0.0
    };
    let wide = (d.width + lap * (n - 1) as f32) / n as f32;
    for k in 0..n {
        let track = k as f32 - (n - 1) as f32 * 0.5;
        // How far each is from the side they slide back to.
        let off = if n == 1 {
            -open * d.width
        } else {
            k as f32 * (wide - lap) * (1.0 - open)
        };
        let a = hand * (off - w);
        let b = a + hand * wide;
        let leaf = Leaf {
            x: (a.min(b) + 0.001, a.max(b) - 0.001),
            z: (foot, d.height - head * 0.6),
            y: track * pitch,
            half,
            lock: hand,
        };
        make_leaf(p, d, &leaf);
    }
}

/// The openings up a leaf and the rails between them, foot to head.
struct Layout {
    openings: Vec<(f32, f32)>,
    rails: Vec<(f32, f32)>,
}

impl Layout {
    /// Two openings are a short one below and a tall one above, as a
    /// panelled door has, the rail between them by the handle.
    fn new(d: &Door, (z0, z1): (f32, f32), rows: u32) -> Self {
        let tall = z1 - z0;
        let rail = 0.13f32.min(tall * 0.3 / rows as f32);
        let (lo, hi) = (z0 + 0.2f32.min(tall * 0.12), z1 - 0.115f32.min(tall * 0.08));
        let mut openings = Vec::new();
        if rows == 2 {
            let (least, most) = (lo + (hi - lo) * 0.3, lo + (hi - lo) * 0.6);
            let at = within(d.handle_height - 0.02, least, most);
            openings.push((lo, at - rail * 0.5));
            openings.push((at + rail * 0.5, hi));
        } else {
            let step = (hi - lo + rail) / rows as f32;
            for i in 0..rows {
                let a = lo + step * i as f32;
                openings.push((a, a + step - rail));
            }
        }
        let mut rails = vec![(z0, lo)];
        rails.extend(openings.windows(2).map(|o| (o[0].1, o[1].0)));
        rails.push((hi, z1));
        Self { openings, rails }
    }
}

/// A leaf where it stands: what it is made of, and its handles.
fn make_leaf(p: &mut Pieces, d: &Door, leaf: &Leaf) {
    let ((x0, x1), (z0, z1), y, l) = (leaf.x, leaf.z, leaf.y, leaf.half);
    let wide = x1 - x0;
    if !exceeds(wide.min(z1 - z0), 0.0) {
        return;
    }
    let stile = 0.112f32.min(wide * 0.22);
    let rows = match d.style {
        LeafStyle::Flush => 0,
        LeafStyle::Panelled => d.panels.min(8),
        _ => d.panels.clamp(1, 8),
    };
    if rows == 0 {
        p.block(v(x0, y - l, z0), v(x1, y + l, z1), 0.0015, WOOD);
    } else {
        for (a, b) in [(x0, x0 + stile), (x1 - stile, x1)] {
            p.cuboid(v(a, y - l, z0), v(b, y + l, z1), WOOD);
        }
        let (x0, x1) = (x0 + stile, x1 - stile);
        let layout = Layout::new(d, leaf.z, rows);
        for (a, b) in layout.rails {
            p.cuboid(v(x0, y - l, a), v(x1, y + l, b), WOOD);
        }
        let columns = d.panel_columns.clamp(1, 4);
        let bar = 0.09f32.min(wide * 0.1);
        let step = (x1 - x0 + bar) / columns as f32;
        for (i, (a, b)) in layout.openings.into_iter().enumerate() {
            // Of a leaf half of glass, the top; the whole of one that is not
            // divided.
            let top = i + 1 == rows as usize;
            for c in 0..columns {
                let from = x0 + step * c as f32;
                let hole = ((from, from + step - bar), (a, b));
                if c > 0 {
                    p.cuboid(v(from - bar, y - l, a), v(from, y + l, b), WOOD);
                }
                match d.style {
                    LeafStyle::Louvred => slats(p, hole, y, l),
                    LeafStyle::Glazed => pane(p, hole, y, l),
                    LeafStyle::HalfGlazed if top => pane(p, hole, y, l),
                    _ => panel(p, hole, y, l),
                }
            }
        }
    }
    furnish(p, d, leaf, stile);
}

/// From side to side and from foot to head.
type Hole = ((f32, f32), (f32, f32));

/// A raised panel: a thin board set in the frame, mouldings round it, and a
/// field with sloped edges standing up in its middle on both faces. The leaf
/// is `l` thick either side of `y`.
fn panel(p: &mut Pieces, hole: Hole, y: f32, l: f32) {
    let ((x0, x1), (z0, z1)) = hole;
    let small = (x1 - x0).min(z1 - z0);
    if !exceeds(small, 0.01) {
        return;
    }
    let thin = (l * 0.4).max(0.0015);
    let e = 0.006;
    p.cuboid(
        v(x0 - e, y - thin, z0 - e),
        v(x1 + e, y + thin, z1 + e),
        WOOD,
    );
    let deep = l - thin;
    if !exceeds(deep, 0.002) {
        return;
    }
    // The moulding stuck round the hole's edge: a quirk, then a curve down
    // to the board.
    let w = 0.018f32.min(small * 0.12);
    let profile = [
        v2(0.004, -deep - 0.001),
        v2(0.004, -0.0015),
        v2(-w * 0.12, -0.0015),
        v2(-w * 0.16, -deep * 0.18),
        v2(-w * 0.34, -deep * 0.26),
        v2(-w * 0.55, -deep * 0.46),
        v2(-w * 0.72, -deep * 0.7),
        v2(-w * 0.86, -deep * 0.8),
        v2(-w, -deep * 0.82),
        v2(-w, -deep - 0.001),
    ];
    // The field: a flat margin, a slope up to it, a fine step at its edge.
    let margin = w + 0.012f32.min(small * 0.05);
    let slope = 0.035f32.min(small * 0.14);
    for side in [-1.0f32, 1.0] {
        p.frame(hole.0, hole.1, y + side * l, side, &profile, WOOD);
        if small < 0.06 {
            continue;
        }
        let mut points = Vec::with_capacity(16);
        for (inset, off) in [
            (margin, -0.001),
            (margin, deep * 0.15),
            (margin + slope, deep * 0.72),
            (margin + slope + 0.0015, deep * 0.84),
        ] {
            let at = y + side * (thin + off);
            points.push(v(x0 + inset, at, z0 + inset));
            points.push(v(x1 - inset, at, z0 + inset));
            points.push(v(x1 - inset, at, z1 - inset));
            points.push(v(x0 + inset, at, z1 - inset));
        }
        let mut faces = vec![vec![3, 2, 1, 0], vec![12, 13, 14, 15]];
        for ring in 0..3u32 {
            for i in 0..4u32 {
                let (a, b) = (ring * 4 + i, ring * 4 + (i + 1) % 4);
                faces.push(vec![a, b, b + 4, a + 4]);
            }
        }
        p.solid(&points, faces, Vec3::Z, WOOD);
    }
}

/// A pane, held by beads on both faces.
fn pane(p: &mut Pieces, (x, z): Hole, y: f32, l: f32) {
    if !exceeds((x.1 - x.0).min(z.1 - z.0), 0.0) {
        return;
    }
    let unit = Glazing::new(1, 0.006, GLASS, METAL);
    let whole = unit.fill(p, x, z, y, l * 1.2, 0.005);
    let width = 0.014f32.min((x.1 - x.0) * 0.1);
    let size = (width, l - whole * 0.5 - 0.0015);
    for side in [-1.0f32, 1.0] {
        bead(p, x, z, y + side * whole * 0.5, side, size, WOOD);
    }
}

/// Slats sloped so that no light comes straight through.
fn slats(p: &mut Pieces, ((x0, x1), (z0, z1)): Hole, y: f32, l: f32) {
    let n = count(z1 - z0, (l * 1.7).max(0.02), 1).min(200);
    let step = (z1 - z0) / n as f32;
    let (reach, thick) = (l * 0.86, step * 0.2);
    // Each a little higher at the back than the next is at the front.
    let rise = step * 1.25 - thick;
    for i in 0..n {
        let low = within(z0 + step * (i as f32 - 0.125), z0 - 0.003, z1 - thick);
        let high = within(low + rise, low, z1 + 0.003 - thick);
        let profile = [
            v2(y - reach, low),
            v2(y + reach, high),
            v2(y + reach, high + thick),
            v2(y - reach, low + thick),
        ];
        p.prism_x(&profile, x0 - 0.004, x1 + 0.004, WOOD);
    }
}

/// The handles on both faces, near the edge away from the hinges.
fn furnish(p: &mut Pieces, d: &Door, leaf: &Leaf, stile: f32) {
    let (wide, tall) = (leaf.x.1 - leaf.x.0, leaf.z.1 - leaf.z.0);
    if d.handle == Handle::None || !exceeds(tall, 0.12) {
        return;
    }
    let back = (stile * 0.5).min(0.06).min(wide * 0.3);
    let z = leaf.handle_height(d);
    for side in [-1.0f32, 1.0] {
        let at = v(leaf.edge() - leaf.lock * back, leaf.y + side * leaf.half, z);
        let out = Vec3::Y * side;
        if d.sliding {
            // Nothing that stands out: the leaves pass one another.
            flush_pull(p, at, side, 0.16f32.min(tall * 0.2), METAL);
            continue;
        }
        match d.handle {
            Handle::Lever => {
                let long = 0.13f32.min(wide * 0.4);
                lever(p, at, out, -Vec3::X * leaf.lock, long, METAL);
                if z - 0.12 > leaf.z.0 {
                    cylinder_lock(p, at - Vec3::Z * 0.08, out, METAL);
                }
            }
            Handle::Knob => knob(p, at, out, METAL),
            Handle::Pull => pull(p, at, out, 0.5f32.min(tall * 0.3), METAL),
            Handle::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::{closed_with_volume, part, reach};
    use super::super::wall::opening;
    use super::*;

    const STYLES: [LeafStyle; 5] = [
        LeafStyle::Panelled,
        LeafStyle::Flush,
        LeafStyle::Glazed,
        LeafStyle::HalfGlazed,
        LeafStyle::Louvred,
    ];

    /// Its hole is its frame, whatever is on it and however far it is open.
    #[test]
    fn a_door_of_any_kind_is_solid_and_has_its_frames_hole() {
        for style in STYLES {
            for (sliding, leaves) in [(false, 1), (false, 2), (true, 1), (true, 2), (true, 4)] {
                for (open, swing_in, handle) in [
                    (0.0, true, Handle::Lever),
                    (0.4, false, Handle::Pull),
                    (1.0, true, Handle::Knob),
                ] {
                    let m = door(&Door {
                        style,
                        sliding,
                        leaves,
                        open,
                        swing_in,
                        handle,
                        threshold: swing_in,
                        panel_columns: 2,
                        ..Door::default()
                    });
                    closed_with_volume(&m);
                    let (lo, hi) = opening(&m).unwrap();
                    let what = format!("{style:?} {sliding} {leaves} {open}: {lo} {hi}");
                    assert!((hi.x - lo.x - 1.02).abs() < 1e-4, "{what}");
                    assert!((hi.y - lo.y - 0.2).abs() < 1e-4, "{what}");
                    assert!((hi.z - 2.16).abs() < 1e-4 && lo.z.abs() < 1e-6, "{what}");
                }
            }
        }
    }

    #[test]
    fn a_doors_details_follow_its_parameters() {
        let handle_x = |handle_right| {
            let m = door(&Door {
                handle_right,
                ..Door::default()
            });
            // Well off the leaf's face: the lever, not the hinges.
            let far: Vec<Vec3> = part(&m, METAL).into_iter().filter(|p| p.y > 0.13).collect();
            far.iter().map(|p| p.x).sum::<f32>() / far.len() as f32
        };
        assert!(handle_x(true) > 0.2);
        assert!(handle_x(false) < -0.2);
        let faces = |panels| {
            door(&Door {
                panels,
                ..Door::default()
            })
            .num_faces()
        };
        assert!(faces(0) < faces(1) && faces(1) < faces(4));
        let plain = door(&Door::default());
        assert!(part(&plain, GLASS).is_empty());
        assert!(!part(&plain, super::super::wall::TRIM).is_empty());
        let (lo, hi) = reach(&part(
            &door(&Door {
                style: LeafStyle::HalfGlazed,
                ..Door::default()
            }),
            GLASS,
        ));
        assert!(lo.z > 0.8 && hi.z < 2.05, "the top half: {lo} {hi}");
    }

    /// Shut, a leaf fills its opening and stays in the wall's depth; open, it
    /// stands square to the wall on the side it swings to, clear of the
    /// architrave.
    #[test]
    fn a_door_opens_the_way_it_is_hung() {
        for swing_in in [true, false] {
            for handle_right in [true, false] {
                let at = |open| {
                    let d = Door {
                        open,
                        swing_in,
                        handle_right,
                        ..Door::default()
                    };
                    reach(&part(&door(&d), WOOD))
                };
                let (lo, hi) = at(0.0);
                assert!((hi.x - lo.x - 0.894).abs() < 1e-4, "{lo} {hi}");
                assert!(lo.y >= -0.1 - 1e-5 && hi.y <= 0.1 + 1e-5, "{lo} {hi}");
                let (lo, hi) = at(1.0);
                let far = if swing_in { hi.y } else { -lo.y };
                assert!((far - 1.0).abs() < 0.01, "{lo} {hi}");
                let hinged = if handle_right { lo.x } else { -hi.x };
                assert!(hinged > -0.45 - 1e-4, "off the casing: {lo} {hi}");
                assert!(hi.x - lo.x < 0.05, "square to the wall: {lo} {hi}");
            }
        }
        // Three leaves slide back behind the first.
        let three = |open| {
            let d = Door {
                sliding: true,
                leaves: 3,
                width: 2.4,
                open,
                ..Door::default()
            };
            reach(&part(&door(&d), WOOD))
        };
        let (lo, hi) = three(0.0);
        assert!(hi.x - lo.x > 2.39, "{lo} {hi}");
        let (lo, hi) = three(1.0);
        assert!(hi.x - lo.x < 0.9 && lo.x < -1.19, "{lo} {hi}");
    }

    /// Sizes that leave no room, and values that are not numbers — they can
    /// come from a file — make some shape or none, never a crash.
    #[test]
    fn sizes_that_leave_no_room_do_not_crash() {
        let nan = f32::NAN;
        for style in STYLES {
            for sliding in [true, false] {
                for (height, width, depth, leaf) in [
                    (0.05, 0.9, 0.2, 0.04),
                    (0.01, 0.1, 0.001, nan),
                    (nan, nan, nan, nan),
                    (2.1, 0.1, 0.02, 0.1),
                    (40.0, 30.0, 1.0, 0.1),
                ] {
                    let m = door(&Door {
                        height,
                        width,
                        depth,
                        leaf,
                        style,
                        sliding,
                        open: 0.5,
                        leaves: 2,
                        threshold: true,
                        ..Door::default()
                    });
                    assert!(m.positions().iter().all(|p| p.is_finite()));
                }
            }
        }
        door(&Door {
            handle_height: nan,
            casing: nan,
            open: nan,
            frame: nan,
            ..Door::default()
        });
    }
}
