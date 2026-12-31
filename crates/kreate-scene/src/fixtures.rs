//! Lamps as they are bought: what a shelf of them has on its boxes.
//!
//! A light here is a shape, so much light and a colour. What a person knows is
//! "a 60 watt bulb", "the 60 by 60 panel in an office ceiling", "a softbox".
//! These are those, by the numbers their makers give: lumens, kelvin, beam
//! angles and sizes. The household bulbs' lumens are the steps the trade gives
//! for the filament lamps they replace.

use std::f64::consts::PI;

use crate::light::{AreaShape, Light, LightKind};

/// How much light a lamp gives, as its maker says it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    Lumens(f64),
    /// How bright its face is: a screen's.
    Nits(f64),
    /// What lands square to it: the sun's and the moon's.
    Lux(f64),
}

/// What a lamp is found under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Home,
    Office,
    Spot,
    Street,
    Studio,
    Sky,
}

impl Family {
    pub const ALL: [Self; 6] = [
        Self::Home,
        Self::Office,
        Self::Spot,
        Self::Street,
        Self::Studio,
        Self::Sky,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Office => "Office",
            Self::Spot => "Spotlights",
            Self::Street => "Street",
            Self::Studio => "Studio",
            Self::Sky => "Sky",
        }
    }
}

/// One lamp of the shelf.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fixture {
    /// What a script calls it.
    pub id: &'static str,
    pub name: &'static str,
    pub family: Family,
    pub kind: LightKind,
    pub power: Power,
    pub kelvin: f64,
}

const fn bulb(id: &'static str, name: &'static str, lumens: f64, kelvin: f64) -> Fixture {
    Fixture {
        id,
        name,
        family: Family::Home,
        kind: LightKind::Point { radius: 0.03 },
        power: Power::Lumens(lumens),
        kelvin,
    }
}

const fn spot(
    id: &'static str,
    name: &'static str,
    family: Family,
    (degrees, blend, radius): (f64, f64, f64),
    lumens: f64,
    kelvin: f64,
) -> Fixture {
    Fixture {
        id,
        name,
        family,
        kind: LightKind::Spot {
            radius,
            cone_angle: degrees * PI / 180.0,
            blend,
        },
        power: Power::Lumens(lumens),
        kelvin,
    }
}

/// A flat one, `width` by `height`, or round where `height` is nought; its
/// light held to `degrees` from side to side.
const fn flat(
    id: &'static str,
    name: &'static str,
    family: Family,
    (width, height, degrees): (f64, f64, f64),
    power: Power,
    kelvin: f64,
) -> Fixture {
    let shape = if height > 0.0 {
        AreaShape::Rect { width, height }
    } else {
        AreaShape::Disc {
            radius: width * 0.5,
        }
    };
    Fixture {
        id,
        name,
        family,
        kind: LightKind::Area {
            shape,
            spread: degrees * PI / 180.0,
        },
        power,
        kelvin,
    }
}

const fn sky(id: &'static str, name: &'static str, lux: f64, kelvin: f64) -> Fixture {
    Fixture {
        id,
        name,
        family: Family::Sky,
        kind: LightKind::SUN,
        power: Power::Lux(lux),
        kelvin,
    }
}

use Family::{Home, Office, Spot, Street, Studio};
use Power::{Lumens, Nits};

