//! Lamps by what they are for: a bulb off the shelf, a studio round a thing, a
//! ceiling of panels for so many lux, a highlight where it is wanted.
//!
//! A light has a place, a turn, a size and an amount, and each could be set by
//! hand. What a person has in mind is none of those: "a 60 watt bulb", "a rim
//! light", "the reflection of that softbox on this edge". These say it so.

use std::f64::consts::PI;

use kreate_math::{DQuat, DVec3};
use kreate_reflect::PropertyMap;
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::fixtures::{fixture, Fixture, FIXTURES};
use kreate_scene::{
    AreaShape, Background, DocMut, Document, Fog, Light, LightId, LightKind, LightLinks, ObjectId,
    Reach, Sky, Uid, World,
};

use super::look_at::aimed;
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddFixture>();
    registry.register::<UseFixture>();
    registry.register::<SetPower>();
    registry.register::<Aim>();
    registry.register::<Setup>();
    registry.register::<FillRoom>();
    registry.register::<Link>();
    registry.register::<SetPicture>();
    registry.register::<SetPattern>();
    registry.register::<SetGroup>();
    registry.register::<Mix>();
    registry.register::<SetSky>();
    registry.register::<SetFog>();
}

fn failed<T>(why: impl Into<String>) -> Result<T, OpError> {
    Err(OpError::Failed(why.into()))
}

/// The lamps selected, the active one first.
fn lamps(d: &Document) -> Vec<(ObjectId, LightId)> {
    let light = |id: ObjectId| match d.object(id).filter(|o| o.linkage.is_editable())?.data {
        ObjectData::Light(l) => Some((id, l)),
        _ => None,
    };
    let active = d.selection.active;
    let rest = d.selection.objects.iter().copied();
    let rest = rest.filter(|id| Some(*id) != active);
    active.into_iter().chain(rest).filter_map(light).collect()
}

/// Their bulbs, each once: lamps with one bulb between them share it.
fn bulbs(d: &Document) -> Vec<LightId> {
    let mut out: Vec<LightId> = Vec::new();
    for (_, light) in lamps(d) {
        if !out.contains(&light) {
            out.push(light);
        }
    }
    out
}

fn any_lamp(doc: &Document) -> bool {
    !lamps(doc).is_empty()
}

fn on_the_shelf(what: &str) -> Result<&'static Fixture, OpError> {
    fixture(what).ok_or_else(|| {
        let ids = || FIXTURES.iter().map(|f| f.id);
        let near = crate::script::did_you_mean(what, ids());
        let all: Vec<&str> = ids().collect();
        OpError::Failed(format!(
            "no fixture called {what:?}{near}; there are {}",
            all.join(", ")
        ))
    })
}

/// Puts a lamp in the document, shining from `at` toward `to`.
fn hang(d: &mut Document, light: LightId, name: &str, at: DVec3, to: DVec3) -> ObjectId {
    let mut o = Object::new(d.unique_object_name(name), ObjectData::Light(light));
    o.transform.translation = at;
    if to.distance(at) > 1e-9 {
        o.transform.rotation = aimed(at, to);
    }
    d.add_object(o)
}

/// Puts an object that is there at a place in the world, turned so.
fn move_to(d: &mut Document, id: ObjectId, at: DVec3, turn: DQuat) {
    let above = d.above(id);
    let frame = above.to_scale_rotation_translation().1;
    if let Some(o) = d.object_mut(id) {
        o.transform.translation = above.inverse().transform_point3(at);
        o.transform.rotation = (frame.inverse() * turn).normalize();
    }
}

fn finite(numbers: &[f64]) -> Result<(), OpError> {
    match numbers.iter().all(|n| n.is_finite()) {
        true => Ok(()),
        false => failed("a place is three finite numbers"),
    }
}

/// A place that need not be told: three numbers, or none.
fn place(numbers: &[f64], what: &str) -> Result<Option<DVec3>, OpError> {
    finite(numbers)?;
    match numbers {
        [] => Ok(None),
        [x, y, z] => Ok(Some(DVec3::new(*x, *y, *z))),
        _ => failed(format!("{what} is three numbers: {what}=(x, y, z)")),
    }
}

// --- off the shelf -------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddFixtureParams {
    /// Which lamp: `bulb_60w`, `downlight`, `led_panel_60`, `softbox_90`,
    /// `sun_noon`. One that is not there is answered with all that are.
    pub fixture: String,
    /// What to call it; empty is its name on the shelf.
    pub name: String,
    /// Where it hangs: x, y, z. Left out, it is over the middle of all that
    /// shows, out of its way.
    #[param(unit = "length")]
    pub location: Vec<f64>,
    /// The place it shines at: x, y, z. Left out, it shines straight down.
    #[param(unit = "length")]
    pub target: Vec<f64>,
}

impl Default for AddFixtureParams {
    fn default() -> Self {
        Self {
            fixture: "bulb_60w".into(),
            name: String::new(),
            location: Vec::new(),
            target: Vec::new(),
        }
    }
}

/// Where a lamp somebody adds is hung: over the middle of all that shows, out
/// of its way; as high as a ceiling lamp where there is nothing yet.
fn over(doc: &Document) -> DVec3 {
    let boxes = (doc.objects())
        .filter(|(id, _)| doc.is_shown(*id))
        .filter_map(|(id, _)| doc.object_world_bounds(id));
    match boxes.reduce(super::look_at::both) {
        Some((lo, hi)) => {
            let far = ((hi - lo).length() * 0.35).clamp(0.2, 3.0);
            ((lo + hi) * 0.5).with_z(hi.z + far)
        }
        None => DVec3::new(0.0, 0.0, 2.4),
    }
}

/// Adds a lamp as one is bought, with its size, its lumens and its colour.
pub struct AddFixture;

impl Operator for AddFixture {
    type Params = AddFixtureParams;

    fn id() -> &'static str {
        "light.add_fixture"
    }
    fn label() -> &'static str {
        "Add Light Fixture"
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let it = on_the_shelf(&params.fixture)?;
        let at = place(&params.location, "location")?;
        let at = at.unwrap_or_else(|| over(doc.document_mut()));
        let to = place(&params.target, "target")?.unwrap_or(at - DVec3::Z);
        let name = match params.name.trim() {
            "" => it.name,
            name => name,
        };
        let d = doc.document_mut();
        let mut light = it.light();
        light.name = name.to_string();
        let light = d.add_light(light);
        let id = hang(d, light, name, at, to);
        d.selection.clear();
        d.selection.add(id);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct UseFixtureParams {
    /// Which lamp: see `light.add_fixture`.
    pub fixture: String,
}

