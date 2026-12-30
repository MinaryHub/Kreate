//! Features: what makes a body out of sketches, step by step, as Fusion's
//! timeline does — extrude this region so far, turn that one about a line —
//! each joining the body or cutting from it.
//!
//! A body is a mesh object whose features are not empty: what it shows is
//! its features run in order, not the mesh it holds. Each names its sketch
//! by identity and its regions by a point inside each, in the sketch's own
//! plane, so a sketch edited or re-dimensioned is picked up where its lines
//! now are and the body follows — the regions are found again every time
//! (see `kreate_mesh::regions`).

use kreate_math::{DAffine3, DVec2, Vec2};
use kreate_mesh::modifiers::boolean::{boolean, BooleanOp};
use kreate_mesh::regions::{self, Region};
use kreate_mesh::MeshData;
use kreate_reflect::Uid;

use crate::Document;

pub mod exact;
mod made;
pub mod shapes;

/// What a feature does to the body so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Starts the body, or adds to it — Fusion's New Body for the first, Join
    /// for the rest.
    #[default]
    Join,
    /// Takes away from it.
    Cut,
    /// Keeps only what the body and it share — Fusion's Intersect,
    /// SolidWorks's Common.
    Intersect,
}

impl Operation {
    pub const ALL: [Operation; 3] = [Operation::Join, Operation::Cut, Operation::Intersect];

    pub fn tag(self) -> &'static str {
        match self {
            Operation::Join => "join",
            Operation::Cut => "cut",
            Operation::Intersect => "intersect",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.tag() == tag)
    }
}

/// The rest of how an extrude goes, beside how far: what Fusion's and
/// SolidWorks's extrudes offer under their distance. All nought, it is the
/// plain push.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExtrudeMore {
    /// How far it goes the other way too, in metres: two sides, each its
    /// own length.
    pub second: f64,
    /// Where it starts: this far off the sketch's plane, the way it goes.
    pub offset: f64,
    /// How its sides lean, in radians: positive, it widens as it goes;
    /// negative, it narrows — a mould's draft.
    pub taper: f64,
    /// Through all of the body in its way, however thick that is or
    /// becomes: the distance says only which way.
    pub through: bool,
    /// Up to here, wherever that is by now: the distance is worked out, and
    /// what is written says only which way.
    pub to: Option<Goal>,
    /// It leans as it did up to 0.29, for a body in a document from then:
    /// where the CAD kernel makes it, a positive taper narrows it along the
    /// sketch's normal, from the end that is lowest along that.
    pub old_lean: bool,
}

/// What a feature goes up to, or is cut along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Goal {
    /// A flat face of the body, as it is when the feature's turn comes.
    Face(crate::topo::FaceRef),
    /// The plane an object lies in, square to its Z: a construction plane, or
    /// a sketch.
    Plane(Uid),
    /// Square to an axis of the body (0 X, 1 Y, 2 Z), this far along it.
    Across { axis: u32, at: f64 },
}

/// A flange that is not as the rest of its plate's are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnFlange {
    /// A point by its edge, in the sketch's plane.
    pub at: [f64; 2],
    /// Its straight length past the bend; nought for no flange there.
    pub height: f64,
    /// Its bend, from flat; below nought, down.
    pub angle: f64,
}

impl ExtrudeMore {
    /// Where the extrude starts and ends along the sketch's normal: the
    /// start is the end that is the region as drawn, the other the one a
    /// taper has grown or shrunk.
    pub fn span(&self, distance: f64, symmetric: bool) -> (f64, f64) {
        if symmetric {
            let half = distance.abs() * 0.5;
            return (self.offset - half, self.offset + half);
        }
        let way = if distance < 0.0 { -1.0 } else { 1.0 };
        (
            way * (self.offset - self.second.abs()),
            way * self.offset + distance,
        )
    }

    /// The distance a through-all extrude goes: past `reach`, how far the
    /// body lies from the sketch's plane at its furthest, the way
    /// `distance` points.
    pub fn through_distance(&self, distance: f64, symmetric: bool, reach: f64) -> f64 {
        let way = if distance < 0.0 { -1.0 } else { 1.0 };
        let far = reach * 1.001 + 1e-4;
        way * if symmetric { far * 2.0 } else { far }
    }

    /// Where an extrude that goes up to a plane starts and ends, and how much
    /// it has grown there.
    pub fn span_to(&self, reach: Reach) -> (f64, f64, f64) {
        let (Reach::Level(end) | Reach::Slanted(end)) = reach;
        let way = if end < 0.0 { -1.0 } else { 1.0 };
        let start = way * (self.offset - self.second.abs());
        (start, end, self.taper.tan() * (end - start).abs())
    }
}

/// The solid a feature makes of its regions.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Pushed out of the sketch's plane this far, in metres: negative goes
    /// the other way; symmetric goes half each way. `more` is the rest of
    /// it: a second side, a start offset, a taper, through all.
    Extrude {
        distance: f64,
        symmetric: bool,
        more: ExtrudeMore,
    },
    /// Turned about the line through two of the sketch's points, by this
    /// many radians — or about the sketch's own horizontal or vertical axis,
    /// when both are [`AXIS_X`] or [`AXIS_Y`].
    Revolve { axis: [u32; 2], angle: f64 },
    /// The body's edges at `edges` — a point on each, in the body's space,
    /// with the chain of edges each runs on in — rounded to this radius, in
    /// metres, or cut back this far, for a chamfer; every sharp edge when
    /// there are none. Names no sketch.
    Round {
        radius: f64,
        chamfer: bool,
        /// Optional second chamfer distance for asymmetric D1 x D2 chamfers
        /// (`0.0` = symmetric chamfer using `radius`).
        distance2: f64,
        edges: Vec<[f64; 3]>,
        /// Persistent topological edge references surviving upstream rebuilds.
        edge_refs: Vec<crate::topo::EdgeRef>,
        /// The radius a fillet has grown or shrunk to at the edge's other
        /// end; nought for the same all along. It starts at the end that is
        /// lower along X, or along Y, or along Z.
        radius2: f64,
    },
    /// The body hollowed to a wall `thickness` thick; `open` is the side
    /// taken off — 0 none, then +X, −X, +Y, −Y, +Z, −Z — or explicit
    /// `open_faces` (supporting angled and multiple open faces). Fusion's Shell.
    Shell {
        thickness: f64,
        open: u32,
        /// Persistent topological face references for arbitrary/multi-face shells.
        open_faces: Vec<crate::topo::FaceRef>,
    },
    /// Parametric mold/casting draft: tapers side faces parallel to `pull` by
    /// `angle` radians about the neutral plane passing through `neutral`.
    Draft {
        angle: f64,
        pull: [f64; 3],
        neutral: [f64; 3],
    },
    /// Parametric structural rib / web: thickens the sketch's open or closed
    /// curves by `thickness` in-plane and extrudes by `depth` (or into the
    /// body when `depth == 0.0`) along `-Z` (or `+Z` when `flip`), joined to
    /// the body.
    Rib {
        thickness: f64,
        depth: f64,
        flip: bool,
    },
    /// Lossless exact OpenCASCADE B-rep base solid preserved from an imported
    /// STEP file so downstream Hole / Cut / Fillet / Shell / Draft / Rib
    /// features operate on exact analytical geometry.
    ImportedBrep { brep: Vec<u8> },
    /// The feature before it repeated `count` times in all, each `step`
    /// further along in the body's space — and each of those `count2`
    /// times `step2` along a second direction, a grid; one is a row —
    /// joined or cut as it was.
    Pattern {
        count: u32,
        step: [f64; 3],
        count2: u32,
        step2: [f64; 3],
        /// What it repeats instead: the features of these orders.
        of: Vec<u64>,
    },
    /// The feature before it repeated `count` times round an axis: the
    /// body's (0 X, 1 Y, 2 Z) through its origin, or the construction axis
    /// `around` when there is one. Spread over `angle` radians: evenly all
    /// round for a whole turn, end to end over less.
    Circular {
        count: u32,
        axis: u32,
        angle: f64,
        around: Option<Uid>,
        /// What it repeats instead, as [`Shape::Pattern`]'s.
        of: Vec<u64>,
    },
    /// The feature before it reflected across the body's plane through its
    /// origin square to the axis given, joined or cut as it was.
    Mirror {
        axis: u32,
        /// What it reflects instead, as [`Shape::Pattern`]'s.
        of: Vec<u64>,
    },
    /// The body cut along a plane, and what is on one side of it left out:
    /// the side the plane faces, or the other one.
    Split { by: Goal, other: bool },
    /// The sketch's picked regions carried along another object's lines —
    /// a sketch's or a mesh's edges, by its identity — their size going
    /// from one to `scale_end`, the ends closed when `caps`. Fusion's Sweep.
    Sweep {
        path: Uid,
        scale_end: f64,
        caps: bool,
    },
    /// A solid through the sketch's largest region and each of these
    /// sketches', in order through space. Fusion's Loft.
    Loft { sections: Vec<Uid> },
    /// The sketch's picked region (its largest when none is) as a plate
    /// `thickness` thick, with a flange bent up from each straight edge
    /// nearest one of `edges` (points in the sketch's plane) — or from every
    /// edge that can take one, when there are none. Laid out flat, the
    /// blank. See `kreate_mesh::mech::plate`.
    SheetMetal {
        thickness: f64,
        radius: f64,
        k_factor: f64,
        angle: f64,
        height: f64,
        edges: Vec<[f64; 2]>,
        flat: bool,
        /// The flanges with a height and an angle of their own.
        own: Vec<OwnFlange>,
    },
    /// A hole at every point of the sketch — every circle's centre, where
    /// it has no points — drilled down its Z from its plane: plain,
    /// counterbored, countersunk or tapped (`kind`, as
    /// `kreate_mesh::mech::HoleKind` in that order) for the ISO metric
    /// screw `size` (an index into `kreate_mesh::mech::METRIC`), `depth`
    /// deep or through all. `diameter` is a plain hole's, when not its
    /// size's clearance. Fusion's Hole, from sketch points.
    Hole {
        kind: u32,
        size: u32,
        diameter: f64,
        depth: f64,
        through: bool,
    },
}

/// The directions a shell's open side may face, as `Shape::Shell::open`
/// numbers them after none.
pub const SHELL_SIDES: [&str; 7] = ["none", "+x", "-x", "+y", "-y", "+z", "-z"];

/// Where the side a shell leaves open faces, by its number.
pub fn side_direction(open: u32) -> Option<kreate_math::DVec3> {
    use kreate_math::DVec3;
    Some(match open {
        1 => DVec3::X,
        2 => -DVec3::X,
        3 => DVec3::Y,
        4 => -DVec3::Y,
        5 => DVec3::Z,
        6 => -DVec3::Z,
        _ => return None,
    })
}

