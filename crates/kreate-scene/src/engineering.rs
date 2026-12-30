//! What an engineer asks of a material: how stiff it is, what it bears before
//! it gives, how it carries heat.
//!
//! The library's figures are typical handbook values at room temperature, for
//! an estimate and not for a certificate: a grade, a temper, a grain direction
//! each move them. Where no one figure is typical — the strength of glass, of
//! timber — there is none, rather than one somebody might trust. A material
//! carries only what differs from the library's stuff it was made as.

/// One of the figures, in the order a file keeps them; new ones go last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Property {
    /// Young's modulus.
    Stiffness,
    PoissonRatio,
    /// Where it starts to give for good.
    YieldStrength,
    /// Where it parts, drawn out.
    TensileStrength,
    ThermalConductivity,
    SpecificHeat,
    /// How much longer it grows for each degree.
    ThermalExpansion,
}

impl Property {
    pub const ALL: [Self; 7] = [
        Self::Stiffness,
        Self::PoissonRatio,
        Self::YieldStrength,
        Self::TensileStrength,
        Self::ThermalConductivity,
        Self::SpecificHeat,
        Self::ThermalExpansion,
    ];

    /// Its name in a file and in a script.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Stiffness => "youngs_modulus",
            Self::PoissonRatio => "poisson_ratio",
            Self::YieldStrength => "yield_strength",
            Self::TensileStrength => "tensile_strength",
            Self::ThermalConductivity => "thermal_conductivity",
            Self::SpecificHeat => "specific_heat",
            Self::ThermalExpansion => "thermal_expansion",
        }
    }

    pub fn of(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.tag() == tag)
    }

    /// The unit it is told in, and how many of the SI's one of those is.
    pub fn unit(self) -> (&'static str, f64) {
        match self {
            Self::Stiffness => ("GPa", 1e9),
            Self::PoissonRatio => ("", 1.0),
            Self::YieldStrength | Self::TensileStrength => ("MPa", 1e6),
            Self::ThermalConductivity => ("W/(m·K)", 1.0),
            Self::SpecificHeat => ("J/(kg·K)", 1.0),
            Self::ThermalExpansion => ("µm/(m·K)", 1e-6),
        }
    }

    /// The most it can be, in the unit it is told in; the least is nought.
    pub fn most(self) -> f64 {
        match self {
            Self::Stiffness => 2_000.0,
            // Past a half it would grow when squeezed.
            Self::PoissonRatio => 0.5,
            Self::YieldStrength | Self::TensileStrength => 100_000.0,
            Self::ThermalConductivity => 10_000.0,
            Self::SpecificHeat => 20_000.0,
            Self::ThermalExpansion => 1_000.0,
        }
    }

    fn at(self) -> usize {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }
}

/// The figures of one material, each in the unit [`Property::unit`] tells it
/// in; `None` where nobody has said.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Engineering([Option<f64>; 7]);

impl Engineering {
    /// Those of a table's row, nought for one it has none of.
    const fn row(numbers: [f64; 7]) -> Self {
        let mut all = [None; 7];
        let mut i = 0;
        while i < 7 {
            if numbers[i] > 0.0 {
                all[i] = Some(numbers[i]);
            }
            i += 1;
        }
        Self(all)
    }

    pub fn get(&self, property: Property) -> Option<f64> {
        self.0[property.at()]
    }

    /// Sets one, held to what it can be; one that is no number is taken off.
    pub fn set(&mut self, property: Property, value: Option<f64>) {
        self.0[property.at()] = value
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.min(property.most()));
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }

    /// These, and `under`'s where there is none.
    pub fn over(self, under: Self) -> Self {
        let mut all = self.0;
        for (own, theirs) in all.iter_mut().zip(under.0) {
            *own = own.or(theirs);
        }
        Self(all)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Property, f64)> + '_ {
        Property::ALL
            .into_iter()
            .filter_map(|p| Some((p, self.get(p)?)))
    }
}

