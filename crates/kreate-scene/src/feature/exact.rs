//! A body built exactly, by the B-rep kernel (`kreate_occt`), where it can
//! be: see design/brep-kernel.md, P1.
//!
//! The same features in the same order make the same body; only the
//! arithmetic differs. A drawing's regions go to the kernel as the curves
//! they are — an arc as an arc, a circle as a circle — so a hole is a
//! cylinder and not a prism of many sides. Anything this does not yet build
//! (a fillet, a shell, a sweep…), or anything the kernel gives up on, makes
//! the whole body come from the mesh path instead, as it always has: the
//! answer is `None` and the caller carries on.

use kreate_geom2d::{Curve2D, DVec2};
use kreate_math::{DAffine3, DVec3, Vec2, Vec3};
use kreate_mesh::along::{self, Along};
use kreate_mesh::MeshData;
use kreate_occt::{Boolean, Loop, Piece, Shape as Solid};

use super::{Feature, Flat, Operation, Reach, Shape};
use crate::document::ObjectId;
use crate::Document;

/// Whether bodies are built by the kernel: it is linked in, and
/// `KREATE_BREP=0` has not turned it off.
pub fn enabled() -> bool {
    kreate_occt::available() && std::env::var("KREATE_BREP").map_or(true, |v| v != "0")
}

/// How far the screen's triangles stray from the true surface: a hundredth
/// of a millimetre, as the mesh path's curves.
const DEFLECTION: f64 = 1e-5;
/// …nor turn more than this from one to the next, so a large curve is
/// smooth however far it is from its chord.
const ANGLE: f64 = 0.2;

/// How far the triangles of a body with these features may stray from it.
/// A part that came from another program is cut as finely as it was when it
/// was read, by its own size: at [`DEFLECTION`] a robot of four metres would
/// be millions of triangles.
fn deflection(features: &[Feature], solid: &Solid) -> f64 {
    let read = features
        .iter()
        .any(|f| matches!(f.shape, Shape::ImportedBrep { .. }));
    let size = match read.then(|| solid.bbox()).flatten() {
        Some((lo, hi)) => DVec3::from(lo).distance(DVec3::from(hi)),
        None => 0.0,
    };
    DEFLECTION.max(size * 4e-4)
}

/// An affine map's rows, three of four.
fn rows(m: DAffine3) -> [[f64; 4]; 3] {
    let (c, t) = (m.matrix3, m.translation);
    [
        [c.x_axis.x, c.y_axis.x, c.z_axis.x, t.x],
        [c.x_axis.y, c.y_axis.y, c.z_axis.y, t.y],
        [c.x_axis.z, c.y_axis.z, c.z_axis.z, t.z],
    ]
}

/// A curve as the kernel's pieces: a polyline's segments one by one, each
/// straight or, with a bulge, an arc.
fn pieces(c: &Curve2D, out: &mut Loop) -> Option<()> {
    let p = |v: DVec2| [v.x, v.y];
    match c {
        Curve2D::Line { a, b } => out.push(Piece::Line { a: p(*a), b: p(*b) }),
        Curve2D::Circle { c, r } => out.push(Piece::Circle {
            centre: p(*c),
            radius: *r,
        }),
        Curve2D::Arc { c, r, start, sweep } => out.push(Piece::Arc {
            centre: p(*c),
            radius: *r,
            start: *start,
            sweep: *sweep,
        }),
        Curve2D::Ellipse {
            c,
            major,
            ratio,
            start,
            sweep,
        } => out.push(Piece::Ellipse {
            centre: p(*c),
            major: p(*major),
            ratio: *ratio,
            start: *start,
            sweep: *sweep,
        }),
        Curve2D::Spline(s) => out.push(Piece::Spline {
            degree: s.degree,
            ctrl: s.ctrl.iter().map(|q| p(*q)).collect(),
            knots: s.knots.clone(),
            weights: s.weights.clone(),
        }),
        Curve2D::Polyline { verts, closed } => {
            let n = verts.len();
            let segments = if *closed { n } else { n.saturating_sub(1) };
            for i in 0..segments {
                let (a, bulge) = verts[i];
                let b = verts[(i + 1) % n].0;
                if bulge.abs() < 1e-12 {
                    out.push(Piece::Line { a: p(a), b: p(b) });
                    continue;
                }
                // DXF's bulge: the tangent of a quarter of the arc's sweep,
                // positive anticlockwise.
                let sweep = 4.0 * bulge.atan();
                let chord = b - a;
                let half = chord.length() * 0.5;
                if half < 1e-15 {
                    return None;
                }
                let radius = half / (sweep * 0.5).sin().abs();
                let to_centre = half / (sweep * 0.5).tan();
                let centre = (a + b) * 0.5 + chord.perp().normalize() * to_centre;
                let start = (a - centre).y.atan2((a - centre).x);
                out.push(Piece::Arc {
                    centre: p(centre),
                    radius,
                    start,
                    sweep,
                });
            }
        }
    }
    Some(())
}