/// One step of a body.
#[derive(Clone, Debug, PartialEq)]
pub struct Feature {
    pub shape: Shape,
    /// The sketch its regions are in.
    pub sketch: Uid,
    /// A point in each region it takes, in the sketch's plane.
    pub seeds: Vec<[f64; 2]>,
    pub operation: Operation,
    /// Where it stands on the document's timeline: features of every body
    /// in the order they were made, for the feature list.
    pub order: u64,
    /// Left out of the body for now, and kept: Fusion's Suppress. What comes
    /// after it is built as if it were not there.
    pub suppressed: bool,
    /// What the timeline calls it; empty for its kind and its place.
    pub name: String,
}

impl Feature {
    pub fn kind_tag(&self) -> &'static str {
        match self.shape {
            Shape::Extrude { .. } => "extrude",
            Shape::Revolve { .. } => "revolve",
            Shape::Round { chamfer: false, .. } => "fillet",
            Shape::Round { chamfer: true, .. } => "chamfer",
            Shape::Shell { .. } => "shell",
            Shape::Draft { .. } => "draft",
            Shape::Rib { .. } => "rib",
            Shape::ImportedBrep { .. } => "imported_brep",
            Shape::Pattern { .. } => "pattern",
            Shape::Circular { .. } => "circular",
            Shape::Mirror { .. } => "mirror",
            Shape::Split { .. } => "split",
            Shape::Sweep { .. } => "sweep",
            Shape::Loft { .. } => "loft",
            Shape::SheetMetal { .. } => "sheet_metal",
            Shape::Hole { .. } => "hole",
        }
    }

    /// Every object it is made from: its sketch, and a sweep's path or a
    /// loft's other sections.
    pub fn references(&self) -> Vec<Uid> {
        let mut out = vec![self.sketch];
        match &self.shape {
            Shape::Sweep { path, .. } => out.push(*path),
            Shape::Circular {
                around: Some(axis), ..
            } => out.push(*axis),
            Shape::Loft { sections } => out.extend(sections.iter().copied()),
            Shape::Split {
                by: Goal::Plane(plane),
                ..
            } => out.push(*plane),
            Shape::Extrude { more, .. } => {
                if let Some(Goal::Plane(plane)) = more.to {
                    out.push(plane);
                }
            }
            _ => {}
        }
        out
    }

    /// Names other objects where it named these: `to` says which, and `None`
    /// that there is none any more.
    pub fn repoint(&mut self, to: impl Fn(Uid) -> Option<Uid>) {
        let re = |u: Uid| to(u).unwrap_or(Uid::NONE);
        self.sketch = re(self.sketch);
        match &mut self.shape {
            Shape::Sweep { path, .. } => *path = re(*path),
            Shape::Loft { sections } => sections.iter_mut().for_each(|s| *s = re(*s)),
            // Round nothing it knows, a ring turns about the body's own axis,
            // as one that was never given an object does.
            Shape::Circular { around, .. } => *around = around.and_then(to),
            Shape::Split {
                by: Goal::Plane(plane),
                ..
            } => *plane = re(*plane),
            Shape::Extrude { more, .. } => {
                if let Some(Goal::Plane(plane)) = &mut more.to {
                    *plane = re(*plane);
                }
            }
            _ => {}
        }
    }

    /// The features a pattern, a ring or a mirror repeats, by their orders;
    /// none for the one before it.
    pub fn repeats(&self) -> Option<&[u64]> {
        match &self.shape {
            Shape::Pattern { of, .. } | Shape::Circular { of, .. } | Shape::Mirror { of, .. } => {
                Some(of)
            }
            _ => None,
        }
    }

    /// The same, to change.
    pub fn repeats_mut(&mut self) -> Option<&mut Vec<u64>> {
        match &mut self.shape {
            Shape::Pattern { of, .. } | Shape::Circular { of, .. } | Shape::Mirror { of, .. } => {
                Some(of)
            }
            _ => None,
        }
    }

    /// Whether it works on the body so far rather than on a sketch.
    pub fn on_body(&self) -> bool {
        !matches!(
            self.shape,
            Shape::Extrude { .. }
                | Shape::Revolve { .. }
                | Shape::Sweep { .. }
                | Shape::Loft { .. }
                | Shape::SheetMetal { .. }
                | Shape::Hole { .. }
                | Shape::Rib { .. }
        )
    }
}

/// A revolve's axis that is the sketch's own horizontal: through its origin
/// along its X. Twice, as `[AXIS_X, AXIS_X]`; no sketch has this many points.
pub const AXIS_X: u32 = u32::MAX;
/// The sketch's own vertical, as [`AXIS_X`] is its horizontal.
pub const AXIS_Y: u32 = u32::MAX - 1;

/// A revolve's axis in its sketch's plane: a point on it and its direction.
/// `None` when it names a point the sketch no longer has.
pub fn revolve_axis(
    doc: &Document,
    sketch: crate::document::ObjectId,
    axis: [u32; 2],
) -> Option<(Vec2, Vec2)> {
    match axis {
        [AXIS_X, AXIS_X] => return Some((Vec2::ZERO, Vec2::X)),
        [AXIS_Y, AXIS_Y] => return Some((Vec2::ZERO, Vec2::Y)),
        _ => {}
    }
    // A drawing names its axis line by its id, twice.
    if let Some(drawing) = doc.object(sketch).and_then(|o| o.drawing.as_deref()) {
        if axis[0] != axis[1] {
            return None;
        }
        let kreate_geom2d::Curve2D::Line { a, b } =
            drawing.curve(crate::drawing::EntityId(axis[0]))?
        else {
            return None;
        };
        let (a, b) = (a.as_vec2(), b.as_vec2());
        return (a.distance(b) > 0.0).then_some((a, b - a));
    }
    let mesh = doc
        .object(sketch)
        .and_then(|o| o.mesh())
        .and_then(|m| doc.mesh(m))?;
    let at = |v: u32| {
        mesh.positions()
            .get(v as usize)
            .map(|p| Vec2::new(p.x, p.y))
    };
    let (a, b) = (at(axis[0])?, at(axis[1])?);
    (a.distance(b) > 0.0).then_some((a, b - a))
}

/// The regions a feature of this shape picks from: a sketch's regions, and
/// for a revolve those with the loose ends closed against its axis — so a
/// profile drawn open beside the axis is one to turn.
pub fn shape_regions(
    doc: &Document,
    sketch: crate::document::ObjectId,
    shape: &Shape,
) -> Vec<Region> {
    let Shape::Revolve { axis, .. } = shape else {
        return sketch_regions(doc, sketch);
    };
    let Some((origin, dir)) = revolve_axis(doc, sketch, *axis) else {
        return sketch_regions(doc, sketch);
    };
    let Some((points, edges)) = sketch_drawing(doc, sketch) else {
        return Vec::new();
    };
    regions::regions_against_axis(&points, &edges, origin, dir)
}

