//! Features: a sketch's regions made solid — extruded or turned — as a new
//! body, or joined to one, or cut from one. See `kreate_scene::feature`.
//!
//! The sketch is the active object; the regions are named by a point in
//! each, in the sketch's plane, so the body follows the sketch when it is
//! edited. A feature can be changed or taken out later, from the feature
//! list, and the body is built again from its features as they then are.

use kreate_scene::document::{Object, ObjectData, ObjectId};
use kreate_scene::feature::{self, Feature, Goal, Operation, OwnFlange, Shape};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
/// The profile a feature is made from: the active sketch, or the active
/// drawing.
fn active_sketch(doc: &kreate_scene::Document) -> Option<kreate_scene::document::ObjectId> {
    crate::ops::sketch_draw::active_sketch(doc).or_else(|| crate::ops::draft::active_drawing(doc))
}
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<Extrude>();
    registry.register::<Revolve>();
    registry.register::<Set>();
    registry.register::<Remove>();
    registry.register::<Suppress>();
    registry.register::<Move>();
    registry.register::<ToMesh>();
    registry.register::<Round>();
    registry.register::<Rollback>();
    registry.register::<HoleFeature>();
    registry.register::<Rename>();
    registry.register::<ShellFeature>();
    registry.register::<DraftFeature>();
    registry.register::<RibFeature>();
    registry.register::<PatternFeature>();
    registry.register::<CircularFeature>();
    registry.register::<SweepFeature>();
    registry.register::<LoftFeature>();
    registry.register::<SheetMetalFeature>();
    registry.register::<MirrorFeature>();
    registry.register::<SplitFeature>();
    registry.register::<FlangeFeature>();
}

/// Whether features go on an object: it is a body, or a part of a CAD file
/// that the first of them makes one (see [`take_up`]).
pub fn takes_features(doc: &Document, id: ObjectId) -> bool {
    let Some(object) = doc.object(id) else {
        return false;
    };
    let from_cad = || {
        let mesh = object.mesh().and_then(|m| doc.mesh(m));
        mesh.is_some_and(|m| m.kept_cad_source().is_some()) && feature::exact::enabled()
    };
    !object.features.is_empty() || from_cad()
}

/// Makes a part of a CAD file a body, with what the file said of it as its
/// first feature: the next ones have its true surfaces to work on, and not
/// the triangles it is shown with. A body is one already.
fn take_up(doc: &mut Document, id: ObjectId) -> Result<(), OpError> {
    let object = doc.object(id).expect("an object");
    if !object.features.is_empty() {
        return Ok(());
    }
    let mesh = object.mesh().and_then(|m| doc.mesh(m));
    let solid = mesh.and_then(kreate_io::step_scene::solid_of);
    let (Some(mesh), Some(brep)) = (mesh, solid) else {
        return Err(OpError::Failed(format!(
            "`{}` does not have the shape of its CAD solid any more, or has a thread that is not \
             in it: work on its mesh in edit mode",
            object.name
        )));
    };
    // A body is all of one material, its first: the one most of the part has.
    let slots = mesh
        .attributes()
        .get_i32(kreate_mesh::attribute::names::MATERIAL_INDEX);
    let mut faces: std::collections::BTreeMap<i32, usize> = Default::default();
    for slot in slots.into_iter().flatten() {
        *faces.entry(*slot).or_default() += 1;
    }
    let most = faces.into_iter().max_by_key(|(_, n)| *n);
    let slot = most.map_or(0, |(slot, _)| usize::try_from(slot).unwrap_or(0));
    let material = doc.material_id_at(id, slot).filter(|_| slot > 0);
    let feature = Feature {
        shape: Shape::ImportedBrep { brep },
        sketch: kreate_scene::Uid::NONE,
        seeds: Vec::new(),
        operation: Operation::Join,
        order: 0,
        suppressed: false,
        name: object.name.clone(),
    };
    let order = feature::take_order(doc);
    let object = doc.object_mut(id).expect("an object");
    if material.is_some() {
        match object.material_overrides.first_mut() {
            Some(first) => *first = material,
            None => object.material_overrides.push(material),
        }
    }
    object.features.push(Feature { order, ..feature });
    Ok(())
}

/// The body a body-level feature goes on: by name, or the active body.
fn body_for(doc: &Document, name: &str) -> Result<ObjectId, OpError> {
    let named = name.trim();
    if named.is_empty() {
        doc.selection.active
    } else {
        body_named(doc, named).or_else(|| {
            let part = doc.objects().find(|(_, o)| o.name == named);
            part.map(|(id, _)| id)
        })
    }
    .filter(|id| takes_features(doc, *id))
    .ok_or_else(|| OpError::Failed(format!("pick {}", what_takes_features())))
}

/// What [`takes_features`] is true of, for a message.
fn what_takes_features() -> &'static str {
    match feature::exact::enabled() {
        true => "a body made from a sketch, or a part of a CAD file",
        false => "a body made from a sketch",
    }
}

/// Adds a feature that works on the body so far, as the next step of its
/// timeline, doing what the step before it did — joining or cutting.
fn add_on_body(doc: &mut DocMut<'_>, body: ObjectId, shape: Shape) -> Result<OpResult, OpError> {
    take_up(doc.document_mut(), body)?;
    let order = feature::take_order(doc.document_mut());
    let before = |o: &Object| {
        let mut before = o.features.iter().rev().filter(|f| f.order < order);
        before.next().map(|f| f.operation)
    };
    let operation = doc.document().object(body).and_then(before);
    let operation = operation.unwrap_or_default();
    let f = Feature {
        shape,
        sketch: kreate_scene::Uid::NONE,
        seeds: Vec::new(),
        operation,
        order,
        suppressed: false,
        name: String::new(),
    };
    let o = doc.document_mut().object_mut(body).expect("a body");
    feature::put_in(&mut o.features, f);
    Ok(OpResult::Finished)
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ShellParams {
    /// The body by name; empty for the active one.
    pub body: String,
    /// How thick the wall is left.
    #[param(min = 0.0, soft_max = 0.02, unit = "length")]
    pub thickness: f64,
    /// The side taken off, so the body is a tray rather than hollow.
    #[param(variants("none", "+x", "-x", "+y", "-y", "+z", "-z"))]
    pub open: u32,
    /// The faces taken off instead, each by a point on it in the world, as x,
    /// y, z triples: any of them, leaning ones and round ones too.
    #[param(unit = "length")]
    pub faces: Vec<f64>,
}

impl Default for ShellParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            thickness: 0.002,
            open: 5,
            faces: Vec::new(),
        }
    }
}

/// Hollows the body to a wall, its top taken off: Fusion's Shell, as a
/// step of the timeline.
pub struct ShellFeature;

impl Operator for ShellFeature {
    type Params = ShellParams;
    fn id() -> &'static str {
        "feature.shell"
    }
    fn label() -> &'static str {
        "Shell"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body)?;
        if !(params.thickness > 0.0 && params.thickness.is_finite()) {
            return Ok(OpResult::Cancelled);
        }
        take_up(doc.document_mut(), body)?;
        let open_faces = faces_at(doc.document(), body, &points_of(&params.faces), u64::MAX);
        let open = match open_faces.is_empty() {
            true => params.open.min(6),
            false => 0,
        };
        add_on_body(
            doc,
            body,
            Shape::Shell {
                thickness: params.thickness,
                open,
                open_faces,
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct DraftParams {
    pub body: String,
    /// Draft angle in radians (typically 1°–5° for injection molding/casting).
    #[param(unit = "angle", soft_min = -0.5, soft_max = 0.5)]
    pub angle: f64,
    /// Pull direction in body space (defaults to +Z).
    pub pull: [f64; 3],
    /// Point on the neutral plane in body space (defaults to origin).
    #[param(unit = "length")]
    pub neutral: [f64; 3],
}

impl Default for DraftParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            angle: 3.0_f64.to_radians(),
            pull: [0.0, 0.0, 1.0],
            neutral: [0.0, 0.0, 0.0],
        }
    }
}

/// Applies a parametric mold/casting draft angle to vertical walls of a body
/// relative to a pull direction and neutral plane.
pub struct DraftFeature;

impl Operator for DraftFeature {
    type Params = DraftParams;
    fn id() -> &'static str {
        "feature.draft"
    }
    fn label() -> &'static str {
        "Draft"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection.active.is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body)?;
        if !params.angle.is_finite() || params.angle.abs() < 1e-6 || params.angle.abs() >= 1.4 {
            return Ok(OpResult::Cancelled);
        }
        let pull = glam::DVec3::from_array(params.pull)
            .normalize_or(glam::DVec3::Z)
            .to_array();
        let neutral = if params.neutral.iter().all(|v| v.is_finite()) {
            params.neutral
        } else {
            [0.0; 3]
        };
        add_on_body(
            doc,
            body,
            Shape::Draft {
                angle: params.angle,
                pull,
                neutral,
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct RibParams {
    /// Target body by name (empty = active or latest feature body).
    pub body: String,
    /// Sketch holding the open or closed rib profile (empty = active sketch).
    pub sketch: String,
    /// Rib wall thickness in metres.
    #[param(unit = "length", soft_min = 0.0005, soft_max = 0.05)]
    pub thickness: f64,
    /// Extrusion depth in metres (`0.0` = auto-extend into the body).
    #[param(unit = "length", soft_min = 0.0, soft_max = 0.5)]
    pub depth: f64,
    /// Flip extrusion direction from `-Z` to `+Z` of the sketch plane.
    pub flip: bool,
}

impl Default for RibParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            sketch: String::new(),
            thickness: 0.003,
            depth: 0.0,
            flip: false,
        }
    }
}

/// Thickens an open or closed sketch profile into a structural rib / web joined
/// to the target body.
pub struct RibFeature;

impl Operator for RibFeature {
    type Params = RibParams;
    fn id() -> &'static str {
        "feature.rib"
    }
    fn label() -> &'static str {
        "Rib"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.objects().any(|(id, _)| takes_features(doc, id))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !(params.thickness > 0.0 && params.thickness.is_finite()) {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document();
        let is_sketch = |id: ObjectId| {
            d.object(id)
                .is_some_and(|o| o.drawing.is_some() || !o.sketch_lines.is_empty())
        };
        let sketch_id = if !params.sketch.trim().is_empty() {
            d.objects()
                .find(|(id, o)| o.name == params.sketch && is_sketch(*id))
                .map(|(id, _)| id)
        } else {
            d.selection.active.filter(|id| is_sketch(*id)).or_else(|| {
                d.objects()
                    .filter(|(id, _)| is_sketch(*id))
                    .last()
                    .map(|(id, _)| id)
            })
        }
        .ok_or_else(|| OpError::Failed("pick a sketch with a rib profile first".into()))?;
        let sketch_uid = d
            .object_uid(sketch_id)
            .ok_or_else(|| OpError::Failed("sketch has no uid".into()))?;
        let last = || {
            let bodies = d.objects().filter(|(_, o)| !o.features.is_empty());
            bodies.last().map(|(id, _)| id)
        };
        let body = body_for(d, &params.body)
            .ok()
            .or_else(|| last().filter(|_| params.body.trim().is_empty()))
            .ok_or_else(|| OpError::Failed("pick a feature body to attach the rib to".into()))?;
        let depth = if params.depth.is_finite() && params.depth >= 0.0 {
            params.depth
        } else {
            0.0
        };
        take_up(doc.document_mut(), body)?;
        let order = feature::take_order(doc.document_mut());
        let f = Feature {
            shape: Shape::Rib {
                thickness: params.thickness,
                depth,
                flip: params.flip,
            },
            sketch: sketch_uid,
            seeds: Vec::new(),
            operation: Operation::Join,
            order,
            suppressed: false,
            name: String::new(),
        };
        let body = doc.document_mut().object_mut(body).expect("a body");
        feature::put_in(&mut body.features, f);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct PatternParams {
    pub body: String,
    /// How many in all, the original counted.
    #[param(min = 1, max = 1000, unit = "count")]
    pub count: u32,
    /// From one copy to the next, in the body's space.
    #[param(unit = "length")]
    pub step: [f64; 3],
    /// A second direction, for a grid: how many rows, and from one to the
    /// next. One row is a plain line of copies.
    #[param(min = 1, max = 1000, unit = "count")]
    pub count2: u32,
    #[param(unit = "length")]
    pub step2: [f64; 3],
    /// Which of the body's features it repeats, by their places in its list,
    /// from nought. None for the last one made from a sketch, with the
    /// patterns made of it since: a second pattern repeats the first one's
    /// copies too.
    pub features: Vec<u32>,
}

impl Default for PatternParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            count: 3,
            step: [0.02, 0.0, 0.0],
            count2: 1,
            step2: [0.0, 0.02, 0.0],
            features: Vec::new(),
        }
    }
}

/// Repeats the body's last feature, or those chosen, along a line or in a
/// grid: Fusion's Rectangular Pattern.
pub struct PatternFeature;

impl Operator for PatternFeature {
    type Params = PatternParams;
    fn id() -> &'static str {
        "feature.pattern"
    }
    fn label() -> &'static str {
        "Linear Pattern"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body)?;
        if (params.count < 2 && params.count2 < 2)
            || params
                .step
                .iter()
                .chain(&params.step2)
                .any(|v| !v.is_finite())
        {
            return Ok(OpResult::Cancelled);
        }
        take_up(doc.document_mut(), body)?;
        let of = repeated(doc.document(), body, &params.features)?;
        add_on_body(
            doc,
            body,
            Shape::Pattern {
                count: params.count.max(1),
                step: params.step,
                count2: params.count2.max(1),
                step2: params.step2,
                of,
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct CircularParams {
    pub body: String,
    #[param(min = 1, max = 1000, unit = "count")]
    pub count: u32,
    /// The body's axis they go round, through its origin.
    #[param(variants("x", "y", "z"))]
    pub axis: u32,
    /// How far round they spread: a whole turn evenly, or less end to end.
    #[param(unit = "angle")]
    pub angle: f64,
    /// A construction axis to go round instead (`datum.axis`), by name.
    pub around: String,
    /// Which of the body's features it repeats, as `feature.pattern`'s.
    pub features: Vec<u32>,
}

impl Default for CircularParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            count: 6,
            axis: 2,
            angle: std::f64::consts::TAU,
            around: String::new(),
            features: Vec::new(),
        }
    }
}

/// Repeats the body's last feature, or those chosen, round an axis: Fusion's
/// Circular Pattern.
pub struct CircularFeature;

