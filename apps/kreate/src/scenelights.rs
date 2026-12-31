//! The document's lights, in the form the renderer takes.
//!
//! `kreate-render` cannot see a document — it depends on `kreate-math` and
//! `kreate-mesh` and nothing else of ours, the same as `kreate-ui`, because a
//! presentation crate consumes a snapshot and never reaches for the scene. So
//! the join lives here, in the app, which is the only place that can see both.
//!
//! That turns out to be the better arrangement rather than a concession. The
//! unit reasoning stays in `kreate-scene` beside the units — `axial_candela`
//! knows how each kind's brightness becomes an intensity from a point,
//! including an ellipse's area — and the renderer receives one unit and one
//! falloff rule. The alternative was four branches of unit arithmetic in the
//! shader, per light, per pixel.
//!
//! In `main.rs` this would be unguarded by construction, which is why it is
//! here: every decision below is a function of the document and a test can make
//! one.

use kreate_render::lights::{Falloff, PlacedLight};
use kreate_scene::{Document, LightKind};

/// Every light in the scene, placed and converted.
///
/// Order follows [`Document::lit_by`], which is arena slot order. Stable across
/// frames for an unchanged scene, which is what stops a light's index — and so
/// its shadow map — from moving under it.
/// The material preview's own light: what Blender's Material Preview lights
/// a material with, so it can be judged before the scene has a lamp.
pub struct Preview {
    /// The flat sky behind the studio, for what reads a flat world.
    pub world: [f32; 3],
    /// The studio's key lamp, for its shadow.
    pub lights: Vec<PlacedLight>,
    /// Stops: the light is the application's, so its exposure is too.
    pub exposure: f32,
    /// How far the studio is turned about up, in radians: see
    /// [`kreate_render::studio`].
    pub yaw: f32,
    /// What is seen behind the scene, top and bottom: the room's backdrop.
    pub backdrop: Option<[[f32; 3]; 2]>,
}

/// The exposure the default studio is shown at.
pub const STUDIO_EXPOSURE: f32 = -3.2;

/// The exposure a room is shown at: each is lit to its own level.
pub fn exposure_of(room: Room) -> f32 {
    match room {
        Room::Studio => STUDIO_EXPOSURE,
        Room::Bright => -0.9,
        Room::GreyRoom => -0.3,
        Room::Outdoor => -1.6,
        // A low sun gives a fifth of the light a high one does.
        Room::Sunset => -0.4,
    }
}

pub use kreate_render::studio::Preset as Room;

/// A room, turned by `yaw` about up. Its key lamp is the share of the key
/// softbox's light that casts a shadow: the softbox lights through the
/// environment and casts none.
fn studio(yaw: f32, room: Room) -> Preview {
    let turn = glam::Quat::from_rotation_z(yaw);
    let from = turn * room.key_direction();
    Preview {
        world: match room {
            Room::Studio => [3.0, 3.0, 3.05],
            _ => [0.5, 0.5, 0.52],
        },
        lights: vec![PlacedLight {
            falloff: Falloff::Parallel,
            direction: -from.normalize(),
            // The sun's own colour for a sky; white for a room's lamp.
            amount: room.key_color().map(|c| c * room.key_lux()),
            angular_radius: if matches!(room, Room::Outdoor | Room::Sunset) {
                0.01
            } else {
                0.1
            },
            cast_shadow: true,
            ..Default::default()
        }],
        exposure: exposure_of(room),
        yaw,
        backdrop: room.backdrop(),
    }
}

/// A picture of the user's own as the room: it lights the part, is what its
/// metal reflects, and is what is seen behind it — no lamp beside it, no
/// backdrop over it, and not turned with the view.
pub fn file_environment() -> Preview {
    Preview {
        world: [0.5, 0.5, 0.52],
        lights: Vec::new(),
        exposure: 0.0,
        yaw: 0.0,
        backdrop: None,
    }
}

/// A parametric physical sky (Nishita-style altitude/ozone + Preetham dome)
/// paired with its matching shadow-casting directional sun lamp.
pub fn physical_sky_preview(params: &kreate_render::studio::SkyParams) -> Preview {
    let from = params.sun_direction();
    let lux = params.key_lux();
    Preview {
        world: [0.5, 0.5, 0.52],
        lights: vec![PlacedLight {
            falloff: Falloff::Parallel,
            direction: -from.normalize(),
            amount: params.sun_color().map(|c| c * lux),
            angular_radius: 0.01,
            cast_shadow: true,
            ..Default::default()
        }],
        exposure: params.suggested_exposure(),
        yaw: 0.0,
        backdrop: None,
    }
}

/// A KeyShot-style interactive HDRI Light Studio preview: pairs the user's
/// pinned softbox lights (and optional base room / dark studio) with a
/// synchronized shadow-casting key light for the dominant pin.
pub fn pinned_studio_preview(
    base: Option<Room>,
    pins: &[kreate_render::studio::StudioPin],
    yaw_rad: f32,
) -> Preview {
    let mut lights = Vec::new();
    if let Some((from, color, lux)) = kreate_render::studio::pins_key_light(pins, yaw_rad) {
        lights.push(PlacedLight {
            falloff: Falloff::Parallel,
            direction: -from.normalize_or_zero(),
            amount: color.map(|c| c * lux),
            angular_radius: 0.08,
            cast_shadow: true,
            ..Default::default()
        });
    }
    Preview {
        world: if base.is_some() {
            [0.5, 0.5, 0.52]
        } else {
            [0.12, 0.12, 0.12]
        },
        lights,
        exposure: STUDIO_EXPOSURE,
        yaw: 0.0,
        backdrop: None,
    }
}

/// The preview light for a view turned by `view`: the studio turns with it
/// about up, as Blender's preview light does, so the key is always over the
/// viewer's left shoulder and the side being looked at is lit.
pub fn material_preview(view: glam::DQuat) -> Preview {
    material_preview_in(view, Room::Studio)
}

/// The same, in the room chosen. In the default studio, behind the part,
/// SolidWorks's sweep: a pale steel blue at the top of the view going to
/// near white at the bottom — the preview is where a part is modelled, and
/// that is the background a CAD user reads a part against.
pub fn material_preview_in(view: glam::DQuat, room: Room) -> Preview {
    let mut preview = studio(yaw_of(view.as_quat() * -glam::Vec3::Z), room);
    if room == Room::Studio {
        preview.backdrop = Some(CAD_BACKDROP);
    }
    preview
}

/// The material preview's backdrop in the default studio, top and bottom,
/// in the renderer's linear units before the studio's exposure.
pub const CAD_BACKDROP: [[f32; 3]; 2] = [[6.0, 7.9, 11.2], [36.0, 36.4, 37.3]];