/// Puts another lamp where the selected ones are.
pub struct UseFixture;

impl Operator for UseFixture {
    type Params = UseFixtureParams;

    fn id() -> &'static str {
        "light.use_fixture"
    }
    fn label() -> &'static str {
        "Change Light Fixture"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_lamp(doc)
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let it = on_the_shelf(&params.fixture)?;
        let d = doc.document_mut();
        for light in bulbs(d) {
            if let Some(light) = d.light_mut(light) {
                it.put_in(light);
            }
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetPowerParams {
    /// How much light the lamps give off, each of them: what is on the box. A
    /// sun's is in lux, where it lands.
    #[param(min = 0.0, soft_max = 20_000.0)]
    pub lumens: f64,
    /// Which lamps, by name, several with commas between them. Empty is those
    /// selected.
    pub lights: String,
}

impl Default for SetPowerParams {
    fn default() -> Self {
        Self {
            lumens: 800.0,
            lights: String::new(),
        }
    }
}

/// The bulbs of the lamps that `names` calls, each once; of those selected
/// where it calls none.
fn bulbs_of(d: &Document, names: &str) -> Result<Vec<LightId>, OpError> {
    if names.trim().is_empty() {
        return Ok(bulbs(d));
    }
    let mut out: Vec<LightId> = Vec::new();
    for id in super::look_at::meant(d, names).map_err(OpError::Failed)? {
        match d.object(id).map(|o| &o.data) {
            Some(ObjectData::Light(l)) if !out.contains(l) => out.push(*l),
            _ => {}
        }
    }
    match out.is_empty() {
        true => failed(format!("{names:?} is no lamp")),
        false => Ok(out),
    }
}

/// Sets how bright lamps are by the light they give off altogether.
pub struct SetPower;

impl Operator for SetPower {
    type Params = SetPowerParams;

    fn id() -> &'static str {
        "light.set_power"
    }
    fn label() -> &'static str {
        "Set Lumens"
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        finite(&[params.lumens])?;
        let d = doc.document_mut();
        let of = bulbs_of(d, &params.lights)?;
        if of.is_empty() {
            return failed("which lamps? select them, or name them as lights");
        }
        for light in of {
            if let Some(light) = d.light_mut(light) {
                if !light.set_lumens(params.lumens) {
                    light.intensity = params.lumens.max(0.0) / light.exposure.exp2();
                }
            }
        }
        Ok(OpResult::Finished)
    }
}

// --- aimed by where it shows ------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AimParams {
    /// What to do at `at`: have the lamp's reflection there, as it is seen
    /// from `eye`; light it square on; light it along its edge from behind;
    /// or have the shadow of `at` fall on `shadow`.
    #[param(variants("reflection", "light", "rim", "shadow"))]
    pub mode: u32,
    /// A place on a surface, and the way the surface faces there.
    #[param(unit = "length")]
    pub at: [f64; 3],
    pub normal: [f64; 3],
    /// Where it is looked at from.
    #[param(unit = "length")]
    pub eye: [f64; 3],
    /// Where the shadow is to fall, for that.
    #[param(unit = "length")]
    pub shadow: [f64; 3],
    /// How far from `at` to put the lamp. Nought is as far as it is.
    #[param(min = 0.0, soft_max = 10.0, unit = "length")]
    pub distance: f64,
}

impl Default for AimParams {
    fn default() -> Self {
        Self {
            mode: 0,
            at: [0.0; 3],
            normal: [0.0, 0.0, 1.0],
            eye: [0.0, -10.0, 5.0],
            shadow: [0.0; 3],
            distance: 0.0,
        }
    }
}

impl AimParams {
    /// The way from the place to the lamp.
    fn way(&self) -> Option<DVec3> {
        let at = DVec3::from_array(self.at);
        let normal = DVec3::from_array(self.normal).try_normalize()?;
        let look = (at - DVec3::from_array(self.eye)).try_normalize()?;
        // Seen from its back a sheet is that way round.
        let normal = match normal.dot(look) > 0.0 {
            true => -normal,
            false => normal,
        };
        match self.mode {
            0 => Some(look - normal * (2.0 * look.dot(normal))),
            1 => Some(normal),
            // From behind, and so little over the surface that it is only
            // brushed: what catches it is the edge.
            2 => (look - normal * look.dot(normal) + normal * 0.35).try_normalize(),
            _ => (at - DVec3::from_array(self.shadow)).try_normalize(),
        }
    }
}

/// Puts the active lamp where it does something at a place clicked on: shows
/// there as a reflection, lights it, brushes it from behind, or throws its
/// shadow somewhere.
pub struct Aim;

impl Operator for Aim {
    type Params = AimParams;

    fn id() -> &'static str {
        "light.aim"
    }
    fn label() -> &'static str {
        "Aim Light"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_lamp(doc)
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let p = params;
        for place in [p.at, p.normal, p.eye, p.shadow] {
            finite(&place)?;
        }
        finite(&[p.distance])?;
        let Some(way) = p.way() else {
            return failed("that is no direction to light from");
        };
        let d = doc.document_mut();
        let Some((id, light)) = lamps(d).first().copied() else {
            return Ok(OpResult::Cancelled);
        };
        let at = DVec3::from_array(p.at);
        let now = d.world_transform(id).translation;
        let far = match p.distance > 0.0 {
            true => p.distance,
            false => now.distance(at).max(0.05),
        };
        // A sun is everywhere: it is only turned, and its sign stays by it.
        let parallel = d
            .light(light)
            .is_some_and(|l| matches!(l.kind, LightKind::Sun { .. }));
        let from = at + way * far;
        let turn = aimed(from, at);
        move_to(d, id, if parallel { now } else { from }, turn);
        Ok(OpResult::Finished)
    }
}

// --- a studio round something -------------------------------------------------------

/// One lamp of a setup. Angles are degrees: round from the front, to the left
/// of who looks; and up. Sizes and distances are in the subject's own radius.
struct Lamp {
    name: &'static str,
    round: f64,
    up: f64,
    far: f64,
    size: (f64, f64),
    disc: bool,
    /// Its grid, in degrees from side to side.
    spread: f64,
    /// The light it puts on the subject, for one of the key's.
    part: f64,
    kelvin: f64,
}

const fn soft(
    name: &'static str,
    (round, up): (f64, f64),
    far: f64,
    size: (f64, f64),
    part: f64,
) -> Lamp {
    Lamp {
        name,
        round,
        up,
        far,
        size,
        disc: false,
        spread: 180.0,
        part,
        kelvin: 5600.0,
    }
}