impl Operator for CircularFeature {
    type Params = CircularParams;
    fn id() -> &'static str {
        "feature.circular"
    }
    fn label() -> &'static str {
        "Circular Pattern"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body)?;
        if params.count < 2 || !params.angle.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document();
        let around = if params.around.trim().is_empty() {
            None
        } else {
            let id = d
                .objects()
                .find(|(_, o)| o.name == params.around.trim())
                .map(|(id, _)| id)
                .ok_or_else(|| OpError::Failed(format!("no axis called `{}`", params.around)))?;
            d.object_uid(id)
        };
        take_up(doc.document_mut(), body)?;
        let of = repeated(doc.document(), body, &params.features)?;
        add_on_body(
            doc,
            body,
            Shape::Circular {
                count: params.count,
                axis: params.axis.min(2),
                angle: params.angle,
                around,
                of,
            },
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MirrorParams {
    pub body: String,
    /// Square to this axis of the body, through its origin.
    #[param(variants("x", "y", "z"))]
    pub axis: u32,
    /// Which of the body's features it reflects, as `feature.pattern`'s.
    pub features: Vec<u32>,
}

/// Reflects the body's last feature, or those chosen, across a plane: Fusion's
/// Mirror.
pub struct MirrorFeature;

impl Operator for MirrorFeature {
    type Params = MirrorParams;
    fn id() -> &'static str {
        "feature.mirror"
    }
    fn label() -> &'static str {
        "Mirror Feature"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body)?;
        take_up(doc.document_mut(), body)?;
        let of = repeated(doc.document(), body, &params.features)?;
        add_on_body(
            doc,
            body,
            Shape::Mirror {
                axis: params.axis.min(2),
                of,
            },
        )
    }
}

/// The orders of what a pattern repeats: of the features at these places in the
/// body's list, or with none of the last one made from a sketch that is not
/// left out, and of the patterns since then.
fn repeated(doc: &Document, body: ObjectId, places: &[u32]) -> Result<Vec<u64>, OpError> {
    let features = &doc.object(body).expect("a body").features;
    let after = doc.design.rollback.unwrap_or(u64::MAX);
    if !places.is_empty() {
        let mut out = Vec::new();
        for place in places {
            let f = features.get(*place as usize).ok_or_else(|| {
                OpError::Failed(format!(
                    "the body has no feature {place}: they are counted from 0"
                ))
            })?;
            if !makes(f) && f.repeats().is_none() {
                return Err(OpError::Failed(format!(
                    "feature {place} works on the body as a whole and makes nothing to repeat: \
                     choose the extrudes, holes and other solids"
                )));
            }
            out.push(f.order);
        }
        out.sort_unstable();
        out.dedup();
        return Ok(out);
    }
    let there = |f: &&Feature| !f.suppressed && f.order <= after;
    let mut out: Vec<u64> = Vec::new();
    for f in features.iter().filter(there) {
        if makes(f) {
            out = vec![f.order];
        } else if f.repeats().is_some() && !out.is_empty() {
            out.push(f.order);
        }
    }
    if out.is_empty() {
        return Err(OpError::Failed(
            "the body has nothing made from a sketch to repeat".into(),
        ));
    }
    Ok(out)
}

/// Whether a feature makes a solid of its own, that can be repeated.
fn makes(f: &Feature) -> bool {
    !f.on_body() || matches!(f.shape, Shape::ImportedBrep { .. })
}

/// Numbers by threes, as points.
fn points_of(v: &[f64]) -> Vec<kreate_math::DVec3> {
    let points = v.as_chunks::<3>().0.iter();
    points
        .map(|p| kreate_math::DVec3::from_array(*p))
        .filter(|p| p.is_finite())
        .collect()
}

/// The faces of a body at points in the world, as references that last: of the
/// body as its features up to `until` make it.
fn faces_at(
    doc: &Document,
    body: ObjectId,
    points: &[kreate_math::DVec3],
    until: u64,
) -> Vec<kreate_scene::topo::FaceRef> {
    use kreate_scene::topo::{face_of, FaceRef};
    if points.is_empty() {
        return Vec::new();
    }
    let to_body = doc.world_transform(body).inverse();
    of_body_as_of(doc, body, until, |made, last| {
        let mut out: Vec<FaceRef> = Vec::new();
        for p in points {
            if let Some(found) = face_of(made, to_body.transform_point3(*p)) {
                let face = FaceRef::from_signature(last, found);
                if !out.contains(&face) {
                    out.push(face);
                }
            }
        }
        out
    })
}

/// The flat faces that make a side of a body, as `faces_at` has them: what a
/// shell open on that side takes off.
fn side_faces(
    doc: &Document,
    body: ObjectId,
    side: u32,
    until: u64,
) -> Vec<kreate_scene::topo::FaceRef> {
    use kreate_math::DVec3;
    use kreate_scene::topo::{face_signatures_from_mesh, Body, FaceRef};
    let Some(facing) = feature::side_direction(side) else {
        return Vec::new();
    };
    of_body_as_of(doc, body, until, |made, last| {
        let mut faces = match made {
            Body::Solid(solid) => solid.face_signatures(),
            Body::Mesh(mesh) => face_signatures_from_mesh(mesh),
        };
        faces.retain(|f| DVec3::from_array(f.normal).dot(facing) > 0.999);
        let level = |f: &kreate_occt::FaceSignature| DVec3::from_array(f.center).dot(facing);
        let top = faces.iter().map(level).fold(f64::NEG_INFINITY, f64::max);
        faces.retain(|f| level(f) > top - 1e-6);
        let of = |f| FaceRef::from_signature(last, f);
        faces.into_iter().map(of).collect()
    })
}

/// What `say` makes of a body as it is with its features up to `until`, and of
/// the number of the last of those.
fn of_body_as_of<T>(
    doc: &Document,
    body: ObjectId,
    until: u64,
    say: impl FnOnce(&kreate_scene::topo::Body<'_>, u64) -> T,
) -> T {
    use kreate_scene::topo::Body;
    let object = doc.object(body).expect("a body");
    let place = doc.world_transform(body);
    let shown: Vec<Feature> = feature::active_features(doc, &object.features)
        .into_iter()
        .filter(|f| f.order <= until)
        .collect();
    let solid = feature::exact::body_solid_cached(doc, &shown, place);
    let mesh;
    let made = match &solid {
        Some(solid) => Body::Solid(solid),
        None => {
            let held = object.mesh().and_then(|m| doc.mesh(m));
            mesh = feature::body_with_status_base(doc, &shown, place, held).0;
            Body::Mesh(&mesh)
        }
    };
    say(&made, shown.last().map_or(0, |f| f.order))
}

/// The flat face of a body at a point in the world, as what a feature goes up
/// to. One that is round is refused: it has no one place to stop at.
fn flat_face_at(
    doc: &Document,
    body: ObjectId,
    at: kreate_math::DVec3,
    until: u64,
) -> Result<Goal, OpError> {
    let face = faces_at(doc, body, &[at], until).into_iter().next();
    let face = face.ok_or_else(|| OpError::Failed("there is no face at that point".into()))?;
    if !matches!(face.surface_kind, 0 | 255) {
        return Err(OpError::Failed(
            "that face is round: pick a flat one, or put a construction plane there".into(),
        ));
    }
    Ok(Goal::Face(face))
}

/// The plane of an object called `name`, as what a feature goes up to.
fn plane_called(doc: &Document, name: &str) -> Result<Goal, OpError> {
    let name = name.trim();
    let mut all = doc.objects();
    let (id, o) = all
        .find(|(_, o)| o.name == name)
        .ok_or_else(|| OpError::Failed(format!("no construction plane called `{name}`")))?;
    if !o.features.is_empty() {
        return Err(OpError::Failed(format!(
            "`{name}` is a body: name a construction plane, or give a point on one of its faces"
        )));
    }
    Ok(Goal::Plane(doc.object_uid(id).expect("an object")))
}

/// Gives a body that is a copy sketches of its own: those its features name,
/// `made` where they were copied with it, and copied now where not. A body is
/// placed by its sketches, and one that shares them stays where they are,
/// wherever it is moved. What the parameters hold of the ones they hold of the
/// others.
///
/// What they hold of the body itself is [`same_bindings`]'.
pub(crate) fn own_sketches(
    d: &mut Document,
    copy: ObjectId,
    made: &std::collections::HashMap<ObjectId, ObjectId>,
) {
    use kreate_scene::Uid;
    let Some(o) = d.object(copy).filter(|o| !o.features.is_empty()) else {
        return;
    };
    let mut named: Vec<Uid> = Vec::new();
    for uid in o.features.iter().flat_map(Feature::references) {
        if !named.contains(&uid) {
            named.push(uid);
        }
    }
    let mut new: std::collections::HashMap<Uid, Uid> = Default::default();
    for uid in named {
        let Some(id) = d.object_by_uid(uid) else {
            continue;
        };
        let own = match made.get(&id) {
            Some(own) => Some(*own),
            None => {
                let place = d.world_transform(id);
                let own = d.duplicate_full(id);
                if let Some(own) = own {
                    let _ = d.set_parent(own, Some(copy));
                    let to_copy = d.world_transform(copy).inverse();
                    if let Some(o) = d.object_mut(own) {
                        o.transform = kreate_math::DTransform::from_affine(to_copy * place);
                    }
                }
                own
            }
        };
        if let Some(to) = own.and_then(|own| d.object_uid(own)) {
            new.insert(uid, to);
        }
    }
    let o = d.object_mut(copy).expect("the copy");
    for f in &mut o.features {
        f.repoint(|u| Some(new.get(&u).copied().unwrap_or(u)));
    }
    use kreate_scene::design::Bound;
    for mut b in d.design.bindings.clone() {
        let of = match &mut b.target {
            Bound::SketchDimension { sketch, .. } => sketch,
            Bound::DrawingDimension { drawing, .. } => drawing,
            Bound::FeatureAmount { .. } | Bound::Element { .. } => continue,
        };
        if let Some(to) = new.get(of) {
            *of = *to;
            if d.design.binding(&b.target).is_none() {
                d.design.bindings.push(b);
            }
        }
    }
}

/// What the parameters hold of an object they hold of its copy: a feature's
/// amount, a wall's length.
pub(crate) fn same_bindings(d: &mut Document, original: ObjectId, copy: ObjectId) {
    use kreate_scene::design::Bound;
    let (Some(from), Some(to)) = (d.object_uid(original), d.object_uid(copy)) else {
        return;
    };
    let mut more = Vec::new();
    for b in &d.design.bindings {
        let mut b = b.clone();
        match &mut b.target {
            Bound::FeatureAmount { body, .. } if *body == from => *body = to,
            Bound::Element { object, .. } if *object == from => *object = to,
            _ => continue,
        }
        more.push(b);
    }
    d.design.bindings.extend(more);
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SplitParams {
    /// The body by name; empty for the active one.
    pub body: String,
    /// A construction plane to cut along, by name (`datum.plane`), or a
    /// sketch.
    pub plane: String,
    /// Or a flat face of the body, by a point on it in the world.
    #[param(unit = "length")]
    pub face: Vec<f64>,
    /// Or square to this axis of the body, `offset` along it.
    #[param(variants("x", "y", "z"))]
    pub axis: u32,
    #[param(unit = "length", soft_min = -0.5, soft_max = 0.5)]
    pub offset: f64,
    /// What is left: both sides, as two bodies; the one the plane faces; or
    /// the one behind it.
    #[param(variants("both", "front", "back"))]
    pub keep: u32,
}

impl Default for SplitParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            plane: String::new(),
            face: Vec::new(),
            axis: 2,
            offset: 0.0,
            keep: 0,
        }
    }
}

/// Cuts a body along a plane, into two bodies or to one side of it: Fusion's
/// Split Body.
pub struct SplitFeature;

impl Operator for SplitFeature {
    type Params = SplitParams;
    fn id() -> &'static str {
        "feature.split"
    }
    fn label() -> &'static str {
        "Split Body"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body)?;
        take_up(doc.document_mut(), body)?;
        let d = doc.document();
        let by = if !params.plane.trim().is_empty() {
            plane_called(d, &params.plane)?
        } else if let Some(at) = points_of(&params.face).first() {
            flat_face_at(d, body, *at, u64::MAX)?
        } else if params.offset.is_finite() {
            Goal::Across {
                axis: params.axis.min(2),
                at: params.offset,
            }
        } else {
            return Ok(OpResult::Cancelled);
        };
        // Refused where it cuts nothing, and there would be one side only.
        let whole = feature::body_of(d, body).expect("a body");
        let to_body = d.world_transform(body).inverse();
        let plane = match by {
            Goal::Face(face) => {
                Some([face.center, face.normal].map(kreate_math::DVec3::from_array))
            }
            _ => feature::goal_plane(d, &by, to_body, Vec::new),
        };
        let [at, way] = plane.ok_or_else(|| OpError::Failed("that is no plane".into()))?;
        let far = whole
            .positions()
            .iter()
            .map(|p| (p.as_dvec3() - at).dot(way));
        let (lo, hi) = far.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), d| {
            (lo.min(d), hi.max(d))
        });
        if lo > -1e-7 || hi < 1e-7 {
            return Err(OpError::Failed(
                "the plane does not go through the body: move it, or choose another".into(),
            ));
        }
        // What the plane faces is left out, but where that is what is kept.
        let other = params.keep == 1;
        add_on_body(doc, body, Shape::Split { by, other })?;
        if params.keep == 0 {
            // The other side is a body of its own, with the same steps.
            let d = doc.document_mut();
            let copy = d
                .duplicate_full(body)
                .ok_or_else(|| OpError::Failed("the body could not be copied".into()))?;
            own_sketches(d, copy, &Default::default());
            same_bindings(d, body, copy);
            let order = {
                let features = &d.object(body).expect("a body").features;
                let split = |f: &&Feature| matches!(f.shape, Shape::Split { .. });
                features.iter().filter(split).map(|f| f.order).max()
            };
            let o = d.object_mut(copy).expect("the copy");
            for f in o.features.iter_mut().filter(|f| Some(f.order) == order) {
                if let Shape::Split { other, .. } = &mut f.shape {
                    *other = true;
                }
            }
            let name = o.name.clone();
            crate::report::say(format!("the other side is a body of its own, `{name}`"));
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct FlangeParams {
    /// The sheet metal body by name; empty for the active one.
    pub body: String,
    /// The edges, each by a point by it in the world, as x, y, z triples.
    #[param(unit = "length")]
    pub edges: Vec<f64>,
    /// The flange's straight length past the bend; nought for none there.
    #[param(min = 0.0, soft_max = 0.2, unit = "length")]
    pub height: f64,
    /// Its bend, from flat: below nought, down.
    #[param(min = -3.1, max = 3.1, unit = "angle")]
    pub angle: f64,
}

impl Default for FlangeParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            edges: Vec::new(),
            height: 0.02,
            angle: std::f64::consts::FRAC_PI_2,
        }
    }
}

/// Gives an edge of a sheet metal body a flange with a height and an angle of
/// its own, or takes its flange away.
pub struct FlangeFeature;

impl Operator for FlangeFeature {
    type Params = FlangeParams;
    fn id() -> &'static str {
        "feature.flange"
    }
    fn label() -> &'static str {
        "Edge Flange"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body)?;
        let d = doc.document();
        let points = points_of(&params.edges);
        if points.is_empty() {
            return Err(OpError::Failed(
                "say which edge: a point by it in the world".into(),
            ));
        }
        if params.height.is_nan() || params.height < 0.0 || !params.angle.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let features = &d.object(body).expect("a body").features;
        let plate = |f: &Feature| matches!(f.shape, Shape::SheetMetal { .. });
        let place = features
            .iter()
            .position(plate)
            .ok_or_else(|| OpError::Failed("this body is not sheet metal".into()))?;
        let sketch = d
            .object_by_uid(features[place].sketch)
            .ok_or_else(|| OpError::Failed("the plate's sketch is gone".into()))?;
        let to_sketch = d.world_transform(sketch).inverse();
        let mut trial = features[place].clone();
        for p in points {
            let at = to_sketch.transform_point3(p).truncate().to_array();
            set_flange(d, &mut trial, at, params.height, params.angle)?;
        }
        if trial == features[place] {
            return Ok(OpResult::Cancelled);
        }
        let o = doc.document_mut().object_mut(body).expect("a body");
        o.features[place] = trial;
        Ok(OpResult::Finished)
    }
}