/// How far a view looking along `ahead` is turned about up from +Y, which
/// is what the studio is laid out for.
fn yaw_of(ahead: glam::Vec3) -> f32 {
    if ahead.truncate().length_squared() > 1e-8 {
        (-ahead.x).atan2(ahead.y)
    } else {
        0.0
    }
}

/// The studio the rendered view uses when the scene brings no light of its
/// own: fixed in the world, so turning round a part shows its other side
/// in shadow, as a real room would.
pub fn rendered_studio(doc: &Document) -> Preview {
    rendered_studio_in(doc, Room::Studio)
}

/// The same, in the room chosen.
pub fn rendered_studio_in(doc: &Document, room: Room) -> Preview {
    // Turned to the scene's camera, so the shot it renders has the key over
    // its left shoulder whichever way it looks — fixed to the default view,
    // a camera on the far side shot the part against its own key, dark. With
    // no camera, the default view, which looks across the diagonal.
    let camera = doc
        .objects()
        .find(|(_, o)| matches!(o.data, kreate_scene::document::ObjectData::Camera(_)))
        .map(|(id, _)| doc.world_transform(id));
    let yaw = camera.map_or(DEFAULT_VIEW_YAW, |t| {
        yaw_of(t.matrix3.as_mat3() * -glam::Vec3::Z)
    });
    studio(yaw, room)
}

/// The default view's turn about up from +Y, as `material_preview` measures
/// it: the new document's camera looks along about (0.5, 0.74).
const DEFAULT_VIEW_YAW: f32 = -0.6;

/// What lights a scene that brings no light of its own: the program's light,
/// as the light menu has it set.
#[derive(Clone, Debug, PartialEq)]
pub enum Studio {
    /// One of the program's rooms.
    Room(Room),
    /// A picture of the user's, all around.
    File(std::path::PathBuf),
    /// A sky worked out from where the sun stands.
    Sky(kreate_render::studio::SkyParams),
    /// Softboxes pinned up by hand, in a room or in the dark, turned by `yaw`.
    Pinned {
        base: Option<Room>,
        pins: Vec<kreate_render::studio::StudioPin>,
        yaw: f32,
    },
}

impl Default for Studio {
    fn default() -> Self {
        Self::Room(Room::default())
    }
}

impl Studio {
    /// The light it gives a rendered picture of `doc`.
    pub fn preview(&self, doc: &Document) -> Preview {
        match self {
            Self::Room(room) => rendered_studio_in(doc, *room),
            Self::File(_) => file_environment(),
            Self::Sky(sky) => physical_sky_preview(sky),
            Self::Pinned { base, pins, yaw } => pinned_studio_preview(*base, pins, *yaw),
        }
    }

    /// The light it gives the material preview, whose view is turned by
    /// `view`: a room turns with it.
    pub fn material_preview(&self, doc: &Document, view: glam::DQuat) -> Preview {
        match self {
            Self::Room(room) => material_preview_in(view, *room),
            _ => self.preview(doc),
        }
    }

    /// What is seen all around in it: a picture's width, height and pixels, as
    /// [`kreate_render::viewport::Viewport::set_environment`] takes them. Only
    /// a file of the user's can fail to be one.
    pub fn picture(&self) -> Result<(u32, u32, Vec<u8>), String> {
        use kreate_render::studio::{equirect_of, equirect_sky, equirect_with_pins, HEIGHT, WIDTH};
        let pixels = match self {
            Self::Room(room) => equirect_of(*room),
            Self::Sky(sky) => equirect_sky(sky),
            Self::Pinned { base, pins, yaw } => equirect_with_pins(*base, pins, *yaw),
            Self::File(file) => {
                let image = kreate_io::load_image_file(file, kreate_scene::ColorSpace::Srgb)
                    .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
                let pixels = crate::environment::pixels_of(&image);
                return Ok((image.width(), image.height(), pixels));
            }
        };
        Ok((WIDTH, HEIGHT, pixels))
    }
}

/// Whether the rendered view lights the scene with the studio: when it has
/// no lamp and nothing but one colour behind it. A scene lit only by a flat
/// grey sky is a scene with no light in it, and showing it so was a flat grey
/// picture; a lamp, a sky or a picture of one is the user choosing their own.
pub fn uses_studio(doc: &Document) -> bool {
    let sky = doc
        .active_world()
        .and_then(|id| doc.world(id)?.sky())
        .is_some();
    !sky && doc.lit_by().next().is_none() && crate::environment::background_image(doc).is_none()
}

pub fn placed_lights(doc: &Document) -> Vec<PlacedLight> {
    crate::lamps::Lamps::of(doc, &Default::default()).lights
}

/// The world's radiance, or black.
///
/// Black for a document with no world, and for one whose background is an
/// image: sampling a cube map is the IBL step and needs the archive's
/// `images/` layout first. Black rather than a stand-in colour, because a
/// scene lit only by its lamps is a real thing to want and an invented ambient
/// is one the user cannot turn off.
pub fn world_radiance(doc: &Document) -> [f32; 3] {
    doc.active_world()
        .and_then(|id| doc.world(id))
        .and_then(|world| world.flat_radiance())
        .map(|c| c.to_array())
        .unwrap_or([0.0; 3])
}

/// The exposure the shot is taken at, in stops: [`Metering::shot`] through the
/// first camera there is, with no picture to go by.
pub fn shot_exposure(doc: &Document, rate: f64, subject: kreate_math::DVec3) -> f64 {
    let camera = doc
        .objects()
        .find(|(_, o)| matches!(o.data, kreate_scene::document::ObjectData::Camera(_)))
        .map(|(id, _)| id);
    Metering::of(doc, camera, None, rate, subject)
        .shot(None)
        .exposure
}

/// How the picture is being exposed, and where the number came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    /// Stops, for the display transform.
    pub exposure: f64,
    /// And what each channel is times besides, for what is white to look it.
    pub white: [f32; 3],
    /// Whether the meter produced it, rather than the camera's dials.
    ///
    /// Both answers come from here together, because they are one decision: a
    /// caller that asked for the exposure and then asked separately whether it
    /// was metered would have two chances to get a different answer, and the
    /// header would end up explaining a number it was not showing.
    pub metered: bool,
}

/// What a picture's exposure is worked out from.
///
/// The bridge between §2.2's photometric lights and §2.1's display transform.
/// A sun is twenty thousand lux and AgX expects scene-linear values where 0.18
/// is mid grey, so without this a physically correct scene saturates every
/// pixel — which is what the rendered viewport's first tests measured.
///
/// From the *scene* camera and not the viewport's orbit camera. The exposure
/// is a property of the shot: looking around should not change how bright the
/// room is, any more than turning your head does.
#[derive(Clone, Debug)]
pub struct Metering {
    camera: kreate_scene::Camera,
    /// What a meter reads at the subject, in lux.
    at_subject: Option<f64>,
    rate: f64,
    /// The exposure of the program's own light, where that lights the scene.
    studio: Option<f64>,
    white: [f32; 3],
}

