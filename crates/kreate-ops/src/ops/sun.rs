//! The sun where it stands in the sky over a place, on a day, at an hour:
//! what an architect checks a window, a garden or a neighbour's shade by.

use kreate_math::{DQuat, DVec3, SceneRgb, Srgb};
use kreate_reflect::{OpParams as _, PropertyMap};
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::{Background, DocMut, Document, Light, LightKind, ObjectId, World};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

const DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// How high the sun's middle is when its edge shows on the horizon, with the
/// air bending its light.
const RISE: f64 = -0.833 * std::f64::consts::PI / 180.0;

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SunPositionParams {
    /// North of the equator; south is negative.
    #[param(min = -1.57, max = 1.57, unit = "angle")]
    pub latitude: f64,
    /// East of Greenwich; west is negative.
    #[param(min = -3.2, max = 3.2, unit = "angle")]
    pub longitude: f64,
    #[param(min = 1, max = 12)]
    pub month: u32,
    #[param(min = 1, max = 31)]
    pub day: u32,
    /// The time on the clock there: 13.5 is half past one.
    #[param(min = 0.0, max = 24.0)]
    pub hour: f64,
    /// How far that clock is ahead of UTC, in hours, summer time included.
    #[param(min = -12.0, max = 14.0)]
    pub utc_offset: f64,
    /// Which way north is on the plan, counterclockwise from +Y.
    #[param(unit = "angle")]
    pub north: f64,
    /// Sets the brightness and the colour by how high it is: warm and weak
    /// when low, none at night; and a clear sky with it, unless another was
    /// chosen. Off, all of it is left as it is.
    pub daylight: bool,
}

impl Default for SunPositionParams {
    fn default() -> Self {
        Self {
            latitude: 37.57_f64.to_radians(),
            longitude: 126.98_f64.to_radians(),
            month: 6,
            day: 21,
            hour: 14.0,
            utc_offset: 9.0,
            north: 0.0,
            daylight: true,
        }
    }
}

/// Where the sun is, and its day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunSky {
    /// Above the horizon, in radians; under it is negative.
    pub elevation: f64,
    /// Clockwise from north, in radians.
    pub azimuth: f64,
    /// Rise and set by the same clock, in hours. `None` where it does not
    /// cross the horizon that day.
    pub day: Option<(f64, f64)>,
}

/// The sun's declination and how far a sundial is ahead of the clock, in
/// minutes: the Fourier series NOAA's solar calculator gives, within a
/// quarter of a degree.
fn season(day_of_year: f64, utc_hour: f64) -> (f64, f64) {
    let g = std::f64::consts::TAU / 365.0 * (day_of_year - 1.0 + (utc_hour - 12.0) / 24.0);
    let (s1, c1) = g.sin_cos();
    let (s2, c2) = (2.0 * g).sin_cos();
    let (s3, c3) = (3.0 * g).sin_cos();
    let ahead = 229.18 * (0.000075 + 0.001868 * c1 - 0.032077 * s1 - 0.014615 * c2 - 0.040849 * s2);
    let declination = 0.006918 - 0.399912 * c1 + 0.070257 * s1 - 0.006758 * c2 + 0.000907 * s2
        - 0.002697 * c3
        + 0.00148 * s3;
    (declination, ahead)
}

impl SunPositionParams {
    /// The last day of a month a day past its end is taken as.
    fn day_of_year(&self) -> f64 {
        let month = (self.month.clamp(1, 12) - 1) as usize;
        let before: u32 = DAYS[..month].iter().sum();
        (before + self.day.clamp(1, DAYS[month])) as f64
    }

    /// Towards the sun: east, north, up.
    fn towards(&self) -> DVec3 {
        let utc = self.hour - self.utc_offset;
        let (dec, ahead) = season(self.day_of_year(), utc);
        let minutes = utc * 60.0 + ahead + 4.0 * self.longitude.to_degrees();
        let turn = (minutes / 4.0 - 180.0).to_radians();
        let ((sl, cl), (sd, cd), (st, ct)) =
            (self.latitude.sin_cos(), dec.sin_cos(), turn.sin_cos());
        DVec3::new(-cd * st, cl * sd - sl * cd * ct, sl * sd + cl * cd * ct).normalize()
    }