const fn grid(lamp: Lamp, spread: f64) -> Lamp {
    Lamp { spread, ..lamp }
}

const fn round(lamp: Lamp) -> Lamp {
    Lamp { disc: true, ..lamp }
}

const fn warm(lamp: Lamp, kelvin: f64) -> Lamp {
    Lamp { kelvin, ..lamp }
}

/// The setups, by what a script calls them. In the order of the parameter's.
const SETUPS: &[(&str, &[Lamp])] = &[
    (
        "Three Point",
        &[
            soft("Key", (45.0, 35.0), 3.0, (1.6, 1.6), 1.0),
            soft("Fill", (-55.0, 12.0), 3.6, (2.4, 2.4), 0.3),
            grid(soft("Rim", (155.0, 40.0), 3.2, (0.6, 1.8), 1.2), 100.0),
        ],
    ),
    (
        "Product",
        &[
            soft("Overhead", (180.0, 78.0), 2.6, (3.2, 2.2), 1.0),
            soft("Left Strip", (75.0, 14.0), 2.8, (0.7, 3.0), 0.7),
            soft("Right Strip", (-80.0, 14.0), 2.8, (0.5, 3.0), 0.45),
            soft("Front Card", (-15.0, 28.0), 4.5, (2.0, 2.0), 0.15),
        ],
    ),
    (
        "Rembrandt",
        &[
            round(soft("Key", (48.0, 42.0), 3.0, (1.5, 1.5), 1.0)),
            soft("Fill", (-60.0, 5.0), 4.0, (2.4, 2.4), 0.14),
            grid(soft("Hair", (165.0, 55.0), 3.0, (0.5, 1.2), 0.7), 90.0),
        ],
    ),
    (
        "Butterfly",
        &[
            round(soft("Beauty Dish", (0.0, 45.0), 2.6, (1.1, 1.1), 1.0)),
            soft("Reflector", (0.0, -38.0), 2.4, (1.8, 1.2), 0.3),
            grid(soft("Hair", (180.0, 55.0), 3.0, (1.2, 0.5), 0.6), 90.0),
        ],
    ),
    (
        "Split",
        &[
            grid(soft("Key", (92.0, 10.0), 3.0, (0.8, 2.4), 1.0), 110.0),
            soft("Fill", (-80.0, 5.0), 5.0, (2.0, 2.0), 0.05),
        ],
    ),
    (
        "High Key",
        &[
            soft("Key", (32.0, 30.0), 3.2, (2.6, 2.6), 1.0),
            soft("Fill", (-32.0, 22.0), 3.2, (2.6, 2.6), 0.75),
            soft("Overhead", (180.0, 82.0), 3.0, (3.4, 3.4), 0.8),
            soft("Back Left", (140.0, 20.0), 4.0, (1.6, 2.6), 0.6),
            soft("Back Right", (-140.0, 20.0), 4.0, (1.6, 2.6), 0.6),
        ],
    ),
    (
        "Low Key",
        &[
            grid(soft("Key", (105.0, 30.0), 3.0, (0.5, 2.2), 1.0), 70.0),
            grid(soft("Rim", (-150.0, 30.0), 3.2, (0.4, 2.0), 0.5), 70.0),
        ],
    ),
    (
        "Car",
        &[
            soft("Overhead", (180.0, 86.0), 2.0, (1.0, 3.2), 1.0),
            soft("Left Strip", (80.0, 18.0), 2.2, (3.2, 0.35), 0.35),
            soft("Right Strip", (-80.0, 18.0), 2.2, (3.2, 0.35), 0.35),
            soft("Front Strip", (0.0, 22.0), 2.6, (2.2, 0.3), 0.25),
        ],
    ),
    (
        "Light Tent",
        &[
            soft("Top", (0.0, 90.0), 2.0, (3.4, 3.4), 1.0),
            soft("Left", (90.0, 8.0), 2.0, (3.2, 2.6), 0.8),
            soft("Right", (-90.0, 8.0), 2.0, (3.2, 2.6), 0.8),
            soft("Back", (180.0, 8.0), 2.0, (3.2, 2.6), 0.6),
        ],
    ),
    (
        "Warm and Cold",
        &[
            warm(soft("Warm Key", (55.0, 30.0), 3.0, (1.4, 1.4), 1.0), 3000.0),
            warm(
                soft("Cold Rim", (-140.0, 25.0), 3.2, (0.8, 2.2), 1.3),
                9000.0,
            ),
            warm(soft("Fill", (-40.0, 10.0), 4.0, (2.4, 2.4), 0.12), 6500.0),
        ],
    ),
];

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetupParams {
    /// Which lamps, and where.
    #[param(variants(
        "three_point",
        "product",
        "rembrandt",
        "butterfly",
        "split",
        "high_key",
        "low_key",
        "car",
        "light_tent",
        "warm_and_cold"
    ))]
    pub kind: u32,
    /// What they light, by name; several with commas between them. Empty is
    /// what is selected, or else all there is.
    pub target: String,
    /// The light the main lamp puts on it, in lux.
    #[param(min = 0.0, soft_max = 10_000.0)]
    pub lux: f64,
    /// How far off and how big they all are, for one of what suits the
    /// subject's size.
    #[param(min = 0.1, soft_max = 4.0, max = 100.0)]
    pub scale: f64,
    /// Turns them round the subject. Nought is toward the scene's camera, or
    /// toward -Y when there is none.
    #[param(unit = "angle")]
    pub turn: f64,
    /// The lamps of the setup before this one go.
    pub replace: bool,
}

impl Default for SetupParams {
    fn default() -> Self {
        Self {
            kind: 0,
            target: String::new(),
            lux: 1000.0,
            scale: 1.0,
            turn: 0.0,
            replace: true,
        }
    }
}

/// The middle of what is lit, how far it is from there to its corners, and
/// what it stands on.
fn subject(d: &Document, names: &str) -> Result<(DVec3, f64, f64), OpError> {
    let shows = |id: &ObjectId| d.object(*id).is_some_and(|o| o.mesh().is_some());
    let mut of: Vec<ObjectId> = match names.trim() {
        "" => d.selection.objects.iter().copied().filter(shows).collect(),
        names => super::look_at::meant(d, names).map_err(OpError::Failed)?,
    };
    if of.is_empty() {
        of = (d.objects().map(|(id, _)| id))
            .filter(|id| d.is_shown(*id) && shows(id))
            .collect();
    }
    let boxes = of.iter().filter_map(|id| super::look_at::whole_box(d, *id));
    let Some((lo, hi)) = boxes.reduce(super::look_at::both) else {
        return failed("there is nothing to light: add an object first");
    };
    let radius = ((hi - lo).length() * 0.5).max(1e-3);
    Ok(((lo + hi) * 0.5, radius, lo.z))
}

