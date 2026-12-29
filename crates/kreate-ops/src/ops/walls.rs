//! Rooms, and the doors and windows set in walls.
//!
//! A door or a window belongs to its wall by hanging from it, and the wall is
//! opened for whatever hangs from it (`ModifierKind::Openings`): moved,
//! resized, copied or deleted, its hole follows, with nothing hidden in the
//! document to keep in step.

use kreate_math::{DQuat, DVec2, DVec3, Vec2};
use kreate_mesh::arch;
use kreate_reflect::{OpParams as _, PropertyMap, PropertyValue};
use kreate_scene::document::MaterialId;
use kreate_scene::modifier::{is_opening, ModifierInstance, ModifierKind};
use kreate_scene::{DocMut, Document, ObjectId};

use super::arch::{
    build_line, floorboards, generator_line, made, material, painted, place, read_line, rebuild,
    render, satin, sizes, Built, Look,
};
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::script::Call;
use crate::OpParams;

/// How near two openings may stand to one another, and to a wall's end.
const MARGIN: f64 = 0.05;

/// One straight stretch of a wall, along its middle, in the wall's own space.
/// Its front — the outside, in a room — is to the right of its direction.
#[derive(Clone, Copy, Debug)]
struct Run {
    from: DVec2,
    along: DVec2,
    length: f64,
}

impl Run {
    fn between(a: DVec2, b: DVec2) -> Self {
        Self {
            from: a,
            along: (b - a).normalize_or(DVec2::X),
            length: a.distance(b),
        }
    }

    /// How far along it a point is, and how far off.
    fn locate(&self, p: DVec2) -> (f64, f64) {
        let x = (p - self.from).dot(self.along);
        let on = self.from + self.along * x.clamp(0.0, self.length);
        (x, on.distance(p))
    }
}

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

fn number(call: &Call, name: &str, otherwise: f64) -> f64 {
    call.params
        .get(name)
        .and_then(PropertyValue::as_float)
        .unwrap_or(otherwise)
}

/// The line that made an object, read back.
fn line_of(doc: &Document, id: ObjectId) -> Option<Call> {
    read_line(doc.object(id)?.generator.as_deref()?).ok()
}

/// A wall's stretches and thickness, or `None` for what is not a wall.
fn runs_of(call: &Call) -> Option<(Vec<Run>, f64)> {
    match call.op_id {
        "object.add_wall" => {
            let p = super::arch::AddWallParams::from_map(&call.params);
            let half = DVec2::new(p.length * 0.5, 0.0);
            Some((vec![Run::between(-half, half)], p.thickness))
        }
        "object.add_room" => {
            let p = AddRoomParams::from_map(&call.params);
            let (inner, _) = arch::offset_outline(&p.inside(), 0.0)?;
            let n = inner.len();
            let runs = (0..n)
                .map(|i| {
                    let (a, b) = (inner[i].as_dvec2(), inner[(i + 1) % n].as_dvec2());
                    let mut run = Run::between(a, b);
                    run.from += DVec2::new(run.along.y, -run.along.x) * p.thickness * 0.5;
                    run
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
fn openings_of(doc: &Document, wall: ObjectId) -> Vec<ObjectId> {
    doc.objects()
        .filter(|(_, o)| o.parent == Some(wall) && is_opening(o))
        .map(|(id, _)| id)
        .collect()
}

/// An opening's hole, as wide and high as its frame shows it.
fn hole_of(doc: &Document, id: ObjectId) -> Option<(DVec3, DVec3)> {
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
            .filter(|(_, r)| r.length >= half * 2.0)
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
    let x = free_place(x, half, run.length, &taken);

    // Its frame as deep as the wall is thick.
    if let Some(mut call) = line_of(d, id) {
        if (number(&call, "depth", 0.0) - thickness).abs() > 1e-6 {
            call.params.set("depth", PropertyValue::Float(thickness));
            rebuild(d, id, &call)?;
        }
    }
    let foot = run.from + run.along * x;
    d.hang_from(id, wall).map_err(|e| not(&e.to_string()))?;
    let o = d.object_mut(id).ok_or_else(|| not("it is gone"))?;
    o.transform.translation = foot.extend(0.0);
    o.transform.rotation = DQuat::from_rotation_z(run.along.y.atan2(run.along.x));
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
            (off < thickness).then_some((id, index, x - runs[index].length * 0.5))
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
        let x = runs[index].length * 0.5 + off_middle;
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
    fn inside(&self) -> Vec<Vec2> {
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
        let (height, thickness) = (self.height as f32, self.thickness as f32);
        let mesh = arch::room(&self.inside(), height, thickness, trim)
            .ok_or_else(|| OpError::Failed("that outline has no inside".into()))?;
        made(
            "Room",
            mesh,
            &[
                (arch::ROOM_SLOTS[0], painted),
                (arch::ROOM_SLOTS[1], render),
                (arch::ROOM_SLOTS[2], satin),
            ],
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
            q.run = p.length * scale.x;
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
    q.skirting = (skirting > 0.0).then_some((q.run - doors).max(0.0));
    q.wall = (q.run * height * scale.z - q.openings).max(0.0);
    Some(q)
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<SetInWall>();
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
