//! Curve objects: adding one, shaping how it is shown, and its points.
//! See `kreate_scene::curve`.
//!
//! The curve is on the active object, which is what every operator here
//! acts on; one that is not a curve object is said so.

use kreate_math::DVec3;
use kreate_scene::curve::{Curve, CurvePoint, Front, Spline, SplineKind};
use kreate_scene::document::{Object, ObjectData, ObjectId};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddCurve>();
    registry.register::<Set>();
    registry.register::<PointAdd>();
    registry.register::<PointSet>();
    registry.register::<PointRemove>();
    registry.register::<SplineSet>();
    registry.register::<ToMesh>();
    registry.register::<FollowPath>();
    registry.register::<FollowPathSet>();
    registry.register::<FollowPathClear>();
    registry.register::<Path3d>();
}

/// The active object, when it is a curve object.
pub fn active_curve(doc: &Document) -> Option<ObjectId> {
    let id = doc.selection.active?;
    doc.object(id)?.curve.as_ref()?;
    Some(id)
}

fn need_curve(doc: &Document) -> Result<ObjectId, OpError> {
    active_curve(doc).ok_or_else(|| OpError::Failed("the active object is not a curve".into()))
}

fn curve_mut<'a>(doc: &'a mut DocMut<'_>, id: ObjectId) -> &'a mut Curve {
    doc.document_mut()
        .object_mut(id)
        .and_then(|o| o.curve.as_mut())
        .expect("checked to be a curve")
}

/// The shapes `object.add_curve` starts from.
pub const CURVE_SHAPES: [&str; 4] = ["bezier", "circle", "path", "nurbs"];

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddCurveParams {
    /// A Bézier arc, a Bézier circle, a straight polyline path, or a NURBS
    /// run.
    #[param(variants("bezier", "circle", "path", "nurbs"))]
    pub shape: u32,
    /// How big: a circle's radius, the others' length.
    #[param(min = 0.001, soft_max = 10.0, unit = "length")]
    pub size: f64,
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// A run through points of its own: x0, y0, z0, x1, … from `location`.
    /// Smooth through them, straight between them for a path; a NURBS run is
    /// only drawn towards them.
    #[param(unit = "length")]
    pub points: Vec<f64>,
    /// With `points`: back to the first one from the last.
    pub closed: bool,
}

impl Default for AddCurveParams {
    fn default() -> Self {
        Self {
            shape: 0,
            size: 1.0,
            location: [0.0; 3],
            points: Vec::new(),
            closed: false,
        }
    }
}

/// The curve through `points`, of the kind `shape` says.
fn through(shape: u32, points: &[f64], closed: bool) -> Result<(&'static str, Curve), OpError> {
    if points.len() < 6 || !points.len().is_multiple_of(3) {
        return Err(OpError::Failed(
            "points wants x, y, z triples: at least two points".into(),
        ));
    }
    let points: Vec<DVec3> = points.chunks(3).map(DVec3::from_slice).collect();
    if closed && points.len() < 3 {
        return Err(OpError::Failed(
            "a closed curve wants three points or more".into(),
        ));
    }
    Ok(match shape {
        0 => ("BezierCurve", Curve::bezier_through(&points, closed)),
        1 => {
            return Err(OpError::Failed(
                "a circle has a size and no points: shape=\"bezier\", closed=True goes round \
                 through points"
                    .into(),
            ))
        }
        2 => ("Path", Curve::poly(&points, closed)),
        _ => {
            let mut curve = Curve::poly(&points, closed);
            curve.splines[0].kind = SplineKind::Nurbs;
            ("NurbsCurve", curve)
        }
    })
}

/// Adds a curve object.
pub struct AddCurve;

impl Operator for AddCurve {
    type Params = AddCurveParams;
    fn id() -> &'static str {
        "object.add_curve"
    }
    fn label() -> &'static str {
        "Add Curve"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let s = params.size;
        if !(s > 0.0 && s.is_finite()) {
            return Err(OpError::Failed("a curve needs a size".into()));
        }
        let (name, curve) = match params.shape {
            shape if !params.points.is_empty() => through(shape, &params.points, params.closed)?,
            1 => ("Circle", Curve::circle(s)),
            2 => (
                "Path",
                Curve::poly(
                    &[
                        DVec3::new(-s, 0.0, 0.0),
                        DVec3::new(-s * 0.5, 0.0, 0.0),
                        DVec3::ZERO,
                        DVec3::new(s * 0.5, 0.0, 0.0),
                        DVec3::new(s, 0.0, 0.0),
                    ],
                    false,
                ),
            ),
            3 => {
                let mut c = Curve::poly(
                    &[
                        DVec3::new(-s, 0.0, 0.0),
                        DVec3::new(-s * 0.5, s * 0.5, 0.0),
                        DVec3::new(s * 0.5, -s * 0.5, 0.0),
                        DVec3::new(s, 0.0, 0.0),
                    ],
                    false,
                );
                c.splines[0].kind = SplineKind::Nurbs;
                ("NurbsCurve", c)
            }
            _ => {
                // Blender's Bézier: two points, an S through them.
                let pts = vec![
                    CurvePoint {
                        position: DVec3::new(-s, 0.0, 0.0),
                        left: DVec3::new(-s * 1.5, -s * 0.5, 0.0),
                        right: DVec3::new(-s * 0.5, s * 0.5, 0.0),
                        radius: 1.0,
                        tilt: 0.0,
                    },
                    CurvePoint {
                        position: DVec3::new(s, 0.0, 0.0),
                        left: DVec3::new(s * 0.5, -s * 0.5, 0.0),
                        right: DVec3::new(s * 1.5, s * 0.5, 0.0),
                        radius: 1.0,
                        tilt: 0.0,
                    },
                ];
                (
                    "BezierCurve",
                    Curve {
                        splines: vec![Spline::new(SplineKind::Bezier, pts, false)],
                        ..Default::default()
                    },
                )
            }
        };
        let d = doc.document_mut();
        let mesh = d.add_mesh(curve.to_mesh());
        let name = d.unique_object_name(name);
        let mut object = Object::new(name, ObjectData::Mesh(mesh));
        object.transform.translation = DVec3::from_array(params.location);
        object.curve = Some(curve);
        let id = d.add_object(object);
        d.selection.clear();
        d.selection.add(id);
        d.selection.active = Some(id);
        Ok(OpResult::Finished)
    }
}