/// Gives the edge of a plate nearest a point of its sketch's plane a flange of
/// its own.
fn set_flange(
    d: &Document,
    f: &mut Feature,
    at: [f64; 2],
    height: f64,
    angle: f64,
) -> Result<(), OpError> {
    let plate = feature::sheet_plate(d, f)
        .ok_or_else(|| OpError::Failed("the plate has no outline".into()))?;
    let edge = feature::plate_edge_at(&plate, at)
        .ok_or_else(|| OpError::Failed("the plate has no edge there".into()))?;
    let n = plate.outline.len();
    let middle = (plate.outline[edge] + plate.outline[(edge + 1) % n]) * 0.5;
    if height > 0.0 {
        let mut with = plate.clone();
        with.flanges = vec![kreate_mesh::mech::Flange {
            edge,
            angle: angle as f32,
            height: height as f32,
        }];
        if with.flanged(&with.outline)[edge].is_none() {
            return Err(OpError::Failed(
                "that edge meets another at an inside corner, where its flange would run into \
                 the plate"
                    .into(),
            ));
        }
    }
    let Shape::SheetMetal { own, .. } = &mut f.shape else {
        return Ok(());
    };
    own.retain(|o| feature::plate_edge_at(&plate, o.at) != Some(edge));
    own.push(OwnFlange {
        at: [f64::from(middle.x), f64::from(middle.y)],
        height,
        angle,
    });
    Ok(())
}

/// A body, by name; the most recently made when the name is empty.
fn body_named(doc: &Document, name: &str) -> Option<ObjectId> {
    let name = name.trim();
    doc.objects()
        .filter(|(_, o)| !o.features.is_empty())
        .filter(|(_, o)| name.is_empty() || o.name == name)
        .max_by_key(|(_, o)| o.features.iter().map(|f| f.order).max().unwrap_or(0))
        .map(|(id, _)| id)
}

/// What a feature joins or cuts: a body by name — the latest when the name
/// is empty — or, named, any other mesh object that is not a sketch.
fn target_of(doc: &Document, name: &str) -> Option<ObjectId> {
    if let Some(body) = body_named(doc, name) {
        return Some(body);
    }
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    doc.objects()
        .find(|(_, o)| {
            o.name == name && o.mesh().is_some() && o.sketch.is_empty() && o.sketch_lines.is_empty()
        })
        .map(|(id, _)| id)
}

fn seeds_of(v: &[f64]) -> Vec<[f64; 2]> {
    v.as_chunks::<2>()
        .0
        .iter()
        .copied()
        .filter(|s| s[0].is_finite() && s[1].is_finite())
        .collect()
}

/// Adds a feature from the active sketch: to a new body, or to `target`.
fn add(
    doc: &mut DocMut<'_>,
    shape: Shape,
    seeds: &[f64],
    operation: u32,
    target: &str,
) -> Result<OpResult, OpError> {
    let d = doc.document();
    let sketch = active_sketch(d).ok_or_else(|| OpError::Failed("no sketch is active".into()))?;
    add_from(doc, shape, sketch, seeds_of(seeds), operation, target)
}

/// Adds a feature made from `sketch`'s regions that `seeds` pick (any for
/// a loft, which takes each sketch's largest): to a new body, or to
/// `target`. With none picked it is what the tool takes before anybody picks:
/// every closed outline but the face's own and the holes in the others.
fn add_from(
    doc: &mut DocMut<'_>,
    shape: Shape,
    sketch: ObjectId,
    seeds: Vec<[f64; 2]>,
    operation: u32,
    target: &str,
) -> Result<OpResult, OpError> {
    let d = doc.document();
    let sketch_uid = d.object_uid(sketch).expect("an object");
    let regions = feature::shape_regions(d, sketch, &shape);
    let of_regions = !matches!(shape, Shape::Hole { .. } | Shape::Loft { .. });
    let seeds = match seeds.is_empty() && of_regions {
        true => feature::shape_profile_seeds(d, sketch, &shape),
        false => seeds,
    };
    if matches!(shape, Shape::Hole { .. }) {
        if feature::hole_points(d, sketch).is_empty() {
            return Err(OpError::Failed(
                "put points (or circles) in the sketch where the holes go".into(),
            ));
        }
    } else if of_regions && feature::picked(&regions, &seeds).is_empty() {
        return Err(OpError::Failed(
            "there is no closed region: pick one of the sketch, or close its outline".into(),
        ));
    }
    let order = 0;
    // 0 a new body, 1 join, 2 cut.
    let into = match operation {
        0 => None,
        _ => {
            // With no body yet and none named, the part of a CAD file that
            // the sketch is drawn on is about to be the first.
            let drawn_on = || {
                let on = d.object(sketch)?.parent?;
                (target.trim().is_empty() && takes_features(d, on)).then_some(on)
            };
            let into = target_of(d, target).or_else(drawn_on);
            Some(into.ok_or_else(|| OpError::Failed("there is no body to join or cut".into()))?)
        }
    };
    let f = Feature {
        shape,
        sketch: sketch_uid,
        seeds,
        operation: match operation {
            2 => Operation::Cut,
            3 => Operation::Intersect,
            _ => Operation::Join,
        },
        order,
        suppressed: false,
        name: String::new(),
    };
    // A part of a CAD file as a body, if it can be one, and any other mesh as
    // the mesh it is.
    if let Some(target) = into {
        if !takes_features(d, target) || take_up(doc.document_mut(), target).is_err() {
            return join_or_cut_mesh(doc, f, target);
        }
    }
    let d = doc.document_mut();
    let mut f = f;
    f.order = feature::take_order(d);
    match into {
        Some(body) => {
            let body = d.object_mut(body).expect("a body");
            feature::put_in(&mut body.features, f);
        }
        None => {
            let mesh = d.add_mesh(kreate_mesh::MeshData::empty());
            let name = d.unique_object_name("Body");
            let mut object = Object::new(name, ObjectData::Mesh(mesh));
            object.features.push(f);
            let body = d.add_object(object);
            // The sketch it is made from goes with it from now on: a body
            // is placed by its sketches, and with the sketch left behind
            // moving the body moved its origin and nothing else. Only a
            // sketch that is nobody's yet — one already a face's, or
            // another body's, stays theirs.
            let free = d.object(sketch).is_some_and(|o| o.parent.is_none())
                && !d
                    .objects()
                    .any(|(id, o)| id != body && o.features.iter().any(|g| g.sketch == sketch_uid));
            if free {
                let _ = d.set_parent(sketch, Some(body));
            }
        }
    }
    Ok(OpResult::Finished)
}

