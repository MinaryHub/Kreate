//! Rooms, and the doors and windows set in walls.
//!
//! A door or a window belongs to its wall by hanging from it, and the wall is
//! opened for whatever hangs from it (`ModifierKind::Openings`): moved,
//! resized, copied or deleted, its hole follows, with nothing hidden in the
//! document to keep in step.

use kreate_math::{DQuat, DVec2, DVec3, Vec2};
use kreate_mesh::arch::{self, Stretch};
use kreate_reflect::{OpParams as _, PropertyMap, PropertyValue};
use kreate_scene::document::MaterialId;
use kreate_scene::modifier::{is_opening, openings_against, ModifierInstance, ModifierKind};
use kreate_scene::{DocMut, Document, ObjectId};

use super::arch::{
    build_line, floorboards, generator_line, layered, made, material, painted, place, read_line,
    rebuild, render, satin, sizes, Built, Look,
};
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::script::Call;
use crate::OpParams;

/// How near two openings may stand to one another, and to a wall's end.
const MARGIN: f64 = 0.05;

/// A list of x, y pairs as an outline; anything else is none.
pub(super) fn outline_of(numbers: &[f64]) -> Option<Vec<Vec2>> {
    let whole = numbers.len() >= 6 && numbers.len().is_multiple_of(2);
    (whole && numbers.iter().all(|n| n.is_finite())).then(|| {
        numbers
            .chunks(2)
            .map(|p| Vec2::new(p[0] as f32, p[1] as f32))
            .collect()
    })
}

pub(crate) fn number(call: &Call, name: &str, otherwise: f64) -> f64 {
    call.params
        .get(name)
        .and_then(PropertyValue::as_float)
        .unwrap_or(otherwise)
}

/// A text of a line, empty where it has none of that name.
pub(crate) fn words(call: &Call, name: &str) -> String {
    match call.params.get(name) {
        Some(PropertyValue::Text(text)) => text.clone(),
        _ => String::new(),
    }
}

/// A list of x, y pairs as the path a wall goes along.
pub(super) fn path_of(numbers: &[f64]) -> Option<Vec<DVec2>> {
    let whole = numbers.len() >= 4 && numbers.len().is_multiple_of(2);
    (whole && numbers.iter().all(|n| n.is_finite())).then(|| {
        let points = numbers.as_chunks::<2>().0;
        points.iter().map(|p| DVec2::from_array(*p)).collect()
    })
}

/// The line that made an object, read back.
pub(crate) fn line_of(doc: &Document, id: ObjectId) -> Option<Call> {
    read_line(doc.object(id)?.generator.as_deref()?).ok()
}

/// The middle of a wall, corner to corner, in its own space.
pub(crate) fn middle_of(call: &Call) -> Option<(Vec<Stretch>, f64)> {
    match call.op_id {
        "object.add_wall" => {
            let p = super::arch::AddWallParams::from_map(&call.params);
            Some((p.stretches(), p.thickness))
        }
        "object.add_room" => {
            let p = AddRoomParams::from_map(&call.params);
            let (_, middle) = arch::offset_outline(&p.inside(), p.thickness as f32 * 0.5)?;
            let n = middle.len();
            let at = |i: usize| middle[i % n].as_dvec2();
            let runs = (0..n).map(|i| Stretch::straight(at(i), at(i + 1)));
            Some((runs.collect(), p.thickness))
        }
        _ => None,
    }
}

/// A wall's stretches, each along its middle in the wall's own space and as
/// far as a door can be put in it, and its thickness; `None` for what is not
/// a wall. The front — the outside, in a room — is on their right.
fn runs_of(call: &Call) -> Option<(Vec<Stretch>, f64)> {
    match call.op_id {
        "object.add_wall" => {
            let (mut runs, thickness) = middle_of(call)?;
            let p = super::arch::AddWallParams::from_map(&call.params);
            let round = p.goes_round();
            let n = runs.len();
            for (i, run) in runs.iter_mut().enumerate() {
                // Up to the face of the one it meets at a corner.
                let (along, short) = (run.along(), thickness * 0.5);
                if run.length() > thickness * 2.0 {
                    if i > 0 || round {
                        run.from += along * short;
                    }
                    if i + 1 < n || round {
                        run.to -= along * short;
                    }
                }
            }
            Some((runs, thickness))
        }
        "object.add_room" => {
            let p = AddRoomParams::from_map(&call.params);
            let (inner, _) = arch::offset_outline(&p.inside(), 0.0)?;
            let n = inner.len();
            let runs = (0..n)
                .map(|i| {
                    let (a, b) = (inner[i].as_dvec2(), inner[(i + 1) % n].as_dvec2());
                    let out = -(b - a).normalize_or(DVec2::X).perp() * p.thickness * 0.5;
                    Stretch::straight(a + out, b + out)
                })
                .collect();
            Some((runs, p.thickness))
        }
        _ => None,
    }
}

/// The wall an object is, or is set in.
pub fn wall_of(doc: &Document, id: ObjectId) -> Option<ObjectId> {
    let is_wall = |id: ObjectId| {
        doc.object(id).is_some_and(|o| {
            o.mesh().is_some()
                && o.linkage.is_editable()
                && line_of(doc, id).is_some_and(|c| runs_of(&c).is_some())
        })
    };
    if is_wall(id) {
        return Some(id);
    }
    let o = doc.object(id).filter(|o| is_opening(o))?;
    o.parent.filter(|p| is_wall(*p))
}

/// The doors and windows set in a wall.
pub(crate) fn openings_of(doc: &Document, wall: ObjectId) -> Vec<ObjectId> {
    doc.objects()
        .filter(|(_, o)| o.parent == Some(wall) && is_opening(o))
        .map(|(id, _)| id)
        .collect()
}

/// An opening's hole, as wide and high as its frame shows it.
pub(crate) fn hole_of(doc: &Document, id: ObjectId) -> Option<(DVec3, DVec3)> {
    let o = doc.object(id)?;
    let (lo, hi) = arch::opening(doc.mesh(o.mesh()?)?)?;
    let scale = o.transform.scale.abs();
    Some((lo.as_dvec3() * scale, hi.as_dvec3() * scale))
}

/// The place nearest `x` on a run where a `half`-wide opening fits between
/// the ends and the ones already `taken`; the nearest inside the ends when
/// there is no such place.
fn free_place(x: f64, half: f64, length: f64, taken: &[(f64, f64)]) -> f64 {
    let (lo, hi) = (half + MARGIN, length - half - MARGIN);
    if lo > hi {
        return length * 0.5;
    }
    let x = x.clamp(lo, hi);
    let clear = |x: f64| {
        taken
            .iter()
            .all(|(at, wide)| (x - at).abs() >= half + wide + MARGIN - 1e-6)
    };
    std::iter::once(x)
        .chain(taken.iter().flat_map(|(at, wide)| {
            let step = half + wide + MARGIN;
            [at - step, at + step]
        }))
        .filter(|c| *c >= lo - 1e-9 && *c <= hi + 1e-9 && clear(*c))
        .min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs()))
        .unwrap_or(x)
}

/// A wall as it stands in the world: its middle's stretches seen from above,
/// its thickness, its foot and its head. `None` for what is no wall, or one
/// that does not stand upright.
pub(crate) struct Standing {
    pub middle: Vec<Stretch>,
    pub thickness: f64,
    pub z: [f64; 2],
}