    pub fn sky(&self) -> SunSky {
        let to = self.towards();
        let noon_utc = 12.0 - self.longitude.to_degrees() / 15.0;
        let (dec, ahead) = season(self.day_of_year(), noon_utc);
        let half = (RISE.sin() - self.latitude.sin() * dec.sin())
            / (self.latitude.cos() * dec.cos()).max(1e-9);
        let noon = noon_utc - ahead / 60.0 + self.utc_offset;
        let day = (half.abs() < 1.0).then(|| {
            let half = half.acos().to_degrees() / 15.0;
            (
                (noon - half).rem_euclid(24.0),
                (noon + half).rem_euclid(24.0),
            )
        });
        SunSky {
            elevation: to.z.clamp(-1.0, 1.0).asin(),
            azimuth: to.x.atan2(to.y).rem_euclid(std::f64::consts::TAU),
            day,
        }
    }
}

/// How much of an overhead sun's light is left at a height, and its colour:
/// what the longer way through the air takes, most from the blue.
fn through_air(elevation: f64) -> Option<(f64, SceneRgb)> {
    if elevation <= RISE {
        return None;
    }
    let high = elevation.max(0.0);
    let air = 1.0 / (high.sin() + 0.50572 * (high.to_degrees() + 6.07995).powf(-1.6364));
    let more = (air - 1.0).max(0.0);
    let kept = |by: f64| (-by * more).exp() as f32;
    // Relative to the red, which loses the least.
    let color = SceneRgb::new(1.0, kept(0.05), kept(0.14));
    Some(((-0.21 * more).exp(), color))
}

/// A clear sky with the sun at a height, all of one colour: the mean of its
/// blue and its paler rim, daylight of some 13,000 K. On level ground it gives
/// 800 lux with the sun on the horizon and 16,300 with it overhead, beside the
/// sun's own 100,000. After sunset it is two hundred times less for every six
/// degrees, down to what an empty scene has.
fn clear_sky(elevation: f64) -> World {
    let color = Srgb::new(0.72, 0.82, 1.0).as_reflectance();
    let luminance = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    let ground = 800.0 + 15_500.0 * elevation.sin().max(0.0).sqrt();
    let dusk = (0.9 * elevation.to_degrees().min(0.0)).exp();
    World {
        background: Background::Flat(color),
        strength: (ground * dusk / std::f64::consts::PI).max(0.05) / f64::from(luminance),
        ..World::default()
    }
}

/// Whether nobody has chosen the scene's sky: it has none, a new scene's, or
/// the one that came with where this sun `was` — with the daylight off since,
/// the clear sky of any height.
fn sky_is_free(d: &Document, was: Option<&SunPositionParams>) -> bool {
    let Some(world) = d.active_world().and_then(|id| d.world(id)) else {
        return true;
    };
    let same = |other: &World| match (world.flat_radiance(), other.flat_radiance()) {
        (Some(a), Some(b)) => (a.to_array().iter())
            .zip(b.to_array())
            .all(|(a, b)| (a - b).abs() <= 1e-3 * b),
        _ => false,
    };
    let its_own = |p: &SunPositionParams| {
        let sky = clear_sky(p.sky().elevation);
        same(&sky) || (!p.daylight && world.background == sky.background)
    };
    world.linkage.is_editable() && (same(&World::default()) || was.is_some_and(its_own))
}

fn is_sun(d: &Document, id: ObjectId) -> bool {
    d.object(id).is_some_and(|o| {
        o.linkage.is_editable()
            && matches!(o.data, ObjectData::Light(l)
                if d.light(l).is_some_and(|l| matches!(l.kind, LightKind::Sun { .. })))
    })
}

/// The sun to move: the active one, or else the scene's first.
fn sun_of(d: &Document) -> Option<ObjectId> {
    let active = d.selection.active.filter(|id| is_sun(d, *id));
    active.or_else(|| d.objects().map(|(id, _)| id).find(|id| is_sun(d, *id)))
}

/// The place and time a sun was last put by, from its own line.
pub fn sun_params(object: &Object) -> Option<SunPositionParams> {
    let line = object.generator.as_deref()?;
    let mut registry = crate::OperatorRegistry::new();
    registry.register::<SunPosition>();
    let call = crate::script::parse_call(&registry, line).ok()?;
    let mut params = PropertyMap::new();
    for desc in registry.get(call.op_id)?.schema {
        if let Some(value) = call.params.get(desc.name) {
            params.set(desc.name, desc.clamp(value.clone()));
        }
    }
    Some(SunPositionParams::from_map(&params))
}

/// Puts the sun where it is over a place at a day and an hour, with a clear
/// sky to go with it. With no sun in the scene it adds one.
pub struct SunPosition;

