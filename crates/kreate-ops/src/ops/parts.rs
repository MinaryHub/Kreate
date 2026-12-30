//! More parts a workshop buys: pins, retaining rings, O-rings and the
//! aluminium profiles machines are framed with. Screws, bearings and what
//! turns with a shaft are in [`super::mech`].

use kreate_mesh::stdparts::{self, BORE_RINGS, FRAMES, PINS, SHAFT_RINGS};
use kreate_scene::DocMut;

use super::mech::{add_part, of_stuff, placement};
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::partsolid::known;
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddPin>();
    registry.register::<AddRetainingRing>();
    registry.register::<AddORing>();
    registry.register::<AddFrameProfile>();
}

/// A length in millimetres as a designation has it.
fn mm(metres: f64) -> f64 {
    (metres * 1e5).round() / 100.0
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddPinParams {
    /// Of unhardened steel (ISO 2338), or hardened (ISO 8734), as dowels are.
    #[param(variants("parallel", "dowel"))]
    pub kind: u32,
    /// Its diameter, in millimetres.
    #[param(variants(
        "1", "1.2", "1.5", "2", "2.5", "3", "4", "5", "6", "8", "10", "12", "16", "20"
    ))]
    pub size: u32,
    #[param(min = 0.002, soft_max = 0.2, unit = "length")]
    pub length: f64,
    /// At the 3D cursor, standing on it; otherwise at `location`.
    pub at_cursor: bool,
    #[param(unit = "length")]
    pub location: [f64; 3],
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddPinParams {
    fn default() -> Self {
        Self {
            kind: 1,
            size: 8,
            length: 0.03,
            at_cursor: true,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

/// A parallel pin or a dowel, named by its designation: what holds two parts
/// where they were bored together.
pub struct AddPin;

impl Operator for AddPin {
    type Params = AddPinParams;
    fn id() -> &'static str {
        "object.add_pin"
    }
    fn label() -> &'static str {
        "Add Pin"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let size = (params.size as usize).min(PINS.len() - 1);
        // ISO 8734 has none of 1.2 mm.
        if params.kind == 1 && PINS[size].0 == 1.2 {
            return Err(OpError::Failed(
                "ISO 8734 has no 1.2 mm dowel; a parallel pin (ISO 2338) is made in it".into(),
            ));
        }
        let (at, turn) = placement(
            doc.document(),
            params.at_cursor,
            params.location,
            params.rotation,
        );
        let standard = ["ISO 2338", "ISO 8734"][params.kind.min(1) as usize];
        // i18n-exempt: a designation, as the part is ordered by
        let name = format!("{standard} {}x{}", PINS[size].0, mm(params.length));
        let recipe = stdparts::pin(size, params.length);
        let id = add_part(doc, name, known(recipe.mesh(64), &[recipe]), at, turn);
        of_stuff(doc, id, "Steel", "steel");
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddRetainingRingParams {
    /// Round a shaft (DIN 471), or in a bore (DIN 472).
    #[param(variants("shaft", "bore"))]
    pub kind: u32,
    /// The shaft one for a shaft is for, in millimetres.
    #[param(variants(
        "3", "4", "5", "6", "7", "8", "9", "10", "12", "14", "15", "16", "17", "18", "20", "22",
        "24", "25", "28", "30", "32", "35", "38", "40", "45", "50", "55", "60", "65", "70", "75",
        "80", "85", "90", "100"
    ))]
    pub shaft: u32,
    /// The bore one in a bore is for, in millimetres.
    #[param(variants(
        "8", "10", "12", "14", "15", "16", "18", "19", "20", "22", "24", "25", "26", "28", "30",
        "32", "35", "37", "40", "42", "47", "50", "52", "55", "62", "68", "72", "75", "80", "85",
        "90", "100"
    ))]
    pub bore: u32,
    /// At the 3D cursor, lying on it; otherwise at `location`.
    pub at_cursor: bool,
    #[param(unit = "length")]
    pub location: [f64; 3],
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddRetainingRingParams {
    fn default() -> Self {
        Self {
            kind: 0,
            shaft: 14,
            bore: 20,
            at_cursor: true,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

/// A retaining ring as it sits in its groove, named by its designation. The
/// groove it needs is said when it is added.
pub struct AddRetainingRing;

impl Operator for AddRetainingRing {
    type Params = AddRetainingRingParams;
    fn id() -> &'static str {
        "object.add_retaining_ring"
    }
    fn label() -> &'static str {
        "Add Retaining Ring"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let bore = params.kind == 1;
        let (standard, ring) = match bore {
            false => {
                let at = (params.shaft as usize).min(SHAFT_RINGS.len() - 1);
                ("DIN 471", &SHAFT_RINGS[at])
            }
            true => {
                let at = (params.bore as usize).min(BORE_RINGS.len() - 1);
                ("DIN 472", &BORE_RINGS[at])
            }
        };
        let (at, turn) = placement(
            doc.document(),
            params.at_cursor,
            params.location,
            params.rotation,
        );
        // i18n-exempt: a designation, as the part is ordered by
        let name = format!("{standard} {}x{}", ring.of, ring.thick);
        let recipe = stdparts::retaining_ring(ring, bore);
        let id = add_part(doc, name, known(recipe.mesh(96), &[recipe]), at, turn);
        of_stuff(doc, id, "Steel", "steel");
        crate::report::say(format!(
            "its groove is {} mm across and {} mm wide",
            ring.groove, ring.width
        ));
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddORingParams {
    /// Its inside diameter.
    #[param(min = 0.0005, soft_max = 0.3, unit = "length")]
    pub inside: f64,
    /// How thick it is: 1.78, 2.62, 3.53, 5.33 or 6.99 mm in ISO 3601, or a
    /// round number of millimetres.
    #[param(min = 0.0003, soft_max = 0.01, unit = "length")]
    pub thickness: f64,
    /// At the 3D cursor, lying on it; otherwise at `location`.
    pub at_cursor: bool,
    #[param(unit = "length")]
    pub location: [f64; 3],
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddORingParams {
    fn default() -> Self {
        Self {
            inside: 0.02,
            thickness: 0.00262,
            at_cursor: true,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

/// An O-ring, as it is before it is pressed into its groove, named by its
/// inside diameter and its thickness.
pub struct AddORing;

impl Operator for AddORing {
    type Params = AddORingParams;
    fn id() -> &'static str {
        "object.add_o_ring"
    }
    fn label() -> &'static str {
        "Add O-Ring"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let (at, turn) = placement(
            doc.document(),
            params.at_cursor,
            params.location,
            params.rotation,
        );
        // i18n-exempt: a designation, as the part is ordered by
        let name = format!("O-ring {}x{}", mm(params.inside), mm(params.thickness));
        let recipe = stdparts::o_ring(params.inside.max(5e-4), params.thickness.max(3e-4));
        let id = add_part(doc, name, known(recipe.mesh(96), &[recipe]), at, turn);
        of_stuff(doc, id, "Rubber", "rubber_black");
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddFrameProfileParams {
    /// How big it is across, in millimetres, and the width of its slots.
    #[param(variants(
        "20x20_slot_6",
        "20x40_slot_6",
        "30x30_slot_8",
        "30x60_slot_8",
        "40x40_slot_8",
        "40x80_slot_8",
        "45x45_slot_10",
        "45x90_slot_10"
    ))]
    pub size: u32,
    /// How long it is sawn.
    #[param(min = 0.005, soft_max = 3.0, unit = "length")]
    pub length: f64,
    /// At the 3D cursor, standing on it; otherwise at `location`.
    pub at_cursor: bool,
    #[param(unit = "length")]
    pub location: [f64; 3],
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddFrameProfileParams {
    fn default() -> Self {
        Self {
            size: 0,
            length: 0.3,
            at_cursor: true,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

/// A length of slotted aluminium profile, for the frame of a machine or a
/// bench, standing up the cursor's Z. The slot is what nuts and brackets are
/// made for; the inside is near what the makers have, who differ.
pub struct AddFrameProfile;

impl Operator for AddFrameProfile {
    type Params = AddFrameProfileParams;
    fn id() -> &'static str {
        "object.add_frame_profile"
    }
    fn label() -> &'static str {
        "Add Aluminium Profile"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let size = &FRAMES[(params.size as usize).min(FRAMES.len() - 1)];
        let (at, turn) = placement(
            doc.document(),
            params.at_cursor,
            params.location,
            params.rotation,
        );
        // i18n-exempt: a part's size
        let name = format!("Profile {} L{}", size.name, mm(params.length));
        let recipe = stdparts::frame_profile(size, params.length.max(1e-3));
        let id = add_part(doc, name, known(recipe.mesh(48), &[recipe]), at, turn);
        of_stuff(doc, id, "Aluminum", "aluminum");
        Ok(OpResult::Finished)
    }
}
