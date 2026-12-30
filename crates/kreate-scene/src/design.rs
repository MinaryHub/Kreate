//! What a scene keeps for being used as a design rather than a picture: the
//! unit it is drawn in, and — as they arrive — the measurements left on it,
//! the material it is made of, the plane it is cut by.
//!
//! The scene's, as Blender keeps its units: saved with the file, set by
//! operators so a change is one undo step.

pub use kreate_reflect::LengthUnit;

use crate::Document;
use kreate_math::DVec2;
use kreate_math::{DQuat, DVec3};
use kreate_reflect::Uid;

/// A section view: the scene cut by a plane, the far side taken away, and
/// the cut capped so walls read as solid. What is drawn, not what is saved:
/// the meshes are untouched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    /// Which plane: across X, Y or Z, or 3 for the work plane (the 3D
    /// cursor's Z).
    pub axis: u32,
    /// How far along the plane's normal from the origin (or the cursor).
    pub offset: f64,
    /// Keep the other side.
    pub flip: bool,
    /// Close the cut.
    pub cap: bool,
}

impl Section {
    /// The plane in the world: a point on it, and the normal pointing at the
    /// side taken away.
    pub fn plane(&self, cursor: DVec3, cursor_rotation: DQuat) -> (DVec3, DVec3) {
        let (origin, normal) = match self.axis {
            0 => (DVec3::ZERO, DVec3::X),
            1 => (DVec3::ZERO, DVec3::Y),
            3 => (cursor, cursor_rotation * DVec3::Z),
            _ => (DVec3::ZERO, DVec3::Z),
        };
        let normal = if self.flip { -normal } else { normal };
        let along = if self.flip { -self.offset } else { self.offset };
        (origin + normal * along, normal)
    }
}

/// A dimension left on the scene: two points and the distance between
/// them, or three and the angle at the middle one. In the world, so it stays
/// where it was measured when what it measured moves — as a ruler laid on a
/// drawing does.
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    pub points: Vec<DVec3>,
}

impl Measurement {
    /// The distance from the first point to the last, for two.
    pub fn length(&self) -> Option<f64> {
        match self.points.as_slice() {
            [a, b] => Some(a.distance(*b)),
            _ => None,
        }
    }

    /// The angle at the middle point, in radians, for three.
    pub fn angle(&self) -> Option<f64> {
        match self.points.as_slice() {
            [a, b, c] => {
                let (u, v) = (*a - *b, *c - *b);
                (u.length() > 0.0 && v.length() > 0.0).then(|| u.angle_between(v))
            }
            _ => None,
        }
    }

    /// Two or three finite points: anything else is not a measurement.
    pub fn is_valid(&self) -> bool {
        matches!(self.points.len(), 2 | 3) && self.points.iter().all(|p| p.is_finite())
    }
}

/// Water's density, kilograms per cubic metre: what a new scene assumes a
/// part is made of until it is told.
pub const DEFAULT_DENSITY: f64 = 1000.0;

/// The scene's design settings.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignSettings {
    /// The unit lengths are shown and typed in. Lengths are stored in metres
    /// whatever this says; see [`LengthUnit`].
    pub length_unit: LengthUnit,
    /// The dimensions left on the scene, in the order they were taken.
    pub measurements: Vec<Measurement>,
    /// What the parts are made of, in kilograms per cubic metre, for their
    /// mass: PLA is about 1240, aluminium 2700, steel 7850.
    pub density: f64,
    /// The section view, when it is on.
    pub section: Option<Section>,
    /// Named numbers a design is set up by — `width = 40`, `height = width /
    /// 2`, `lid = 3mm` — each an expression of the ones before it. Fusion's
    /// user parameters. A plain number is a length in [`Self::parameters_in`],
    /// or an angle in degrees.
    pub parameters: Vec<Parameter>,
    /// The unit the parameters were written in, when that is not the one the
    /// scene shows lengths in by now: a design of 40 millimetres is not one of
    /// 40 inches because somebody wants to read inches.
    pub parameter_unit: Option<LengthUnit>,
    /// Dimensions and feature amounts held to expressions of the parameters:
    /// change a parameter and they follow.
    pub bindings: Vec<Binding>,
    /// Fusion's rollback marker: the timeline built only to the feature of
    /// this order, those after it left out for now; a feature made then
    /// goes in at the marker. `None` is all of it.
    pub rollback: Option<u64>,
    /// Multi-constraint 3D assembly mates solved simultaneously by
    /// `kreate_scene::assembly::solve_document_assembly`.
    pub assembly_mates: Vec<crate::assembly::AssemblyMate>,
    /// Grounded (fixed) assembly parts held stationary during mate solving.
    pub grounded: Vec<Uid>,
    /// Non-destructive exploded view state (visual offset only; never mutates
    /// authored object transforms).
    pub exploded: crate::assembly::ExplodedState,
    /// The drawing sheets, in the order they are listed.
    pub sheets: Vec<crate::sheet::Sheet>,
    /// A building's storeys, from the lowest up.
    pub storeys: Vec<Storey>,
    /// The lines a building is set out by.
    pub grid: Vec<GridLine>,
    /// The makes of the design, each a row of its table.
    pub configurations: Vec<Configuration>,
    /// Which of them the design is now, by its place among them. What is in
    /// the scene is that one, and what it holds is as old as the last change
    /// to another: see [`Document::keep_configuration`].
    pub configuration: Option<usize>,
}

