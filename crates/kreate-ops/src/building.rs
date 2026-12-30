//! What the elements of a building are to its drawings, read back from the
//! lines that made them: the walls' middles with their doors and windows, the
//! signs those have on a plan, the stairs as they are drawn, the rooms by
//! name and area.

use kreate_io::sheet::{
    swing, Band, Building, Element, Mark, RoomTag, Sign, StairSign, Tag, WallLine,
};
use kreate_math::{DAffine3, DVec2, DVec3};
use kreate_mesh::arch;
use kreate_reflect::OpParams as _;
use kreate_scene::{Document, ObjectId};

use crate::layers;
use crate::ops::arch::{AddDoorParams, AddStairsParams, AddWallParams, AddWindowParams};
use crate::ops::walls::{
    hole_of, line_of, openings_of, quantities, standing, words, AddRoomParams,
};
use crate::script::Call;

/// What an object is to a building, by the line that made it.
fn element(call: Option<&Call>) -> Element {
    match call.map(|c| c.op_id) {
        Some("object.add_wall" | "object.add_room") => Element::Wall,
        Some("object.add_door" | "object.add_window") => Element::Opening,
        Some("object.add_stairs") => Element::Stairs,
        Some("object.add_column") => Element::Column,
        Some("object.add_railing") => Element::Railing,
        Some("object.add_slab") => Element::Slab,
        Some("object.add_roof") => Element::Roof,
        Some("object.add_curtain_wall") => Element::Glazing,
        _ => Element::Other,
    }
}

/// The building that objects drawn on a sheet are, in their order; `None`
/// when there are no walls among them, and they are parts like any others.
///
/// With `marked` its doors and windows have the marks they have in the
/// tables.
pub fn of(doc: &Document, objects: &[ObjectId], marked: bool) -> Option<Building> {
    let calls: Vec<Option<Call>> = objects.iter().map(|id| line_of(doc, *id)).collect();
    let elements: Vec<Element> = calls.iter().map(|c| element(c.as_ref())).collect();
    if !elements.contains(&Element::Wall) {
        return None;
    }
    let marks = match marked {
        true => crate::schedule::marks(doc),
        false => Default::default(),
    };
    let mut b = Building {
        storeys: doc.design.storeys.clone(),
        grid: doc.design.grid.clone(),
        elements,
        ..Default::default()
    };
    for (part, (id, call)) in objects.iter().zip(&calls).enumerate() {
        let Some(call) = call else { continue };
        match b.elements[part] {
            Element::Wall => wall(doc, *id, part, call, &mut b),
            Element::Opening => {
                let mark = marks.get(id).cloned().unwrap_or_default();
                b.signs.extend(opening(doc, *id, part, call, mark));
            }
            Element::Stairs => b.stairs.extend(stair(doc, *id, part, call)),
            _ => {}
        }
    }
    Some(b)
}

/// A wall's faces and what is between its layers, seen from above in the
/// world: a line for each, front to back, corner to corner.
pub(crate) fn faces_of(doc: &Document, id: ObjectId, call: &Call) -> Vec<Vec<DVec2>> {
    let layers = layers::read(&words(call, "layers")).unwrap_or_default();
    let mut at = vec![0.0];
    for l in &layers {
        at.push(at[at.len() - 1] + l.thick);
    }
    let whole = at[at.len() - 1];
    let place = doc.world_transform(id);
    let see = seen(&place);
    let (line, round) = match call.op_id {
        "object.add_room" => {
            let p = AddRoomParams::from_map(&call.params);
            // Round it with the outside on the right.
            let Some((inner, _)) = arch::offset_outline(&p.inside(), 0.0) else {
                return Vec::new();
            };
            (inner.iter().map(|q| q.as_dvec2()).collect(), true)
        }
        "object.add_wall" => {
            let p = AddWallParams::from_map(&call.params);
            let mut line: Vec<DVec2> = Vec::new();
            for s in p.stretches() {
                line.extend(s.points());
            }
            (line, p.goes_round())
        }
        _ => return Vec::new(),
    };
    // Off a room's inside, its front being the outside; off a wall's middle.
    let inside = call.op_id == "object.add_room";
    let off = |d: f64| if inside { whole - d } else { whole * 0.5 - d };
    at.iter()
        .filter_map(|d| beside(&line, round, off(*d)))
        .map(|l| l.iter().map(|p| see(p.x, p.y)).collect())
        .collect()
}