/// The faces a feature's seeds pick in its sketch, each in the sketch's
/// plane: a drawing's from its curves, an older sketch's from its lines.
/// `None` when a seed falls in no region, or a region does not make a face.
fn faces(doc: &Document, f: &Feature) -> Option<Vec<Solid>> {
    let sketch = doc.object_by_uid(f.sketch)?;
    let object = doc.object(sketch)?;
    let mut out = Vec::new();
    if let Some(drawing) = object.drawing.as_deref() {
        let regions = drawing.regions(super::DRAWING_CHORD);
        let mut taken: Vec<usize> = Vec::new();
        for seed in &f.seeds {
            let at = DVec2::new(seed[0], seed[1]);
            // The smallest region holding the seed: a hole's filling is in
            // its own region, not its outside's.
            let i = (0..regions.len())
                .filter(|i| regions[*i].contains(at))
                .min_by(|a, b| regions[*a].area.total_cmp(&regions[*b].area))?;
            if !taken.contains(&i) {
                taken.push(i);
            }
        }
        for i in taken {
            let r = &regions[i];
            let to_loop = |l: &kreate_geom2d::Loop| -> Option<Loop> {
                let mut out = Vec::new();
                for piece in l {
                    pieces(&piece.curve, &mut out)?;
                }
                Some(out)
            };
            let outer = to_loop(&r.outer)?;
            let holes: Vec<Loop> = r.holes.iter().map(to_loop).collect::<Option<_>>()?;
            out.push(Solid::face(&outer, &holes)?);
        }
    } else {
        let all = super::shape_regions(doc, sketch, &f.shape);
        for i in super::picked(&all, &f.seeds) {
            let ring = |r: &[kreate_math::Vec2]| -> Loop {
                (0..r.len())
                    .map(|k| {
                        let (a, b) = (r[k], r[(k + 1) % r.len()]);
                        Piece::Line {
                            a: [f64::from(a.x), f64::from(a.y)],
                            b: [f64::from(b.x), f64::from(b.y)],
                        }
                    })
                    .collect()
            };
            let holes: Vec<Loop> = all[i].holes.iter().map(|h| ring(h)).collect();
            out.push(Solid::face(&ring(&all[i].outline), &holes)?);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Computes how far `body` extends along the sketch's Z axis (in sketch space)
/// so `Through-All` extrudes and holes pass cleanly through the entire body.
fn sketch_reach(body: Option<&Solid>, to_body: DAffine3, sketch_world: DAffine3) -> Option<f64> {
    let (lo, hi) = body?.bbox()?;
    let to_sketch = (to_body * sketch_world).inverse();
    let mut reach = 0.0f64;
    for &x in &[lo[0], hi[0]] {
        for &y in &[lo[1], hi[1]] {
            for &z in &[lo[2], hi[2]] {
                let p = to_sketch.transform_point3(DVec3::new(x, y, z));
                reach = reach.max(p.z.abs());
            }
        }
    }
    (reach > 1e-9).then_some(reach)
}

/// Builds a single exact revolved B-rep hole cutter at the sketch origin,
/// drilled downward along `-Z`, matching `kreate_mesh::mech::hole_cutter`
/// dimensions (plain, counterbore, 90° countersink, tapped, and 118° drill tip).
fn exact_hole_cutter(
    kind: u32,
    size_idx: u32,
    diameter: f64,
    depth: f64,
    through: bool,
) -> Option<Solid> {
    use kreate_mesh::mech::{HoleKind, METRIC};
    let hole_kind = match kind {
        1 => HoleKind::Counterbore,
        2 => HoleKind::Countersink,
        3 => HoleKind::Tapped,
        _ => HoleKind::Simple,
    };
    let size = METRIC.get(size_idx as usize)?;
    let mm = 0.001;
    let r = 0.5
        * mm
        * match hole_kind {
            HoleKind::Tapped => size.tap_drill(),
            _ => {
                if diameter > 0.0 {
                    diameter / mm
                } else {
                    size.clearance
                }
            }
        };
    if r <= 1e-6 {
        return None;
    }
    let above = (r * 0.5).max(0.0005);
    // The head's radius and depth, when it is wider than the hole. A hole
    // shallower than its head is as deep as the head, as the mesh kernel's.
    let head = match hole_kind {
        HoleKind::Counterbore => Some((size.cbore_d * 0.5 * mm, size.cbore_depth * mm)),
        HoleKind::Countersink => Some((size.csink_d * 0.5 * mm, size.csink_d * 0.5 * mm - r)),
        _ => None,
    }
    .filter(|(cr, cd)| *cr > r + 1e-6 && *cd > 1e-6);
    let depth = depth.max(head.map_or(1e-5, |(_, cd)| cd));

    // 2D axial half-section in XY plane (X = radius >= 0, Y = axial Z), revolved
    // 2*pi around the Y axis, then rotated +90 deg around X so Y -> +Z.
    let mut pts: Vec<[f64; 2]> = Vec::new();
    if through {
        pts.push([0.0, -depth]);
    } else {
        let tip = r * (31f64.to_radians()).tan();
        pts.push([0.0, -depth - tip]);
    }
    pts.push([r, -depth]);
    if let Some((cr, cd)) = head {
        if depth > cd + 1e-6 {
            pts.push([r, -cd]);
        }
        if matches!(hole_kind, HoleKind::Counterbore) {
            pts.push([cr, -cd]);
            pts.push([cr, above]);
        } else {
            pts.push([cr, 0.0]);
            pts.push([cr + above, above]);
        }
    } else {
        pts.push([r, above]);
    }
    let top = pts.last().map(|p| p[1]).unwrap_or(above);
    pts.push([0.0, top]);

    let mut loop_pieces: Loop = Vec::with_capacity(pts.len());
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        if (a[0] - b[0]).hypot(a[1] - b[1]) > 1e-9 {
            loop_pieces.push(Piece::Line { a, b });
        }
    }
    let face = Solid::face(&loop_pieces, &[])?;
    let revolved = face.revolve([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], std::f64::consts::TAU)?;
    // Map (x, y, z) -> (x, -z, y) so axial +Y becomes sketch +Z.
    revolved.transformed(rows(DAffine3::from_rotation_x(std::f64::consts::FRAC_PI_2)))
}

/// A flat face from the way it is drawn to where `m` puts it.
fn face_at(outer: &Loop, m: DAffine3) -> Option<Solid> {
    Solid::face(outer, &[])?.transformed(rows(m))
}

/// `solid` without what is past a plane, on the side it faces.
fn cut_along(solid: &Solid, [at, way]: Flat) -> Option<Solid> {
    let (lo, hi) = solid.bbox()?;
    let corners = (0..8).map(|i| {
        let pick = |k: usize| if i >> k & 1 == 0 { lo[k] } else { hi[k] };
        DVec3::new(pick(0), pick(1), pick(2))
    });
    let far = corners.map(|c| c.distance(at)).fold(0.0f64, f64::max) * 1.1 + 1e-3;
    let way = way.try_normalize()?;
    let along = way.any_orthonormal_vector();
    let place = DAffine3::from_cols(along, way.cross(along), way, at);
    let square: [[f64; 2]; 4] = [[-far, -far], [far, -far], [far, far], [-far, far]];
    let sides = (0..4).map(|i| Piece::Line {
        a: square[i],
        b: square[(i + 1) % 4],
    });
    let past = face_at(&sides.collect(), place)?.extrude((way * far).to_array())?;
    solid.boolean(&past, Boolean::Cut)
}

/// A face pushed until it meets a plane, both in the space it was drawn in.
fn extruded_to(face: &Solid, more: &super::ExtrudeMore, plane: Flat) -> Option<Solid> {
    let outline = face.mesh(1e-4, 0.3)?.positions;
    let outline = outline.iter().map(|p| DVec2::new(p[0], p[1]));
    let reach = super::reach_to(plane, outline)?;
    let (z0, z1, _) = more.span_to(reach);
    let pushed = leaning(face, z0, z1, more)?;
    match reach {
        Reach::Level(_) => Some(pushed),
        Reach::Slanted(_) => {
            let [at, way] = plane;
            let on = (way.z > 0.0) == (z1 > z0);
            cut_along(&pushed, [at, if on { way } else { -way }])
        }
    }
}

/// A face pushed from `z0` to `z1` along the normal of its sketch, leaning as
/// `more` has it.
fn leaning(face: &Solid, z0: f64, z1: f64, more: &super::ExtrudeMore) -> Option<Solid> {
    let (lo, hi) = (z0.min(z1), z0.max(z1));
    let prism = if lo != 0.0 {
        let up = DAffine3::from_translation(DVec3::new(0.0, 0.0, lo));
        face.transformed(rows(up))?.extrude([0.0, 0.0, hi - lo])?
    } else {
        face.extrude([0.0, 0.0, hi - lo])?
    };
    if more.taper.abs() <= 1e-9 {
        Some(prism)
    } else if more.old_lean {
        prism.draft(more.taper, [0.0, 0.0, 1.0], [0.0, 0.0, lo])
    } else {
        // As drawn where it starts, and wider as it goes for a positive
        // taper: a draft, which leans the sides in the way it is pulled, the
        // other way about.
        let way = if z1 < z0 { -1.0 } else { 1.0 };
        prism.draft(-more.taper, [0.0, 0.0, way], [0.0, 0.0, z0])
    }
}

/// A sheet metal feature's plate with its flanges, in its sketch's space: what
/// `kreate_mesh::mech::plate` makes, its bends round and its holes as drawn.
fn sheet(doc: &Document, f: &Feature) -> Option<Solid> {
    let plate = super::sheet_plate(doc, f)?;
    let t = f64::from(plate.thickness);
    if t <= 0.0 {
        return None;
    }
    // The region as it was drawn, by a point of the one the plate is cut to.
    let (outline, holes) = super::sheet_region(doc, f)?;
    let region = [kreate_mesh::regions::Region { outline, holes }];
    let picked = Feature {
        seeds: vec![super::inside_point(&region, 0)?],
        ..f.clone()
    };
    let blank = faces(doc, &picked)?.pop()?;
    let mut made = blank.extrude([0.0, 0.0, t])?;
    // The corners as they were drawn, to all their digits: the plate's own are
    // half as fine, and a flange so little off its edge is not on it.
    let corners: Vec<DVec2> = doc
        .object_by_uid(f.sketch)
        .and_then(|s| doc.object(s))
        .and_then(|o| o.drawing.as_deref())
        .map(|d| d.profile_curves())
        .into_iter()
        .flatten()
        .flat_map(|(_, c)| [c.start(), c.end()])
        .collect();
    let drawn = |p: Vec2| {
        let p = DVec2::new(f64::from(p.x), f64::from(p.y));
        let near = corners
            .iter()
            .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)));
        near.copied().filter(|q| q.distance(p) < 1e-6).unwrap_or(p)
    };
    let r = f64::from(plate.bend_radius());
    let n = plate.outline.len();
    for flange in plate.flanged(&plate.outline).into_iter().flatten() {
        let a = drawn(plate.outline[flange.edge]);
        let b = drawn(plate.outline[(flange.edge + 1) % n]);
        let along = (b - a).try_normalize()?;
        let out = DVec3::new(along.y, -along.x, 0.0);
        let bend = f64::from(kreate_mesh::mech::bend_angle(flange.angle));
        let (angle, height) = (bend.abs(), f64::from(flange.height));
        // Its cut: along the way out and up.
        let mut section: Loop = Vec::new();
        if plate.flat || angle < 1e-6 {
            let long = match plate.flat {
                true => f64::from(plate.bend_allowance(flange.angle)) + height,
                false => height,
            };
            if long < 1e-9 {
                continue;
            }
            let square = [[0.0, 0.0], [long, 0.0], [long, t], [0.0, t]];
            section.extend((0..4).map(|i| Piece::Line {
                a: square[i],
                b: square[(i + 1) % 4],
            }));
        } else {
            // Bent up about a point over the edge; or down, and it is under
            // it: the same the other side up.
            let over = |p: [f64; 2]| if bend < 0.0 { [p[0], t - p[1]] } else { p };
            let turn = if bend < 0.0 { -1.0 } else { 1.0 };
            let centre = [0.0, t + r];
            let at = |radius: f64, phi: f64| [radius * phi.sin(), centre[1] - radius * phi.cos()];
            let on = [angle.cos() * height, angle.sin() * height];
            let past = |p: [f64; 2]| [p[0] + on[0], p[1] + on[1]];
            let arc = |radius: f64, from: f64, sweep: f64| Piece::Arc {
                centre: over(centre),
                radius,
                start: turn * (from - std::f64::consts::FRAC_PI_2),
                sweep: turn * sweep,
            };
            let line = |a: [f64; 2], b: [f64; 2]| Piece::Line {
                a: over(a),
                b: over(b),
            };
            let (inner, outer) = (at(r, angle), at(r + t, angle));
            section.push(arc(r + t, 0.0, angle));
            if height > 1e-9 {
                section.push(line(outer, past(outer)));
                section.push(line(past(outer), past(inner)));
                section.push(line(past(inner), inner));
            } else {
                section.push(line(outer, inner));
            }
            section.push(arc(r, angle, -angle));
            section.push(line([0.0, t], [0.0, 0.0]));
        }
        let place = DAffine3::from_cols(
            out,
            DVec3::Z,
            DVec3::new(-along.x, -along.y, 0.0),
            DVec3::new(b.x, b.y, 0.0),
        );
        let way = (a - b).extend(0.0);
        let piece = face_at(&section, place)?.extrude([way.x, way.y, 0.0])?;
        made = made.boolean(&piece, Boolean::Join)?;
    }
    Some(made)
}