/// The settings `curve.set` takes, as a curve has them now: what the panel
/// starts from, so an edit of one leaves the rest alone.
pub fn curve_params(curve: &Curve) -> SetParams {
    SetParams {
        resolution: curve.resolution,
        bevel_depth: curve.bevel_depth,
        bevel_resolution: curve.bevel_resolution,
        extrude: curve.extrude,
        fill_caps: curve.fill_caps,
        fill: curve.fill,
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetParams {
    /// Steps a segment when the curve is sampled.
    #[param(min = 1, max = 64, unit = "count")]
    pub resolution: u32,
    /// A round profile of this radius swept along the curve; 0 is a wire.
    #[param(min = 0.0, soft_max = 1.0, unit = "length")]
    pub bevel_depth: f64,
    /// Segments round the bevel.
    #[param(min = 3, max = 256, unit = "count")]
    pub bevel_resolution: u32,
    /// A ribbon this wide across the curve; with a bevel, a rounded slab.
    #[param(min = 0.0, soft_max = 1.0, unit = "length")]
    pub extrude: f64,
    /// A tube's ends closed.
    pub fill_caps: bool,
    /// A closed curve's inside filled — a face, or a slab when extruded.
    pub fill: bool,
}

impl Default for SetParams {
    fn default() -> Self {
        curve_params(&Curve::default())
    }
}

/// Sets how the active curve is shown.
pub struct Set;

impl Operator for Set {
    type Params = SetParams;
    fn id() -> &'static str {
        "curve.set"
    }
    fn label() -> &'static str {
        "Curve Settings"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_curve(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let id = active_curve(doc)?;
        doc.object(id)?.curve.as_ref().map(curve_params)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = need_curve(doc.document())?;
        let c = curve_mut(doc, id);
        c.resolution = params.resolution.clamp(1, 64);
        c.bevel_depth = params.bevel_depth.max(0.0);
        c.bevel_resolution = params.bevel_resolution.clamp(3, 256);
        c.extrude = params.extrude.max(0.0);
        c.fill_caps = params.fill_caps;
        c.fill = params.fill;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct PointAddParams {
    /// Which spline; a new one past the last.
    pub spline: u32,
    /// Where, in the object's space.
    #[param(unit = "length")]
    pub position: [f64; 3],
    /// After this point; past the end, at the end.
    pub after: u32,
}

impl Default for PointAddParams {
    fn default() -> Self {
        Self {
            spline: 0,
            position: [0.0; 3],
            after: u32::MAX,
        }
    }
}

/// Adds a point to a spline of the active curve, its handles continuing
/// the run.
pub struct PointAdd;

impl Operator for PointAdd {
    type Params = PointAddParams;
    fn id() -> &'static str {
        "curve.point_add"
    }
    fn label() -> &'static str {
        "Add Curve Point"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_curve(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = need_curve(doc.document())?;
        let position = DVec3::from_array(params.position);
        if !position.is_finite() {
            return Err(OpError::Failed("a point needs a place".into()));
        }
        let c = curve_mut(doc, id);
        let s = params.spline as usize;
        if s >= c.splines.len() {
            c.splines.push(Spline::new(
                SplineKind::Bezier,
                vec![CurvePoint::at(position)],
                false,
            ));
            return Ok(OpResult::Finished);
        }
        let spline = &mut c.splines[s];
        let at = (params.after as usize)
            .saturating_add(1)
            .min(spline.points.len());
        // Handles a third of the way back towards the point before it.
        let tangent = at
            .checked_sub(1)
            .and_then(|i| spline.points.get(i))
            .map(|p| (position - p.position) / 3.0)
            .unwrap_or(DVec3::ZERO);
        spline
            .points
            .insert(at, CurvePoint::with_handles(position, tangent));
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct PointSetParams {
    pub spline: u32,
    pub index: u32,
    #[param(unit = "length")]
    pub position: [f64; 3],
    /// The handles, as positions in the object's space.
    #[param(unit = "length")]
    pub left: [f64; 3],
    #[param(unit = "length")]
    pub right: [f64; 3],
    #[param(min = 0.0, soft_max = 10.0)]
    pub radius: f64,
    #[param(unit = "angle")]
    pub tilt: f64,
}

impl Default for PointSetParams {
    fn default() -> Self {
        Self {
            spline: 0,
            index: 0,
            position: [0.0; 3],
            left: [0.0; 3],
            right: [0.0; 3],
            radius: 1.0,
            tilt: 0.0,
        }
    }
}

/// The parameters that leave a point as it is.
pub fn point_params(spline: u32, index: u32, p: &CurvePoint) -> PointSetParams {
    PointSetParams {
        spline,
        index,
        position: p.position.to_array(),
        left: p.left.to_array(),
        right: p.right.to_array(),
        radius: p.radius,
        tilt: p.tilt,
    }
}

/// Sets a point of the active curve: where it and its handles are.
pub struct PointSet;

impl Operator for PointSet {
    type Params = PointSetParams;
    fn id() -> &'static str {
        "curve.point_set"
    }
    fn label() -> &'static str {
        "Set Curve Point"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_curve(doc).is_some()
    }
    /// The point as it is, its handles carried along when only the point is
    /// moved: left where they were they would bend the curve at it.
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let at = |name: &str| given.get(name).and_then(|v| v.as_int()).unwrap_or(0) as u32;
        let (spline, index) = (at("spline"), at("index"));
        let curve = doc.object(active_curve(doc)?)?.curve.as_ref()?;
        let mut point = *curve
            .splines
            .get(spline as usize)?
            .points
            .get(index as usize)?;
        if let Some(to) = given.get("position").and_then(|v| v.as_vec3()) {
            point.translate(DVec3::from_array(to) - point.position);
        }
        Some(point_params(spline, index, &point))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = need_curve(doc.document())?;
        let c = curve_mut(doc, id);
        let point = c
            .splines
            .get_mut(params.spline as usize)
            .and_then(|s| s.points.get_mut(params.index as usize))
            .ok_or_else(|| OpError::Failed("no such point".into()))?;
        let v = |a: [f64; 3]| DVec3::from_array(a);
        if !(v(params.position).is_finite()
            && v(params.left).is_finite()
            && v(params.right).is_finite())
        {
            return Err(OpError::Failed("a point needs a place".into()));
        }
        point.position = v(params.position);
        point.left = v(params.left);
        point.right = v(params.right);
        point.radius = params.radius.max(0.0);
        point.tilt = params.tilt;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct PointRemoveParams {
    pub spline: u32,
    pub index: u32,
}

/// Takes a point out of the active curve; a spline left with none goes.
pub struct PointRemove;

impl Operator for PointRemove {
    type Params = PointRemoveParams;
    fn id() -> &'static str {
        "curve.point_remove"
    }
    fn label() -> &'static str {
        "Remove Curve Point"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_curve(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = need_curve(doc.document())?;
        let c = curve_mut(doc, id);
        let s = params.spline as usize;
        let Some(spline) = c.splines.get_mut(s) else {
            return Err(OpError::Failed("no such spline".into()));
        };
        if params.index as usize >= spline.points.len() {
            return Err(OpError::Failed("no such point".into()));
        }
        spline.points.remove(params.index as usize);
        if spline.points.is_empty() {
            c.splines.remove(s);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SplineSetParams {
    pub spline: u32,
    #[param(variants("bezier", "poly", "nurbs"))]
    pub kind: u32,
    pub closed: bool,
}

/// Sets a spline's kind and whether it closes.
pub struct SplineSet;

impl Operator for SplineSet {
    type Params = SplineSetParams;
    fn id() -> &'static str {
        "curve.spline_set"
    }
    fn label() -> &'static str {
        "Set Spline"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_curve(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let spline = given.get("spline").and_then(|v| v.as_int()).unwrap_or(0) as u32;
        let curve = doc.object(active_curve(doc)?)?.curve.as_ref()?;
        let s = curve.splines.get(spline as usize)?;
        Some(SplineSetParams {
            spline,
            kind: SplineKind::ALL.iter().position(|k| *k == s.kind)? as u32,
            closed: s.closed,
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = need_curve(doc.document())?;
        let c = curve_mut(doc, id);
        let spline = c
            .splines
            .get_mut(params.spline as usize)
            .ok_or_else(|| OpError::Failed("no such spline".into()))?;
        let kind = SplineKind::ALL
            .get(params.kind as usize)
            .copied()
            .unwrap_or(SplineKind::Bezier);
        // Into Bézier from a kind without handles: handles laid along the
        // run, so the curve keeps its shape rather than turning to corners.
        if kind == SplineKind::Bezier && spline.kind != SplineKind::Bezier {
            let n = spline.points.len();
            let positions: Vec<DVec3> = spline.points.iter().map(|p| p.position).collect();
            for (i, p) in spline.points.iter_mut().enumerate() {
                let before = if i > 0 {
                    positions[i - 1]
                } else if spline.closed && n > 1 {
                    positions[n - 1]
                } else {
                    positions[i]
                };
                let after = if i + 1 < n {
                    positions[i + 1]
                } else if spline.closed && n > 1 {
                    positions[0]
                } else {
                    positions[i]
                };
                let tangent = (after - before) / 6.0;
                p.left = p.position - tangent;
                p.right = p.position + tangent;
            }
        }
        spline.kind = kind;
        spline.closed = params.closed;
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ToMeshParams {}

/// Makes the active curve object a plain mesh of what it shows: the curve
/// is let go.
pub struct ToMesh;

impl Operator for ToMesh {
    type Params = ToMeshParams;
    fn id() -> &'static str {
        "curve.to_mesh"
    }
    fn label() -> &'static str {
        "Convert Curve to Mesh"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_curve(doc).is_some()
    }
    fn execute(
        _params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = need_curve(doc.document())?;
        let d = doc.document();
        let o = d.object(id).expect("checked");
        let curve = o.curve.clone().expect("checked");
        let mesh = curve.to_mesh();
        if mesh.num_faces() == 0 {
            return Err(OpError::Failed(
                "a wire makes no mesh: give the curve a bevel, an extrude or a fill first".into(),
            ));
        }
        let mesh_id = o.mesh().expect("a curve object is a mesh object");
        let d = doc.document_mut();
        *d.mesh_mut(mesh_id).expect("the curve's mesh") = mesh;
        d.object_mut(id).expect("checked").curve = None;
        Ok(OpResult::Finished)
    }
}

// --- following a curve -------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct FollowPathParams {
    /// The curve object, by name; empty for the active object, which the
    /// other selected objects then follow — Blender's Ctrl+P ▸ Follow Path.
    pub curve: String,
    /// The frame the run starts on.
    pub start: f64,
    /// How many frames the whole curve takes.
    #[param(min = 1.0, soft_max = 1000.0)]
    pub frames: f64,
    /// Where along the curve to begin, as a fraction.
    #[param(min = -1.0, max = 1.0)]
    pub offset: f64,
    /// Turned to face along the curve.
    pub follow: bool,
    /// Round again past the end.
    pub cyclic: bool,
    /// Which of its own axes goes forward: -y for a model whose front the
    /// front view shows, z for one that points up.
    #[param(variants("y", "-y", "x", "-x", "z", "-z"))]
    pub forward: u32,
}

fn front_of(forward: u32) -> Front {
    let all = Front::ALL;
    all.get(forward as usize).copied().unwrap_or_default()
}

fn forward_of(front: Front) -> u32 {
    let at = Front::ALL.iter().position(|f| *f == front);
    at.unwrap_or_default() as u32
}

impl Default for FollowPathParams {
    fn default() -> Self {
        let d = kreate_scene::curve::FollowPath::default();
        Self {
            curve: String::new(),
            start: d.start,
            frames: d.frames,
            offset: d.offset,
            follow: d.follow,
            cyclic: d.cyclic,
            forward: forward_of(d.front),
        }
    }
}

/// The settings as a follower has them: what the panel starts from.
pub fn follow_params(doc: &Document, path: &kreate_scene::curve::FollowPath) -> FollowPathParams {
    FollowPathParams {
        curve: doc
            .object_by_uid(path.curve)
            .and_then(|id| doc.object(id))
            .map(|o| o.name.clone())
            .unwrap_or_default(),
        start: path.start,
        frames: path.frames,
        offset: path.offset,
        follow: path.follow,
        cyclic: path.cyclic,
        forward: forward_of(path.front),
    }
}

fn path_from(
    params: &FollowPathParams,
    curve: kreate_scene::Uid,
) -> kreate_scene::curve::FollowPath {
    kreate_scene::curve::FollowPath {
        curve,
        start: params.start,
        frames: params.frames.max(1.0),
        offset: params.offset,
        follow: params.follow,
        cyclic: params.cyclic,
        front: front_of(params.forward),
    }
}

/// Sets the selected objects to follow a curve as the clock runs.
pub struct FollowPath;

impl Operator for FollowPath {
    type Params = FollowPathParams;
    fn id() -> &'static str {
        "object.follow_path"
    }
    fn label() -> &'static str {
        "Follow Path"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let name = params.curve.trim();
        let curve = if name.is_empty() {
            active_curve(d).ok_or_else(|| {
                OpError::Failed(
                    "make the curve the active object, with the followers selected".into(),
                )
            })?
        } else {
            d.objects()
                .find(|(_, o)| o.name == name && o.curve.is_some())
                .map(|(id, _)| id)
                .ok_or_else(|| OpError::Failed(format!("no curve object called {name:?}")))?
        };
        let followers: Vec<ObjectId> = d
            .selection
            .objects
            .iter()
            .copied()
            .filter(|id| *id != curve)
            .collect();
        if followers.is_empty() {
            return Err(OpError::Failed("select what is to follow the curve".into()));
        }
        let uid = d.object_uid(curve).expect("an object");
        let path = path_from(params, uid);
        let d = doc.document_mut();
        for id in followers {
            if let Some(o) = d.object_mut(id) {
                o.path = Some(path.clone());
            }
        }
        d.follow_paths();
        Ok(OpResult::Finished)
    }
}

/// Changes how the active object follows its curve.
pub struct FollowPathSet;

impl Operator for FollowPathSet {
    type Params = FollowPathParams;
    fn id() -> &'static str {
        "object.follow_path_set"
    }
    fn label() -> &'static str {
        "Follow Path Settings"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection
            .active
            .and_then(|id| doc.object(id))
            .is_some_and(|o| o.path.is_some())
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let o = doc.object(doc.selection.active?)?;
        o.path.as_ref().map(|p| follow_params(doc, p))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let id = d
            .selection
            .active
            .filter(|id| d.object(*id).is_some_and(|o| o.path.is_some()))
            .ok_or_else(|| OpError::Failed("the active object follows no curve".into()))?;
        let current = d.object(id).and_then(|o| o.path.clone()).expect("checked");
        let name = params.curve.trim();
        let curve = if name.is_empty() {
            current.curve
        } else {
            d.objects()
                .find(|(_, o)| o.name == name && o.curve.is_some())
                .and_then(|(c, _)| d.object_uid(c))
                .ok_or_else(|| OpError::Failed(format!("no curve object called {name:?}")))?
        };
        let path = path_from(params, curve);
        let d = doc.document_mut();
        d.object_mut(id).expect("checked").path = Some(path);
        d.follow_paths();
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct FollowPathClearParams {}

/// Stops the selected objects following their curves, where they are.
pub struct FollowPathClear;

impl Operator for FollowPathClear {
    type Params = FollowPathClearParams;
    fn id() -> &'static str {
        "object.follow_path_clear"
    }
    fn label() -> &'static str {
        "Clear Follow Path"
    }
    fn execute(
        _params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let ids: Vec<ObjectId> = doc.document().selection.objects.clone();
        let d = doc.document_mut();
        let mut cleared = 0;
        for id in ids {
            if let Some(o) = d.object_mut(id) {
                if o.path.take().is_some() {
                    cleared += 1;
                }
            }
        }
        Ok(if cleared > 0 {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

// --- 3D sketch ----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct Path3dParams {
    /// The points clicked, in the world, three numbers each.
    #[param(unit = "length")]
    pub points: Vec<f64>,
    /// Straight lines from point to point, or a smooth spline through them.
    #[param(variants("lines", "spline"))]
    pub shape: u32,
    /// Lines only: each corner rounded to this radius — a bent pipe or
    /// rod; 0 keeps the corners sharp.
    #[param(min = 0.0, soft_max = 0.1, unit = "length")]
    pub bend: f64,
    /// Back to the first point at the end.
    pub closed: bool,
}

impl Default for Path3dParams {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            shape: 0,
            bend: 0.0,
            closed: false,
        }
    }
}

/// A path drawn in space, point by point: a curve object a sweep follows,
/// or shown as a pipe by its bevel. Fusion's 3D sketch lines and splines,
/// with a bend radius at the corners as a pipe route has.
pub struct Path3d;

impl Operator for Path3d {
    type Params = Path3dParams;
    fn id() -> &'static str {
        "curve.path3d"
    }
    fn label() -> &'static str {
        "3D Path"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let mut points: Vec<DVec3> = params
            .points
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| DVec3::new(c[0], c[1], c[2]))
            .collect();
        points.dedup_by(|a, b| a.distance(*b) < 1e-9);
        if params.closed && points.len() > 2 && points[0].distance(points[points.len() - 1]) < 1e-9
        {
            points.pop();
        }
        if points.len() < 2 || points.iter().any(|p| !p.is_finite()) {
            return Err(OpError::Failed("a path needs two points apart".into()));
        }
        let closed = params.closed && points.len() > 2;
        let origin = points[0];
        let local: Vec<DVec3> = points.iter().map(|p| *p - origin).collect();
        let curve = match params.shape {
            1 => Curve::bezier_through(&local, closed),
            _ if params.bend > 0.0 && params.bend.is_finite() => bent(&local, params.bend, closed),
            _ => Curve::poly(&local, closed),
        };
        let d = doc.document_mut();
        let mesh = d.add_mesh(curve.to_mesh());
        let name = d.unique_object_name("Path3D");
        let mut object = Object::new(name, ObjectData::Mesh(mesh));
        object.transform.translation = origin;
        object.curve = Some(curve);
        let id = d.add_object(object);
        d.selection.clear();
        d.selection.add(id);
        d.selection.active = Some(id);
        Ok(OpResult::Finished)
    }
}