/// A line moved so far to its right, its corners mitred; one that goes round
/// ends where it starts.
pub(crate) fn beside(line: &[DVec2], round: bool, by: f64) -> Option<Vec<DVec2>> {
    let mut p = line.to_vec();
    p.dedup_by(|a, b| a.distance(*b) < 1e-6);
    if round && p.len() > 2 && p[0].distance(p[p.len() - 1]) < 1e-6 {
        p.pop();
    }
    let n = p.len();
    if n < 2 {
        return None;
    }
    let round = round && n > 2;
    let right = |i: usize| -(p[(i + 1) % n] - p[i % n]).normalize_or_zero().perp();
    let mut out: Vec<DVec2> = (0..n)
        .map(|i| {
            let before = (round || i > 0).then(|| right((i + n - 1) % n));
            let after = (round || i + 1 < n).then(|| right(i));
            let (a, b) = match (before, after) {
                (Some(a), Some(b)) => (a, b),
                (a, b) => {
                    let one = a.or(b).unwrap_or_default();
                    (one, one)
                }
            };
            p[i] + (a + b) * (by / (1.0 + a.dot(b)).max(0.05))
        })
        .collect();
    if round {
        out.push(out[0]);
    }
    Some(out)
}

fn wall(doc: &Document, id: ObjectId, part: usize, call: &Call, b: &mut Building) {
    let Some(w) = standing(doc, id) else { return };
    let layers = layers::read(&words(call, "layers")).unwrap_or_default();
    let faces = faces_of(doc, id, call);
    for ((i, layer), two) in layers.iter().enumerate().zip(faces.windows(2)) {
        for (near, far) in two[0].windows(2).zip(two[1].windows(2)) {
            b.bands.push(Band {
                part,
                fill: layer.fill(),
                faces: [[near[0], near[1]], [far[0], far[1]]],
                z: w.z,
                first: i == 0,
            });
        }
    }
    let first = b.walls.len();
    for s in &w.middle {
        // A bent wall by its chords: sizes go to its ends.
        b.walls.push(WallLine {
            part,
            ends: [s.from, s.to],
            thickness: w.thickness,
            z: w.z,
            openings: Vec::new(),
        });
    }
    for o in openings_of(doc, id) {
        let Some((lo, hi)) = hole_of(doc, o) else {
            continue;
        };
        let place = doc.world_transform(o);
        let turned = place.matrix3 * DVec3::X;
        let scale = doc.object(o).map_or(DVec3::ONE, |o| {
            o.transform.scale.abs().max(DVec3::splat(1e-9))
        });
        let see = |x: f64| place.transform_point3(DVec3::X * x / scale.x).truncate();
        let (from, to) = (see(lo.x), see(hi.x));
        let middle = (from + to) * 0.5;
        let run = w
            .middle
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.locate(middle).1.total_cmp(&b.locate(middle).1));
        let Some((i, s)) = run else { continue };
        if s.bow.abs() > 1e-6 || turned.truncate().length() < 1e-9 {
            continue;
        }
        let along = |p: DVec2| (p - s.from).dot(s.along());
        let (a, c) = (along(from), along(to));
        let up = (place.matrix3 * DVec3::Z).z / scale.z;
        let foot = place.translation.z;
        b.walls[first + i]
            .openings
            .push(([a.min(c), a.max(c)], [foot + lo.z * up, foot + hi.z * up]));
    }
    if call.op_id == "object.add_room" {
        let p = AddRoomParams::from_map(&call.params);
        let place = doc.world_transform(id);
        let outline = p
            .inside()
            .iter()
            .map(|q| place.transform_point3(q.as_dvec2().extend(0.0)).truncate())
            .collect();
        b.rooms.push(RoomTag {
            name: doc.object(id).map_or_else(String::new, |o| o.name.clone()),
            area: quantities(doc, id).and_then(|q| q.floor).unwrap_or(0.0),
            outline,
            z: w.z,
        });
    }
}

/// A place in an object's own space, seen from above in the world.
fn seen(place: &DAffine3) -> impl Fn(f64, f64) -> DVec2 + '_ {
    |x, y| place.transform_point3(DVec3::new(x, y, 0.0)).truncate()
}