/// One make of a design: the short bracket and the long one, with the hole and
/// without.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Configuration {
    pub name: String,
    /// What the parameters are in it, by name.
    pub values: Vec<(String, String)>,
    /// The features it leaves out, by their body and their order.
    pub left_out: Vec<(Uid, u64)>,
}

/// A storey of a building: where its floor is, and how high it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Storey {
    pub name: String,
    /// Its finished floor, along Z in the world, in metres.
    pub level: f64,
    /// To the floor of the next one up, or, of the top one, to its ceiling.
    pub height: f64,
}

/// A line of a building's grid: where its columns and bearing walls stand.
#[derive(Clone, Debug, PartialEq)]
pub struct GridLine {
    /// What stands in the circle at its end: `1`, `A`, `X1`.
    pub name: String,
    /// Which axis it is across: 0 for a line at an X, running along Y; 1 for
    /// one at a Y, running along X.
    pub axis: u32,
    /// Where along that axis, in metres.
    pub at: f64,
}

/// One named number.
#[derive(Clone, Debug, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub expression: String,
    /// What the expression came to when it was last evaluated.
    pub value: f64,
}

/// What a binding holds to an expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Bound {
    /// A sketch's constraint, by the sketch's identity and the constraint's
    /// place in its list: a distance or an angle.
    SketchDimension { sketch: Uid, index: u32 },
    /// A body's feature, by the body's identity and the feature's order:
    /// an extrude's distance, a revolve's angle, a round's radius.
    FeatureAmount { body: Uid, order: u64 },
    /// A drawing's dimension, by the drawing object's identity and the
    /// dimension's id — which, unlike a sketch constraint's place, does not
    /// move when something before it is deleted.
    DrawingDimension { drawing: Uid, dim: u32 },
    /// A number of what makes an object, by the object's identity and the
    /// parameter's name in its generator's line: a wall's `length`, a
    /// stair's `steps`. What makes it is the operators' to run, so it is
    /// they that have it follow and not [`Document::apply_parameters`].
    Element { object: Uid, name: String },
}

/// A dimension held to an expression.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub target: Bound,
    pub expression: String,
}

/// Whether `name` can name a parameter: a letter or underscore, then
/// letters, digits and underscores — what the expression parser reads as a
/// name, and not one it keeps for itself.
pub fn valid_parameter_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !matches!(name, "pi" | "e" | "frame")
}

impl DesignSettings {
    /// Every parameter's value, each expression read with the others' values
    /// — in list order, then again until nothing changes, so one may name
    /// another listed after it. A parameter whose expression does not read
    /// keeps the value it had, and so does one that reads itself through the
    /// others: `a = b + 1` with `b = a + 1` would grow at every look.
    pub fn evaluate_parameters(&mut self) -> Vec<(String, String)> {
        let circular = self.circular_parameters();
        let metres = self.parameters_in().metres();
        let mut problems = Vec::new();
        for _ in 0..self.parameters.len().max(1) {
            let mut changed = false;
            problems.clear();
            for (i, circular) in circular.iter().enumerate() {
                if *circular {
                    let why = "it goes round in a circle, back to itself".to_string();
                    problems.push((self.parameters[i].name.clone(), why));
                    continue;
                }
                let values: Vec<(String, f64)> = self
                    .parameters
                    .iter()
                    .filter(|p| p.name != self.parameters[i].name)
                    .map(|p| (p.name.clone(), p.value))
                    .collect();
                let p = &self.parameters[i];
                match crate::expression::evaluate_in(&p.expression, metres, &|n| {
                    values.iter().find(|(name, _)| name == n).map(|(_, v)| *v)
                }) {
                    Ok(v) => {
                        if (v - p.value).abs() > 1e-12 || !p.value.is_finite() {
                            self.parameters[i].value = v;
                            changed = true;
                        }
                    }
                    Err(e) => problems.push((p.name.clone(), e.to_string())),
                }
            }
            if !changed {
                break;
            }
        }
        problems
    }

