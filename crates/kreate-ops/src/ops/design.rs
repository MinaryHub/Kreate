//! The scene's design settings: the unit it is drawn in, and the dimensions
//! left on it. See `kreate_scene::design`.

use kreate_math::DVec3;
use kreate_scene::design::{LengthUnit, Measurement, Section};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<UnitsSet>();
    registry.register::<DensitySet>();
    registry.register::<SectionSet>();
    registry.register::<Mate>();
    registry.register::<MateSet>();
    registry.register::<MeasureAdd>();
    registry.register::<MeasureRemove>();
    registry.register::<ParameterSet>();
    registry.register::<ParameterRemove>();
    registry.register::<ParametersImport>();
    registry.register::<Bind>();
    registry.register::<Unbind>();
    registry.register::<SolveAssembly>();
    registry.register::<ToggleGround>();
    registry.register::<ExplodeView>();
}

// --- parameters --------------------------------------------------------------

/// Has everything the parameters hold be as they now have it: dimensions,
/// features, and the elements of a building.
pub(super) fn parameters_changed(d: &mut Document) -> Result<(), OpError> {
    d.apply_parameters();
    super::arch::follow_parameters(d)?;
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ParameterSetParams {
    /// The parameter's name: letters, digits and underscores, starting
    /// with a letter.
    pub name: String,
    /// What it is: a number, or an expression of other parameters —
    /// `40`, `width / 2`, `3mm + 2 * wall`. A plain number is a length in the
    /// scene's unit, or an angle in degrees.
    pub expression: String,
}

/// Makes or changes a named parameter, and puts everything bound to the
/// parameters where they now have it. Fusion's Change Parameters.
pub struct ParameterSet;

impl Operator for ParameterSet {
    type Params = ParameterSetParams;
    fn id() -> &'static str {
        "design.parameter_set"
    }
    fn label() -> &'static str {
        "Set Parameter"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let name = params.name.trim();
        if !kreate_scene::design::valid_parameter_name(name) {
            return Err(OpError::Failed(format!(
                "{name:?} cannot name a parameter: letters, digits and underscores, starting with a letter"
            )));
        }
        let expression = params.expression.trim();
        if expression.is_empty() {
            return Err(OpError::Failed(
                "a parameter needs a value or an expression".into(),
            ));
        }
        let d = doc.document_mut();
        // Read now, with the others, so a bad expression is refused rather
        // than kept and complained about on every frame.
        let mut trial = d.design.clone();
        match trial.parameters.iter_mut().find(|p| p.name == name) {
            Some(p) => p.expression = expression.to_string(),
            None => trial.parameters.push(kreate_scene::design::Parameter {
                name: name.to_string(),
                expression: expression.to_string(),
                value: 0.0,
            }),
        }
        let problems = trial.evaluate_parameters();
        if let Some((_, why)) = problems.iter().find(|(n, _)| n == name) {
            return Err(OpError::Failed(format!("{name} = {expression}: {why}")));
        }
        d.design = trial;
        parameters_changed(d)?;
        Ok(OpResult::Finished)
    }
}

/// The parameters as a table a spreadsheet opens: name, expression, and
/// what it comes to in `unit`s — the last to read, not read back.
pub fn parameters_table(doc: &Document) -> String {
    let quoted = |cell: &str| {
        if cell.contains([',', '"', '\n']) {
            format!("\"{}\"", cell.replace('"', "\"\""))
        } else {
            cell.to_string()
        }
    };
    let mut out = format!(
        "name,expression,value ({})\r\n",
        doc.design.parameters_in().symbol()
    );
    for p in &doc.design.parameters {
        out.push_str(&format!(
            "{},{},{}\r\n",
            quoted(&p.name),
            quoted(&p.expression),
            p.value
        ));
    }
    out
}

/// A table's names and expressions, with the row each is on: its first two
/// columns, whatever a spreadsheet parts them with. A first row that says
/// `name` is a heading, and empty rows are passed over.
fn read_table(table: &str) -> Result<Vec<(usize, String, String)>, OpError> {
    let table = table.trim_start_matches('\u{feff}');
    let first = table.lines().next().unwrap_or("");
    let by = [';', '\t']
        .into_iter()
        .find(|c| first.contains(*c))
        .unwrap_or(',');
    let mut rows = Vec::new();
    for (i, line) in table.lines().enumerate() {
        let mut cells = vec![String::new()];
        let mut quoted = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            let cell = cells.last_mut().expect("never empty");
            match c {
                '"' if quoted && chars.peek() == Some(&'"') => {
                    chars.next();
                    cell.push('"');
                }
                '"' => quoted = !quoted,
                c if c == by && !quoted => cells.push(String::new()),
                c => cell.push(c),
            }
        }
        let cell = |n: usize| cells.get(n).map_or("", |c| c.trim()).to_string();
        let (name, expression) = (cell(0), cell(1));
        if (i == 0 && name.eq_ignore_ascii_case("name")) || cells.iter().all(|c| c.trim() == "") {
            continue;
        }
        if !kreate_scene::design::valid_parameter_name(&name) {
            return Err(OpError::Failed(format!(
                "row {}: {name:?} cannot name a parameter: letters, digits and underscores, starting with a letter",
                i + 1
            )));
        }
        if expression.is_empty() {
            return Err(OpError::Failed(format!(
                "row {}: {name} has no value",
                i + 1
            )));
        }
        rows.push((i + 1, name, expression));
    }
    Ok(rows)
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ParametersImportParams {
    /// The table: a name and an expression a row, as `parameters_table`
    /// writes it.
    #[param(hidden)]
    pub table: String,
}

/// Makes and changes parameters by a table, all in one step: a part's sizes
/// from a spreadsheet. Ones the table does not name stay as they are; one
/// bad row and nothing is changed.
pub struct ParametersImport;

impl Operator for ParametersImport {
    type Params = ParametersImportParams;
    fn id() -> &'static str {
        "design.parameters_import"
    }
    fn label() -> &'static str {
        "Import Parameters"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let rows = read_table(&params.table)?;
        if rows.is_empty() {
            return Err(OpError::Failed(
                "the table has no parameters: a name and a value on each row".into(),
            ));
        }
        let d = doc.document_mut();
        let mut trial = d.design.clone();
        for (_, name, expression) in &rows {
            match trial.parameters.iter_mut().find(|p| p.name == *name) {
                Some(p) => p.expression.clone_from(expression),
                None => trial.parameters.push(kreate_scene::design::Parameter {
                    name: name.clone(),
                    expression: expression.clone(),
                    value: 0.0,
                }),
            }
        }
        // All together, so a row may read one further down.
        let problems = trial.evaluate_parameters();
        for (row, name, expression) in &rows {
            if let Some((_, why)) = problems.iter().find(|(n, _)| n == name) {
                return Err(OpError::Failed(format!(
                    "row {row}: {name} = {expression}: {why}"
                )));
            }
        }
        d.design = trial;
        parameters_changed(d)?;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ParameterRemoveParams {
    pub name: String,
}