/// The figures of the library's stuff called `id`: gigapascals, Poisson's
/// ratio, megapascals to yield and to break, watts per metre kelvin, joules
/// per kilogram kelvin, and millionths of its length a kelvin.
pub fn typical(id: &str) -> Engineering {
    const STEEL: [f64; 7] = [210.0, 0.3, 250.0, 400.0, 50.0, 480.0, 12.0];
    const ALUMINUM: [f64; 7] = [68.9, 0.33, 276.0, 310.0, 167.0, 896.0, 23.6];
    const ABS: [f64; 7] = [2.3, 0.37, 40.0, 44.0, 0.18, 1400.0, 90.0];
    const ACRYLIC: [f64; 7] = [3.1, 0.37, 0.0, 72.0, 0.19, 1470.0, 70.0];
    const POLYCARBONATE: [f64; 7] = [2.35, 0.37, 62.0, 67.0, 0.2, 1250.0, 67.0];
    const GLASS: [f64; 7] = [70.0, 0.22, 0.0, 0.0, 1.0, 840.0, 9.0];
    const MARBLE: [f64; 7] = [55.0, 0.25, 0.0, 0.0, 2.8, 880.0, 7.0];
    const BRICK: [f64; 7] = [15.0, 0.2, 0.0, 0.0, 0.7, 840.0, 6.0];
    const PORCELAIN: [f64; 7] = [70.0, 0.22, 0.0, 0.0, 1.5, 1000.0, 6.0];
    // Timber along its grain; across it is some fifteen times softer.
    const OAK: [f64; 7] = [12.5, 0.0, 0.0, 0.0, 0.18, 1600.0, 4.0];
    const WALNUT: [f64; 7] = [11.6, 0.0, 0.0, 0.0, 0.15, 1600.0, 4.0];
    const RUBBER: [f64; 7] = [0.01, 0.49, 0.0, 15.0, 0.16, 1900.0, 200.0];
    const SILICONE: [f64; 7] = [0.005, 0.48, 0.0, 7.0, 0.2, 1300.0, 250.0];
    const LEATHER: [f64; 7] = [0.1, 0.0, 0.0, 20.0, 0.15, 1500.0, 0.0];
    const CLOTH: [f64; 7] = [0.0, 0.0, 0.0, 0.0, 0.05, 1300.0, 0.0];
    Engineering::row(match id {
        "steel" | "brushed_steel" | "steel_black" | "steel_galvanized" => STEEL,
        // Paint is over steel.
        _ if id.starts_with("car_paint") || id.starts_with("powder_coat") => STEEL,
        "steel_4140" => [205.0, 0.29, 415.0, 655.0, 42.6, 473.0, 12.3],
        "steel_weathering" => [205.0, 0.3, 345.0, 485.0, 45.0, 480.0, 12.0],
        "stainless_steel" => [193.0, 0.29, 215.0, 505.0, 16.2, 500.0, 17.3],
        "stainless_steel_316" => [193.0, 0.3, 205.0, 515.0, 16.0, 500.0, 16.0],
        "aluminum_7075" => [71.7, 0.33, 503.0, 572.0, 130.0, 960.0, 23.4],
        _ if id.starts_with("aluminum") || id.starts_with("anodized") => ALUMINUM,
        "cast_iron" => [110.0, 0.28, 0.0, 200.0, 52.0, 460.0, 10.5],
        "chrome" => [279.0, 0.21, 0.0, 0.0, 94.0, 449.0, 4.9],
        "brass" => [110.0, 0.35, 200.0, 360.0, 120.0, 380.0, 19.9],
        "copper" => [117.0, 0.34, 70.0, 220.0, 390.0, 385.0, 16.9],
        "bronze" => [110.0, 0.34, 150.0, 310.0, 60.0, 380.0, 18.0],
        "gold" => [78.0, 0.44, 0.0, 120.0, 318.0, 129.0, 14.2],
        "silver" => [83.0, 0.37, 0.0, 125.0, 429.0, 235.0, 18.9],
        "nickel" => [207.0, 0.31, 148.0, 462.0, 90.9, 444.0, 13.1],
        "titanium" => [103.0, 0.34, 275.0, 345.0, 16.4, 523.0, 8.6],
        "titanium_6al4v" => [113.8, 0.34, 880.0, 950.0, 6.7, 526.0, 8.6],
        "magnesium" => [45.0, 0.35, 160.0, 230.0, 72.0, 1050.0, 26.0],
        "zinc" => [108.0, 0.25, 0.0, 150.0, 116.0, 390.0, 30.2],
        "lead" => [16.0, 0.44, 0.0, 17.0, 35.3, 129.0, 28.9],
        "pla" => [3.5, 0.36, 50.0, 60.0, 0.13, 1800.0, 68.0],
        "petg" => [2.1, 0.38, 50.0, 53.0, 0.2, 1200.0, 68.0],
        "nylon" => [2.8, 0.39, 60.0, 75.0, 0.25, 1700.0, 80.0],
        "polypropylene" => [1.4, 0.42, 32.0, 35.0, 0.2, 1900.0, 110.0],
        "hdpe" => [1.0, 0.46, 26.0, 31.0, 0.46, 1900.0, 130.0],
        "pvc" => [3.0, 0.4, 50.0, 52.0, 0.17, 950.0, 70.0],
        "pom_white" | "pom_black" => [3.0, 0.35, 65.0, 68.0, 0.31, 1470.0, 110.0],
        "ptfe" => [0.5, 0.46, 0.0, 25.0, 0.25, 1000.0, 130.0],
        "peek" => [3.6, 0.38, 95.0, 100.0, 0.25, 0.0, 47.0],
        "resin_gray" => [2.8, 0.38, 0.0, 65.0, 0.0, 0.0, 0.0],
        _ if id.starts_with("polycarbonate") => POLYCARBONATE,
        _ if id.starts_with("acrylic") => ACRYLIC,
        _ if id.starts_with("abs") || id.starts_with("plastic") => ABS,
        // Cloth both ways in resin, along either.
        _ if id.starts_with("carbon_fiber") => [70.0, 0.1, 0.0, 600.0, 0.0, 900.0, 2.0],
        "fiberglass" => [22.0, 0.14, 0.0, 310.0, 0.29, 1100.0, 14.0],
        "aramid" => [30.0, 0.2, 0.0, 480.0, 0.0, 0.0, 0.0],
        "oak" | "oak_floor" => OAK,
        "walnut" | "walnut_floor" => WALNUT,
        "maple" => [12.6, 0.0, 0.0, 0.0, 0.18, 1600.0, 4.0],
        "pine" => [8.5, 0.0, 0.0, 0.0, 0.12, 1600.0, 4.0],
        "cherry" => [10.3, 0.0, 0.0, 0.0, 0.15, 1600.0, 4.0],
        "ash" => [12.0, 0.0, 0.0, 0.0, 0.17, 1600.0, 4.0],
        "beech" => [11.9, 0.0, 0.0, 0.0, 0.18, 1600.0, 4.0],
        "birch" => [13.9, 0.0, 0.0, 0.0, 0.18, 1600.0, 4.0],
        "teak" => [10.7, 0.0, 0.0, 0.0, 0.17, 1600.0, 4.0],
        "mahogany" => [10.3, 0.0, 0.0, 0.0, 0.14, 1600.0, 4.0],
        "ebony" => [17.0, 0.0, 0.0, 0.0, 0.2, 1600.0, 4.0],
        "bamboo" => [15.0, 0.0, 0.0, 0.0, 0.17, 1600.0, 4.0],
        "plywood" => [8.0, 0.0, 0.0, 0.0, 0.13, 1600.0, 6.0],
        "mdf" => [3.0, 0.0, 0.0, 0.0, 0.13, 1600.0, 12.0],
        "cork" => [0.02, 0.0, 0.0, 1.0, 0.045, 1900.0, 0.0],
        _ if id.starts_with("glass") || id == "mirror" => GLASS,
        "concrete" => [30.0, 0.2, 0.0, 3.0, 1.7, 880.0, 10.0],
        _ if id.starts_with("marble") => MARBLE,
        "granite" => [50.0, 0.25, 0.0, 0.0, 2.9, 790.0, 8.0],
        "terrazzo" => [30.0, 0.2, 0.0, 0.0, 1.8, 880.0, 10.0],
        "limestone" | "travertine" => [40.0, 0.25, 0.0, 0.0, 1.5, 900.0, 8.0],
        "sandstone" => [20.0, 0.2, 0.0, 0.0, 2.3, 920.0, 10.0],
        "slate" => [90.0, 0.25, 0.0, 0.0, 2.0, 760.0, 10.0],
        "brick_red" | "brick_white" => BRICK,
        "terracotta" => [15.0, 0.2, 0.0, 0.0, 1.0, 900.0, 6.0],
        "plaster_white" => [4.5, 0.2, 0.0, 0.0, 0.5, 1090.0, 17.0],
        "ceramic_white" | "ceramic_black" | "tiles_white" | "tiles_gray" => PORCELAIN,
        "asphalt" => [3.0, 0.35, 0.0, 0.0, 0.75, 920.0, 0.0],
        "rubber_black" | "rubber_red" => RUBBER,
        "silicone" => SILICONE,
        "tpu" => [0.03, 0.48, 0.0, 40.0, 0.2, 1700.0, 150.0],
        "foam_gray" => [0.0, 0.0, 0.0, 0.0, 0.035, 1400.0, 0.0],
        _ if id.starts_with("leather") => LEATHER,
        _ if id.starts_with("fabric") || id == "denim" || id == "felt" => CLOTH,
        _ => [0.0; 7],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_figure_is_held_to_what_it_can_be() {
        let mut e = Engineering::default();
        e.set(Property::PoissonRatio, Some(0.8));
        assert_eq!(e.get(Property::PoissonRatio), Some(0.5));
        for none in [f64::NAN, -3.0, 0.0] {
            e.set(Property::PoissonRatio, Some(none));
            assert!(e.is_empty());
        }
    }

    #[test]
    fn ones_own_figure_goes_over_the_librarys() {
        let mut own = Engineering::default();
        own.set(Property::YieldStrength, Some(355.0));
        let all = own.over(typical("steel"));
        assert_eq!(all.get(Property::YieldStrength), Some(355.0));
        assert_eq!(all.get(Property::Stiffness), Some(210.0));
        assert_eq!(all.iter().count(), 7);
    }

    /// A slip of a digit shows as stuff that breaks before it yields, or as a
    /// plastic stiffer than steel.
    #[test]
    fn the_librarys_figures_hang_together() {
        use crate::material_library::{Category, LIBRARY};
        for m in LIBRARY {
            let e = typical(m.id);
            for (p, v) in e.iter() {
                assert!(v <= p.most(), "{} {p:?}", m.id);
            }
            if let (Some(y), Some(t)) = (
                e.get(Property::YieldStrength),
                e.get(Property::TensileStrength),
            ) {
                assert!(y <= t, "{} breaks before it gives", m.id);
            }
            let stiff = e.get(Property::Stiffness);
            match m.category {
                Category::Metal | Category::Paint => {
                    let stiff = stiff.unwrap_or_else(|| panic!("{} has no figures", m.id));
                    assert!((10.0..300.0).contains(&stiff), "{}", m.id);
                }
                Category::Plastic => {
                    let stiff = stiff.unwrap_or_else(|| panic!("{} has no figures", m.id));
                    assert!((0.1..5.0).contains(&stiff), "{}", m.id);
                }
                Category::Wood | Category::Glass | Category::Stone | Category::Composite => {
                    assert!(stiff.is_some(), "{} has no figures", m.id);
                }
                Category::Rubber | Category::Fabric | Category::Light => {}
            }
        }
    }

    #[test]
    fn a_tag_names_one_figure() {
        for p in Property::ALL {
            assert_eq!(Property::of(p.tag()), Some(p));
        }
        assert_eq!(Property::of("colour"), None);
    }
}