impl Metering {
    /// For a picture of `doc` through its camera `lens` — a default one where
    /// there is none: a scene being modelled usually has no camera yet, and it
    /// still has to be lookable-at — at `rate` frames a second, lit by the
    /// program's light if that is what `preview` says. `subject` is what the
    /// picture is about.
    pub fn of(
        doc: &Document,
        lens: Option<kreate_scene::ObjectId>,
        preview: Option<&Preview>,
        rate: f64,
        subject: kreate_math::DVec3,
    ) -> Self {
        let camera = lens
            .and_then(|id| match &doc.object(id)?.data {
                kreate_scene::document::ObjectData::Camera(camera) => doc.camera(*camera),
                _ => None,
            })
            .cloned()
            .unwrap_or_else(|| kreate_scene::Camera::new(""));
        let studio = preview.map(|p| f64::from(p.exposure));
        let white = match camera.white_balance {
            // The program's own light is white as it is.
            _ if studio.is_some() => [1.0; 3],
            kelvin if kelvin > 0.0 => kreate_math::white_balance(kelvin as f32),
            // By the light at the subject, where there is any.
            _ => {
                let [r, g, b] = light_at(doc, subject).map(|c| c as f32);
                let light = kreate_math::SceneRgb::new(r, g, b);
                kreate_math::white_balance(kreate_math::kelvin_of(light))
            }
        };
        let at_subject = match studio {
            // What it is exposed for.
            Some(exposure) => Some(std::f64::consts::PI * (-exposure).exp2()),
            // Standard HDRIs (Poly Haven, EXR/HDR) arrive normalized around
            // unit scene-linear rather than 20,000-lux candela: with no
            // photometric lamp beside one, it is exposed at 0 EV rather than
            // at -11.14 EV (pitch black).
            None => metered_illuminance(doc, subject).or_else(|| {
                crate::environment::background_image(doc).map(|_| std::f64::consts::PI)
            }),
        };
        Self {
            camera,
            at_subject,
            rate,
            studio,
            white,
        }
    }

    /// Whether a traced picture's own light has a say in it.
    pub fn reads_picture(&self) -> bool {
        self.camera.auto_exposure && self.camera.meter_picture
    }

    /// The exposure, and how it was arrived at: `in_picture` is what the
    /// picture's own surfaces stand in, in lux, where that is known.
    pub fn shot(&self, in_picture: Option<f64>) -> Shot {
        let read = self
            .camera
            .reading(self.at_subject, in_picture.filter(|_| self.reads_picture()));
        if self.studio.is_some() {
            // The light is the application's, so its exposure is too.
            let lux = read.unwrap_or(std::f64::consts::PI);
            return Shot {
                exposure: (std::f64::consts::PI / lux).log2(),
                white: self.white,
                metered: false,
            };
        }
        Shot {
            exposure: self.camera.metered_exposure(read, self.rate),
            white: self.white,
            // The same condition `Camera::metered_exposure` applies, and the
            // reason it is spelled twice rather than returned from there: that
            // function is about a number, and this is about what to tell the
            // user.
            metered: self.camera.auto_exposure && read.is_some_and(|lux| lux > 0.0),
        }
    }
}

/// The light a view is exposed for, going over from one picture's to the next's
/// as an eye gets used to another room.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Adapting {
    /// Stops over one lux.
    now: Option<f64>,
    moving: bool,
}

impl Adapting {
    /// Stops a second.
    const SPEED: f64 = 4.0;
    /// Stops that nobody sees and a reading is not sure of: nothing moves for
    /// less.
    const STILL: f64 = 0.1;

    /// What to expose a picture for in which `lux` were read, `seconds` after
    /// the last one: the first is what it is at once.
    pub fn to(&mut self, lux: f64, seconds: f64) -> f64 {
        let wanted = lux.max(1e-9).log2();
        let now = self.now.unwrap_or(wanted);
        let apart = wanted - now;
        let far = (apart.abs() - Self::STILL).max(0.0);
        let step = far.min(Self::SPEED * seconds.max(0.0));
        self.moving = far > step;
        let now = now + step.copysign(apart);
        self.now = Some(now);
        now.exp2()
    }

    /// What it is used to, whatever is in the picture now.
    pub fn held(&self) -> Option<f64> {
        self.now.map(f64::exp2)
    }

    /// Whether it is not there yet: another picture is wanted, of the same.
    pub fn moving(&self) -> bool {
        self.moving
    }
}

/// How far below the scene's own light a lamp has to fall before it is dropped.
///
/// A thousandth, which is about ten stops under whatever the shot is exposed
/// for. Near mid grey a thousandth of the scene's light is under one code
/// value, so a lamp culled at this threshold cannot move a pixel there; in the
/// shadows the local level is lower and the same fraction is a larger share of
/// it, which is the error and is stated rather than hidden.
///
/// It is a *quality* cutoff and not the exact one. The exact one — the distance
/// past which a lamp cannot change a pixel at all — is
/// `kreate_render::lights::cull_range` against the display's black point, and
/// it comes out in the hundreds of metres for any lamp bright enough to matter.
/// Correct, and correct at a scale no viewport reaches: with it, `light_cost`'s
/// two hundred and fifty-six lamps are all in every tile and nothing is culled.
///
/// The honest summary is that culling needs a threshold somebody chose, and
/// this is the choice.
const CULL_FRACTION: f64 = 1.0 / 1000.0;

/// The lights of the scene, each with the distance past which it is not worth
/// computing.
///
/// The range comes from the same meter the exposure does, which is what makes
/// it scene-relative rather than absolute: a lamp is worth computing while it
/// is within a thousandth of what else is lighting the place. One reading, two
/// uses, and no second opinion about how bright the scene is.
///
/// `subject` is what the picture is about — the same point the exposure is
/// metered at.
pub fn culled_lights(doc: &Document, subject: kreate_math::DVec3) -> Vec<PlacedLight> {
    let mut lights = placed_lights(doc);
    cull(doc, subject, &mut lights);
    lights
}

/// Gives each of `lights` that distance.
pub(crate) fn cull(doc: &Document, subject: kreate_math::DVec3, lights: &mut [PlacedLight]) {
    let Some(reading) = metered_illuminance(doc, subject) else {
        // Nothing lighting anything. There is no scene level to be a thousandth
        // of, and a range worked out from zero is not a number — so nothing is
        // culled, which costs a loop over a light list that is about to produce
        // a black picture anyway.
        return;
    };
    let cutoff = reading * CULL_FRACTION;
    for light in lights {
        if light.range.is_some() {
            // Already decided — by an artist, when the datablock grows the
            // field, or by a caller that knows something this does not.
            continue;
        }
        let brightest = light.amount.iter().copied().fold(0.0f32, f32::max) as f64;
        // Inverse square: the distance at which this lamp's own illuminance
        // falls to the cutoff.
        light.range = Some((brightest / cutoff.max(f64::MIN_POSITIVE)).sqrt() as f32);
    }
}