/// The shelf.
pub const FIXTURES: &[Fixture] = &[
    Fixture {
        kind: LightKind::Point { radius: 0.006 },
        ..bulb("candle", "Candle", 12.0, 1900.0)
    },
    bulb("bulb_25w", "Bulb 25 W", 250.0, 2700.0),
    bulb("bulb_40w", "Bulb 40 W", 470.0, 2700.0),
    bulb("bulb_60w", "Bulb 60 W", 806.0, 2700.0),
    bulb("bulb_75w", "Bulb 75 W", 1055.0, 2700.0),
    bulb("bulb_100w", "Bulb 100 W", 1521.0, 2700.0),
    bulb("bulb_neutral", "Bulb, Neutral White", 806.0, 4000.0),
    bulb("bulb_daylight", "Bulb, Daylight", 806.0, 6500.0),
    Fixture {
        kind: LightKind::Point { radius: 0.15 },
        ..bulb("globe_pendant", "Globe Pendant", 1500.0, 3000.0)
    },
    flat(
        "ceiling_round",
        "Round Ceiling Light",
        Home,
        (0.5, 0.0, 180.0),
        Lumens(3600.0),
        4000.0,
    ),
    flat(
        "led_strip",
        "LED Strip, 1 m",
        Home,
        (1.0, 0.01, 180.0),
        Lumens(1000.0),
        3000.0,
    ),
    flat(
        "television",
        "Television, 55 in",
        Home,
        (1.21, 0.68, 180.0),
        Nits(300.0),
        6500.0,
    ),
    flat(
        "led_panel_60",
        "LED Panel 60 × 60",
        Office,
        (0.595, 0.595, 180.0),
        Lumens(3600.0),
        4000.0,
    ),
    flat(
        "led_panel_120",
        "LED Panel 120 × 30",
        Office,
        (1.195, 0.295, 180.0),
        Lumens(3600.0),
        4000.0,
    ),
    flat(
        "tube_t8",
        "Tube T8, 1.2 m",
        Office,
        (1.2, 0.026, 180.0),
        Lumens(2500.0),
        4000.0,
    ),
    flat(
        "linear_pendant",
        "Linear Pendant",
        Office,
        (1.5, 0.05, 120.0),
        Lumens(4000.0),
        4000.0,
    ),
    flat(
        "high_bay",
        "High Bay",
        Office,
        (0.35, 0.0, 120.0),
        Lumens(20_000.0),
        5000.0,
    ),
    spot(
        "downlight",
        "Downlight",
        Spot,
        (90.0, 0.6, 0.04),
        800.0,
        3000.0,
    ),
    spot(
        "gu10",
        "GU10 Spot, 36°",
        Spot,
        (72.0, 0.75, 0.025),
        400.0,
        2700.0,
    ),
    spot(
        "track_spot",
        "Track Spot, 24°",
        Spot,
        (48.0, 0.75, 0.035),
        2000.0,
        3000.0,
    ),
    spot(
        "narrow_spot",
        "Narrow Spot, 10°",
        Spot,
        (20.0, 0.75, 0.035),
        1000.0,
        3000.0,
    ),
    spot(
        "wall_washer",
        "Wall Washer",
        Spot,
        (110.0, 0.8, 0.05),
        1500.0,
        3000.0,
    ),
    spot(
        "street_led",
        "Street Light",
        Street,
        (140.0, 0.5, 0.15),
        10_000.0,
        4000.0,
    ),
    spot(
        "street_sodium",
        "Street Light, Sodium",
        Street,
        (140.0, 0.5, 0.15),
        10_000.0,
        2000.0,
    ),
    spot(
        "floodlight",
        "Floodlight",
        Street,
        (100.0, 0.5, 0.1),
        15_000.0,
        5000.0,
    ),
    spot(
        "headlight",
        "Car Headlight",
        Street,
        (40.0, 0.8, 0.04),
        1000.0,
        6000.0,
    ),
    flat(
        "softbox_60",
        "Softbox 60 × 60",
        Studio,
        (0.6, 0.6, 180.0),
        Lumens(8000.0),
        5600.0,
    ),
    flat(
        "softbox_90",
        "Softbox 60 × 90",
        Studio,
        (0.6, 0.9, 180.0),
        Lumens(12_000.0),
        5600.0,
    ),
    flat(
        "octabox_120",
        "Octabox 120",
        Studio,
        (1.2, 0.0, 180.0),
        Lumens(16_000.0),
        5600.0,
    ),
    flat(
        "strip_box",
        "Strip Box 30 × 120",
        Studio,
        (0.3, 1.2, 180.0),
        Lumens(8000.0),
        5600.0,
    ),
    flat(
        "strip_grid",
        "Strip Box with Grid",
        Studio,
        (0.3, 1.2, 80.0),
        Lumens(4000.0),
        5600.0,
    ),
    flat(
        "beauty_dish",
        "Beauty Dish",
        Studio,
        (0.42, 0.0, 120.0),
        Lumens(8000.0),
        5600.0,
    ),
    flat(
        "overhead_scrim",
        "Overhead Scrim, 2.4 m",
        Studio,
        (2.4, 2.4, 180.0),
        Lumens(40_000.0),
        5600.0,
    ),
    spot(
        "fresnel",
        "Fresnel Spot",
        Studio,
        (50.0, 0.7, 0.08),
        12_000.0,
        3200.0,
    ),
    spot("snoot", "Snoot", Studio, (20.0, 0.3, 0.03), 1500.0, 5600.0),
    sky("sun_noon", "Sun at Noon", 100_000.0, 5500.0),
    sky("sun_golden", "Sun at the Golden Hour", 20_000.0, 3000.0),
    Fixture {
        kind: LightKind::Sun {
            angular_diameter: 60.0 * PI / 180.0,
        },
        ..sky("overcast", "Overcast Sky", 15_000.0, 6800.0)
    },
    sky("moon", "Full Moon", 0.25, 4100.0),
];