fn opening(doc: &Document, id: ObjectId, part: usize, call: &Call, mark: String) -> Option<Sign> {
    let place = doc.world_transform(id);
    if place.transform_vector3(DVec3::Z).normalize_or_zero().z < 0.999 {
        return None;
    }
    let (lo, hi) = arch::opening(doc.mesh(doc.object(id)?.mesh()?)?)?;
    let up = |z: f32| place.transform_point3(DVec3::Z * f64::from(z)).z;
    let z = [up(lo.z), up(hi.z)];
    // The wall it is in, or itself where it stands alone.
    let wall = doc
        .object(id)?
        .parent
        .and_then(|p| standing(doc, p))
        .map_or(z, |w| w.z);
    let see = seen(&place);
    let mut marks = Vec::new();
    let boxed = |x0: f64, x1: f64, y0: f64, y1: f64| {
        Mark::Loop(vec![see(x0, y0), see(x1, y0), see(x1, y1), see(x0, y1)])
    };
    if call.op_id == "object.add_door" {
        let p = AddDoorParams::from_map(&call.params);
        let (w, d, f) = (p.width * 0.5, p.depth * 0.5, p.frame);
        marks.push(boxed(-w - f, -w, -d, d));
        marks.push(boxed(w, w + f, -d, d));
        let leaf = p.leaf_thickness.max(0.005);
        if p.sliding {
            let n = p.leaves.clamp(1, 4);
            let hand = if p.handle_side == 0 { 1.0 } else { -1.0 };
            let lap = if n > 1 {
                0.05f64.min(p.width * 0.1)
            } else {
                0.0
            };
            let wide = (p.width + lap * f64::from(n - 1)) / f64::from(n);
            let pitch = (leaf + 0.008).min(p.depth * 0.94 / f64::from(n));
            for k in 0..n {
                let track = (f64::from(k) - f64::from(n - 1) * 0.5) * pitch;
                let a = hand * (f64::from(k) * (wide - lap) - w);
                let b = a + hand * wide;
                let half = leaf.min(pitch) * 0.5;
                marks.push(boxed(a.min(b), a.max(b), track - half, track + half));
            }
            if n == 1 {
                // The pocket it goes back into.
                let (a, b) = (-hand * w, -hand * (w + p.width));
                marks.push(Mark::Dashed(vec![see(a, 0.0), see(b, 0.0)]));
            }
        } else {
            let side = if p.swing == 0 { 1.0 } else { -1.0 };
            let hand = if p.handle_side == 0 { 1.0 } else { -1.0 };
            let leaves: Vec<(f64, f64)> = if p.leaves >= 2 {
                vec![(1.0, w), (-1.0, w)]
            } else {
                vec![(hand, w * 2.0)]
            };
            for (lock, long) in leaves {
                // Hung on the side away from its lock, square open.
                let hinge = -lock * w;
                let (a, b) = (hinge, hinge + lock * leaf);
                let (y, far) = (side * d, side * (d + long));
                marks.push(boxed(a.min(b), a.max(b), y.min(far), y.max(far)));
                let at = see(hinge, side * d);
                let shut = see(hinge + lock * long, side * d) - at;
                let open = see(hinge, side * (d + long)) - at;
                marks.push(swing(at, shut, shut.perp_dot(open) > 0.0));
            }
        }
        if p.threshold {
            for y in [-d, d] {
                marks.push(Mark::Line(vec![see(-w, y), see(w, y)]));
            }
        }
    } else {
        let p = AddWindowParams::from_map(&call.params);
        let (w, d, f) = (p.width * 0.5, p.depth * 0.5, p.frame);
        let slides = matches!(p.style, 2 | 4);
        let deep = (if slides { 0.1f64 } else { 0.07 }).min(p.depth);
        let y0 = -d + ((p.depth - deep) * 0.5).clamp(0.0, 0.03);
        let y1 = y0 + deep;
        // The wall's faces under it, and its sill.
        let out = -d - p.sill_depth.max(0.0);
        for y in [-d, d] {
            marks.push(Mark::Line(vec![see(-w, y), see(w, y)]));
        }
        if p.sill_depth > 0.005 {
            marks.push(Mark::Line(vec![
                see(-w, -d),
                see(-w, out),
                see(w, out),
                see(w, -d),
            ]));
        }
        marks.push(boxed(-w, -w + f, y0, y1));
        marks.push(boxed(w - f, w, y0, y1));
        let middle = (y0 + y1) * 0.5;
        if p.style == 2 {
            // The sashes, one before the other by turns.
            let n = p.sashes.clamp(2, 8);
            let (from, wide) = (-w + f, (w - f) * 2.0 / f64::from(n));
            for k in 0..n {
                let y = middle + deep * if k % 2 == 0 { -0.2 } else { 0.2 };
                let a = from + wide * f64::from(k);
                let lap = wide * 0.04;
                let (a, b) = ((a - lap).max(from), (a + wide + lap).min(w - f));
                marks.push(boxed(a, b, y - deep * 0.12, y + deep * 0.12));
            }
        } else {
            for y in [middle - deep * 0.1, middle + deep * 0.1] {
                marks.push(Mark::Line(vec![see(-w + f, y), see(w - f, y)]));
            }
        }
    }
    Some(Sign {
        part,
        z,
        wall,
        marks,
        tag: Tag {
            words: mark,
            at: see(0.0, 0.0),
            out: see(0.0, -1.0) - see(0.0, 0.0),
            door: call.op_id == "object.add_door",
        },
    })
}