/// Whether an object is the middle of lamps that a setup made.
fn is_rig(o: &Object) -> bool {
    let line = o.generator.as_deref().unwrap_or_default();
    line.starts_with("kreate.ops.light.setup(")
}

/// Puts a photographer's lamps round something: a key, a fill and a rim, a
/// product table, a portrait's.
pub struct Setup;

impl Operator for Setup {
    type Params = SetupParams;

    fn id() -> &'static str {
        "light.setup"
    }
    fn label() -> &'static str {
        "Light Setup"
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        finite(&[params.lux, params.scale, params.turn])?;
        let d = doc.document_mut();
        let (middle, radius, floor) = subject(d, &params.target)?;
        let radius = radius * params.scale.max(0.01);
        let (name, lamps) = SETUPS[(params.kind as usize).min(SETUPS.len() - 1)];

        if params.replace {
            let old: Vec<ObjectId> = (d.objects().filter(|(_, o)| is_rig(o)))
                .map(|(id, _)| id)
                .collect();
            for rig in old {
                let under: Vec<ObjectId> = (d.objects())
                    .filter(|(_, o)| o.parent == Some(rig))
                    .map(|(id, _)| id)
                    .collect();
                for id in under.into_iter().chain([rig]) {
                    d.remove_object(id);
                }
            }
        }
        // The way to who looks, on the level.
        let camera = d.scene_camera.filter(|c| d.is_camera(*c));
        let eye = camera.map(|c| d.world_transform(c).translation);
        let front = eye.map_or(DVec3::NEG_Y, |e| e - middle);
        let front = DVec3::new(front.x, front.y, 0.0).normalize_or(DVec3::NEG_Y);
        let front = DQuat::from_rotation_z(params.turn) * front;

        let mut rig = Object::new(d.unique_object_name(name), ObjectData::Empty);
        rig.transform.translation = middle;
        rig.generator = Some({
            use kreate_reflect::OpParams as _;
            params.to_map().to_script_call(Self::id())
        });
        let rig = d.add_object(rig);
        for lamp in lamps {
            // To the left of who looks is the way the clock goes about the
            // subject, seen from above.
            let way = DQuat::from_rotation_z(-lamp.round.to_radians()) * front;
            let (up, out) = lamp.up.to_radians().sin_cos();
            // Straight over it, it is turned as one that looks from the front.
            let way = (way * out + DVec3::Z * up).normalize();
            let (w, h) = (lamp.size.0 * radius, lamp.size.1 * radius);
            let turned = |at: DVec3| match way.z.abs() > 0.97 {
                true => level(way, front),
                false => aimed(at, middle),
            };
            let mut at = middle + way * lamp.far * radius;
            // None of them stands in the floor that the subject is on.
            for _ in 0..4 {
                let turn = turned(at);
                let half = (turn * DVec3::X * w).z.abs() + (turn * DVec3::Y * h).z.abs();
                let low = at.z - half * 0.5;
                at.z += (floor + 0.03 * radius - low).max(0.0);
            }
            let far = at.distance(middle);
            let shape = match lamp.disc {
                true => AreaShape::Disc { radius: w * 0.5 },
                false => AreaShape::Rect {
                    width: w,
                    height: h,
                },
            };
            let area = shape.area_m2();
            let mut light = Light::of_kind(
                lamp.name,
                LightKind::Area {
                    shape,
                    spread: lamp.spread.to_radians(),
                },
            );
            light.temperature = Some(lamp.kelvin);
            // A face of so many nits gives a place before its middle that part
            // of a pi of them which it fills of what is seen from there.
            light.intensity = params.lux * lamp.part * (far * far + area / PI) / area;
            let light = d.add_light(light);
            let id = hang(d, light, lamp.name, at, middle);
            let turn = turned(at);
            if let Some(o) = d.object_mut(id) {
                o.parent = Some(rig);
                o.transform.translation = at - middle;
                o.transform.rotation = turn;
            }
        }
        d.selection.clear();
        d.selection.add(rig);
        Ok(OpResult::Finished)
    }
}

/// How a lamp straight over a subject is turned: down at it, its long side to
/// who looks as one at the side has it upright.
fn level(way: DVec3, front: DVec3) -> DQuat {
    let back = way;
    let right = front.cross(back).normalize_or(DVec3::X);
    let up = back.cross(right);
    DQuat::from_mat3(&kreate_math::glam::DMat3::from_cols(right, up, back)).normalize()
}

// --- a ceiling for so many lux --------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct FillRoomParams {
    /// Which lamp: see `light.add_fixture`.
    pub fixture: String,
    /// The room or its floor, by name; empty is what is selected.
    pub target: String,
    /// The light wanted on the working plane, on average, in lux: 500 for an
    /// office, 300 for a classroom, 200 for a kitchen, 100 for a corridor.
    #[param(min = 1.0, soft_max = 2000.0)]
    pub lux: f64,
    /// How high the ceiling is over the floor. Nought is the top of the room.
    #[param(min = 0.0, soft_max = 10.0, unit = "length")]
    pub height: f64,
    /// What part of the lamps' light gets to where it is wanted: white rooms
    /// 0.7, dark ones 0.4.
    #[param(min = 0.1, max = 1.0)]
    pub utilisation: f64,
    /// What part they still give when they are old and dusty.
    #[param(min = 0.1, max = 1.0)]
    pub maintenance: f64,
}

impl Default for FillRoomParams {
    fn default() -> Self {
        Self {
            fixture: "led_panel_60".into(),
            target: String::new(),
            lux: 500.0,
            height: 0.0,
            utilisation: 0.6,
            maintenance: 0.8,
        }
    }
}

/// How many rows and columns of lamps fill `width` by `depth` with at least
/// `count` of them, as evenly apart one way as the other.
fn rows(width: f64, depth: f64, count: f64) -> (usize, usize) {
    let count = count.max(1.0);
    let across = (count * width / depth).sqrt();
    let mut best = (1usize, count.ceil() as usize);
    let mut least = f64::INFINITY;
    for x in [across.floor(), across.ceil()] {
        let x = x.max(1.0);
        let y = (count / x - 1e-6).ceil().max(1.0);
        let uneven = ((width / x) / (depth / y)).ln().abs();
        let cost = x * y / count + 0.25 * uneven;
        if cost < least {
            (best, least) = ((x as usize, y as usize), cost);
        }
    }
    best
}