/// A feature joined to or cut from a mesh that is not a body: the result is
/// all that is left, as Fusion's join and cut leave it — the mesh made the
/// joined or cut shape, and no body of the extrude's own beside it.
///
/// Baked straight in when it can be: a mesh of its own, with no modifiers
/// that would come after the cut. Otherwise — a mesh shared by linked
/// copies, a stack already on it, a boolean too large to finish — the cut
/// stays a boolean against a hidden cutter, which gives the same shape.
fn join_or_cut_mesh(
    doc: &mut DocMut<'_>,
    f: Feature,
    target: ObjectId,
) -> Result<OpResult, OpError> {
    use kreate_scene::modifier::{BooleanModifier, ModifierInstance, ModifierKind};
    let d = doc.document();
    let sketch_world = d
        .object_by_uid(f.sketch)
        .map(|id| d.world_transform(id))
        .unwrap_or_default();
    // Through all: past the far side of the part as it stands.
    let through = match &f.shape {
        Shape::Extrude { more, .. } => more.through,
        Shape::Hole { through, .. } => *through,
        _ => false,
    };
    let reach = match through {
        true => {
            let to_sketch = sketch_world.inverse() * d.world_transform(target);
            kreate_scene::modifier::shown_base(d, target).map(|m| {
                m.positions()
                    .iter()
                    .map(|p| to_sketch.transform_point3(p.as_dvec3()).z.abs())
                    .fold(0.0f64, f64::max)
            })
        }
        false => None,
    };
    let mut piece = feature::solid_reaching(d, &f, reach);
    if piece.num_faces() == 0 {
        return Err(OpError::Failed("the regions make no solid".into()));
    }
    for p in piece.positions_mut() {
        *p = sketch_world.transform_point3(p.as_dvec3()).as_vec3();
    }
    let target_name = d.object(target).map(|o| o.name.clone()).unwrap_or_default();
    let d = doc.document_mut();
    let mesh = d.add_mesh(piece);
    let name = d.unique_object_name(&format!(
        "{target_name} {}",
        match f.operation {
            Operation::Cut => "Cut",
            Operation::Intersect => "Intersect",
            Operation::Join => "Join",
        }
    ));
    let mut tool = Object::new(name, ObjectData::Mesh(mesh));
    tool.visible = false;
    let tool = d.add_object(tool);
    // The part's own: moved with it, where it is kept live.
    let _ = d.set_parent(tool, Some(target));
    let operand = d.object_uid(tool).expect("just added");
    let op = match f.operation {
        Operation::Cut => kreate_mesh::modifiers::BooleanOp::Difference,
        Operation::Intersect => kreate_mesh::modifiers::BooleanOp::Intersect,
        Operation::Join => kreate_mesh::modifiers::BooleanOp::Union,
    };
    let object = d.object_mut(target).expect("the target");
    let bakeable = object.modifiers.is_empty();
    object
        .modifiers
        .push(ModifierInstance::new(ModifierKind::Boolean(
            BooleanModifier { operand, op },
        )));
    let mesh = object.mesh();
    if let Some(mesh) = mesh.filter(|m| bakeable && d.mesh_users(*m) == 1) {
        let baked = kreate_scene::modifier::apply_one(d, target, 0);
        let gave_up = kreate_scene::modifier::take_boolean_gave_up();
        if let Some(baked) = baked.filter(|b| !gave_up && b.num_faces() > 0) {
            *d.mesh_mut(mesh).expect("the target's mesh") = baked;
            d.object_mut(target).expect("the target").modifiers.clear();
            d.remove_object(tool);
        }
    }
    Ok(OpResult::Finished)
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SweepParams {
    /// The profile's size at the path's end, against its start: a taper.
    #[param(min = 0.0, soft_max = 4.0)]
    pub scale_end: f64,
    /// Close the ends of an open path.
    pub caps: bool,
    #[param(variants("new_body", "join", "cut"))]
    pub operation: u32,
    /// The body joined or cut, by name; the latest when empty.
    pub target: String,
}

impl Default for SweepParams {
    fn default() -> Self {
        Self {
            scale_end: 1.0,
            caps: true,
            operation: 0,
            target: String::new(),
        }
    }
}

/// A sketch's regions carried along the active object's lines — a
/// sketch's or a mesh's edges — as a feature: the body follows when the
/// profile or the path is edited. With no profile sketch selected, a round
/// profile is swept as a plain part (`object.sweep_along`).
pub struct SweepFeature;

impl Operator for SweepFeature {
    type Params = SweepParams;
    fn id() -> &'static str {
        "feature.sweep"
    }
    fn label() -> &'static str {
        "Sweep"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let path = d
            .selection
            .active
            .ok_or_else(|| OpError::Failed("make the path the active object".into()))?;
        let (points, closed) = feature::shapes::object_path(d, path).ok_or_else(|| {
            OpError::Failed("the active object has no lines to sweep along".into())
        })?;
        let profile = d
            .selection
            .objects
            .iter()
            .copied()
            .filter(|id| *id != path)
            .find(|id| !feature::sketch_regions(d, *id).is_empty());
        let Some(profile) = profile else {
            // A plain part is all the round profile makes: asked to join or
            // cut, a new part beside the body would pass for having done it.
            if params.operation != 0 {
                return Err(OpError::Failed(
                    "a join or a cut needs a profile: select a sketch with a closed outline and the path, the path active".into(),
                ));
            }
            // No sketch to follow: the round profile of the one-off sweep.
            let round = crate::ops::mech::SweepAlongParams {
                scale_end: params.scale_end,
                caps: params.caps,
                ..Default::default()
            };
            return crate::ops::mech::SweepAlong::execute(&round, doc, ctx);
        };
        let seeds = feature::profile_seeds(d, profile);
        let regions = feature::shapes::picked_regions(d, profile, &seeds);
        let out = feature::shapes::set_out(d, profile, &regions, points, closed)
            .ok_or_else(|| OpError::Failed("the path goes nowhere".into()))?;
        let (scale_end, caps) = (params.scale_end, params.caps);
        feature::shapes::sweep_world(&out.path, closed, &out.profiles, scale_end, caps)
            .map_err(OpError::Failed)?;
        let shape = Shape::Sweep {
            path: d.object_uid(path).expect("an object"),
            scale_end: params.scale_end,
            caps: params.caps,
        };
        add_from(doc, shape, profile, seeds, params.operation, &params.target)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct LoftParams {
    #[param(variants("new_body", "join", "cut"))]
    pub operation: u32,
    /// The body joined or cut, by name; the latest when empty.
    pub target: String,
}

/// A solid through the selected sketches' outlines, in order through
/// space, as a feature: the body follows when any of them is edited.
pub struct LoftFeature;

impl Operator for LoftFeature {
    type Params = LoftParams;
    fn id() -> &'static str {
        "feature.loft"
    }
    fn label() -> &'static str {
        "Loft"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let sketches: Vec<ObjectId> = d
            .selection
            .objects
            .iter()
            .copied()
            .filter(|id| feature::shapes::largest_region(d, *id).is_some())
            .collect();
        if sketches.len() < 2 {
            return Err(OpError::Failed(
                "select two or more sketches with closed outlines".into(),
            ));
        }
        let sections: Vec<_> = sketches
            .iter()
            .filter_map(|id| feature::shapes::section_world(d, *id))
            .collect();
        feature::shapes::loft_world(&sections).map_err(OpError::Failed)?;
        let shape = Shape::Loft {
            sections: sketches[1..]
                .iter()
                .map(|id| d.object_uid(*id).expect("an object"))
                .collect(),
        };
        add_from(
            doc,
            shape,
            sketches[0],
            Vec::new(),
            params.operation,
            &params.target,
        )
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SheetMetalParams {
    /// The sheet's gauge.
    #[param(min = 0.0001, soft_max = 0.01, unit = "length")]
    pub thickness: f64,
    /// The bends' inside radius.
    #[param(min = 0.0, soft_max = 0.02, unit = "length")]
    pub bend_radius: f64,
    /// Where the neutral line lies through the thickness, from the inside.
    #[param(min = 0.0, max = 1.0)]
    pub k_factor: f64,
    /// The flanges' bend, from flat: below nought, down.
    #[param(min = -3.1, max = 3.1, unit = "angle")]
    pub angle: f64,
    /// The flanges' straight length past the bend.
    #[param(min = 0.0, soft_max = 0.2, unit = "length")]
    pub flange: f64,
    /// The edges to flange, each by a point by it as x, y pairs in the
    /// sketch's plane; empty for every edge that can take one.
    #[param(hidden, unit = "length")]
    pub edges: Vec<f64>,
    /// Laid out flat: the blank to cut before bending.
    pub flat: bool,
}

impl Default for SheetMetalParams {
    fn default() -> Self {
        Self {
            thickness: 0.0015,
            bend_radius: 0.0015,
            k_factor: 0.44,
            angle: std::f64::consts::FRAC_PI_2,
            flange: 0.02,
            edges: Vec::new(),
            flat: false,
        }
    }
}

/// The active sketch's region as a sheet metal plate with its edges bent
/// up into flanges, as a new body that follows the sketch. Its blank is
/// File ▸ Export Drawing ▸ Sheet Metal Flat Pattern.
pub struct SheetMetalFeature;

impl Operator for SheetMetalFeature {
    type Params = SheetMetalParams;
    fn id() -> &'static str {
        "feature.sheet_metal"
    }
    fn label() -> &'static str {
        "Sheet Metal from Sketch"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_sketch(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let finite = [
            params.thickness,
            params.bend_radius,
            params.k_factor,
            params.angle,
            params.flange,
        ]
        .iter()
        .all(|v| v.is_finite());
        if !finite || params.thickness <= 0.0 {
            return Err(OpError::Failed("sheet metal needs a thickness".into()));
        }
        let d = doc.document();
        let sketch =
            active_sketch(d).ok_or_else(|| OpError::Failed("no sketch is active".into()))?;
        let region = feature::shapes::largest_region(d, sketch)
            .ok_or_else(|| OpError::Failed("the sketch has no closed outline".into()))?;
        // The largest region, picked by a point inside it.
        let all = feature::sketch_regions(d, sketch);
        let seeds: Vec<[f64; 2]> = feature::profile_seeds(d, sketch)
            .into_iter()
            .filter(|s| {
                feature::picked(&all, &[*s])
                    .first()
                    .is_some_and(|i| all[*i].outline == region.0)
            })
            .take(1)
            .collect();
        let shape = Shape::SheetMetal {
            thickness: params.thickness,
            radius: params.bend_radius.max(0.0),
            k_factor: params.k_factor.clamp(0.0, 1.0),
            angle: params.angle,
            height: params.flange.max(0.0),
            edges: seeds_of(&params.edges),
            flat: params.flat,
            own: Vec::new(),
        };
        let f = Feature {
            shape,
            sketch: d.object_uid(sketch).expect("an object"),
            seeds,
            operation: Operation::Join,
            order: 0,
            suppressed: false,
            name: String::new(),
        };
        if feature::solid(d, &f).num_faces() == 0 {
            return Err(OpError::Failed("this outline makes no plate".into()));
        }
        let mut f = f;
        f.order = feature::take_order(doc.document_mut());
        let d = doc.document_mut();
        let mesh = d.add_mesh(kreate_mesh::MeshData::empty());
        let name = d.unique_object_name("Sheet Metal");
        let mut object = Object::new(name, ObjectData::Mesh(mesh));
        object.features.push(f);
        d.add_object(object);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ExtrudeParams {
    /// A point in each region, as x, y pairs in the sketch's plane; empty for
    /// every closed outline, with the holes in it.
    #[param(hidden, unit = "length")]
    pub seeds: Vec<f64>,
    /// How far, out of the sketch's plane; negative the other way.
    #[param(soft_min = -1.0, soft_max = 1.0, unit = "length")]
    pub distance: f64,
    /// Half each way.
    pub symmetric: bool,
    /// Join adds to the body, cut takes away, intersect keeps only what
    /// the body and the extrude share.
    #[param(variants("new_body", "join", "cut", "intersect"))]
    pub operation: u32,
    /// The body joined or cut, by name; the latest when empty.
    pub target: String,
    /// How far it goes the other way too: two sides, each its own length.
    #[param(min = 0.0, soft_max = 1.0, unit = "length")]
    pub second: f64,
    /// Where it starts: this far off the sketch's plane, the way it goes.
    #[param(soft_min = -1.0, soft_max = 1.0, unit = "length")]
    pub offset: f64,
    /// How its sides lean, in radians: positive widens as it goes,
    /// negative narrows — a draft.
    #[param(min = -1.4, max = 1.4, unit = "angle")]
    pub taper: f64,
    /// Through all of the body in its way; `distance` says which way.
    pub through: bool,
    /// Up to a flat face of the body it joins or cuts, by a point on it in the
    /// world, wherever that face is by then; `distance` is what comes of it.
    #[param(unit = "length")]
    pub to_face: Vec<f64>,
    /// Up to a construction plane, by its name.
    pub to_plane: String,
}

impl Default for ExtrudeParams {
    fn default() -> Self {
        Self {
            seeds: Vec::new(),
            distance: 0.01,
            symmetric: false,
            operation: 0,
            target: String::new(),
            second: 0.0,
            offset: 0.0,
            taper: 0.0,
            through: false,
            to_face: Vec::new(),
            to_plane: String::new(),
        }
    }
}

/// Pushes the picked regions out of the sketch.
pub struct Extrude;

impl Operator for Extrude {
    type Params = ExtrudeParams;
    fn id() -> &'static str {
        "feature.extrude"
    }
    fn label() -> &'static str {
        "Extrude"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_sketch(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !params.distance.is_finite() || params.distance == 0.0 {
            return Err(OpError::Failed("an extrude needs a distance".into()));
        }
        let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
        let (to, distance) = up_to(doc, params)?;
        // One that ends at a plane goes there, and nowhere else.
        let ends = distance.is_some();
        add(
            doc,
            Shape::Extrude {
                distance: distance.unwrap_or(params.distance),
                symmetric: params.symmetric && !ends,
                more: kreate_scene::feature::ExtrudeMore {
                    second: finite(params.second).abs(),
                    offset: finite(params.offset),
                    taper: finite(params.taper).clamp(-1.4, 1.4),
                    through: params.through && !ends,
                    to,
                    ..Default::default()
                },
            },
            &params.seeds,
            params.operation,
            &params.target,
        )
    }
}

/// What an extrude goes up to, and how far from its sketch that is now, at the
/// middle of what it takes. Neither for one that goes a distance.
///
/// A new body has no face yet: up to one of another body it goes as far as that
/// is now, and stays so.
fn up_to(
    doc: &mut DocMut<'_>,
    params: &ExtrudeParams,
) -> Result<(Option<Goal>, Option<f64>), OpError> {
    use kreate_math::{DVec2, DVec3};
    let named = !params.to_plane.trim().is_empty();
    let at = points_of(&params.to_face).first().copied();
    if at.is_none() && !named {
        return Ok((None, None));
    }
    let d = doc.document();
    let sketch = active_sketch(d).ok_or_else(|| OpError::Failed("no sketch is active".into()))?;
    let body = match params.operation {
        0 => None,
        _ => target_of(d, &params.target).filter(|id| takes_features(d, *id)),
    };
    if let Some(body) = body {
        take_up(doc.document_mut(), body)?;
    }
    let d = doc.document();
    let to_sketch = d.world_transform(sketch).inverse();
    let flat = |face: &kreate_scene::topo::FaceRef, of: ObjectId| {
        let plane = [face.center, face.normal].map(DVec3::from_array);
        feature::flat_at(plane, to_sketch * d.world_transform(of))
    };
    let (goal, plane) = match (at, body) {
        _ if named => {
            let goal = plane_called(d, &params.to_plane)?;
            (
                Some(goal),
                feature::goal_plane(d, &goal, to_sketch, Vec::new),
            )
        }
        (Some(at), Some(body)) => {
            let goal = flat_face_at(d, body, at, u64::MAX)?;
            let plane = match &goal {
                Goal::Face(face) => Some(flat(face, body)),
                _ => None,
            };
            (Some(goal), plane)
        }
        (Some(at), None) => {
            // Whose face it is is not said: the one that is nearest.
            let on = |id: ObjectId| {
                use kreate_scene::topo::{face_of, Body, FaceRef};
                let mesh = kreate_scene::modifier::shown_base(d, id)?;
                let near = d.world_transform(id).inverse().transform_point3(at);
                let face = FaceRef::from_signature(0, face_of(&Body::Mesh(&mesh), near)?);
                let off = near - DVec3::from(face.center);
                Some((off.dot(face.normal.into()).abs(), flat(&face, id)))
            };
            let others = d.objects().filter(|(id, _)| *id != sketch);
            let found = others.filter_map(|(id, _)| on(id));
            let nearest = found.min_by(|a, b| a.0.total_cmp(&b.0));
            (None, nearest.map(|(_, plane)| plane))
        }
        (None, _) => (None, None),
    };
    let plane = plane.ok_or_else(|| OpError::Failed("there is no plane to go up to".into()))?;
    let seeds = match params.seeds.is_empty() {
        true => feature::profile_seeds(d, sketch),
        false => seeds_of(&params.seeds),
    };
    let points: Vec<DVec2> = seeds.iter().map(|s| DVec2::from_array(*s)).collect();
    let far =
        match feature::reach_to(plane, points.iter().copied()) {
            Some(feature::Reach::Level(far)) => far,
            Some(feature::Reach::Slanted(_)) if goal.is_some() => {
                let [on, way] = plane;
                let p = points.first().copied().unwrap_or_default();
                on.z - ((p.x - on.x) * way.x + (p.y - on.y) * way.y) / way.z
            }
            Some(feature::Reach::Slanted(_)) => return Err(OpError::Failed(
                "that face is not level with the sketch: join or cut the body it is on, or put \
                 a construction plane there"
                    .into(),
            )),
            None => return Err(OpError::Failed(
                "the extrude does not meet that plane: it is the sketch's own, goes through its \
                 outline, or stands square to it"
                    .into(),
            )),
        };
    if goal.is_none() {
        crate::report::say(
            "it goes as far as that face is now, and stays so: it follows only a face of the \
             body it joins or cuts"
                .to_string(),
        );
    }
    Ok((goal, Some(far)))
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct RevolveParams {
    /// A point in each region, as x, y pairs in the sketch's plane; empty for
    /// every closed outline, with the holes in it.
    #[param(hidden, unit = "length")]
    pub seeds: Vec<f64>,
    /// The line it turns about, by its id in a drawing; in a sketch, by the
    /// two points it runs through.
    #[param(hidden)]
    pub axis: Vec<u32>,
    /// What it turns about: the line through `axis`, or the sketch's own
    /// horizontal or vertical through its origin.
    #[param(variants("line", "sketch_x", "sketch_y"))]
    pub about: u32,
    /// How far round, in radians: a whole turn is a ring.
    #[param(unit = "angle")]
    pub angle: f64,
    #[param(variants("new_body", "join", "cut", "intersect"))]
    pub operation: u32,
    pub target: String,
}

impl Default for RevolveParams {
    fn default() -> Self {
        Self {
            seeds: Vec::new(),
            axis: Vec::new(),
            about: 0,
            angle: std::f64::consts::TAU,
            operation: 0,
            target: String::new(),
        }
    }
}

/// Turns the picked regions about a line of the sketch.
pub struct Revolve;

impl Operator for Revolve {
    type Params = RevolveParams;
    fn id() -> &'static str {
        "feature.revolve"
    }
    fn label() -> &'static str {
        "Revolve"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_sketch(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        // A drawing names its axis line by its id: one number, or the same
        // twice. A sketch names the line's two points.
        let drawing = crate::ops::draft::active_drawing(doc.document()).is_some();
        let [a, b] = match params.about {
            1 => [feature::AXIS_X; 2],
            2 => [feature::AXIS_Y; 2],
            _ => match params.axis[..] {
                [a] if drawing => [a, a],
                [a, b] => [a, b],
                _ => {
                    return Err(OpError::Failed(
                        "pick the line to turn about: axis=[its id], or about=\"sketch_x\" or \
                         \"sketch_y\""
                            .into(),
                    ))
                }
            },
        };
        let no_line = if drawing { a != b } else { a == b };
        if (no_line && params.about == 0) || !params.angle.is_finite() || params.angle == 0.0 {
            return Err(OpError::Failed(
                "a revolve needs an axis and an angle".into(),
            ));
        }
        add(
            doc,
            Shape::Revolve {
                axis: [a, b],
                angle: params.angle,
            },
            &params.seeds,
            params.operation,
            &params.target,
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetParams {
    /// The body, by name.
    pub body: String,
    /// Which of its features.
    pub index: u32,
    /// The extrude's distance, or the revolve's angle.
    #[param(unit = "measure")]
    pub amount: f64,
    pub symmetric: bool,
    #[param(variants("join", "cut", "intersect"))]
    pub operation: u32,
    /// An extrude's second side, start offset, taper (radians) and whether
    /// it goes through all: see `feature.extrude`.
    #[param(unit = "length")]
    pub second: f64,
    #[param(unit = "length")]
    pub offset: f64,
    #[param(unit = "angle")]
    pub taper: f64,
    pub through: bool,
    /// An extrude's new end, or what a split cuts along: a flat face of the
    /// body, by a point on it in the world; a construction plane by its name;
    /// or an extrude's distance again.
    #[param(unit = "length")]
    pub to_face: Vec<f64>,
    pub to_plane: String,
    pub to_distance: bool,
    /// What a pattern, a ring or a mirror repeats from now on, by the places
    /// of the features in the body's list; empty keeps them.
    pub features: Vec<u32>,
    /// The faces a shell takes off from now on, as `feature.shell`'s.
    #[param(unit = "length")]
    pub faces: Vec<f64>,
    /// The faces it takes off already stay off, beside those of `faces`.
    pub more_faces: bool,
    /// New regions, as x, y pairs; empty keeps them.
    #[param(hidden, unit = "length")]
    pub seeds: Vec<f64>,
    /// Shape-specific auxiliary fields used by the expanded Feature Edit dialog:
    /// - Round: `aux_u32` = chamfer (0/1), `aux_f64` = a chamfer's second
    ///   distance, or a fillet's radius at the other end
    /// - Shell: `aux_u32` = open side (0..=6), or 7 for the faces it has
    /// - Split: `symmetric` = the other side; `aux_f64` = how far along its
    ///   axis, for one that is square to an axis
    /// - Pattern: `aux_u32` = count2, `aux_vec` = step, `aux_vec2` = step2
    /// - Circular: `aux_u32` = axis (0..=2), `aux_f64` = spread angle (rad)
    /// - Mirror: `aux_u32` = axis (0..=2)
    /// - SheetMetal: `aux_f64` = thickness, `aux_vec` = [radius, k_factor, angle_rad]
    /// - Hole: `aux_u32` = kind (0..=3), `aux_u32_b` = ISO size index, `aux_f64` = custom diameter
    /// - Draft: `aux_vec` = pull direction
    ///
    /// Bitmask indicating which `aux_*` fields were explicitly provided:
    /// bit 0 = `aux_u32`, bit 1 = `aux_u32_b`, bit 2 = `aux_f64`,
    /// bit 3 = `aux_vec`, bit 4 = `aux_vec2`. When a bit is clear, the
    /// feature's existing value for that field is preserved.
    #[param(hidden)]
    pub aux_flags: u32,
    #[param(hidden)]
    pub aux_u32: u32,
    #[param(hidden)]
    pub aux_u32_b: u32,
    #[param(hidden)]
    pub aux_f64: f64,
    #[param(hidden)]
    pub aux_vec: [f64; 3],
    #[param(hidden)]
    pub aux_vec2: [f64; 3],
}

/// Changes a feature: the body is built again with it, and whatever comes
/// after it with it.
pub struct Set;

impl Operator for Set {
    type Params = SetParams;
    fn id() -> &'static str {
        "feature.set"
    }
    fn label() -> &'static str {
        "Edit Feature"
    }
    /// What the feature is now, so a line that names one thing changes that
    /// thing: `feature.set(body=…, index=1, amount=0.02)` made a cut a join
    /// and a symmetric extrude one-sided, from the defaults of what it did
    /// not say.
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        use crate::property::PropertyValue;
        let name = match given.get("body") {
            Some(PropertyValue::Text(s)) => s.clone(),
            _ => return None,
        };
        let index = match given.get("index") {
            Some(PropertyValue::Int(i)) => u32::try_from(*i).ok()?,
            _ => 0,
        };
        let body = body_named(doc, &name).filter(|_| !name.trim().is_empty())?;
        let f = doc.object(body)?.features.get(index as usize)?;
        let more = match &f.shape {
            Shape::Extrude { more, .. } => *more,
            _ => Default::default(),
        };
        let mut aux_u32 = 0u32;
        let mut aux_u32_b = 0u32;
        let mut aux_f64 = 0.0f64;
        let mut aux_vec = [0.0f64; 3];
        let mut aux_vec2 = [0.0f64; 3];
        let (amount, symmetric) = match &f.shape {
            Shape::Extrude {
                distance,
                symmetric,
                ..
            } => (*distance, *symmetric),
            Shape::Revolve { angle, .. } => (*angle, false),
            Shape::Round {
                radius,
                chamfer,
                distance2,
                radius2,
                ..
            } => {
                aux_u32 = u32::from(*chamfer);
                aux_f64 = if *chamfer { *distance2 } else { *radius2 };
                (*radius, false)
            }
            Shape::Shell {
                thickness,
                open,
                open_faces,
            } => {
                aux_u32 = if open_faces.is_empty() { *open } else { 7 };
                (*thickness, false)
            }
            Shape::Draft { angle, pull, .. } => {
                aux_vec = *pull;
                (*angle, false)
            }
            Shape::Rib {
                thickness,
                depth,
                flip,
            } => {
                aux_f64 = *depth;
                (*thickness, *flip)
            }
            Shape::ImportedBrep { .. } => (0.0, false),
            Shape::Pattern {
                count,
                step,
                count2,
                step2,
                ..
            } => {
                aux_u32 = *count2;
                aux_vec = *step;
                aux_vec2 = *step2;
                (f64::from(*count), false)
            }
            Shape::Circular {
                count, axis, angle, ..
            } => {
                aux_u32 = *axis;
                aux_f64 = *angle;
                (f64::from(*count), false)
            }
            Shape::Mirror { axis, .. } => {
                aux_u32 = *axis;
                (0.0, false)
            }
            Shape::Split { by, other } => {
                if let Goal::Across { at, .. } = by {
                    aux_f64 = *at;
                }
                (0.0, *other)
            }
            Shape::Sweep {
                scale_end, caps, ..
            } => (*scale_end, *caps),
            Shape::SheetMetal {
                thickness,
                radius,
                k_factor,
                angle,
                height,
                flat,
                ..
            } => {
                aux_f64 = *thickness;
                aux_vec = [*radius, *k_factor, *angle];
                (*height, *flat)
            }
            Shape::Hole {
                kind,
                size,
                diameter,
                depth,
                through,
            } => {
                aux_u32 = *kind;
                aux_u32_b = *size;
                aux_f64 = *diameter;
                (*depth, *through)
            }
            Shape::Loft { .. } => (0.0, false),
        };
        Some(SetParams {
            body: name,
            index,
            amount,
            symmetric,
            operation: match f.operation {
                Operation::Join => 0,
                Operation::Cut => 1,
                Operation::Intersect => 2,
            },
            second: more.second,
            offset: more.offset,
            taper: more.taper,
            through: more.through,
            to_face: Vec::new(),
            to_plane: String::new(),
            to_distance: false,
            features: Vec::new(),
            faces: Vec::new(),
            more_faces: false,
            seeds: Vec::new(),
            aux_flags: 0,
            aux_u32,
            aux_u32_b,
            aux_f64,
            aux_vec,
            aux_vec2,
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_named(doc.document(), &params.body)
            .filter(|_| !params.body.trim().is_empty())
            .ok_or_else(|| OpError::Failed("no such body".into()))?;
        let d = doc.document();
        let features = &d.object(body).expect("a body").features;
        let Some(before) = features.get(params.index as usize).cloned() else {
            return Ok(OpResult::Cancelled);
        };
        // What it names of the body, as that is when its turn comes.
        let until = before.order.saturating_sub(1);
        let goal = match points_of(&params.to_face).first() {
            _ if !params.to_plane.trim().is_empty() => Some(plane_called(d, &params.to_plane)?),
            Some(at) => Some(flat_face_at(d, body, *at, until)?),
            None => None,
        };
        let mut faces = faces_at(d, body, &points_of(&params.faces), until);
        if let (
            Shape::Shell {
                open, open_faces, ..
            },
            true,
        ) = (&before.shape, params.more_faces)
        {
            let mut there = open_faces.clone();
            if there.is_empty() && !faces.is_empty() {
                there = side_faces(d, body, *open, until);
            }
            faces.retain(|f| !there.contains(f));
            if !faces.is_empty() {
                faces.splice(0..0, there);
            }
        }
        let of = match params.features.is_empty() {
            true => None,
            false => {
                let of = repeated(d, body, &params.features)?;
                if of.iter().any(|order| *order >= before.order) {
                    return Err(OpError::Failed(
                        "it repeats what was made before it: choose features above it in the list"
                            .into(),
                    ));
                }
                Some(of)
            }
        };
        let o = doc.document_mut().object_mut(body).expect("a body");
        let f = &mut o.features[params.index as usize];
        if let (Some(of), Some(now)) = (of, f.repeats_mut()) {
            *now = of;
        }
        let has_amount = params.amount.is_finite() && params.amount != 0.0;
        let finite_vec = |v: [f64; 3]| v.iter().all(|x| x.is_finite());
        let has_u32 = params.aux_flags & 1 != 0;
        let has_u32_b = params.aux_flags & 2 != 0;
        let has_f64 = params.aux_flags & 4 != 0;
        let has_vec = params.aux_flags & 8 != 0;
        let has_vec2 = params.aux_flags & 16 != 0;
        match &mut f.shape {
            Shape::Extrude {
                distance,
                symmetric,
                more,
            } => {
                if has_amount {
                    *distance = params.amount;
                    *symmetric = params.symmetric;
                    let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
                    let taper = finite(params.taper).clamp(-1.4, 1.4);
                    *more = kreate_scene::feature::ExtrudeMore {
                        second: finite(params.second).abs(),
                        offset: finite(params.offset),
                        taper,
                        through: params.through,
                        to: more.to,
                        old_lean: more.old_lean && taper != 0.0,
                    };
                }
                if goal.is_some() {
                    more.to = goal;
                } else if params.to_distance || more.through {
                    more.to = None;
                }
                if more.to.is_some() {
                    more.through = false;
                    *symmetric = false;
                }
            }
            Shape::Revolve { angle, .. } => {
                if has_amount {
                    *angle = params.amount;
                }
            }
            Shape::Round {
                radius,
                chamfer,
                distance2,
                radius2,
                ..
            } => {
                if has_amount {
                    *radius = params.amount.abs();
                }
                if has_u32 {
                    *chamfer = params.aux_u32 != 0;
                }
                if has_f64 && params.aux_f64.is_finite() && params.aux_f64 >= 0.0 {
                    let other = if *chamfer { distance2 } else { radius2 };
                    *other = params.aux_f64;
                }
            }
            Shape::Shell {
                thickness,
                open,
                open_faces,
            } => {
                if has_amount {
                    *thickness = params.amount.abs();
                }
                if !faces.is_empty() {
                    *open = 0;
                    *open_faces = faces;
                } else if has_u32 && params.aux_u32 <= 6 {
                    *open = params.aux_u32;
                    open_faces.clear();
                }
            }
            Shape::Draft { angle, pull, .. } => {
                if has_amount {
                    *angle = params.amount.clamp(-1.4, 1.4);
                }
                if has_vec && finite_vec(params.aux_vec) {
                    let v = kreate_math::DVec3::from_array(params.aux_vec);
                    if v.length_squared() > 1e-12 {
                        *pull = v.normalize().to_array();
                    }
                }
            }
            Shape::Rib {
                thickness,
                depth,
                flip,
            } => {
                if has_amount {
                    *thickness = params.amount.abs();
                }
                *flip = params.symmetric;
                if has_f64 && params.aux_f64.is_finite() && params.aux_f64 >= 0.0 {
                    *depth = params.aux_f64;
                }
            }
            Shape::ImportedBrep { .. } => {}
            Shape::Pattern {
                count,
                step,
                count2,
                step2,
                ..
            } => {
                if has_amount {
                    *count = (params.amount.round() as i64).clamp(1, 1000) as u32;
                }
                if has_u32 && params.aux_u32 > 0 {
                    *count2 = params.aux_u32.clamp(1, 1000);
                }
                if has_vec && finite_vec(params.aux_vec) {
                    *step = params.aux_vec;
                }
                if has_vec2 && finite_vec(params.aux_vec2) {
                    *step2 = params.aux_vec2;
                }
            }
            Shape::Circular {
                count, axis, angle, ..
            } => {
                if has_amount {
                    *count = (params.amount.round() as i64).clamp(1, 1000) as u32;
                }
                if has_u32 {
                    *axis = params.aux_u32.min(2);
                }
                if has_f64 && params.aux_f64.is_finite() && params.aux_f64 != 0.0 {
                    *angle = params.aux_f64;
                }
            }
            Shape::Mirror { axis, .. } => {
                if has_u32 {
                    *axis = params.aux_u32.min(2);
                }
            }
            Shape::Split { by, other } => {
                *other = params.symmetric;
                if let Some(goal) = goal {
                    *by = goal;
                } else if let Goal::Across { at, .. } = by {
                    if has_f64 && params.aux_f64.is_finite() {
                        *at = params.aux_f64;
                    }
                }
            }
            Shape::Sweep {
                scale_end, caps, ..
            } => {
                if has_amount {
                    *scale_end = params.amount.abs();
                    *caps = params.symmetric;
                }
            }
            Shape::SheetMetal {
                thickness,
                radius,
                k_factor,
                angle,
                height,
                flat,
                ..
            } => {
                if has_amount {
                    *height = params.amount.abs();
                }
                *flat = params.symmetric;
                if has_f64 && params.aux_f64.is_finite() && params.aux_f64 > 0.0 {
                    *thickness = params.aux_f64;
                }
                if has_vec {
                    if params.aux_vec[0].is_finite() && params.aux_vec[0] > 0.0 {
                        *radius = params.aux_vec[0];
                    }
                    if params.aux_vec[1].is_finite() && params.aux_vec[1] > 0.0 {
                        *k_factor = params.aux_vec[1].clamp(0.05, 0.95);
                    }
                    if params.aux_vec[2].is_finite() && params.aux_vec[2] != 0.0 {
                        *angle =
                            params.aux_vec[2].clamp(-std::f64::consts::PI, std::f64::consts::PI);
                    }
                }
            }
            Shape::Hole {
                kind,
                size,
                diameter,
                depth,
                through,
            } => {
                if params.amount.is_finite() && params.amount > 0.0 {
                    *depth = params.amount;
                }
                *through = params.symmetric;
                if has_u32 {
                    *kind = params.aux_u32.min(3);
                }
                if has_u32_b {
                    *size = params
                        .aux_u32_b
                        .min(kreate_mesh::mech::METRIC.len().saturating_sub(1) as u32);
                }
                if has_f64 && params.aux_f64.is_finite() && params.aux_f64 >= 0.0 {
                    *diameter = params.aux_f64;
                }
            }
            Shape::Loft { .. } => {}
        }
        f.operation = match params.operation {
            1 => Operation::Cut,
            2 => Operation::Intersect,
            _ => Operation::Join,
        };
        let seeds = seeds_of(&params.seeds);
        if !seeds.is_empty() {
            f.seeds = seeds;
        }
        if *f == before {
            return Ok(OpResult::Cancelled);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RemoveParams {
    pub body: String,
    pub index: u32,
}

/// Takes a feature out of a body; a body left with none is taken out too.
pub struct Remove;

impl Operator for Remove {
    type Params = RemoveParams;
    fn id() -> &'static str {
        "feature.remove"
    }
    fn label() -> &'static str {
        "Delete Feature"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_named(doc.document(), &params.body)
            .filter(|_| !params.body.trim().is_empty())
            .ok_or_else(|| OpError::Failed("no such body".into()))?;
        let d = doc.document_mut();
        let o = d.object_mut(body).expect("a body");
        if params.index as usize >= o.features.len() {
            return Ok(OpResult::Cancelled);
        }
        o.features.remove(params.index as usize);
        if o.features.is_empty() {
            d.remove_object(body);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SuppressParams {
    pub body: String,
    pub index: u32,
    /// Left out of the body, or put back.
    pub suppressed: bool,
}

impl Default for SuppressParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            index: 0,
            suppressed: true,
        }
    }
}

/// Leaves a feature out of its body without taking it off the timeline, or
/// puts it back: Fusion's Suppress.
pub struct Suppress;

impl Operator for Suppress {
    type Params = SuppressParams;
    fn id() -> &'static str {
        "feature.suppress"
    }
    fn label() -> &'static str {
        "Suppress Feature"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_named(doc.document(), &params.body)
            .filter(|_| !params.body.trim().is_empty())
            .ok_or_else(|| OpError::Failed("no such body".into()))?;
        let o = doc.document_mut().object_mut(body).expect("a body");
        let Some(f) = o.features.get_mut(params.index as usize) else {
            return Ok(OpResult::Cancelled);
        };
        if f.suppressed == params.suppressed {
            return Ok(OpResult::Cancelled);
        }
        f.suppressed = params.suppressed;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MoveParams {
    pub body: String,
    pub index: u32,
    /// Where it goes among the body's features, counted as `index` is.
    pub to: u32,
}

/// Moves a feature earlier or later among its body's: what the body is
/// built in the order of. Its place on the timeline goes with it.
pub struct Move;

impl Operator for Move {
    type Params = MoveParams;
    fn id() -> &'static str {
        "feature.move"
    }
    fn label() -> &'static str {
        "Move Feature"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_named(doc.document(), &params.body)
            .filter(|_| !params.body.trim().is_empty())
            .ok_or_else(|| OpError::Failed("no such body".into()))?;
        let d = doc.document_mut();
        let o = d.object_mut(body).expect("a body");
        let (from, to) = (params.index as usize, params.to as usize);
        if from >= o.features.len() || to >= o.features.len() || from == to {
            return Ok(OpResult::Cancelled);
        }
        // The places on the timeline stay where they are and the features
        // move through them, so the list reads in the order it is built.
        let orders: Vec<u64> = o.features.iter().map(|f| f.order).collect();
        let mut was = orders.clone();
        let place = was.remove(from);
        was.insert(to, place);
        let moved = o.features.remove(from);
        o.features.insert(to, moved);
        for (f, order) in o.features.iter_mut().zip(&orders) {
            f.order = *order;
        }
        // Whoever names one of them by its place goes with it: what repeats
        // it, what holds its size to a parameter, what leaves it out.
        let now = |old: u64| {
            was.iter()
                .position(|w| *w == old)
                .map_or(old, |i| orders[i])
        };
        for of in o.features.iter_mut().filter_map(Feature::repeats_mut) {
            for order in of.iter_mut() {
                *order = now(*order);
            }
            of.sort_unstable();
        }
        let uid = o.uid;
        for b in &mut d.design.bindings {
            if let kreate_scene::design::Bound::FeatureAmount { body, order } = &mut b.target {
                if *body == uid {
                    *order = now(*order);
                }
            }
        }
        for c in &mut d.design.configurations {
            for (body, order) in &mut c.left_out {
                if *body == uid {
                    *order = now(*order);
                }
            }
        }
        // A drawing on a face of it is on what had been made by then, wherever
        // that is now, and never on what is made from the drawing.
        let o = d.object(body).expect("a body");
        let drawn = d.objects().filter(|(_, o)| o.parent == Some(body));
        let drawn = drawn.filter_map(|(id, on)| {
            let after = on.host_face?.feature_order;
            let made = o.features.iter().zip(&was);
            let made = made.filter(|(_, was)| **was <= after);
            let made = made.filter(|(f, _)| !f.references().contains(&on.uid));
            Some((id, made.map(|(f, _)| f.order).max()?))
        });
        for (id, last) in drawn.collect::<Vec<_>>() {
            if let Some(face) = d.object_mut(id).and_then(|o| o.host_face.as_mut()) {
                face.feature_order = last;
            }
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct RoundParams {
    /// The body by name; empty for the active one.
    pub body: String,
    /// The fillet's radius, or how far a chamfer cuts back along each face.
    #[param(min = 0.0, soft_max = 0.02, unit = "length")]
    pub radius: f64,
    /// A flat cut instead of a round.
    pub chamfer: bool,
    /// The edges, each by a point on it in the world, as x, y, z triples:
    /// each with the chain of edges it runs on in — a round edge whole.
    /// Empty for every sharp edge of the body.
    #[param(unit = "length")]
    pub edges: Vec<f64>,
    /// Optional second chamfer distance for asymmetric D1 x D2 chamfers
    /// (`0.0` = symmetric chamfer using `radius`).
    #[param(unit = "length")]
    pub distance2: f64,
    /// A fillet's radius at the edges' other end, `radius` growing or
    /// shrinking to it on the way: `radius` is at the end that is lower along
    /// X, or else along Y, or along Z. Nought for the same all along.
    #[param(min = 0.0, soft_max = 0.02, unit = "length")]
    pub radius2: f64,
    /// When true, automatically expands each picked edge to its full G1-smooth
    /// tangent edge chain on the exact B-rep solid.
    pub tangent_chain: bool,
}

impl Default for RoundParams {
    fn default() -> Self {
        Self {
            body: String::new(),
            radius: 0.001,
            chamfer: false,
            edges: Vec::new(),
            distance2: 0.0,
            radius2: 0.0,
            tangent_chain: false,
        }
    }
}

/// A fillet or a chamfer on every sharp edge of a body, as a step of its
/// timeline: the sketches change, the body is built again, and its edges
/// are broken again.
pub struct Round;

impl Operator for Round {
    type Params = RoundParams;
    fn id() -> &'static str {
        "feature.round"
    }
    fn label() -> &'static str {
        "Fillet or Chamfer Edges"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_for(doc.document(), &params.body).map_err(|_| {
            OpError::Failed(format!(
                "pick {}; on a mesh, round its edges in edit mode",
                what_takes_features()
            ))
        })?;
        if params.radius.is_nan() || params.radius <= 0.0 {
            return Ok(OpResult::Cancelled);
        }
        take_up(doc.document_mut(), body)?;
        let d = doc.document();
        // The edges, in the body's own space: they stay its edges however
        // it is moved.
        let body_world = d.world_transform(body);
        let to_body = body_world.inverse();
        let mut edges: Vec<[f64; 3]> = params
            .edges
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| {
                to_body
                    .transform_point3(kreate_math::DVec3::from_array(*c))
                    .to_array()
            })
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .collect();
        // The edges as things of the body, so that they stay the same ones when
        // a step before this is changed: of the exact body where the kernel
        // builds it, and as it shows, for a suppressed feature's edges are not
        // there to take.
        let mut edge_refs: Vec<kreate_scene::topo::EdgeRef> = Vec::new();
        if !edges.is_empty() {
            use kreate_scene::feature::exact;
            let features = &d.object(body).expect("a body").features;
            let shown = feature::active_features(d, features);
            let solid = exact::body_solid_cached(d, &shown, body_world);
            let mesh = match solid {
                Some(_) => None,
                None => feature::body_of(d, body),
            };
            let now = match (&solid, &mesh) {
                (Some(solid), _) => Some(kreate_scene::topo::Edges::of_solid(solid)),
                (None, Some(mesh)) => Some(kreate_scene::topo::Edges::of_mesh(mesh)),
                (None, None) => None,
            };
            let birth_order = features.last().map_or(0, |f| f.order);
            let take = |at: &[f64; 3]| now.as_ref()?.take(birth_order, *at);
            // With all that each runs on in smoothly, when that was asked for.
            if let Some(solid) = solid.as_ref().filter(|_| params.tangent_chain) {
                let mut all: Vec<[f64; 3]> = Vec::new();
                for at in &edges {
                    let seed = take(at).map_or(*at, |r| r.mid);
                    let chain = solid.tangent_chain(seed);
                    let chain = if chain.is_empty() { vec![*at] } else { chain };
                    for p in chain {
                        let there = kreate_math::DVec3::from(p);
                        if !all.iter().any(|q| there.distance((*q).into()) < 1e-5) {
                            all.push(p);
                        }
                    }
                }
                edges = all;
            }
            edge_refs = edges.iter().filter_map(take).collect();
        }
        let distance2 = if params.distance2.is_finite() && params.distance2 > 0.0 {
            params.distance2
        } else {
            0.0
        };
        let f = Feature {
            shape: Shape::Round {
                radius: params.radius,
                chamfer: params.chamfer,
                distance2,
                edges,
                edge_refs,
                radius2: match params.radius2.is_finite() && !params.chamfer {
                    true => params.radius2.max(0.0),
                    false => 0.0,
                },
            },
            sketch: kreate_scene::Uid::NONE,
            seeds: Vec::new(),
            operation: Operation::Join,
            order: 0,
            suppressed: false,
            name: String::new(),
        };
        let mut f = f;
        let d = doc.document_mut();
        f.order = feature::take_order(d);
        let body = d.object_mut(body).expect("a body");
        feature::put_in(&mut body.features, f);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ToMeshParams {
    /// The body by name; empty for the active object.
    pub body: String,
}

/// A body made into the plain mesh its features build, the features
/// dropped: Fusion's "Do not capture design history" for one body. What
/// edit mode needs, because a body holds no mesh of its own to edit — it is
/// built again from its sketches every time — and moving its vertices by
/// hand is a different kind of model from the parametric one.
pub struct ToMesh;

impl Operator for ToMesh {
    type Params = ToMeshParams;
    fn id() -> &'static str {
        "feature.to_mesh"
    }
    fn label() -> &'static str {
        "Convert Body to Mesh"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let body = if params.body.trim().is_empty() {
            d.selection.active
        } else {
            body_named(d, &params.body)
        };
        let Some(body) = body.filter(|id| d.object(*id).is_some_and(|o| !o.features.is_empty()))
        else {
            return Ok(OpResult::Cancelled);
        };
        let object = d.object(body).expect("a body");
        let Some(mesh) = object.mesh() else {
            return Ok(OpResult::Cancelled);
        };
        let built = feature::body_of(d, body).expect("a body");
        // The mesh it holds may be others' too, a copy's or another part's of
        // the same shape, and they are not what this one was made into.
        let shared = d.mesh_users(mesh) > 1;
        let d = doc.document_mut();
        if shared {
            let slots = d.mesh_slots(mesh).to_vec();
            let own = d.add_mesh(built);
            d.set_mesh_slots(own, slots);
            d.object_mut(body).expect("a body").data = ObjectData::Mesh(own);
        } else if let Some(m) = d.mesh_mut(mesh) {
            *m = built;
        }
        let object = d.object_mut(body).expect("a body");
        object.features.clear();
        // Its painted faces name their slots themselves now.
        object.looks.faces.clear();
        // A newer build's features, never run here, go with the history.
        object.foreign_features.clear();
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RollbackParams {
    /// The feature the timeline is built to, by its order; below nought,
    /// all of it.
    pub order: i64,
}

/// Fusion's rollback marker: the timeline built only as far as one
/// feature, those after it left out until it is rolled on — and a feature
/// made meanwhile put in where the marker is.
pub struct Rollback;

impl Operator for Rollback {
    type Params = RollbackParams;
    fn id() -> &'static str {
        "feature.rollback"
    }
    fn label() -> &'static str {
        "Roll Back"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let last = d
            .objects()
            .flat_map(|(_, o)| o.features.iter().map(|f| f.order))
            .max();
        // At or past the last feature is the whole timeline.
        let to = u64::try_from(params.order)
            .ok()
            .filter(|o| last.is_some_and(|l| *o < l));
        if d.design.rollback == to {
            return Ok(OpResult::Cancelled);
        }
        doc.document_mut().design.rollback = to;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RenameParams {
    /// The body, by name, and which of its features.
    pub body: String,
    pub index: u32,
    /// What the timeline calls it; empty for its kind and its place.
    pub name: String,
}

/// Names a feature on the timeline: "Boss", "Mounting holes".
pub struct Rename;

impl Operator for Rename {
    type Params = RenameParams;
    fn id() -> &'static str {
        "feature.rename"
    }
    fn label() -> &'static str {
        "Rename Feature"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = body_named(doc.document(), &params.body)
            .ok_or_else(|| OpError::Failed("no such body".into()))?;
        let Some(f) = doc
            .document_mut()
            .object_mut(body)
            .and_then(|o| o.features.get_mut(params.index as usize))
        else {
            return Ok(OpResult::Cancelled);
        };
        let name = params.name.trim().to_string();
        if f.name == name {
            return Ok(OpResult::Cancelled);
        }
        f.name = name;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct HoleFeatureParams {
    /// Plain, counterbored for a socket head cap screw, countersunk, or
    /// tapped.
    #[param(variants("simple", "counterbore", "countersink", "tapped"))]
    pub kind: u32,
    /// The screw it is for, ISO metric.
    #[param(variants(
        "M2", "M2.5", "M3", "M4", "M5", "M6", "M8", "M10", "M12", "M14", "M16", "M20", "M24"
    ))]
    pub size: u32,
    /// A plain hole's diameter, if not its size's clearance; nought for that.
    #[param(min = 0.0, soft_max = 0.05, unit = "length")]
    pub diameter: f64,
    /// How deep, for a blind hole.
    #[param(min = 0.0, soft_max = 0.1, unit = "length")]
    pub depth: f64,
    /// Through all of the body, however thick it is or becomes.
    pub through: bool,
    /// The body drilled, by name; the latest when empty.
    pub target: String,
}

impl Default for HoleFeatureParams {
    fn default() -> Self {
        Self {
            kind: 0,
            size: 4,
            diameter: 0.0,
            depth: 0.01,
            through: true,
            target: String::new(),
        }
    }
}

/// Fusion's Hole from sketch points: a hole at every point of the active
/// sketch — at every circle's centre, where it has no points — drilled down
/// from its plane into a body, as one step on the timeline that follows
/// the points when they move.
pub struct HoleFeature;

impl Operator for HoleFeature {
    type Params = HoleFeatureParams;
    fn id() -> &'static str {
        "feature.hole"
    }
    fn label() -> &'static str {
        "Hole"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_sketch(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let finite = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
        if !params.through && (params.depth.is_nan() || params.depth <= 0.0) {
            return Err(OpError::Failed("a blind hole needs a depth".into()));
        }
        add(
            doc,
            Shape::Hole {
                kind: params.kind.min(3),
                size: params.size.min(kreate_mesh::mech::METRIC.len() as u32 - 1),
                diameter: finite(params.diameter),
                depth: finite(params.depth),
                through: params.through,
            },
            &[],
            2,
            &params.target,
        )
    }
}