/// The solid an extrude or a revolve makes, in its sketch's space: one that
/// goes `to` a plane ends there.
fn solid(doc: &Document, f: &Feature, reach: Option<f64>, to: Option<Flat>) -> Option<Solid> {
    let sketch = doc.object_by_uid(f.sketch)?;
    let mut made: Option<Solid> = None;
    for face in faces(doc, f)? {
        let piece = match f.shape {
            Shape::Extrude {
                distance,
                symmetric,
                more,
            } if more.to.is_none() => {
                let effective_distance = if more.through {
                    let r = reach?;
                    more.through_distance(distance, symmetric, r)
                } else {
                    distance
                };
                let (z0, z1) = more.span(effective_distance, symmetric);
                leaning(&face, z0, z1, &more)?
            }
            Shape::Extrude { more, .. } => extruded_to(&face, &more, to?)?,
            Shape::Revolve { axis, angle } => {
                let (origin, dir) = super::revolve_axis(doc, sketch, axis)?;
                let full = angle.abs() >= std::f64::consts::TAU - 1e-4;
                let turn = if full { std::f64::consts::TAU } else { angle };
                face.revolve(
                    [f64::from(origin.x), f64::from(origin.y), 0.0],
                    [f64::from(dir.x), f64::from(dir.y), 0.0],
                    turn,
                )?
            }
            _ => return None,
        };
        made = Some(match made {
            None => piece,
            Some(m) => m.boolean(&piece, Boolean::Join)?,
        });
    }
    made
}

/// More legs than this take the kernel longer than a change should take to
/// show, a second or so. A profile's outside counts once and each of its
/// holes twice, being carried and taken out. A path of so many is a curve in
/// small steps, which the mesh path is as good for.
const MOST_LEGS: usize = 200;

/// A sweep's solid in the world: its profile where `shapes::set_out` has it,
/// carried along the path from there.
fn swept(doc: &Document, f: &Feature, path: Vec<DVec3>, closed: bool) -> Option<Solid> {
    let sketch = doc.object_by_uid(f.sketch)?;
    let regions = super::shapes::picked_regions(doc, sketch, &f.seeds);
    let super::shapes::SetOut {
        path,
        place,
        profiles,
    } = super::shapes::set_out(doc, sketch, &regions, path, closed)?;
    let reach = profiles
        .iter()
        .flat_map(|(outline, _)| outline)
        .fold(0.0f32, |far, p| far.max(p.length()));
    let along = Along::new(&path, closed, f64::from(reach), along::up)?;
    // One that comes back round turned against itself is turned a little all
    // the way there, which straight legs are not.
    if along.twist().abs() > 1e-6 {
        return None;
    }
    let spine: Vec<DVec3> = along.corners().into_iter().map(|i| path[i]).collect();
    let legs = if closed { spine.len() } else { spine.len() - 1 };
    let rings: usize = profiles.iter().map(|(_, holes)| 1 + 2 * holes.len()).sum();
    if legs * rings > MOST_LEGS {
        return None;
    }
    let mut made: Option<Solid> = None;
    for face in faces(doc, f)? {
        let face = face.transformed(rows(place))?;
        let piece = if legs == 1 {
            face.extrude((spine[1] - spine[0]).to_array())?
        } else {
            let spine: Vec<[f64; 3]> = spine.iter().map(|p| p.to_array()).collect();
            face.sweep(&spine, closed)?
        };
        made = Some(match made {
            None => piece,
            Some(m) => m.boolean(&piece, Boolean::Join)?,
        });
    }
    // As much as the mesh path makes, but for what its chords leave out of a
    // round section.
    let long: f64 = (0..legs)
        .map(|i| spine[i].distance(spine[(i + 1) % spine.len()]))
        .sum();
    let round = |ring: &[Vec2]| -> f64 {
        (0..ring.len())
            .map(|i| f64::from(ring[i].distance(ring[(i + 1) % ring.len()])))
            .sum()
    };
    let around: f64 = profiles
        .iter()
        .map(|(outline, holes)| round(outline) + holes.iter().map(|h| round(h)).sum::<f64>())
        .sum();
    let want = super::shapes::swept_volume(&path, closed, &profiles);
    let slack = want * 0.01 + around * long * super::DRAWING_CHORD;
    made.filter(|m| (m.volume() - want).abs() <= slack)
}

/// What a loft takes of a sketch, in the world: the outside of its largest
/// region, and each of that region's holes, as faces.
fn section(doc: &Document, sketch: ObjectId) -> Option<(Solid, Vec<Solid>)> {
    let object = doc.object(sketch)?;
    let (outer, holes): (Loop, Vec<Loop>) = if let Some(drawing) = object.drawing.as_deref() {
        let regions = drawing.regions(super::DRAWING_CHORD);
        let best = regions
            .iter()
            .max_by(|a, b| a.area.abs().total_cmp(&b.area.abs()))?;
        let to_loop = |l: &kreate_geom2d::Loop| -> Option<Loop> {
            let mut out = Vec::new();
            for piece in l {
                pieces(&piece.curve, &mut out)?;
            }
            Some(out)
        };
        let holes = best.holes.iter().map(to_loop).collect::<Option<_>>()?;
        (to_loop(&best.outer)?, holes)
    } else {
        let (outline, holes) = super::shapes::largest_region(doc, sketch)?;
        let ring = |r: &[Vec2]| -> Loop {
            (0..r.len())
                .map(|k| {
                    let (a, b) = (r[k], r[(k + 1) % r.len()]);
                    Piece::Line {
                        a: [f64::from(a.x), f64::from(a.y)],
                        b: [f64::from(b.x), f64::from(b.y)],
                    }
                })
                .collect()
        };
        (ring(&outline), holes.iter().map(|h| ring(h)).collect())
    };
    let world = rows(doc.world_transform(sketch));
    let place = |l: &Loop| Solid::face(l, &[])?.transformed(world);
    Some((
        place(&outer)?,
        holes.iter().map(place).collect::<Option<_>>()?,
    ))
}