/// The regions of a sketch a feature's seeds pick, each once.
pub fn picked(regions: &[Region], seeds: &[[f64; 2]]) -> Vec<usize> {
    let mut out: Vec<usize> = seeds
        .iter()
        .filter_map(|s| regions::region_at(regions, Vec2::new(s[0] as f32, s[1] as f32)))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// What an extrude takes from a sketch nobody has picked in: a point inside
/// each region it would take, in the sketch's plane.
///
/// Every region, less two kinds. A region bounded only by fixed points is
/// the outline of the face the sketch was made on, projected into it for
/// drawing against — extruding it is extruding the whole face. And a region
/// that fills another's hole is that hole: the counter of an `O`, the bore
/// of a washer, the circle cut out of a plate. So a rectangle on a face, a
/// plate with holes and a line of text each come out as drawn.
pub fn profile_seeds(doc: &Document, sketch: crate::document::ObjectId) -> Vec<[f64; 2]> {
    seeds_among(doc, sketch, &sketch_regions(doc, sketch))
}

/// A point inside every region a sketch closes, in its plane: those too that
/// [`profile_seeds`] leaves out, for whoever wants just them.
pub fn region_points(doc: &Document, sketch: crate::document::ObjectId) -> Vec<[f64; 2]> {
    let regions = sketch_regions(doc, sketch);
    (0..regions.len())
        .filter_map(|i| inside_point(&regions, i))
        .collect()
}

/// The same for a feature of this shape: a revolve's, among the regions
/// closed against its axis.
pub fn shape_profile_seeds(
    doc: &Document,
    sketch: crate::document::ObjectId,
    shape: &Shape,
) -> Vec<[f64; 2]> {
    seeds_among(doc, sketch, &shape_regions(doc, sketch, shape))
}

fn seeds_among(
    doc: &Document,
    sketch: crate::document::ObjectId,
    regions: &[Region],
) -> Vec<[f64; 2]> {
    let Some(object) = doc.object(sketch) else {
        return Vec::new();
    };
    // Points held where they are — a face's projected outline — whose
    // regions alone are no profile.
    let fixed: Vec<Vec2> = match object.drawing.as_deref() {
        Some(drawing) => drawing
            .constraints
            .iter()
            .filter_map(|c| match c {
                crate::drawing::Constraint::Fixed(_, at) => Some(at.as_vec2()),
                _ => None,
            })
            .collect(),
        None => {
            let Some(mesh) = object.mesh().and_then(|m| doc.mesh(m)) else {
                return Vec::new();
            };
            object
                .sketch
                .iter()
                .filter_map(|c| match c {
                    crate::sketch::Constraint::Fixed { a, .. } => mesh
                        .positions()
                        .get(*a as usize)
                        .map(|p| Vec2::new(p.x, p.y)),
                    _ => None,
                })
                .collect()
        }
    };
    let on_fixed = |p: &Vec2| fixed.iter().any(|f| f.distance(*p) < 1e-7);
    // A ring as its set of points, which way round it runs left out.
    let key = |ring: &[Vec2]| -> Vec<(u32, u32)> {
        let mut k: Vec<(u32, u32)> = ring
            .iter()
            .map(|p| (p.x.to_bits(), p.y.to_bits()))
            .collect();
        k.sort_unstable();
        k
    };
    let candidates: Vec<usize> = (0..regions.len())
        .filter(|&i| !regions[i].outline.iter().all(on_fixed))
        .collect();
    let holes: Vec<Vec<(u32, u32)>> = candidates
        .iter()
        .flat_map(|&i| regions[i].holes.iter().map(|h| key(h)))
        .collect();
    let mut out = Vec::new();
    for &i in &candidates {
        if holes.contains(&key(&regions[i].outline)) {
            continue;
        }
        if let Some(p) = inside_point(regions, i) {
            out.push(p);
        }
    }
    out
}

/// A point inside region `i` and no other: the middle of its largest
/// triangle, checked against the regions as a click would be.
fn inside_point(regions: &[Region], i: usize) -> Option<[f64; 2]> {
    let r = &regions[i];
    let mut rings: Vec<Vec<DVec2>> = vec![r.outline.iter().map(|p| p.as_dvec2()).collect()];
    rings.extend(
        r.holes
            .iter()
            .map(|h| h.iter().map(|p| p.as_dvec2()).collect()),
    );
    let all: Vec<DVec2> = rings.iter().flatten().copied().collect();
    let mut tris = kreate_mesh::earcut::triangulate(&rings);
    let area = |t: &[usize; 3]| {
        let (a, b, c) = (all[t[0]], all[t[1]], all[t[2]]);
        (b - a).perp_dot(c - a).abs()
    };
    tris.sort_by(|a, b| area(b).total_cmp(&area(a)));
    tris.iter().find_map(|t| {
        let m = (all[t[0]] + all[t[1]] + all[t[2]]) / 3.0;
        (regions::region_at(regions, m.as_vec2()) == Some(i)).then_some([m.x, m.y])
    })
}

/// A sketch's regions: its points are its mesh's, its lines the object's
/// own (see `Object::sketch_lines`) and its faces' edges, which is what a
/// sketch drawn before it had lines of its own was made of.
pub fn sketch_regions(doc: &Document, sketch: crate::document::ObjectId) -> Vec<Region> {
    sketch_drawing(doc, sketch)
        .map(|(points, edges)| regions::regions(&points, &edges))
        .unwrap_or_default()
}

/// A sketch's points in its plane and the lines that bound regions.
fn sketch_drawing(
    doc: &Document,
    sketch: crate::document::ObjectId,
) -> Option<(Vec<Vec2>, Vec<[u32; 2]>)> {
    let object = doc.object(sketch)?;
    if let Some(drawing) = object.drawing.as_deref() {
        return Some(drawn_edges(drawing));
    }
    let mesh = object.mesh().and_then(|m| doc.mesh(m))?;
    let points: Vec<Vec2> = mesh
        .positions()
        .iter()
        .map(|p| Vec2::new(p.x, p.y))
        .collect();
    let mut edges: Vec<[u32; 2]> = mesh.edges().to_vec();
    // Construction lines place things; they bound nothing.
    edges.extend(
        object
            .sketch_lines
            .iter()
            .copied()
            .filter(|l| !crate::sketch::Constraint::is_construction(&object.sketch, *l)),
    );
    Some((points, edges))
}

/// How finely a drawing's curves are drawn for a feature: a hundredth of a
/// millimetre from the true curve, which no part shows and no machine
/// holds.
pub const DRAWING_CHORD: f64 = 1e-5;

/// A drawing's profile curves as points and the edges between them, for
/// the region finder and the sweeps that take points: each curve drawn to
/// [`DRAWING_CHORD`], its ends shared with whatever else ends there.
pub fn drawn_edges(drawing: &crate::drawing::Drawing) -> (Vec<Vec2>, Vec<[u32; 2]>) {
    let mut points: Vec<Vec2> = Vec::new();
    let mut edges: Vec<[u32; 2]> = Vec::new();
    let index = |p: kreate_geom2d::DVec2, points: &mut Vec<Vec2>| -> u32 {
        let q = Vec2::new(p.x as f32, p.y as f32);
        if let Some(i) = points.iter().position(|o| o.distance(q) < 1e-7) {
            return i as u32;
        }
        points.push(q);
        (points.len() - 1) as u32
    };
    for (_, curve) in drawing.profile_curves() {
        let drawn = curve.tessellate(DRAWING_CHORD);
        let ids: Vec<u32> = drawn.iter().map(|p| index(*p, &mut points)).collect();
        for w in ids.windows(2) {
            if w[0] != w[1] {
                edges.push([w[0], w[1]]);
            }
        }
    }
    (points, edges)
}

/// The solid one feature makes, in its sketch's own space; empty when its
/// sketch is gone or its seeds fall in no region.
pub fn solid(doc: &Document, feature: &Feature) -> MeshData {
    solid_reaching(doc, feature, None)
}

/// [`solid`], for a feature in a body: `reach` is how far the body so far
/// lies from the feature's sketch plane at its furthest, which is how far a
/// through-all extrude goes.
pub fn solid_reaching(doc: &Document, feature: &Feature, reach: Option<f64>) -> MeshData {
    solid_up_to(doc, feature, reach, None)
}

/// A plane as a point of it and the way it faces, in whichever space.
pub type Flat = [kreate_math::DVec3; 2];

/// A plane where `m` puts it.
pub fn flat_at([at, way]: Flat, m: DAffine3) -> Flat {
    let square = m.matrix3.inverse().transpose();
    [m.transform_point3(at), (square * way).normalize_or_zero()]
}

/// Which plane a goal is, in the body's space: `faces` are the body's as it is
/// by then.
pub fn goal_plane(
    doc: &Document,
    goal: &Goal,
    to_body: DAffine3,
    faces: impl FnOnce() -> Vec<kreate_occt::FaceSignature>,
) -> Option<Flat> {
    use kreate_math::DVec3;
    match goal {
        Goal::Face(face) => {
            let found = face.resolve(&faces())?;
            // Flat, or a facet of a mesh.
            matches!(found.surface_kind, 0 | 255)
                .then(|| [DVec3::from(found.center), DVec3::from(found.normal)])
        }
        Goal::Plane(uid) => {
            let place = to_body * doc.world_transform(doc.object_by_uid(*uid)?);
            Some(flat_at([DVec3::ZERO, DVec3::Z], place)).filter(|[_, way]| *way != DVec3::ZERO)
        }
        Goal::Across { axis, at } => {
            let way = DVec3::AXES[(*axis as usize).min(2)];
            Some([way * *at, way])
        }
    }
}

/// How far an extrude goes to end at a plane: `plane` and the outline in the
/// sketch's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// The plane is level with the sketch's, and this far along its normal.
    Level(f64),
    /// It is not: this far, past all of it, and then cut along it.
    Slanted(f64),
}

/// [`Reach`] for the points of an outline. `None` where the plane stands
/// square to the sketch's, is the sketch's own, or crosses it within the
/// outline.
pub fn reach_to(plane: Flat, outline: impl Iterator<Item = DVec2>) -> Option<Reach> {
    let [at, way] = plane;
    if way.z.abs() < 0.02 {
        return None;
    }
    let up = |p: DVec2| at.z - ((p.x - at.x) * way.x + (p.y - at.y) * way.y) / way.z;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for z in outline.map(up) {
        (lo, hi) = (lo.min(z), hi.max(z));
    }
    if !(lo.is_finite() && hi.is_finite()) {
        return None;
    }
    if way.z.abs() > 1.0 - 1e-9 {
        return (at.z.abs() > 1e-9).then_some(Reach::Level(at.z));
    }
    let past = (hi - lo).max(1e-3);
    match (lo > -1e-9, hi < 1e-9) {
        (true, false) => Some(Reach::Slanted(hi + past)),
        (false, true) => Some(Reach::Slanted(lo - past)),
        _ => None,
    }
}

/// [`solid_reaching`], an extrude that goes `to` a plane ended there: the
/// plane in the sketch's own space.
pub fn solid_up_to(
    doc: &Document,
    feature: &Feature,
    reach: Option<f64>,
    to: Option<Flat>,
) -> MeshData {
    let Some(sketch) = doc.object_by_uid(feature.sketch) else {
        return MeshData::empty();
    };
    // A sweep and a loft are made in the world, from more than the one
    // sketch, and brought into the sketch's space as the rest are made.
    let world = match &feature.shape {
        Shape::Sweep {
            path,
            scale_end,
            caps,
        } => Some(
            doc.object_by_uid(*path)
                .and_then(|p| shapes::object_path(doc, p))
                .and_then(|(path, closed)| {
                    let regions = shapes::picked_regions(doc, sketch, &feature.seeds);
                    let out = shapes::set_out(doc, sketch, &regions, path, closed)?;
                    shapes::sweep_world(&out.path, closed, &out.profiles, *scale_end, *caps).ok()
                }),
        ),
        Shape::Loft { sections } => Some({
            let all: Vec<_> = std::iter::once(sketch)
                .chain(sections.iter().filter_map(|u| doc.object_by_uid(*u)))
                .filter_map(|id| shapes::section_world(doc, id))
                .collect();
            shapes::loft_world(&all).ok()
        }),
        _ => None,
    };
    // Holes: a cutter at each of the sketch's points, in its own space.
    if let Shape::Hole {
        kind,
        size,
        diameter,
        depth,
        through,
    } = feature.shape
    {
        return holes(doc, sketch, kind, size, diameter, depth, through, reach);
    }
    // A plate is made in the sketch's own plane, as an extrude is.
    if matches!(feature.shape, Shape::SheetMetal { .. }) {
        return sheet_plate(doc, feature)
            .map(|p| kreate_mesh::mech::plate(&p))
            .unwrap_or_else(MeshData::empty);
    }
    if let Some(world) = world {
        let Some(mesh) = world else {
            return MeshData::empty();
        };
        let to_sketch = doc.world_transform(sketch).inverse();
        return mapped(&mesh, false, |p| to_sketch.transform_point3(p));
    }
    let all = shape_regions(doc, sketch, &feature.shape);
    let mut out = MeshData::empty();
    for i in picked(&all, &feature.seeds) {
        let piece = match feature.shape {
            Shape::Extrude {
                distance,
                symmetric,
                more,
            } => {
                if more.to.is_some() {
                    let outline = all[i].outline.iter().map(|p| p.as_dvec2());
                    let Some((plane, way)) = to.and_then(|p| Some((p, reach_to(p, outline)?)))
                    else {
                        return MeshData::empty();
                    };
                    let (z0, z1, grow) = more.span_to(way);
                    let piece =
                        regions::extrude_region_tapered(&all[i], z0 as f32, z1 as f32, grow as f32);
                    match way {
                        Reach::Level(_) => piece,
                        Reach::Slanted(_) => {
                            // Off with what is past the plane.
                            let [at, n] = plane;
                            let n = if (n.z > 0.0) == (z1 > z0) { n } else { -n };
                            kreate_mesh::section::section(&piece, at.as_vec3(), n.as_vec3(), true)
                        }
                    }
                } else {
                    let distance = match (more.through, reach) {
                        (true, Some(reach)) => more.through_distance(distance, symmetric, reach),
                        _ => distance,
                    };
                    let (z0, z1) = more.span(distance, symmetric);
                    let grow = more.taper.tan() * (z1 - z0).abs();
                    regions::extrude_region_tapered(&all[i], z0 as f32, z1 as f32, grow as f32)
                }
            }
            Shape::Revolve { axis, angle } => {
                let Some((origin, dir)) = revolve_axis(doc, sketch, axis) else {
                    continue;
                };
                regions::revolve_region(&all[i], origin, dir, angle as f32, 64)
            }
            Shape::Round { .. }
            | Shape::Shell { .. }
            | Shape::Draft { .. }
            | Shape::Rib { .. }
            | Shape::ImportedBrep { .. }
            | Shape::Pattern { .. }
            | Shape::Circular { .. }
            | Shape::Mirror { .. }
            | Shape::Split { .. }
            | Shape::Sweep { .. }
            | Shape::Loft { .. }
            | Shape::SheetMetal { .. }
            | Shape::Hole { .. } => continue,
        };
        out = if out.num_faces() == 0 {
            piece
        } else {
            boolean(&out, &piece, BooleanOp::Union)
        };
    }
    out
}