impl Operator for SunPosition {
    type Params = SunPositionParams;
    fn id() -> &'static str {
        "light.sun_position"
    }
    fn label() -> &'static str {
        "Sun by Place and Time"
    }
    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, _given: &PropertyMap) -> Option<Self::Params> {
        sun_params(doc.object(sun_of(doc)?)?)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let numbers = [
            params.latitude,
            params.longitude,
            params.hour,
            params.utc_offset,
            params.north,
        ];
        if !numbers.iter().all(|n| n.is_finite()) {
            return Err(OpError::Failed("the place and time are numbers".into()));
        }
        let d = doc.document_mut();
        let id = sun_of(d).unwrap_or_else(|| {
            let light = d.add_light(Light::sun("Sun"));
            let name = d.unique_object_name("Sun");
            let mut o = Object::new(name, ObjectData::Light(light));
            o.transform.translation = DVec3::new(0.0, 0.0, 4.0);
            d.add_object(o)
        });
        let was = d.object(id).and_then(sun_params);
        let world = DQuat::from_rotation_z(params.north) * params.towards();
        // It shines along its own -Z. Turned in two steps, so its own X stays
        // level and nothing spins as the day goes by.
        let turn = DQuat::from_rotation_z(world.x.atan2(-world.y))
            * DQuat::from_rotation_x(world.z.clamp(-1.0, 1.0).acos());
        let above = d.above(id).to_scale_rotation_translation().1;
        let mut light = None;
        if let Some(o) = d.object_mut(id) {
            o.transform.rotation = (above.inverse() * turn).normalize();
            o.generator = Some(params.to_map().to_script_call(Self::id()));
            if let ObjectData::Light(l) = o.data {
                light = Some(l);
            }
        }
        if let Some(light) = light
            .filter(|_| params.daylight)
            .and_then(|l| d.light_mut(l))
        {
            let full = LightKind::SUN.default_intensity();
            let (part, color) =
                through_air(params.sky().elevation).unwrap_or((0.0, SceneRgb::new(1.0, 1.0, 1.0)));
            light.intensity = full * part;
            light.color = color;
        }
        if params.daylight && sky_is_free(d, was.as_ref()) {
            let sky = clear_sky(params.sky().elevation);
            if let Some(world) = super::object::the_world(d) {
                world.background = sky.background;
                world.strength = sky.strength;
            }
        }
        d.selection.clear();
        d.selection.add(id);
        Ok(OpResult::Finished)
    }
}

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<SunPosition>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::OperatorRegistry;

    fn run(line: &str, doc: &mut Document) -> ObjectId {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut call = crate::script::parse_call(&r, line).unwrap();
        let ctx = Context { mode: Mode::Object };
        r.get(call.op_id)
            .unwrap()
            .fill_from_current(&ctx, doc, &mut call.params);
        History::new()
            .dispatch(&r, doc, &ctx, call.op_id, &call.params)
            .unwrap();
        doc.selection.active.unwrap()
    }

    #[track_caller]
    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() < by, "{a} is not {b}");
    }

    #[test]
    fn the_sun_is_where_the_almanac_has_it() {
        // Seoul's summer noon: 90 - 37.57 + 23.44 up, due south at 12:34.
        let mut p = SunPositionParams {
            hour: 12.0 + 34.0 / 60.0,
            ..Default::default()
        };
        near(p.sky().elevation.to_degrees(), 75.87, 0.3);
        near(p.sky().azimuth.to_degrees(), 180.0, 2.0);
        let (rise, set) = p.sky().day.unwrap();
        near(rise, 5.0 + 11.0 / 60.0, 0.05);
        near(set, 19.0 + 57.0 / 60.0, 0.05);
        // Its winter noon.
        (p.month, p.day) = (12, 22);
        near(p.sky().elevation.to_degrees(), 29.0, 0.4);
        // In the morning it is in the east, in the evening the west.
        p.hour = 9.0;
        assert!(p.towards().x > 0.5);
        p.hour = 16.0;
        assert!(p.towards().x < -0.5);
        // South of the equator noon is in the north; the poles have days
        // without a night.
        let sydney = SunPositionParams {
            latitude: (-33.87_f64).to_radians(),
            longitude: 151.21_f64.to_radians(),
            utc_offset: 10.0,
            hour: 12.0,
            ..Default::default()
        };
        assert!(sydney.towards().y > 0.5);
        let north = SunPositionParams {
            latitude: 80_f64.to_radians(),
            ..Default::default()
        };
        assert_eq!(north.sky().day, None);
    }

    #[test]
    fn a_sun_shines_from_there_and_remembers_it() {
        let mut doc = Document::new();
        let id = run(
            "kreate.ops.light.sun_position(month=3, day=20, hour=12.6)",
            &mut doc,
        );
        let shines = |doc: &Document| doc.world_transform(id).transform_vector3(DVec3::NEG_Z);
        // Down and to the north, from the south.
        let down = shines(&doc);
        assert!(down.y > 0.5 && down.z < -0.7, "{down}");
        // A line that names only the hour keeps the day and the place.
        assert_eq!(
            run("kreate.ops.light.sun_position(hour=17.5)", &mut doc),
            id
        );
        let p = sun_params(doc.object(id).unwrap()).unwrap();
        assert_eq!((p.month, p.day, p.hour), (3, 20, 17.5));
        let down = shines(&doc);
        assert!(down.x > 0.9 && down.z > -0.4, "{down}");
        // Low, it is warm and weak; at night it is out.
        let light = |doc: &Document| match doc.object(id).unwrap().data {
            ObjectData::Light(l) => doc.light(l).unwrap().clone(),
            _ => unreachable!(),
        };
        let low = light(&doc);
        assert!(low.intensity < 15_000.0 && low.color.b < low.color.r * 0.8);
        run("kreate.ops.light.sun_position(hour=1)", &mut doc);
        assert_eq!(light(&doc).intensity, 0.0);
        // Turning the plan's north turns it.
        run(
            "kreate.ops.light.sun_position(hour=12.6, north=90deg)",
            &mut doc,
        );
        assert!(shines(&doc).x < -0.5);
    }

    #[test]
    fn a_clear_sky_goes_with_the_sun_until_another_is_chosen() {
        let mut doc = Document::new();
        let sky = |doc: &Document| {
            let world = doc.world(doc.active_world().unwrap()).unwrap();
            world.flat_radiance().unwrap()
        };
        // High, it is a blue of thousands of nits: beside a sun, less is black.
        run("kreate.ops.light.sun_position(hour=12.5)", &mut doc);
        let noon = sky(&doc);
        assert!(noon.g > 3_000.0 && noon.g < 10_000.0, "{noon:?}");
        assert!(noon.b > noon.g && noon.g > noon.r);
        // It goes down with the sun, and at night it is out; there is one of it.
        run("kreate.ops.light.sun_position(hour=19)", &mut doc);
        let low = sky(&doc);
        assert!(low.g > 100.0 && low.g < 0.6 * noon.g, "{low:?}");
        run("kreate.ops.light.sun_position(hour=1)", &mut doc);
        assert!(sky(&doc).b < 0.2);
        assert_eq!(doc.world_count(), 1);
        // The brightness left alone, the sky is too, and taken up again with it.
        let (off, on) = ("hour=12.5, daylight=False", "daylight=True");
        let put = |with: &str| format!("kreate.ops.light.sun_position({with})");
        run(&put(off), &mut doc);
        assert!(sky(&doc).b < 0.2);
        run(&put(on), &mut doc);
        assert_eq!(sky(&doc), noon);
        // One that was chosen stays, if only its strength was.
        for chosen in ["strength=700", "color=(0.9, 0.5, 0.3)"] {
            let line = format!("kreate.ops.world.set_properties({chosen})");
            run(&line, &mut doc);
            let chosen = sky(&doc);
            run(&put("hour=17"), &mut doc);
            assert_eq!(sky(&doc), chosen);
        }
        run(&put(off), &mut doc);
        let chosen = sky(&doc);
        run(&put(on), &mut doc);
        assert_eq!(sky(&doc), chosen);

        // A new document's dim grey is nobody's choice; a picture is one.
        let mut doc = Document::new();
        let world = doc.add_world(World::new("World"));
        doc.set_active_world(Some(world));
        run("kreate.ops.light.sun_position(hour=12.5)", &mut doc);
        assert_eq!(sky(&doc), noon);
        let format = kreate_scene::PixelFormat::Rgba8;
        let picture = doc.add_image(kreate_scene::Image::new("Sky", 4, 4, format));
        doc.world_mut(world).unwrap().background = Background::Image(picture);
        run("kreate.ops.light.sun_position(hour=17)", &mut doc);
        let kept = doc.world(world).unwrap();
        assert_eq!(kept.background, Background::Image(picture));
    }

    #[test]
    fn a_sun_under_a_turned_parent_shines_the_same() {
        let mut doc = Document::new();
        let id = run("kreate.ops.light.sun_position()", &mut doc);
        let before = doc.world_transform(id).transform_vector3(DVec3::NEG_Z);
        let mut empty = Object::new("Site".to_string(), ObjectData::Empty);
        empty.transform.rotation = DQuat::from_rotation_z(1.0);
        let parent = doc.add_object(empty);
        doc.object_mut(id).unwrap().parent = Some(parent);
        run("kreate.ops.light.sun_position()", &mut doc);
        let after = doc.world_transform(id).transform_vector3(DVec3::NEG_Z);
        assert!((before - after).length() < 1e-9, "{before} {after}");
    }
}