/// What a light meter at `subject` would read, in lux.
///
/// The sum of every light reaching the point, plus the world. A flat number and
/// not a direction, because that is what an incident meter reads and what the
/// grey-card calibration is stated against — the alternative is a normal, and
/// the subject has not been chosen yet when the exposure is.
///
/// `None` when nothing reaches it. An unlit scene has no exposure that helps,
/// and pretending otherwise would send the dial to infinity the moment the last
/// lamp was switched off.
///
/// # Why at a point rather than over the picture
///
/// Averaging the frame is the other way to meter and it is the one that makes a
/// viewport flicker: an object moving through shot changes the average, so the
/// walls change brightness as the camera turns. A spot reading at what the user
/// is looking at is steady, and it is what a photographer does.
pub fn metered_illuminance(doc: &Document, subject: kreate_math::DVec3) -> Option<f64> {
    let total = luminous(light_at(doc, subject));
    (total > 0.0).then_some(total)
}

/// The same with its colour.
fn light_at(doc: &Document, subject: kreate_math::DVec3) -> [f64; 3] {
    let mut total = [0.0f64; 3];
    let mut add = |light: [f32; 3], times: f64| {
        for (sum, c) in total.iter_mut().zip(light) {
            *sum += f64::from(c) * times;
        }
    };
    for placed in placed_lights(doc) {
        let packed = kreate_render::lights::GpuLight::pack(&placed, subject);
        // At the subject itself, which is the origin of the eye-relative space
        // the packing just put the light into.
        let lux = packed.illuminance_at(kreate_math::glam::Vec3::ZERO);
        add(lux, 1.0);
    }
    // The world arrives as a radiance in every direction; what a meter facing
    // any of them reads from a full hemisphere is π times it.
    add(world_radiance(doc), std::f64::consts::PI);
    add(crate::environment::sky_lux(doc), 1.0);
    total
}

/// One number from three channels, weighted the way brightness is seen.
///
/// Rec.709 luminance. A meter reads light, not colour, and summing the channels
/// instead would make a blue lamp meter as bright as a green one of the same
/// power — which is not what either of them looks like.
fn luminous(rgb: [f64; 3]) -> f64 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

/// The panel an area light shines from, to the renderer. `None` for the others.
fn panel_of(light: &kreate_scene::Light) -> Option<kreate_render::pathtrace::PtPanel> {
    let LightKind::Area { spread, .. } = light.kind else {
        return None;
    };
    Some(kreate_render::pathtrace::PtPanel {
        spread: spread as f32,
        seen: light.visible_to_camera,
        cast_shadow: light.cast_shadow,
        affect_diffuse: light.affect_diffuse,
        affect_specular: light.affect_specular,
        light: None,
    })
}

/// One light, placed by the transform of the object carrying it. What it needs
/// the others for — the pictures, what it lights — is [`crate::lamps`]'s.
pub(crate) fn place(light: &kreate_scene::Light, world: &kreate_math::DAffine3) -> PlacedLight {
    // A light points down its object's -Z: glTF's convention and Blender's.
    // Transformed by the linear part, and left un-normalised because the packer
    // normalises — a non-uniform scale means this is not unit length, and doing
    // it in one place is better than doing it in two.
    let direction = (world.matrix3 * kreate_math::DVec3::NEG_Z).as_vec3();

    // Which unit the renderer gets, and how much.
    //
    // `axial_candela` is the one place that knows how each kind's brightness
    // becomes an intensity measured from a point, and it answers `None` for
    // exactly one kind: the sun, which has no position to have an intensity
    // from. So the two arms below are "measured from a point" and "parallel",
    // which is precisely the distinction the renderer's `Falloff` draws — and a
    // kind added later that has no axial intensity lands in the arm that does
    // not divide by a distance, which is the safe side.
    let (falloff, scale) = match light.axial_candela() {
        Some(candela) => (Falloff::InverseSquare, candela),
        None => (Falloff::Parallel, light.effective_intensity()),
    };

    // The tint applied to whichever scalar the falloff needs.
    //
    // `Light::tinted_intensity` is the tint times the amount in the *kind's*
    // own unit, and for every kind but an area light that is the same number as
    // this. An area light's nits become candela through its area, as it stands in the
    // world: a panel scaled to twice the size gives twice the light, as the
    // path tracer has it.
    let face = face_of(light, world);
    let scale = match &face {
        Some(face) => light.effective_intensity() * f64::from(face.area()),
        None => scale,
    };
    let amount = light.tint().scaled(scale as f32).to_array();

    PlacedLight {
        falloff,
        position: world.translation,
        direction,
        amount,
        radius: match &face {
            Some(face) => (face.area() / std::f32::consts::PI).sqrt(),
            None => source_radius(light.kind),
        },
        angular_radius: match light.kind {
            // Radius, not diameter. The datablock stores the diameter because
            // that is what an almanac quotes; the shader wants the half-angle
            // because that is what it compares a dot product against.
            LightKind::Sun { angular_diameter } => (angular_diameter * 0.5) as f32,
            _ => 0.0,
        },
        cone: match light.kind {
            LightKind::Spot {
                cone_angle, blend, ..
            } => Some((cone_angle as f32, blend as f32)),
            // A narrow one is all in one shadow map; a wide one would be a
            // few texels of it, and has the six of a bulb.
            LightKind::Area { spread, .. } if spread < 2.0 => Some((spread as f32, 0.0)),
            _ => None,
        },
        cast_shadow: light.cast_shadow,
        affect_diffuse: light.affect_diffuse,
        affect_specular: light.affect_specular,
        // No end. Inverse square does not have one, and the distance past
        // which a lamp cannot change a pixel depends on the display it is being
        // looked at through — which the document does not know and this
        // function does not have. The renderer fills it in for the pass that
        // culls against it; when the datablock grows an artist-set distance, as
        // Blender's has, it arrives here instead.
        range: None,
        // The path tracer draws a panel for it instead. See `panel_at`.
        traced_as_geometry: matches!(light.kind, LightKind::Area { .. }),
        // A panel shines the way it faces: less aside, as less of it is seen
        // from there, and nothing behind. Taken for a bulb it lit the ceiling
        // it hangs from. A bulb's is as its file says, resampled to the
        // renderer's count, whatever the file had.
        profile: panel_of(light).map(panel_profile).or_else(|| {
            let p = light.profile.as_ref()?;
            (p.samples.len() >= 2).then(|| {
                let n = p.samples.len() - 1;
                std::array::from_fn(|i| {
                    let x =
                        i as f32 / (kreate_render::lights::PROFILE_SAMPLES - 1) as f32 * n as f32;
                    let k = (x.floor() as usize).min(n - 1);
                    let t = x - k as f32;
                    p.samples[k] * (1.0 - t) + p.samples[k + 1] * t
                })
            })
        }),
        face,
        ..Default::default()
    }
}