/// Hangs as many lamps in a room as give it the light it needs: the lumen
/// method lighting is laid out by before it is calculated.
pub struct FillRoom;

impl Operator for FillRoom {
    type Params = FillRoomParams;

    fn id() -> &'static str {
        "light.fill_room"
    }
    fn label() -> &'static str {
        "Light a Room"
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let it = on_the_shelf(&params.fixture)?;
        finite(&[params.lux, params.height])?;
        let mut light = it.light();
        let Some(lumens) = light.lumens().filter(|l| *l > 0.0) else {
            return failed("a room is lit with lamps, not with the sky");
        };
        let d = doc.document_mut();
        let of: Vec<ObjectId> = match params.target.trim() {
            "" => d.selection.objects.to_vec(),
            names => super::look_at::meant(d, names).map_err(OpError::Failed)?,
        };
        let boxes = of.iter().filter_map(|id| super::look_at::whole_box(d, *id));
        let Some((lo, hi)) = boxes.reduce(super::look_at::both) else {
            return failed("select the room or its floor, or name it as the target");
        };
        let size = hi - lo;
        if size.x < 0.1 || size.y < 0.1 {
            return failed("that is too small to be a room");
        }
        let need = params.lux * size.x * size.y
            / (lumens * params.utilisation.clamp(0.1, 1.0) * params.maintenance.clamp(0.1, 1.0));
        if need > 2000.0 {
            return failed(format!(
                "that takes {need:.0} of them: choose a brighter lamp"
            ));
        }
        let (across, along) = rows(size.x, size.y, need);
        let top = match params.height > 0.0 {
            true => lo.z + params.height,
            // A floor alone has no ceiling to hang from.
            false if size.z < 1.5 => hi.z + 2.7,
            false => hi.z,
        };
        // Under the ceiling, not in it.
        let z = top - 0.02;
        // One bulb for all, so that one change is to them all.
        light.name = it.name.to_string();
        let light = d.add_light(light);
        let group = Object::new(d.unique_object_name("Room Lights"), ObjectData::Empty);
        let group = d.add_object(group);
        for y in 0..along {
            for x in 0..across {
                let at = DVec3::new(
                    lo.x + size.x * (x as f64 + 0.5) / across as f64,
                    lo.y + size.y * (y as f64 + 0.5) / along as f64,
                    z,
                );
                let id = hang(d, light, it.name, at, at - DVec3::Z);
                if let Some(o) = d.object_mut(id) {
                    o.parent = Some(group);
                }
            }
        }
        let count = across * along;
        let gives = count as f64 * lumens * params.utilisation * params.maintenance;
        crate::report::say(format!(
            "{count} lamps, {across} by {along}: about {:.0} lx",
            gives / (size.x * size.y)
        ));
        d.selection.clear();
        d.selection.add(group);
        Ok(OpResult::Finished)
    }
}

// --- what a lamp leaves alone ---------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct LinkParams {
    /// The lamps, by name, several with commas between them. Empty is those
    /// selected.
    pub lights: String,
    /// The objects it is about, in the same way. Empty is those selected that
    /// are not lamps. What hangs from one goes with it.
    pub objects: String,
    /// What of the lamps': their light, or the shadows in it.
    #[param(variants("light", "shadow", "both"))]
    pub what: u32,
    /// Whom it gets to: only these objects, all but these, or all again. `add`
    /// and `remove` change the list there is.
    #[param(variants("only", "all_but", "all", "add", "remove"))]
    pub reach: u32,
}

/// Says which objects a lamp lights and which cast a shadow in it: a rim light
/// for the bottle that leaves the table alone.
pub struct Link;

impl Operator for Link {
    type Params = LinkParams;

    fn id() -> &'static str {
        "light.link"
    }
    fn label() -> &'static str {
        "Link Lights"
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let is_lamp = |d: &Document, id: ObjectId| {
            (d.object(id)).is_some_and(|o| matches!(o.data, ObjectData::Light(_)))
        };
        let named = |d: &Document, names: &str, lamps: bool| -> Result<Vec<ObjectId>, OpError> {
            let mut all = match names.trim() {
                "" => d.selection.objects.to_vec(),
                names => super::look_at::meant(d, names).map_err(OpError::Failed)?,
            };
            all.retain(|id| is_lamp(d, *id) == lamps);
            Ok(all)
        };
        let lights = named(d, &params.lights, true)?;
        if lights.is_empty() {
            return failed("which lamps? select them, or name them as lights");
        }
        let objects = named(d, &params.objects, false)?;
        let objects: Vec<Uid> = (objects.iter())
            .filter_map(|id| Some(d.object(*id)?.uid))
            .collect();
        if objects.is_empty() && params.reach != 2 {
            return failed("which objects? select them, or name them as objects");
        }
        let change = |reach: &mut Reach| match params.reach {
            0 | 1 => {
                reach.only = params.reach == 0;
                reach.objects = objects.clone();
            }
            2 => *reach = Reach::default(),
            3 => {
                for o in &objects {
                    if !reach.objects.contains(o) {
                        reach.objects.push(*o);
                    }
                }
            }
            _ => reach.objects.retain(|o| !objects.contains(o)),
        };
        for id in lights {
            let mut links: LightLinks = match d.object(id) {
                Some(o) => o.light_links.clone(),
                None => continue,
            };
            if params.what != 1 {
                change(&mut links.lit);
            }
            if params.what != 0 {
                change(&mut links.shadowed);
            }
            if let Some(o) = d.object_mut(id) {
                o.light_links = links;
            }
        }
        Ok(OpResult::Finished)
    }
}

// --- a picture in its beam ------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetPictureParams {
    /// The image, by name or uid; empty takes it off.
    pub uid: String,
}

/// Whether a lamp has a use for a picture: a spot throws it, a panel shows it.
pub fn takes_picture(light: &Light) -> bool {
    matches!(light.kind, LightKind::Spot { .. } | LightKind::Area { .. })
}

fn put_picture(
    d: &mut Document,
    picture: Option<kreate_scene::document::ImageId>,
) -> Result<OpResult, OpError> {
    let mut put = false;
    for id in bulbs(d) {
        if let Some(light) = d.light_mut(id) {
            if picture.is_none() || takes_picture(light) {
                light.picture = picture;
                put = true;
            }
        }
    }
    match put {
        true => Ok(OpResult::Finished),
        false => failed("a picture is for a spot or an area light"),
    }
}