/// A loft's solid in the world, through the sections `shapes::loft_world`
/// goes through, in the same order, and the same of their holes taken out.
fn lofted(doc: &Document, sketches: &[ObjectId]) -> Option<Solid> {
    let (ids, sections): (Vec<ObjectId>, Vec<super::shapes::Section>) = sketches
        .iter()
        .filter_map(|id| Some((*id, super::shapes::section_world(doc, *id)?)))
        .unzip();
    if ids.len() < 2 {
        return None;
    }
    let middles: Vec<DVec3> = sections
        .iter()
        .map(|(outline, _)| super::shapes::middle(outline))
        .collect();
    let mut through: Vec<(Solid, Vec<Solid>)> = Vec::new();
    let mut sits: Vec<(DVec3, Vec<DVec3>)> = Vec::new();
    for i in super::shapes::loft_order(&middles) {
        let (outside, holes) = section(doc, ids[i])?;
        let middle = |s: &Solid| s.surface().map(|(_, at)| DVec3::from(at));
        sits.push((
            middle(&outside)?,
            holes.iter().map(middle).collect::<Option<_>>()?,
        ));
        through.push((outside, holes));
    }
    let outsides: Vec<&Solid> = through.iter().map(|(outside, _)| outside).collect();
    let mut made = Solid::loft(&outsides, true, false)?;
    for run in super::shapes::loft_holes(&sits) {
        let hole: Vec<&Solid> = run.iter().zip(&through).map(|(k, s)| &s.1[*k]).collect();
        made = made.boolean(&Solid::loft(&hole, true, false)?, Boolean::Cut)?;
    }
    // Between two sections as much as the mesh path makes, near enough:
    // which point of one runs to which of the other is each path's own.
    // Through more it is smooth where that is straight from each to the next,
    // and may well differ, but not beyond recognition.
    let want = super::shapes::lofted_volume(&sections);
    let slack = want * if ids.len() == 2 { 0.05 } else { 0.5 };
    ((made.volume() - want).abs() <= slack).then_some(made)
}

/// Bounded thread-safe LRU cache of intermediate and final exact OCCT solids
/// keyed by feature-prefix hash (`super::key(doc, &features[..=i], body_world)`).
///
/// Editing the final feature of a 25-feature body skips rebuilding stages 0..24
/// and replays only stage 25; STEP / HLR export hits the final stage in O(1).
type Made = super::made::Made<std::sync::Arc<Solid>>;

struct StageEntry {
    solid: std::sync::Arc<Solid>,
    made: Made,
    tick: u64,
}

struct StageCache {
    entries: std::collections::HashMap<u64, StageEntry>,
    tick: u64,
}

impl StageCache {
    const MAX_ENTRIES: usize = 128;

    fn get(&mut self, key: u64) -> Option<(std::sync::Arc<Solid>, Made)> {
        self.tick += 1;
        let t = self.tick;
        let e = self.entries.get_mut(&key)?;
        e.tick = t;
        Some((std::sync::Arc::clone(&e.solid), e.made.clone()))
    }

    fn insert(&mut self, key: u64, solid: std::sync::Arc<Solid>, made: Made) {
        self.tick += 1;
        let t = self.tick;
        self.entries.insert(
            key,
            StageEntry {
                solid,
                made,
                tick: t,
            },
        );
        if self.entries.len() > Self::MAX_ENTRIES {
            if let Some((&oldest_k, _)) = self.entries.iter().min_by_key(|(_, v)| v.tick) {
                self.entries.remove(&oldest_k);
            }
        }
    }
}

static STAGE_CACHE: std::sync::OnceLock<std::sync::Mutex<StageCache>> = std::sync::OnceLock::new();
static STAGE_CACHE_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn stage_cache() -> &'static std::sync::Mutex<StageCache> {
    STAGE_CACHE.get_or_init(|| {
        std::sync::Mutex::new(StageCache {
            entries: std::collections::HashMap::new(),
            tick: 0,
        })
    })
}