/// Thickens the open or closed 2D curves of a rib's sketch by `thickness` in
/// the sketch plane, returning clean CCW closed polygons ready for extrusion
/// in both the exact OCCT and mesh fallback kernels.
pub(crate) fn rib_loops(doc: &Document, feature: &Feature, thickness: f64) -> Vec<Vec<[f64; 2]>> {
    if !thickness.is_finite() || thickness <= 1e-6 {
        return Vec::new();
    }
    let Some(sketch_id) = doc.object_by_uid(feature.sketch) else {
        return Vec::new();
    };
    let Some(object) = doc.object(sketch_id) else {
        return Vec::new();
    };
    let mut polylines: Vec<Vec<DVec2>> = Vec::new();
    if let Some(d) = object.drawing.as_deref() {
        for entity in &d.entities {
            if entity.construction {
                continue;
            }
            if let crate::drawing::EntityKind::Curve(c) = &entity.kind {
                let pts = c.tessellate(DRAWING_CHORD);
                if pts.len() >= 2 {
                    polylines.push(pts);
                }
            }
        }
    } else if let Some(mesh_id) = object.mesh() {
        if let Some(mesh) = doc.mesh(mesh_id) {
            let pos = mesh.positions();
            for &[a, b] in &object.sketch_lines {
                if let (Some(&pa), Some(&pb)) = (pos.get(a as usize), pos.get(b as usize)) {
                    polylines.push(vec![
                        DVec2::new(f64::from(pa.x), f64::from(pa.y)),
                        DVec2::new(f64::from(pb.x), f64::from(pb.y)),
                    ]);
                }
            }
        }
    }
    let half = thickness * 0.5;
    let mut out = Vec::new();
    for pts in polylines {
        // Deduplicate consecutive identical points.
        let mut clean: Vec<DVec2> = Vec::with_capacity(pts.len());
        for p in pts {
            if clean.last().is_none_or(|last| last.distance(p) > 1e-7) {
                clean.push(p);
            }
        }
        if clean.len() < 2 {
            continue;
        }
        let n_seg = clean.len() - 1;
        let mut left = Vec::with_capacity(clean.len());
        let mut right = Vec::with_capacity(clean.len());
        for i in 0..clean.len() {
            let n_prev = if i > 0 {
                let d = clean[i] - clean[i - 1];
                (d.length() > 1e-9).then(|| DVec2::new(-d.y, d.x).normalize())
            } else {
                None
            };
            let n_next = if i < n_seg {
                let d = clean[i + 1] - clean[i];
                (d.length() > 1e-9).then(|| DVec2::new(-d.y, d.x).normalize())
            } else {
                None
            };
            let offset = match (n_prev, n_next) {
                (Some(a), Some(b)) => {
                    let sum = a + b;
                    if sum.length_squared() < 1e-8 {
                        a * half
                    } else {
                        let miter = sum.normalize();
                        let denom = miter.dot(a).max(0.5);
                        miter * (half / denom).min(half * 2.0)
                    }
                }
                (Some(a), None) => a * half,
                (None, Some(b)) => b * half,
                (None, None) => continue,
            };
            left.push(clean[i] + offset);
            right.push(clean[i] - offset);
        }
        if left.len() < 2 {
            continue;
        }
        let mut poly: Vec<[f64; 2]> = Vec::with_capacity(left.len() * 2);
        for p in &right {
            poly.push([p.x, p.y]);
        }
        for p in left.iter().rev() {
            poly.push([p.x, p.y]);
        }
        // Ensure positive (CCW) signed area.
        let area2: f64 = (0..poly.len())
            .map(|i| {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                a[0] * b[1] - b[0] * a[1]
            })
            .sum();
        if area2 < 0.0 {
            poly.reverse();
        }
        if area2.abs() > 1e-12 {
            out.push(poly);
        }
    }
    out
}

/// A sheet metal feature's plate, in its sketch's plane: the picked region
/// (or the largest), its outline made ready to bend, and a flange on each
/// edge nearest one of the feature's edge points — or on every edge that
/// can take one. `None` for another kind of feature or a sketch with no
/// region.
pub fn sheet_plate(doc: &Document, feature: &Feature) -> Option<kreate_mesh::mech::Plate> {
    let Shape::SheetMetal {
        thickness,
        radius,
        k_factor,
        angle,
        height,
        edges,
        flat,
        own,
    } = &feature.shape
    else {
        return None;
    };
    let (outline, holes) = sheet_region(doc, feature)?;
    let outline = kreate_mesh::mech::plate_outline(&outline);
    let t = *thickness as f32;
    let nearest = |e: &[f64; 2]| edge_at(&outline, *e);
    let chosen: Vec<usize> = if edges.is_empty() {
        // Every edge long enough to bend: four times the bend's reach.
        kreate_mesh::mech::flangeable_edges(&outline, 4.0 * (*radius as f32 + t))
    } else {
        edges.iter().filter_map(nearest).collect()
    };
    // Each edge's own flange, over what the rest are.
    let mut flanges: std::collections::BTreeMap<usize, (f64, f64)> =
        chosen.into_iter().map(|e| (e, (*height, *angle))).collect();
    for f in own {
        let Some(edge) = nearest(&f.at) else { continue };
        if f.height > 0.0 {
            flanges.insert(edge, (f.height, f.angle));
        } else {
            flanges.remove(&edge);
        }
    }
    Some(kreate_mesh::mech::Plate {
        outline,
        holes,
        thickness: t,
        radius: *radius as f32,
        k_factor: *k_factor as f32,
        flanges: flanges
            .into_iter()
            .map(|(edge, (height, angle))| kreate_mesh::mech::Flange {
                edge,
                angle: angle as f32,
                height: height as f32,
            })
            .collect(),
        flat: *flat,
    })
}

/// The edge of a plate nearest to a point of its sketch's plane, as its flanges
/// name one.
pub fn plate_edge_at(plate: &kreate_mesh::mech::Plate, at: [f64; 2]) -> Option<usize> {
    edge_at(&plate.outline, at)
}

fn edge_at(outline: &[Vec2], at: [f64; 2]) -> Option<usize> {
    let n = outline.len();
    let q = Vec2::new(at[0] as f32, at[1] as f32);
    let far = |k: usize| {
        let (a, b) = (outline[k], outline[(k + 1) % n]);
        let ab = b - a;
        let s = ((q - a).dot(ab) / ab.length_squared().max(1e-20)).clamp(0.0, 1.0);
        (a + ab * s).distance(q)
    };
    (0..n).min_by(|&i, &j| far(i).total_cmp(&far(j)))
}

/// The region a sheet metal feature cuts its plate to: the picked one, or the
/// sketch's largest.
fn sheet_region(doc: &Document, feature: &Feature) -> Option<shapes::Region2> {
    let sketch = doc.object_by_uid(feature.sketch)?;
    shapes::picked_regions(doc, sketch, &feature.seeds)
        .into_iter()
        .next()
        .or_else(|| shapes::largest_region(doc, sketch))
}

/// Where a pattern puts its copies, in the body's space: each copy's move
/// from the original, the original's own left out. A mirror's one turns what it
/// moves inside out.
pub fn pattern_moves(doc: &Document, shape: &Shape, to_body: DAffine3) -> Vec<DAffine3> {
    use kreate_math::{DQuat, DVec3};
    match shape {
        Shape::Pattern {
            count,
            step,
            count2,
            step2,
            ..
        } => {
            let (a, b) = (DVec3::from_array(*step), DVec3::from_array(*step2));
            let mut out = Vec::new();
            for j in 0..(*count2).max(1) {
                for i in 0..(*count).max(1) {
                    if i == 0 && j == 0 {
                        continue;
                    }
                    out.push(DAffine3::from_translation(a * i as f64 + b * j as f64));
                }
            }
            out
        }
        Shape::Circular {
            count,
            axis,
            angle,
            around,
            ..
        } => {
            // The axis: a construction axis's Z through its middle, in the
            // body's space; else the body's own.
            let (origin, dir) = match around.and_then(|u| doc.object_by_uid(u)) {
                Some(id) => {
                    let w = to_body * doc.world_transform(id);
                    (
                        w.translation,
                        w.transform_vector3(DVec3::Z).normalize_or_zero(),
                    )
                }
                None => (
                    DVec3::ZERO,
                    match axis {
                        0 => DVec3::X,
                        1 => DVec3::Y,
                        _ => DVec3::Z,
                    },
                ),
            };
            if dir == DVec3::ZERO {
                return Vec::new();
            }
            let n = (*count).max(1);
            let whole = angle.abs() >= std::f64::consts::TAU - 1e-6 || *angle == 0.0;
            let each = if whole {
                std::f64::consts::TAU / n as f64
            } else if n > 1 {
                angle / (n - 1) as f64
            } else {
                0.0
            };
            (1..n)
                .map(|k| {
                    DAffine3::from_translation(origin)
                        * DAffine3::from_quat(DQuat::from_axis_angle(dir, each * k as f64))
                        * DAffine3::from_translation(-origin)
                })
                .collect()
        }
        Shape::Mirror { axis, .. } => {
            let mut scale = DVec3::ONE;
            scale[(*axis as usize).min(2)] = -1.0;
            vec![DAffine3::from_scale(scale)]
        }
        _ => Vec::new(),
    }
}