/// Gives the selected lamps a picture: a spot throws it, as a slide projector
/// does, and an area light's face shows it, as a screen does.
pub struct SetPicture;

impl Operator for SetPicture {
    type Params = SetPictureParams;

    fn id() -> &'static str {
        "light.set_picture"
    }
    fn label() -> &'static str {
        "Set Light Picture"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_lamp(doc)
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let picture = match params.uid.trim() {
            "" => None,
            what => Some(super::image_asked(d, what)?),
        };
        put_picture(d, picture)
    }
}

/// The slides there are.
pub const PATTERNS: &[&str] = &[
    "blinds",
    "window",
    "leaves",
    "breakup",
    "stripes",
    "dots",
    "ring",
    "soft_edge",
];

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetPatternParams {
    /// What it throws: a window's blinds or its panes, light through leaves,
    /// flecks, stripes, dots, a ring; or the falloff of a softbox to its rim.
    #[param(variants(
        "blinds",
        "window",
        "leaves",
        "breakup",
        "stripes",
        "dots",
        "ring",
        "soft_edge"
    ))]
    pub pattern: u32,
    /// How many of them there are across it.
    #[param(min = 1.0, soft_max = 24.0, max = 128.0)]
    pub count: f64,
    /// How soft their edges are.
    #[param(min = 0.0, max = 1.0)]
    pub blur: f64,
    /// Another number is another scatter of leaves.
    pub seed: i64,
}

impl Default for SetPatternParams {
    fn default() -> Self {
        Self {
            pattern: 0,
            count: 8.0,
            blur: 0.15,
            seed: 0,
        }
    }
}

const SLIDE: u32 = 256;

/// How bright a slide is at a place of it, both from nought to one.
fn slide(p: &SetPatternParams, u: f32, v: f32) -> f32 {
    let n = p.count.clamp(1.0, 128.0) as f32;
    let soft = (p.blur.clamp(0.0, 1.0) as f32 * 0.5).max(0.01);
    // One inside, nought outside, `d` being how far in it is.
    let edge = |d: f32| (d / soft + 0.5).clamp(0.0, 1.0);
    let hash = |x: i32, y: i32, k: u32| -> f32 {
        let mut h = (x as u32).wrapping_mul(0x8da6_b343)
            ^ (y as u32).wrapping_mul(0xd816_3841)
            ^ (p.seed as u32 ^ k.wrapping_mul(0x9e37_79b9)).wrapping_mul(0xcb1a_b31f);
        h ^= h >> 13;
        h = h.wrapping_mul(0x5bd1_e995);
        h ^= h >> 15;
        (h & 0xffff) as f32 / 65_535.0
    };
    let noise = |x: f32, y: f32, k: u32| -> f32 {
        let (i, j) = (x.floor(), y.floor());
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        let (s, t) = (smooth(x - i), smooth(y - j));
        let (i, j) = (i as i32, j as i32);
        let row = |j: i32| hash(i, j, k) * (1.0 - s) + hash(i + 1, j, k) * s;
        row(j) * (1.0 - t) + row(j + 1) * t
    };
    match PATTERNS[(p.pattern as usize).min(PATTERNS.len() - 1)] {
        "blinds" => {
            let slat = (v * n).fract();
            // The cord that holds them.
            let cord = ((u - 0.25).abs().min((u - 0.75).abs()) - 0.006) * n;
            edge(0.3 - (slat - 0.5).abs()) * edge(cord)
        }
        "window" => {
            let (x, y) = (u * 2.0, v * (n * 0.5).round().max(1.0));
            let bar = |t: f32| 0.44 - (t.fract() - 0.5).abs();
            let frame = (0.47 - (u - 0.5).abs()).min(0.47 - (v - 0.5).abs());
            edge(bar(x)) * edge(bar(y)) * edge(frame * 4.0)
        }
        "leaves" => {
            // Leaves of all sorts of turns in three layers, one over another.
            let mut through = 1.0f32;
            for layer in 0..3u32 {
                let k = n * (0.7 + 0.35 * layer as f32);
                let (x, y) = (u * k + 7.3 * layer as f32, v * k + 3.1 * layer as f32);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let cell = (x.floor() as i32 + i, y.floor() as i32 + j);
                        let r = |k: u32| hash(cell.0, cell.1, layer * 8 + k);
                        if r(0) < 0.35 {
                            continue;
                        }
                        let (dx, dy) = (x - cell.0 as f32 - r(1), y - cell.1 as f32 - r(2));
                        let (s, c) = (r(3) * std::f32::consts::TAU).sin_cos();
                        let (a, b) = (dx * c + dy * s, dy * c - dx * s);
                        // Two arcs that meet in a point at each end.
                        let half = 0.55 + 0.25 * r(4);
                        let wide = 0.24 * (1.0 - (a / half).powi(2)).max(0.0);
                        if a.abs() < half {
                            through *= 1.0 - edge(wide - b.abs()) * 0.92;
                        }
                    }
                }
            }
            through
        }
        "breakup" => {
            let (x, y) = (u * n, v * n);
            let field = 0.6 * noise(x, y, 1)
                + 0.27 * noise(x * 2.1 + 9.0, y * 2.1, 2)
                + 0.13 * noise(x * 4.3, y * 4.3 + 5.0, 3);
            edge((field - 0.5) * 2.0)
        }
        "stripes" => edge(0.25 - ((u * n).fract() - 0.5).abs()),
        "dots" => {
            let (x, y) = ((u * n).fract() - 0.5, (v * n).fract() - 0.5);
            edge(0.32 - (x * x + y * y).sqrt())
        }
        "ring" => {
            let r = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt() * 2.0;
            edge((0.18 - (r - 0.75).abs()) * 2.0)
        }
        // A softbox is brightest before its lamp and has a third at its rim.
        _ => {
            let r2 = ((u - 0.5).powi(2) + (v - 0.5).powi(2)) * 4.0;
            (-1.1 * r2).exp()
        }
    }
}

/// Makes one of the usual slides and gives it to the selected lamps.
pub struct SetPattern;

impl Operator for SetPattern {
    type Params = SetPatternParams;