/// Number of exact B-rep stage cache hits since process start (for diagnostics & tests).
pub fn stage_cache_hits() -> u64 {
    STAGE_CACHE_HITS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Evaluates a body as an exact B-rep solid using the prefix stage cache.
/// Returns `Arc<Solid>` directly so STEP/HLR/meshing can reuse the cached solid
/// without re-evaluating the feature history.
pub fn body_solid_cached(
    doc: &Document,
    features: &[Feature],
    body_world: DAffine3,
) -> Option<std::sync::Arc<Solid>> {
    solid_or_where(doc, features, body_world).ok()
}

/// [`body_solid_cached`], or the place among `features` of the one the kernel
/// could not build: `None` where it is not that, but that there is no body, or
/// no kernel.
fn solid_or_where(
    doc: &Document,
    features: &[Feature],
    body_world: DAffine3,
) -> Result<std::sync::Arc<Solid>, Option<usize>> {
    if !enabled() || features.is_empty() {
        return Err(None);
    }
    let prefix_keys: Vec<u64> = (0..features.len())
        .map(|i| super::key(doc, &features[..=i], body_world))
        .collect();

    let mut start_idx = 0usize;
    let mut out: Option<std::sync::Arc<Solid>> = None;
    let mut made = Made::default();

    if let Ok(mut cache) = stage_cache().lock() {
        for i in (0..features.len()).rev() {
            if let Some((hit_solid, hit_made)) = cache.get(prefix_keys[i]) {
                STAGE_CACHE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i + 1 == features.len() {
                    return Ok(hit_solid);
                }
                out = Some(hit_solid);
                made = hit_made;
                start_idx = i + 1;
                break;
            }
        }
    }

    // Where the body first came out as no proper solid, if it still is none.
    let mut broken: Option<usize> = None;
    for (idx, key) in prefix_keys.iter().enumerate().skip(start_idx) {
        out = step(doc, features, idx, body_world, out, &mut made).ok_or(Some(idx))?;
        if let Some(ref cur) = out {
            if cur.is_valid() {
                if let Ok(mut cache) = stage_cache().lock() {
                    cache.insert(*key, std::sync::Arc::clone(cur), made.clone());
                }
                broken = None;
            } else {
                broken = broken.or(Some(idx));
            }
        }
    }
    match (out, broken) {
        (_, Some(at)) => Err(Some(at)),
        (out, None) => out.ok_or(None),
    }
}

/// What feature `idx` makes of the body `out` that those before it made, the
/// solid it did it with put to theirs in `made`, for a pattern to repeat.
/// `None` where the kernel cannot.
fn step(
    doc: &Document,
    features: &[Feature],
    idx: usize,
    body_world: DAffine3,
    mut out: Option<std::sync::Arc<Solid>>,
    made: &mut Made,
) -> Option<Option<std::sync::Arc<Solid>>> {
    let to_body = body_world.inverse();
    let f = &features[idx];
    match &f.shape {
        Shape::Extrude { .. } | Shape::Revolve { .. } => {
            let sketch_world = doc
                .object_by_uid(f.sketch)
                .map(|id| doc.world_transform(id))
                .unwrap_or(DAffine3::IDENTITY);
            let reach = sketch_reach(out.as_deref(), to_body, sketch_world);
            let to = match f.shape {
                Shape::Extrude { more, .. } => more.to,
                _ => None,
            };
            let to = match to {
                None => None,
                Some(goal) => {
                    let plane = super::goal_plane(doc, &goal, to_body, || {
                        out.as_deref()
                            .map(Solid::face_signatures)
                            .unwrap_or_default()
                    })?;
                    Some(super::flat_at(plane, (to_body * sketch_world).inverse()))
                }
            };
            let piece = solid(doc, f, reach, to)?;
            let piece = std::sync::Arc::new(piece.transformed(rows(to_body * sketch_world))?);
            let combined = combine_arc(out, &piece, f.operation)?;
            out = combined;
            made.put(f, piece);
        }
        Shape::Hole {
            kind,
            size,
            diameter,
            depth,
            through,
        } => {
            let sketch_id = doc.object_by_uid(f.sketch)?;
            let sketch_world = doc.world_transform(sketch_id);
            let points = super::hole_points(doc, sketch_id);
            if points.is_empty() {
                return Some(out);
            }
            let eff_depth = if *through {
                let reach = sketch_reach(out.as_deref(), to_body, sketch_world)?;
                reach * 1.01 + 1e-3
            } else {
                *depth
            };
            let base_cutter = exact_hole_cutter(*kind, *size, *diameter, eff_depth, *through)?;
            let mut combined_cutter: Option<Solid> = None;
            for pt in &points {
                let shifted = base_cutter.transformed(rows(
                    to_body
                        * sketch_world
                        * DAffine3::from_translation(DVec3::new(pt.x, pt.y, 0.0)),
                ))?;
                combined_cutter = Some(match combined_cutter {
                    None => shifted,
                    Some(acc) => acc.boolean(&shifted, Boolean::Join)?,
                });
            }
            let piece = std::sync::Arc::new(combined_cutter?);
            out = combine_arc(out, &piece, f.operation)?;
            made.put(f, piece);
        }
        Shape::Round {
            radius,
            chamfer,
            distance2,
            edges,
            edge_refs,
            radius2,
        } => {
            let current = out.as_deref()?;
            let resolved_edges = if edge_refs.is_empty() {
                edges.clone()
            } else {
                let now = crate::topo::Edges::of_solid(current);
                let found: Vec<_> = edge_refs.iter().filter_map(|r| now.find(r)).collect();
                // Gone, all of them: none named is every edge.
                if found.is_empty() {
                    return None;
                }
                found
            };
            let rounded = if *chamfer {
                if *distance2 > 1e-9 && (*distance2 - *radius).abs() > 1e-9 {
                    current.chamfer_two(*radius, *distance2, &resolved_edges)?
                } else {
                    current.chamfer(*radius, &resolved_edges)?
                }
            } else if *radius2 > 1e-9 && (*radius2 - *radius).abs() > 1e-9 {
                current.fillet_between(*radius, *radius2, &resolved_edges)?
            } else {
                current.fillet(*radius, &resolved_edges)?
            };
            out = Some(std::sync::Arc::new(rounded));
        }
        Shape::Shell {
            thickness,
            open,
            open_faces,
        } => {
            let current = out.as_deref()?;
            let taken_off = if !open_faces.is_empty() {
                let sigs = current.face_signatures();
                crate::topo::resolve_face_indices(open_faces, &sigs)
            } else {
                Vec::new()
            };
            let dir = if taken_off.is_empty() {
                super::side_direction(*open).map(|d| [d.x, d.y, d.z])
            } else {
                None
            };
            let hollowed = current
                .shell(*thickness, &taken_off, dir)
                .filter(Solid::is_valid)
                .or_else(|| {
                    // An edge rounded by less than a wall is sharp again
                    // inside: the room of the body as it was before.
                    before_small_rounds(&features[..idx], *thickness).find_map(|n| {
                        let core = body_solid_cached(doc, &features[..n], body_world)?;
                        current.shell_of(&core, *thickness, &taken_off, dir)
                    })
                })?;
            out = Some(std::sync::Arc::new(hollowed));
        }
        Shape::Draft {
            angle,
            pull,
            neutral,
        } => {
            let current = out.as_deref()?;
            if angle.abs() > 1e-9 {
                let drafted = current.draft(*angle, *pull, *neutral)?;
                out = Some(std::sync::Arc::new(drafted));
            }
        }
        Shape::Rib {
            thickness,
            depth,
            flip,
        } => {
            let sketch_world = doc
                .object_by_uid(f.sketch)
                .map(|id| doc.world_transform(id))
                .unwrap_or(DAffine3::IDENTITY);
            let loops = super::rib_loops(doc, f, *thickness);
            if loops.is_empty() {
                return None;
            }
            let eff_depth = if *depth > 1e-6 {
                *depth
            } else {
                sketch_reach(out.as_deref(), to_body, sketch_world)
                    .unwrap_or((*thickness * 4.0).max(0.01))
            };
            let dz = if *flip { eff_depth } else { -eff_depth };
            let mut rib_solid: Option<Solid> = None;
            for poly in &loops {
                let outer: Loop = (0..poly.len())
                    .map(|i| Piece::Line {
                        a: poly[i],
                        b: poly[(i + 1) % poly.len()],
                    })
                    .collect();
                let face = Solid::face(&outer, &[])?;
                let extruded = face.extrude([0.0, 0.0, dz])?;
                rib_solid = Some(match rib_solid {
                    None => extruded,
                    Some(acc) => acc.boolean(&extruded, Boolean::Join)?,
                });
            }
            let piece = std::sync::Arc::new(rib_solid?.transformed(rows(to_body * sketch_world))?);
            out = combine_arc(out, &piece, f.operation)?;
            made.put(f, piece);
        }
        Shape::ImportedBrep { brep } => {
            let solid = std::sync::Arc::new(Solid::from_brep_bytes(brep)?);
            out = combine_arc(out, &solid, f.operation)?;
            made.put(f, solid);
        }
        Shape::Sweep {
            path,
            scale_end,
            caps,
        } => {
            // Variable-scale or uncapped surface sweeps stay on the mesh path.
            if (*scale_end - 1.0).abs() > 1e-6 || !*caps {
                return None;
            }
            let path_id = doc.object_by_uid(*path)?;
            let (path, closed) = super::shapes::object_path(doc, path_id)?;
            let piece = swept(doc, f, path, closed)?.transformed(rows(to_body))?;
            let piece = std::sync::Arc::new(piece);
            out = combine_arc(out, &piece, f.operation)?;
            made.put(f, piece);
        }
        Shape::Loft { sections } => {
            let sketches: Vec<ObjectId> = std::iter::once(&f.sketch)
                .chain(sections)
                .filter_map(|uid| doc.object_by_uid(*uid))
                .collect();
            let piece = lofted(doc, &sketches)?.transformed(rows(to_body))?;
            let piece = std::sync::Arc::new(piece);
            out = combine_arc(out, &piece, f.operation)?;
            made.put(f, piece);
        }
        Shape::Pattern { .. } | Shape::Circular { .. } | Shape::Mirror { .. } => {
            let of = made.repeated_by(f);
            // The features it names are gone: the mesh path says so.
            if of.is_empty() && f.repeats().is_some_and(|of| !of.is_empty()) {
                return None;
            }
            let mut copies = Vec::new();
            for m in super::pattern_moves(doc, &f.shape, to_body) {
                for (piece, op) in &of {
                    let copy = std::sync::Arc::new(piece.transformed(rows(m))?);
                    out = combine_arc(out, &copy, *op)?;
                    copies.push((copy, *op));
                }
            }
            made.copies(f, copies);
        }
        Shape::Split { by, other } => {
            let current = out.as_deref()?;
            let [at, way] = super::goal_plane(doc, by, to_body, || current.face_signatures())?;
            let left = cut_along(current, [at, if *other { -way } else { way }])?;
            // The plane passes it by, and there is nothing on this side.
            if left.volume().is_nan() || left.volume() <= 0.0 {
                return None;
            }
            out = Some(std::sync::Arc::new(left));
        }
        Shape::SheetMetal { .. } => {
            let sketch_world = doc.world_transform(doc.object_by_uid(f.sketch)?);
            let piece = sheet(doc, f)?.transformed(rows(to_body * sketch_world))?;
            let piece = std::sync::Arc::new(piece);
            out = combine_arc(out, &piece, f.operation)?;
            made.put(f, piece);
        }
    }
    Some(out)
}

/// How many of `features`, less and less, are left without the edges rounded
/// last, as long as none was rounded by more than a wall of `thickness`: a
/// room with sharp corners would leave less than that of it.
fn before_small_rounds(features: &[Feature], thickness: f64) -> impl Iterator<Item = usize> + '_ {
    let small = move |f: &Feature| matches!(f.shape, Shape::Round { radius, chamfer: false, .. } if radius <= thickness);
    (1..features.len())
        .rev()
        .take_while(move |n| small(&features[*n]))
}