/// Where a sketch's holes go, in its own plane: its points, or with none
/// its circles' centres.
pub fn hole_points(doc: &Document, sketch: crate::document::ObjectId) -> Vec<DVec2> {
    let Some(d) = doc.object(sketch).and_then(|o| o.drawing.as_deref()) else {
        return Vec::new();
    };
    let points: Vec<DVec2> = d
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            crate::drawing::EntityKind::Point(p) => Some(*p),
            _ => None,
        })
        .collect();
    if !points.is_empty() {
        return points;
    }
    d.entities
        .iter()
        .filter(|e| !e.construction)
        .filter_map(|e| match &e.kind {
            crate::drawing::EntityKind::Curve(kreate_geom2d::Curve2D::Circle { c, .. }) => Some(*c),
            _ => None,
        })
        .collect()
}

/// The cutters of a hole feature, in the sketch's space: one at each of
/// its points, going down its Z — through all, past `reach`, when asked.
#[allow(clippy::too_many_arguments)]
fn holes(
    doc: &Document,
    sketch: crate::document::ObjectId,
    kind: u32,
    size: u32,
    diameter: f64,
    depth: f64,
    through: bool,
    reach: Option<f64>,
) -> MeshData {
    use kreate_mesh::mech::{hole_cutter, HoleKind, METRIC};
    let kind = match kind {
        1 => HoleKind::Counterbore,
        2 => HoleKind::Countersink,
        3 => HoleKind::Tapped,
        _ => HoleKind::Simple,
    };
    let Some(size) = METRIC.get(size as usize) else {
        return MeshData::empty();
    };
    let depth = match (through, reach) {
        (true, Some(reach)) => reach * 1.001 + 1e-4,
        (true, None) => depth.max(0.1),
        _ => depth,
    };
    if depth.is_nan() || depth <= 0.0 {
        return MeshData::empty();
    }
    let cutter = hole_cutter(
        kind,
        size,
        (diameter > 0.0).then_some(diameter),
        depth,
        through,
    );
    let points = hole_points(doc, sketch);
    let placed: Vec<MeshData> = points
        .iter()
        .map(|p| {
            mapped(&cutter, false, |q| {
                q + kreate_math::DVec3::new(p.x, p.y, 0.0)
            })
        })
        .collect();
    let parts: Vec<kreate_mesh::edit::join::Part<'_>> = placed
        .iter()
        .map(|m| kreate_mesh::edit::join::Part {
            mesh: m,
            transform: DAffine3::IDENTITY,
        })
        .collect();
    if parts.is_empty() {
        return MeshData::empty();
    }
    kreate_mesh::edit::join::join(&parts).0
}

/// `piece` joined to or cut from `out`, as `op` says; the first piece
/// starts the body.
fn combine(out: MeshData, piece: &MeshData, op: Operation) -> MeshData {
    if out.num_faces() == 0 {
        return match op {
            Operation::Join => piece.clone(),
            // Nothing to take from, nothing to share with.
            Operation::Cut | Operation::Intersect => out,
        };
    }
    let op = match op {
        Operation::Join => BooleanOp::Union,
        Operation::Cut => BooleanOp::Difference,
        Operation::Intersect => BooleanOp::Intersect,
    };
    boolean(&out, piece, op)
}

/// `piece` with every position put through `f`, its faces turned round
/// when `f` turns the solid inside out.
fn mapped(
    piece: &MeshData,
    flip: bool,
    f: impl Fn(kreate_math::DVec3) -> kreate_math::DVec3,
) -> MeshData {
    let positions: Vec<kreate_math::Vec3> = piece
        .positions()
        .iter()
        .map(|p| f(p.as_dvec3()).as_vec3())
        .collect();
    let faces: Vec<Vec<u32>> = piece
        .faces()
        .map(|face| {
            if flip {
                face.iter().rev().copied().collect()
            } else {
                face.to_vec()
            }
        })
        .collect();
    MeshData::from_faces(positions, &faces)
}

/// The faces of `mesh` that face `dir` and lie furthest that way: a box's
/// top, for +Z, however many faces it is in.
fn faces_facing(mesh: &MeshData, dir: kreate_math::DVec3) -> Vec<u32> {
    let p = mesh.positions();
    let mut candidates: Vec<(u32, f64)> = Vec::new();
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        let mut n = kreate_math::DVec3::ZERO;
        let mut c = kreate_math::DVec3::ZERO;
        for i in 0..ring.len() {
            let (a, b) = (
                p[ring[i] as usize].as_dvec3(),
                p[ring[(i + 1) % ring.len()] as usize].as_dvec3(),
            );
            n += a.cross(b);
            c += a;
        }
        let n = n.normalize_or_zero();
        if n.dot(dir) > 0.999 {
            candidates.push((f, (c / ring.len() as f64).dot(dir)));
        }
    }
    let Some(top) = candidates
        .iter()
        .map(|c| c.1)
        .fold(None, |m: Option<f64>, d| Some(m.map_or(d, |m| m.max(d))))
    else {
        return Vec::new();
    };
    let scale = p
        .iter()
        .map(|v| v.as_dvec3().length())
        .fold(0.0f64, f64::max)
        .max(1e-9);
    candidates
        .into_iter()
        .filter(|(_, d)| (top - d).abs() < 1e-6 * scale.max(1.0))
        .map(|(f, _)| f)
        .collect()
}

/// A body: its features run in order, in its own space. The first one
/// starts it whatever it says; after that, each joins or cuts.
pub fn body(doc: &Document, features: &[Feature], body_world: DAffine3) -> MeshData {
    body_with_status(doc, features, body_world).0
}

/// The body an object is, as it is now, in its own space. `None` for one that
/// is no body.
///
/// Where the kernel is not there, or gives up on it, a part of a CAD file goes
/// on from the triangles the object holds of it.
pub fn body_of(doc: &Document, id: crate::document::ObjectId) -> Option<MeshData> {
    let mut body = unpainted_body_of(doc, id)?;
    crate::looks::lay(&mut body, &doc.object(id)?.looks.faces);
    Some(body)
}

/// The same with every face in the slot its features give it, and none in one
/// of its own ([`crate::looks::Looks::faces`]).
pub fn unpainted_body_of(doc: &Document, id: crate::document::ObjectId) -> Option<MeshData> {
    let object = doc.object(id).filter(|o| !o.features.is_empty())?;
    let held = object.mesh().and_then(|m| doc.mesh(m));
    let place = doc.world_transform(id);
    Some(body_with_status_base(doc, &object.features, place, held).0)
}

/// The features a body is built from: `features` without what is suppressed,
/// what is past the rollback marker, and what repeats either. The one rule
/// for the screen, an export and anything that asks the kernel for the body,
/// so that none of them builds a body the others do not show.
pub fn active_features(doc: &Document, features: &[Feature]) -> Vec<Feature> {
    active_places(doc, features)
        .into_iter()
        .map(|i| features[i].clone())
        .collect()
}

/// Where [`active_features`] stand among `features`.
fn active_places(doc: &Document, features: &[Feature]) -> Vec<usize> {
    // A pattern, a ring or a mirror repeats the feature before it: with that
    // one left out there is nothing of its own to repeat, and it goes too —
    // taken as it stood, it repeated whatever came before that instead, and a
    // suppressed hole's pattern made five plates. One that names what it
    // repeats goes when all of that is left out.
    let mut source_gone = false;
    let mut gone: Vec<u64> = Vec::new();
    (0..features.len())
        .filter(|i| {
            let f = &features[*i];
            let left_out = f.suppressed || doc.design.rollback.is_some_and(|r| f.order > r);
            let nothing_left = match f.repeats() {
                None => false,
                Some([]) => source_gone,
                // Those that are not there at all are not left out: it fails,
                // and says why.
                Some(of) => {
                    let there = |o: &&u64| features.iter().any(|g| g.order == **o);
                    let mut there = of.iter().filter(there).peekable();
                    there.peek().is_some() && there.all(|o| gone.contains(o))
                }
            };
            let from_sketch = matches!(
                f.shape,
                Shape::Extrude { .. }
                    | Shape::Revolve { .. }
                    | Shape::Sweep { .. }
                    | Shape::Loft { .. }
                    | Shape::SheetMetal { .. }
                    | Shape::Hole { .. }
                    | Shape::Rib { .. }
            );
            if from_sketch {
                source_gone = left_out;
            }
            if left_out || nothing_left {
                gone.push(f.order);
            }
            !left_out && !nothing_left
        })
        .collect()
}

/// Why a feature made nothing of the body, as a catalogue key: its sketch
/// gone, its regions closed up or changed, its edges gone, nothing before
/// it to repeat. Or [`NOT_EXACT`]. One for each of `features`; `None` for one
/// that built, or is left out.
pub type FeatureStatus = Option<&'static str>;

/// What the exact kernel could not make, and so the whole body is of flat
/// faces: nothing to see on the screen, and all the difference in a STEP file.
pub const NOT_EXACT: &str = "feature-not-exact";

/// [`body`], with what became of each feature.
pub fn body_with_status(
    doc: &Document,
    features: &[Feature],
    body_world: DAffine3,
) -> (MeshData, Vec<FeatureStatus>) {
    body_with_status_base(doc, features, body_world, None)
}