/// A stair's shape as its line has it.
pub(crate) fn stairs_of(p: &AddStairsParams) -> arch::Stairs {
    arch::Stairs {
        shape: match p.shape {
            1 => arch::StairShape::L,
            2 => arch::StairShape::U,
            3 => arch::StairShape::Spiral,
            _ => arch::StairShape::Straight,
        },
        width: p.width as f32,
        height: p.height as f32,
        length: p.length as f32,
        steps: p.steps,
        turn_right: p.turn == 0,
        ..Default::default()
    }
}

fn stair(doc: &Document, id: ObjectId, part: usize, call: &Call) -> Option<StairSign> {
    let place = doc.world_transform(id);
    if place.transform_vector3(DVec3::Z).normalize_or_zero().z < 0.999 {
        return None;
    }
    let plan = arch::stair_plan(&stairs_of(&AddStairsParams::from_map(&call.params)));
    let see = seen(&place);
    let up = |z: f32| place.transform_point3(DVec3::Z * f64::from(z)).z;
    let steps: Vec<([DVec2; 2], f64)> = plan
        .steps
        .iter()
        .map(|(ends, z)| (ends.map(|p| see(p.x.into(), p.y.into())), up(*z)))
        .collect();
    let flights = plan
        .flights
        .iter()
        .map(|(o, z)| {
            let outline = o.iter().map(|p| see(p.x.into(), p.y.into())).collect();
            (outline, z.map(up))
        })
        .collect();
    let walk: Vec<DVec3> = plan
        .walk
        .iter()
        .map(|p| place.transform_point3(p.as_dvec3()))
        .collect();
    let z = [walk.first()?.z, walk.last()?.z];
    let open = doc
        .objects()
        .filter(|(s, o)| kreate_scene::modifier::is_slab(o) && doc.is_shown(*s))
        .any(|(s, _)| kreate_scene::modifier::stairs_through(doc, s).contains(&id));
    Some(StairSign {
        part,
        z,
        steps,
        flights,
        walk,
        open,
    })
}

#[cfg(test)]
mod tests {
    use kreate_io::sheet::{compose, Labels, Page};
    use kreate_scene::drawing::EntityKind;
    use kreate_scene::modifier::{EvalCtx, ModifierCache};

    use super::*;
    use crate::history::History;
    use crate::operator::Context;
    use crate::sheets::Stuff;
    use crate::OperatorRegistry;

    fn site(lines: &[(&str, &str)]) -> Document {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let (mut h, mut d) = (History::new(), Document::new());
        d.design.length_unit = kreate_scene::design::LengthUnit::Millimetres;
        for (name, line) in lines {
            let line = format!("kreate.ops.{line}");
            let call = crate::script::parse_call(&r, &line).expect(&line);
            h.dispatch(&r, &mut d, &Context::default(), call.op_id, &call.params)
                .unwrap_or_else(|e| panic!("{line}: {e:?}"));
            if !name.is_empty() {
                let id = d.selection.active.expect("something new");
                d.object_mut(id).expect("there").name = (*name).into();
            }
        }
        d
    }