    /// Which parameters read themselves, directly or through others.
    fn circular_parameters(&self) -> Vec<bool> {
        let n = self.parameters.len();
        let metres = self.parameters_in().metres();
        let reads: Vec<Vec<usize>> = self
            .parameters
            .iter()
            .map(|p| {
                let seen = std::cell::RefCell::new(Vec::new());
                let _ = crate::expression::evaluate_in(&p.expression, metres, &|name| {
                    let i = self.parameters.iter().position(|p| p.name == name)?;
                    seen.borrow_mut().push(i);
                    Some(self.parameters[i].value)
                });
                seen.into_inner()
            })
            .collect();
        (0..n)
            .map(|start| {
                let mut visited = vec![false; n];
                let mut next = reads[start].clone();
                while let Some(i) = next.pop() {
                    if i == start {
                        return true;
                    }
                    if !std::mem::replace(&mut visited[i], true) {
                        next.extend(&reads[i]);
                    }
                }
                false
            })
            .collect()
    }

    /// The unit of a length that is a plain number in a parameter, or in what
    /// is held to one.
    pub fn parameters_in(&self) -> LengthUnit {
        self.parameter_unit.unwrap_or(self.length_unit)
    }

    /// Shows lengths in `unit` from now on, and reads them in it. What the
    /// parameters hold stays as large as it is: their plain numbers go on being
    /// what they were written as.
    pub fn show_lengths_in(&mut self, unit: LengthUnit) {
        self.parameter_unit = Some(self.parameters_in());
        self.length_unit = unit;
        self.settle_parameter_unit();
    }

    /// Forgets the parameters' own unit when it is the scene's again, or there
    /// is nothing left that is written in it.
    pub fn settle_parameter_unit(&mut self) {
        let any = !self.parameters.is_empty() || !self.bindings.is_empty();
        let own = self.parameter_unit;
        self.parameter_unit = own.filter(|u| any && *u != self.length_unit);
    }

    /// What `expression` comes to with the parameters as they are.
    pub fn evaluate(&self, expression: &str) -> Result<f64, crate::expression::ExprError> {
        crate::expression::evaluate_in(expression, self.parameters_in().metres(), &|n| {
            self.parameters
                .iter()
                .find(|p| p.name == n)
                .map(|p| p.value)
        })
    }

    /// The binding on `target`, if there is one.
    pub fn binding(&self, target: &Bound) -> Option<&Binding> {
        self.bindings.iter().find(|b| &b.target == target)
    }
}

impl Document {
    /// The design as it is now, as a make of it called `name`.
    pub fn as_configuration(&self, name: &str) -> Configuration {
        let parameters = self.design.parameters.iter();
        let bodies = self.objects().filter_map(|(id, o)| {
            let left_out = o.features.iter().filter(|f| f.suppressed);
            Some((self.object_uid(id)?, left_out))
        });
        Configuration {
            name: name.to_string(),
            values: parameters
                .map(|p| (p.name.clone(), p.expression.clone()))
                .collect(),
            left_out: bodies
                .flat_map(|(uid, left_out)| left_out.map(move |f| (uid, f.order)))
                .collect(),
        }
    }

    /// Writes the design as it is now to the make of it that it is.
    pub fn keep_configuration(&mut self) {
        let Some(at) = self.design.configuration else {
            return;
        };
        let Some(name) = self.design.configurations.get(at).map(|c| c.name.clone()) else {
            self.design.configuration = None;
            return;
        };
        self.design.configurations[at] = self.as_configuration(&name);
    }