    fn id() -> &'static str {
        "light.set_pattern"
    }
    fn label() -> &'static str {
        "Set Light Pattern"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        bulbs(doc)
            .iter()
            .any(|l| doc.light(*l).is_some_and(takes_picture))
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        finite(&[params.count, params.blur])?;
        let mut pixels = Vec::with_capacity((SLIDE * SLIDE * 4) as usize);
        for y in 0..SLIDE {
            for x in 0..SLIDE {
                let at = |i: u32| (i as f32 + 0.5) / SLIDE as f32;
                let g = kreate_math::linear_to_srgb(slide(params, at(x), at(y)));
                let g = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                pixels.extend_from_slice(&[g, g, g, 255]);
            }
        }
        let name = format!(
            "Light {}",
            PATTERNS[(params.pattern as usize).min(PATTERNS.len() - 1)].replace('_', " ")
        );
        let space = kreate_scene::ColorSpace::Srgb;
        let image = kreate_io::image_import::image_from_rgba8(&name, SLIDE, SLIDE, &pixels, space)
            .map_err(|e| OpError::Failed(e.to_string()))?;
        let d = doc.document_mut();
        let image = d.add_image(image);
        put_picture(d, Some(image))
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetGroupParams {
    /// The channel's name: lamps with one name are mixed together. Empty is a
    /// channel for each.
    pub group: String,
}

/// Puts the selected lamps on a channel of the light mixer, whose brightness
/// and colour can be changed after a picture is rendered.
pub struct SetGroup;

impl Operator for SetGroup {
    type Params = SetGroupParams;

    fn id() -> &'static str {
        "light.set_group"
    }
    fn label() -> &'static str {
        "Set Light Group"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_lamp(doc)
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        for id in bulbs(d) {
            if let Some(light) = d.light_mut(id) {
                // The mixer has them with semicolons between them.
                light.group = params.group.trim().replace(';', ",");
            }
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MixParams {
    /// How many times as bright each is to be, and the colour of a gel over
    /// it, with semicolons between them: `Key = 1.5; Ceiling = 0.4 #ffd0a0;
    /// World = 0`. A name is a lamp's, a group's of the light mixer, or World
    /// for what is round the scene, or Glow for what glows by its material.
    /// One at nought is hidden, and any other that was is shown again.
    pub levels: String,
}

/// What one lamp, or one group, is to become.
#[derive(Clone, Debug, PartialEq)]
struct Level {
    who: String,
    times: f64,
    gel: [f32; 3],
}

fn level_of(text: &str) -> Result<Level, OpError> {
    let wrong = || {
        OpError::Failed(format!(
            "{:?} is not a level: write Name = 1.5, or Name = 1.5 #ffd0a0",
            text.trim()
        ))
    };
    // The last sign parts them: a name may have one of its own.
    let (who, what) = text.rsplit_once('=').ok_or_else(wrong)?;
    let mut words = what.split_whitespace();
    let times: f64 = words
        .next()
        .and_then(|w| w.parse().ok())
        .ok_or_else(wrong)?;
    let gel = match words.next() {
        None => [1.0; 3],
        Some(word) => {
            let hex = word.strip_prefix('#').filter(|h| h.len() == 6);
            let hex = hex.and_then(|h| u32::from_str_radix(h, 16).ok());
            let color = kreate_math::Srgb::from_hex(hex.ok_or_else(wrong)?);
            color.as_reflectance().to_array()
        }
    };
    if words.next().is_some() || !times.is_finite() || times < 0.0 || who.trim().is_empty() {
        return Err(wrong());
    }
    Ok(Level {
        who: who.trim().to_string(),
        times,
        gel,
    })
}

/// Sets lamps as the light mixer has them: each so many times as bright as it
/// is, with a colour over it.
pub struct Mix;

impl Operator for Mix {
    type Params = MixParams;

    fn id() -> &'static str {
        "light.mix"
    }
    fn label() -> &'static str {
        "Mix Lights"
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let texts = params.levels.split(';').filter(|t| !t.trim().is_empty());
        let levels: Vec<Level> = texts.map(level_of).collect::<Result<_, _>>()?;
        if levels.is_empty() {
            return failed("say how bright each is to be: levels=\"Key = 1.5; Fill = 0.5\"");
        }
        let d = doc.document_mut();
        // All of them found before any is changed.
        let mut lamps: Vec<(Vec<(ObjectId, LightId)>, &Level)> = Vec::new();
        let (mut world, mut glow) = (None, None);
        for level in &levels {
            let of = |d: &Document, id: ObjectId| match d.object(id)?.data {
                ObjectData::Light(l) => Some((id, l)),
                _ => None,
            };
            let grouped: Vec<_> = (d.objects())
                .filter_map(|(id, _)| of(d, id))
                .filter(|(_, l)| d.light(*l).is_some_and(|l| l.group.trim() == level.who))
                .collect();
            if !grouped.is_empty() {
                lamps.push((grouped, level));
                continue;
            }
            match super::object_asked(d, &level.who) {
                Ok(id) => match of(d, id) {
                    Some(lamp) => lamps.push((vec![lamp], level)),
                    None => return failed(format!("{:?} is no lamp", level.who)),
                },
                Err(_) if level.who.eq_ignore_ascii_case("world") => world = Some(level),
                Err(_) if level.who.eq_ignore_ascii_case("glow") => glow = Some(level),
                Err(why) => return Err(why),
            }
        }
        // Lamps that share a bulb share what is done to it.
        let mut done: Vec<LightId> = Vec::new();
        for (of, level) in lamps {
            for (id, light) in of {
                // Hidden and not made dark, which could not be undone by a
                // factor.
                if let Some(o) = d.object_mut(id) {
                    o.visible = level.times > 0.0;
                }
                if level.times == 0.0 || done.contains(&light) {
                    continue;
                }
                done.push(light);
                if let Some(light) = d.light_mut(light) {
                    light.intensity *= level.times;
                    let c = light.color;
                    let [r, g, b] = level.gel;
                    light.color = kreate_math::SceneRgb::new(c.r * r, c.g * g, c.b * b);
                }
            }
        }
        if let Some(level) = glow {
            let glowing = |m: &kreate_scene::Material| {
                m.emission_strength > 0.0 && m.emission != kreate_math::SceneRgb::BLACK
            };
            let all: Vec<_> = (d.materials())
                .filter(|(_, m)| glowing(m))
                .map(|(id, _)| id)
                .collect();
            for id in all {
                if let Some(m) = d.material_mut(id) {
                    m.emission_strength *= level.times as f32;
                    let [r, g, b] = level.gel;
                    let c = m.emission;
                    m.emission = kreate_math::SceneRgb::new(c.r * r, c.g * g, c.b * b);
                }
            }
        }
        if let Some(level) = world {
            let world = d.active_world();
            let Some(world) = world.and_then(|id| d.world_mut(id)) else {
                return failed("there is nothing round this scene to be brighter");
            };
            world.strength *= level.times;
            if let Background::Flat(c) = world.background {
                let [r, g, b] = level.gel;
                let c = kreate_math::SceneRgb::new(c.r * r, c.g * g, c.b * b);
                world.background = Background::Flat(c);
            }
        }
        Ok(OpResult::Finished)
    }
}