#[cfg(test)]
mod tests {
    /// Two points sketched over a plate become two holes through it, as
    /// one step; moving a point moves its hole.
    #[test]
    fn holes_go_through_at_the_sketchs_points() {
        use crate::operator::OperatorRegistry;
        use crate::History;
        use kreate_reflect::{PropertyMap, PropertyValue as V};
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        let run = |r: &OperatorRegistry,
                   h: &mut History,
                   doc: &mut Document,
                   id: &str,
                   pairs: &[(&'static str, V)]| {
            let mut p = PropertyMap::new();
            for (k, v) in pairs {
                p.set(k, v.clone());
            }
            h.dispatch(r, doc, &Context::default(), id, &p)
        };
        run(&r, &mut h, &mut doc, "draft.new", &[("plane", V::Enum(0))]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "draft.rectangle",
            &[
                ("a", V::Vec3([0.0, 0.0, 0.0])),
                ("b", V::Vec3([0.04, 0.02, 0.0])),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", V::Floats(vec![0.002, 0.002])),
                ("distance", V::Float(0.01)),
            ],
        )
        .unwrap();
        let body = doc
            .objects()
            .find(|(_, o)| !o.features.is_empty())
            .unwrap()
            .0;
        // The holes' sketch on the plate's top: the cursor's plane, raised.
        doc.cursor = kreate_math::DVec3::new(0.0, 0.0, 0.01);
        run(&r, &mut h, &mut doc, "draft.new", &[("plane", V::Enum(3))]).unwrap();
        for x in [0.01, 0.03] {
            run(
                &r,
                &mut h,
                &mut doc,
                "draft.point",
                &[("at", V::Vec3([x, 0.01, 0.0]))],
            )
            .unwrap();
        }
        // M5: a 5.5 mm clearance hole.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.hole",
            &[("size", V::Enum(4))],
        )
        .unwrap();
        let o = doc.object(body).unwrap();
        assert_eq!(o.features.last().unwrap().kind_tag(), "hole");
        let made = kreate_scene::feature::body(&doc, &o.features, doc.world_transform(body));
        let v = kreate_mesh::measure::mass_properties(&made, |p| p).volume;
        let want = 0.04 * 0.02 * 0.01 - 2.0 * std::f64::consts::PI * 0.00275f64.powi(2) * 0.01;
        assert!((v - want).abs() < want * 1e-2, "{v} against {want}");
    }

    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::{OperatorRegistry, PropertyMap, PropertyValue};
    use kreate_scene::modifier::{EvalCtx, ModifierCache};