    fn page(d: &Document) -> Page {
        let sheet = d.design.sheets.last().expect("a sheet");
        let mut cache = ModifierCache::new();
        let stuff = Stuff::of(d, sheet, &mut cache, &EvalCtx::still());
        stuff.with_job(&Labels::default(), |job| compose(sheet, job))
    }

    fn words(p: &Page) -> Vec<String> {
        let all = p.drawing.entities.iter();
        all.filter_map(|e| match &e.kind {
            EntityKind::Text(t) => Some(t.content.clone()),
            _ => None,
        })
        .collect()
    }

    fn drawn(p: &Page, layer: &str) -> usize {
        let l = p.drawing.layers.iter().find(|l| l.name == layer);
        let l = l.map(|l| l.id);
        let on = |e: &&kreate_scene::drawing::Entity| Some(e.layer) == l;
        p.drawing.entities.iter().filter(on).count()
    }

    #[test]
    fn a_house_is_drawn_as_a_building() {
        let d = site(&[
            (
                "Kitchen",
                "object.add_room(width=5, length=4, height=2.6, thickness=0.2)",
            ),
            ("Door", "object.add_door(in_wall=True)"),
            ("", "building.storeys_find()"),
            (
                "",
                "building.grid_add(axis='x', at=-2.6, spacing=5.2, count=2)",
            ),
            ("", "sheet.new(paper='A2')"),
        ]);
        let sheet = &d.design.sheets[0];
        assert!(!sheet.list && sheet.views.iter().all(|v| !v.hidden));
        let p = page(&d);
        let words = words(&p);
        let has = |w: &str| words.iter().any(|t| t == w);
        for w in [
            "1F PLAN",
            "FRONT ELEVATION",
            "RIGHT ELEVATION",
            "SECTION A-A",
            "Kitchen",
            "20.00 m²",
            // Over all, from line to line of the grid, and the door.
            "5400",
            "5200",
            "1020",
            "1F  ±0",
            "+2600",
        ] {
            assert!(has(w), "no {w:?} in {words:?}");
        }
        // The door swings, and no hole in it is called out.
        let arcs = p.drawing.entities.iter().filter(|e| {
            matches!(
                &e.kind,
                EntityKind::Curve(kreate_geom2d::Curve2D::Arc { .. })
            )
        });
        assert_eq!(arcs.count(), 1);
        assert!(
            !words.iter().any(|w| w.contains('⌀') || w.contains('Ø')),
            "{words:?}"
        );
        assert!(drawn(&p, "GRID") > 0);
        assert_eq!(drawn(&p, "HIDDEN"), 0);
    }

    #[test]
    fn parts_are_drawn_as_they_were() {
        let d = site(&[
            ("Block", "object.add_primitive(shape='cube', size=0.04)"),
            ("", "sheet.new()"),
        ]);
        let sheet = &d.design.sheets[0];
        assert!(sheet.list && sheet.views.iter().any(|v| v.hidden));
        let p = page(&d);
        assert!(!p.drawing.layers.iter().any(|l| l.name == "GRID"));
        assert!(!words(&p).iter().any(|w| w.contains("ELEVATION")));
    }

    /// The stairs of a storey: up from the plan they start on, down from the
    /// one they come to.
    #[test]
    fn stairs_are_on_both_plans() {
        let d = site(&[
            (
                "Low",
                "object.add_room(height=2.8, ceiling=True, floor=True)",
            ),
            (
                "Stairs",
                "object.add_stairs(shape='straight', width=0.9, height=3, length=3.4, steps=16)",
            ),
            (
                "High",
                "object.add_room(height=2.6, floor=True, location=(0, 0, 3))",
            ),
            ("", "building.storeys_find()"),
            ("", "sheet.new(views='plan 1F, plan 2F', paper='A1')"),
        ]);
        let words = words(&page(&d));
        let n = |w: &str| words.iter().filter(|t| *t == w).count();
        assert_eq!((n("UP"), n("DN")), (1, 1), "{words:?}");
        assert_eq!((n("1F PLAN"), n("2F PLAN")), (1, 1), "{words:?}");
        assert_eq!((n("Low"), n("High")), (1, 1), "{words:?}");
    }
}