/// The surface an area light shines from, where it stands. `None` for the
/// others.
fn face_of(
    light: &kreate_scene::Light,
    world: &kreate_math::DAffine3,
) -> Option<kreate_render::lights::Face> {
    use kreate_scene::AreaShape;
    let LightKind::Area { shape, spread } = light.kind else {
        return None;
    };
    let (wide, high, round) = match shape {
        AreaShape::Rect { width, height } => (width * 0.5, height * 0.5, false),
        AreaShape::Ellipse { width, height } => (width * 0.5, height * 0.5, true),
        AreaShape::Disc { radius } => (radius, radius, true),
    };
    Some(kreate_render::lights::Face {
        across: (world.matrix3.x_axis * wide).as_vec3(),
        along: (world.matrix3.y_axis * high).as_vec3(),
        round,
        spread: spread as f32,
    })
}

/// How a panel's light falls off about the way it faces, as a lamp's profile.
fn panel_profile(
    panel: kreate_render::pathtrace::PtPanel,
) -> [f32; kreate_render::lights::PROFILE_SAMPLES] {
    let last = (kreate_render::lights::PROFILE_SAMPLES - 1) as f32;
    std::array::from_fn(|i| {
        let c = (i as f32 / last * std::f32::consts::PI).cos();
        c.max(0.0) * panel.beam(c)
    })
}

/// An area light's panel, for the path tracer: its outline in the light's own
/// XY plane, facing -Z the way the light shines, placed by `transform`, and
/// glowing with `radiance` — nits, the unit an area light's intensity is in.
pub struct AreaPanel {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<kreate_math::Vec3>,
    pub indices: Vec<u32>,
    pub transform: kreate_math::DAffine3,
    pub radiance: [f32; 3],
    /// How wide it shines, and what the light is let do.
    pub lamp: kreate_render::pathtrace::PtPanel,
}

/// An area light's panel where it stands. `None` for the other kinds.
///
/// What the path tracer lights an area light with: the surface it is, glowing
/// from its front, aimed at as any glowing surface is — rather than the point
/// in its middle that the rasterised view stands in for it.
pub(crate) fn panel_at(
    light: &kreate_scene::Light,
    world: &kreate_math::DAffine3,
) -> Option<AreaPanel> {
    use kreate_scene::AreaShape;
    let LightKind::Area { shape, .. } = light.kind else {
        return None;
    };
    let (positions, indices) = match shape {
        AreaShape::Rect { width, height } => {
            let (x, y) = ((width * 0.5) as f32, (height * 0.5) as f32);
            (
                vec![[-x, -y, 0.0], [x, -y, 0.0], [x, y, 0.0], [-x, y, 0.0]],
                vec![0, 2, 1, 0, 3, 2],
            )
        }
        AreaShape::Disc { radius } => ellipse(radius as f32, radius as f32),
        AreaShape::Ellipse { width, height } => {
            ellipse((width * 0.5) as f32, (height * 0.5) as f32)
        }
    };
    let normals = vec![kreate_math::Vec3::NEG_Z; positions.len()];
    Some(AreaPanel {
        positions,
        normals,
        indices,
        transform: *world,
        radiance: light.tinted_intensity().to_array(),
        lamp: panel_of(light)?,
    })
}

/// An ellipse of half-widths `a` and `b` as a fan of 32 triangles.
fn ellipse(a: f32, b: f32) -> (Vec<[f32; 3]>, Vec<u32>) {
    const SIDES: u32 = 32;
    let mut positions = vec![[0.0; 3]];
    let mut indices = Vec::new();
    for i in 0..SIDES {
        let t = i as f32 / SIDES as f32 * std::f32::consts::TAU;
        positions.push([a * t.cos(), b * t.sin(), 0.0]);
        indices.extend([0, 1 + i, 1 + (i + 1) % SIDES]);
    }
    (positions, indices)
}