/// The lamp a script calls `id`, or one that is called so in the list.
pub fn fixture(id: &str) -> Option<&'static Fixture> {
    let id = id.trim();
    (FIXTURES.iter()).find(|f| f.id.eq_ignore_ascii_case(id) || f.name.eq_ignore_ascii_case(id))
}

impl Fixture {
    /// Makes a light this lamp: its shape, how much light and its colour. What
    /// it is told to light, its channel and its key frames are its own still.
    pub fn put_in(&self, light: &mut Light) {
        light.kind = self.kind;
        light.exposure = 0.0;
        light.color = kreate_math::SceneRgb::WHITE;
        light.temperature = Some(self.kelvin);
        light.profile = None;
        light.picture = None;
        match self.power {
            Power::Lumens(lumens) => {
                light.set_lumens(lumens);
            }
            Power::Nits(amount) | Power::Lux(amount) => light.intensity = amount,
        }
    }

    pub fn light(&self) -> Light {
        let mut light = Light::new(self.name);
        self.put_in(&mut light);
        light
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_lamp_gives_what_its_box_says() {
        let mut ids = std::collections::HashSet::new();
        for f in FIXTURES {
            assert!(ids.insert(f.id), "{} twice", f.id);
            assert!(ids.insert(f.name), "{} twice", f.name);
            let light = f.light();
            assert!(light.kind.is_soft(), "{}", f.id);
            assert_eq!(light.temperature, Some(f.kelvin));
            match f.power {
                Power::Lumens(lm) => {
                    let gives = light.lumens().expect("a lamp");
                    assert!((gives - lm).abs() < 1e-6 * lm, "{}: {gives}", f.id);
                }
                Power::Nits(n) => assert_eq!(light.intensity, n),
                Power::Lux(lux) => assert_eq!(light.illuminance_at(1.0), Some(lux)),
            }
        }
        assert_eq!(fixture("Bulb 60 W").map(|f| f.id), Some("bulb_60w"));
        assert!(fixture("a lighthouse").is_none());
    }

    #[test]
    fn a_desk_under_office_panels_is_lit_as_one_is() {
        // Two metres under a 60 by 60 panel of 3600 lumens: its nits by its
        // size are 1146 candela straight down, so 286 lux.
        let panel = fixture("led_panel_60").expect("there").light();
        let down = panel.axial_candela().expect("a panel") / 4.0;
        assert!((down - 286.5).abs() < 1.0, "{down}");
    }
}