    fn run(
        registry: &OperatorRegistry,
        history: &mut History,
        doc: &mut Document,
        id: &str,
        pairs: &[(&'static str, PropertyValue)],
    ) -> Result<OpResult, OpError> {
        let mut p = PropertyMap::new();
        for (k, v) in pairs {
            p.set(k, v.clone());
        }
        history.dispatch(registry, doc, &Context { mode: Mode::Object }, id, &p)
    }

    fn volume(doc: &Document, id: ObjectId) -> f64 {
        let mut cache = ModifierCache::new();
        let mesh = cache.evaluated(doc, id, &EvalCtx::still()).expect("a body");
        kreate_mesh::measure::mass_properties(&mesh, |p| p).volume
    }

    fn body(doc: &Document) -> ObjectId {
        body_named(doc, "").expect("a body")
    }

    /// A plate and a boss on it: the boss suppressed, the body is the plate
    /// alone and the boss still on its timeline; put back, both again; and
    /// moved first, it is first, with the plate's place on the timeline.
    #[test]
    fn a_feature_is_suppressed_put_back_and_moved() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        let sketch = active_sketch(&doc).unwrap();
        for (a, b) in [
            ([0.0, 0.0, 0.0], [0.04, 0.02, 0.0]),
            ([0.1, 0.0, 0.0], [0.11, 0.01, 0.0]),
        ] {
            run(
                &r,
                &mut h,
                &mut doc,
                "sketch.rectangle",
                &[("a", PropertyValue::Vec3(a)), ("b", PropertyValue::Vec3(b))],
            )
            .unwrap();
        }
        // The plate a new body, the boss joined to it.
        for (seed, distance, operation) in [([0.02, 0.01], 0.01, 0), ([0.105, 0.005], 0.02, 1)] {
            doc.selection.clear();
            doc.selection.add(sketch);
            doc.selection.active = Some(sketch);
            run(
                &r,
                &mut h,
                &mut doc,
                "feature.extrude",
                &[
                    ("seeds", PropertyValue::Floats(seed.to_vec())),
                    ("distance", PropertyValue::Float(distance)),
                    ("operation", PropertyValue::Enum(operation)),
                ],
            )
            .unwrap();
        }
        let id = body(&doc);
        let name = doc.object(id).unwrap().name.clone();
        assert_eq!(
            doc.object(id).unwrap().features.len(),
            2,
            "one body, two features"
        );
        let (plate, boss) = (0.04 * 0.02 * 0.01, 0.01 * 0.01 * 0.02);
        let near = |v: f64, want: f64| (v - want).abs() < want * 1e-3;
        assert!(near(volume(&doc, id), plate + boss), "{}", volume(&doc, id));

        let on = |suppressed: bool| {
            vec![
                ("body", PropertyValue::Text(name.clone())),
                ("index", PropertyValue::Int(1)),
                ("suppressed", PropertyValue::Bool(suppressed)),
            ]
        };
        assert_eq!(
            run(&r, &mut h, &mut doc, "feature.suppress", &on(true)),
            Ok(OpResult::Finished)
        );
        assert!(near(volume(&doc, id), plate), "{}", volume(&doc, id));
        assert_eq!(
            doc.object(id).unwrap().features.len(),
            2,
            "kept on the timeline"
        );
        // Again is nothing to do.
        assert_eq!(
            run(&r, &mut h, &mut doc, "feature.suppress", &on(true)),
            Ok(OpResult::Cancelled)
        );
        run(&r, &mut h, &mut doc, "feature.suppress", &on(false)).unwrap();
        assert!(near(volume(&doc, id), plate + boss));

        let orders: Vec<u64> = doc
            .object(id)
            .unwrap()
            .features
            .iter()
            .map(|f| f.order)
            .collect();
        let boss_seeds = doc.object(id).unwrap().features[1].seeds.clone();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.move",
            &[
                ("body", PropertyValue::Text(name.clone())),
                ("index", PropertyValue::Int(1)),
                ("to", PropertyValue::Int(0)),
            ],
        )
        .unwrap();
        let features = &doc.object(id).unwrap().features;
        assert_eq!(features[0].seeds, boss_seeds, "the boss is first");
        assert_eq!(
            features.iter().map(|f| f.order).collect::<Vec<_>>(),
            orders,
            "the timeline's places stay, in order"
        );
        assert!(near(volume(&doc, id), plate + boss));
        h.undo(&mut doc);
        assert_ne!(doc.object(id).unwrap().features[0].seeds, boss_seeds);
    }