/// Takes a parameter away. Refused while another parameter reads it, as
/// Fusion refuses; a dimension bound to it alone is let go and keeps its
/// last value.
pub struct ParameterRemove;

impl Operator for ParameterRemove {
    type Params = ParameterRemoveParams;
    fn id() -> &'static str {
        "design.parameter_remove"
    }
    fn label() -> &'static str {
        "Remove Parameter"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let name = params.name.trim();
        let d = doc.document();
        if !d.design.parameters.iter().any(|p| p.name == name) {
            return Err(OpError::Failed(format!("no parameter called {name:?}")));
        }
        // Another parameter that reads this one would be left reading
        // nothing: refused, and said which.
        let mut without = d.design.clone();
        without.parameters.retain(|p| p.name != name);
        let readers: Vec<String> = without
            .parameters
            .iter()
            .filter(|p| without.evaluate(&p.expression).is_err())
            .map(|p| p.name.clone())
            .collect();
        if !readers.is_empty() {
            return Err(OpError::Failed(format!(
                "{name} is read by {}: change or remove that first",
                readers.join(", ")
            )));
        }
        for c in &mut without.configurations {
            c.values.retain(|(n, _)| n != name);
        }
        let readers = super::configure::readers_of(&without);
        if !readers.is_empty() {
            return Err(OpError::Failed(format!(
                "{name} is read in the configuration {}: change it there first",
                readers.join(", ")
            )));
        }
        // A binding that only this parameter could read is let go: the
        // dimension stays as it is, free again.
        let kept: Vec<bool> = without
            .bindings
            .iter()
            .map(|b| without.evaluate(&b.expression).is_ok())
            .collect();
        let mut keep = kept.into_iter();
        without.bindings.retain(|_| keep.next().unwrap_or(false));
        without.settle_parameter_unit();
        let d = doc.document_mut();
        d.design = without;
        parameters_changed(d)?;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct BindParams {
    /// What is held: a sketch's constraint, a body's feature, a drawing's
    /// dimension, or a number of a wall, a room, a door or another element
    /// of a building.
    #[param(variants("sketch", "feature", "drawing", "element"))]
    pub kind: u32,
    /// The sketch, body or element, by name; empty for the active object.
    pub object: String,
    /// The constraint's place in the sketch's list, or the feature's order.
    pub index: u32,
    /// Of an element, which of its numbers: `width`, `height`, `steps`.
    pub parameter: String,
    /// What holds it: an expression of the parameters, or a number.
    pub expression: String,
}

/// Holds a dimension or a feature's amount to an expression of the
/// parameters: typing `width / 2` into a dimension.
pub struct Bind;

impl Operator for Bind {
    type Params = BindParams;
    fn id() -> &'static str {
        "design.bind"
    }
    fn label() -> &'static str {
        "Bind to Parameters"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let expression = params.expression.trim().to_string();
        d.design
            .evaluate(&expression)
            .map_err(|e| OpError::Failed(format!("{expression}: {e}")))?;
        let name = params.object.trim();
        let id = if name.is_empty() {
            d.selection.active
        } else {
            d.objects().find(|(_, o)| o.name == name).map(|(id, _)| id)
        }
        .ok_or_else(|| OpError::Failed("no such object".into()))?;
        let uid = d.object_uid(id).expect("an object");
        let o = d.object(id).expect("an object");
        let target = match params.kind {
            0 => {
                let c = o
                    .sketch
                    .get(params.index as usize)
                    .ok_or_else(|| OpError::Failed("no such constraint".into()))?;
                if !matches!(
                    c,
                    kreate_scene::sketch::Constraint::Distance { .. }
                        | kreate_scene::sketch::Constraint::Angle { .. }
                ) {
                    return Err(OpError::Failed("only a dimension can be bound".into()));
                }
                kreate_scene::design::Bound::SketchDimension {
                    sketch: uid,
                    index: params.index,
                }
            }
            2 => {
                let is_dim = o
                    .drawing
                    .as_deref()
                    .and_then(|d| d.entity(kreate_scene::drawing::EntityId(params.index)))
                    .is_some_and(|e| {
                        matches!(e.kind, kreate_scene::drawing::EntityKind::Dimension(_))
                    });
                if !is_dim {
                    return Err(OpError::Failed("no such dimension in the drawing".into()));
                }
                kreate_scene::design::Bound::DrawingDimension {
                    drawing: uid,
                    dim: params.index,
                }
            }
            3 => element_number(o, uid, &params.parameter)?,
            _ => {
                let order = u64::from(params.index);
                let Some(f) = o.features.iter().find(|f| f.order == order) else {
                    return Err(OpError::Failed("no such feature".into()));
                };
                // Those a parameter is applied to (`apply_parameters`): any
                // other took the binding, showed it, and never followed it.
                use kreate_scene::feature::Shape;
                if !matches!(
                    f.shape,
                    Shape::Extrude { .. }
                        | Shape::Revolve { .. }
                        | Shape::Round { .. }
                        | Shape::Shell { .. }
                        | Shape::Draft { .. }
                        | Shape::Rib { .. }
                        | Shape::Hole { .. }
                        | Shape::SheetMetal { .. }
                ) {
                    return Err(OpError::Failed(
                        "a parameter can drive an extrude's distance, a revolve's angle, \
                         a fillet's radius or a shell's thickness; not this feature"
                            .into(),
                    ));
                }
                kreate_scene::design::Bound::FeatureAmount { body: uid, order }
            }
        };
        let d = doc.document_mut();
        d.design.bindings.retain(|b| b.target != target);
        d.design
            .bindings
            .push(kreate_scene::design::Binding { target, expression });
        parameters_changed(d)?;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct UnbindParams {
    /// What is let go, as in `design.bind`.
    #[param(variants("sketch", "feature", "drawing", "element"))]
    pub kind: u32,
    /// The sketch, body or element, by name; empty for the active object.
    pub object: String,
    /// The constraint's place in the sketch's list, or the feature's order.
    pub index: u32,
    /// Of an element, which of its numbers: `width`, `height`, `steps`.
    pub parameter: String,
}

/// A number of an element, as what the parameters can hold.
fn element_number(
    o: &kreate_scene::Object,
    uid: kreate_scene::Uid,
    name: &str,
) -> Result<kreate_scene::design::Bound, OpError> {
    let name = name.trim();
    let line = o.generator.as_deref().unwrap_or_default();
    let Ok(call) = super::arch::read_line(line) else {
        return Err(OpError::Failed(format!(
            "{} is not a wall, a room, a door or another element of a building",
            o.name
        )));
    };
    let mut registry = crate::operator::OperatorRegistry::new();
    super::arch::register(&mut registry);
    let schema = registry.get(call.op_id).map_or(&[][..], |i| i.schema);
    let held = |name: &str| super::arch::drivable(call.op_id, &call.params, name).is_some();
    if !held(name) {
        let numbers: Vec<&str> = schema.iter().map(|p| p.name).filter(|n| held(n)).collect();
        return Err(OpError::Failed(format!(
            "{} has no number {name:?} to hold: parameter= is one of {}",
            o.name,
            numbers.join(", ")
        )));
    }
    Ok(kreate_scene::design::Bound::Element {
        object: uid,
        name: name.to_string(),
    })
}