// --- the sky and what hangs in the air --------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetSkyParams {
    /// How high the sun is over the horizon: 90° is overhead, nought sunset,
    /// and under it dusk.
    #[param(min = -0.32, max = 1.571, unit = "angle")]
    pub elevation: f64,
    /// Which way round it is, from north (+Y) by east.
    #[param(soft_min = 0.0, soft_max = 6.3, unit = "angle")]
    pub azimuth: f64,
    /// How much haze there is: one is clear country air, five a white day.
    #[param(min = 0.0, soft_max = 10.0, max = 20.0)]
    pub haze: f64,
    /// What part of the sky has clouds.
    #[param(min = 0.0, max = 1.0)]
    pub clouds: f64,
    /// How much ozone, one being the Earth's: more is a bluer dusk.
    #[param(min = 0.0, max = 5.0)]
    pub ozone: f64,
    /// How high up it is seen from.
    #[param(min = 0.0, soft_max = 4000.0, max = 20_000.0, unit = "length")]
    pub altitude: f64,
    /// The ground's colour, which lights what faces down.
    #[param(color)]
    pub ground: [f64; 3],
    /// How bright the sky is: one is as bright as it is.
    #[param(min = 0.0, soft_max = 2.0)]
    pub strength: f64,
    /// The scene's sun stands where the sky's does, as bright and of the colour
    /// the air leaves of it. With no sun in the scene, one is added.
    pub sun: bool,
}

impl Default for SetSkyParams {
    fn default() -> Self {
        sky_params(&Sky::default(), 1.0)
    }
}

fn sky_params(sky: &Sky, strength: f64) -> SetSkyParams {
    let ground = sky.ground.as_swatch();
    SetSkyParams {
        elevation: sky.elevation,
        azimuth: sky.azimuth,
        haze: sky.haze,
        clouds: sky.clouds,
        ozone: sky.ozone,
        altitude: sky.altitude,
        ground: [ground.r, ground.g, ground.b].map(f64::from),
        strength,
        sun: true,
    }
}

/// What the scene's sky is, where it has one worked out from the air.
pub fn sky_params_of(world: &World) -> Option<SetSkyParams> {
    Some(sky_params(&world.sky()?, world.strength))
}

/// Gives the scene a sky worked out from the air, and its sun.
pub struct SetSky;

impl Operator for SetSky {
    type Params = SetSkyParams;

    fn id() -> &'static str {
        "world.set_sky"
    }
    fn label() -> &'static str {
        "Set Sky"
    }

    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, _given: &PropertyMap) -> Option<Self::Params> {
        sky_params_of(doc.world(doc.active_world()?)?)
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let p = params;
        finite(&[
            p.elevation,
            p.azimuth,
            p.haze,
            p.clouds,
            p.ozone,
            p.altitude,
            p.strength,
        ])?;
        let sky = Sky {
            elevation: p.elevation,
            azimuth: p.azimuth.rem_euclid(std::f64::consts::TAU),
            haze: p.haze.max(0.0),
            clouds: p.clouds.clamp(0.0, 1.0),
            ozone: p.ozone.max(0.0),
            altitude: p.altitude.max(0.0),
            ground: {
                let [r, g, b] = p.ground.map(|c| c as f32);
                kreate_math::Srgb::new(r, g, b).as_reflectance()
            },
        };
        let d = doc.document_mut();
        let Some(world) = super::object::the_world(d) else {
            return Ok(OpResult::Cancelled);
        };
        world.background = Background::Sky(sky);
        world.strength = p.strength.max(0.0);
        if p.sun {
            let id = super::sun::sun_or_new(d);
            super::sun::turn_sun(d, id, sky.toward());
            super::sun::light_sun(d, id, &sky);
            // It stands by the sky now, not by a place and an hour.
            if let Some(o) = d.object_mut(id) {
                o.generator = None;
            }
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetFogParams {
    /// Off, the air is clear.
    pub on: bool,
    /// How far one sees in it: a room's haze 100 m, mist 200 m, fog 50 m.
    #[param(min = 0.1, soft_max = 1000.0, max = 1_000_000.0, unit = "length")]
    pub visibility: f64,
    /// How much higher it is a third as thick. Nought is as thick everywhere.
    #[param(min = 0.0, soft_max = 100.0, unit = "length")]
    pub height: f64,
    /// The height it lies from.
    #[param(unit = "length")]
    pub base: f64,
    /// Its colour: white for mist, brown for smoke.
    #[param(color)]
    pub color: [f64; 3],
    /// How far forward it sends light on: high glows round a lamp seen through
    /// it, nought is the same every way.
    #[param(min = -0.9, max = 0.9)]
    pub ahead: f64,
}

impl Default for SetFogParams {
    fn default() -> Self {
        fog_params(&Fog::default())
    }
}

fn fog_params(fog: &Fog) -> SetFogParams {
    let c = fog.color.as_swatch();
    SetFogParams {
        on: true,
        visibility: fog.visibility,
        height: fog.height,
        base: fog.base,
        color: [c.r, c.g, c.b].map(f64::from),
        ahead: fog.ahead,
    }
}

/// What the scene's fog is, where it has any.
pub fn fog_params_of(world: &World) -> Option<SetFogParams> {
    world.fog.as_ref().map(fog_params)
}

/// Puts fog in the scene's air, or haze that a beam of light shows in.
pub struct SetFog;

impl Operator for SetFog {
    type Params = SetFogParams;

    fn id() -> &'static str {
        "world.set_fog"
    }
    fn label() -> &'static str {
        "Set Fog"
    }

    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, _given: &PropertyMap) -> Option<Self::Params> {
        fog_params_of(doc.world(doc.active_world()?)?)
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let p = params;
        finite(&[p.visibility, p.height, p.base, p.ahead])?;
        let Some(world) = super::object::the_world(doc.document_mut()) else {
            return Ok(OpResult::Cancelled);
        };
        world.fog = p.on.then(|| Fog {
            visibility: p.visibility.max(0.1),
            height: p.height.max(0.0),
            base: p.base,
            color: {
                let [r, g, b] = p.color.map(|c| c as f32);
                kreate_math::Srgb::new(r, g, b).as_reflectance()
            },
            ahead: p.ahead.clamp(-0.9, 0.9),
        });
        Ok(OpResult::Finished)
    }
}