pub(crate) fn standing(doc: &Document, id: ObjectId) -> Option<Standing> {
    let call = line_of(doc, id)?;
    let (middle, thickness) = middle_of(&call)?;
    let place = doc.world_transform(id);
    if place.transform_vector3(DVec3::Z).normalize_or_zero().z < 0.999 {
        return None;
    }
    let see = |p: DVec2| place.transform_point3(p.extend(0.0)).truncate();
    let wide = place.transform_vector3(DVec3::Y).length();
    let high = place
        .transform_vector3(DVec3::Z * number(&call, "height", 0.0))
        .z;
    let foot = place.translation.z;
    Some(Standing {
        middle: middle
            .into_iter()
            .map(|s| Stretch {
                from: see(s.from),
                to: see(s.to),
                bow: s.bow * wide,
            })
            .collect(),
        thickness: thickness * wide,
        z: [foot, foot + high],
    })
}

/// A straight stretch of a wall as it stands, for what is drawn by the walls
/// there are.
#[derive(Clone, Debug, PartialEq)]
pub struct WallRun {
    /// Its middle's ends, seen from above.
    pub from: DVec2,
    pub to: DVec2,
    pub thickness: f64,
    /// Its foot and its head.
    pub z: [f64; 2],
}

/// The stretches of all the walls that are shown. A bent one is the line
/// between its ends.
pub fn wall_runs(doc: &Document) -> Vec<WallRun> {
    doc.objects()
        .filter(|(id, _)| doc.is_shown(*id))
        .filter_map(|(id, _)| standing(doc, id))
        .flat_map(|w| {
            let Standing {
                middle,
                thickness,
                z,
            } = w;
            middle.into_iter().map(move |s| WallRun {
                from: s.from,
                to: s.to,
                thickness,
                z,
            })
        })
        .collect()
}

/// Sets a door or a window in a wall: squared to it, in its thickness, on
/// its foot, hanging from it. `at` is where along which stretch, or the
/// nearest free place to where it stands.
fn set_in(
    d: &mut Document,
    wall: ObjectId,
    id: ObjectId,
    at: Option<(usize, f64)>,
) -> Result<(), OpError> {
    let not = |why: &str| OpError::Failed(why.into());
    let (runs, thickness) = line_of(d, wall)
        .and_then(|c| runs_of(&c))
        .ok_or_else(|| not("select the wall or the room to set it in"))?;
    let (lo, hi) = hole_of(d, id).ok_or_else(|| not("it has no frame to cut a hole for"))?;
    let half = (hi.x - lo.x) * 0.5;
    let inside = d.world_transform(wall).inverse() * d.world_transform(id);
    let here = inside.transform_point3(DVec3::ZERO).truncate();
    let (index, x) = match at {
        Some((index, x)) => (index.min(runs.len() - 1), x),
        None => runs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.length() >= half * 2.0)
            .map(|(i, r)| (i, r.locate(here)))
            .min_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
            .map(|(i, (x, _))| (i, x))
            .ok_or_else(|| not("it is wider than the wall"))?,
    };
    let run = runs[index];
    let taken: Vec<(f64, f64)> = openings_of(d, wall)
        .into_iter()
        .filter(|other| *other != id)
        .filter_map(|other| {
            let (lo, hi) = hole_of(d, other)?;
            let (x, off) = run.locate(d.object(other)?.transform.translation.truncate());
            (off < thickness).then_some((x, (hi.x - lo.x) * 0.5))
        })
        .collect();
    let x = free_place(x, half, run.length(), &taken);

    // Its frame as deep as the wall is thick.
    if let Some(mut call) = line_of(d, id) {
        if (number(&call, "depth", 0.0) - thickness).abs() > 1e-6 {
            call.params.set("depth", PropertyValue::Float(thickness));
            rebuild(d, id, &call)?;
        }
    }
    let (foot, way) = run.at(x);
    d.hang_from(id, wall).map_err(|e| not(&e.to_string()))?;
    let o = d.object_mut(id).ok_or_else(|| not("it is gone"))?;
    o.transform.translation = foot.extend(0.0);
    o.transform.rotation = DQuat::from_rotation_z(way.to_angle());
    let o = d.object_mut(wall).ok_or_else(|| not("the wall is gone"))?;
    let opened = |m: &ModifierInstance| matches!(m.kind, ModifierKind::Openings);
    match o.modifiers.iter_mut().find(|m| opened(m)) {
        Some(m) => m.enabled = true,
        None => o
            .modifiers
            .insert(0, ModifierInstance::new(ModifierKind::Openings)),
    }
    Ok(())
}

/// After a door or a window is added asking for it, sets it in the wall that
/// was selected before.
pub(super) fn set_in_if_asked(
    d: &mut Document,
    params: &PropertyMap,
    before: Option<ObjectId>,
) -> Result<(), OpError> {
    if params.get("in_wall").and_then(PropertyValue::as_bool) != Some(true) {
        return Ok(());
    }
    let Some(wall) = before.and_then(|id| wall_of(d, id)) else {
        return Ok(());
    };
    let Some(id) = d.selection.active else {
        return Ok(());
    };
    set_in(d, wall, id, None)
}

/// Where a wall's openings are, before the wall is made again.
pub(super) struct Kept {
    thickness: f64,
    /// Each with its stretch, and how far from the stretch's middle it is.
    openings: Vec<(ObjectId, usize, f64)>,
}

pub(super) fn keep_openings(d: &Document, wall: ObjectId) -> Option<Kept> {
    let (runs, thickness) = runs_of(&line_of(d, wall)?)?;
    let openings = openings_of(d, wall)
        .into_iter()
        .filter_map(|id| {
            let at = d.object(id)?.transform.translation.truncate();
            let (index, (x, off)) = runs
                .iter()
                .map(|r| r.locate(at))
                .enumerate()
                .min_by(|a, b| a.1 .1.total_cmp(&b.1 .1))?;
            // One taken out of the wall by hand is left where it was put.
            (off < thickness).then_some((id, index, x - runs[index].length() * 0.5))
        })
        .collect();
    Some(Kept {
        thickness,
        openings,
    })
}