/// [`body_with_status`] with an optional stored fallback mesh for `ImportedBrep`
/// bodies when OpenCASCADE is unavailable.
pub fn body_with_status_base(
    doc: &Document,
    features: &[Feature],
    body_world: DAffine3,
    base_mesh: Option<&MeshData>,
) -> (MeshData, Vec<FeatureStatus>) {
    let mut status: Vec<FeatureStatus> = vec![None; features.len()];
    // Where each of what is built stands among all of them, for its status.
    let places = active_places(doc, features);
    // Without what is left out, for the kernel and the meshes alike.
    let live: Vec<Feature>;
    let features = if places.len() < features.len() {
        live = places.iter().map(|i| features[*i].clone()).collect();
        &live[..]
    } else {
        features
    };
    // Exactly, by the kernel, where it is there and can; otherwise as
    // meshes, as below. The kernel builds a body whole or not at all, so
    // what it builds failed nowhere.
    let gave_up = match exact::body_mesh(doc, features, body_world) {
        Ok(exact) => return (exact, status),
        Err(at) => at,
    };
    let place = |i: usize| places.get(i).copied();
    let to_body = body_world.inverse();
    let mut out = MeshData::empty();
    // The solids the features made, in the body's space, with what they did:
    // what a pattern or a mirror repeats.
    let mut made: made::Made<std::sync::Arc<MeshData>> = Default::default();
    for (i, f) in features.iter().enumerate() {
        let mut fail = |why: &'static str| {
            if let Some(at) = place(i) {
                status[at] = Some(why);
            }
        };
        // These work on what the body is so far, not on a sketch.
        match f.shape {
            Shape::Round {
                radius,
                chamfer,
                distance2,
                ref edges,
                ref edge_refs,
                radius2,
            } => {
                if out.num_faces() > 0 && radius > 0.0 {
                    let resolved = if edge_refs.is_empty() {
                        edges.clone()
                    } else {
                        let now = crate::topo::Edges::of_mesh(&out);
                        edge_refs.iter().filter_map(|r| now.find(r)).collect()
                    };
                    let points: Vec<kreate_math::Vec3> = resolved
                        .iter()
                        .map(|p| kreate_math::DVec3::from_array(*p).as_vec3())
                        .collect();
                    let named = !edges.is_empty() || !edge_refs.is_empty();
                    if named
                        && kreate_mesh::modifiers::bevel::chosen_edges(&out, &points).is_empty()
                    {
                        // The body stays as it is: with no points below, every
                        // edge of it would be rounded.
                        fail("feature-failed-edges");
                        continue;
                    }
                    // As it is on the whole, where the two ends of an edge or
                    // the two faces beside it differ.
                    let other = if chamfer { distance2 } else { radius2 };
                    let eff_radius = if other > 1e-9 {
                        ((radius + other) * 0.5) as f32
                    } else {
                        radius as f32
                    };
                    out = kreate_mesh::modifiers::bevel::round_chosen(
                        &out, eff_radius, chamfer, &points,
                    );
                }
                continue;
            }
            Shape::Shell {
                thickness,
                open,
                ref open_faces,
            } => {
                if out.num_faces() > 0 && thickness > 0.0 {
                    let open_idx: Vec<u32> = if !open_faces.is_empty() {
                        let sigs = crate::topo::face_signatures_from_mesh(&out);
                        let resolved = crate::topo::resolve_face_indices(open_faces, &sigs);
                        if !resolved.is_empty() {
                            crate::topo::level_with(&out, &resolved)
                        } else {
                            side_direction(open)
                                .map(|dir| faces_facing(&out, dir))
                                .unwrap_or_default()
                        }
                    } else {
                        side_direction(open)
                            .map(|dir| faces_facing(&out, dir))
                            .unwrap_or_default()
                    };
                    out = kreate_mesh::mech::shell(&out, &open_idx, thickness as f32);
                }
                continue;
            }
            Shape::Draft {
                angle,
                pull,
                neutral,
            } => {
                if out.num_faces() > 0 && angle.abs() > 1e-9 && angle.abs() < 1.4 {
                    let pull_dir =
                        kreate_math::DVec3::from_array(pull).normalize_or(kreate_math::DVec3::Z);
                    let neutral_pt = kreate_math::DVec3::from_array(neutral);
                    let tan_a = angle.tan();
                    // Compute bounding centroid in the plane perpendicular to pull.
                    let b = out.bounds();
                    let mid = ((b.min + b.max) * 0.5).as_dvec3();
                    let mut next = out.clone();
                    for p in next.positions_mut() {
                        let v = p.as_dvec3();
                        let h = (v - neutral_pt).dot(pull_dir);
                        let rel = v - mid;
                        let radial = rel - pull_dir * rel.dot(pull_dir);
                        let r_len = radial.length();
                        if r_len > 1e-6 && h.abs() > 1e-9 {
                            let shift = radial / r_len * (h * tan_a);
                            *p = (v - shift).as_vec3();
                        }
                    }
                    out = next;
                }
                continue;
            }
            Shape::Rib {
                thickness,
                depth,
                flip,
            } => {
                let loops = rib_loops(doc, f, thickness);
                if loops.is_empty() {
                    fail(if doc.object_by_uid(f.sketch).is_none() {
                        "feature-failed-sketch"
                    } else {
                        "feature-failed-region"
                    });
                    continue;
                }
                let sketch_world = doc
                    .object_by_uid(f.sketch)
                    .map(|id| doc.world_transform(id))
                    .unwrap_or(DAffine3::IDENTITY);
                let eff_depth = if depth > 1e-6 {
                    depth
                } else if out.num_faces() > 0 {
                    let to_sketch = (to_body * sketch_world).inverse();
                    out.positions()
                        .iter()
                        .map(|p| to_sketch.transform_point3(p.as_dvec3()).z.abs())
                        .fold(0.0f64, f64::max)
                        .max(thickness * 4.0)
                } else {
                    (thickness * 4.0).max(0.01)
                };
                let (z0, z1) = if flip {
                    (0.0f32, eff_depth as f32)
                } else {
                    (-(eff_depth as f32), 0.0f32)
                };
                let mut piece = MeshData::empty();
                for poly in loops {
                    let outline: Vec<Vec2> = poly
                        .iter()
                        .map(|p| Vec2::new(p[0] as f32, p[1] as f32))
                        .collect();
                    let reg = Region {
                        outline,
                        holes: Vec::new(),
                    };
                    let seg = regions::extrude_region_tapered(&reg, z0, z1, 0.0);
                    piece = if piece.num_faces() == 0 {
                        seg
                    } else {
                        boolean(&piece, &seg, BooleanOp::Union)
                    };
                }
                if piece.num_faces() > 0 {
                    let to_body_from_sketch = to_body * sketch_world;
                    let placed = mapped(&piece, false, |p| to_body_from_sketch.transform_point3(p));
                    let placed = std::sync::Arc::new(placed);
                    out = combine(out, &placed, f.operation);
                    made.put(f, placed);
                }
                continue;
            }
            Shape::ImportedBrep { .. } => {
                if let Some(m) = base_mesh {
                    if m.num_faces() > 0 {
                        out = combine(out, m, f.operation);
                        made.put(f, std::sync::Arc::new(m.clone()));
                    }
                }
                continue;
            }
            Shape::Pattern { .. } | Shape::Circular { .. } | Shape::Mirror { .. } => {
                let of = made.repeated_by(f);
                if of.is_empty() {
                    fail("feature-failed-source");
                }
                let mut copies = Vec::new();
                for m in pattern_moves(doc, &f.shape, to_body) {
                    let turned = m.matrix3.determinant() < 0.0;
                    for (piece, op) in &of {
                        let copy = mapped(piece, turned, |p| m.transform_point3(p));
                        out = combine(out, &copy, *op);
                        copies.push((std::sync::Arc::new(copy), *op));
                    }
                }
                made.copies(f, copies);
                continue;
            }
            Shape::Split { by, other } => {
                let plane = goal_plane(doc, &by, to_body, || {
                    crate::topo::face_signatures_from_mesh(&out)
                });
                let Some([at, way]) = plane else {
                    fail("feature-failed-goal");
                    continue;
                };
                let way = if other { -way } else { way };
                let left = kreate_mesh::section::section(&out, at.as_vec3(), way.as_vec3(), true);
                if left.num_faces() == 0 {
                    // Nothing would be left: the plane passes it by.
                    fail("feature-failed-split");
                    continue;
                }
                out = left;
                continue;
            }
            Shape::Extrude { .. }
            | Shape::Revolve { .. }
            | Shape::Sweep { .. }
            | Shape::Loft { .. }
            | Shape::SheetMetal { .. }
            | Shape::Hole { .. } => {}
        }
        let sketch_world = doc
            .object_by_uid(f.sketch)
            .map(|id| doc.world_transform(id))
            .unwrap_or(DAffine3::IDENTITY);
        // Through all: how far the body so far lies from the sketch's
        // plane, in the sketch's own space, which is what it has to pass.
        let reach = match f.shape {
            Shape::Hole { through: true, .. } if out.num_faces() > 0 => {
                let to_sketch = (to_body * sketch_world).inverse();
                Some(
                    out.positions()
                        .iter()
                        .map(|p| to_sketch.transform_point3(p.as_dvec3()).z.abs())
                        .fold(0.0f64, f64::max),
                )
            }
            Shape::Extrude { more, .. } if more.through && out.num_faces() > 0 => {
                let to_sketch = (to_body * sketch_world).inverse();
                Some(
                    out.positions()
                        .iter()
                        .map(|p| to_sketch.transform_point3(p.as_dvec3()).z.abs())
                        .fold(0.0f64, f64::max),
                )
            }
            _ => None,
        };
        let into = to_body * sketch_world;
        let goal = match f.shape {
            Shape::Extrude { more, .. } => more.to,
            _ => None,
        };
        let to = goal
            .and_then(|goal| {
                goal_plane(doc, &goal, to_body, || {
                    crate::topo::face_signatures_from_mesh(&out)
                })
            })
            .map(|plane| flat_at(plane, into.inverse()));
        let mut piece = solid_up_to(doc, f, reach, to);
        if piece.num_faces() == 0 {
            let picks = doc
                .object_by_uid(f.sketch)
                .map(|s| picked(&shape_regions(doc, s, &f.shape), &f.seeds).len());
            fail(match picks {
                None => "feature-failed-sketch",
                Some(1..) if goal.is_some() => "feature-failed-goal",
                Some(_) => "feature-failed-region",
            });
            // Nothing made — its sketch gone, its region closed up: what
            // follows has nothing of this one to repeat.
            made.nothing();
            continue;
        }
        for p in piece.positions_mut() {
            *p = into.transform_point3(p.as_dvec3()).as_vec3();
        }
        out = combine(out, &piece, f.operation);
        made.put(f, std::sync::Arc::new(piece));
    }
    // The one the kernel could not make, if the meshes had nothing against
    // it: the body is there, and is flat faces from end to end.
    if let Some(at) = gave_up.and_then(place) {
        status[at].get_or_insert(NOT_EXACT);
    }
    (out, status)
}

/// The order a feature made now takes: the next on the timeline — or,
/// rolled back, the one just after the marker, those after it moved one
/// on to make room (and what is held to them with them), and the marker
/// after the new one, as Fusion puts a feature in where the marker is.
pub fn take_order(doc: &mut Document) -> u64 {
    let Some(r) = doc.design.rollback else {
        return next_order(doc);
    };
    let ids: Vec<crate::document::ObjectId> = doc.objects().map(|(id, _)| id).collect();
    for id in ids {
        if let Some(o) = doc.object_mut(id) {
            for f in &mut o.features {
                if f.order > r {
                    f.order += 1;
                }
                for of in f.repeats_mut().into_iter().flatten() {
                    if *of > r {
                        *of += 1;
                    }
                }
            }
            // Drawn on a body as it was at a later place than the marker.
            if let Some(face) = o.host_face.as_mut().filter(|f| f.feature_order > r) {
                face.feature_order += 1;
            }
        }
    }
    for b in &mut doc.design.bindings {
        if let crate::design::Bound::FeatureAmount { order, .. } = &mut b.target {
            if *order > r {
                *order += 1;
            }
        }
    }
    for c in &mut doc.design.configurations {
        for (_, order) in &mut c.left_out {
            if *order > r {
                *order += 1;
            }
        }
    }
    doc.design.rollback = Some(r + 1);
    r + 1
}