/// Straight runs through `points` with each corner rounded to `radius` — a
/// circular arc tangent to both runs, as a Bézier — the radius cut down
/// where the runs are too short for it.
pub fn bent(points: &[DVec3], radius: f64, closed: bool) -> Curve {
    let n = points.len();
    // Each corner's arc: where it leaves the run in, where it joins the run
    // out, and its handle length. `None` for an end or a straight corner.
    let corner = |i: usize| -> Option<(DVec3, DVec3, DVec3, DVec3, f64)> {
        if !closed && (i == 0 || i + 1 == n) {
            return None;
        }
        let p = points[i];
        let prev = points[(i + n - 1) % n];
        let next = points[(i + 1) % n];
        let (d1, d2) = (
            (p - prev).normalize_or_zero(),
            (next - p).normalize_or_zero(),
        );
        let turn = d1.angle_between(d2);
        if turn.is_nan() || turn <= 1e-6 || turn > std::f64::consts::PI - 1e-6 {
            return None;
        }
        // Each run gives a corner no more than half of itself.
        let room = (p.distance(prev) * 0.5).min(p.distance(next) * 0.5);
        let back = (radius * (turn * 0.5).tan()).min(room);
        let r = back / (turn * 0.5).tan();
        let handle = 4.0 / 3.0 * (turn * 0.25).tan() * r;
        Some((p - d1 * back, p + d2 * back, d1, d2, handle))
    };
    // The points in order, each with the neighbour its straight handles
    // point at, filled in once all are known.
    let mut out: Vec<CurvePoint> = Vec::new();
    // Whether a point's left/right handle is straight (along the run).
    let mut straight: Vec<(bool, bool)> = Vec::new();
    for (i, point) in points.iter().enumerate() {
        match corner(i) {
            Some((a, b, d1, d2, h)) => {
                out.push(CurvePoint {
                    position: a,
                    left: a,
                    right: a + d1 * h,
                    radius: 1.0,
                    tilt: 0.0,
                });
                straight.push((true, false));
                out.push(CurvePoint {
                    position: b,
                    left: b - d2 * h,
                    right: b,
                    radius: 1.0,
                    tilt: 0.0,
                });
                straight.push((false, true));
            }
            None => {
                out.push(CurvePoint::at(*point));
                straight.push((true, true));
            }
        }
    }
    // Straight handles a third of the way along their run, so each run is
    // a straight Bézier segment.
    let m = out.len();
    for i in 0..m {
        let (l, r) = straight[i];
        let p = out[i].position;
        if l && (closed || i > 0) {
            let prev = out[(i + m - 1) % m].position;
            out[i].left = p + (prev - p) / 3.0;
        }
        if r && (closed || i + 1 < m) {
            let next = out[(i + 1) % m].position;
            out[i].right = p + (next - p) / 3.0;
        }
    }
    Curve {
        splines: vec![Spline::new(SplineKind::Bezier, out, closed)],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::{OperatorRegistry, PropertyMap, PropertyValue};

    fn bench() -> (OperatorRegistry, History, Document) {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        (r, History::new(), Document::new())
    }

    fn run(
        (r, h, doc): &mut (OperatorRegistry, History, Document),
        id: &str,
        pairs: &[(&'static str, PropertyValue)],
    ) -> Result<OpResult, OpError> {
        let mut p = PropertyMap::new();
        for (k, v) in pairs {
            p.set(k, v.clone());
        }
        h.dispatch(r, doc, &Context { mode: Mode::Object }, id, &p)
    }

    #[test]
    fn a_circle_is_added_bevelled_and_made_a_mesh() {
        let mut b = bench();
        run(
            &mut b,
            "object.add_curve",
            &[("shape", PropertyValue::Enum(1))],
        )
        .unwrap();
        let id = active_curve(&b.2).expect("a curve object");
        assert_eq!(b.2.object(id).unwrap().name, "Circle");
        assert!(b.2.object(id).unwrap().curve.as_ref().unwrap().is_wire());
        // Settings from the curve, one changed: the rest as they were.
        let mut p = kreate_reflect::OpParams::to_map(&curve_params(
            b.2.object(id).unwrap().curve.as_ref().unwrap(),
        ));
        p.set("bevel_depth", PropertyValue::Float(0.1));
        b.1.dispatch(
            &b.0,
            &mut b.2,
            &Context { mode: Mode::Object },
            "curve.set",
            &p,
        )
        .unwrap();
        let c = b.2.object(id).unwrap().curve.as_ref().unwrap();
        assert_eq!(c.bevel_depth, 0.1);
        assert_eq!(c.resolution, 12, "left alone");
        // A mesh now, and no curve.
        run(&mut b, "curve.to_mesh", &[]).unwrap();
        let o = b.2.object(id).unwrap();
        assert!(o.curve.is_none());
        assert!(b.2.mesh(o.mesh().unwrap()).unwrap().num_faces() > 0);
        // And one step each, undone in turn.
        assert!(b.1.undo(&mut b.2));
        assert!(b.2.object(id).unwrap().curve.is_some());
    }

    #[test]
    fn points_are_added_moved_and_removed() {
        let mut b = bench();
        run(
            &mut b,
            "object.add_curve",
            &[("shape", PropertyValue::Enum(2))],
        )
        .unwrap();
        let id = active_curve(&b.2).unwrap();
        let count = |d: &Document| {
            d.object(id).unwrap().curve.as_ref().unwrap().splines[0]
                .points
                .len()
        };
        assert_eq!(count(&b.2), 5);
        run(
            &mut b,
            "curve.point_add",
            &[("position", PropertyValue::Vec3([2.0, 1.0, 0.0]))],
        )
        .unwrap();
        assert_eq!(count(&b.2), 6);
        run(
            &mut b,
            "curve.point_set",
            &[
                ("index", PropertyValue::Int(5)),
                ("position", PropertyValue::Vec3([2.0, 2.0, 0.0])),
                ("left", PropertyValue::Vec3([1.5, 2.0, 0.0])),
                ("right", PropertyValue::Vec3([2.5, 2.0, 0.0])),
            ],
        )
        .unwrap();
        let p = b.2.object(id).unwrap().curve.as_ref().unwrap().splines[0].points[5];
        assert_eq!(p.position, DVec3::new(2.0, 2.0, 0.0));
        run(
            &mut b,
            "curve.point_remove",
            &[("index", PropertyValue::Int(0))],
        )
        .unwrap();
        assert_eq!(count(&b.2), 5);
        assert!(run(
            &mut b,
            "curve.point_remove",
            &[("index", PropertyValue::Int(99))]
        )
        .is_err());
    }

    #[test]
    fn a_path_made_bezier_keeps_its_shape_and_can_close() {
        let mut b = bench();
        run(
            &mut b,
            "object.add_curve",
            &[("shape", PropertyValue::Enum(2))],
        )
        .unwrap();
        let id = active_curve(&b.2).unwrap();
        run(
            &mut b,
            "curve.spline_set",
            &[
                ("kind", PropertyValue::Enum(0)),
                ("closed", PropertyValue::Bool(true)),
            ],
        )
        .unwrap();
        let s = &b.2.object(id).unwrap().curve.as_ref().unwrap().splines[0];
        assert_eq!(s.kind, SplineKind::Bezier);
        assert!(s.closed);
        assert!(
            s.points.iter().all(|p| p.left != p.position),
            "handles laid out"
        );
    }

    #[test]
    fn a_curve_object_is_evaluated_as_its_curve() {
        let mut b = bench();
        run(
            &mut b,
            "object.add_curve",
            &[("shape", PropertyValue::Enum(1))],
        )
        .unwrap();
        let id = active_curve(&b.2).unwrap();
        let mut p = PropertyMap::new();
        p.set("bevel_depth", PropertyValue::Float(0.2));
        p.set("resolution", PropertyValue::Int(12));
        p.set("bevel_resolution", PropertyValue::Int(8));
        p.set("fill_caps", PropertyValue::Bool(true));
        b.1.dispatch(
            &b.0,
            &mut b.2,
            &Context { mode: Mode::Object },
            "curve.set",
            &p,
        )
        .unwrap();
        let mut cache = kreate_scene::ModifierCache::new();
        let ctx = kreate_scene::modifier::EvalCtx::default();
        let shown = cache.evaluated(&b.2, id, &ctx).expect("evaluated");
        assert!(
            shown.num_faces() > 0,
            "the tube, not the empty mesh it holds"
        );
        assert!(kreate_mesh::measure::is_closed(&shown));
    }

    #[test]
    fn a_follower_is_carried_along_the_curve_by_the_clock() {
        let mut b = bench();
        // A path from x = -1 to x = 1, and a cube to follow it.
        run(
            &mut b,
            "object.add_curve",
            &[("shape", PropertyValue::Enum(2))],
        )
        .unwrap();
        let curve = active_curve(&b.2).unwrap();
        let cube =
            b.2.add_mesh_object("Cube", kreate_mesh::primitives::cube(0.1));
        b.2.selection.clear();
        b.2.selection.add(cube);
        b.2.selection.add(curve);
        b.2.selection.active = Some(curve);
        run(
            &mut b,
            "object.follow_path",
            &[
                ("start", PropertyValue::Float(1.0)),
                ("frames", PropertyValue::Float(100.0)),
            ],
        )
        .unwrap();
        let at = |d: &Document| d.object(cube).unwrap().transform.translation;
        assert!(
            (at(&b.2) - DVec3::new(-1.0, 0.0, 0.0)).length() < 1e-9,
            "{:?}",
            at(&b.2)
        );
        b.2.playback.frame = 51.0;
        b.2.follow_paths();
        assert!(at(&b.2).x.abs() < 1e-9, "halfway: {:?}", at(&b.2));
        // Facing along: Y along +X.
        let y = b.2.object(cube).unwrap().transform.rotation * DVec3::Y;
        assert!((y - DVec3::X).length() < 1e-9, "{y:?}");
        b.2.playback.frame = 500.0;
        b.2.follow_paths();
        assert!((at(&b.2).x - 1.0).abs() < 1e-9, "held at the end");
        // Cyclic: round again.
        b.2.selection.clear();
        b.2.selection.add(cube);
        b.2.selection.active = Some(cube);
        run(
            &mut b,
            "object.follow_path_set",
            &[
                ("start", PropertyValue::Float(1.0)),
                ("frames", PropertyValue::Float(100.0)),
                ("cyclic", PropertyValue::Bool(true)),
            ],
        )
        .unwrap();
        b.2.playback.frame = 126.0;
        b.2.follow_paths();
        assert!(
            (at(&b.2).x + 0.5).abs() < 1e-6,
            "a quarter round again: {:?}",
            at(&b.2)
        );
        // Any of its axes goes forward, with its top still up where it was up.
        let axes = [
            DVec3::Y,
            -DVec3::Y,
            DVec3::X,
            -DVec3::X,
            DVec3::Z,
            -DVec3::Z,
        ];
        for (forward, axis) in axes.into_iter().enumerate() {
            run(
                &mut b,
                "object.follow_path_set",
                &[
                    ("cyclic", PropertyValue::Bool(true)),
                    ("forward", PropertyValue::Enum(forward as u32)),
                ],
            )
            .unwrap();
            let turn = b.2.object(cube).unwrap().transform.rotation;
            let ahead = turn * axis;
            assert!((ahead - DVec3::X).length() < 1e-9, "{axis}: {ahead}");
            if axis.z == 0.0 {
                let up = turn * DVec3::Z;
                assert!((up - DVec3::Z).length() < 1e-9, "{axis}: {up} is up");
            }
        }
        // In the file and back.
        let bytes = kreate_io::container::write(&b.2, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        let (_, o) = back.objects().find(|(_, o)| o.name == "Cube").unwrap();
        let path = o.path.as_ref().unwrap();
        assert!(path.cyclic);
        assert_eq!(path.front, Front::NegZ);
        // Cleared: stays where it is.
        run(&mut b, "object.follow_path_clear", &[]).unwrap();
        assert!(b.2.object(cube).unwrap().path.is_none());
    }

    #[test]
    fn a_curve_survives_the_file() {
        let mut b = bench();
        run(
            &mut b,
            "object.add_curve",
            &[("shape", PropertyValue::Enum(0))],
        )
        .unwrap();
        let id = active_curve(&b.2).unwrap();
        let bytes = kreate_io::container::write(&b.2, &Default::default(), &[]).unwrap();
        let back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        let (_, o) = back.objects().next().unwrap();
        assert_eq!(o.curve, b.2.object(id).unwrap().curve);
    }

    fn path_points(b: &(OperatorRegistry, History, Document)) -> Vec<DVec3> {
        let id = b.2.selection.active.expect("a path");
        let o = b.2.object(id).unwrap();
        let at = o.transform.translation;
        o.curve.as_ref().unwrap().sampled()[0]
            .0
            .iter()
            .map(|s| s.position + at)
            .collect()
    }

    #[test]
    fn a_3d_path_goes_through_its_points_in_the_world() {
        let mut b = bench();
        let pts = [1.0, 2.0, 3.0, 2.0, 2.0, 3.0, 2.0, 3.0, 4.0];
        run(
            &mut b,
            "curve.path3d",
            &[("points", PropertyValue::Floats(pts.to_vec()))],
        )
        .unwrap();
        let s = path_points(&b);
        assert!(s[0].distance(DVec3::new(1.0, 2.0, 3.0)) < 1e-9);
        assert!(s.last().unwrap().distance(DVec3::new(2.0, 3.0, 4.0)) < 1e-9);
        assert!(s
            .iter()
            .any(|p| p.distance(DVec3::new(2.0, 2.0, 3.0)) < 1e-9));
        // One point alone is not a path.
        assert!(run(
            &mut b,
            "curve.path3d",
            &[("points", PropertyValue::Floats(vec![0.0; 6]))]
        )
        .is_err());
    }

    #[test]
    fn a_bent_path_rounds_its_corner_at_the_radius() {
        let mut b = bench();
        // A right-angle corner at the origin, bent to 0.2.
        let pts = [-1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        run(
            &mut b,
            "curve.path3d",
            &[
                ("points", PropertyValue::Floats(pts.to_vec())),
                ("bend", PropertyValue::Float(0.2)),
            ],
        )
        .unwrap();
        let s = path_points(&b);
        // The arc's centre is at (-0.2, 0.2): every point of the bend is the
        // radius from it, and the sharp corner is not on the path.
        let centre = DVec3::new(-0.2, 0.2, 0.0);
        let bend: Vec<&DVec3> = s
            .iter()
            .filter(|p| p.x > -0.2 + 1e-9 && p.y < 0.2 - 1e-9)
            .collect();
        assert!(!bend.is_empty());
        for p in bend {
            assert!((p.distance(centre) - 0.2).abs() < 1e-3, "{p}");
        }
        assert!(s.iter().all(|p| p.length() > 0.05));
        // The runs either side are still straight to the ends.
        assert!(s[0].distance(DVec3::new(-1.0, 0.0, 0.0)) < 1e-9);
        assert!(s.last().unwrap().distance(DVec3::new(0.0, 1.0, 0.0)) < 1e-9);
    }

    #[test]
    fn a_3d_spline_path_is_smooth_through_its_points() {
        let mut b = bench();
        let pts = [0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 1.0, 0.0];
        run(
            &mut b,
            "curve.path3d",
            &[
                ("points", PropertyValue::Floats(pts.to_vec())),
                ("shape", PropertyValue::Enum(1)),
            ],
        )
        .unwrap();
        let s = path_points(&b);
        assert!(s
            .iter()
            .any(|p| p.distance(DVec3::new(1.0, 0.0, 1.0)) < 1e-9));
        assert!(s
            .iter()
            .any(|p| p.z > 0.5 && p.distance(DVec3::new(1.0, 0.0, 1.0)) > 1e-3));
    }
}