/// Lets a dimension go: it keeps its value and can be changed again.
pub struct Unbind;

impl Operator for Unbind {
    type Params = UnbindParams;
    fn id() -> &'static str {
        "design.unbind"
    }
    fn label() -> &'static str {
        "Unbind from Parameters"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let name = params.object.trim();
        let id = if name.is_empty() {
            d.selection.active
        } else {
            d.objects().find(|(_, o)| o.name == name).map(|(id, _)| id)
        }
        .ok_or_else(|| OpError::Failed("no such object".into()))?;
        let uid = d.object_uid(id).expect("an object");
        let target = match params.kind {
            0 => kreate_scene::design::Bound::SketchDimension {
                sketch: uid,
                index: params.index,
            },
            2 => kreate_scene::design::Bound::DrawingDimension {
                drawing: uid,
                dim: params.index,
            },
            3 => kreate_scene::design::Bound::Element {
                object: uid,
                name: params.parameter.trim().to_string(),
            },
            _ => kreate_scene::design::Bound::FeatureAmount {
                body: uid,
                order: u64::from(params.index),
            },
        };
        let d = doc.document_mut();
        let before = d.design.bindings.len();
        d.design.bindings.retain(|b| b.target != target);
        d.design.settle_parameter_unit();
        Ok(if d.design.bindings.len() < before {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MateParams {
    /// The part that moves, by its name or its uid.
    pub uid: String,
    /// A point on its face and the face's outward normal, in the world.
    #[param(unit = "length")]
    pub from: [f64; 3],
    pub from_normal: [f64; 3],
    /// A point on the face it goes against, and that face's normal.
    #[param(unit = "length")]
    pub to: [f64; 3],
    pub to_normal: [f64; 3],
    /// A gap left between the faces.
    #[param(unit = "length")]
    pub offset: f64,
    /// The part it goes against, by its name or its uid. Given, the moving part is
    /// attached to it — parented, where it now sits — so the two stay
    /// together when that part moves: the mate holds, as an assembly's does.
    pub target: String,
}

/// Puts one part's face flat against another's: turned so the faces look at
/// each other, moved so the two points meet — and, given the other part,
/// attaches it there, so the mate holds when that part moves.
pub struct Mate;

impl Operator for Mate {
    type Params = MateParams;
    fn id() -> &'static str {
        "object.mate"
    }
    fn label() -> &'static str {
        "Align Faces"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if params.uid.trim().is_empty() {
            return Err(OpError::Failed("no part named".into()));
        }
        let d = doc.document();
        let id = super::object_asked(d, &params.uid)?;
        let (from, to) = (DVec3::from_array(params.from), DVec3::from_array(params.to));
        let nf = DVec3::from_array(params.from_normal).normalize_or_zero();
        let nt = DVec3::from_array(params.to_normal).normalize_or_zero();
        if nf == DVec3::ZERO || nt == DVec3::ZERO || !from.is_finite() || !to.is_finite() {
            return Err(OpError::Failed("a face needs a direction".into()));
        }
        // Turn the moving face to look back at the other, about its point,
        // then carry its point onto the other's, the gap away.
        let turn = kreate_math::DQuat::from_rotation_arc(nf, -nt);
        let to = to + nt * params.offset;
        let motion = kreate_math::DAffine3::from_translation(to)
            * kreate_math::DAffine3::from_quat(turn)
            * kreate_math::DAffine3::from_translation(-from);
        let object = d.object(id).expect("found");
        let above = d.world_transform(id) * object.transform.to_affine().inverse();
        let local = above.inverse() * motion * above * object.transform.to_affine();
        let (scale, rotation, translation) = local.to_scale_rotation_translation();
        if !translation.is_finite() || !rotation.is_finite() {
            return Err(OpError::Failed(
                "the parts cannot be put together that way".into(),
            ));
        }
        let target = match params.target.trim() {
            "" => None,
            target => Some(super::object_asked(d, target)?),
        };
        let target = target.filter(|t| *t != id);
        // The mate itself, to keep: each face in its own part's space,
        // where it stays the face it is whatever is moved after.
        let kept = target.and_then(|target| {
            let (own, other) = (
                (motion * d.world_transform(id)).inverse(),
                d.world_transform(target).inverse(),
            );
            let mate = kreate_scene::document::Mate {
                target: d.object_uid(target)?,
                from: own.transform_point3(to),
                from_normal: own.transform_vector3(-nt).normalize_or_zero(),
                to: other.transform_point3(to - nt * params.offset),
                to_normal: other.transform_vector3(nt).normalize_or_zero(),
                offset: params.offset,
                angle: 0.0,
            };
            (mate.from.is_finite() && mate.to.is_finite()).then_some(mate)
        });
        let moving_uid = d.object_uid(id);
        let d = doc.document_mut();
        let o = d.object_mut(id).expect("found");
        o.transform.translation = translation;
        o.transform.rotation = rotation.normalize();
        o.transform.scale = scale;
        o.mate = None;
        if let Some(target) = target {
            // Where it now sits, kept: parenting does not move it. A part
            // that would end up its own ancestor stays unattached.
            if d.set_parent(id, Some(target)).is_ok() {
                d.object_mut(id).expect("found").mate = kept;
            }
            if let (Some(body_a), Some(m)) = (moving_uid, kept) {
                d.design
                    .assembly_mates
                    .push(kreate_scene::assembly::AssemblyMate {
                        body_a,
                        anchor_a: m.from,
                        axis_a: m.from_normal,
                        body_b: m.target,
                        anchor_b: m.to,
                        axis_b: m.to_normal,
                        kind: kreate_scene::assembly::AssemblyMateKind::Planar {
                            offset: m.offset,
                            flip: true,
                        },
                    });
                if d.design.grounded.is_empty() {
                    d.design.grounded.push(m.target);
                }
                let mate_count = d
                    .design
                    .assembly_mates
                    .iter()
                    .filter(|am| am.body_a == body_a || am.body_b == body_a)
                    .count();
                if mate_count >= 2 {
                    kreate_scene::assembly::solve_document_assembly(d);
                }
            }
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MateSetParams {
    /// The mated part, by its name or its uid; empty for the active object.
    pub uid: String,
    /// The gap between the two faces.
    #[param(unit = "length", soft_min = -0.1, soft_max = 0.1)]
    pub offset: f64,
    /// How far the part is turned about the faces' normal from where it
    /// was put.
    #[param(unit = "angle")]
    pub angle: f64,
    /// Take the mate off; the part stays where it is, and attached.
    pub remove: bool,
}

/// The part's mate, for the operator's parameters to start from.
fn mated(doc: &Document, uid: &str) -> Option<kreate_scene::document::ObjectId> {
    let id = match uid.trim() {
        "" => doc.selection.active?,
        uid => super::object_asked(doc, uid).ok()?,
    };
    doc.object(id)?.mate.map(|_| id)
}

/// The solver's own record of `id`'s mate, which `object.mate` left beside
/// the one on the part: what changes the one has to change the other, or the
/// next solve puts the part back by the mate as it was.
fn solver_mate(doc: &Document, id: kreate_scene::document::ObjectId) -> Option<usize> {
    let part = doc.object_uid(id)?;
    let mate = doc.object(id)?.mate?;
    doc.design.assembly_mates.iter().rposition(|m| {
        m.body_a == part
            && m.body_b == mate.target
            && m.anchor_a.abs_diff_eq(mate.from, 1e-9)
            && m.anchor_b.abs_diff_eq(mate.to, 1e-9)
    })
}

/// Changes a mate's gap or its turn, the part put again by it: the two
/// faces stay face to face. Fusion's Edit Joint, for a planar one.
pub struct MateSet;

impl Operator for MateSet {
    type Params = MateSetParams;
    fn id() -> &'static str {
        "object.mate_set"
    }
    fn label() -> &'static str {
        "Edit Mate"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    /// What the mate is now: a line that gives only the gap keeps the turn.
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let uid = match given.get("uid") {
            Some(crate::property::PropertyValue::Text(s)) => s.clone(),
            _ => String::new(),
        };
        let mate = doc.object(mated(doc, &uid)?)?.mate?;
        Some(MateSetParams {
            uid,
            offset: mate.offset,
            angle: mate.angle,
            remove: false,
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let id =
            mated(d, &params.uid).ok_or_else(|| OpError::Failed("this part has no mate".into()))?;
        let mate = d.object(id).and_then(|o| o.mate).expect("mated");
        let solved = solver_mate(d, id);
        if params.remove {
            let d = doc.document_mut();
            if let Some(at) = solved {
                d.design.assembly_mates.remove(at);
            }
            d.object_mut(id).expect("found").mate = None;
            return Ok(OpResult::Finished);
        }
        if !params.offset.is_finite() || !params.angle.is_finite() {
            return Err(OpError::Failed("not a number".into()));
        }
        let Some(target) = d.object_by_uid(mate.target) else {
            return Err(OpError::Failed(
                "the part it was mated to is gone; remove the mate".into(),
            ));
        };
        // The faces as they are in the world now.
        let (own, other) = (d.world_transform(id), d.world_transform(target));
        let (from, nf) = (
            own.transform_point3(mate.from),
            own.transform_vector3(mate.from_normal).normalize_or_zero(),
        );
        let (to, nt) = (
            other.transform_point3(mate.to),
            other.transform_vector3(mate.to_normal).normalize_or_zero(),
        );
        if nf == DVec3::ZERO || nt == DVec3::ZERO {
            return Err(OpError::Failed("a face needs a direction".into()));
        }
        // Face to face again if something turned it away, then about the
        // normal by what the angle has changed by, then to the gap.
        let face = kreate_math::DQuat::from_rotation_arc(nf, -nt);
        let spin = kreate_math::DQuat::from_axis_angle(nt, params.angle - mate.angle);
        let motion = kreate_math::DAffine3::from_translation(to + nt * params.offset)
            * kreate_math::DAffine3::from_quat(spin * face)
            * kreate_math::DAffine3::from_translation(-from);
        let object = d.object(id).expect("found");
        let above = own * object.transform.to_affine().inverse();
        let local = above.inverse() * motion * above * object.transform.to_affine();
        let (scale, rotation, translation) = local.to_scale_rotation_translation();
        if !translation.is_finite() || !rotation.is_finite() {
            return Err(OpError::Failed(
                "the parts cannot be put together that way".into(),
            ));
        }
        let o = doc.document_mut().object_mut(id).expect("found");
        let before = (o.transform, o.mate);
        o.transform.translation = translation;
        o.transform.rotation = rotation.normalize();
        o.transform.scale = scale;
        if let Some(m) = &mut o.mate {
            m.offset = params.offset;
            m.angle = params.angle;
        }
        // To within rounding: the same values again put it where it is.
        let same = o.mate == before.1
            && o.transform
                .translation
                .abs_diff_eq(before.0.translation, 1e-12)
            && o.transform.rotation.abs_diff_eq(before.0.rotation, 1e-12);
        if same {
            o.transform = before.0;
            return Ok(OpResult::Cancelled);
        }
        if let Some(kreate_scene::assembly::AssemblyMateKind::Planar { offset, .. }) = solved
            .and_then(|at| doc.document_mut().design.assembly_mates.get_mut(at))
            .map(|m| &mut m.kind)
        {
            *offset = params.offset;
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SectionSetParams {
    /// Cut the view.
    pub enabled: bool,
    /// Across which axis, or the work plane (the 3D cursor's Z).
    #[param(variants("x", "y", "z", "cursor"))]
    pub axis: u32,
    /// How far along the axis the plane is.
    #[param(unit = "length", soft_min = -10.0, soft_max = 10.0)]
    pub offset: f64,
    /// Keep the other side.
    pub flip: bool,
    /// Close the cut, so walls read as solid.
    pub cap: bool,
}

impl Default for SectionSetParams {
    fn default() -> Self {
        Self {
            enabled: false,
            axis: 0,
            offset: 0.0,
            flip: false,
            cap: true,
        }
    }
}

/// The section as the operator's parameters, for the panel.
pub fn section_params(doc: &Document) -> SectionSetParams {
    match doc.design.section {
        Some(s) => SectionSetParams {
            enabled: true,
            axis: s.axis,
            offset: s.offset,
            flip: s.flip,
            cap: s.cap,
        },
        None => SectionSetParams::default(),
    }
}

/// Turns the section view on or off, or moves its plane.
pub struct SectionSet;

impl Operator for SectionSet {
    type Params = SectionSetParams;
    fn id() -> &'static str {
        "scene.section_set"
    }
    fn label() -> &'static str {
        "Section View"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        Some(section_params(doc))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let section = (params.enabled && params.offset.is_finite()).then_some(Section {
            axis: params.axis.min(3),
            offset: params.offset,
            flip: params.flip,
            cap: params.cap,
        });
        if doc.document().design.section == section {
            return Ok(OpResult::Cancelled);
        }
        doc.document_mut().design.section = section;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DensitySetParams {
    /// Kilograms per cubic metre: PLA about 1240, aluminium 2700, steel 7850.
    #[param(min = 0.0, soft_max = 20000.0)]
    pub density: f64,
}

/// What the parts are made of, for their mass.
pub struct DensitySet;

impl Operator for DensitySet {
    type Params = DensitySetParams;
    fn id() -> &'static str {
        "scene.density_set"
    }
    fn label() -> &'static str {
        "Set Density"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !params.density.is_finite()
            || params.density < 0.0
            || doc.document().design.density == params.density
        {
            return Ok(OpResult::Cancelled);
        }
        doc.document_mut().design.density = params.density;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MeasureAddParams {
    /// Two points for a distance, three for the angle at the middle one:
    /// x, y, z each, in the world.
    #[param(unit = "length")]
    pub points: Vec<f64>,
}

/// Leaves a dimension on the scene — what the Measure tool's clicks make.
pub struct MeasureAdd;

impl Operator for MeasureAdd {
    type Params = MeasureAddParams;
    fn id() -> &'static str {
        "measure.add"
    }
    fn label() -> &'static str {
        "Add Measurement"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let (chunks, rest) = params.points.as_chunks::<3>();
        let m = Measurement {
            points: chunks.iter().map(|c| DVec3::from_array(*c)).collect(),
        };
        if !rest.is_empty() || !m.is_valid() {
            return Err(OpError::Failed(
                "a measurement is two points, or three for an angle".into(),
            ));
        }
        doc.document_mut().design.measurements.push(m);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MeasureRemoveParams {
    /// Which one, in the order they were taken.
    pub index: u32,
    /// Every one of them instead.
    pub all: bool,
}

/// Takes a dimension off the scene, or all of them.
pub struct MeasureRemove;

impl Operator for MeasureRemove {
    type Params = MeasureRemoveParams;
    fn id() -> &'static str {
        "measure.remove"
    }
    fn label() -> &'static str {
        "Remove Measurement"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.measurements.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let list = &doc.document().design.measurements;
        if list.is_empty() || (!params.all && params.index as usize >= list.len()) {
            return Ok(OpResult::Cancelled);
        }
        let list = &mut doc.document_mut().design.measurements;
        if params.all {
            list.clear();
        } else {
            list.remove(params.index as usize);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct UnitsSetParams {
    /// The unit lengths are shown and typed in.
    #[param(variants("metres", "centimetres", "millimetres", "inches", "feet"))]
    pub length: u32,
}

/// The scene's units as the operator's parameters, for the panel.
pub fn units_params(doc: &Document) -> UnitsSetParams {
    UnitsSetParams {
        length: doc.design.length_unit.index(),
    }
}

/// Sets the unit lengths are shown and typed in. Nothing in the model
/// changes: lengths are metres underneath whatever this says, and a design's
/// parameters go on in the unit they were written in.
pub struct UnitsSet;

impl Operator for UnitsSet {
    type Params = UnitsSetParams;
    fn id() -> &'static str {
        "scene.units_set"
    }
    fn label() -> &'static str {
        "Set Units"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let unit = LengthUnit::from_index(params.length);
        if doc.document().design.length_unit == unit {
            crate::report::say(format!("lengths are shown in {} already", unit.tag()));
            return Ok(OpResult::Cancelled);
        }
        let design = &mut doc.document_mut().design;
        design.show_lengths_in(unit);
        if let Some(own) = design.parameter_unit {
            crate::report::say(format!(
                "a plain number in the design's parameters is still in {}; one may say its unit, \
                 as 12{} does",
                own.tag(),
                unit.symbol()
            ));
        }
        Ok(OpResult::Finished)
    }
}

// --- assembly solver, grounding & non-destructive exploded view --------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SolveAssemblyParams {
    /// Remove all stored assembly mates instead of solving.
    pub clear: bool,
}

/// Solves all multi-part constraints stored in `doc.design.assembly_mates`
/// simultaneously, holding grounded parts fixed.
pub struct SolveAssembly;

impl Operator for SolveAssembly {
    type Params = SolveAssemblyParams;
    fn id() -> &'static str {
        "assembly.solve"
    }
    fn label() -> &'static str {
        "Solve Assembly Mates"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.assembly_mates.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        if params.clear {
            if d.design.assembly_mates.is_empty() {
                return Ok(OpResult::Cancelled);
            }
            d.design.assembly_mates.clear();
            return Ok(OpResult::Finished);
        }
        if d.design.assembly_mates.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        kreate_scene::assembly::solve_document_assembly(d);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ToggleGroundParams {
    /// The part to toggle, by its name or its uid; empty for the selected ones.
    pub uid: String,
}

/// Marks or unmarks the selected part(s) as grounded (fixed) for the
/// multi-constraint assembly solver.
pub struct ToggleGround;

impl Operator for ToggleGround {
    type Params = ToggleGroundParams;
    fn id() -> &'static str {
        "assembly.ground"
    }
    fn label() -> &'static str {
        "Ground Part"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection.active.is_some() || !doc.selection.objects.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let targets: Vec<kreate_scene::Uid> = if !params.uid.trim().is_empty() {
            let named = super::object_asked(d, &params.uid)?;
            d.object_uid(named).into_iter().collect()
        } else if !d.selection.objects.is_empty() {
            d.selection
                .objects
                .iter()
                .filter_map(|&id| d.object_uid(id))
                .collect()
        } else if let Some(active) = d.selection.active {
            d.object_uid(active).into_iter().collect()
        } else {
            Vec::new()
        };
        if targets.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        for uid in targets {
            if let Some(pos) = d.design.grounded.iter().position(|u| *u == uid) {
                d.design.grounded.remove(pos);
            } else {
                d.design.grounded.push(uid);
            }
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ExplodeViewParams {
    /// Non-destructive explosion factor in `0.0..=1.0`.
    #[param(soft_min = 0.0, soft_max = 1.0)]
    pub factor: f64,
    /// Radial spread distance at `factor = 1.0`.
    #[param(unit = "length", soft_min = 0.0, soft_max = 1.0)]
    pub spread: f64,
    /// Recompute radial directions from current part centroids.
    pub recompute: bool,
}

impl Default for ExplodeViewParams {
    fn default() -> Self {
        Self {
            factor: 0.5,
            spread: 0.15,
            recompute: false,
        }
    }
}

/// Current non-destructive exploded view parameters for the panel.
pub fn explode_view_params(doc: &Document) -> ExplodeViewParams {
    let spread = if doc.design.exploded.offsets.is_empty() {
        0.15
    } else {
        let sum: f64 = doc
            .design
            .exploded
            .offsets
            .values()
            .map(|v| v.length())
            .sum();
        (sum / doc.design.exploded.offsets.len() as f64).max(0.01)
    };
    ExplodeViewParams {
        factor: doc.design.exploded.factor,
        spread,
        recompute: false,
    }
}

/// Toggles or adjusts the non-destructive exploded assembly view without
/// modifying any authored `object.transform`.
pub struct ExplodeView;

impl Operator for ExplodeView {
    type Params = ExplodeViewParams;
    fn id() -> &'static str {
        "assembly.explode_view"
    }
    fn label() -> &'static str {
        "Exploded View"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let factor = if params.factor.is_finite() {
            params.factor.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let spread = if params.spread.is_finite() && params.spread > 1e-6 {
            params.spread
        } else {
            0.15
        };
        let d = doc.document_mut();
        if params.recompute || (factor > 0.0 && d.design.exploded.offsets.is_empty()) {
            d.design.exploded = kreate_scene::assembly::ExplodedState::auto_radial(d, spread);
        }
        d.design.exploded.factor = factor;
        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::{OperatorRegistry, PropertyMap, PropertyValue};

    #[test]
    fn a_table_of_parameters_goes_out_and_comes_back() {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut doc = Document::new();
        let mut history = History::new();
        let mut import = |doc: &mut Document, table: &str| {
            let mut p = PropertyMap::new();
            p.set("table", PropertyValue::Text(table.into()));
            let ctx = Context::default();
            history.dispatch(&registry, doc, &ctx, "design.parameters_import", &p)
        };
        let values = |doc: &Document| -> Vec<(String, f64)> {
            doc.design
                .parameters
                .iter()
                .map(|p| (p.name.clone(), p.value))
                .collect()
        };
        // A row reads one after it; a heading, a mark and empty rows pass.
        import(
            &mut doc,
            "\u{feff}Name,Expression\r\nhalf,width / 2\r\n\r\nwidth,40\r\n",
        )
        .unwrap();
        let want = vec![("half".to_string(), 20.0), ("width".to_string(), 40.0)];
        assert_eq!(values(&doc), want);
        // What is written reads back the same.
        let table = parameters_table(&doc);
        assert!(table.contains("half,width / 2,20\r\n"), "{table}");
        import(&mut doc, &table).unwrap();
        assert_eq!(values(&doc), want);
        // A spreadsheet that parts with semicolons, quotes and all; what it
        // does not name is kept.
        import(&mut doc, "width;\"50\";50\nbig;\"max(width; 3)\";").unwrap_err();
        assert_eq!(values(&doc), want, "one bad row and nothing changes");
        import(&mut doc, "width;\"50\";50").unwrap();
        assert_eq!(values(&doc)[0].1, 25.0);
        for bad in ["", "name,expression", "2x,4", "w", "a,b\nb,a"] {
            assert!(import(&mut doc, bad).is_err(), "{bad:?}");
        }
        // One made to read itself through another is refused as well.
        let mut p = PropertyMap::new();
        p.set("name", PropertyValue::Text("width".into()));
        p.set("expression", PropertyValue::Text("half + 1".into()));
        let ctx = Context::default();
        let round = history.dispatch(&registry, &mut doc, &ctx, "design.parameter_set", &p);
        assert!(round.is_err());
        assert_eq!(values(&doc)[0].1, 25.0);
    }

    /// `width = 40` holds a sketch's side and an extrude's height; change
    /// it and both follow, through the file as well.
    #[test]
    fn parameters_hold_dimensions_and_features_and_follow_a_change() {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut doc = Document::new();
        doc.design.length_unit = kreate_scene::design::LengthUnit::Millimetres;
        let history = std::cell::RefCell::new(History::new());
        let ctx = Context::default();
        let run = |doc: &mut Document, id: &str, pairs: &[(&'static str, PropertyValue)]| {
            let mut p = PropertyMap::new();
            for (k, v) in pairs {
                p.set(k, v.clone());
            }
            history.borrow_mut().dispatch(&registry, doc, &ctx, id, &p)
        };
        let v = |x: f64| PropertyValue::Float(x);
        let t = |x: &str| PropertyValue::Text(x.to_string());
        // A 30 x 20 mm plate, its width dimensioned.
        run(&mut doc, "sketch.new", &[]).unwrap();
        let sketch = doc.selection.active.unwrap();
        run(
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.03, 0.02, 0.0])),
                ("join", PropertyValue::Int(1)),
            ],
        )
        .unwrap();
        run(
            &mut doc,
            "sketch.constrain",
            &[
                ("kind", PropertyValue::Enum(0)),
                ("points", PropertyValue::Ints(vec![0, 1])),
                ("value", v(0.03)),
            ],
        )
        .unwrap();
        let dim = doc.object(sketch).unwrap().sketch.len() as i64 - 1;
        run(
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.01, 0.01])),
                ("distance", v(0.01)),
            ],
        )
        .unwrap();
        let body = doc
            .objects()
            .find(|(_, o)| !o.features.is_empty())
            .map(|(id, _)| id)
            .unwrap();
        let body_name = doc.object(body).unwrap().name.clone();
        let order = doc.object(body).unwrap().features[0].order;

        // The parameters, and what is held to them.
        run(
            &mut doc,
            "design.parameter_set",
            &[("name", t("width")), ("expression", t("40"))],
        )
        .unwrap();
        run(
            &mut doc,
            "design.parameter_set",
            &[("name", t("height")), ("expression", t("width / 4"))],
        )
        .unwrap();
        assert!(run(
            &mut doc,
            "design.parameter_set",
            &[("name", t("2bad")), ("expression", t("1"))]
        )
        .is_err());
        assert!(run(
            &mut doc,
            "design.parameter_set",
            &[("name", t("loop")), ("expression", t("nope + 1"))]
        )
        .is_err());
        doc.selection.clear();
        doc.selection.add(sketch);
        doc.selection.active = Some(sketch);
        run(
            &mut doc,
            "design.bind",
            &[
                ("kind", PropertyValue::Enum(0)),
                ("index", PropertyValue::Int(dim)),
                ("expression", t("width")),
            ],
        )
        .unwrap();
        run(
            &mut doc,
            "design.bind",
            &[
                ("kind", PropertyValue::Enum(1)),
                ("object", t(&body_name)),
                ("index", PropertyValue::Int(order as i64)),
                ("expression", t("height")),
            ],
        )
        .unwrap();
        let width = |d: &Document| {
            let p = crate::ops::sketch_draw::points(d, sketch);
            (p[1] - p[0]).length()
        };
        let height = |d: &Document| match d.object(body).unwrap().features[0].shape {
            kreate_scene::feature::Shape::Extrude { distance, .. } => distance,
            _ => unreachable!(),
        };
        assert!((width(&doc) - 0.04).abs() < 1e-6, "40 mm: {}", width(&doc));
        assert!(
            (height(&doc) - 0.01).abs() < 1e-9,
            "10 mm: {}",
            height(&doc)
        );

        // Changed: both follow.
        run(
            &mut doc,
            "design.parameter_set",
            &[("name", t("width")), ("expression", t("60"))],
        )
        .unwrap();
        assert!((width(&doc) - 0.06).abs() < 1e-6, "{}", width(&doc));
        assert!((height(&doc) - 0.015).abs() < 1e-9, "{}", height(&doc));
        // Undone: back, as one step.
        assert!(history.borrow_mut().undo(&mut doc));
        doc.apply_parameters();
        assert!((width(&doc) - 0.04).abs() < 1e-6, "{}", width(&doc));

        // Through the file.
        let bytes = kreate_io::container::write(&doc, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        assert_eq!(back.design.parameters.len(), 2);
        assert_eq!(back.design.bindings.len(), 2);
        assert!((back.design.parameters[1].value - 10.0).abs() < 1e-9);

        // Read in inches from now on: the part is as large as it was, here and
        // in the file, and a unit can be written.
        let inches = [("length", PropertyValue::Enum(3))];
        run(&mut doc, "scene.units_set", &inches).unwrap();
        doc.apply_parameters();
        assert!((width(&doc) - 0.04).abs() < 1e-6, "{}", width(&doc));
        assert!((height(&doc) - 0.01).abs() < 1e-9, "{}", height(&doc));
        let bytes = kreate_io::container::write(&doc, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        assert_eq!(back.design.parameters, doc.design.parameters);
        assert_eq!(back.design.parameters_in().symbol(), "mm");
        assert_eq!(back.design.length_unit.symbol(), "in");
        let two = [("name", t("width")), ("expression", t("2in"))];
        run(&mut doc, "design.parameter_set", &two).unwrap();
        assert!((width(&doc) - 0.0508).abs() < 1e-6, "{}", width(&doc));
        history.borrow_mut().undo(&mut doc);
        let back = [("length", PropertyValue::Enum(2))];
        run(&mut doc, "scene.units_set", &back).unwrap();
        assert_eq!(doc.design.parameter_unit, None);
        assert!((width(&doc) - 0.04).abs() < 1e-6, "{}", width(&doc));

        // Let go: a number typed sets it and it no longer follows.
        run(
            &mut doc,
            "design.unbind",
            &[
                ("kind", PropertyValue::Enum(0)),
                ("index", PropertyValue::Int(dim)),
            ],
        )
        .unwrap();
        run(
            &mut doc,
            "design.parameter_set",
            &[("name", t("width")), ("expression", t("80"))],
        )
        .unwrap();
        assert!(
            (width(&doc) - 0.04).abs() < 1e-6,
            "left alone: {}",
            width(&doc)
        );
        // Removed: refused while `height` reads it; `height` gone, the
        // extrude is let go with its last height, and then `width` may go.
        assert!(run(&mut doc, "design.parameter_remove", &[("name", t("width"))]).is_err());
        run(
            &mut doc,
            "design.parameter_remove",
            &[("name", t("height"))],
        )
        .unwrap();
        assert!(
            doc.design.bindings.is_empty(),
            "the extrude read height, so it was let go"
        );
        assert!((height(&doc) - 0.02).abs() < 1e-9, "{}", height(&doc));
        run(&mut doc, "design.parameter_remove", &[("name", t("width"))]).unwrap();
        assert!(doc.design.parameters.is_empty());
    }

    #[test]
    fn measurements_are_added_and_removed() {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut doc = Document::new();
        let mut history = History::new();
        let ctx = Context::default();
        let mut run = |doc: &mut Document, id: &str, pairs: &[(&'static str, PropertyValue)]| {
            let mut p = PropertyMap::new();
            for (k, v) in pairs {
                p.set(k, v.clone());
            }
            history.dispatch(&registry, doc, &ctx, id, &p)
        };
        let two = PropertyValue::Floats(vec![0.0, 0.0, 0.0, 0.0, 0.0, 0.02]);
        run(&mut doc, "measure.add", &[("points", two)]).unwrap();
        assert_eq!(doc.design.measurements[0].length(), Some(0.02));
        let bad = PropertyValue::Floats(vec![1.0, 2.0]);
        assert!(run(&mut doc, "measure.add", &[("points", bad)]).is_err());
        let three = PropertyValue::Floats(vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        run(&mut doc, "measure.add", &[("points", three)]).unwrap();
        assert_eq!(doc.design.measurements.len(), 2);
        run(
            &mut doc,
            "measure.remove",
            &[("index", PropertyValue::Int(0))],
        )
        .unwrap();
        assert!(doc.design.measurements[0].angle().is_some());
        run(
            &mut doc,
            "measure.remove",
            &[("all", PropertyValue::Bool(true))],
        )
        .unwrap();
        assert!(doc.design.measurements.is_empty());
    }

    #[test]
    fn a_face_goes_flat_against_another() {
        use kreate_scene::document::{Object, ObjectData};
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(2.0));
        let a = doc.add_object(Object::new("A", ObjectData::Mesh(mesh)));
        doc.object_mut(a).unwrap().transform.translation = DVec3::new(5.0, 3.0, 0.0);
        let uid = doc.object_uid(a).unwrap().raw().to_string();
        let mut history = History::new();
        let mut p = PropertyMap::new();
        // A's +X face (its middle at (6, 3, 0)) onto the top of something at
        // the origin, two up: A ends standing on it, its +X face down.
        p.set("uid", PropertyValue::Text(uid));
        p.set("from", PropertyValue::Vec3([6.0, 3.0, 0.0]));
        p.set("from_normal", PropertyValue::Vec3([1.0, 0.0, 0.0]));
        p.set("to", PropertyValue::Vec3([0.0, 0.0, 2.0]));
        p.set("to_normal", PropertyValue::Vec3([0.0, 0.0, 1.0]));
        history
            .dispatch(&registry, &mut doc, &Context::default(), "object.mate", &p)
            .unwrap();
        let world = doc.world_transform(a);
        let centre = world.transform_point3(DVec3::ZERO);
        assert!(
            (centre - DVec3::new(0.0, 0.0, 3.0)).length() < 1e-9,
            "{centre}"
        );
        let face = world.transform_vector3(DVec3::X);
        assert!(
            (face - DVec3::new(0.0, 0.0, -1.0)).length() < 1e-9,
            "{face}"
        );
    }

    /// Mated to a part, the mate is kept: its gap changed lifts the part
    /// off the face by that much, its turn spins it about the faces'
    /// normal with the faces still together, and both hold after the other
    /// part has been moved and turned. Removed, the part stays put.
    #[test]
    fn a_mate_is_kept_and_its_gap_and_turn_changed() {
        use kreate_scene::document::{Object, ObjectData};
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(2.0));
        let a = doc.add_object(Object::new("A", ObjectData::Mesh(mesh)));
        let b = doc.add_object(Object::new("B", ObjectData::Mesh(mesh)));
        doc.object_mut(a).unwrap().transform.translation = DVec3::new(5.0, 3.0, 0.0);
        let uid = |doc: &Document, id| doc.object_uid(id).unwrap().raw().to_string();
        let mut history = History::new();
        let ctx = Context::default();
        let mut p = PropertyMap::new();
        // A's +X face onto B's top (B is 2 across, at the origin), off its
        // middle so a turn shows.
        p.set("uid", PropertyValue::Text(uid(&doc, a)));
        p.set("target", PropertyValue::Text(uid(&doc, b)));
        p.set("from", PropertyValue::Vec3([6.0, 3.5, 0.0]));
        p.set("from_normal", PropertyValue::Vec3([1.0, 0.0, 0.0]));
        p.set("to", PropertyValue::Vec3([0.0, 0.0, 1.0]));
        p.set("to_normal", PropertyValue::Vec3([0.0, 0.0, 1.0]));
        history
            .dispatch(&registry, &mut doc, &ctx, "object.mate", &p)
            .unwrap();
        let mate = doc.object(a).unwrap().mate.expect("kept");
        assert_eq!(mate.target, doc.object_uid(b).unwrap());
        assert_eq!(doc.object(a).unwrap().parent, Some(b));
        // The mated point of A, in the world.
        let point = |doc: &Document| doc.world_transform(a).transform_point3(mate.from);
        assert!((point(&doc) - DVec3::new(0.0, 0.0, 1.0)).length() < 1e-9);

        let set =
            |doc: &mut Document, history: &mut History, pairs: &[(&'static str, PropertyValue)]| {
                let mut p = PropertyMap::new();
                p.set("uid", PropertyValue::Text(uid(doc, a)));
                for (k, v) in pairs {
                    p.set(k, v.clone());
                }
                history.dispatch(&registry, doc, &ctx, "object.mate_set", &p)
            };
        // A gap of a half: the point is that far off B's top, the face
        // still looking down at it.
        set(
            &mut doc,
            &mut history,
            &[("offset", PropertyValue::Float(0.5))],
        )
        .unwrap();
        assert!(
            (point(&doc) - DVec3::new(0.0, 0.0, 1.5)).length() < 1e-9,
            "{}",
            point(&doc)
        );
        let down = doc.world_transform(a).transform_vector3(mate.from_normal);
        assert!((down - DVec3::NEG_Z).length() < 1e-9, "{down}");
        // B moved and turned: A goes with it, and a quarter turn of the
        // mate then spins A about the faces' normal, the mated point where
        // it was and the gap as it was.
        let t = &mut doc.object_mut(b).unwrap().transform;
        t.translation = DVec3::new(1.0, -2.0, 0.5);
        t.rotation = kreate_math::DQuat::from_rotation_y(0.7);
        let (before, centre) = (
            point(&doc),
            doc.world_transform(a).transform_point3(DVec3::ZERO),
        );
        set(
            &mut doc,
            &mut history,
            // Both, as the panel sends them; a script's line that names
            // one keeps the other (`current`).
            &[
                ("offset", PropertyValue::Float(0.5)),
                ("angle", PropertyValue::Float(std::f64::consts::FRAC_PI_2)),
            ],
        )
        .unwrap();
        let kept = doc.object(a).unwrap().mate.unwrap();
        assert_eq!(
            (kept.offset, kept.angle),
            (0.5, std::f64::consts::FRAC_PI_2)
        );
        assert!(
            (point(&doc) - before).length() < 1e-9,
            "the mated point stays"
        );
        let moved = doc.world_transform(a).transform_point3(DVec3::ZERO);
        assert!((moved - centre).length() > 0.1, "the part turned about it");
        let normal = doc.world_transform(b).transform_vector3(DVec3::Z);
        let facing = doc.world_transform(a).transform_vector3(mate.from_normal);
        assert!((facing + normal).length() < 1e-9, "still face to face");
        // The same again changes nothing.
        assert_eq!(
            set(
                &mut doc,
                &mut history,
                &[
                    ("offset", PropertyValue::Float(0.5)),
                    ("angle", PropertyValue::Float(std::f64::consts::FRAC_PI_2)),
                ],
            ),
            Ok(OpResult::Cancelled)
        );
        // Removed: no mate, the part where it is, still attached.
        let place = doc.world_transform(a);
        set(
            &mut doc,
            &mut history,
            &[("remove", PropertyValue::Bool(true))],
        )
        .unwrap();
        assert!(doc.object(a).unwrap().mate.is_none());
        assert!(doc.world_transform(a).abs_diff_eq(place, 1e-12));
        assert!(set(&mut doc, &mut history, &[]).is_err(), "no mate to edit");
    }

    #[test]
    fn the_unit_is_set_and_undone() {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut doc = Document::new();
        let mut history = History::new();
        let mut p = PropertyMap::new();
        p.set("length", PropertyValue::Enum(2));
        let ctx = Context::default();
        history
            .dispatch(&registry, &mut doc, &ctx, "scene.units_set", &p)
            .unwrap();
        assert_eq!(doc.design.length_unit, LengthUnit::Millimetres);
        assert!(history.undo(&mut doc));
        assert_eq!(doc.design.length_unit, LengthUnit::Metres);
    }

    #[test]
    fn assembly_ground_solve_and_non_destructive_explode_view() {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut doc = Document::new();
        let m = doc.add_mesh(kreate_mesh::primitives::cube(0.02));
        let base = doc.add_object(kreate_scene::Object::new(
            "Base",
            kreate_scene::ObjectData::Mesh(m),
        ));
        let mut cap = kreate_scene::Object::new("Cap", kreate_scene::ObjectData::Mesh(m));
        cap.transform.translation = DVec3::new(0.04, 0.0, 0.08);
        let cap_id = doc.add_object(cap);
        let base_uid = doc.object_uid(base).unwrap();
        let cap_uid = doc.object_uid(cap_id).unwrap();

        let mut history = History::new();
        let ctx = Context::default();

        // Ground the base part via assembly.ground.
        doc.selection.active = Some(base);
        history
            .dispatch(
                &registry,
                &mut doc,
                &ctx,
                "assembly.ground",
                &PropertyMap::new(),
            )
            .unwrap();
        assert_eq!(doc.design.grounded, vec![base_uid]);

        // Add planar + concentric mates and run assembly.solve.
        doc.design
            .assembly_mates
            .push(kreate_scene::assembly::AssemblyMate {
                body_a: cap_uid,
                anchor_a: DVec3::ZERO,
                axis_a: -DVec3::Z,
                body_b: base_uid,
                anchor_b: DVec3::new(0.0, 0.0, 0.02),
                axis_b: DVec3::Z,
                kind: kreate_scene::assembly::AssemblyMateKind::Planar {
                    offset: 0.0,
                    flip: true,
                },
            });
        doc.design
            .assembly_mates
            .push(kreate_scene::assembly::AssemblyMate {
                body_a: cap_uid,
                anchor_a: DVec3::ZERO,
                axis_a: DVec3::Z,
                body_b: base_uid,
                anchor_b: DVec3::ZERO,
                axis_b: DVec3::Z,
                kind: kreate_scene::assembly::AssemblyMateKind::Concentric { axial_offset: None },
            });
        history
            .dispatch(
                &registry,
                &mut doc,
                &ctx,
                "assembly.solve",
                &PropertyMap::new(),
            )
            .unwrap();
        let solved_cap = doc.world_transform(cap_id).translation;
        assert!(solved_cap.distance(DVec3::new(0.0, 0.0, 0.02)) < 1e-4);

        // Non-destructive exploded view moves visual world_transform without
        // mutating the authored transform.
        let mut ep = PropertyMap::new();
        ep.set("factor", PropertyValue::Float(1.0));
        ep.set("spread", PropertyValue::Float(0.1));
        history
            .dispatch(&registry, &mut doc, &ctx, "assembly.explode_view", &ep)
            .unwrap();
        assert!((doc.design.exploded.factor - 1.0).abs() < 1e-9);
        assert!(
            doc.design
                .exploded
                .world_transform(&doc, cap_id)
                .translation
                .distance(solved_cap)
                > 0.05
        );
        // Authored transform stays untouched.
        assert!(doc.world_transform(cap_id).translation.distance(solved_cap) < 1e-9);

        // Collapsing back to factor=0 returns parts to exact mated poses.
        let mut collapse = PropertyMap::new();
        collapse.set("factor", PropertyValue::Float(0.0));
        history
            .dispatch(
                &registry,
                &mut doc,
                &ctx,
                "assembly.explode_view",
                &collapse,
            )
            .unwrap();
        assert!(
            doc.design
                .exploded
                .world_transform(&doc, cap_id)
                .translation
                .distance(solved_cap)
                < 1e-9
        );
    }
}