fn combine_arc(
    out: Option<std::sync::Arc<Solid>>,
    piece: &Solid,
    op: Operation,
) -> Option<Option<std::sync::Arc<Solid>>> {
    Some(match (out, op) {
        (None, Operation::Join) => Some(std::sync::Arc::new(
            piece.transformed(rows(DAffine3::IDENTITY))?,
        )),
        (None, Operation::Cut | Operation::Intersect) => None,
        (Some(o), Operation::Join) => Some(std::sync::Arc::new(o.boolean(piece, Boolean::Join)?)),
        (Some(o), Operation::Cut) => Some(std::sync::Arc::new(o.boolean(piece, Boolean::Cut)?)),
        (Some(o), Operation::Intersect) => {
            Some(std::sync::Arc::new(o.boolean(piece, Boolean::Common)?))
        }
    })
}

/// A body as an exact solid, in its own space: its extrudes (including
/// through-all and up to a face), revolves, ISO metric holes, fillets,
/// chamfers, shells, drafts, sweeps, lofts, sheet metal, splits, patterns, and
/// mirrors. `None` for a body with a
/// feature this does not build yet, or one the kernel gives up on.
pub fn body_solid(doc: &Document, features: &[Feature], body_world: DAffine3) -> Option<Solid> {
    let cached = body_solid_cached(doc, features, body_world)?;
    cached.transformed(rows(DAffine3::IDENTITY))
}

/// An object's active feature body as an exact B-rep solid placed in world
/// space, ready for analytic STEP export (`kreate_occt::write_step`).
/// Returns `None` if the kernel is unavailable, the object has modifiers or
/// no features, or any active feature falls back to the mesh kernel.
pub fn world_solid(doc: &Document, id: crate::document::ObjectId) -> Option<Solid> {
    placed_solid(doc, id, doc.world_transform(id))
}

/// [`world_solid`], put where `place` puts the object's own space instead of
/// where the object is.
pub fn placed_solid(
    doc: &Document,
    id: crate::document::ObjectId,
    place: DAffine3,
) -> Option<Solid> {
    if !enabled() {
        return None;
    }
    let o = doc.object(id)?;
    if o.modifiers.iter().any(|m| m.enabled) {
        return None;
    }
    own_solid(doc, id)?.transformed(rows(place))
}

/// What a body's features make, in its own space, before its modifiers.
pub fn own_solid(doc: &Document, id: crate::document::ObjectId) -> Option<std::sync::Arc<Solid>> {
    if !enabled() {
        return None;
    }
    let active = super::active_features(doc, &doc.object(id)?.features);
    if active.is_empty() {
        return None;
    }
    body_solid_cached(doc, &active, doc.world_transform(id))
}

/// A body built exactly and meshed for the screen, its faces' shared
/// corners welded so the surface is closed where the solid is. Where it
/// cannot be (see [`body_solid`]), the place among `features` of the one the
/// kernel gave up on, if that is why.
pub fn body_mesh(
    doc: &Document,
    features: &[Feature],
    body_world: DAffine3,
) -> Result<MeshData, Option<usize>> {
    let solid = solid_or_where(doc, features, body_world)?;
    screen_mesh(features, &solid).ok_or(None)
}

fn screen_mesh(features: &[Feature], solid: &Solid) -> Option<MeshData> {
    let mesh = solid.mesh(deflection(features, solid), ANGLE)?;
    if mesh.triangles.is_empty() {
        return None;
    }
    // The kernel meshes each face on its own, sharing its edges' points with
    // the next: one vertex for each place.
    let mut index: std::collections::HashMap<[u64; 3], u32> = std::collections::HashMap::new();
    let mut positions: Vec<Vec3> = Vec::new();
    let remap: Vec<u32> = mesh
        .positions
        .iter()
        .map(|p| {
            let key = p.map(|c| (c as f32).to_bits() as u64);
            *index.entry(key).or_insert_with(|| {
                positions.push(Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32));
                positions.len() as u32 - 1
            })
        })
        .collect();
    let tris: Vec<[u32; 3]> = mesh
        .triangles
        .iter()
        .map(|t| t.map(|v| remap[v as usize]))
        .collect();
    // Each flat face of the solid one polygon, as the mesh path makes it —
    // a box is six faces to edit, not twelve triangles — when its triangles
    // run round one boundary; the rest stay triangles.
    let mut by_face: std::collections::BTreeMap<u32, Vec<[u32; 3]>> = Default::default();
    for (t, f) in tris.iter().zip(&mesh.faces) {
        if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            by_face.entry(*f).or_default().push(*t);
        }
    }
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for group in by_face.values() {
        match flat_polygon(&positions, group) {
            Some(ring) => faces.push(ring),
            None => faces.extend(group.iter().map(|t| t.to_vec())),
        }
    }
    Some(MeshData::from_faces(positions, &faces))
}

/// A face's triangles as one polygon: when they lie in one plane and their
/// outside edges make a single loop. Its points in order, wound as the
/// triangles are.
fn flat_polygon(positions: &[Vec3], tris: &[[u32; 3]]) -> Option<Vec<u32>> {
    if tris.len() < 2 {
        return None;
    }
    let normal = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| positions[i as usize].as_dvec3());
        (b - a).cross(c - a)
    };
    let n = tris.iter().map(normal).sum::<DVec3>().normalize_or_zero();
    if n == DVec3::ZERO
        || tris
            .iter()
            .any(|t| normal(t).normalize_or_zero().dot(n) < 1.0 - 1e-9)
    {
        return None;
    }
    // The edges only one triangle has, each from its start to its end.
    let mut count: std::collections::HashMap<(u32, u32), u32> = Default::default();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut next: std::collections::HashMap<u32, u32> = Default::default();
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if count[&(a.min(b), a.max(b))] == 1 && next.insert(a, b).is_some() {
                // A point the boundary passes twice: not one simple loop.
                return None;
            }
        }
    }
    let &start = next.keys().min()?;
    let mut ring = vec![start];
    let mut at = start;
    loop {
        at = *next.get(&at)?;
        if at == start {
            break;
        }
        if ring.len() > next.len() {
            return None;
        }
        ring.push(at);
    }
    // Every boundary edge in the one loop: no hole, no second piece.
    (ring.len() == next.len() && ring.len() >= 3).then_some(ring)
}

#[cfg(all(test, feature = "occt"))]
mod tests {
    use super::*;
    use crate::document::{Object, ObjectData};

    /// A 40 × 20 mm plate drawn with a 6 mm hole, extruded 10 mm, then a
    /// pattern of the extrude: the kernel's volume is the true one to the
    /// last digits — the hole a cylinder, not a prism of chords — and its
    /// screen mesh is closed, with each flat face one polygon.
    #[test]
    fn a_drawn_plate_with_a_hole_is_built_exactly() {
        let mut doc = Document::new();
        let mut d = crate::drawing::Drawing::new();
        let c = [[0.0, 0.0], [0.04, 0.0], [0.04, 0.02], [0.0, 0.02]];
        for i in 0..4 {
            d.add_curve(Curve2D::Line {
                a: DVec2::from(c[i]),
                b: DVec2::from(c[(i + 1) % 4]),
            });
        }
        d.add_curve(Curve2D::Circle {
            c: DVec2::new(0.01, 0.01),
            r: 0.003,
        });
        let mesh = doc.add_mesh(MeshData::empty());
        let mut sketch = Object::new("Sketch", ObjectData::Mesh(mesh));
        sketch.drawing = Some(Box::new(d));
        let id = doc.add_object(sketch);
        let uid = doc.object_uid(id).unwrap();
        let features = vec![
            Feature {
                shape: Shape::Extrude {
                    distance: 0.01,
                    symmetric: false,
                    more: Default::default(),
                },
                sketch: uid,
                seeds: vec![[0.03, 0.01]],
                operation: Operation::Join,
                order: 1,
                suppressed: false,
                name: String::new(),
            },
            Feature {
                shape: Shape::Pattern {
                    of: Vec::new(),
                    count: 2,
                    step: [0.0, 0.0, 0.01],
                    count2: 1,
                    step2: [0.0; 3],
                },
                sketch: uid,
                seeds: Vec::new(),
                operation: Operation::Join,
                order: 2,
                suppressed: false,
                name: String::new(),
            },
        ];
        let solid = body_solid(&doc, &features, DAffine3::IDENTITY).expect("built exactly");
        let want = (0.04 * 0.02 - std::f64::consts::PI * 0.003f64.powi(2)) * 0.02;
        assert!(
            (solid.volume() - want).abs() < want * 1e-9,
            "{} against {want}",
            solid.volume()
        );
        let m = body_mesh(&doc, &features, DAffine3::IDENTITY).expect("meshed");
        assert!(
            kreate_mesh::measure::is_closed(&m),
            "the screen's mesh is closed"
        );
        let v = kreate_mesh::measure::mass_properties(&m, |p| p).volume;
        assert!((v - want).abs() < want * 1e-3, "{v}");
        // The top and bottom, holed, stay triangles; the four sides are one
        // polygon each.
        let quads = m.faces().filter(|f| f.len() == 4).count();
        assert!(quads >= 4, "{quads} four-sided faces");
        // And `body` takes this path.
        let built = super::super::body(&doc, &features, DAffine3::IDENTITY);
        assert_eq!(built.num_faces(), m.num_faces());
    }