    /// Makes the design the one at this place in its table, what it was until
    /// now kept in its own. A parameter that one says nothing of stays as it
    /// is. False when there is none there.
    pub fn use_configuration(&mut self, at: usize) -> bool {
        let Some(want) = self.design.configurations.get(at).cloned() else {
            return false;
        };
        if self.design.configuration == Some(at) {
            return true;
        }
        self.keep_configuration();
        for (name, expression) in &want.values {
            let mut parameters = self.design.parameters.iter_mut();
            if let Some(p) = parameters.find(|p| p.name == *name) {
                p.expression.clone_from(expression);
            }
        }
        let ids: Vec<_> = self.objects().map(|(id, _)| id).collect();
        for id in ids {
            let Some(uid) = self.object_uid(id) else {
                continue;
            };
            let wanted = |order: u64| want.left_out.contains(&(uid, order));
            let differs = self.object(id).is_some_and(|o| {
                let mut features = o.features.iter();
                features.any(|f| f.suppressed != wanted(f.order))
            });
            if let Some(o) = self.object_mut(id).filter(|_| differs) {
                for f in &mut o.features {
                    f.suppressed = wanted(f.order);
                }
            }
        }
        self.design.configuration = Some(at);
        self.design.evaluate_parameters();
        self.apply_parameters();
        self.touch_version();
        true
    }

    /// Puts every bound dimension and feature where the parameters have it,
    /// and solves the sketches that moved. Like the drivers, not an edit:
    /// what the parameters say the dimensions are. Returns how many changed.
    pub fn apply_parameters(&mut self) -> usize {
        if self.design.bindings.is_empty() {
            return 0;
        }
        self.design.evaluate_parameters();
        let unit = self.design.parameters_in().metres();
        let mut changed = 0;
        let mut solve: Vec<crate::document::ObjectId> = Vec::new();
        let bindings = self.design.bindings.clone();
        for b in &bindings {
            let Ok(v) = self.design.evaluate(&b.expression) else {
                continue;
            };
            match b.target {
                Bound::Element { .. } => continue,
                Bound::SketchDimension { sketch, index } => {
                    let Some(id) = self.object_by_uid(sketch) else {
                        continue;
                    };
                    let Some(o) = self.object_untouched_mut(id) else {
                        continue;
                    };
                    let Some(c) = o.sketch.get_mut(index as usize) else {
                        continue;
                    };
                    let want = match c {
                        crate::sketch::Constraint::Distance { .. } => v * unit,
                        crate::sketch::Constraint::Angle { .. } => v.to_radians(),
                        _ => continue,
                    };
                    let value = match c {
                        crate::sketch::Constraint::Distance { value, .. }
                        | crate::sketch::Constraint::Angle { value, .. } => value,
                        _ => continue,
                    };
                    if (*value - want).abs() > 1e-12 {
                        *value = want;
                        changed += 1;
                        if !solve.contains(&id) {
                            solve.push(id);
                        }
                    }
                }
                Bound::DrawingDimension { drawing, dim } => {
                    let Some(id) = self.object_by_uid(drawing) else {
                        continue;
                    };
                    let Some(d) = self
                        .object_untouched_mut(id)
                        .and_then(|o| o.drawing.as_deref_mut())
                    else {
                        continue;
                    };
                    let Some(crate::drawing::EntityKind::Dimension(x)) = d
                        .entity_mut(crate::drawing::EntityId(dim))
                        .map(|e| &mut e.kind)
                    else {
                        continue;
                    };
                    let want = if x.kind == crate::drawing::DimKind::Angular {
                        v.to_radians()
                    } else {
                        v * unit
                    };
                    if (x.value - want).abs() > 1e-12 || !x.driving {
                        x.value = want;
                        x.driving = true;
                        changed += 1;
                        if !solve.contains(&id) {
                            solve.push(id);
                        }
                    }
                }
                Bound::FeatureAmount { body, order } => {
                    let Some(id) = self.object_by_uid(body) else {
                        continue;
                    };
                    let Some(o) = self.object_untouched_mut(id) else {
                        continue;
                    };
                    let Some(f) = o.features.iter_mut().find(|f| f.order == order) else {
                        continue;
                    };
                    use crate::feature::Shape;
                    let slot = match &mut f.shape {
                        Shape::Extrude { distance, .. } => (distance, v * unit),
                        Shape::Revolve { angle, .. } => (angle, v.to_radians()),
                        Shape::Round { radius, .. } => (radius, v * unit),
                        Shape::Shell { thickness, .. } => (thickness, v * unit),
                        Shape::Draft { angle, .. } => (angle, v.to_radians()),
                        Shape::Rib { thickness, .. } => (thickness, v * unit),
                        Shape::Hole { depth, .. } => (depth, v * unit),
                        Shape::SheetMetal { height, .. } => (height, v * unit),
                        _ => continue,
                    };
                    if (*slot.0 - slot.1).abs() > 1e-12 {
                        *slot.0 = slot.1;
                        changed += 1;
                    }
                }
            }
        }
        for id in solve {
            if let Some(o) = self.object_untouched_mut(id) {
                if let Some(d) = o.drawing.as_deref_mut() {
                    d.solve();
                    continue;
                }
            }
            self.solve_sketch(id);
        }
        if changed > 0 {
            self.touch_version();
        }
        changed
    }

