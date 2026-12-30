//! A part as it is sawn off, turned and drilled. Its mesh is made from this,
//! and so is its true solid where the CAD kernel is there: one description, so
//! that what is seen and what a STEP file says of it are the same part.

use kreate_math::{DAffine3, DVec2, DVec3, Vec2};

use crate::mesh_data::MeshData;
use crate::modifiers::BooleanOp;

/// An outline and the holes in it, each anticlockwise, in metres. Points that
/// go round a circle stand for the circle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub outline: Vec<DVec2>,
    pub holes: Vec<Vec<DVec2>>,
}

impl Section {
    pub fn whole(outline: Vec<DVec2>) -> Section {
        Section::with(outline, Vec::new())
    }

    /// With one hole, or none where that has no points.
    pub fn with(outline: Vec<DVec2>, hole: Vec<DVec2>) -> Section {
        let holes = [hole].into_iter().filter(|h| h.len() > 2).collect();
        Section { outline, holes }
    }
}

/// One thing a part is made of, or that is taken out of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// A section across Z, from one height to another.
    Prism {
        of: Section,
        from: f64,
        to: f64,
    },
    /// `(r, z)` points turned round Z, from the lowest, on the axis, to the
    /// highest, on it again.
    Turned(Vec<DVec2>),
    /// An `(r, z)` section that keeps clear of the axis, anticlockwise, turned
    /// round it.
    Ring(Vec<DVec2>),
    Ball {
        at: DVec3,
        radius: f64,
    },
}

impl Step {
    fn mesh(&self, segments: u32) -> MeshData {
        let narrow =
            |points: &[DVec2]| -> Vec<Vec2> { points.iter().map(|p| p.as_vec2()).collect() };
        let pairs = |points: &[DVec2]| -> Vec<(f32, f32)> {
            points.iter().map(|p| (p.x as f32, p.y as f32)).collect()
        };
        match self {
            Step::Prism { of, from, to } => {
                // A region has its holes the other way round.
                let hole = |h: &Vec<DVec2>| narrow(h).into_iter().rev().collect();
                let region = crate::regions::Region {
                    outline: narrow(&of.outline),
                    holes: of.holes.iter().map(hole).collect(),
                };
                crate::regions::extrude_region(&region, *from as f32, *to as f32)
            }
            Step::Turned(section) => crate::primitives::lathe(&pairs(section), segments),
            Step::Ring(section) => crate::mech::ring_of(&pairs(section), segments as usize),
            Step::Ball { at, radius } => {
                let mut ball = crate::primitives::uv_sphere(*radius as f32, 16, 8);
                for p in ball.positions_mut() {
                    *p += at.as_vec3();
                }
                ball
            }
        }
    }
}

/// One solid: what is put together, and what is taken out of all of that.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recipe {
    pub add: Vec<Step>,
    pub cut: Vec<Step>,
    /// Where it stands once it is made.
    pub place: DAffine3,
}

impl Recipe {
    pub fn of(add: Vec<Step>) -> Recipe {
        Recipe {
            add,
            ..Recipe::default()
        }
    }

    pub fn without(mut self, cut: Step) -> Recipe {
        self.cut.push(cut);
        self
    }

    /// Its mesh, `segments` to a turn: a closed solid for each thing it is put
    /// together from, side by side, with the cuts taken out of each.
    pub fn mesh(&self, segments: u32) -> MeshData {
        let mut parts: Vec<MeshData> = self.add.iter().map(|s| s.mesh(segments)).collect();
        for cut in &self.cut {
            let cut = cut.mesh(segments);
            for part in &mut parts {
                *part = crate::modifiers::boolean::boolean(part, &cut, BooleanOp::Difference);
            }
        }
        let mut out = match <[MeshData; 1]>::try_from(parts) {
            Ok([one]) => one,
            Err(parts) => crate::mech::together(&parts),
        };
        if self.place != DAffine3::IDENTITY {
            for p in out.positions_mut() {
                *p = self.place.transform_point3(p.as_dvec3()).as_vec3();
            }
        }
        out
    }
}