/// Puts a feature among a body's where its order has it. They are built as
/// they are listed: at the end of the list, one made with the timeline rolled
/// back was built last once it was rolled on, whatever the timeline said.
pub fn put_in(features: &mut Vec<Feature>, f: Feature) {
    let later = features.iter().position(|g| g.order > f.order);
    features.insert(later.unwrap_or(features.len()), f);
}

/// Streams `fmt::Debug` bytes straight into a `Hasher` without allocating a `String`.
struct HashStream<'a, H>(&'a mut H);

impl<H: std::hash::Hasher> std::fmt::Write for HashStream<'_, H> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.write(s.as_bytes());
        Ok(())
    }
}

/// What a body's shape depends on, for the cache: its features, each
/// sketch's points and place, and its own place.
pub fn key(doc: &Document, features: &[Feature], body_world: DAffine3) -> u64 {
    use std::fmt::Write as _;
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in features {
        match &f.shape {
            Shape::ImportedBrep { brep } => {
                "imported_brep".hash(&mut h);
                brep.len().hash(&mut h);
                brep.hash(&mut h);
            }
            other => {
                let _ = write!(HashStream(&mut h), "{other:?}");
            }
        }
        f.sketch.hash(&mut h);
        for s in &f.seeds {
            s[0].to_bits().hash(&mut h);
            s[1].to_bits().hash(&mut h);
        }
        f.operation.hash(&mut h);
        f.order.hash(&mut h);
        f.suppressed.hash(&mut h);
    }
    doc.design.rollback.hash(&mut h);
    // Where each thing it is made from stands *from the body*, to a
    // nanometre: a body moved with its sketches is the same body, and
    // built again at every step of a drag it was a boolean per frame.
    let to_body = body_world.inverse();
    let mut seen_refs = Vec::new();
    for uid in features.iter().flat_map(Feature::references) {
        if seen_refs.contains(&uid) {
            continue;
        }
        seen_refs.push(uid);
        if let Some(id) = doc.object_by_uid(uid) {
            uid.hash(&mut h);
            for v in (to_body * doc.world_transform(id)).to_cols_array() {
                ((v * 1e9).round() as i64).hash(&mut h);
            }
            if let Some(o) = doc.object(id) {
                // A path that is a curve: its points are the curve's.
                if let Some(curve) = &o.curve {
                    curve.key().hash(&mut h);
                }
                o.sketch_lines.hash(&mut h);
                // Which of its lines are construction: they bound no region.
                if !o.sketch.is_empty() {
                    let _ = write!(HashStream(&mut h), "{:?}", o.sketch);
                }
                // A drawing's geometry (curves & points, ignoring text/labels/colours).
                if let Some(d) = o.drawing.as_deref() {
                    d.geometry_hash(&mut h);
                }
            }
            if let Some(mesh) = doc
                .object(id)
                .and_then(|o| o.mesh())
                .and_then(|m| doc.mesh_arc(m))
            {
                (std::sync::Arc::as_ptr(mesh) as usize).hash(&mut h);
            }
        }
    }
    h.finish()
}

/// The next place on the timeline.
pub fn next_order(doc: &Document) -> u64 {
    doc.objects()
        .flat_map(|(_, o)| o.features.iter().map(|f| f.order))
        .max()
        .map_or(1, |m| m + 1)
}