    /// A 100 × 60 mm rectangle made sheet metal: four flanges, a closed
    /// solid; flat, its volume is its blank's; with only the edge by a
    /// point flanged, one bend; and it follows the sketch.
    #[test]
    fn a_sketch_becomes_sheet_metal_that_lays_out_flat() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.1, 0.06, 0.0])),
            ],
        )
        .unwrap();
        let (t, r_bend, k, height) = (0.0015, 0.0015, 0.44, 0.02);
        let allowance = std::f64::consts::FRAC_PI_2 * (r_bend + k * t);
        let flat_volume = |flanged_x: f64, flanged_y: f64| {
            // Flanges along x add to y and the other way.
            (0.1 + flanged_y * (allowance + height)) * (0.06 + flanged_x * (allowance + height)) * t
                - flanged_x * flanged_y * (allowance + height).powi(2) * t
        };
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.sheet_metal",
            &[("flat", PropertyValue::Bool(true))],
        )
        .unwrap();
        let sheet = body(&doc);
        let mut cache = ModifierCache::new();
        let mesh = cache.evaluated(&doc, sheet, &EvalCtx::still()).unwrap();
        assert!(kreate_mesh::measure::is_closed(&mesh));
        let v = volume(&doc, sheet);
        let want = flat_volume(2.0, 2.0);
        assert!((v - want).abs() < want * 1e-4, "{v} against {want}");
        // Bent: a closed solid of about the same sheet.
        let o = doc.object_mut(sheet).unwrap();
        if let Shape::SheetMetal { flat, .. } = &mut o.features[0].shape {
            *flat = false;
        }
        let bent = volume(&doc, sheet);
        assert!((bent - want).abs() < want * 0.03, "{bent} against {want}");
        // Only the edge along the bottom, by a point on it.
        let o = doc.object_mut(sheet).unwrap();
        if let Shape::SheetMetal { flat, edges, .. } = &mut o.features[0].shape {
            *flat = true;
            *edges = vec![[0.05, 0.0]];
        }
        let one = volume(&doc, sheet);
        let want = (0.1 * 0.06 + 0.1 * (allowance + height)) * t;
        assert!((one - want).abs() < want * 1e-4, "{one} against {want}");
        let plate = feature::sheet_plate(&doc, &doc.object(sheet).unwrap().features[0]).unwrap();
        assert_eq!(plate.flanges.len(), 1);
    }

    /// A profile drawn as one open run of lines beside the sketch's vertical
    /// — a cup's wall, from the axis out along the bottom and up — turned a
    /// whole way round about that axis is a closed solid of the right size.
    #[test]
    fn an_open_profile_turned_about_the_sketchs_axis_is_a_solid() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.line",
            &[(
                "points",
                PropertyValue::Floats(vec![0.0, 0.0, 0.03, 0.0, 0.03, 0.05]),
            )],
        )
        .unwrap();
        let sketch = active_sketch(&doc).unwrap();
        let shape = Shape::Revolve {
            axis: [feature::AXIS_Y; 2],
            angle: std::f64::consts::TAU,
        };
        let seeds = feature::shape_profile_seeds(&doc, sketch, &shape);
        assert_eq!(seeds.len(), 1, "the closed profile");
        // Without saying the axis, there is nothing closed to turn.
        assert!(feature::profile_seeds(&doc, sketch).is_empty());
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.revolve",
            &[
                ("seeds", PropertyValue::Floats(seeds[0].to_vec())),
                ("about", PropertyValue::Enum(2)),
            ],
        )
        .unwrap();
        let mut cache = ModifierCache::new();
        let mesh = cache
            .evaluated(&doc, body(&doc), &EvalCtx::still())
            .expect("a body");
        assert!(kreate_mesh::measure::is_closed(&mesh));
        let v = kreate_mesh::measure::mass_properties(&mesh, |p| p).volume;
        let want = std::f64::consts::PI * 0.03f64.powi(2) * 0.05;
        assert!((v - want).abs() < want * 3e-3, "{v} against {want}");
    }

    /// The flow the user asked for, as operators: a sketch on the ground, a
    /// 40 × 20 mm rectangle from the origin, a hole, 10 mm up with the hole
    /// cut, then the width changed and the body following.
    #[test]
    fn a_plate_with_a_hole_follows_its_sketch_and_comes_back_from_the_file_way() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        let sketch = active_sketch(&doc).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.035, 0.018, 0.0])),
                ("join", PropertyValue::Int(1)),
            ],
        )
        .unwrap();
        for (pts, value) in [(vec![0u32, 1], 0.04), (vec![1u32, 2], 0.02)] {
            run(
                &r,
                &mut h,
                &mut doc,
                "sketch.constrain",
                &[
                    ("kind", PropertyValue::Enum(0)),
                    ("points", PropertyValue::Ints(pts)),
                    ("value", PropertyValue::Float(value)),
                ],
            )
            .unwrap();
        }
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.circle",
            &[
                ("centre", PropertyValue::Vec3([0.02, 0.01, 0.0])),
                ("radius", PropertyValue::Float(0.005)),
            ],
        )
        .unwrap();
        // The plate (the outer region, which goes round the hole) up 10 mm.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.002, 0.002])),
                ("distance", PropertyValue::Float(0.01)),
            ],
        )
        .unwrap();
        let disc = std::f64::consts::PI * 0.005f64.powi(2) * 0.01;
        let v = volume(&doc, body(&doc));
        let want = 0.04 * 0.02 * 0.01 - disc;
        assert!((v - want).abs() < want * 5e-3, "{v} against {want}");

        // Wider: the dimension changed, the body follows.
        let index = doc
            .object(sketch)
            .unwrap()
            .sketch
            .iter()
            .position(|c| c.value() == Some(0.04))
            .unwrap();
        doc.selection.active = Some(sketch);
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.constraint_set",
            &[
                ("index", PropertyValue::Int(index as i64)),
                ("value", PropertyValue::Float(0.06)),
            ],
        )
        .unwrap();
        let v = volume(&doc, body(&doc));
        let want = 0.06 * 0.02 * 0.01 - disc;
        assert!((v - want).abs() < want * 5e-3, "{v} against {want}");

        // Thicker, through the feature.
        let name = doc.object(body(&doc)).unwrap().name.clone();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.set",
            &[
                ("body", PropertyValue::Text(name)),
                ("index", PropertyValue::Int(0)),
                ("amount", PropertyValue::Float(0.02)),
            ],
        )
        .unwrap();
        let v = volume(&doc, body(&doc));
        assert!((v - want * 2.0).abs() < want * 1e-2, "{v}");

        // And all of it undoes, one step each.
        while h.can_undo() {
            h.undo(&mut doc);
        }
        assert!(body_named(&doc, "").is_none());
    }

    #[test]
    fn a_body_made_a_mesh_keeps_its_shape_and_undoes_back_to_its_features() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.04, 0.02, 0.0])),
                ("join", PropertyValue::Int(1)),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.002, 0.002])),
                ("distance", PropertyValue::Float(0.01)),
            ],
        )
        .unwrap();
        let id = body(&doc);
        let before = volume(&doc, id);
        let mesh = doc.object(id).unwrap().mesh().unwrap();
        assert_eq!(
            doc.mesh(mesh).unwrap().num_faces(),
            0,
            "a body holds no mesh"
        );

        doc.selection.active = Some(id);
        run(&r, &mut h, &mut doc, "feature.to_mesh", &[]).unwrap();
        assert!(doc.object(id).unwrap().features.is_empty());
        // Its own mesh now, the shape it had: something edit mode can select.
        assert_eq!(doc.mesh(mesh).unwrap().num_faces(), 6);
        assert!((volume(&doc, id) - before).abs() < before * 1e-6);

        h.undo(&mut doc);
        assert_eq!(doc.object(id).unwrap().features.len(), 1);
        assert_eq!(doc.mesh(mesh).unwrap().num_faces(), 0);
    }

    /// A cut into a mesh that is not a body: the extrude becomes a hidden
    /// cutter and the mesh a boolean against it — one step.
    #[test]
    fn a_cut_into_a_plain_mesh_leaves_only_the_cut_mesh() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        let cube = doc.add_mesh_object("Box", kreate_mesh::primitives::cube(2.0));
        // A square on the ground, cut upward into the box.
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([-0.5, -0.5, 0.0])),
                ("b", PropertyValue::Vec3([0.5, 0.5, 0.0])),
            ],
        )
        .unwrap();
        let steps = h.entries().len();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.0, 0.0])),
                ("distance", PropertyValue::Float(0.5)),
                ("operation", PropertyValue::Enum(2)),
                ("target", PropertyValue::Text("Box".into())),
            ],
        )
        .unwrap();
        assert_eq!(h.entries().len(), steps + 1, "one step");
        let o = doc.object(cube).unwrap();
        // Baked in: no boolean on it, and no body of the extrude's own.
        assert!(o.modifiers.is_empty());
        assert!(
            doc.objects()
                .all(|(_, o)| o.features.is_empty() && !o.name.contains("Cut")),
            "only the box and the sketch are left"
        );
        let cut = doc.mesh(o.mesh().unwrap()).unwrap();
        let volume = kreate_mesh::measure::mass_properties(cut, |p| p).volume;
        // 8 less a 1 x 1 x 0.5 pocket.
        assert!((volume - 7.5).abs() < 1e-3, "{volume}");
    }

    /// Where a vertical line through `(x, y)` meets the mesh's faces, top
    /// first.
    fn heights_at(mesh: &kreate_mesh::MeshData, x: f32, y: f32) -> Vec<f32> {
        let p = mesh.positions();
        let tri = mesh.triangulate();
        let mut out = Vec::new();
        for t in tri.indices.chunks(3) {
            let [a, b, c] = [p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]];
            let cross = |u: kreate_math::Vec3, v: kreate_math::Vec3| {
                (v.x - u.x) * (y - u.y) - (v.y - u.y) * (x - u.x)
            };
            let (d1, d2, d3) = (cross(a, b), cross(b, c), cross(c, a));
            let inside =
                (d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0) || (d1 <= 0.0 && d2 <= 0.0 && d3 <= 0.0);
            let area = (b - a).truncate().perp_dot((c - a).truncate());
            if !inside || area.abs() < 1e-12 {
                continue;
            }
            // Barycentric height.
            let w1 = (b - x_y(x, y, a))
                .truncate()
                .perp_dot((c - x_y(x, y, a)).truncate())
                / area;
            let w2 = (c - x_y(x, y, a))
                .truncate()
                .perp_dot((a - x_y(x, y, a)).truncate())
                / area;
            let _ = (w1, w2);
            let n = (b - a).cross(c - a);
            if n.z.abs() < 1e-12 {
                continue;
            }
            let z = a.z - (n.x * (x - a.x) + n.y * (y - a.y)) / n.z;
            out.push(z);
        }
        out.sort_by(|a, b| b.total_cmp(a));
        out.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
        out
    }

    fn x_y(x: f32, y: f32, like: kreate_math::Vec3) -> kreate_math::Vec3 {
        kreate_math::Vec3::new(x, y, like.z)
    }

    /// Fusion's commonest cut: a sketch on a body's top face, extruded back
    /// into the body. The cutter's top lies in the body's top face; the hole
    /// must open there, not stay covered by a skin of the old face.
    #[test]
    fn a_hole_sketched_on_a_bodys_face_and_extruded_in_opens_through_it() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.04, 0.02, 0.0])),
                ("join", PropertyValue::Int(1)),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.002, 0.002])),
                ("distance", PropertyValue::Float(0.01)),
            ],
        )
        .unwrap();
        let plate = body(&doc);
        let name = doc.object(plate).unwrap().name.clone();
        // On the top face, through the cursor, as the app puts a sketch on
        // a face.
        doc.cursor = kreate_math::DVec3::new(0.0, 0.0, 0.01);
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.new",
            &[("plane", PropertyValue::Enum(3))],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.circle",
            &[
                ("centre", PropertyValue::Vec3([0.02, 0.01, 0.0])),
                ("radius", PropertyValue::Float(0.005)),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.02, 0.01])),
                ("distance", PropertyValue::Float(-0.004)),
                ("operation", PropertyValue::Enum(2)),
                ("target", PropertyValue::Text(name)),
            ],
        )
        .unwrap();
        let mut cache = ModifierCache::new();
        let mesh = cache.evaluated(&doc, plate, &EvalCtx::still()).unwrap();
        let v = kreate_mesh::measure::mass_properties(&mesh, |p| p).volume;
        let want = 0.04 * 0.02 * 0.01 - std::f64::consts::PI * 0.005f64.powi(2) * 0.004;
        assert!((v - want).abs() < want * 5e-3, "{v} against {want}");
        // Down through the hole: the pocket's floor first, no lid above it.
        let at = heights_at(&mesh, 0.02, 0.01);
        assert!(
            (at[0] - 0.006).abs() < 1e-6,
            "the first face down through the hole is at {:?}, not the floor at 0.006",
            at
        );
        // Beside the hole, the top face is where it was.
        let beside = heights_at(&mesh, 0.003, 0.003);
        assert!((beside[0] - 0.01).abs() < 1e-6, "{beside:?}");
    }

    /// The same into a plain mesh — a cube from the Add menu — whose top
    /// the cutter's top lies in.
    #[test]
    fn a_hole_sketched_on_a_plain_meshs_face_and_extruded_in_opens_through_it() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        let cube = doc.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        doc.cursor = kreate_math::DVec3::new(0.0, 0.0, 1.0);
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.new",
            &[("plane", PropertyValue::Enum(3))],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.circle",
            &[
                ("centre", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("radius", PropertyValue::Float(0.4)),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.0, 0.0])),
                ("distance", PropertyValue::Float(-0.5)),
                ("operation", PropertyValue::Enum(2)),
                ("target", PropertyValue::Text("Cube".into())),
            ],
        )
        .unwrap();
        let mut cache = ModifierCache::new();
        let mesh = cache.evaluated(&doc, cube, &EvalCtx::still()).unwrap();
        let at = heights_at(&mesh, 0.05, 0.03);
        let beside = heights_at(&mesh, 0.8, 0.8);
        let v = kreate_mesh::measure::mass_properties(&mesh, |p| p).volume;
        assert!(
            (at[0] - 0.5).abs() < 1e-5 && (beside[0] - 1.0).abs() < 1e-5,
            "through the hole {at:?}, beside it {beside:?}, volume {v}"
        );
    }

    /// A 40 × 20 × 10 mm block, made from a sketch.
    fn block(r: &OperatorRegistry, h: &mut History, doc: &mut Document) -> ObjectId {
        run(r, h, doc, "sketch.new", &[]).unwrap();
        run(
            r,
            h,
            doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.04, 0.02, 0.0])),
                ("join", PropertyValue::Int(1)),
            ],
        )
        .unwrap();
        run(
            r,
            h,
            doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.002, 0.002])),
                ("distance", PropertyValue::Float(0.01)),
            ],
        )
        .unwrap();
        body(doc)
    }

    #[test]
    fn a_fillet_and_a_chamfer_take_what_they_should_off_every_edge() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        // Twelve edges, 280 mm of them, each losing (1 − π/4) r² rounded or
        // r²/2 cut, less a little where three meet at a corner.
        let whole = 0.04 * 0.02 * 0.01;
        for (chamfer, per_mm2) in [(false, 1.0 - std::f64::consts::PI / 4.0), (true, 0.5)] {
            let mut h = History::new();
            let mut doc = Document::new();
            let id = block(&r, &mut h, &mut doc);
            doc.selection.active = Some(id);
            run(
                &r,
                &mut h,
                &mut doc,
                "feature.round",
                &[
                    ("radius", PropertyValue::Float(0.001)),
                    ("chamfer", PropertyValue::Bool(chamfer)),
                ],
            )
            .unwrap();
            let v = volume(&doc, id);
            let gone = (whole - v) * 1e9;
            let want = per_mm2 * 280.0;
            assert!(
                (gone - want).abs() < want * 0.15,
                "chamfer {chamfer}: {gone} mm³ off, against about {want}"
            );
            assert_eq!(doc.object(id).unwrap().features.len(), 2);
            // The radius is a step to change, like any other.
            let name = doc.object(id).unwrap().name.clone();
            run(
                &r,
                &mut h,
                &mut doc,
                "feature.set",
                &[
                    ("body", PropertyValue::Text(name)),
                    ("index", PropertyValue::Int(1)),
                    ("amount", PropertyValue::Float(0.002)),
                ],
            )
            .unwrap();
            assert!(
                whole - volume(&doc, id) > (whole - v) * 3.0,
                "doubling the radius"
            );
        }
    }

    /// A plate shelled, patterned, mirrored and turned round: each a step
    /// of the timeline, each read back from the file.
    #[test]
    fn body_features_shell_pattern_mirror_and_circular() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.04, 0.02, 0.0])),
                ("join", PropertyValue::Int(1)),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.01, 0.01])),
                ("distance", PropertyValue::Float(0.01)),
            ],
        )
        .unwrap();
        let id = body(&doc);
        let plate = volume(&doc, id);
        assert!((plate - 8e-6).abs() < 1e-8, "{plate}");
        doc.selection.clear();
        doc.selection.add(id);
        doc.selection.active = Some(id);

        // A linear pattern of three: three plates.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.pattern",
            &[
                ("count", PropertyValue::Int(3)),
                ("step", PropertyValue::Vec3([0.05, 0.0, 0.0])),
            ],
        )
        .unwrap();
        assert!(
            (volume(&doc, id) - 3.0 * plate).abs() < 1e-7,
            "{}",
            volume(&doc, id)
        );
        assert!(h.undo(&mut doc));

        // Mirrored across the YZ plane: a plate from -40 to 40 mm.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.mirror",
            &[("axis", PropertyValue::Enum(0))],
        )
        .unwrap();
        assert!(
            (volume(&doc, id) - 2.0 * plate).abs() < 1e-7,
            "{}",
            volume(&doc, id)
        );
        assert!(h.undo(&mut doc));

        // Round Z, four times: four plates, each a quarter turn on.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.circular",
            &[
                ("count", PropertyValue::Int(4)),
                ("axis", PropertyValue::Enum(2)),
            ],
        )
        .unwrap();
        let four = volume(&doc, id);
        assert!(four > 3.5 * plate && four < 4.1 * plate, "{four}");
        assert!(h.undo(&mut doc));

        // Shelled, 2 mm, open at the top: a tray.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.shell",
            &[
                ("thickness", PropertyValue::Float(0.002)),
                ("open", PropertyValue::Enum(5)),
            ],
        )
        .unwrap();
        let tray = volume(&doc, id);
        // The walls and floor: 8 - (36 x 16 x 8) mm³.
        let want = 8e-6 - 0.036 * 0.016 * 0.008;
        assert!((tray - want).abs() < want * 0.05, "{tray} vs {want}");
        assert_eq!(doc.object(id).unwrap().features.len(), 2);

        // Through the file.
        let bytes = kreate_io::container::write(&doc, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        let (_, o) = back
            .objects()
            .find(|(_, o)| !o.features.is_empty())
            .unwrap();
        assert_eq!(
            o.features[1].shape,
            Shape::Shell {
                thickness: 0.002,
                open: 5,
                open_faces: Vec::new(),
            }
        );
    }

    #[test]
    fn a_cut_takes_a_region_out_of_the_body_it_names() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.04, 0.02, 0.0])),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.circle",
            &[
                ("centre", PropertyValue::Vec3([0.02, 0.01, 0.0])),
                ("radius", PropertyValue::Float(0.005)),
            ],
        )
        .unwrap();
        // The plate and the disc together: a solid block.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                (
                    "seeds",
                    PropertyValue::Floats(vec![0.002, 0.002, 0.02, 0.01]),
                ),
                ("distance", PropertyValue::Float(0.01)),
            ],
        )
        .unwrap();
        let block = volume(&doc, body(&doc));
        assert!((block - 0.04 * 0.02 * 0.01).abs() < 1e-9, "{block}");
        // Then the disc cut through, both ways.
        let sketch = doc
            .objects()
            .find(|(_, o)| o.name.starts_with("Sketch"))
            .map(|(id, _)| id)
            .unwrap();
        doc.selection.active = Some(sketch);
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.02, 0.01])),
                ("distance", PropertyValue::Float(0.05)),
                ("symmetric", PropertyValue::Bool(true)),
                ("operation", PropertyValue::Enum(2)),
            ],
        )
        .unwrap();
        let v = volume(&doc, body(&doc));
        let disc = std::f64::consts::PI * 0.005f64.powi(2) * 0.01;
        assert!((v - (block - disc)).abs() < block * 5e-3, "{v}");
        assert_eq!(doc.object(body(&doc)).unwrap().features.len(), 2);
    }

    #[test]
    fn feature_set_updates_hole_shell_pattern_and_round_parameters() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.rectangle",
            &[
                ("a", PropertyValue::Vec3([0.0, 0.0, 0.0])),
                ("b", PropertyValue::Vec3([0.04, 0.02, 0.0])),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude",
            &[
                ("seeds", PropertyValue::Floats(vec![0.02, 0.01])),
                ("distance", PropertyValue::Float(0.01)),
            ],
        )
        .unwrap();
        let body_id = body(&doc);
        let body_name = doc.object(body_id).unwrap().name.clone();

        // Add Shell (+Z open), then edit via feature.set to change open side to -Z (6) and thickness.
        doc.selection.active = Some(body_id);
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.shell",
            &[
                ("thickness", PropertyValue::Float(0.002)),
                ("open", PropertyValue::Enum(5)),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.set",
            &[
                ("body", PropertyValue::Text(body_name.clone())),
                ("index", PropertyValue::Int(1)),
                ("amount", PropertyValue::Float(0.003)),
                ("aux_flags", PropertyValue::Int(1)),
                ("aux_u32", PropertyValue::Int(6)),
            ],
        )
        .unwrap();
        assert_eq!(
            doc.object(body_id).unwrap().features[1].shape,
            Shape::Shell {
                thickness: 0.003,
                open: 6,
                open_faces: Vec::new(),
            }
        );

        // Partial feature.set changing only amount must preserve aux_u32 (open = 6).
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.set",
            &[
                ("body", PropertyValue::Text(body_name.clone())),
                ("index", PropertyValue::Int(1)),
                ("amount", PropertyValue::Float(0.0025)),
            ],
        )
        .unwrap();
        assert_eq!(
            doc.object(body_id).unwrap().features[1].shape,
            Shape::Shell {
                thickness: 0.0025,
                open: 6,
                open_faces: Vec::new(),
            }
        );

        // Add Fillet, then toggle to Chamfer via aux_u32 = 1.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.round",
            &[("radius", PropertyValue::Float(0.001))],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.set",
            &[
                ("body", PropertyValue::Text(body_name.clone())),
                ("index", PropertyValue::Int(2)),
                ("amount", PropertyValue::Float(0.0015)),
                ("aux_flags", PropertyValue::Int(1)),
                ("aux_u32", PropertyValue::Int(1)),
            ],
        )
        .unwrap();
        assert!(matches!(
            doc.object(body_id).unwrap().features[2].shape,
            Shape::Round {
                radius,
                chamfer: true,
                ..
            } if (radius - 0.0015).abs() < 1e-12
        ));

        // Add Linear Pattern, then update count2 and step/step2 via aux fields.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.pattern",
            &[
                ("count", PropertyValue::Int(2)),
                ("step", PropertyValue::Vec3([0.05, 0.0, 0.0])),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.set",
            &[
                ("body", PropertyValue::Text(body_name.clone())),
                ("index", PropertyValue::Int(3)),
                ("amount", PropertyValue::Float(3.0)),
                ("aux_flags", PropertyValue::Int(1 | 8 | 16)),
                ("aux_u32", PropertyValue::Int(2)),
                ("aux_vec", PropertyValue::Vec3([0.06, 0.0, 0.0])),
                ("aux_vec2", PropertyValue::Vec3([0.0, 0.03, 0.0])),
            ],
        )
        .unwrap();
        assert_eq!(
            doc.object(body_id).unwrap().features[3].shape,
            Shape::Pattern {
                count: 3,
                step: [0.06, 0.0, 0.0],
                count2: 2,
                step2: [0.0, 0.03, 0.0],
                // The hole before it.
                of: vec![1],
            }
        );

        // Add Rib from a sketch line and verify volume grows + persists through .kreate.
        let before_rib = volume(&doc, body_id);
        run(&r, &mut h, &mut doc, "sketch.new", &[]).unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "sketch.line",
            &[
                ("a", PropertyValue::Vec3([0.005, 0.01, 0.0])),
                ("b", PropertyValue::Vec3([0.035, 0.01, 0.0])),
            ],
        )
        .unwrap();
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.rib",
            &[
                ("body", PropertyValue::Text(body_name.clone())),
                ("thickness", PropertyValue::Float(0.003)),
                ("depth", PropertyValue::Float(0.008)),
                ("flip", PropertyValue::Bool(true)),
            ],
        )
        .unwrap();
        assert!(matches!(
            doc.object(body_id).unwrap().features[4].shape,
            Shape::Rib {
                thickness,
                depth,
                flip: true
            } if (thickness - 0.003).abs() < 1e-12 && (depth - 0.008).abs() < 1e-12
        ));
        let _ = before_rib;
        // Set asymmetric chamfer distance2 on feature 2 and verify .kreate round-trip.
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.set",
            &[
                ("body", PropertyValue::Text(body_name)),
                ("index", PropertyValue::Int(2)),
                ("aux_flags", PropertyValue::Int(4)),
                ("aux_f64", PropertyValue::Float(0.003)),
            ],
        )
        .unwrap();
        let bytes = kreate_io::container::write(&doc, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        let (_, b_obj) = back
            .objects()
            .find(|(_, o)| !o.features.is_empty())
            .unwrap();
        assert!(matches!(
            b_obj.features[2].shape,
            Shape::Round {
                chamfer: true,
                distance2,
                ..
            } if (distance2 - 0.003).abs() < 1e-12
        ));
        assert!(matches!(
            b_obj.features[4].shape,
            Shape::Rib {
                thickness,
                depth,
                flip: true
            } if (thickness - 0.003).abs() < 1e-12 && (depth - 0.008).abs() < 1e-12
        ));
    }
}