    /// Extrude + Fillet + Shell stays 100% exact B-rep without mesh fallback.
    #[test]
    fn extrude_fillet_and_shell_stay_exact_breps() {
        let mut doc = Document::new();
        let mut d = crate::drawing::Drawing::new();
        let c = [[0.0, 0.0], [0.06, 0.0], [0.06, 0.06], [0.0, 0.06]];
        for i in 0..4 {
            d.add_curve(Curve2D::Line {
                a: DVec2::from(c[i]),
                b: DVec2::from(c[(i + 1) % 4]),
            });
        }
        let mesh = doc.add_mesh(MeshData::empty());
        let mut sketch = Object::new("Sketch", ObjectData::Mesh(mesh));
        sketch.drawing = Some(Box::new(d));
        let id = doc.add_object(sketch);
        let uid = doc.object_uid(id).unwrap();
        let features = vec![
            Feature {
                shape: Shape::Extrude {
                    distance: 0.04,
                    symmetric: false,
                    more: Default::default(),
                },
                sketch: uid,
                seeds: vec![[0.03, 0.03]],
                operation: Operation::Join,
                order: 1,
                suppressed: false,
                name: String::new(),
            },
            Feature {
                shape: Shape::Round {
                    radius2: 0.0,
                    radius: 0.006,
                    chamfer: false,
                    distance2: 0.0,
                    edges: vec![[0.03, 0.0, 0.0]],
                    edge_refs: Vec::new(),
                },
                sketch: uid,
                seeds: Vec::new(),
                operation: Operation::Join,
                order: 2,
                suppressed: false,
                name: String::new(),
            },
            Feature {
                shape: Shape::Shell {
                    thickness: 0.003,
                    open: 5, // +Z top face open
                    open_faces: Vec::new(),
                },
                sketch: uid,
                seeds: Vec::new(),
                operation: Operation::Join,
                order: 3,
                suppressed: false,
                name: String::new(),
            },
        ];
        let solid = body_solid(&doc, &features, DAffine3::IDENTITY).expect("exact fillet+shell");
        assert!(solid.is_valid());
        assert!(solid.volume() > 0.0 && solid.volume() < 0.06 * 0.06 * 0.04);
    }

    /// Through-All Extrude Cut + ISO Metric Counterbore Hole both build as 100%
    /// exact OCCT B-rep solids without falling back to the mesh kernel.
    #[test]
    fn through_all_extrude_and_iso_hole_stay_exact_occt() {
        let mut doc = Document::new();
        // Base plate sketch: 80mm x 60mm.
        let mut base_d = crate::drawing::Drawing::new();
        let c = [[0.0, 0.0], [0.08, 0.0], [0.08, 0.06], [0.0, 0.06]];
        for i in 0..4 {
            base_d.add_curve(Curve2D::Line {
                a: DVec2::from(c[i]),
                b: DVec2::from(c[(i + 1) % 4]),
            });
        }
        let m1 = doc.add_mesh(MeshData::empty());
        let mut s1 = Object::new("PlateSketch", ObjectData::Mesh(m1));
        s1.drawing = Some(Box::new(base_d));
        let id1 = doc.add_object(s1);
        let uid1 = doc.object_uid(id1).unwrap();

        // Through-cut pocket sketch: 15mm x 15mm slot on the top face (z = 0.015).
        let mut cut_d = crate::drawing::Drawing::new();
        let sc = [[0.05, 0.02], [0.065, 0.02], [0.065, 0.035], [0.05, 0.035]];
        for i in 0..4 {
            cut_d.add_curve(Curve2D::Line {
                a: DVec2::from(sc[i]),
                b: DVec2::from(sc[(i + 1) % 4]),
            });
        }
        let m2 = doc.add_mesh(MeshData::empty());
        let mut s2 = Object::new("SlotSketch", ObjectData::Mesh(m2));
        s2.drawing = Some(Box::new(cut_d));
        s2.transform.translation = DVec3::new(0.0, 0.0, 0.015);
        let id2 = doc.add_object(s2);
        let uid2 = doc.object_uid(id2).unwrap();

        // Hole centers sketch on top face (z = 0.015) with 2 M6 counterbore points.
        let mut hole_d = crate::drawing::Drawing::new();
        hole_d.add_curve(Curve2D::Circle {
            c: DVec2::new(0.02, 0.02),
            r: 0.003,
        });
        hole_d.add_curve(Curve2D::Circle {
            c: DVec2::new(0.02, 0.04),
            r: 0.003,
        });
        let m3 = doc.add_mesh(MeshData::empty());
        let mut s3 = Object::new("HoleSketch", ObjectData::Mesh(m3));
        s3.drawing = Some(Box::new(hole_d));
        s3.transform.translation = DVec3::new(0.0, 0.0, 0.015);
        let id3 = doc.add_object(s3);
        let uid3 = doc.object_uid(id3).unwrap();

        let features = vec![
            Feature {
                shape: Shape::Extrude {
                    distance: 0.015,
                    symmetric: false,
                    more: Default::default(),
                },
                sketch: uid1,
                seeds: vec![[0.04, 0.03]],
                operation: Operation::Join,
                order: 1,
                suppressed: false,
                name: "BasePlate".into(),
            },
            Feature {
                shape: Shape::Extrude {
                    distance: -0.005,
                    symmetric: false,
                    more: crate::feature::ExtrudeMore {
                        through: true,
                        ..Default::default()
                    },
                },
                sketch: uid2,
                seeds: vec![[0.055, 0.025]], // srgb-exempt: 2D sketch seed coordinate
                operation: Operation::Cut,
                order: 2,
                suppressed: false,
                name: "ThroughSlot".into(),
            },
            Feature {
                shape: Shape::Hole {
                    kind: 1, // Counterbore
                    size: 4, // M6
                    diameter: 0.0,
                    depth: 0.015,
                    through: true,
                },
                sketch: uid3,
                seeds: Vec::new(),
                operation: Operation::Cut,
                order: 3,
                suppressed: false,
                name: "M6Cbore".into(),
            },
        ];

        let solid =
            body_solid(&doc, &features, DAffine3::IDENTITY).expect("exact plate + through + holes");
        assert!(solid.is_valid());
        let full_vol = 0.08 * 0.06 * 0.015;
        let slot_vol = 0.015 * 0.015 * 0.015;
        // Must have removed the through-slot AND both counterbored holes.
        assert!(
            solid.volume() < full_vol - slot_vol - 1e-7 && solid.volume() > full_vol * 0.5,
            "unexpected volume: {}",
            solid.volume()
        );
    }