/// A seed point in sketch space, as stored.
pub fn seed(p: DVec2) -> [f64; 2] {
    p.to_array()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Object, ObjectData};
    use kreate_math::Vec3;
    use kreate_mesh::measure::mass_properties;

    /// A sketch object of the given loops, each closed, in the XY plane: its
    /// points a mesh of no faces, its lines its own.
    fn sketch(doc: &mut Document, loops: &[Vec<Vec2>]) -> Uid {
        let mut points = Vec::new();
        let mut lines: Vec<[u32; 2]> = Vec::new();
        for l in loops {
            let s = points.len() as u32;
            points.extend(l.iter().map(|p| Vec3::new(p.x, p.y, 0.0)));
            for i in 0..l.len() as u32 {
                lines.push([s + i, s + (i + 1) % l.len() as u32]);
            }
        }
        let m = doc.add_mesh(MeshData::from_faces(points, &[]));
        let mut object = Object::new("Sketch", ObjectData::Mesh(m));
        object.sketch_lines = lines;
        let id = doc.add_object(object);
        doc.object_uid(id).expect("uid")
    }

    fn rect(w: f32, h: f32) -> Vec<Vec2> {
        vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(w, 0.0),
            Vec2::new(w, h),
            Vec2::new(0.0, h),
        ]
    }

    fn circle(c: Vec2, r: f32) -> Vec<Vec2> {
        (0..48)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 48.0;
                c + Vec2::new(a.cos(), a.sin()) * r
            })
            .collect()
    }

    #[test]
    fn a_plate_extruded_and_its_hole_cut_has_the_volume_it_should() {
        let mut doc = Document::new();
        let s = sketch(
            &mut doc,
            &[rect(0.04, 0.02), circle(Vec2::new(0.02, 0.01), 0.005)],
        );
        // The whole plate, then the disc taken out of it again — the hole as
        // Fusion makes it, a cut of the inner region.
        let plate = Feature {
            shape: Shape::Extrude {
                distance: 0.01,
                symmetric: false,
                more: Default::default(),
            },
            sketch: s,
            seeds: vec![[0.002, 0.002], [0.02, 0.01]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        let hole = Feature {
            seeds: vec![[0.02, 0.01]],
            operation: Operation::Cut,
            order: 2,
            ..plate.clone()
        };
        let solid = body(&doc, std::slice::from_ref(&plate), DAffine3::IDENTITY);
        let full = mass_properties(&solid, |p| p).volume;
        assert!((full - 0.04 * 0.02 * 0.01).abs() < 1e-8, "{full}");
        let holed = body(&doc, &[plate, hole], DAffine3::IDENTITY);
        let v = mass_properties(&holed, |p| p).volume;
        let disc = std::f64::consts::PI * 0.005f64.powi(2) * 0.01;
        assert!(
            (v - (full - disc)).abs() < full * 5e-3,
            "{v} against {}",
            full - disc
        );
    }

    /// What an extrude has beside its distance: a start offset, a second
    /// side, through all of the body in its way, and keeping only what it
    /// shares with the body.
    #[test]
    fn an_extrude_starts_off_the_plane_goes_both_ways_and_through_all() {
        let mut doc = Document::new();
        let s = sketch(
            &mut doc,
            &[rect(0.04, 0.02), circle(Vec2::new(0.02, 0.01), 0.005)],
        );
        let extrude = |distance: f64, more: ExtrudeMore| Shape::Extrude {
            distance,
            symmetric: false,
            more,
        };
        let plate = Feature {
            shape: extrude(0.01, ExtrudeMore::default()),
            sketch: s,
            seeds: vec![[0.002, 0.002], [0.02, 0.01]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        let area = 0.04 * 0.02;
        let volume = |features: &[Feature]| {
            mass_properties(&body(&doc, features, DAffine3::IDENTITY), |p| p).volume
        };
        // From 2 mm off the plane, 10 mm on: the same slab, higher.
        let lifted = Feature {
            shape: extrude(
                0.01,
                ExtrudeMore {
                    offset: 0.002,
                    ..Default::default()
                },
            ),
            ..plate.clone()
        };
        let made = body(&doc, std::slice::from_ref(&lifted), DAffine3::IDENTITY);
        let b = made.bounds();
        assert!(
            (b.min.z - 0.002).abs() < 1e-6 && (b.max.z - 0.012).abs() < 1e-6,
            "{b:?}"
        );
        // 10 mm one way and 4 the other.
        let both = Feature {
            shape: extrude(
                0.01,
                ExtrudeMore {
                    second: 0.004,
                    ..Default::default()
                },
            ),
            ..plate.clone()
        };
        let v = volume(std::slice::from_ref(&both));
        assert!((v - area * 0.014).abs() < area * 0.014 * 1e-3, "{v}");
        // The disc cut through all, asked for only a hair deep: all the
        // way, however thick the plate.
        let disc = std::f64::consts::PI * 0.005f64.powi(2);
        let through = Feature {
            shape: extrude(
                0.0001,
                ExtrudeMore {
                    through: true,
                    ..Default::default()
                },
            ),
            seeds: vec![[0.02, 0.01]],
            operation: Operation::Cut,
            order: 2,
            ..plate.clone()
        };
        let v = volume(&[plate.clone(), through.clone()]);
        let want = (area - disc) * 0.01;
        assert!((v - want).abs() < want * 5e-3, "{v} against {want}");
        // The plate made three times as thick: still through.
        let thick = Feature {
            shape: extrude(0.03, ExtrudeMore::default()),
            ..plate.clone()
        };
        let v = volume(&[thick, through]);
        let want = (area - disc) * 0.03;
        assert!((v - want).abs() < want * 5e-3, "{v} against {want}");
        // Intersect: only the disc of the plate is left.
        let shared = Feature {
            shape: extrude(0.05, ExtrudeMore::default()),
            seeds: vec![[0.02, 0.01]],
            operation: Operation::Intersect,
            order: 2,
            ..plate.clone()
        };
        let v = volume(&[plate, shared]);
        let want = disc * 0.01;
        assert!((v - want).abs() < want * 2e-2, "{v} against {want}");
    }

    /// A pattern repeats the feature before it: with that one suppressed
    /// it has nothing of its own to repeat, and does not take up the one
    /// before that instead.
    #[test]
    fn a_pattern_goes_with_the_feature_it_repeats() {
        let mut doc = Document::new();
        let s = sketch(
            &mut doc,
            &[rect(0.04, 0.02), circle(Vec2::new(0.02, 0.01), 0.005)],
        );
        let plate = Feature {
            shape: Shape::Extrude {
                distance: 0.01,
                symmetric: false,
                more: Default::default(),
            },
            sketch: s,
            seeds: vec![[0.002, 0.002], [0.02, 0.01]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        let hole = Feature {
            seeds: vec![[0.02, 0.01]],
            operation: Operation::Cut,
            order: 2,
            suppressed: true,
            ..plate.clone()
        };
        let pattern = Feature {
            shape: Shape::Pattern {
                of: Vec::new(),
                count: 3,
                step: [0.1, 0.0, 0.0],
                count2: 1,
                step2: [0.0; 3],
            },
            order: 3,
            ..plate.clone()
        };
        let made = body(&doc, &[plate, hole, pattern], DAffine3::IDENTITY);
        let v = mass_properties(&made, |p| p).volume;
        // One plate, whole: not three of them.
        let want = 0.04 * 0.02 * 0.01;
        assert!((v - want).abs() < want * 1e-3, "{v} against {want}");
    }

    /// An export and the kernel's own questions build from the same list the
    /// screen does, and a feature that fails says so of itself, not of one
    /// left out before it.
    #[test]
    fn what_repeats_a_feature_left_out_is_left_out_for_everyone() {
        let mut doc = Document::new();
        let s = sketch(&mut doc, &[rect(0.04, 0.02)]);
        let plate = Feature {
            shape: Shape::Extrude {
                distance: 0.01,
                symmetric: false,
                more: Default::default(),
            },
            sketch: s,
            seeds: vec![[0.002, 0.002]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        let second = Feature {
            order: 2,
            suppressed: true,
            ..plate.clone()
        };
        let pattern = Feature {
            shape: Shape::Pattern {
                of: Vec::new(),
                count: 3,
                step: [0.1, 0.0, 0.0],
                count2: 1,
                step2: [0.0; 3],
            },
            order: 3,
            ..plate.clone()
        };
        // A region that is not there.
        let lost = Feature {
            seeds: vec![[5.0, 5.0]],
            order: 4,
            ..plate.clone()
        };
        let mut features = vec![plate, second, pattern, lost];
        let kept = |doc: &Document, f: &[Feature]| -> Vec<u64> {
            active_features(doc, f).iter().map(|f| f.order).collect()
        };
        assert_eq!(kept(&doc, &features), [1, 4]);
        let (_, status) = body_with_status(&doc, &features, DAffine3::IDENTITY);
        assert_eq!(status[2], None, "left out, not failed");
        assert!(status[3].is_some(), "the one that failed");
        // Past the marker is as good as suppressed.
        features[1].suppressed = false;
        assert_eq!(kept(&doc, &features), [1, 2, 3, 4]);
        doc.design.rollback = Some(2);
        assert_eq!(kept(&doc, &features), [1, 2]);
    }

    /// A fillet on one edge rounds that edge only — less taken away than
    /// every edge; and when an edit takes the edge away from where it was
    /// picked, it rounds nothing rather than another edge.
    #[test]
    fn a_fillet_on_one_edge_rounds_that_edge_and_follows_an_edit() {
        let mut doc = Document::new();
        let s = sketch(&mut doc, &[rect(0.04, 0.02)]);
        let plate = |height: f64| Feature {
            shape: Shape::Extrude {
                distance: height,
                symmetric: false,
                more: Default::default(),
            },
            sketch: s,
            seeds: vec![[0.002, 0.002]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        let round = |edges: Vec<[f64; 3]>| Feature {
            shape: Shape::Round {
                radius2: 0.0,
                radius: 0.003,
                chamfer: false,
                distance2: 0.0,
                edges,
                edge_refs: Vec::new(),
            },
            sketch: kreate_reflect::Uid::NONE,
            seeds: Vec::new(),
            operation: Operation::Join,
            order: 2,
            suppressed: false,
            name: String::new(),
        };
        let volume = |features: &[Feature]| {
            mass_properties(&body(&doc, features, DAffine3::IDENTITY), |p| p).volume
        };
        let whole = volume(&[plate(0.01)]);
        // The long top edge along X, at y = 0, z = 0.01.
        let one = volume(&[plate(0.01), round(vec![[0.02, 0.0, 0.01]])]);
        let all = volume(&[plate(0.01), round(Vec::new())]);
        // A quarter round of 3 mm along 40 mm takes (1 - π/4) r² l.
        let want = whole - (1.0 - std::f64::consts::FRAC_PI_4) * 0.003f64.powi(2) * 0.04;
        assert!((one - want).abs() < want * 2e-3, "{one} against {want}");
        assert!(all < one, "every edge takes more: {all} {one}");
        // Twice as thick: the top edge has gone 10 mm up from the point it
        // was kept by, out of reach, and the fillet finds nothing to round
        // — it does not round some other edge instead.
        let thick = volume(&[plate(0.02), round(vec![[0.02, 0.0, 0.01]])]);
        let thick_whole = volume(&[plate(0.02)]);
        assert!((thick - thick_whole).abs() < thick_whole * 1e-9);
    }

    /// A feature that makes nothing says why; one rolled past the marker
    /// is left out; one made while rolled back goes in at the marker, the
    /// later ones moved on to make room.
    #[test]
    fn a_failed_feature_says_why_and_the_marker_leaves_out_what_follows() {
        let mut doc = Document::new();
        let s = sketch(
            &mut doc,
            &[rect(0.04, 0.02), circle(Vec2::new(0.02, 0.01), 0.005)],
        );
        let plate = Feature {
            shape: Shape::Extrude {
                distance: 0.01,
                symmetric: false,
                more: Default::default(),
            },
            sketch: s,
            seeds: vec![[0.002, 0.002], [0.02, 0.01]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        // A hole whose seed is in no region; a pattern after a sketch gone.
        let lost = Feature {
            seeds: vec![[5.0, 5.0]],
            operation: Operation::Cut,
            order: 2,
            ..plate.clone()
        };
        let gone = Feature {
            sketch: kreate_reflect::Uid::from_raw(999_999),
            order: 3,
            ..plate.clone()
        };
        let pattern = Feature {
            shape: Shape::Pattern {
                of: Vec::new(),
                count: 2,
                step: [0.1, 0.0, 0.0],
                count2: 1,
                step2: [0.0; 3],
            },
            order: 4,
            ..plate.clone()
        };
        let all = [plate.clone(), lost, gone, pattern];
        let (_, status) = body_with_status(&doc, &all, DAffine3::IDENTITY);
        assert_eq!(
            status,
            vec![
                None,
                Some("feature-failed-region"),
                Some("feature-failed-sketch"),
                Some("feature-failed-source"),
            ]
        );
        // Rolled back to the plate: the rest are left out, and fail nothing.
        doc.design.rollback = Some(1);
        let (made, status) = body_with_status(&doc, &all, DAffine3::IDENTITY);
        assert!(status.iter().all(Option::is_none), "{status:?}");
        let v = mass_properties(&made, |p| p).volume;
        assert!((v - 0.04 * 0.02 * 0.01).abs() < 1e-9, "{v}");
        // A feature made now goes in after the plate; those after move on.
        let mut body_object = crate::document::Object::new(
            "Body",
            crate::document::ObjectData::Mesh(doc.add_mesh(MeshData::empty())),
        );
        body_object.features = all.to_vec();
        let id = doc.add_object(body_object);
        assert_eq!(take_order(&mut doc), 2);
        assert_eq!(doc.design.rollback, Some(2));
        let orders: Vec<u64> = doc
            .object(id)
            .unwrap()
            .features
            .iter()
            .map(|f| f.order)
            .collect();
        assert_eq!(orders, vec![1, 3, 4, 5]);
    }

    /// A grid of three by two copies; a ring of four over a quarter turn,
    /// end to end; and a ring about a construction axis off the origin.
    #[test]
    fn patterns_go_in_grids_and_partial_rings() {
        let mut doc = Document::new();
        let grid = Shape::Pattern {
            of: Vec::new(),
            count: 3,
            step: [0.1, 0.0, 0.0],
            count2: 2,
            step2: [0.0, 0.1, 0.0],
        };
        let moves = pattern_moves(&doc, &grid, DAffine3::IDENTITY);
        assert_eq!(moves.len(), 5);
        assert!(moves
            .iter()
            .any(|m| (m.translation - kreate_math::DVec3::new(0.2, 0.1, 0.0)).length() < 1e-12));
        let ring = Shape::Circular {
            of: Vec::new(),
            count: 4,
            axis: 2,
            angle: std::f64::consts::FRAC_PI_2,
            around: None,
        };
        let moves = pattern_moves(&doc, &ring, DAffine3::IDENTITY);
        // The last of four is a quarter turn round: (1, 0) to (0, 1).
        let last = moves
            .last()
            .unwrap()
            .transform_point3(kreate_math::DVec3::X);
        assert!((last - kreate_math::DVec3::Y).length() < 1e-9, "{last:?}");
        // About an axis standing at (1, 0): a half turn takes the origin to (2, 0).
        let mut axis = crate::document::Object::new("Axis", crate::document::ObjectData::Empty);
        axis.transform.translation = kreate_math::DVec3::X;
        let id = doc.add_object(axis);
        let uid = doc.object_uid(id).unwrap();
        let ring = Shape::Circular {
            of: Vec::new(),
            count: 2,
            axis: 2,
            angle: std::f64::consts::TAU,
            around: Some(uid),
        };
        let moves = pattern_moves(&doc, &ring, DAffine3::IDENTITY);
        let p = moves[0].transform_point3(kreate_math::DVec3::ZERO);
        assert!(
            (p - kreate_math::DVec3::new(2.0, 0.0, 0.0)).length() < 1e-9,
            "{p:?}"
        );
    }

    #[test]
    fn a_body_lands_where_its_sketch_is() {
        let mut doc = Document::new();
        let s = sketch(&mut doc, &[rect(1.0, 1.0)]);
        let id = doc.object_by_uid(s).expect("sketch");
        doc.object_mut(id).expect("sketch").transform.translation =
            kreate_math::DVec3::new(5.0, 0.0, 2.0);
        let f = Feature {
            shape: Shape::Extrude {
                distance: 1.0,
                symmetric: false,
                more: Default::default(),
            },
            sketch: s,
            seeds: vec![[0.5, 0.5]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        let solid = body(&doc, &[f], DAffine3::IDENTITY);
        let lo = solid
            .positions()
            .iter()
            .fold(Vec3::splat(f32::MAX), |m, p| m.min(*p));
        assert!((lo - Vec3::new(5.0, 0.0, 2.0)).length() < 1e-5, "{lo:?}");
    }

    #[test]
    fn a_seed_outside_every_region_makes_nothing() {
        let mut doc = Document::new();
        let s = sketch(&mut doc, &[rect(1.0, 1.0)]);
        let f = Feature {
            shape: Shape::Extrude {
                distance: 1.0,
                symmetric: true,
                more: Default::default(),
            },
            sketch: s,
            seeds: vec![[5.0, 5.0]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        };
        assert_eq!(body(&doc, &[f], DAffine3::IDENTITY).num_faces(), 0);
    }
}