/// Puts a wall's openings back in it, and a room's floor and ceiling under
/// and over it, after it is made again.
pub(super) fn follow_wall(d: &mut Document, wall: ObjectId, kept: Kept) -> Result<(), OpError> {
    let Some(call) = line_of(d, wall) else {
        return Ok(());
    };
    let Some((runs, _)) = runs_of(&call) else {
        return Ok(());
    };
    for (id, index, off_middle) in kept.openings {
        let index = index.min(runs.len() - 1);
        let x = runs[index].length() * 0.5 + off_middle;
        // A frame given a depth of its own, not the wall's, keeps it, and
        // one raised off the wall's foot stays raised.
        let own = line_of(d, id)
            .map(|c| number(&c, "depth", kept.thickness))
            .filter(|depth| (depth - kept.thickness).abs() > 1e-6);
        let z = d.object(id).map_or(0.0, |o| o.transform.translation.z);
        set_in(d, wall, id, Some((index, x)))?;
        if let Some(o) = d.object_mut(id) {
            o.transform.translation.z = z;
        }
        if let (Some(depth), Some(mut call)) = (own, line_of(d, id)) {
            call.params.set("depth", PropertyValue::Float(depth));
            rebuild(d, id, &call)?;
        }
    }
    if call.op_id == "object.add_room" {
        fit_slabs(d, wall, &AddRoomParams::from_map(&call.params))?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddRoomParams {
    /// The room's width inside its walls.
    #[param(min = 0.3, soft_max = 20.0, unit = "length")]
    pub width: f64,
    /// The room's length inside its walls.
    #[param(min = 0.3, soft_max = 20.0, unit = "length")]
    pub length: f64,
    /// Floor to ceiling.
    #[param(min = 0.1, soft_max = 6.0, unit = "length")]
    pub height: f64,
    /// The walls' thickness, outside the room.
    #[param(min = 0.01, soft_max = 1.0, unit = "length")]
    pub thickness: f64,
    /// What its walls are built of, from the outside in, each with its
    /// thickness in millimetres: `Render 10, Insulation 120, Concrete 200,
    /// Plaster 13`. They are then as thick as that; empty for plain walls.
    pub layers: String,
    /// The skirting board's height, round the foot of its walls; zero for
    /// none.
    #[param(min = 0.0, soft_max = 0.3, unit = "length")]
    pub skirting: f64,
    /// A cornice's height, round their head; zero for none.
    #[param(min = 0.0, soft_max = 0.3, unit = "length")]
    pub cornice: f64,
    /// A floor under it, as an object of its own.
    pub floor: bool,
    /// A ceiling over it, as an object of its own: hide it to see in.
    pub ceiling: bool,
    /// The inside's corners as x, y, x, y… for a room that is not a
    /// rectangle; its width and length are then not read.
    #[param(hidden, unit = "length")]
    pub outline: Vec<f64>,
    /// Where it stands: the middle of its floor.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddRoomParams {
    fn default() -> Self {
        Self {
            width: 4.0,
            length: 5.0,
            height: 2.4,
            thickness: 0.15,
            layers: String::new(),
            skirting: 0.08,
            cornice: 0.0,
            floor: true,
            ceiling: false,
            outline: Vec::new(),
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

impl AddRoomParams {
    pub(crate) fn inside(&self) -> Vec<Vec2> {
        outline_of(&self.outline).unwrap_or_else(|| {
            let (w, l) = (self.width as f32 * 0.5, self.length as f32 * 0.5);
            vec![
                Vec2::new(-w, -l),
                Vec2::new(w, -l),
                Vec2::new(w, l),
                Vec2::new(-w, l),
            ]
        })
    }

    pub(super) fn build(&self) -> Result<Built, OpError> {
        sizes(&[
            ("width", self.width),
            ("length", self.length),
            ("height", self.height),
            ("thickness", self.thickness),
        ])?;
        if !self.outline.is_empty() && outline_of(&self.outline).is_none() {
            return Err(OpError::Failed(
                "an outline is three corners or more, each an x and a y".into(),
            ));
        }
        let trim = arch::WallTrim {
            skirting: self.skirting as f32,
            cornice: self.cornice as f32,
        };
        let (thickness, faces) = layered(&self.layers, self.thickness)?;
        let (height, thickness) = (self.height as f32, thickness as f32);
        let [outside, inside] = faces.unwrap_or([
            (arch::ROOM_SLOTS[1], render as Look),
            (arch::ROOM_SLOTS[0], painted as Look),
        ]);
        let mesh = arch::room(&self.inside(), height, thickness, trim)
            .ok_or_else(|| OpError::Failed("that outline has no inside".into()))?;
        made(
            "Room",
            mesh,
            &[inside, outside, (arch::ROOM_SLOTS[2], satin)],
        )
    }
}

/// A room: its walls round it with their corners joined, on a floor.
pub struct AddRoom;

impl Operator for AddRoom {
    type Params = AddRoomParams;
    fn id() -> &'static str {
        "object.add_room"
    }
    fn label() -> &'static str {
        "Add Room"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let built = params.build()?;
        let mut params = params.clone();
        if let Some(thick) = crate::layers::thickness(&params.layers) {
            params.thickness = thick;
        }
        let params = &params;
        let line = generator_line(Self::id(), &params.to_map());
        place(doc, built, line, params.location, params.rotation)?;
        let d = doc.document_mut();
        let id = d.selection.active.expect("just added");
        fit_slabs(d, id, params)?;
        Ok(OpResult::Finished)
    }
}

/// A room's floor and ceiling as its parameters have them: made, made again,
/// or taken away.
fn fit_slabs(d: &mut Document, room: ObjectId, params: &AddRoomParams) -> Result<(), OpError> {
    let slabs: Vec<(ObjectId, f64)> = d
        .objects()
        .filter(|(id, o)| {
            o.parent == Some(room) && line_of(d, *id).is_some_and(|c| c.op_id == "object.add_slab")
        })
        .map(|(id, o)| (id, o.transform.translation.z))
        .collect();
    let floor = slabs.iter().find(|(_, z)| *z <= 1e-3).map(|s| s.0);
    let ceiling = slabs.iter().find(|(_, z)| *z > 1e-3).map(|s| s.0);
    let (_, outside) = arch::offset_outline(&params.inside(), params.thickness as f32)
        .ok_or_else(|| OpError::Failed("that outline has no inside".into()))?;
    let outline: Vec<f64> = outside
        .iter()
        .flat_map(|p| [p.x as f64, p.y as f64])
        .collect();
    let parts: [(bool, Option<ObjectId>, &str, &str, Look); 2] = [
        (params.floor, floor, "Floor", "Floor Finish", floorboards),
        (params.ceiling, ceiling, "Ceiling", "Ceiling", painted),
    ];
    for (i, (wanted, there, name, finish, look)) in parts.into_iter().enumerate() {
        if !wanted {
            if let Some(id) = there {
                d.remove_object(id);
            }
            continue;
        }
        let mut line = there.and_then(|id| line_of(d, id)).unwrap_or(Call {
            op_id: "object.add_slab",
            params: PropertyMap::new(),
        });
        line.params
            .set("outline", PropertyValue::Floats(outline.clone()));
        let id = match there {
            Some(id) => {
                rebuild(d, id, &line)?;
                id
            }
            None => {
                let built = build_line(line.op_id, &line.params)?;
                let finish: Option<MaterialId> = Some(material(d, finish, look));
                let name = d.unique_object_name(name);
                let id = d.add_mesh_object(name, built.mesh);
                let mesh = d.object(id).and_then(|o| o.mesh()).expect("a mesh");
                d.set_mesh_slots(mesh, vec![finish]);
                d.hang_from(id, room)
                    .map_err(|e| OpError::Failed(e.to_string()))?;
                let o = d.object_mut(id).expect("just added");
                o.generator = Some(generator_line(line.op_id, &line.params));
                id
            }
        };
        let thick = number(&line, "thickness", 0.2);
        let z = [0.0, params.height + thick][i];
        if let Some(o) = d.object_mut(id) {
            o.transform.translation = DVec3::new(0.0, 0.0, z);
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetInWallParams {}

/// Sets the selected doors and windows in the selected wall or room, which
/// opens for them. With no wall selected, each goes in the nearest.
pub struct SetInWall;

impl Operator for SetInWall {
    type Params = SetInWallParams;
    fn id() -> &'static str {
        "object.set_in_wall"
    }
    fn label() -> &'static str {
        "Set in Wall"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection
            .objects
            .iter()
            .any(|id| doc.object(*id).is_some_and(is_opening))
    }
    fn execute(
        _params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let selected = d.selection.objects.clone();
        let (openings, others): (Vec<ObjectId>, Vec<ObjectId>) = selected
            .into_iter()
            .partition(|id| d.object(*id).is_some_and(is_opening));
        let chosen = others.iter().find_map(|id| wall_of(d, *id));
        for id in openings {
            let here = d.world_transform(id).translation;
            let wall = chosen.or_else(|| nearest_wall(d, here)).ok_or_else(|| {
                OpError::Failed("there is no wall or room to set it in: add one first".into())
            })?;
            set_in(d, wall, id, None)?;
        }
        Ok(OpResult::Finished)
    }
}

fn nearest_wall(d: &Document, here: DVec3) -> Option<ObjectId> {
    d.objects()
        .filter(|(wall, _)| wall_of(d, *wall) == Some(*wall))
        .filter_map(|(wall, _)| {
            let (runs, _) = runs_of(&line_of(d, wall)?)?;
            let p = d.world_transform(wall).inverse().transform_point3(here);
            let off = runs
                .iter()
                .map(|r| r.locate(p.truncate()).1)
                .min_by(f64::total_cmp)?;
            Some((wall, off.hypot(p.z)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(wall, _)| wall)
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct JoinWallsParams {
    /// How far a wall is made longer, at most, to meet another.
    #[param(min = 0.0, soft_max = 5.0, unit = "length")]
    pub reach: f64,
}

impl Default for JoinWallsParams {
    fn default() -> Self {
        Self { reach: 1.0 }
    }
}

/// Makes the selected walls meet: two whose ends come near each other are
/// one wall round the corner, its corner mitred, and one that ends near the
/// side of another goes up to its face. Doors and windows stay where they
/// are.
pub struct JoinWalls;

/// A wall to be joined, in the world.
struct Joined {
    id: ObjectId,
    path: Vec<DVec2>,
    round: bool,
    thickness: f64,
    layers: String,
    z: [f64; 2],
}

impl Joined {
    /// An end — 0 its first, 1 its last — and the way it runs out there.
    fn end(&self, end: usize) -> (DVec2, DVec2) {
        let n = self.path.len();
        let (p, q) = match end {
            0 => (self.path[0], self.path[1]),
            _ => (self.path[n - 1], self.path[n - 2]),
        };
        (p, (p - q).normalize_or(DVec2::X))
    }

    fn set_end(&mut self, end: usize, p: DVec2) {
        let n = self.path.len();
        self.path[[0, n - 1][end]] = p;
    }

    /// How far the end may go in: all of the stretch it is of but a little.
    fn spare(&self, end: usize) -> f64 {
        let n = self.path.len();
        let i = [0, n - 2][end];
        self.path[i].distance(self.path[i + 1]) - self.thickness
    }

    fn alike(&self, o: &Joined) -> bool {
        self.layers == o.layers
            && (self.thickness - o.thickness).abs() < 1e-4
            && (self.z[0] - o.z[0]).abs() < 1e-3
            && (self.z[1] - o.z[1]).abs() < 1e-3
    }
}

/// Where two lines cross, and how far along each that is.
fn crossing(p: DVec2, d: DVec2, q: DVec2, e: DVec2) -> Option<(f64, f64)> {
    let w = d.perp_dot(e);
    // Not of two that all but run the same way.
    (w.abs() > 0.05).then(|| ((q - p).perp_dot(e) / w, (q - p).perp_dot(d) / w))
}

/// Two ends brought to one corner: how far each goes on, if both can.
fn corner(a: &Joined, i: usize, b: &Joined, j: usize, reach: f64) -> Option<(DVec2, f64)> {
    let ((p, d), (q, e)) = (a.end(i), b.end(j));
    if d.dot(e) < -0.999 && (q - p).perp_dot(d).abs() < 0.01 {
        // One goes on where the other ends.
        let gap = (q - p).dot(d);
        return (gap.abs() <= reach).then(|| ((p + q) * 0.5, gap.abs()));
    }
    let (s, t) = crossing(p, d, q, e)?;
    let short = |w: &Joined, end: usize, by: f64| by >= -w.spare(end) && by <= reach;
    // As far in as walls lie over each other, no more.
    let most = (a.thickness + b.thickness) * 1.5 + reach;
    (short(a, i, s) && short(b, j, t) && s.abs().max(t.abs()) <= most)
        .then(|| (p + d * s, s.abs() + t.abs()))
}

impl Operator for JoinWalls {
    type Params = JoinWallsParams;
    fn id() -> &'static str {
        "object.join_walls"
    }
    fn label() -> &'static str {
        "Join Walls"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        let wall = |id: &&ObjectId| {
            doc.object(**id)
                .is_some_and(kreate_scene::modifier::is_wall)
        };
        doc.selection.objects.iter().filter(wall).count() > 1
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let mut walls: Vec<Joined> = Vec::new();
        let mut chosen = d.selection.objects.clone();
        // The active one first: it is what the others become part of.
        chosen.sort_by_key(|id| Some(*id) != d.selection.active);
        for id in chosen {
            let line = line_of(d, id).filter(|c| c.op_id == "object.add_wall");
            let (Some(line), Some(s)) = (line, standing(d, id)) else {
                continue;
            };
            if s.middle.iter().any(|m| m.bow.abs() > 1e-6) {
                continue;
            }
            let mut path = vec![s.middle[0].from];
            path.extend(s.middle.iter().map(|m| m.to));
            let round = path.len() > 3 && path[0].distance(path[path.len() - 1]) < 1e-6;
            walls.push(Joined {
                id,
                path,
                round,
                thickness: s.thickness,
                layers: words(&line, "layers"),
                z: s.z,
            });
        }
        if walls.len() < 2 {
            return Err(OpError::Failed(
                "select two straight walls or more: a room and a bent wall are whole as they are"
                    .into(),
            ));
        }
        let reach = params.reach.max(0.0);
        let mut changed: Vec<ObjectId> = Vec::new();
        let mut gone: Vec<(ObjectId, ObjectId)> = Vec::new();
        // The corners, the nearest first.
        loop {
            let mut best: Option<(f64, usize, usize, usize, usize, DVec2)> = None;
            for a in 0..walls.len() {
                for b in a + 1..walls.len() {
                    if walls[a].round || walls[b].round || !walls[a].alike(&walls[b]) {
                        continue;
                    }
                    for (i, j) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                        if let Some((at, far)) = corner(&walls[a], i, &walls[b], j, reach) {
                            if best.as_ref().is_none_or(|b| far < b.0) {
                                best = Some((far, a, i, b, j, at));
                            }
                        }
                    }
                }
            }
            let Some((_, a, i, b, j, at)) = best else {
                break;
            };
            let mut other = walls.remove(b);
            other.set_end(j, at);
            let wall = &mut walls[a];
            wall.set_end(i, at);
            // On from the end of the one into the start of the other.
            if i == 0 {
                wall.path.reverse();
            }
            if j == 1 {
                other.path.reverse();
            }
            wall.path.extend(other.path.into_iter().skip(1));
            if i == 0 {
                // Its front stays on the side it was on.
                wall.path.reverse();
            }
            straighten(&mut wall.path);
            if wall.path.len() > 3 {
                if let Some((at, _)) = corner_of_one(wall, reach) {
                    wall.set_end(0, at);
                    wall.set_end(1, at);
                    wall.round = true;
                }
            }
            changed.push(wall.id);
            gone.push((other.id, wall.id));
        }
        // What is left ends at the side of another.
        for a in 0..walls.len() {
            for end in [0, 1] {
                if walls[a].round {
                    continue;
                }
                let (p, d) = walls[a].end(end);
                let mut best: Option<f64> = None;
                for (_, o) in walls.iter().enumerate().filter(|(b, _)| *b != a) {
                    for w in o.path.windows(2) {
                        let e = (w[1] - w[0]).normalize_or(DVec2::X);
                        let Some((s, t)) = crossing(p, d, w[0], e) else {
                            continue;
                        };
                        let past = walls[a].thickness * 0.5;
                        if t < -past || t > w[0].distance(w[1]) + past {
                            continue;
                        }
                        // To its near face, not into it.
                        let s = s - o.thickness * 0.5 / d.perp_dot(e).abs();
                        let in_reach = s <= reach && s >= -walls[a].spare(end).min(reach);
                        if in_reach && best.is_none_or(|b| s.abs() < b.abs()) {
                            best = Some(s);
                        }
                    }
                }
                if let Some(s) = best.filter(|s| s.abs() > 1e-6) {
                    walls[a].set_end(end, p + d * s);
                    changed.push(walls[a].id);
                }
            }
        }
        if changed.is_empty() {
            return Err(OpError::Failed(
                "the walls do not come near each other: move them, or give a longer reach".into(),
            ));
        }
        for wall in walls.iter().filter(|w| changed.contains(&w.id)) {
            // Its doors and windows, and those of what is now part of it,
            // with where they stand.
            let mut whole = vec![wall.id];
            while let Some((id, _)) = gone
                .iter()
                .find(|(id, into)| whole.contains(into) && !whole.contains(id))
            {
                whole.push(*id);
            }
            let openings: Vec<(ObjectId, kreate_math::DAffine3)> = whole
                .iter()
                .flat_map(|w| openings_of(d, *w))
                .map(|id| (id, d.world_transform(id)))
                .collect();
            let mut call = line_of(d, wall.id).ok_or_else(|| OpError::Failed("no wall".into()))?;
            let to_local = d.world_transform(wall.id).inverse();
            let path: Vec<f64> = wall
                .path
                .iter()
                .take(wall.path.len() - usize::from(wall.round))
                .flat_map(|p| {
                    to_local
                        .transform_point3(p.extend(wall.z[0]))
                        .truncate()
                        .to_array()
                })
                .collect();
            call.params.set("path", PropertyValue::Floats(path));
            call.params.set("closed", PropertyValue::Bool(wall.round));
            rebuild(d, wall.id, &call)?;
            for (id, was) in openings {
                d.hang_from(id, wall.id)
                    .map_err(|e| OpError::Failed(e.to_string()))?;
                let z = (to_local * was).translation.z;
                if let Some(o) = d.object_mut(id) {
                    o.transform.translation = (to_local * was).translation;
                }
                set_in(d, wall.id, id, None)?;
                if let Some(o) = d.object_mut(id) {
                    o.transform.translation.z = z;
                }
            }
            for id in whole.into_iter().skip(1) {
                d.remove_object(id);
            }
        }
        d.selection.clear();
        for wall in &walls {
            d.selection.add(wall.id);
        }
        d.selection.active = walls.first().map(|w| w.id);
        Ok(OpResult::Finished)
    }
}

/// The two ends of one wall brought together, when they come near.
fn corner_of_one(wall: &Joined, reach: f64) -> Option<(DVec2, f64)> {
    let ((p, d), (q, e)) = (wall.end(0), wall.end(1));
    let (s, t) = crossing(p, d, q, e)?;
    let near = |end: usize, by: f64| by >= -wall.spare(end) && by <= reach;
    (near(0, s) && near(1, t)).then(|| (p + d * s, s.abs() + t.abs()))
}

/// Takes out the corners that are none, where a wall goes straight on.
fn straighten(path: &mut Vec<DVec2>) {
    let mut i = 1;
    while i + 1 < path.len() {
        let (a, b) = (path[i] - path[i - 1], path[i + 1] - path[i]);
        let on =
            a.length() < 1e-6 || b.length() < 1e-6 || a.normalize().dot(b.normalize()) > 1.0 - 1e-9;
        if on {
            path.remove(i);
        } else {
            i += 1;
        }
    }
}

/// What a room or a wall measures: what flooring, paint and skirting are
/// ordered by. Square metres, cubic metres and metres, at the size it is
/// drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quantities {
    /// The floor inside the walls.
    pub floor: Option<f64>,
    /// The air in it.
    pub volume: Option<f64>,
    /// Round the inside, or along a wall.
    pub run: f64,
    /// One side of the walls, less the doors and windows.
    pub wall: f64,
    /// The doors' and windows' holes.
    pub openings: f64,
    /// The skirting along it, less the doors; none where there is none.
    pub skirting: Option<f64>,
}

pub fn quantities(doc: &Document, id: ObjectId) -> Option<Quantities> {
    let call = line_of(doc, id)?;
    let scale = doc.object(id)?.transform.scale.abs();
    let mut q = Quantities::default();
    let (height, skirting) = match call.op_id {
        "object.add_room" => {
            let p = AddRoomParams::from_map(&call.params);
            let (inner, _) = arch::offset_outline(&p.inside(), 0.0)?;
            let at = |i: usize| inner[i % inner.len()].as_dvec2() * scale.truncate();
            q.run = (0..inner.len()).map(|i| at(i).distance(at(i + 1))).sum();
            let floor = arch::signed_area(&inner) as f64 * scale.x * scale.y;
            q.floor = Some(floor);
            q.volume = Some(floor * p.height * scale.z);
            (p.height, p.skirting)
        }
        "object.add_wall" => {
            let p = super::arch::AddWallParams::from_map(&call.params);
            q.run = p
                .stretches()
                .iter()
                .flat_map(|s| {
                    let points = s.points();
                    let long = |w: &[DVec2]| ((w[1] - w[0]) * scale.truncate()).length();
                    points.windows(2).map(long).collect::<Vec<_>>()
                })
                .sum();
            (p.height, p.skirting)
        }
        _ => return None,
    };
    let mut doors = 0.0;
    for o in openings_of(doc, id) {
        let (Some((lo, hi)), Some(o)) = (hole_of(doc, o), doc.object(o)) else {
            continue;
        };
        let z = o.transform.translation.z;
        let wide = (hi.x - lo.x) * scale.x;
        let tall = (hi.z + z).min(height) - (lo.z + z).max(0.0);
        q.openings += wide * tall.max(0.0) * scale.z;
        if lo.z + z < skirting {
            doors += wide;
        }
    }
    // And those of a wall that stands against it, which go through both.
    let foot = doc.world_transform(id).translation.z;
    for other in openings_against(doc, id) {
        let Some((lo, hi)) = hole_of(doc, other) else {
            continue;
        };
        let z = doc.world_transform(other).translation.z - foot;
        let wide = hi.x - lo.x;
        let tall = (hi.z + z).min(height * scale.z) - (lo.z + z).max(0.0);
        q.openings += wide * tall.max(0.0);
        if lo.z + z < skirting * scale.z {
            doors += wide;
        }
    }
    q.skirting = (skirting > 0.0).then_some((q.run - doors).max(0.0));
    q.wall = (q.run * height * scale.z - q.openings).max(0.0);
    Some(q)
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<SetInWall>();
    registry.register::<JoinWalls>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::OperatorRegistry;
    use kreate_mesh::measure::mass_properties;
    use kreate_scene::modifier::{EvalCtx, ModifierCache};

    struct Bench(OperatorRegistry, History, Document);

    impl Bench {
        fn new() -> Self {
            let mut r = OperatorRegistry::new();
            crate::register_builtin(&mut r);
            Self(r, History::new(), Document::new())
        }
        fn try_run(&mut self, line: &str) -> Result<OpResult, OpError> {
            let call = crate::script::parse_call(&self.0, line).expect(line);
            let ctx = Context { mode: Mode::Object };
            self.1
                .dispatch(&self.0, &mut self.2, &ctx, call.op_id, &call.params)
        }
        fn run(&mut self, line: &str) -> ObjectId {
            self.try_run(line)
                .unwrap_or_else(|e| panic!("{line}: {e:?}"));
            self.2.selection.active.expect("something selected")
        }
        fn select(&mut self, ids: &[ObjectId]) {
            self.2.selection.clear();
            for id in ids {
                self.2.selection.add(*id);
                self.2.selection.active = Some(*id);
            }
        }
        /// An object's volume as it is shown, which has to be a closed solid.
        fn volume(&self, id: ObjectId) -> f64 {
            let mut cache = ModifierCache::new();
            let mesh = cache.evaluated(&self.2, id, &EvalCtx::still()).unwrap();
            assert!(!cache.boolean_failed(id), "the cut gave up");
            let m = mass_properties(&mesh, |p| p);
            assert!(m.closed, "open after the cut");
            m.volume
        }
        fn named(&self, name: &str) -> ObjectId {
            self.2
                .objects()
                .find(|(_, o)| o.name == name)
                .expect(name)
                .0
        }
        fn set(&mut self, id: ObjectId, name: &'static str, value: f64) {
            self.select(&[id]);
            let mut call = line_of(&self.2, id).unwrap();
            call.params.set(name, PropertyValue::Float(value));
            let mut p = PropertyMap::new();
            p.set(
                "call",
                PropertyValue::Text(call.params.to_script_call(call.op_id)),
            );
            let ctx = Context { mode: Mode::Object };
            self.1
                .dispatch(&self.0, &mut self.2, &ctx, "object.arch_set", &p)
                .unwrap();
        }
    }

    #[track_caller]
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-3, "{a} is not {b}");
    }

    const DOOR: f64 = 1.02 * 2.16;
    const WINDOW: f64 = 1.2 * 1.4;

    fn ends_of(b: &Bench, id: ObjectId) -> Vec<DVec2> {
        let w = standing(&b.2, id).expect("a wall");
        let mut p: Vec<DVec2> = w.middle.iter().map(|s| s.from).collect();
        p.extend(w.middle.last().map(|s| s.to));
        p
    }

    #[test]
    fn walls_that_come_near_each_other_are_one_round_the_corner() {
        let mut b = Bench::new();
        // An L with a gap at its corner, a window in one leg.
        let a = b.run("kreate.ops.object.add_wall(length=4, thickness=0.2, height=2.6)");
        b.run("kreate.ops.object.add_window(in_wall=True, width=1, location=(-1, 0, 0))");
        let window = b.2.selection.active.unwrap();
        let there = b.2.world_transform(window).translation;
        let c = b.run(
            "kreate.ops.object.add_wall(length=3, thickness=0.2, height=2.6, \
             location=(2.3, 1.8, 0), rotation=(0, 0, 90deg))",
        );
        b.select(&[a, c]);
        b.run("kreate.ops.object.join_walls()");
        let walls: Vec<ObjectId> =
            b.2.objects()
                .filter(|(_, o)| kreate_scene::modifier::is_wall(o))
                .map(|(id, _)| id)
                .collect();
        assert_eq!(walls.len(), 1, "one wall now");
        let p = ends_of(&b, walls[0]);
        assert_eq!(p.len(), 3, "{p:?}");
        assert!(
            p.iter().any(|p| p.distance(DVec2::new(2.3, 0.0)) < 1e-6),
            "{p:?}"
        );
        let now = b.2.world_transform(window).translation;
        assert!(
            now.distance(there) < 1e-6,
            "the window stays: {there} {now}"
        );
        // Its legs with their corner once, less the window.
        let legs = (4.3 + 0.1) * 0.2 + (3.3 - 0.1) * 0.2;
        let hole = 1.0 * 1.4 * 0.2;
        near(b.volume(walls[0]), legs * 2.6 - hole);
    }

    #[test]
    fn a_wall_that_ends_at_the_side_of_another_goes_up_to_it() {
        let mut b = Bench::new();
        let a = b.run("kreate.ops.object.add_wall(length=6, thickness=0.3)");
        let c = b.run(
            "kreate.ops.object.add_wall(length=2, thickness=0.1, location=(0.5, 1.4, 0), \
             rotation=(0, 0, 90deg))",
        );
        b.select(&[a, c]);
        b.run("kreate.ops.object.join_walls()");
        let p = ends_of(&b, c);
        let low = p.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let high = p.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        near(low, 0.15);
        near(high, 2.4);
        near(ends_of(&b, a)[0].x, -3.0);
        // Too far off to be meant.
        let far = b.run("kreate.ops.object.add_wall(length=2, location=(0, 9, 0))");
        b.select(&[a, far]);
        let r = b.try_run("kreate.ops.object.join_walls()");
        assert!(!matches!(r, Ok(OpResult::Finished)), "{r:?}");
    }

    #[test]
    fn a_floor_opens_over_the_stairs_that_come_up_to_it() {
        let mut b = Bench::new();
        let floor = b.run(
            "kreate.ops.object.add_slab(width=6, length=5, thickness=0.2, location=(0, 0, 2.8))",
        );
        let whole = b.volume(floor);
        near(whole, 6.0 * 5.0 * 0.2);
        let stairs = b.run(
            "kreate.ops.object.add_stairs(shape='straight', width=1, height=3, length=4, \
             steps=16, location=(0, 0, 0))",
        );
        let open = b.volume(floor);
        // As wide as the stairs, and as long as a head needs, not all of it.
        let hole = (whole - open) / 0.2;
        assert!(hole > 2.0 && hole < 4.4, "{hole} m2");
        // Stairs to somewhere else leave it alone.
        b.set(stairs, "height", 2.0);
        near(b.volume(floor), whole);
        b.set(stairs, "height", 3.0);
        near(b.volume(floor), open);
        b.select(&[stairs]);
        b.try_run("kreate.ops.object.delete()").unwrap();
        near(b.volume(floor), whole);
    }

    /// A number of an element's line, in metres.
    fn has(b: &Bench, id: ObjectId, name: &str) -> f64 {
        number(&line_of(&b.2, id).unwrap(), name, f64::NAN)
    }

    #[test]
    fn a_room_follows_the_parameters_that_hold_it() {
        let mut b = Bench::new();
        b.2.design.length_unit = kreate_scene::design::LengthUnit::Millimetres;
        let set = |b: &mut Bench, name: &str, to: &str| {
            b.try_run(&format!(
                "kreate.ops.design.parameter_set(name='{name}', expression='{to}')"
            ))
        };
        let bind = |b: &mut Bench, of: &str, parameter: &str, to: &str| {
            b.try_run(&format!(
                "kreate.ops.design.bind(kind='element', object='{of}', \
                 parameter='{parameter}', expression='{to}')"
            ))
        };
        let failed = |r: Result<OpResult, OpError>| match r {
            Err(OpError::Failed(why)) => why,
            other => panic!("{other:?}"),
        };
        let room = b.run(
            "kreate.ops.object.add_room(width=4, length=3, height=2.5, thickness=0.2, \
             skirting=0, ceiling=True)",
        );
        let called = b.2.object(room).unwrap().name.clone();
        let door = b.run("kreate.ops.object.add_door(in_wall=True, location=(0.5, -1.5, 0))");
        let floor = b.named("Floor");
        set(&mut b, "span", "5000").unwrap();
        bind(&mut b, &called, "width", "span").unwrap();
        bind(&mut b, &called, "height", "span / 2 + 200").unwrap();
        near(has(&b, room, "width"), 5.0);
        near(has(&b, room, "height"), 2.7);
        // Its door is where it was in it and still cuts, and its floor and
        // ceiling go under and over all of it.
        assert_eq!(b.2.object(door).unwrap().parent, Some(room));
        let ring = 5.4 * 3.4 - 5.0 * 3.0;
        near(b.volume(room), ring * 2.7 - DOOR * 0.2);
        near(b.volume(floor), 5.4 * 3.4 * 0.2);
        let over =
            b.2.object(b.named("Ceiling"))
                .unwrap()
                .transform
                .translation
                .z;
        near(over, 2.9);

        // Changed by hand it is as the parameters have it again.
        b.set(room, "width", 9.0);
        near(has(&b, room, "width"), 5.0);
        b.set(room, "length", 3.5);
        near(has(&b, room, "length"), 3.5);

        // What it cannot be is said, and nothing is changed.
        let why = failed(set(&mut b, "span", "-100"));
        assert!(why.contains(&called) && why.contains("-100 mm"), "{why}");
        assert_eq!(b.2.design.parameters[0].expression, "5000");
        near(has(&b, room, "width"), 5.0);
        let why = failed(bind(&mut b, &called, "skirting board", "20"));
        assert!(why.contains("skirting,"), "{why}");
        let why = failed(bind(&mut b, &called, "layers", "20"));
        assert!(!why.contains("layers,"), "{why}");
        assert_eq!(b.2.design.bindings.len(), 2);

        // A copy is held as it is, and one let go stays as it was.
        b.select(&[room]);
        let copy = b.run("kreate.ops.object.duplicate()");
        set(&mut b, "span", "6000").unwrap();
        near(has(&b, room, "width"), 6.0);
        near(has(&b, copy, "width"), 6.0);
        b.try_run(&format!(
            "kreate.ops.design.unbind(kind='element', object='{called}', parameter='width')"
        ))
        .unwrap();
        set(&mut b, "span", "5500").unwrap();
        near(has(&b, room, "width"), 6.0);
        near(has(&b, room, "height"), 2.95);
        near(has(&b, copy, "width"), 5.5);
    }

    /// The stairs' steps are counted, a roof's pitch is in degrees, and each
    /// make of the design has its own.
    #[test]
    fn elements_follow_the_makes_of_the_design() {
        let mut b = Bench::new();
        b.2.design.length_unit = kreate_scene::design::LengthUnit::Millimetres;
        let stairs = b.run("kreate.ops.object.add_stairs(height=3, steps=16)");
        let railing = b.run("kreate.ops.object.add_railing(length=2)");
        for (name, to) in [("storey", "3000"), ("riser", "180")] {
            b.try_run(&format!(
                "kreate.ops.design.parameter_set(name='{name}', expression='{to}')"
            ))
            .unwrap();
        }
        let (of, on) = (
            b.2.object(stairs).unwrap().name.clone(),
            b.2.object(railing).unwrap().name.clone(),
        );
        for line in [
            format!("object='{of}', parameter='height', expression='storey'"),
            format!("object='{of}', parameter='steps', expression='storey / riser'"),
            format!("object='{on}', parameter='length', expression='storey'"),
        ] {
            b.try_run(&format!("kreate.ops.design.bind(kind='element', {line})"))
                .unwrap();
        }
        near(has(&b, stairs, "steps"), 17.0);
        near(has(&b, railing, "length"), 3.0);
        for line in [
            "design.config_add(name='Low')",
            "design.config_add(name='High')",
            "design.config_set(name='High', parameter='storey', value='3600')",
        ] {
            b.try_run(&format!("kreate.ops.{line}")).unwrap();
        }
        near(has(&b, stairs, "height"), 3.6);
        near(has(&b, stairs, "steps"), 20.0);
        b.try_run("kreate.ops.design.config_use(name='Low')")
            .unwrap();
        near(has(&b, stairs, "height"), 3.0);
        near(has(&b, stairs, "steps"), 17.0);
        near(has(&b, railing, "length"), 3.0);
    }

    #[test]
    fn a_door_added_to_a_selected_wall_opens_it() {
        let mut b = Bench::new();
        let wall = b.run("kreate.ops.object.add_wall()");
        near(b.volume(wall), 4.0 * 2.7 * 0.2);
        let door = b.run("kreate.ops.object.add_door(in_wall=True)");
        near(b.volume(wall), (4.0 * 2.7 - DOOR) * 0.2);
        // Moved along it, the hole goes along; moved out, the wall closes.
        b.2.object_mut(door).unwrap().transform.translation.x = 1.0;
        near(b.volume(wall), (4.0 * 2.7 - DOOR) * 0.2);
        b.2.object_mut(door).unwrap().transform.translation.y = 3.0;
        near(b.volume(wall), 4.0 * 2.7 * 0.2);
        b.2.object_mut(door).unwrap().transform.translation.y = 0.0;
        // Made wider it cuts wider, and deleted it leaves the wall whole.
        b.set(door, "width", 1.2);
        near(b.volume(wall), (4.0 * 2.7 - 1.32 * 2.16) * 0.2);
        b.select(&[door]);
        b.try_run("kreate.ops.object.delete()").unwrap();
        near(b.volume(wall), 4.0 * 2.7 * 0.2);
        // One not asked for is where it was put, and cuts nothing.
        b.select(&[wall]);
        let loose = b.run("kreate.ops.object.add_door(location=(0, 5, 0))");
        assert_eq!(b.2.object(loose).unwrap().parent, None);
    }

    #[test]
    fn openings_do_not_land_on_one_another() {
        let mut b = Bench::new();
        let wall = b.run("kreate.ops.object.add_wall(length=6)");
        b.run("kreate.ops.object.add_door(in_wall=True)");
        // The door is active now: the window goes in the same wall.
        let window = b.run("kreate.ops.object.add_window(in_wall=True)");
        assert_eq!(b.2.object(window).unwrap().parent, Some(wall));
        near(b.volume(wall), (6.0 * 2.7 - DOOR - WINDOW) * 0.2);
        let q = quantities(&b.2, wall).unwrap();
        near(q.openings, DOOR + WINDOW);
        near(q.wall, 6.0 * 2.7 - DOOR - WINDOW);
    }

    #[test]
    fn a_turned_and_moved_wall_is_cut_the_same() {
        let mut b = Bench::new();
        let wall = b.run("kreate.ops.object.add_wall(location=(3, 2, 1), rotation=(0, 0, 0.7))");
        b.run("kreate.ops.object.add_window(location=(3.3, 2.3, 0), in_wall=True)");
        near(b.volume(wall), (4.0 * 2.7 - WINDOW) * 0.2);
    }

    #[test]
    fn a_room_is_measured_inside_and_has_a_floor() {
        let mut b = Bench::new();
        let room = b.run(
            "kreate.ops.object.add_room(width=4, length=5, height=2.5, thickness=0.2, \
             skirting=0, ceiling=True)",
        );
        near(b.volume(room), (4.4 * 5.4 - 4.0 * 5.0) * 2.5);
        near(b.volume(b.named("Floor")), 4.4 * 5.4 * 0.2);
        near(b.volume(b.named("Ceiling")), 4.4 * 5.4 * 0.2);
        let (lo, _) = b.2.object_world_bounds(b.named("Ceiling")).unwrap();
        near(lo.z, 2.5);
        let q = quantities(&b.2, room).unwrap();
        near(q.floor.unwrap(), 20.0);
        near(q.volume.unwrap(), 50.0);
        near(q.run, 18.0);
        near(q.wall, 45.0);
    }

    #[test]
    fn a_rooms_doors_cut_only_the_wall_they_are_in_and_follow_it() {
        let mut b = Bench::new();
        let room = b.run(
            "kreate.ops.object.add_room(width=4, length=5, height=2.5, thickness=0.2, skirting=0)",
        );
        let door = b.run("kreate.ops.object.add_door(location=(1.9, 1, 0), in_wall=True)");
        let whole = |w: f64, l: f64, t: f64| ((w + 2.0 * t) * (l + 2.0 * t) - w * l) * 2.5;
        near(b.volume(room), whole(4.0, 5.0, 0.2) - DOOR * 0.2);
        let at = |b: &Bench| b.2.object(door).unwrap().transform.translation;
        near(at(&b).x, 2.1);
        near(at(&b).y, 1.0);
        // The room made wider, its right wall moves and the door with it.
        b.set(room, "width", 6.0);
        near(at(&b).x, 3.1);
        near(b.volume(room), whole(6.0, 5.0, 0.2) - DOOR * 0.2);
        near(b.volume(b.named("Floor")), 6.4 * 5.4 * 0.2);
        // Thicker walls, a deeper frame.
        b.set(room, "thickness", 0.3);
        let (lo, hi) = hole_of(&b.2, door).unwrap();
        near(hi.y - lo.y, 0.3);
        near(b.volume(room), whole(6.0, 5.0, 0.3) - DOOR * 0.3);
        // Undone, the room, its floor and its door go back together.
        assert!(b.1.undo(&mut b.2));
        assert!(b.1.undo(&mut b.2));
        near(at(&b).x, 2.1);
        near(b.volume(room), whole(4.0, 5.0, 0.2) - DOOR * 0.2);
    }

    /// A room's floor and ceiling, and the doors and windows set in it, are
    /// under it in the outliner and nowhere else.
    /// Two rooms side by side, each with walls of its own: a door set in one
    /// of them goes through the other's too, and only where they meet.
    #[test]
    fn a_door_between_two_rooms_goes_through_both_walls() {
        let mut b = Bench::new();
        let room = "kreate.ops.object.add_room(width=4, length=3, height=2.5, thickness=0.2, skirting=0, cornice=0, floor=False, ceiling=False";
        let first = b.run(&format!("{room}, location=(0, 0, 0))"));
        let whole = b.volume(first);
        // Its wall against the first one's: 4 m inside and two walls apart.
        let second = b.run(&format!("{room}, location=(4.4, 0, 0))"));
        near(b.volume(second), whole);
        b.select(&[first]);
        let door = b.run("kreate.ops.object.add_door(in_wall=True, location=(2.1, 0, 0))");
        assert_eq!(b.2.object(door).unwrap().parent, Some(first));
        let cut = DOOR * 0.2;
        near(b.volume(first), whole - cut);
        near(b.volume(second), whole - cut);
        near(quantities(&b.2, second).unwrap().openings, DOOR);
        // Nothing was put on the second to do it.
        assert!(b.2.object(second).unwrap().modifiers.is_empty());
        // Taken half a metre away it is whole again; turned round, it is met
        // by its other side.
        b.2.object_mut(second).unwrap().transform.translation.x = 4.9;
        near(b.volume(second), whole);
        b.2.object_mut(second).unwrap().transform.translation.x = 4.4;
        b.2.object_mut(second).unwrap().transform.rotation =
            DQuat::from_rotation_z(std::f64::consts::PI);
        near(b.volume(second), whole - cut);
        // One wall for both, each room's own standing in the same place.
        b.2.object_mut(second).unwrap().transform.translation.x = 4.2;
        near(b.volume(second), whole - cut);
        // Half of the door's way.
        b.2.object_mut(second).unwrap().transform.translation.y = 1.7;
        assert!(b.volume(second) < whole - cut * 0.3);
        // A third room behind the second is not opened: its walls are away.
        let third = b.run(&format!("{room}, location=(8.8, 0, 0))"));
        near(b.volume(third), whole);
        // Hidden with its room, the door opens nothing.
        b.2.object_mut(second).unwrap().transform.translation.y = 0.0;
        b.2.object_mut(first).unwrap().visible = false;
        b.2.object_mut(door).unwrap().visible = false;
        near(b.volume(second), whole);
    }

    #[test]
    fn a_rooms_parts_are_listed_once() {
        let mut b = Bench::new();
        let room = b.run("kreate.ops.object.add_room(width=4, length=5, ceiling=True)");
        b.run("kreate.ops.object.add_door(location=(1.9, 1, 0), in_wall=True)");
        b.run("kreate.ops.object.add_window(location=(-1.9, 1, 0), in_wall=True)");
        let listed = b.2.hierarchy();
        assert_eq!(listed.len(), b.2.object_count());
        assert_eq!(listed[0], (room, 0));
        assert!(listed[1..].iter().all(|(_, depth)| *depth == 1));
    }

    #[test]
    fn a_room_of_any_outline() {
        let mut b = Bench::new();
        // An L, given clockwise.
        let room = b.run(
            "kreate.ops.object.add_room(height=2, thickness=0.1, skirting=0, \
             outline=[0, 0, 0, 4, 2, 4, 2, 2, 5, 2, 5, 0])",
        );
        let q = quantities(&b.2, room).unwrap();
        near(q.floor.unwrap(), 14.0);
        near(q.run, 18.0);
        // Five corners out and one in: four more than none.
        near(b.volume(room), (18.0 * 0.1 + 4.0 * 0.01) * 2.0);
        b.run("kreate.ops.object.add_window(location=(3.5, 2.5, 0), in_wall=True)");
        near(b.volume(room), (18.0 * 0.1 + 0.04) * 2.0 - 1.2 * 1.1 * 0.1);
        for bad in ["0, 0, 1, 0", "0, 0, 1, 0, 2, 0"] {
            let line = format!("kreate.ops.object.add_room(outline=[{bad}])");
            assert!(b.try_run(&line).is_err(), "{bad}");
        }
    }

    /// A room's skirting stops at its doors: nothing of it is left in the hole,
    /// and as much is to be cut as there is wall between them.
    #[test]
    fn a_skirting_stops_at_the_doors() {
        let mut b = Bench::new();
        let room = b.run("kreate.ops.object.add_room(width=4, length=5, skirting=0.1)");
        let whole = b.volume(room);
        near(quantities(&b.2, room).unwrap().skirting.unwrap(), 18.0);
        b.run("kreate.ops.object.add_door(location=(0, -2.5, 0), in_wall=True)");
        let foot = |b: &Bench| {
            let mut cache = ModifierCache::new();
            let mesh = cache.evaluated(&b.2, room, &EvalCtx::still()).unwrap();
            let in_hole = |p: &&kreate_math::Vec3| p.x.abs() < 0.5 && p.y < -2.4 && p.z < 1.0;
            mesh.positions().iter().filter(in_hole).count()
        };
        assert_eq!(foot(&b), 0);
        assert!(b.volume(room) < whole - DOOR * 0.15);
        b.select(&[room]);
        b.run("kreate.ops.object.add_window(location=(2, 0, 0), in_wall=True)");
        let q = quantities(&b.2, room).unwrap();
        near(q.skirting.unwrap(), 18.0 - 1.02);
        near(q.openings, DOOR + WINDOW);
        b.set(room, "skirting", 0.0);
        assert_eq!(quantities(&b.2, room).unwrap().skirting, None);
    }

    #[test]
    fn doors_already_standing_are_set_in_the_nearest_wall() {
        let mut b = Bench::new();
        let far = b.run("kreate.ops.object.add_wall(location=(0, 9, 0))");
        let wall = b.run("kreate.ops.object.add_wall()");
        let door = b.run("kreate.ops.object.add_door(location=(0.5, 0.4, 0))");
        b.run("kreate.ops.object.set_in_wall()");
        assert_eq!(b.2.object(door).unwrap().parent, Some(wall));
        near(b.volume(wall), (4.0 * 2.7 - DOOR) * 0.2);
        // Set in another, the first is whole again.
        b.select(&[door, far]);
        b.run("kreate.ops.object.set_in_wall()");
        near(b.volume(wall), 4.0 * 2.7 * 0.2);
        near(b.volume(far), (4.0 * 2.7 - DOOR) * 0.2);
    }
}