    /// What the kernel does not build yet makes the body come from meshes.
    #[test]
    fn a_body_with_an_open_sweep_falls_back_to_meshes() {
        let doc = Document::new();
        let features = vec![Feature {
            shape: Shape::Sweep {
                path: kreate_reflect::Uid::from_raw(2),
                scale_end: 0.5,
                caps: false,
            },
            sketch: kreate_reflect::Uid::from_raw(1),
            seeds: Vec::new(),
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        }];
        assert!(body_solid(&doc, &features, DAffine3::IDENTITY).is_none());
    }

    #[test]
    fn stage_cache_and_parametric_draft_stay_exact_occt() {
        if !enabled() {
            return;
        }
        let mut doc = Document::new();
        let mut d = crate::drawing::Drawing::new();
        let corners = [[0.0, 0.0], [0.04, 0.0], [0.04, 0.04], [0.0, 0.04]];
        for i in 0..4 {
            d.add_curve(Curve2D::Line {
                a: DVec2::from(corners[i]),
                b: DVec2::from(corners[(i + 1) % 4]),
            });
        }
        let mesh = doc.add_mesh(MeshData::empty());
        let mut sk = Object::new("Sketch", ObjectData::Mesh(mesh));
        sk.drawing = Some(Box::new(d));
        let sketch = doc.add_object(sk);
        let uid = doc.object_uid(sketch).unwrap();
        let extrude = Feature {
            shape: Shape::Extrude {
                distance: 0.03,
                symmetric: false,
                more: Default::default(),
            },
            sketch: uid,
            seeds: vec![[0.02, 0.02]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: "Base".into(),
        };
        let draft1 = Feature {
            shape: Shape::Draft {
                angle: 3.0_f64.to_radians(),
                pull: [0.0, 0.0, 1.0],
                neutral: [0.0, 0.0, 0.0],
            },
            sketch: kreate_reflect::Uid::from_raw(0),
            seeds: Vec::new(),
            operation: Operation::Join,
            order: 2,
            suppressed: false,
            name: "Draft".into(),
        };
        let features1 = vec![extrude.clone(), draft1];
        let solid1 = body_solid(&doc, &features1, DAffine3::IDENTITY).expect("drafted solid");
        assert!(solid1.is_valid());
        // Undrafted box is 0.04*0.04*0.03 = 4.8e-5 m^3; drafted volume must differ.
        let box_vol = 0.04 * 0.04 * 0.03;
        assert!(
            (solid1.volume() - box_vol).abs() > 1e-7,
            "draft should change volume from {box_vol}, got {}",
            solid1.volume()
        );

        // Second evaluation of identical features hits the final stage cache.
        let hits_before = stage_cache_hits();
        let _mesh = body_mesh(&doc, &features1, DAffine3::IDENTITY).expect("cached mesh");
        assert!(
            stage_cache_hits() > hits_before,
            "body_mesh should hit cached final solid"
        );

        // Tweaking ONLY the draft angle hits stage 0 (extrude) in the cache.
        let hits_before_edit = stage_cache_hits();
        let mut features2 = features1;
        features2[1].shape = Shape::Draft {
            angle: 5.0_f64.to_radians(),
            pull: [0.0, 0.0, 1.0],
            neutral: [0.0, 0.0, 0.0],
        };
        let solid2 = body_solid(&doc, &features2, DAffine3::IDENTITY).expect("redrafted solid");
        assert!(solid2.is_valid());
        assert!(
            stage_cache_hits() > hits_before_edit,
            "editing final feature should hit stage 0 cache"
        );
    }

    #[test]
    fn imported_brep_asymmetric_chamfer_and_rib_are_exact() {
        // Create an analytical base block, serialize to BREP bytes (simulating XDE STEP import).
        let mut doc = Document::new();
        let rect_loop = vec![
            Piece::Line {
                a: [0.0, 0.0],
                b: [0.06, 0.0],
            },
            Piece::Line {
                a: [0.06, 0.0],
                b: [0.06, 0.04],
            },
            Piece::Line {
                a: [0.06, 0.04],
                b: [0.0, 0.04],
            },
            Piece::Line {
                a: [0.0, 0.04],
                b: [0.0, 0.0],
            },
        ];
        let base_solid = Solid::face(&rect_loop, &[])
            .unwrap()
            .extrude([0.0, 0.0, 0.02])
            .unwrap();
        let base_vol = base_solid.volume();
        let brep_bytes = base_solid.to_brep_bytes().expect("brep bytes");

        // Sketch an open rib line on top of the block (z = 0.02) from (0.01, 0.02) to (0.05, 0.02).
        let mut rib_drawing = crate::drawing::Drawing::new();
        rib_drawing.add_curve(Curve2D::Line {
            a: DVec2::new(0.01, 0.02),
            b: DVec2::new(0.05, 0.02),
        });
        let sk_mesh = doc.add_mesh(MeshData::empty());
        let mut sk_obj = Object::new("RibSketch", ObjectData::Mesh(sk_mesh));
        sk_obj.drawing = Some(Box::new(rib_drawing));
        sk_obj.transform.translation = DVec3::new(0.0, 0.0, 0.02);
        let sk_id = doc.add_object(sk_obj);
        let sk_uid = doc.object_uid(sk_id).unwrap();

        let features = vec![
            Feature {
                shape: Shape::ImportedBrep { brep: brep_bytes },
                sketch: kreate_reflect::Uid::NONE,
                seeds: Vec::new(),
                operation: Operation::Join,
                order: 1,
                suppressed: false,
                name: "ImportedBase".into(),
            },
            Feature {
                shape: Shape::Round {
                    radius2: 0.0,
                    radius: 0.004,
                    chamfer: true,
                    distance2: 0.008,
                    edges: vec![[0.03, 0.0, 0.02]],
                    edge_refs: Vec::new(),
                },
                sketch: kreate_reflect::Uid::NONE,
                seeds: Vec::new(),
                operation: Operation::Join,
                order: 2,
                suppressed: false,
                name: "AsymChamfer".into(),
            },
            Feature {
                shape: Shape::Rib {
                    thickness: 0.004,
                    depth: 0.01,
                    flip: true,
                },
                sketch: sk_uid,
                seeds: Vec::new(),
                operation: Operation::Join,
                order: 3,
                suppressed: false,
                name: "TopRib".into(),
            },
        ];

        let solid = body_solid(&doc, &features, DAffine3::IDENTITY).expect("exact combined solid");
        assert!(solid.is_valid());
        // Expected volume = base - asymmetric chamfer (0.5 * 0.004 * 0.008 * 0.06) + rib (0.04 * 0.004 * 0.01)
        let expected = base_vol - 0.5 * 0.004 * 0.008 * 0.06 + 0.04 * 0.004 * 0.01;
        assert!(
            (solid.volume() - expected).abs() < 1e-8,
            "volume {} vs expected {}",
            solid.volume(),
            expected
        );
    }

    /// A large part from another program is not cut to a hundredth of a
    /// millimetre, and is cut the same each time.
    #[test]
    fn a_part_from_elsewhere_is_cut_by_its_size() {
        if !enabled() {
            return;
        }
        let doc = Document::new();
        let drum = Solid::face(
            &vec![Piece::Circle {
                centre: [0.0, 0.0],
                radius: 0.5,
            }],
            &[],
        )
        .and_then(|f| f.extrude([0.0, 0.0, 1.0]))
        .expect("a drum");
        let step = |shape| Feature {
            shape,
            sketch: kreate_reflect::Uid::NONE,
            seeds: Vec::new(),
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: "Imported".into(),
        };
        let features = [step(Shape::ImportedBrep {
            brep: drum.to_brep_bytes().expect("bytes"),
        })];
        let first = body_mesh(&doc, &features, DAffine3::IDENTITY).expect("meshed");
        let around = first
            .positions()
            .iter()
            .filter(|p| p.z.abs() < 1e-6 && p.truncate().length() > 0.4)
            .count();
        // By its size some 85 points; to a hundredth of a millimetre it
        // would be 700, by the turn alone 32.
        assert!((50..150).contains(&around), "{around} around");
        let again = body_mesh(&doc, &features, DAffine3::IDENTITY).expect("meshed again");
        assert_eq!(first.positions(), again.positions());
    }
}