    /// Solves a sketch's constraints and writes its points where they put
    /// them, as the sketch tools do after an edit.
    pub fn solve_sketch(&mut self, id: crate::document::ObjectId) -> Option<crate::sketch::Solve> {
        let (mesh_id, constraints) = {
            let o = self.object(id)?;
            (o.mesh()?, o.sketch.clone())
        };
        let mesh = self.mesh(mesh_id)?;
        let mut points: Vec<DVec2> = mesh
            .positions()
            .iter()
            .map(|p| DVec2::new(p.x as f64, p.y as f64))
            .collect();
        let faces: Vec<Vec<u32>> = mesh.faces().map(|f| f.to_vec()).collect();
        let result = crate::sketch::solve(&mut points, &constraints);
        let positions: Vec<kreate_math::Vec3> = points
            .iter()
            .map(|p| kreate_math::Vec3::new(p.x as f32, p.y as f32, 0.0))
            .collect();
        *self.mesh_mut(mesh_id)? = kreate_mesh::MeshData::from_faces(positions, &faces);
        Some(result)
    }
}

impl Default for DesignSettings {
    fn default() -> Self {
        Self {
            length_unit: LengthUnit::default(),
            measurements: Vec::new(),
            density: DEFAULT_DENSITY,
            section: None,
            parameters: Vec::new(),
            parameter_unit: None,
            bindings: Vec::new(),
            rollback: None,
            assembly_mates: Vec::new(),
            grounded: Vec::new(),
            exploded: crate::assembly::ExplodedState::default(),
            sheets: Vec::new(),
            storeys: Vec::new(),
            grid: Vec::new(),
            configurations: Vec::new(),
            configuration: None,
        }
    }
}

impl DesignSettings {
    /// The storey a height is in: the highest whose floor is not above it,
    /// or the lowest there is.
    pub fn storey_at(&self, z: f64) -> Option<usize> {
        let under = |s: &Storey| s.level <= z + 1e-6;
        let mut found: Option<usize> = None;
        for (i, s) in self.storeys.iter().enumerate() {
            if under(s) && found.is_none_or(|f| s.level > self.storeys[f].level) {
                found = Some(i);
            }
        }
        found.or_else(|| {
            let level = |i: &usize| self.storeys[*i].level;
            (0..self.storeys.len()).min_by(|a, b| level(a).total_cmp(&level(b)))
        })
    }

    pub fn sheet(&self, id: u32) -> Option<&crate::sheet::Sheet> {
        self.sheets.iter().find(|s| s.id == id)
    }

    pub fn sheet_mut(&mut self, id: u32) -> Option<&mut crate::sheet::Sheet> {
        self.sheets.iter_mut().find(|s| s.id == id)
    }

    /// Nothing set: what a file without design settings reads as.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_measurement_reads_a_length_or_an_angle() {
        let d = Measurement {
            points: vec![DVec3::ZERO, DVec3::new(3.0, 4.0, 0.0)],
        };
        assert_eq!(d.length(), Some(5.0));
        assert_eq!(d.angle(), None);
        let a = Measurement {
            points: vec![DVec3::X, DVec3::ZERO, DVec3::Y],
        };
        assert!((a.angle().unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert!(!Measurement {
            points: vec![DVec3::ZERO]
        }
        .is_valid());
    }
}