/// How big the source is, in metres, for a soft shadow and a highlight.
///
/// An area light arrives as the disc of the same area, because the viewport
/// treats it as a point at its axial candela and a disc is the shape a soft
/// shadow is sampled from. A two-by-one panel and a one-point-six-metre disc
/// cast nearly the same penumbra, which is what this number is for; the exact
/// shape matters to the renderer's integral and not to a raster pass.
fn source_radius(kind: LightKind) -> f32 {
    match kind {
        LightKind::Point { radius } | LightKind::Spot { radius, .. } => radius as f32,
        // The sun's size is an angle, not a length. It travels in
        // `angular_radius`, and a length here would be meaningless.
        LightKind::Sun { .. } => 0.0,
        LightKind::Area { shape, .. } => (shape.area_m2() / std::f64::consts::PI).sqrt() as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_light_is_a_panel_to_the_path_tracer_and_not_a_lamp() {
        use kreate_scene::AreaShape;
        let (doc, placed) = one(LightKind::Area {
            shape: AreaShape::Rect {
                width: 2.0,
                height: 1.0,
            },
            spread: std::f64::consts::PI,
        });
        assert!(
            placed.traced_as_geometry,
            "the lamp sampling would count it twice"
        );
        let panels = crate::lamps::Lamps::of(&doc, &Default::default()).panels;
        assert_eq!(panels.len(), 1);
        let p = &panels[0];
        // Two by one, in its own plane, facing down its -Z.
        let (xs, ys): (Vec<f32>, Vec<f32>) = p.positions.iter().map(|v| (v[0], v[1])).unzip();
        assert_eq!(xs.iter().cloned().fold(f32::MIN, f32::max), 1.0);
        assert_eq!(ys.iter().cloned().fold(f32::MIN, f32::max), 0.5);
        assert!(p.normals.iter().all(|n| *n == kreate_math::Vec3::NEG_Z));
        assert!(p.radiance[0] > 0.0);
        // A point light is still a lamp.
        let (_, point) = one(LightKind::Point { radius: 0.1 });
        assert!(!point.traced_as_geometry);
    }
    use kreate_scene::document::{Object, ObjectData};
    use kreate_scene::{AreaShape, Light};

    /// A document with one light of `kind`, at the origin.
    fn one(kind: LightKind) -> (Document, PlacedLight) {
        let mut doc = Document::new();
        let id = doc.add_light(Light::of_kind("Lamp", kind));
        doc.add_object(Object::new("Lamp", ObjectData::Light(id)));
        let placed = placed_lights(&doc);
        assert_eq!(placed.len(), 1);
        (doc, placed[0])
    }

    #[test]
    fn a_scene_with_no_world_is_lit_only_by_its_lamps() {
        // Black, and not an invented ambient. A stand-in the user cannot turn
        // off is worse than a dark scene they can light.
        let doc = Document::new();
        assert_eq!(world_radiance(&doc), [0.0; 3]);
    }

    #[test]
    fn the_active_world_lights_the_scene_and_its_strength_is_applied() {
        let mut doc = Document::new();
        let id = doc.add_world(kreate_scene::World {
            background: kreate_scene::Background::Flat(kreate_math::SceneRgb::new(0.1, 0.2, 0.4)),
            strength: 2.0,
            ..kreate_scene::World::new("Studio")
        });
        // Present but not active: a document can hold a day setup and a night
        // one, and only the active one lights anything.
        assert_eq!(world_radiance(&doc), [0.0; 3]);

        doc.set_active_world(Some(id));
        let lit = world_radiance(&doc);
        assert!((lit[0] - 0.2).abs() < 1e-6, "{lit:?}");
        assert!((lit[2] - 0.8).abs() < 1e-6, "{lit:?}");
    }

    #[test]
    fn an_image_background_lights_nothing_yet() {
        // Sampling one is the IBL step, and it needs the archive's `images/`
        // layout first. Black is the honest answer until then — a flat colour
        // standing in for an HDRI would be a background that is the wrong
        // colour everywhere rather than an obviously missing one.
        let mut doc = Document::new();
        let image = doc.add_image(kreate_scene::Image::new(
            "sky",
            64,
            32,
            kreate_scene::PixelFormat::Rgba16F,
        ));
        let id = doc.add_world(kreate_scene::World {
            background: kreate_scene::Background::Image(image),
            ..kreate_scene::World::new("Sky")
        });
        doc.set_active_world(Some(id));
        assert_eq!(world_radiance(&doc), [0.0; 3]);
    }

    #[test]
    fn a_scene_with_no_camera_still_has_an_exposure() {
        // A scene being modelled usually has no camera yet, and it still has
        // to be lookable-at. Zero stops would be the wrong answer — that is
        // the default the photometric lights saturate at.
        let doc = Document::new();
        let exposure = shot_exposure(&doc, 24.0, kreate_math::DVec3::ZERO);
        assert!(exposure.is_finite());
        assert!(exposure < -5.0, "a default scene exposed at {exposure}");
    }

    #[test]
    fn the_scene_camera_sets_the_exposure() {
        // A property of the shot. Turning the aperture down two stops has to
        // darken the picture by two stops.
        let mut doc = Document::new();
        let id = doc.add_camera(kreate_scene::Camera {
            f_stop: Some(2.8),
            ..kreate_scene::Camera::new("Shot")
        });
        doc.add_object(Object::new("Shot", ObjectData::Camera(id)));
        let open = shot_exposure(&doc, 24.0, kreate_math::DVec3::ZERO);

        doc.camera_mut(id).expect("camera").f_stop = Some(5.6);
        let stopped_down = shot_exposure(&doc, 24.0, kreate_math::DVec3::ZERO);
        assert!(
            (open - stopped_down - 2.0).abs() < 1e-6,
            "{open} then {stopped_down}"
        );
    }

    #[test]
    fn a_picture_is_exposed_by_the_camera_it_is_taken_through() {
        // Two cameras, and the second opened up: not the first one's picture.
        let mut doc = Document::new();
        let mut add = |name: &str, stops: f64| {
            let id = doc.add_camera(kreate_scene::Camera {
                exposure_compensation: stops,
                ..kreate_scene::Camera::new(name)
            });
            doc.add_object(Object::new(name, ObjectData::Camera(id)))
        };
        let (plain, opened) = (add("Plain", 0.0), add("Opened", 2.0));
        let through = |id| {
            Metering::of(&doc, Some(id), None, 24.0, kreate_math::DVec3::ZERO)
                .shot(Some(500.0))
                .exposure
        };
        assert!((through(opened) - through(plain) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_room_in_the_studio_is_exposed_for_the_room() {
        let doc = Document::new();
        let studio = Studio::default().preview(&doc);
        let metering = Metering::of(&doc, None, Some(&studio), 24.0, kreate_math::DVec3::ZERO);
        // A part on the floor is shown as the studio is made to show it.
        for lux in [None, Some(12.0), Some(29.0), Some(60.0)] {
            let shot = metering.shot(lux);
            assert!(
                (shot.exposure as f32 - studio.exposure).abs() < 1e-4,
                "{shot:?}"
            );
        }
        // In a closed room its lamps do not reach, the picture says how dark.
        let shot = metering.shot(Some(0.5));
        assert!((shot.exposure - (std::f64::consts::PI / 0.5).log2()).abs() < 1e-9);
    }

    #[test]
    fn an_eye_takes_a_moment_to_get_used_to_another_room() {
        let mut eye = Adapting::default();
        // The first thing it sees, at once.
        assert_eq!(eye.to(1024.0, 0.0).round(), 1024.0);
        assert!(!eye.moving());
        // The noise in a reading is not followed.
        assert_eq!(eye.to(1060.0, 1.0).round(), 1024.0);
        // Three stops darker: under a second, and never past it.
        let mut last = 1024.0;
        let mut frames = 0;
        loop {
            let lux = eye.to(128.0, 1.0 / 60.0);
            assert!(lux <= last && lux >= 128.0, "{lux} after {last}");
            last = lux;
            frames += 1;
            if !eye.moving() {
                break;
            }
            assert!(frames < 100, "it never gets there");
        }
        assert!((30..60).contains(&frames), "{frames} frames");
        assert!(last < 128.0 * 1.1, "{last}");
        // Who only wants the picture as it is to be does not wait.
        let lux = eye.to(4096.0, f64::INFINITY);
        assert!(!eye.moving() && lux > 4096.0 / 1.1, "{lux}");
    }

    #[test]
    fn a_camera_told_of_its_lamps_sees_white_walls() {
        let mut doc = Document::new();
        let bulb = doc.add_light(kreate_scene::Light {
            temperature: Some(2700.0),
            ..kreate_scene::Light::of_kind("Bulb", LightKind::Point { radius: 0.03 })
        });
        let mut hung = Object::new("Bulb", ObjectData::Light(bulb));
        hung.transform.translation.z = 2.0;
        doc.add_object(hung);
        let mut seen = |kelvin: f64, preview: Option<&Preview>| {
            let camera = doc.add_camera(kreate_scene::Camera {
                white_balance: kelvin,
                ..kreate_scene::Camera::new("Shot")
            });
            let id = doc.add_object(Object::new("Shot", ObjectData::Camera(camera)));
            let metering = Metering::of(&doc, Some(id), preview, 24.0, kreate_math::DVec3::ZERO);
            metering.shot(None)
        };
        let as_it_is = seen(6500.0, None);
        assert_eq!(as_it_is.white, [1.0; 3]);
        let (told, by_itself) = (seen(2700.0, None), seen(0.0, None));
        assert_eq!(told.exposure, as_it_is.exposure, "as bright as before");
        assert!(told.white[0] < 0.7 && told.white[2] > 3.0, "{told:?}");
        for (a, b) in told.white.iter().zip(by_itself.white) {
            assert!((a / b - 1.0).abs() < 0.02, "{told:?} and {by_itself:?}");
        }
        // The studio's light is not the bulb's.
        let studio = crate::scenelights::material_preview(kreate_math::DQuat::IDENTITY);
        assert_eq!(seen(2700.0, Some(&studio)).white, [1.0; 3]);
    }

    #[test]
    fn the_rate_reaches_the_exposure() {
        // The shutter is stored as a fraction of a frame, so the same camera
        // is a different exposure at a different rate — which is correct, and
        // is why the rate has to be passed rather than assumed.
        let mut doc = Document::new();
        let id = doc.add_camera(kreate_scene::Camera::new("Shot"));
        doc.add_object(Object::new("Shot", ObjectData::Camera(id)));
        let slow = shot_exposure(&doc, 24.0, kreate_math::DVec3::ZERO);
        let fast = shot_exposure(&doc, 48.0, kreate_math::DVec3::ZERO);
        assert!((slow - fast - 1.0).abs() < 1e-6, "{slow} then {fast}");
    }

    #[test]
    fn a_point_light_arrives_in_candela_and_falls_off() {
        // Its stored unit is already what the renderer wants, so the number
        // must cross unchanged. A conversion here would be a rounding step for
        // nothing.
        let (_, placed) = one(LightKind::BULB);
        assert_eq!(placed.falloff, Falloff::InverseSquare);
        assert_eq!(placed.amount, [1000.0; 3]);
        assert_eq!(placed.radius, 0.05);
        assert_eq!(placed.cone, None);
    }

    #[test]
    fn a_sun_arrives_in_lux_and_does_not_fall_off() {
        // The one kind with no position to have an intensity from, which is
        // exactly the kind that must not be divided by a distance. A sun on the
        // inverse-square path would light the near side of a scene and not the
        // far.
        let (_, placed) = one(LightKind::SUN);
        assert_eq!(placed.falloff, Falloff::Parallel);
        assert_eq!(placed.amount, [20_000.0; 3]);
        // Its size is an angle, and a length would be meaningless.
        assert_eq!(placed.radius, 0.0);
        let half = (LightKind::SUN_ANGULAR_DIAMETER * 0.5) as f32;
        assert!((placed.angular_radius - half).abs() < 1e-9);
    }

    #[test]
    fn an_area_lights_nits_become_candela_through_its_area() {
        // The conversion that would otherwise have to happen per pixel, and the
        // reason it happens here: it needs the area of an ellipse.
        //
        // A one-by-two-metre panel at 500 nits is 1000 candela along its
        // normal, which is the same brightness as a 1000 cd bulb — so switching
        // kinds asks about the shadow rather than about exposure.
        let mut doc = Document::new();
        let mut panel = Light::of_kind(
            "Softbox",
            LightKind::Area {
                shape: AreaShape::Rect {
                    width: 1.0,
                    height: 2.0,
                },
                spread: std::f64::consts::PI,
            },
        );
        panel.intensity = 500.0;
        let id = doc.add_light(panel);
        doc.add_object(Object::new("Softbox", ObjectData::Light(id)));

        let placed = placed_lights(&doc)[0];
        assert_eq!(placed.falloff, Falloff::InverseSquare);
        assert!(
            (placed.amount[0] - 1000.0).abs() < 1e-3,
            "{:?}",
            placed.amount
        );

        // And the source arrives as the disc of the same area, which is what a
        // soft shadow is sampled from.
        let expected = (2.0f64 / std::f64::consts::PI).sqrt() as f32;
        assert!((placed.radius - expected).abs() < 1e-6, "{}", placed.radius);
    }

    #[test]
    fn exposure_reaches_the_renderer_for_every_kind() {
        // Because the renderer has no second exposure to apply, and the two
        // exposures in the product must not both be applied to the same light.
        //
        // Every kind, and a falsification sweep is why. This test used to use a
        // point light only, which goes through `axial_candela` — and that
        // already folds the exposure in. Dropping the exposure from the *sun's*
        // arm survived, because the sun's amount comes from
        // `effective_intensity` and nothing here went down that path.
        for kind in LightKind::ALL {
            let mut doc = Document::new();
            let mut lamp = Light::of_kind("Lamp", kind);
            lamp.intensity = 100.0;
            let id = doc.add_light(lamp);
            doc.add_object(Object::new("Lamp", ObjectData::Light(id)));
            let flat = placed_lights(&doc)[0].amount[0];

            let mut doc = Document::new();
            let mut lamp = Light::of_kind("Lamp", kind);
            lamp.intensity = 100.0;
            lamp.exposure = 2.0;
            let id = doc.add_light(lamp);
            doc.add_object(Object::new("Lamp", ObjectData::Light(id)));
            let raised = placed_lights(&doc)[0].amount[0];

            // Two stops is four times the light, whatever the unit.
            assert!(
                (raised - flat * 4.0).abs() < flat * 1e-4,
                "{}: {flat} then {raised}",
                kind.id()
            );
        }
    }

    #[test]
    fn the_tint_is_applied_and_is_not_an_amount_of_light_on_its_own() {
        let mut doc = Document::new();
        let mut warm = Light::of_kind("Warm", LightKind::BULB);
        warm.color = kreate_math::SceneRgb::new(1.0, 0.5, 0.25);
        warm.intensity = 400.0;
        let id = doc.add_light(warm);
        doc.add_object(Object::new("Warm", ObjectData::Light(id)));

        let placed = placed_lights(&doc)[0];
        assert!((placed.amount[0] - 400.0).abs() < 1e-3);
        assert!((placed.amount[1] - 200.0).abs() < 1e-3);
        assert!((placed.amount[2] - 100.0).abs() < 1e-3);
    }

    #[test]
    fn a_light_points_down_its_objects_negative_z() {
        // glTF's convention and Blender's. An object with no rotation points
        // straight down, which is what a new lamp should do.
        let (_, placed) = one(LightKind::BULB);
        assert!((placed.direction - glam::Vec3::NEG_Z).length() < 1e-6);

        // Turned a quarter turn about X, it points along -Y.
        let mut doc = Document::new();
        let id = doc.add_light(Light::of_kind("Lamp", LightKind::SUN));
        let mut object = Object::new("Lamp", ObjectData::Light(id));
        object.transform.rotation = glam::DQuat::from_rotation_x(-std::f64::consts::FRAC_PI_2);
        doc.add_object(object);

        let placed = placed_lights(&doc)[0];
        assert!(
            (placed.direction - glam::Vec3::NEG_Y).length() < 1e-6,
            "{:?}",
            placed.direction
        );
    }

    #[test]
    fn a_light_is_placed_by_its_world_transform_and_not_its_local_one() {
        // A lamp parented to a rig moves with the rig. Reading the local
        // transform would leave every rigged light at the origin, and the
        // symptom is a scene that lights from the wrong place with nothing
        // obviously wrong in the outliner.
        let mut doc = Document::new();
        let id = doc.add_light(Light::of_kind("Lamp", LightKind::BULB));
        let rig = doc.add_object(Object::new("Rig", ObjectData::Empty));
        let lamp = doc.add_object(Object::new("Lamp", ObjectData::Light(id)));
        doc.set_parent(lamp, Some(rig)).expect("parent");
        doc.object_mut(rig).expect("rig").transform.translation =
            kreate_math::DVec3::new(0.0, 0.0, 7.0);

        assert_eq!(placed_lights(&doc)[0].position.z, 7.0);
    }

    #[test]
    fn a_spots_cone_travels_as_the_full_angle_and_the_blend() {
        // The renderer turns them into two cosines, which is its business. What
        // matters here is that both numbers arrive: a cone with no blend and a
        // blend with no cone are both wrong in ways that look deliberate.
        let (_, placed) = one(LightKind::LAMP);
        let (angle, blend) = placed.cone.expect("a spot has a cone");
        assert!((angle - 45f32.to_radians()).abs() < 1e-6, "{angle}");
        assert!((blend - 0.15).abs() < 1e-6, "{blend}");
    }

    /// An area light of a square metre, `spread` wide.
    fn panel(spread: f64) -> LightKind {
        LightKind::Area {
            shape: AreaShape::Rect {
                width: 1.0,
                height: 1.0,
            },
            spread,
        }
    }

    #[test]
    fn only_what_shines_one_way_gets_a_cone() {
        // A cone on a point light would darken most of the scene, and a cone
        // on a sun would darken all of it.
        for kind in [LightKind::BULB, LightKind::SUN, LightKind::PANEL] {
            let (_, placed) = one(kind);
            assert_eq!(placed.cone, None, "{} got a cone", kind.id());
        }
        // A panel told to shine narrowly has the shadow of a spot.
        let (_, placed) = one(panel(1.0));
        assert_eq!(placed.cone, Some((1.0, 0.0)));
    }

    #[test]
    fn an_area_light_shines_the_way_it_faces() {
        // Facing down from the origin, and metered: as much light as the
        // panel gives there, for the picture and for how it is exposed.
        let lux = |spread: f64, x: f64, z: f64| {
            let (doc, _) = one(panel(spread));
            let at = kreate_math::DVec3::new(x, 0.0, z);
            metered_illuminance(&doc, at).unwrap_or(0.0)
        };
        let every_way = std::f64::consts::PI;
        let ahead = lux(every_way, 0.0, -2.0);
        assert!(ahead > 0.0);
        assert_eq!(lux(every_way, 0.0, 2.0), 0.0, "it lights what is behind it");
        // Sixty degrees aside and as far away, half of its face is seen.
        let (aside, down) = (3f64.sqrt(), -1.0);
        let half = lux(every_way, aside, down) / ahead;
        assert!((half - 0.5).abs() < 0.01, "{half} of it aside");
        // A spread takes nothing from the middle, and all that is past it.
        for spread in [2.5, 1.5] {
            let middle = lux(spread, 0.0, -2.0) / ahead;
            assert!((middle - 1.0).abs() < 1e-3, "{middle} of it ahead");
        }
        assert!(lux(2.5, aside, down) / ahead < half * 0.5);
        assert_eq!(lux(1.5, aside, down), 0.0, "light past the spread");
    }

    #[test]
    fn the_switches_cross_unchanged() {
        // The lighting cheats. A rim light that must not blow out a highlight
        // is an ordinary request, and one dropped here would be faked with
        // geometry instead.
        let mut doc = Document::new();
        let mut rim = Light::of_kind("Rim", LightKind::PANEL);
        rim.cast_shadow = false;
        rim.affect_diffuse = false;
        rim.visible_to_camera = false;
        let id = doc.add_light(rim);
        doc.add_object(Object::new("Rim", ObjectData::Light(id)));

        let placed = placed_lights(&doc)[0];
        assert!(!placed.cast_shadow);
        assert!(!placed.affect_diffuse);
        assert!(placed.affect_specular);
        // And to the path tracer, on the panel it has for the lamp.
        let lamp = crate::lamps::Lamps::of(&doc, &Default::default()).panels[0].lamp;
        assert!(!lamp.cast_shadow);
        assert!(!lamp.affect_diffuse);
        assert!(lamp.affect_specular);
        assert!(!lamp.seen);
        assert_eq!(lamp.spread, std::f32::consts::PI);
    }

    #[test]
    fn a_hidden_light_does_not_reach_the_renderer() {
        // `lit_by` skips invisible objects, and this is the test that says the
        // app relies on that rather than filtering again itself. Two filters
        // are two places to forget one.
        let mut doc = Document::new();
        let id = doc.add_light(Light::of_kind("Lamp", LightKind::BULB));
        let lamp = doc.add_object(Object::new("Lamp", ObjectData::Light(id)));
        assert_eq!(placed_lights(&doc).len(), 1);

        doc.object_mut(lamp).expect("lamp").visible = false;
        assert!(placed_lights(&doc).is_empty());
    }

    #[test]
    fn two_objects_sharing_one_bulb_are_two_lights() {
        // The datablock is shared; the placements are not. A join that
        // deduplicated by datablock would light the scene from one of the two
        // positions and drop the other.
        let mut doc = Document::new();
        let bulb = doc.add_light(Light::of_kind("Bulb", LightKind::BULB));
        let mut left = Object::new("Left", ObjectData::Light(bulb));
        left.transform.translation = kreate_math::DVec3::new(-3.0, 0.0, 0.0);
        doc.add_object(left);
        let mut right = Object::new("Right", ObjectData::Light(bulb));
        right.transform.translation = kreate_math::DVec3::new(3.0, 0.0, 0.0);
        doc.add_object(right);

        let placed = placed_lights(&doc);
        assert_eq!(placed.len(), 2);
        let xs: Vec<f64> = placed.iter().map(|l| l.position.x).collect();
        assert!(xs.contains(&-3.0) && xs.contains(&3.0), "{xs:?}");
        // And they are the same light otherwise, because they are one bulb.
        assert_eq!(placed[0].amount, placed[1].amount);
    }

    #[test]
    fn a_scene_with_no_lights_is_an_empty_list_and_not_a_default_one() {
        // A renderer handed a stand-in light would light every unlit scene, and
        // the user would have no way to turn it off.
        let mut doc = Document::new();
        assert!(placed_lights(&doc).is_empty());
        doc.add_mesh_object("Cube", kreate_mesh::primitives::cube(1.0));
        assert!(placed_lights(&doc).is_empty());
    }
}
