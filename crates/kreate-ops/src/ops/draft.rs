//! Drawing in 2D: the operators of the drafting mode. See
//! design/2d-drafting.md and `kreate_scene::drawing`.
//!
//! Every operator acts on the active object's drawing, takes places on the
//! drawing's plane (`[x, y, _]`, the third ignored, as the sketch tools
//! took them), and ends by solving the drawing, so what it leaves is held.
//!
//! An entity is named by its id, and a part of one as `id.part` — `3`,
//! `3.start`, `3.end`, `3.center`, `3.mid`, `3.v2` — in a list separated by
//! spaces or commas: the form a script and the connector write.

use kreate_geom2d::{Curve2D, DVec2, Spline};
use kreate_math::{glam, DMat3, DQuat, DVec3};
use kreate_scene::document::{Object, ObjectData, ObjectId};
use kreate_scene::drawing::{
    Constraint, DimKind, Dimension, Drawing, EntityId, EntityKind, EntityRef, Part,
};
use kreate_scene::{DocMut, Document};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::ops::sketch_draw::NewSketchParams;
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<NewDrawing>();
    registry.register::<DraftLine>();
    registry.register::<DraftRectangle>();
    registry.register::<DraftCircle>();
    registry.register::<DraftArc>();
    registry.register::<DraftSpline>();
    registry.register::<DraftPoint>();
    registry.register::<DraftConstrain>();
    registry.register::<DraftDimension>();
    registry.register::<DraftDimensionSet>();
    registry.register::<DraftDelete>();
    registry.register::<DraftDrag>();
    registry.register::<DraftConstruction>();
    registry.register::<DraftTrim>();
    registry.register::<DraftOffset>();
    registry.register::<DraftFillet>();
    registry.register::<DraftPolygon>();
    registry.register::<DraftSlot>();
    registry.register::<DraftMove>();
    registry.register::<DraftMirror>();
    registry.register::<DraftPattern>();
    registry.register::<DraftUnconstrain>();
    edit_tools::register(registry);
    project::register(registry);
    shapes::register(registry);
}

pub mod edit_tools;
pub mod project;
pub mod shapes;

/// The active object, when it is a drawing.
pub fn active_drawing(doc: &Document) -> Option<ObjectId> {
    let id = doc.selection.active?;
    doc.object(id)?.drawing.as_ref()?;
    Some(id)
}

fn need_drawing(doc: &Document) -> Result<ObjectId, OpError> {
    active_drawing(doc).ok_or_else(|| OpError::Failed("no drawing is being drawn".into()))
}

fn xy(p: [f64; 3]) -> DVec2 {
    DVec2::new(p[0], p[1])
}

/// Changes the active drawing, then solves it. Refused, with nothing
/// changed, when what is left cannot be held.
fn edit(
    doc: &mut DocMut<'_>,
    change: impl FnOnce(&mut Drawing) -> Result<(), OpError>,
) -> Result<OpResult, OpError> {
    let id = need_drawing(doc.document())?;
    let mut d = doc
        .document()
        .object(id)
        .and_then(|o| o.drawing.as_deref())
        .cloned()
        .expect("a drawing");
    change(&mut d)?;
    let out = d.solve();
    if out.iter().any(|p| !p.converged) {
        return Err(OpError::Failed(
            "that contradicts what the drawing already holds".into(),
        ));
    }
    doc.document_mut()
        .object_mut(id)
        .expect("the drawing")
        .drawing = Some(Box::new(d));
    Ok(OpResult::Finished)
}

/// [`edit`] for what draws something new: each new point that lands on a
/// point already drawn is joined to it, as a click on a snapped point
/// means — the tools snap a click exactly onto the point under it.
fn draw(
    doc: &mut DocMut<'_>,
    change: impl FnOnce(&mut Drawing) -> Result<(), OpError>,
) -> Result<OpResult, OpError> {
    edit(doc, |d| {
        let first = d.counters().0;
        change(d)?;
        join_new(d, first);
        relate_new(d, first);
        Ok(())
    })
}

/// Joins each point of the entities numbered from `first` on to a point of
/// one drawn before them at the same place.
fn join_new(d: &mut Drawing, first: u32) {
    let old: Vec<(EntityRef, DVec2)> = d
        .entities
        .iter()
        .filter(|e| e.id.0 < first)
        .flat_map(|e| d.parts(e.id))
        .collect();
    let new: Vec<(EntityRef, DVec2)> = d
        .entities
        .iter()
        .filter(|e| e.id.0 >= first)
        .flat_map(|e| d.parts(e.id))
        .collect();
    for (r, p) in new {
        let near = |q: DVec2| q.distance(p) <= kreate_geom2d::POINT_EPS * p.length().max(1.0);
        if let Some((o, _)) = old.iter().find(|(_, q)| near(*q)) {
            d.constraints.push(Constraint::Coincident(r, *o));
        }
    }
}

/// What Fusion infers of what was just drawn, held as it was drawn: a new
/// line exactly along or square to one drawn before (and not already level
/// or upright), or leaving an arc's end along it; a new point exactly on a
/// curve drawn before — at a line's middle, its midpoint. Exactly, because
/// the line tool turns a segment onto these when it comes near them, and
/// only then.
fn relate_new(d: &mut Drawing, first: u32) {
    let exact = |x: f64| x.abs() <= 1e-9;
    let squared: Vec<EntityId> = d
        .constraints
        .iter()
        .filter_map(|c| match c {
            Constraint::Horizontal(r, None) | Constraint::Vertical(r, None) => Some(r.entity),
            _ => None,
        })
        .collect();
    let old_lines: Vec<(EntityId, DVec2, DVec2)> = d
        .entities
        .iter()
        .filter(|e| e.id.0 < first)
        .filter_map(|e| match &e.kind {
            EntityKind::Curve(Curve2D::Line { a, b }) => Some((e.id, *a, *b)),
            _ => None,
        })
        .collect();
    let old_arcs: Vec<(EntityId, Curve2D)> = d
        .entities
        .iter()
        .filter(|e| e.id.0 < first)
        .filter_map(|e| match &e.kind {
            EntityKind::Curve(c @ Curve2D::Arc { .. }) => Some((e.id, c.clone())),
            _ => None,
        })
        .collect();
    let new_lines: Vec<(EntityId, DVec2, DVec2)> = d
        .entities
        .iter()
        .filter(|e| e.id.0 >= first)
        .filter_map(|e| match &e.kind {
            EntityKind::Curve(Curve2D::Line { a, b }) => Some((e.id, *a, *b)),
            _ => None,
        })
        .collect();
    let mut add = Vec::new();
    for (id, a, b) in &new_lines {
        let dir = (*b - *a).normalize_or_zero();
        if dir == DVec2::ZERO {
            continue;
        }
        // Leaving an arc's end along it.
        let mut tangent = false;
        for (arc, c) in &old_arcs {
            let (lo, hi) = c.domain();
            for t in [lo, hi] {
                let at = c.point(t);
                let along = c.derivative(t).normalize_or_zero();
                let touches = at.distance(*a) <= 1e-9 * at.length().max(1.0)
                    || at.distance(*b) <= 1e-9 * at.length().max(1.0);
                if touches && exact(along.perp_dot(dir)) {
                    add.push(Constraint::Tangent(*id, *arc));
                    tangent = true;
                }
            }
        }
        if tangent || squared.contains(id) {
            continue;
        }
        if let Some((other, _, _)) = old_lines.iter().find(|(_, p, q)| {
            let o = (*q - *p).normalize_or_zero();
            o != DVec2::ZERO && exact(o.perp_dot(dir))
        }) {
            add.push(Constraint::Parallel(*id, *other));
        } else if let Some((other, _, _)) = old_lines.iter().find(|(_, p, q)| {
            let o = (*q - *p).normalize_or_zero();
            o != DVec2::ZERO && exact(o.dot(dir))
        }) {
            add.push(Constraint::Perpendicular(*id, *other));
        }
    }
    // New points on old curves, where they are not already joined to a
    // point there.
    let joined: Vec<EntityRef> = d
        .constraints
        .iter()
        .filter_map(|c| match c {
            Constraint::Coincident(x, _) if x.entity.0 >= first => Some(*x),
            _ => None,
        })
        .collect();
    let new_points: Vec<(EntityRef, DVec2)> = d
        .entities
        .iter()
        .filter(|e| e.id.0 >= first)
        .flat_map(|e| d.parts(e.id))
        .filter(|(r, _)| matches!(r.part, Part::Start | Part::End | Part::Whole))
        .filter(|(r, _)| !joined.contains(r))
        .collect();
    for (r, p) in new_points {
        if matches!(
            d.entity(r.entity).map(|e| &e.kind),
            Some(EntityKind::Curve(_))
        ) && r.part == Part::Whole
        {
            continue;
        }
        let eps = kreate_geom2d::POINT_EPS * p.length().max(1.0);
        for e in d
            .entities
            .iter()
            .filter(|e| e.id.0 < first && !e.construction)
        {
            let EntityKind::Curve(c) = &e.kind else {
                continue;
            };
            let (t, q) = c.closest(p);
            let (lo, hi) = c.domain();
            let at_end = !c.is_closed()
                && (c.point(lo).distance(p) <= eps || c.point(hi).distance(p) <= eps);
            if q.distance(p) > eps || at_end {
                continue;
            }
            let middle = matches!(c, Curve2D::Line { .. })
                && (t - (lo + hi) * 0.5).abs() <= 1e-9 * (hi - lo);
            add.push(if middle {
                Constraint::Midpoint(r, e.id)
            } else {
                Constraint::PointOn(r, e.id)
            });
            break;
        }
    }
    d.constraints.extend(add);
}

/// A driving dimension on what was just drawn, as a typed number makes one
/// in Fusion: its value what the geometry measures, its text off to the
/// side at `at`.
fn add_dimension(d: &mut Drawing, kind: DimKind, refs: Vec<EntityRef>, at: DVec2) {
    let mut dim = Dimension {
        kind,
        refs,
        text_at: at,
        style: String::new(),
        driving: true,
        value: 0.0,
        text: None,
        tolerance: None,
    };
    let now =
        kreate_scene::drawing_solve::measure(&dim, &|r| d.point_of(r), &|id| d.curve(id).cloned());
    if let Some(now) = now {
        dim.value = now.abs();
        d.add(EntityKind::Dimension(dim));
    }
}

/// Where a line's dimension is written: beside its middle, a fifth of its
/// length off to its left.
fn beside(a: DVec2, b: DVec2) -> DVec2 {
    (a + b) * 0.5 + (b - a).perp() * 0.2
}

/// Whether anything holds an entity: a constraint or a driving dimension.
fn held(d: &Drawing, id: EntityId) -> bool {
    d.constraints.iter().any(|c| c.entities().contains(&id))
        || d.entities.iter().any(|e| {
            matches!(&e.kind, EntityKind::Dimension(x) if x.driving && x.refs.iter().any(|r| r.entity == id))
        })
}

/// `3`, `3.start`, `3.v2`: an entity and the part of it.
pub fn parse_ref(text: &str) -> Option<EntityRef> {
    let (id, part) = match text.split_once('.') {
        Some((id, part)) => (id, part),
        None => (text, "whole"),
    };
    let entity = EntityId(id.trim().parse().ok()?);
    let part = match part.trim() {
        "whole" | "" => Part::Whole,
        "start" => Part::Start,
        "end" => Part::End,
        "center" | "centre" => Part::Center,
        "mid" => Part::Mid,
        v if v.starts_with('v') => Part::Vertex(v[1..].parse().ok()?),
        _ => return None,
    };
    Some(EntityRef { entity, part })
}

fn parse_refs(text: &str) -> Result<Vec<EntityRef>, OpError> {
    text.split([' ', ','])
        .filter(|s| !s.trim().is_empty())
        .map(|s| parse_ref(s).ok_or_else(|| OpError::Failed(format!("`{s}` names no entity"))))
        .collect()
}

fn known(d: &Drawing, refs: &[EntityRef]) -> Result<(), OpError> {
    for r in refs {
        if d.entity(r.entity).is_none() {
            return Err(OpError::Failed(format!(
                "no entity {} in the drawing",
                r.entity.0
            )));
        }
    }
    Ok(())
}

/// A line level or upright when it was drawn so: the hold a person meant
/// when they drew along the grid.
fn square_up(d: &mut Drawing, id: EntityId, a: DVec2, b: DVec2) {
    let dir = b - a;
    let len = dir.length();
    if len < 1e-12 {
        return;
    }
    if (dir.y / len).abs() < 1e-9 {
        d.constraints
            .push(Constraint::Horizontal(EntityRef::whole(id), None));
    } else if (dir.x / len).abs() < 1e-9 {
        d.constraints
            .push(Constraint::Vertical(EntityRef::whole(id), None));
    }
}

// --- a new drawing -------------------------------------------------------------

/// Starts a drawing on a plane: the ground, the front, the side, the work
/// plane at the 3D cursor, or a part's flat face — whose outline comes in
/// held, to draw against, as a face's edges do in Fusion.
pub struct NewDrawing;

impl Operator for NewDrawing {
    type Params = NewSketchParams;
    fn id() -> &'static str {
        "draft.new"
    }
    fn label() -> &'static str {
        "New Drawing"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let mut outlines: Vec<Vec<DVec2>> = Vec::new();
        let mut host: Option<ObjectId> = None;
        let (location, rotation) = match params.plane {
            1 => (
                DVec3::ZERO,
                DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2),
            ),
            2 => (
                DVec3::ZERO,
                DQuat::from_mat3(&DMat3::from_cols(DVec3::Y, DVec3::Z, DVec3::X)),
            ),
            3 => {
                let d = doc.document();
                (d.cursor, d.cursor_rotation)
            }
            // A construction plane's, or any object's, own XY.
            5 => {
                let d = doc.document();
                let id = if params.object.trim().is_empty() {
                    d.selection.active
                } else {
                    d.objects()
                        .find(|(_, o)| o.name == params.object.trim())
                        .map(|(id, _)| id)
                }
                .ok_or_else(|| OpError::Failed("no such plane".into()))?;
                let (_, rotation, translation) =
                    d.world_transform(id).to_scale_rotation_translation();
                (translation, rotation.normalize())
            }
            4 => {
                let frame = crate::ops::sketch_draw::face_plane(doc.document(), params)?;
                host = crate::ops::sketch_draw::face_host(doc.document(), params);
                outlines = frame.loops;
                (frame.origin, frame.rotation)
            }
            _ => (DVec3::ZERO, DQuat::IDENTITY),
        };
        let mut drawing = Drawing::new();
        // The face's outlines, held where the face is, on the PROJECTED
        // layer: what the drawing is drawn against, not what was drawn —
        // shown as Fusion shows a face's edges brought into a sketch. Each
        // straight edge a line of its own, as a projected edge is: one
        // polyline for the whole outline could not be drawn parallel to,
        // square to or measured from, a side at a time.
        let reference: Vec<Curve2D> = outlines
            .iter()
            .filter(|ring| ring.len() >= 3)
            .flat_map(|ring| outline_curves(ring))
            .collect();
        if !reference.is_empty() {
            project::put(&mut drawing, reference);
        }
        let host_face = host.map(|h| {
            let to_host = doc.document().world_transform(h).inverse();
            let center = to_host.transform_point3(location).to_array();
            let normal = to_host
                .transform_vector3(rotation * DVec3::Z)
                .normalize_or_zero()
                .to_array();
            // The last of what the part shows: not what the timeline, rolled
            // back, leaves out.
            let marker = doc.document().design.rollback;
            let shown = |f: &u64| marker.is_none_or(|r| *f <= r);
            let feature_order = doc
                .document()
                .object(h)
                .and_then(|o| o.features.iter().map(|f| f.order).filter(shown).max())
                .unwrap_or(0);
            kreate_scene::topo::FaceRef {
                feature_order,
                normal,
                center,
                area: 0.0,
                surface_kind: 0,
            }
        });
        let d = doc.document_mut();
        let name = d.unique_object_name("Drawing");
        let mut object = Object::new(name, ObjectData::Empty);
        object.transform.translation = location;
        object.transform.rotation = rotation;
        object.drawing = Some(Box::new(drawing));
        object.host_face = host_face;
        let id = d.add_object(object);
        if let Some(h) = host {
            let _ = d.set_parent(id, Some(h));
        }
        d.selection.clear();
        d.selection.add(id);
        d.selection.active = Some(id);
        Ok(OpResult::Finished)
    }
}

/// A face's outline as the curves a drawing holds it by: each straight
/// side a line, each run of short pieces — a round edge's facets — one
/// polyline, and a ring with no corner in it (a hole's) one closed
/// polyline. A corner is where the outline turns by more than twenty
/// degrees, or a long piece meets a short one: a side meeting an arc.
fn outline_curves(ring: &[DVec2]) -> Vec<Curve2D> {
    let n = ring.len();
    let edge = |i: usize| ring[(i + 1) % n] - ring[i];
    let corner = |i: usize| {
        let (a, b) = (edge((i + n - 1) % n), edge(i));
        let (la, lb) = (a.length(), b.length());
        if la < 1e-12 || lb < 1e-12 {
            return true;
        }
        let turn = a.perp_dot(b).atan2(a.dot(b)).abs();
        turn > 20f64.to_radians() || la > lb * 4.0 || lb > la * 4.0
    };
    let corners: Vec<usize> = (0..n).filter(|i| corner(*i)).collect();
    if corners.is_empty() {
        return vec![Curve2D::Polyline {
            verts: ring.iter().map(|p| (*p, 0.0)).collect(),
            closed: true,
        }];
    }
    let mut out = Vec::new();
    for (k, &from) in corners.iter().enumerate() {
        let to = corners[(k + 1) % corners.len()];
        // How many pieces from this corner to the next, going round; all
        // of them when there is only the one corner.
        let count = match (to + n - from) % n {
            0 => n,
            c => c,
        };
        if count == 1 {
            out.push(Curve2D::Line {
                a: ring[from],
                b: ring[to],
            });
        } else {
            out.push(Curve2D::Polyline {
                verts: (0..=count).map(|j| (ring[(from + j) % n], 0.0)).collect(),
                closed: false,
            });
        }
    }
    out
}

// --- drawing ---------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftLineParams {
    /// x, y pairs on the drawing's plane: a line between each and the next.
    #[param(unit = "length")]
    pub points: Vec<f64>,
    /// Back from the last to the first.
    pub closed: bool,
    /// The segments, by their place, whose length was typed: each gets a
    /// driving dimension, as a typed length does in Fusion.
    #[param(hidden)]
    pub dimensions: Vec<u32>,
}

/// Lines from point to point, each one's end held to the next one's start,
/// and level or upright where they were drawn so.
pub struct DraftLine;

impl Operator for DraftLine {
    type Params = DraftLineParams;
    fn id() -> &'static str {
        "draft.line"
    }
    fn label() -> &'static str {
        "Line"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let pts: Vec<DVec2> = params
            .points
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| DVec2::new(c[0], c[1]))
            .collect();
        if pts.len() < 2 {
            return Err(OpError::Failed("a line needs two points".into()));
        }
        draw(doc, |d| {
            let ids = chain(d, &pts, params.closed);
            for k in &params.dimensions {
                if let Some(id) = ids.get(*k as usize) {
                    let (a, b) = (pts[*k as usize], pts[(*k as usize + 1) % pts.len()]);
                    add_dimension(
                        d,
                        DimKind::Aligned,
                        vec![EntityRef::whole(*id)],
                        beside(a, b),
                    );
                }
            }
            Ok(())
        })
    }
}

/// Lines through `pts`, joined end to start.
fn chain(d: &mut Drawing, pts: &[DVec2], closed: bool) -> Vec<EntityId> {
    let n = pts.len();
    let segments = if closed { n } else { n - 1 };
    let mut ids = Vec::new();
    for k in 0..segments {
        let (a, b) = (pts[k], pts[(k + 1) % n]);
        let id = d.add_curve(Curve2D::Line { a, b });
        square_up(d, id, a, b);
        ids.push(id);
    }
    for k in 0..ids.len() {
        let next = if k + 1 < ids.len() {
            ids[k + 1]
        } else if closed && ids.len() > 1 {
            ids[0]
        } else {
            continue;
        };
        d.constraints.push(Constraint::Coincident(
            EntityRef::at(ids[k], Part::End),
            EntityRef::at(next, Part::Start),
        ));
    }
    ids
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftRectangleParams {
    #[param(unit = "length")]
    pub a: [f64; 3],
    #[param(unit = "length")]
    pub b: [f64; 3],
    /// `a` is the centre and `b` a corner, instead of two corners.
    pub centred: bool,
    /// Its width and height dimensioned, as typed ones are.
    #[param(hidden)]
    pub dimensioned: bool,
}

/// Four lines, square: two level, two upright, their corners held.
pub struct DraftRectangle;

impl Operator for DraftRectangle {
    type Params = DraftRectangleParams;
    fn id() -> &'static str {
        "draft.rectangle"
    }
    fn label() -> &'static str {
        "Rectangle"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let (a, b) = if params.centred {
            let c = xy(params.a);
            let h = xy(params.b) - c;
            (c - h, c + h)
        } else {
            (xy(params.a), xy(params.b))
        };
        if (a.x - b.x).abs() < 1e-12 || (a.y - b.y).abs() < 1e-12 {
            return Err(OpError::Failed(
                "a rectangle needs a width and a height".into(),
            ));
        }
        let corners = [a, DVec2::new(b.x, a.y), b, DVec2::new(a.x, b.y)];
        draw(doc, |d| {
            let sides = chain(d, &corners, true);
            if params.dimensioned {
                // The width on the first side, the height on the second.
                for k in 0..2 {
                    let (p, q) = (corners[k], corners[k + 1]);
                    add_dimension(
                        d,
                        DimKind::Aligned,
                        vec![EntityRef::whole(sides[k])],
                        beside(p, q),
                    );
                }
            }
            Ok(())
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftCircleParams {
    #[param(unit = "length")]
    pub centre: [f64; 3],
    #[param(unit = "length", min = 0.0)]
    pub radius: f64,
    /// Its diameter dimensioned, as a typed one is.
    #[param(hidden)]
    pub dimensioned: bool,
}

pub struct DraftCircle;

impl Operator for DraftCircle {
    type Params = DraftCircleParams;
    fn id() -> &'static str {
        "draft.circle"
    }
    fn label() -> &'static str {
        "Circle"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if params.radius <= 0.0 || !params.radius.is_finite() {
            return Err(OpError::Failed("a circle needs a radius".into()));
        }
        draw(doc, |d| {
            let c = xy(params.centre);
            let id = d.add_curve(Curve2D::Circle {
                c,
                r: params.radius,
            });
            if params.dimensioned {
                let at = c + DVec2::new(1.0, 1.0).normalize() * params.radius * 1.4;
                add_dimension(d, DimKind::Diameter, vec![EntityRef::whole(id)], at);
            }
            Ok(())
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftArcParams {
    #[param(unit = "length")]
    pub start: [f64; 3],
    /// A point the arc passes on its way.
    #[param(unit = "length")]
    pub through: [f64; 3],
    #[param(unit = "length")]
    pub end: [f64; 3],
}

/// An arc through three points: from the first, by the second, to the third.
pub struct DraftArc;

impl Operator for DraftArc {
    type Params = DraftArcParams;
    fn id() -> &'static str {
        "draft.arc"
    }
    fn label() -> &'static str {
        "Arc"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let arc = arc_through(xy(params.start), xy(params.through), xy(params.end))
            .ok_or_else(|| OpError::Failed("three points in a line make no arc".into()))?;
        draw(doc, |d| {
            d.add_curve(arc);
            Ok(())
        })
    }
}

/// The arc from `a` by `m` to `b`, or none when they are in a line.
pub fn arc_through(a: DVec2, m: DVec2, b: DVec2) -> Option<Curve2D> {
    // The centre: the one point as far from all three. Worked out here once
    // with its signs turned, which put it mirrored through the origin — right
    // only for an arc centred there, as the first test's was.
    let c = crate::ops::sketch_draw::circumcentre(a, m, b)?;
    let r = c.distance(a);
    let (ta, tm, tb) = ((a - c).to_angle(), (m - c).to_angle(), (b - c).to_angle());
    let tau = std::f64::consts::TAU;
    // Anticlockwise from a: does it pass m before b? Otherwise it runs the
    // other way.
    let ccw_b = (tb - ta).rem_euclid(tau);
    let ccw_m = (tm - ta).rem_euclid(tau);
    let sweep = if ccw_m <= ccw_b { ccw_b } else { ccw_b - tau };
    Some(Curve2D::Arc {
        c,
        r,
        start: ta,
        sweep,
    })
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftSplineParams {
    /// x, y pairs it passes through, in order.
    #[param(unit = "length")]
    pub points: Vec<f64>,
    /// Back round to the first.
    pub closed: bool,
}

pub struct DraftSpline;

impl Operator for DraftSpline {
    type Params = DraftSplineParams;
    fn id() -> &'static str {
        "draft.spline"
    }
    fn label() -> &'static str {
        "Spline"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let mut pts: Vec<DVec2> = params
            .points
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| DVec2::new(c[0], c[1]))
            .collect();
        if pts.len() < 2 {
            return Err(OpError::Failed("a spline needs two points".into()));
        }
        if params.closed {
            pts.push(pts[0]);
        }
        draw(doc, |d| {
            d.add_curve(Curve2D::Spline(Spline::through(&pts)));
            Ok(())
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftPointParams {
    #[param(unit = "length")]
    pub at: [f64; 3],
}

pub struct DraftPoint;

impl Operator for DraftPoint {
    type Params = DraftPointParams;
    fn id() -> &'static str {
        "draft.point"
    }
    fn label() -> &'static str {
        "Point"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        draw(doc, |d| {
            d.add(EntityKind::Point(xy(params.at)));
            Ok(())
        })
    }
}

// --- holding ----------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftConstrainParams {
    #[param(variants(
        "coincident",
        "horizontal",
        "vertical",
        "parallel",
        "perpendicular",
        "tangent",
        "equal",
        "concentric",
        "point_on",
        "symmetric",
        "midpoint",
        "fixed",
        "smooth",
        "collinear"
    ))]
    pub kind: u32,
    /// What it holds, as `id` or `id.part`, in the order the kind names
    /// them: two points for coincident; a line, or two points, for level
    /// and upright; two curves for the rest; a point then a curve for on
    /// and midpoint; two points then the line for symmetric.
    pub refs: String,
}

/// Holds entities in a relation, and solves.
pub struct DraftConstrain;

impl Operator for DraftConstrain {
    type Params = DraftConstrainParams;
    fn id() -> &'static str {
        "draft.constrain"
    }
    fn label() -> &'static str {
        "Constrain"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let refs = parse_refs(&params.refs)?;
        edit(doc, |d| {
            known(d, &refs)?;
            let need = |n: usize| -> Result<(), OpError> {
                if refs.len() < n {
                    Err(OpError::Failed(format!("that needs {n} entities")))
                } else {
                    Ok(())
                }
            };
            let id = |k: usize| refs[k].entity;
            let c = match params.kind {
                0 => {
                    need(2)?;
                    Constraint::Coincident(refs[0], refs[1])
                }
                1 | 2 => {
                    need(1)?;
                    let other = refs.get(1).copied();
                    if params.kind == 1 {
                        Constraint::Horizontal(refs[0], other)
                    } else {
                        Constraint::Vertical(refs[0], other)
                    }
                }
                3..=7 | 12 => {
                    need(2)?;
                    match params.kind {
                        3 => Constraint::Parallel(id(0), id(1)),
                        4 => Constraint::Perpendicular(id(0), id(1)),
                        5 => Constraint::Tangent(id(0), id(1)),
                        6 => Constraint::Equal(id(0), id(1)),
                        7 => Constraint::Concentric(id(0), id(1)),
                        _ => Constraint::Smooth(id(0), id(1)),
                    }
                }
                8 => {
                    need(2)?;
                    Constraint::PointOn(refs[0], id(1))
                }
                9 => {
                    need(3)?;
                    Constraint::Symmetric(refs[0], refs[1], id(2))
                }
                10 => {
                    need(2)?;
                    Constraint::Midpoint(refs[0], id(1))
                }
                // Two lines on one line: parallel, and one's start on the
                // other carried on.
                13 => {
                    need(2)?;
                    let before = freedom(d);
                    d.constraints.push(Constraint::Parallel(id(0), id(1)));
                    d.constraints.push(Constraint::PointOn(
                        EntityRef::at(id(0), Part::Start),
                        id(1),
                    ));
                    if adds_nothing(d, before) {
                        return Err(OpError::Failed(
                            "that is already held: it would over-constrain the drawing".into(),
                        ));
                    }
                    return Ok(());
                }
                _ => {
                    need(1)?;
                    let at = d
                        .point_of(refs[0])
                        .ok_or_else(|| OpError::Failed("that is not a point".into()))?;
                    Constraint::Fixed(refs[0], at)
                }
            };
            // One that holds nothing more than is held already says the
            // same thing twice, as Fusion refuses it: it would make the
            // drawing over-constrained.
            let before = freedom(d);
            d.constraints.push(c);
            if adds_nothing(d, before) {
                return Err(OpError::Failed(
                    "that is already held: it would over-constrain the drawing".into(),
                ));
            }
            Ok(())
        })
    }
}

/// What can still move in a drawing, all its pieces together, as it is
/// held now.
fn freedom(d: &Drawing) -> usize {
    d.freedom()
}

/// Whether the drawing, solved, holds nothing more than it did when it
/// could move `before` ways: what was just added is redundant. One that
/// does not solve is left to the caller's own refusal.
fn adds_nothing(d: &Drawing, before: usize) -> bool {
    d.clone().solve().iter().all(|p| p.converged) && d.freedom() >= before
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct DraftDimensionParams {
    #[param(variants(
        "horizontal",
        "vertical",
        "aligned",
        "angular",
        "radius",
        "diameter",
        "arc_length",
        "ordinate_x",
        "ordinate_y"
    ))]
    pub kind: u32,
    /// What it measures: two points, or a line, for a distance; two lines
    /// for an angle; a circle or an arc for a radius.
    pub refs: String,
    /// What it holds to, in metres or radians; zero takes it as it is now.
    #[param(unit = "measure")]
    pub value: f64,
    /// Holds the geometry to its value. Off, it only measures.
    pub driving: bool,
    /// Where its text goes.
    #[param(unit = "length")]
    pub at: [f64; 3],
}

impl Default for DraftDimensionParams {
    fn default() -> Self {
        Self {
            kind: 2,
            refs: String::new(),
            value: 0.0,
            driving: true,
            at: [0.0; 3],
        }
    }
}

fn dim_kind(k: u32) -> DimKind {
    [
        DimKind::Horizontal,
        DimKind::Vertical,
        DimKind::Aligned,
        DimKind::Angular,
        DimKind::Radius,
        DimKind::Diameter,
        DimKind::ArcLength,
        DimKind::OrdinateX,
        DimKind::OrdinateY,
    ][(k as usize).min(8)]
}

/// A dimension: driving, it holds the geometry to its value; driven, it
/// shows what the geometry measures. One that would contradict what is
/// already held is refused — make it driven instead.
pub struct DraftDimension;

impl Operator for DraftDimension {
    type Params = DraftDimensionParams;
    fn id() -> &'static str {
        "draft.dimension"
    }
    fn label() -> &'static str {
        "Dimension"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let refs = parse_refs(&params.refs)?;
        let kind = dim_kind(params.kind);
        edit(doc, |d| {
            known(d, &refs)?;
            let mut dim = Dimension {
                kind,
                refs: refs.clone(),
                text_at: xy(params.at),
                style: String::new(),
                driving: params.driving,
                value: params.value,
                text: None,
                tolerance: None,
            };
            let now = kreate_scene::drawing_solve::measure(&dim, &|r| d.point_of(r), &|id| {
                d.curve(id).cloned()
            })
            .ok_or_else(|| OpError::Failed("that dimension does not fit what it names".into()))?;
            if dim.value == 0.0 || !dim.driving {
                dim.value = now.abs();
            }
            // A driving dimension of what is already held would
            // over-constrain it: it goes in driven, measuring, as Fusion
            // offers to make it.
            let before = freedom(d);
            let driving = dim.driving;
            let id = d.add(EntityKind::Dimension(dim));
            if driving && adds_nothing(d, before) {
                if let Some(EntityKind::Dimension(x)) = d.entity_mut(id).map(|e| &mut e.kind) {
                    x.driving = false;
                    x.value = now.abs();
                }
            }
            Ok(())
        })
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct DraftDimensionSetParams {
    /// The dimension's id.
    pub id: u32,
    #[param(unit = "measure")]
    pub value: f64,
    /// Whether it holds the geometry (driving) or only measures (driven).
    pub driving: bool,
}

impl Default for DraftDimensionSetParams {
    fn default() -> Self {
        Self {
            id: 0,
            value: 0.0,
            // As `draft.dimension` makes them: a script that sets a value
            // and says no more means the geometry to follow. Left false,
            // the dimension turned driven and read its old size back.
            driving: true,
        }
    }
}

/// A dimension's new value, and the geometry following it.
pub struct DraftDimensionSet;

impl Operator for DraftDimensionSet {
    type Params = DraftDimensionSetParams;
    fn id() -> &'static str {
        "draft.dimension_set"
    }
    fn label() -> &'static str {
        "Set Dimension"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    /// The size it has, for a line that only turns it driving or driven. A
    /// line that gives a size still means it to drive, as the defaults say.
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        given: &crate::property::PropertyMap,
    ) -> Option<Self::Params> {
        let id = u32::try_from(given.get("id")?.as_int()?).ok()?;
        let drawing = doc.object(active_drawing(doc)?)?.drawing.as_deref()?;
        match &drawing.entity(EntityId(id))?.kind {
            EntityKind::Dimension(dim) => Some(DraftDimensionSetParams {
                id,
                value: dim.value,
                driving: dim.driving || given.get("value").is_some(),
            }),
            _ => None,
        }
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !params.value.is_finite() {
            return Err(OpError::Failed("not a number".into()));
        }
        edit(doc, |d| {
            match d.entity_mut(EntityId(params.id)).map(|e| &mut e.kind) {
                Some(EntityKind::Dimension(dim)) => {
                    dim.value = params.value;
                    dim.driving = params.driving;
                    Ok(())
                }
                _ => Err(OpError::Failed(format!("{} is not a dimension", params.id))),
            }
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftDeleteParams {
    /// The entities, by id.
    pub ids: Vec<u32>,
}

/// Removes entities, with the constraints and dimensions on them.
pub struct DraftDelete;

impl Operator for DraftDelete {
    type Params = DraftDeleteParams;
    fn id() -> &'static str {
        "draft.delete"
    }
    fn label() -> &'static str {
        "Delete"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let ids: Vec<EntityId> = params.ids.iter().map(|i| EntityId(*i)).collect();
        edit(doc, |d| {
            d.remove(&ids);
            Ok(())
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftDragParams {
    /// The point dragged, as `id.part`.
    pub at: String,
    /// Where to.
    #[param(unit = "length")]
    pub to: [f64; 3],
}

/// Drags a point: it goes as near the place as what holds it lets it, and
/// what is joined to it follows.
pub struct DraftDrag;

impl Operator for DraftDrag {
    type Params = DraftDragParams;
    fn id() -> &'static str {
        "draft.drag"
    }
    fn label() -> &'static str {
        "Drag"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let at = parse_ref(&params.at)
            .ok_or_else(|| OpError::Failed(format!("`{}` names no point", params.at)))?;
        let id = need_drawing(doc.document())?;
        let mut d = doc
            .document()
            .object(id)
            .and_then(|o| o.drawing.as_deref())
            .cloned()
            .expect("a drawing");
        known(&d, &[at])?;
        // Free geometry follows the drag directly; held geometry through
        // the solver.
        let to = xy(params.to);
        if held(&d, at.entity) {
            d.solve_dragging(&[kreate_scene::drawing_solve::Drag { at, to }]);
        } else if let Some(from) = d.point_of(at) {
            translate_part(&mut d, at, to - from);
        }
        doc.document_mut()
            .object_mut(id)
            .expect("the drawing")
            .drawing = Some(Box::new(d));
        Ok(OpResult::Finished)
    }
}

/// Moves one part of a free entity: a line's end, a circle's centre (the
/// whole circle), a polyline's vertex.
fn translate_part(d: &mut Drawing, at: EntityRef, by: DVec2) {
    let Some(e) = d.entity_mut(at.entity) else {
        return;
    };
    match (&mut e.kind, at.part) {
        (EntityKind::Point(p), _) => *p += by,
        (EntityKind::Text(t), _) => t.at += by,
        (EntityKind::Curve(c), part) => match (c, part) {
            (Curve2D::Line { a, .. }, Part::Start) => *a += by,
            (Curve2D::Line { b, .. }, Part::End) => *b += by,
            (Curve2D::Line { a, b }, _) => {
                *a += by;
                *b += by;
            }
            (Curve2D::Circle { c, .. }, _)
            | (Curve2D::Arc { c, .. }, _)
            | (Curve2D::Ellipse { c, .. }, _) => *c += by,
            (Curve2D::Polyline { verts, .. }, Part::Vertex(i)) => {
                if let Some(v) = verts.get_mut(i as usize) {
                    v.0 += by;
                }
            }
            (Curve2D::Polyline { verts, .. }, _) => {
                for v in verts {
                    v.0 += by;
                }
            }
            (Curve2D::Spline(s), _) => {
                let fit: Vec<DVec2> = s.fit.iter().map(|p| *p + by).collect();
                if fit.is_empty() {
                    for p in &mut s.ctrl {
                        *p += by;
                    }
                } else {
                    *s = Spline::through(&fit);
                }
            }
        },
        _ => {}
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct DraftConstructionParams {
    pub ids: Vec<u32>,
    /// Construction (guides, bounding nothing) or not.
    pub on: bool,
}

impl Default for DraftConstructionParams {
    fn default() -> Self {
        Self {
            ids: Vec::new(),
            on: true,
        }
    }
}

/// Makes entities construction — guides that bound no region and are not
/// printed — or ordinary again.
pub struct DraftConstruction;

impl Operator for DraftConstruction {
    type Params = DraftConstructionParams;
    fn id() -> &'static str {
        "draft.construction"
    }
    fn label() -> &'static str {
        "Construction"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        edit(doc, |d| {
            for i in &params.ids {
                if let Some(e) = d.entity_mut(EntityId(*i)) {
                    e.construction = params.on;
                }
            }
            Ok(())
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftUnconstrainParams {
    /// The constraint's place in the drawing's list.
    pub index: u32,
}

/// Lets go of one constraint.
pub struct DraftUnconstrain;

impl Operator for DraftUnconstrain {
    type Params = DraftUnconstrainParams;
    fn id() -> &'static str {
        "draft.unconstrain"
    }
    fn label() -> &'static str {
        "Remove Constraint"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        edit(doc, |d| {
            let i = params.index as usize;
            if i >= d.constraints.len() {
                return Err(OpError::Failed(format!("no constraint {i}")));
            }
            d.constraints.remove(i);
            Ok(())
        })
    }
}

// --- editing ----------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftTrimParams {
    /// The curve to trim.
    #[param(hidden)]
    pub id: u32,
    /// A point on the piece to take away: between the crossings either
    /// side of it, or to the curve's end when there is none that side.
    /// Where it was clicked, so not a number to adjust afterwards: moved,
    /// it names another piece or none, and the curve came apart wrong.
    #[param(unit = "length", hidden)]
    pub at: [f64; 3],
}

/// Cuts away the piece of a curve between the crossings either side of a
/// point, as AutoCAD's TRIM does where it is clicked. What is left keeps
/// the entity's id (its first piece) and the rest are new.
pub struct DraftTrim;

impl Operator for DraftTrim {
    type Params = DraftTrimParams;
    fn id() -> &'static str {
        "draft.trim"
    }
    fn label() -> &'static str {
        "Trim"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let target = EntityId(params.id);
        let at = xy(params.at);
        edit(doc, |d| {
            let (keep, _) = trim_plan(d, target, at)?;
            // The constraints on the old curve no longer mean what they
            // did. What is left of it is still what it was — on its layer,
            // in its line, a construction line still one: made plain, the
            // rest of a trimmed centre line bounded regions — and its ends
            // are joined again to whatever else ends there, or the outline
            // it was part of came apart at the end the trim never touched.
            let old = d.entity(target).cloned();
            let first = d.counters().0;
            d.remove(&[target]);
            for piece in keep {
                let id = d.add_curve(piece);
                if let (Some(old), Some(e)) = (&old, d.entity_mut(id)) {
                    let kind = e.kind.clone();
                    *e = kreate_scene::drawing::Entity {
                        id,
                        kind,
                        ..old.clone()
                    };
                }
            }
            join_new(d, first);
            Ok(())
        })
    }
}

/// What trimming curve `target` at `at` leaves of it, and the piece it
/// takes away — what the trim tool shows before the click.
pub fn trim_plan(
    d: &Drawing,
    target: EntityId,
    at: DVec2,
) -> Result<(Vec<Curve2D>, Curve2D), OpError> {
    let curve = d
        .curve(target)
        .cloned()
        .ok_or_else(|| OpError::Failed(format!("{} is not a curve", target.0)))?;
    let (lo, hi) = curve.domain();
    // Where everything else crosses it.
    let mut cuts: Vec<f64> = Vec::new();
    for e in &d.entities {
        if e.id == target {
            continue;
        }
        if let EntityKind::Curve(other) = &e.kind {
            for hit in kreate_geom2d::intersect(&curve, other) {
                match hit {
                    kreate_geom2d::Intersection::Point { ta, .. } => cuts.push(ta),
                    kreate_geom2d::Intersection::Overlap { a, .. } => cuts.extend([a.0, a.1]),
                }
            }
        }
    }
    let (t, _) = curve.closest(at);
    let below = cuts
        .iter()
        .copied()
        .filter(|c| *c < t - 1e-9)
        .fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.max(c))));
    let above = cuts
        .iter()
        .copied()
        .filter(|c| *c > t + 1e-9)
        .fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.min(c))));
    match (below, above, curve.is_closed()) {
        (None, None, _) => Err(OpError::Failed(
            "nothing crosses it: delete it instead".into(),
        )),
        // A closed curve cut at least twice: the rest of it, the long way
        // round.
        (Some(b), Some(a), true) => Ok((vec![curve.sub(a, b)], curve.sub(b, a))),
        (None, Some(a), true) | (Some(a), None, true) => {
            // Crossed on one side only of the seam: the other side's
            // crossing is the outermost one.
            let (from, to) = if below.is_none() {
                (a, cuts.iter().copied().fold(f64::MIN, f64::max))
            } else {
                (cuts.iter().copied().fold(f64::MAX, f64::min), a)
            };
            if (from - to).abs() < 1e-12 {
                return Err(OpError::Failed(
                    "a closed curve is trimmed between two crossings".into(),
                ));
            }
            Ok((vec![curve.sub(from, to)], curve.sub(to, from)))
        }
        (b, a, false) => {
            // What is left at each end, if anything is: a curve crossed
            // right at its end — a rectangle's side at its corner — keeps
            // nothing there, where it had kept a piece of no length, seen as
            // a lone point once the rest had gone.
            let least = curve.length() * 1e-9;
            let mut keep = Vec::new();
            if let Some(b) = b {
                keep.push(curve.sub(lo, b));
            }
            if let Some(a) = a {
                keep.push(curve.sub(a, hi));
            }
            keep.retain(|piece| piece.length() > least);
            Ok((keep, curve.sub(b.unwrap_or(lo), a.unwrap_or(hi))))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftOffsetParams {
    /// The curve, when there is one.
    #[param(hidden)]
    pub id: u32,
    /// The curves, when there are several: one step for them all, so the
    /// distance changed afterwards moves every copy.
    #[param(hidden)]
    pub ids: Vec<u32>,
    /// How far, in metres. Negative goes to the other side.
    #[param(unit = "length")]
    pub distance: f64,
    /// A point on the side to offset to.
    #[param(unit = "length", hidden)]
    pub toward: [f64; 3],
}

/// A copy of a curve a distance away, on the side of a point.
pub struct DraftOffset;

impl Operator for DraftOffset {
    type Params = DraftOffsetParams;
    fn id() -> &'static str {
        "draft.offset"
    }
    fn label() -> &'static str {
        "Offset"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let toward = xy(params.toward);
        if params.distance == 0.0 || !params.distance.is_finite() {
            return Err(OpError::Failed("an offset needs a distance".into()));
        }
        let ids = if params.ids.is_empty() {
            vec![params.id]
        } else {
            params.ids.clone()
        };
        edit(doc, |d| {
            offset_chains(d, &ids, params.distance, toward)?;
            Ok(())
        })
    }
}

/// The curves `ids` offset `distance` toward `toward`, as Fusion offsets:
/// curves joined end to end are one chain, offset to one side together, and
/// the copies meet at their corners again — lines where they cross, other
/// curves trimmed where they cross or joined round the old corner by an arc.
/// A negative distance goes to the other side. The new curves' ids.
fn offset_chains(
    d: &mut Drawing,
    ids: &[u32],
    distance: f64,
    toward: DVec2,
) -> Result<Vec<EntityId>, OpError> {
    let mut curves: Vec<(EntityId, Curve2D)> = Vec::new();
    for id in ids {
        let c = d
            .curve(EntityId(*id))
            .cloned()
            .ok_or_else(|| OpError::Failed(format!("{id} is not a curve")))?;
        curves.push((EntityId(*id), c));
    }
    let mut made = Vec::new();
    for (chain, closed) in chains(curves) {
        made.extend(offset_chain(d, &chain, closed, distance, toward)?);
    }
    Ok(made)
}

/// What [`DraftOffset`] would add, for showing before it is done: the
/// curves, and nothing changed. Empty when the offset cannot be made.
pub fn offset_preview(d: &Drawing, ids: &[u32], distance: f64, toward: DVec2) -> Vec<Curve2D> {
    if distance == 0.0 || !distance.is_finite() {
        return Vec::new();
    }
    let mut trial = d.clone();
    match offset_chains(&mut trial, ids, distance, toward) {
        Ok(made) => made
            .iter()
            .filter_map(|id| trial.curve(*id).cloned())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Curves sorted into chains: each run end to start, turned round where it
/// was drawn the other way, and whether it closes on itself.
fn chains(mut left: Vec<(EntityId, Curve2D)>) -> Vec<(Vec<Curve2D>, bool)> {
    let same = |a: DVec2, b: DVec2| a.distance(b) <= 1e-9 * a.length().max(1.0);
    let mut out = Vec::new();
    while !left.is_empty() {
        let (_, first) = left.remove(0);
        let mut chain = vec![first];
        // On forward from the end, then back from the start.
        loop {
            let end = chain.last().unwrap().end();
            let Some(k) = left
                .iter()
                .position(|(_, c)| same(c.start(), end) || same(c.end(), end))
            else {
                break;
            };
            let (_, c) = left.remove(k);
            chain.push(if same(c.start(), end) {
                c
            } else {
                c.reversed()
            });
        }
        loop {
            let start = chain[0].start();
            let Some(k) = left
                .iter()
                .position(|(_, c)| same(c.start(), start) || same(c.end(), start))
            else {
                break;
            };
            let (_, c) = left.remove(k);
            chain.insert(
                0,
                if same(c.end(), start) {
                    c
                } else {
                    c.reversed()
                },
            );
        }
        let closed = chain.len() > 1 && same(chain[0].start(), chain.last().unwrap().end())
            || chain.len() == 1 && chain[0].is_closed();
        out.push((chain, closed));
    }
    out
}

fn offset_chain(
    d: &mut Drawing,
    chain: &[Curve2D],
    closed: bool,
    distance: f64,
    toward: DVec2,
) -> Result<Vec<EntityId>, OpError> {
    let tol = distance.abs() * 1e-3;
    let side = |s: f64| -> Option<Vec<Curve2D>> {
        chain
            .iter()
            .map(|c| c.offset(s * distance.abs(), tol))
            .collect()
    };
    let near = |set: &Option<Vec<Curve2D>>| {
        set.as_ref().map_or(f64::MAX, |set| {
            set.iter()
                .map(|c| c.closest(toward).1.distance(toward))
                .fold(f64::MAX, f64::min)
        })
    };
    let (left, right) = (side(1.0), side(-1.0));
    let toward_left = near(&left) <= near(&right);
    let (pieces, sign) = if toward_left == (distance > 0.0) {
        (left, 1.0)
    } else {
        (right, -1.0)
    };
    let Some(mut pieces) = pieces else {
        return Err(OpError::Failed("nothing is left that far in".into()));
    };
    let n = pieces.len();
    let joints = if closed { n } else { n.saturating_sub(1) };
    let mut extra: Vec<(usize, Curve2D)> = Vec::new();
    for k in 0..joints {
        let j = (k + 1) % n;
        if n < 2 {
            break;
        }
        let corner = chain[k].end();
        let (a, b) = (pieces[k].clone(), pieces[j].clone());
        if a.end().distance(b.start()) <= 1e-9 * corner.length().max(1.0) {
            continue;
        }
        if let (Curve2D::Line { a: a0, b: a1 }, Curve2D::Line { a: b0, b: b1 }) = (&a, &b) {
            // Two lines: each runs on, or stops short, to where they cross.
            let (u, v) = (*a1 - *a0, *b1 - *b0);
            let den = u.perp_dot(v);
            if den.abs() > 1e-15 {
                let t = (*b0 - *a0).perp_dot(v) / den;
                let x = *a0 + u * t;
                pieces[k] = Curve2D::Line { a: *a0, b: x };
                pieces[j] = Curve2D::Line { a: x, b: *b1 };
                continue;
            }
        }
        // Crossing near the corner: both cut back to it.
        let hit = kreate_geom2d::intersect(&a, &b)
            .into_iter()
            .filter_map(|h| match h {
                kreate_geom2d::Intersection::Point { p, ta, tb } => Some((p, ta, tb)),
                _ => None,
            })
            .min_by(|x, y| x.0.distance(corner).total_cmp(&y.0.distance(corner)));
        if let Some((_, ta, tb)) = hit {
            pieces[k] = a.sub(a.domain().0, ta);
            pieces[j] = b.sub(tb, b.domain().1);
            continue;
        }
        // Apart: round the old corner, the offset of a sharp point.
        let (s, e) = (a.end() - corner, b.start() - corner);
        let mut sweep = s.perp_dot(e).atan2(s.dot(e));
        // The arc goes round the outside of the corner, the side offset to.
        if sweep.signum() != sign && sweep != 0.0 {
            sweep -= sign * std::f64::consts::TAU;
        }
        extra.push((
            k,
            Curve2D::Arc {
                c: corner,
                r: distance.abs(),
                start: s.to_angle(),
                sweep,
            },
        ));
    }
    // In chain order, the corner arcs after the piece they follow.
    let mut ordered: Vec<Curve2D> = Vec::new();
    for (k, p) in pieces.into_iter().enumerate() {
        ordered.push(p);
        ordered.extend(
            extra
                .iter()
                .filter(|(i, _)| *i == k)
                .map(|(_, c)| c.clone()),
        );
    }
    let ids: Vec<EntityId> = ordered.iter().map(|c| d.add_curve(c.clone())).collect();
    let m = ids.len();
    let links = if closed { m } else { m.saturating_sub(1) };
    for k in 0..links {
        if m < 2 {
            break;
        }
        d.constraints.push(Constraint::Coincident(
            EntityRef::at(ids[k], Part::End),
            EntityRef::at(ids[(k + 1) % m], Part::Start),
        ));
    }
    Ok(ids)
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftFilletParams {
    #[param(hidden)]
    pub a: u32,
    #[param(hidden)]
    pub b: u32,
    #[param(unit = "length", min = 0.0)]
    pub radius: f64,
    /// Where each was picked: which corner is rounded.
    #[param(unit = "length", hidden)]
    pub near_a: [f64; 3],
    #[param(unit = "length", hidden)]
    pub near_b: [f64; 3],
}

/// Rounds the corner between two lines, arcs or circles: an arc tangent to
/// both, each trimmed back to where it touches.
pub struct DraftFillet;

impl Operator for DraftFillet {
    type Params = DraftFilletParams;
    fn id() -> &'static str {
        "draft.fillet"
    }
    fn label() -> &'static str {
        "Fillet"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let (ia, ib) = (EntityId(params.a), EntityId(params.b));
        let (pa, pb) = (xy(params.near_a), xy(params.near_b));
        edit(doc, |d| {
            let (Some(a), Some(b)) = (d.curve(ia).cloned(), d.curve(ib).cloned()) else {
                return Err(OpError::Failed("a fillet joins two curves".into()));
            };
            let f = kreate_geom2d::fillet(&a, pa, &b, pb, params.radius)
                .ok_or_else(|| OpError::Failed("that radius does not fit the corner".into()))?;
            // Each kept from its picked side to where the arc touches it.
            let trim = |c: &Curve2D, t: f64, near: DVec2| -> Curve2D {
                let (lo, hi) = c.domain();
                let (tn, _) = c.closest(near);
                if c.is_closed() {
                    return c.clone();
                }
                if tn < t {
                    c.sub(lo, t)
                } else {
                    c.sub(t, hi)
                }
            };
            let (na, nb) = (trim(&a, f.ta, pa), trim(&b, f.tb, pb));
            if let Some(e) = d.entity_mut(ia) {
                e.kind = EntityKind::Curve(na);
            }
            if let Some(e) = d.entity_mut(ib) {
                e.kind = EntityKind::Curve(nb);
            }
            // The corner's old meeting no longer holds: what joined the two
            // there now joins each to the arc.
            d.constraints.retain(|c| {
                !matches!(c, Constraint::Coincident(x, y)
                    if (x.entity == ia && y.entity == ib) || (x.entity == ib && y.entity == ia))
            });
            let (lo, hi) = f.arc.domain();
            let label = f.arc.point((lo + hi) * 0.5);
            let arc = d.add_curve(f.arc);
            d.constraints.push(Constraint::Tangent(ia, arc));
            d.constraints.push(Constraint::Tangent(ib, arc));
            // And each trimmed end on the arc's end it meets: tangency is
            // to a line's whole length, and without this a radius changed
            // afterwards left the lines ending where the old arc had been.
            for curve in [ia, ib] {
                edit_tools::drop_length_dimensions(d, curve);
                let mut nearest: Option<(f64, Part, Part)> = None;
                for end in [Part::Start, Part::End] {
                    for arc_end in [Part::Start, Part::End] {
                        let (Some(p), Some(q)) = (
                            d.point_of(EntityRef::at(curve, end)),
                            d.point_of(EntityRef::at(arc, arc_end)),
                        ) else {
                            continue;
                        };
                        let gap = p.distance(q);
                        if nearest.is_none_or(|n| gap < n.0) {
                            nearest = Some((gap, end, arc_end));
                        }
                    }
                }
                if let Some((gap, end, arc_end)) = nearest {
                    if gap <= 1e-6 {
                        d.constraints.push(Constraint::Coincident(
                            EntityRef::at(curve, end),
                            EntityRef::at(arc, arc_end),
                        ));
                    }
                }
            }
            // The radius stays a driving dimension, so the round can be
            // made larger or smaller afterwards as any other size is.
            d.add(EntityKind::Dimension(Dimension {
                kind: DimKind::Radius,
                refs: vec![EntityRef::whole(arc)],
                text_at: label,
                style: String::new(),
                driving: true,
                value: params.radius,
                text: None,
                tolerance: None,
            }));
            Ok(())
        })
    }
}

/// Closed outlines into the active drawing, each one polyline: a text's
/// letters, a face's edges.
pub fn add_outlines(doc: &mut DocMut<'_>, rings: Vec<Vec<DVec2>>) -> Result<OpResult, OpError> {
    draw(doc, |d| {
        for ring in rings.into_iter().filter(|r| r.len() >= 3) {
            d.add_curve(Curve2D::Polyline {
                verts: ring.into_iter().map(|p| (p, 0.0)).collect(),
                closed: true,
            });
        }
        Ok(())
    })
}

// --- more shapes ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct DraftPolygonParams {
    #[param(unit = "length")]
    pub centre: [f64; 3],
    /// From the centre to a corner.
    #[param(unit = "length", min = 0.0)]
    pub radius: f64,
    #[param(min = 3.0, max = 64.0)]
    pub sides: u32,
    /// The first corner's direction from the centre, radians.
    #[param(unit = "angle")]
    pub rotation: f64,
}

impl Default for DraftPolygonParams {
    fn default() -> Self {
        Self {
            centre: [0.0; 3],
            radius: 0.01,
            sides: 6,
            rotation: 0.0,
        }
    }
}

/// A regular polygon: its sides held equal and its corners on a
/// construction circle, so one dimension sizes it.
pub struct DraftPolygon;

impl Operator for DraftPolygon {
    type Params = DraftPolygonParams;
    fn id() -> &'static str {
        "draft.polygon"
    }
    fn label() -> &'static str {
        "Polygon"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if params.radius <= 0.0 || !params.radius.is_finite() {
            return Err(OpError::Failed("a polygon needs a size".into()));
        }
        let n = params.sides.clamp(3, 64);
        let c = xy(params.centre);
        let corners: Vec<DVec2> = (0..n)
            .map(|k| {
                let a = params.rotation + std::f64::consts::TAU * k as f64 / n as f64;
                c + DVec2::from_angle(a) * params.radius
            })
            .collect();
        draw(doc, |d| {
            let sides = chain(d, &corners, true);
            let ring = d.add_curve(Curve2D::Circle {
                c,
                r: params.radius,
            });
            if let Some(e) = d.entity_mut(ring) {
                e.construction = true;
            }
            for (k, s) in sides.iter().enumerate() {
                d.constraints
                    .push(Constraint::PointOn(EntityRef::at(*s, Part::Start), ring));
                if k > 0 {
                    d.constraints.push(Constraint::Equal(sides[0], *s));
                }
            }
            Ok(())
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftSlotParams {
    /// One end's centre.
    #[param(unit = "length")]
    pub a: [f64; 3],
    /// The other's.
    #[param(unit = "length")]
    pub b: [f64; 3],
    #[param(unit = "length", min = 0.0)]
    pub width: f64,
}

/// A slot: two straight sides and a half circle round each end, tangent
/// where they meet and the ends one radius.
pub struct DraftSlot;

impl Operator for DraftSlot {
    type Params = DraftSlotParams;
    fn id() -> &'static str {
        "draft.slot"
    }
    fn label() -> &'static str {
        "Slot"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let (a, b) = (xy(params.a), xy(params.b));
        let r = params.width * 0.5;
        if r <= 0.0 || !r.is_finite() || a.distance(b) < 1e-12 {
            return Err(OpError::Failed("a slot needs a length and a width".into()));
        }
        let n = (b - a).normalize().perp() * r;
        let pi = std::f64::consts::PI;
        draw(doc, |d| {
            let side1 = d.add_curve(Curve2D::Line { a: a + n, b: b + n });
            let end_b = d.add_curve(Curve2D::Arc {
                c: b,
                r,
                start: n.to_angle(),
                sweep: -pi,
            });
            let side2 = d.add_curve(Curve2D::Line { a: b - n, b: a - n });
            let end_a = d.add_curve(Curve2D::Arc {
                c: a,
                r,
                start: (-n).to_angle(),
                sweep: -pi,
            });
            let ring = [side1, end_b, side2, end_a];
            for k in 0..4 {
                let (x, y) = (ring[k], ring[(k + 1) % 4]);
                d.constraints.push(Constraint::Coincident(
                    EntityRef::at(x, Part::End),
                    EntityRef::at(y, Part::Start),
                ));
                d.constraints.push(Constraint::Tangent(x, y));
            }
            d.constraints.push(Constraint::Equal(end_a, end_b));
            Ok(())
        })
    }
}

// --- moving and copying -------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftMoveParams {
    pub ids: Vec<u32>,
    #[param(unit = "length")]
    pub offset: [f64; 3],
}

/// Moves entities whole. What holds them has its say: held geometry goes
/// as near as the constraints let it, and what is joined to it follows.
pub struct DraftMove;

impl Operator for DraftMove {
    type Params = DraftMoveParams;
    fn id() -> &'static str {
        "draft.move"
    }
    fn label() -> &'static str {
        "Move"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let id = need_drawing(doc.document())?;
        let mut d = doc
            .document()
            .object(id)
            .and_then(|o| o.drawing.as_deref())
            .cloned()
            .expect("a drawing");
        let ids: Vec<EntityId> = params.ids.iter().map(|i| EntityId(*i)).collect();
        known(
            &d,
            &ids.iter().map(|i| EntityRef::whole(*i)).collect::<Vec<_>>(),
        )?;
        let by = xy(params.offset);
        // Free entities go exactly; held ones through the solver.
        let (holding, free): (Vec<EntityId>, Vec<EntityId>) =
            ids.iter().partition(|i| held(&d, **i));
        for i in &free {
            translate_part(&mut d, EntityRef::whole(*i), by);
        }
        if !holding.is_empty() {
            let drags: Vec<kreate_scene::drawing_solve::Drag> = holding
                .iter()
                .flat_map(|i| d.parts(*i))
                .map(|(at, p)| kreate_scene::drawing_solve::Drag { at, to: p + by })
                .collect();
            d.solve_dragging(&drags);
        }
        doc.document_mut()
            .object_mut(id)
            .expect("the drawing")
            .drawing = Some(Box::new(d));
        Ok(OpResult::Finished)
    }
}

/// Copies of entities moved by each of `moves`, with the constraints that
/// hold the originals among themselves held on each copy too. The copies'
/// ids.
fn copy_moved(d: &mut Drawing, ids: &[EntityId], moves: &[glam::DAffine2]) -> Vec<EntityId> {
    let mut made = Vec::new();
    for m in moves {
        let mut map: Vec<(EntityId, EntityId)> = Vec::new();
        for id in ids {
            let Some(e) = d.entity(*id).cloned() else {
                continue;
            };
            let kind = match e.kind {
                EntityKind::Point(p) => EntityKind::Point(m.transform_point2(p)),
                EntityKind::Curve(c) => EntityKind::Curve(c.transformed(m)),
                EntityKind::Text(mut t) => {
                    t.at = m.transform_point2(t.at);
                    let (x, y) = (m.matrix2.x_axis, m.matrix2.y_axis);
                    t.height *= x.perp_dot(y).abs().sqrt();
                    // Mirrored, it reads the same way round, turned back.
                    t.rotation = if x.perp_dot(y) < 0.0 {
                        let along = m.matrix2 * DVec2::from_angle(t.rotation);
                        along.to_angle() + std::f64::consts::PI
                    } else {
                        t.rotation + x.to_angle()
                    };
                    EntityKind::Text(t)
                }
                EntityKind::Dimension(_) => continue,
            };
            let copy = d.add(kind);
            if let Some(c) = d.entity_mut(copy) {
                c.layer = e.layer;
                c.color = e.color;
                c.linetype = e.linetype;
                c.lineweight = e.lineweight;
                c.construction = e.construction;
            }
            map.push((*id, copy));
            made.push(copy);
        }
        let to = |i: EntityId| map.iter().find(|(a, _)| *a == i).map(|(_, b)| *b);
        let to_ref = |r: EntityRef| to(r.entity).map(|e| EntityRef::at(e, r.part));
        let inner: Vec<Constraint> = d
            .constraints
            .iter()
            .filter_map(|c| {
                use Constraint::*;
                Some(match c {
                    Coincident(a, b) => Coincident(to_ref(*a)?, to_ref(*b)?),
                    Parallel(a, b) => Parallel(to(*a)?, to(*b)?),
                    Perpendicular(a, b) => Perpendicular(to(*a)?, to(*b)?),
                    Tangent(a, b) => Tangent(to(*a)?, to(*b)?),
                    Equal(a, b) => Equal(to(*a)?, to(*b)?),
                    Concentric(a, b) => Concentric(to(*a)?, to(*b)?),
                    Smooth(a, b) => Smooth(to(*a)?, to(*b)?),
                    PointOn(p, c) => PointOn(to_ref(*p)?, to(*c)?),
                    Midpoint(p, c) => Midpoint(to_ref(*p)?, to(*c)?),
                    Symmetric(a, b, l) => Symmetric(to_ref(*a)?, to_ref(*b)?, to(*l)?),
                    // Level and upright, and held places, do not survive a
                    // turn; they are left to the person.
                    Horizontal(..) | Vertical(..) | Fixed(..) => return None,
                })
            })
            .collect();
        d.constraints.extend(inner);
    }
    made
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DraftMirrorParams {
    #[param(hidden)]
    pub ids: Vec<u32>,
    /// The line to mirror across, by its id.
    #[param(hidden)]
    pub axis: u32,
    /// The mirror line moved square to itself by this much, before the
    /// copy is made: the copy lands twice as far, so the gap between the
    /// two is set here. Positive away from what is mirrored.
    #[param(unit = "length")]
    pub distance: f64,
}

/// Copies of entities mirrored across a line.
pub struct DraftMirror;

impl Operator for DraftMirror {
    type Params = DraftMirrorParams;
    fn id() -> &'static str {
        "draft.mirror"
    }
    fn label() -> &'static str {
        "Mirror"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let ids: Vec<EntityId> = params
            .ids
            .iter()
            .map(|i| EntityId(*i))
            .filter(|i| i.0 != params.axis)
            .collect();
        edit(doc, |d| {
            let Some(Curve2D::Line { a, b }) = d.curve(EntityId(params.axis)).cloned() else {
                return Err(OpError::Failed("a mirror's axis is a line".into()));
            };
            let u = (b - a).normalize_or_zero();
            if u == DVec2::ZERO {
                return Err(OpError::Failed("a mirror's axis is a line".into()));
            }
            // Moved away from what is mirrored: the side its middle is not.
            let a = if params.distance != 0.0 {
                let side = DVec2::new(-u.y, u.x);
                let middle = ids
                    .iter()
                    .filter_map(|i| d.curve(*i))
                    .map(|c| {
                        let (lo, hi) = c.bounds();
                        (lo + hi) * 0.5
                    })
                    .fold((DVec2::ZERO, 0.0), |(s, n), p| (s + p, n + 1.0));
                let middle = if middle.1 > 0.0 {
                    middle.0 / middle.1
                } else {
                    a
                };
                let away = if (middle - a).dot(side) > 0.0 {
                    -side
                } else {
                    side
                };
                a + away * params.distance
            } else {
                a
            };
            // Reflection across the line through `a` along `u`.
            let r = glam::DMat2::from_cols(
                DVec2::new(2.0 * u.x * u.x - 1.0, 2.0 * u.x * u.y),
                DVec2::new(2.0 * u.x * u.y, 2.0 * u.y * u.y - 1.0),
            );
            let m = glam::DAffine2::from_mat2_translation(r, a - r * a);
            copy_moved(d, &ids, &[m]);
            Ok(())
        })
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct DraftPatternParams {
    pub ids: Vec<u32>,
    /// In rows and columns, round a centre, or along a path.
    #[param(variants("rectangular", "circular", "path"))]
    pub kind: u32,
    /// The curves the copies follow, for a pattern along a path: one curve,
    /// or several joined end to end.
    #[param(hidden)]
    pub path: Vec<u32>,
    /// Along a path, each copy turned as the path turns.
    pub align: bool,
    /// How many along the first direction — or round the circle — the
    /// original counted.
    #[param(min = 1.0, max = 500.0)]
    pub count: u32,
    /// The step along the drawing's X.
    #[param(unit = "length")]
    pub spacing: f64,
    #[param(min = 1.0, max = 500.0)]
    pub count2: u32,
    /// The step along the drawing's Y.
    #[param(unit = "length")]
    pub spacing2: f64,
    /// What a circular pattern turns round.
    #[param(unit = "length")]
    pub centre: [f64; 3],
    /// How far round a circular pattern goes. A full turn puts the copies
    /// evenly round it; less, the last copy lands on the angle.
    #[param(unit = "angle")]
    pub angle: f64,
}

impl Default for DraftPatternParams {
    fn default() -> Self {
        let p = crate::ops::sketch_draw::PatternParams::default();
        Self {
            ids: Vec::new(),
            path: Vec::new(),
            align: true,
            kind: p.kind,
            count: p.count,
            spacing: p.spacing,
            count2: p.count2,
            spacing2: p.spacing2,
            centre: p.centre,
            angle: p.angle,
        }
    }
}

impl DraftPatternParams {
    /// Where each copy goes in drawing `d`, the original's place left out.
    pub fn moves_in(&self, d: &Drawing) -> Vec<glam::DAffine2> {
        if self.kind == 2 {
            path_moves(d, &self.path, self.count, self.spacing, self.align)
        } else {
            self.moves()
        }
    }

    /// Where each copy goes, the original's place left out: the kinds that
    /// need no drawing to say.
    pub fn moves(&self) -> Vec<glam::DAffine2> {
        crate::ops::sketch_draw::pattern_moves(&crate::ops::sketch_draw::PatternParams {
            points: Vec::new(),
            lines: Vec::new(),
            kind: self.kind,
            count: self.count,
            spacing: self.spacing,
            count2: self.count2,
            spacing2: self.spacing2,
            centre: self.centre,
            angle: self.angle,
        })
    }
}

/// How far what a pattern along a path repeats has to move to sit on the
/// path: from the middle of `ids` — of the box round them — to the path's
/// start. `None` with nothing to repeat or no path; what is itself part of
/// the path is not counted.
pub fn path_seat(d: &Drawing, ids: &[u32], path: &[u32]) -> Option<DVec2> {
    let curves: Vec<(EntityId, Curve2D)> = path
        .iter()
        .filter_map(|i| Some((EntityId(*i), d.curve(EntityId(*i))?.clone())))
        .collect();
    let start = chains(curves).into_iter().next()?.0.first()?.start();
    let mut lo = DVec2::splat(f64::INFINITY);
    let mut hi = DVec2::splat(f64::NEG_INFINITY);
    for id in ids.iter().filter(|i| !path.contains(i)) {
        let Some(e) = d.entity(EntityId(*id)) else {
            continue;
        };
        let (a, b) = match &e.kind {
            EntityKind::Curve(c) => c.bounds(),
            EntityKind::Point(p) => (*p, *p),
            EntityKind::Text(t) => (t.at, t.at),
            EntityKind::Dimension(_) => continue,
        };
        lo = lo.min(a);
        hi = hi.max(b);
    }
    (lo.is_finite() && hi.is_finite()).then(|| start - (lo + hi) * 0.5)
}

/// Where the copies of a pattern along a path go: the path's curves — one,
/// or several joined end to end, taken in order from one end — walked from
/// its start, a copy at each step. `spacing` apart when it is given, as
/// many as `count` and the path's length allow; else `count` of them spread
/// over the whole path, the last on its end (or, round a closed path,
/// evenly). Each move takes what stands at the path's start to its place
/// along it, turned as the path has turned when `align`. The original's own
/// place is left out.
pub fn path_moves(
    d: &Drawing,
    path: &[u32],
    count: u32,
    spacing: f64,
    align: bool,
) -> Vec<glam::DAffine2> {
    use glam::DAffine2;
    let curves: Vec<(EntityId, Curve2D)> = path
        .iter()
        .filter_map(|i| Some((EntityId(*i), d.curve(EntityId(*i))?.clone())))
        .collect();
    let Some((chain, closed)) = chains(curves).into_iter().next() else {
        return Vec::new();
    };
    // The path as points close enough to it, and how far along each is.
    let length: f64 = chain.iter().map(Curve2D::length).sum();
    if !length.is_finite() || length <= 1e-12 {
        return Vec::new();
    }
    let mut points: Vec<DVec2> = Vec::new();
    for curve in &chain {
        for p in curve.tessellate(length * 1e-5) {
            if points.last().is_none_or(|q| q.distance(p) > length * 1e-9) {
                points.push(p);
            }
        }
    }
    if points.len() < 2 {
        return Vec::new();
    }
    let mut along = vec![0.0];
    for w in points.windows(2) {
        along.push(along.last().unwrap() + w[0].distance(w[1]));
    }
    let total = *along.last().unwrap();
    // Where a distance along it is, and the way the path runs there.
    let place = |s: f64| {
        let s = s.clamp(0.0, total);
        let k = along.partition_point(|a| *a < s).clamp(1, points.len() - 1);
        let (a, b) = (points[k - 1], points[k]);
        let span = along[k] - along[k - 1];
        let t = if span > 0.0 {
            (s - along[k - 1]) / span
        } else {
            0.0
        };
        (a.lerp(b, t), (b - a).normalize_or_zero())
    };
    let n = count.clamp(1, 500);
    let steps: Vec<f64> = if spacing.is_finite() && spacing > 0.0 {
        (1..n)
            .map(|k| spacing * f64::from(k))
            .take_while(|s| {
                if closed {
                    *s < total - total * 1e-9
                } else {
                    *s <= total + total * 1e-9
                }
            })
            .collect()
    } else if closed {
        (1..n)
            .map(|k| total * f64::from(k) / f64::from(n))
            .collect()
    } else if n >= 2 {
        (1..n)
            .map(|k| total * f64::from(k) / f64::from(n - 1))
            .collect()
    } else {
        Vec::new()
    };
    let (start, heading) = place(0.0);
    steps
        .into_iter()
        .map(|s| {
            let (at, way) = place(s);
            let turn = if align { heading.angle_to(way) } else { 0.0 };
            DAffine2::from_translation(at)
                * DAffine2::from_angle(turn)
                * DAffine2::from_translation(-start)
        })
        .collect()
}

/// Copies of entities in rows and columns, round a centre, or along a path.
pub struct DraftPattern;

impl Operator for DraftPattern {
    type Params = DraftPatternParams;
    fn id() -> &'static str {
        "draft.pattern"
    }
    fn label() -> &'static str {
        "Pattern"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_drawing(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let ids: Vec<EntityId> = params.ids.iter().map(|i| EntityId(*i)).collect();
        edit(doc, |d| {
            let moves = params.moves_in(d);
            if moves.len() > 5000 {
                return Err(OpError::Failed("that is too many copies".into()));
            }
            if params.kind == 2 && moves.is_empty() {
                return Err(OpError::Failed(
                    "a pattern along a path needs a path: a curve, or curves end to end".into(),
                ));
            }
            // Along a path, the pattern is on the path: what is repeated is
            // first put with its middle on the path's start, and the copies
            // go on from there. Left where it stood, the copies traced the
            // path's shape beside it, off the path by however far it was.
            if params.kind == 2 {
                if let Some(by) = path_seat(d, &params.ids, &params.path) {
                    for id in &ids {
                        translate_part(d, EntityRef::whole(*id), by);
                    }
                }
            }
            copy_moved(d, &ids, &moves);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::{Mode, OperatorRegistry};
    use kreate_reflect::{PropertyMap, PropertyValue};

    struct Bench {
        registry: OperatorRegistry,
        history: History,
        doc: Document,
    }

    impl Bench {
        fn new() -> Bench {
            let mut registry = OperatorRegistry::new();
            crate::register_builtin(&mut registry);
            Bench {
                registry,
                history: History::new(),
                doc: Document::new(),
            }
        }
        fn run(&mut self, line: &str) -> Result<OpResult, OpError> {
            let call = crate::script::parse_call(&self.registry, line)
                .unwrap_or_else(|e| panic!("{line}: {e}"));
            self.history.dispatch(
                &self.registry,
                &mut self.doc,
                &Context { mode: Mode::Object },
                call.op_id,
                &call.params,
            )
        }
        fn drawing(&self) -> &Drawing {
            let id = active_drawing(&self.doc).expect("a drawing");
            self.doc.object(id).unwrap().drawing.as_deref().unwrap()
        }
    }

    fn has(d: &Drawing, f: impl Fn(&Constraint) -> bool) -> bool {
        d.constraints.iter().any(f)
    }

    fn dims(d: &Drawing) -> Vec<(DimKind, f64)> {
        d.entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Dimension(x) => Some((x.kind, x.value)),
                _ => None,
            })
            .collect()
    }

    /// Drawn onto a line's middle, a point is its midpoint; onto the rest
    /// of it, on it; onto a circle, on the circle.
    #[test]
    fn a_point_drawn_onto_a_curve_is_held_on_it() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.04, 0])").unwrap();
        b.run("draft.circle(centre=(0.1, 0, 0), radius=0.01)")
            .unwrap();
        b.run("draft.line(points=[0.02, 0, 0.02, 0.03])").unwrap();
        b.run("draft.line(points=[0.03, 0, 0.03, 0.03])").unwrap();
        b.run("draft.line(points=[0.11, 0, 0.11, 0.03])").unwrap();
        let d = b.drawing();
        assert!(has(
            d,
            |c| matches!(c, Constraint::Midpoint(r, l) if r.entity == EntityId(3) && *l == EntityId(1))
        ));
        assert!(has(
            d,
            |c| matches!(c, Constraint::PointOn(r, l) if r.entity == EntityId(4) && *l == EntityId(1))
        ));
        assert!(has(
            d,
            |c| matches!(c, Constraint::PointOn(r, l) if r.entity == EntityId(5) && *l == EntityId(2))
        ));
        // Held so: the base line dragged up, the uprights' feet come along.
        b.run("draft.drag(at=\"1.end\", to=(0.04, 0.01, 0))")
            .unwrap();
        let d = b.drawing();
        let foot = d.point_of(EntityRef::at(EntityId(3), Part::Start)).unwrap();
        let mid = d.point_of(EntityRef::at(EntityId(1), Part::Mid)).unwrap();
        assert!(foot.distance(mid) < 1e-7, "{foot} {mid}");
    }

    /// Typed values stay as dimensions: a line's length, a rectangle's
    /// width and height, a circle's diameter.
    #[test]
    fn typed_values_become_driving_dimensions() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.03, 0, 0.03, 0.02], dimensions=[1])")
            .unwrap();
        b.run("draft.rectangle(a=(0.1, 0, 0), b=(0.14, 0.02, 0), dimensioned=true)")
            .unwrap();
        b.run("draft.circle(centre=(0.2, 0, 0), radius=0.005, dimensioned=true)")
            .unwrap();
        let got = dims(b.drawing());
        let want = [
            (DimKind::Aligned, 0.02),
            (DimKind::Aligned, 0.04),
            (DimKind::Aligned, 0.02),
            (DimKind::Diameter, 0.01),
        ];
        assert_eq!(got.len(), 4, "{got:?}");
        for ((k, v), (wk, wv)) in got.iter().zip(want) {
            assert_eq!(*k, wk);
            assert!((v - wv).abs() < 1e-12, "{got:?}");
        }
    }

    /// A rectangle's sides offset together: four lines meeting at their
    /// corners, one region, as large as it should be either way.
    #[test]
    fn a_loop_offsets_with_its_corners_joined() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.rectangle(a=(0, 0, 0), b=(0.04, 0.02, 0))")
            .unwrap();
        b.run("draft.offset(ids=[1, 2, 3, 4], distance=0.005, toward=(0.02, 0.01, 0))")
            .unwrap();
        b.run("draft.offset(ids=[1, 2, 3, 4], distance=0.005, toward=(0.02, -0.01, 0))")
            .unwrap();
        let d = b.drawing();
        let a = areas(d);
        // Inside 0.03 × 0.01, the original 0.04 × 0.02, outside 0.05 × 0.03
        // with its corners square: three nested rings.
        assert_eq!(a.len(), 3, "{a:?}");
        assert!((a[0] - 0.0003).abs() < 1e-12, "{a:?}");
        assert!((a[1] - (0.0008 - 0.0003)).abs() < 1e-12, "{a:?}");
        assert!((a[2] - (0.0015 - 0.0008)).abs() < 1e-12, "{a:?}");
        let joins = d
            .constraints
            .iter()
            .filter(|c| matches!(c, Constraint::Coincident(x, _) if x.entity.0 > 4))
            .count();
        assert_eq!(joins, 8, "each copy's four corners held");
    }

    /// An open L offset outward meets at a square corner; a line and an arc
    /// apart are joined round the corner.
    #[test]
    fn an_open_chain_offsets_as_one() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.04, 0, 0.04, 0.03])")
            .unwrap();
        b.run("draft.offset(ids=[2, 1], distance=0.005, toward=(0.05, -0.01, 0))")
            .unwrap();
        let d = b.drawing();
        let corner = d.point_of(EntityRef::at(EntityId(3), Part::End)).unwrap();
        let other = d.point_of(EntityRef::at(EntityId(4), Part::Start)).unwrap();
        assert!(
            corner.distance(DVec2::new(0.045, -0.005)) < 1e-12,
            "{corner}"
        );
        assert!(corner.distance(other) < 1e-12);
    }

    fn areas(d: &Drawing) -> Vec<f64> {
        let mut a: Vec<f64> = d.regions(1e-9).iter().map(|r| r.area).collect();
        a.sort_by(f64::total_cmp);
        a
    }

    /// A line begun where another ended is joined to it: dragging the
    /// corner takes both.
    #[test]
    fn a_line_drawn_from_an_end_is_joined_to_it() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.02, 0])").unwrap();
        b.run("draft.line(points=[0.02, 0, 0.02, 0.01])").unwrap();
        assert!(b.drawing().constraints.iter().any(|c| matches!(
            c,
            Constraint::Coincident(x, y) if x.entity == EntityId(2) && y.entity == EntityId(1)
        )));
        b.run("draft.drag(at=\"2.start\", to=(0.03, 0.005, 0))")
            .unwrap();
        let d = b.drawing();
        let (e1, s2) = (
            d.point_of(EntityRef::at(EntityId(1), Part::End)).unwrap(),
            d.point_of(EntityRef::at(EntityId(2), Part::Start)).unwrap(),
        );
        assert!(e1.distance(s2) < 1e-9, "{e1} {s2}");
    }

    #[test]
    fn a_polygon_is_equal_sides_on_a_circle_and_sizes_by_one_number() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.polygon(centre=(0, 0, 0), radius=0.01, sides=6)")
            .unwrap();
        let hexagon = |r: f64| 1.5 * 3f64.sqrt() * r * r;
        let a = areas(b.drawing());
        assert_eq!(a.len(), 1);
        assert!((a[0] - hexagon(0.01)).abs() < 1e-12, "{a:?}");
        // The ring's size drives every side.
        b.run("draft.constrain(kind=\"fixed\", refs=\"7.center\")")
            .unwrap();
        b.run("draft.dimension(kind=\"radius\", refs=\"7\", value=0.02)")
            .unwrap();
        let a = areas(b.drawing());
        assert!((a[0] - hexagon(0.02)).abs() < 1e-9, "{a:?}");
    }

    #[test]
    fn a_slot_is_one_region_of_its_length_and_width() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.slot(a=(0, 0, 0), b=(0.03, 0, 0), width=0.01)")
            .unwrap();
        let a = areas(b.drawing());
        let want = 0.03 * 0.01 + std::f64::consts::PI * 0.005 * 0.005;
        assert_eq!(a.len(), 1);
        assert!((a[0] - want).abs() < want * 1e-6, "{a:?} {want}");
        // Held as drawn: solving moves nothing.
        let mut d = b.drawing().clone();
        assert!(d.solve().iter().all(|p| p.converged));
        assert!((areas(&d)[0] - want).abs() < want * 1e-6);
    }

    /// Moved whole; held in place, it stays.
    #[test]
    fn a_move_takes_entities_whole_unless_held() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.circle(centre=(0, 0, 0), radius=0.01)")
            .unwrap();
        b.run("draft.rectangle(a=(0.02, 0, 0), b=(0.03, 0.01, 0))")
            .unwrap();
        b.run("draft.move(ids=[1, 2, 3, 4, 5], offset=(0.01, 0.02, 0))")
            .unwrap();
        let d = b.drawing();
        assert_eq!(
            d.point_of(EntityRef::at(EntityId(1), Part::Center)),
            Some(DVec2::new(0.01, 0.02))
        );
        let corner = d.point_of(EntityRef::at(EntityId(2), Part::Start)).unwrap();
        assert!(corner.distance(DVec2::new(0.03, 0.02)) < 1e-8, "{corner}");
        b.run("draft.constrain(kind=\"fixed\", refs=\"1.center\")")
            .unwrap();
        b.run("draft.move(ids=[1], offset=(0.05, 0, 0))").unwrap();
        let centre = b
            .drawing()
            .point_of(EntityRef::at(EntityId(1), Part::Center))
            .unwrap();
        assert!(centre.distance(DVec2::new(0.01, 0.02)) < 1e-9, "{centre}");
    }

    #[test]
    fn mirrored_and_patterned_copies_make_regions_of_their_own() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.slot(a=(0.01, 0, 0), b=(0.03, 0, 0), width=0.004)")
            .unwrap();
        b.run("draft.line(points=[0, -0.05, 0, 0.05])").unwrap();
        b.run("draft.mirror(ids=[1, 2, 3, 4], axis=5)").unwrap();
        let a = areas(b.drawing());
        assert_eq!(a.len(), 2, "{a:?}");
        assert!((a[0] - a[1]).abs() < 1e-12);
        let d = b.drawing();
        let left = d.regions(1e-9)[0].outline(1e-6).iter().all(|p| p.x <= 1e-9)
            || d.regions(1e-9)[1].outline(1e-6).iter().all(|p| p.x <= 1e-9);
        assert!(left, "a copy across the axis");
        // Held as the original is.
        let mut d = d.clone();
        assert!(d.solve().iter().all(|p| p.converged));
        b.run("draft.pattern(ids=[1, 2, 3, 4], kind=\"rectangular\", count=3, spacing=0, count2=3, spacing2=0.01)")
            .unwrap();
        assert_eq!(areas(b.drawing()).len(), 4);
        b.run("draft.pattern(ids=[1, 2, 3, 4], kind=\"circular\", count=4, centre=(0, 0, 0), angle=6.283185307179586)")
            .unwrap();
        assert!(areas(b.drawing()).len() >= 6);
    }

    /// Letters into a drawing are closed outlines: regions to extrude.
    #[test]
    fn text_in_a_drawing_is_closed_outlines() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("sketch.text(text=\"O\", size=0.02)").unwrap();
        // The ring, and the counter inside it.
        let rs = b.drawing().regions(1e-9);
        assert_eq!(rs.len(), 2);
        assert!(rs.iter().any(|r| r.holes.len() == 1), "an O is a ring");
    }

    #[test]
    fn a_rectangle_is_four_held_lines_and_one_region() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.rectangle(a=(0, 0, 0), b=(0.04, 0.02, 0))")
            .unwrap();
        let d = b.drawing();
        assert_eq!(d.profile_curves().len(), 4);
        let rs = d.regions(1e-9);
        assert_eq!(rs.len(), 1);
        assert!((rs[0].area - 0.0008).abs() < 1e-12);
        // Dimensioned, it follows.
        b.run("draft.dimension(kind=\"aligned\", refs=\"1\", value=0.06)")
            .unwrap();
        b.run("draft.constrain(kind=\"fixed\", refs=\"1.start\")")
            .unwrap();
        let rs = b.drawing().regions(1e-9);
        assert!((rs[0].area - 0.0012).abs() < 1e-9, "{}", rs[0].area);
    }

    /// The width set on its dimension, and the drawing following; then
    /// undone, one step.
    #[test]
    fn a_dimension_set_moves_the_drawing_and_undoes() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.rectangle(a=(0, 0, 0), b=(0.04, 0.02, 0))")
            .unwrap();
        b.run("draft.constrain(kind=\"fixed\", refs=\"1.start\")")
            .unwrap();
        b.run("draft.dimension(kind=\"aligned\", refs=\"1\", value=0.04)")
            .unwrap();
        let dim = b
            .drawing()
            .entities
            .iter()
            .find(|e| matches!(e.kind, EntityKind::Dimension(_)))
            .unwrap()
            .id;
        b.run(&format!(
            "draft.dimension_set(id={}, value=0.05, driving=true)",
            dim.0
        ))
        .unwrap();
        let area = b.drawing().regions(1e-9)[0].area;
        assert!((area - 0.001).abs() < 1e-9, "{area}");
        b.history.undo(&mut b.doc);
        let area = b.drawing().regions(1e-9)[0].area;
        assert!((area - 0.0008).abs() < 1e-9, "{area}");
    }

    #[test]
    fn a_contradiction_is_refused_and_changes_nothing() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.03, 0.01])").unwrap();
        b.run("draft.constrain(kind=\"horizontal\", refs=\"1\")")
            .unwrap();
        b.run("draft.dimension(kind=\"aligned\", refs=\"1\")")
            .unwrap();
        let before = b.drawing().clone();
        assert!(b
            .run("draft.constrain(kind=\"vertical\", refs=\"1\")")
            .is_err());
        assert_eq!(b.drawing(), &before);
    }

    /// A circle across a line, the line trimmed inside it: two pieces left,
    /// each ending on the circle.
    #[test]
    fn trimming_takes_the_piece_between_crossings() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[-0.03, 0, 0.03, 0])").unwrap();
        b.run("draft.circle(centre=(0, 0, 0), radius=0.01)")
            .unwrap();
        b.run("draft.trim(id=1, at=(0.002, 0, 0))").unwrap();
        let d = b.drawing();
        let lines: Vec<&Curve2D> = d
            .profile_curves()
            .into_iter()
            .map(|(_, c)| c)
            .filter(|c| matches!(c, Curve2D::Line { .. }))
            .collect();
        assert_eq!(lines.len(), 2);
        for l in lines {
            let near = l.start().length().min(l.end().length());
            assert!((near - 0.01).abs() < 1e-12, "ends on the circle: {l:?}");
        }
        // And the circle trimmed by the pieces: the half above taken away.
        let circle = d
            .entities
            .iter()
            .find(|e| matches!(e.kind, EntityKind::Curve(Curve2D::Circle { .. })))
            .unwrap()
            .id;
        b.run(&format!("draft.trim(id={}, at=(0, 0.01, 0))", circle.0))
            .unwrap();
        let arcs: Vec<Curve2D> = b
            .drawing()
            .profile_curves()
            .into_iter()
            .map(|(_, c)| c.clone())
            .filter(|c| matches!(c, Curve2D::Arc { .. }))
            .collect();
        assert_eq!(arcs.len(), 1);
        let mid = arcs[0].point(0.5);
        assert!(mid.y < 0.0, "the lower half is left: {mid}");
    }

    #[test]
    fn a_rounded_corner_is_tangent_and_trims_both() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.04, 0, 0.04, 0.03])")
            .unwrap();
        b.run("draft.fillet(a=1, b=2, radius=0.005, near_a=(0.02, 0, 0), near_b=(0.04, 0.02, 0))")
            .unwrap();
        let d = b.drawing();
        let arc = d
            .profile_curves()
            .into_iter()
            .find_map(|(_, c)| match c {
                Curve2D::Arc { c, r, .. } => Some((*c, *r)),
                _ => None,
            })
            .expect("an arc");
        assert!(
            arc.0.distance(DVec2::new(0.035, 0.005)) < 1e-9,
            "{:?}",
            arc.0
        );
        let Some(Curve2D::Line { b: end, .. }) = d.curve(EntityId(1)).cloned() else {
            panic!()
        };
        assert!(
            (end.x - 0.035).abs() < 1e-9,
            "trimmed back to the arc: {end}"
        );
    }

    /// A fillet leaves its radius as a driving dimension: set to another
    /// value, the round follows and stays tangent to both lines.
    #[test]
    fn a_fillets_radius_is_a_dimension_that_can_be_changed() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.04, 0, 0.04, 0.03])")
            .unwrap();
        b.run("draft.fillet(a=1, b=2, radius=0.005, near_a=(0.02, 0, 0), near_b=(0.04, 0.02, 0))")
            .unwrap();
        let radius_of = |d: &Drawing| {
            d.profile_curves().into_iter().find_map(|(_, c)| match c {
                Curve2D::Arc { r, .. } => Some(*r),
                _ => None,
            })
        };
        let dim = b
            .drawing()
            .entities
            .iter()
            .find_map(|e| match &e.kind {
                EntityKind::Dimension(dim) if dim.kind == DimKind::Radius => {
                    Some((e.id, dim.value))
                }
                _ => None,
            })
            .expect("a radius dimension");
        assert!((dim.1 - 0.005).abs() < 1e-12);
        b.run(&format!(
            "draft.dimension_set(id={}, value=0.008, driving=true)",
            dim.0 .0
        ))
        .unwrap();
        let r = radius_of(b.drawing()).expect("an arc");
        assert!(
            (r - 0.008).abs() < 1e-6,
            "the round follows its dimension: {r}"
        );
    }

    #[test]
    fn an_offset_goes_to_the_side_asked() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.circle(centre=(0, 0, 0), radius=0.01)")
            .unwrap();
        b.run("draft.offset(id=1, distance=0.002, toward=(0.02, 0, 0))")
            .unwrap();
        b.run("draft.offset(id=1, distance=0.002, toward=(0.001, 0, 0))")
            .unwrap();
        let mut radii: Vec<f64> = b
            .drawing()
            .profile_curves()
            .into_iter()
            .filter_map(|(_, c)| match c {
                Curve2D::Circle { r, .. } => Some(*r),
                _ => None,
            })
            .collect();
        radii.sort_by(f64::total_cmp);
        assert_eq!(radii.len(), 3);
        assert!(
            (radii[0] - 0.008).abs() < 1e-12 && (radii[2] - 0.012).abs() < 1e-12,
            "{radii:?}"
        );
    }

    /// Several curves in one offset, and a negative distance to the other
    /// side than the point asked.
    #[test]
    fn an_offset_of_several_is_one_step_and_a_negative_one_goes_the_other_way() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.circle(centre=(0, 0, 0), radius=0.01)")
            .unwrap();
        b.run("draft.circle(centre=(0.05, 0, 0), radius=0.01)")
            .unwrap();
        b.run("draft.offset(ids=[1, 2], distance=-0.002, toward=(0.02, 0, 0))")
            .unwrap();
        let mut radii: Vec<f64> = b
            .drawing()
            .profile_curves()
            .into_iter()
            .filter_map(|(_, c)| match c {
                Curve2D::Circle { r, .. } => Some(*r),
                _ => None,
            })
            .collect();
        radii.sort_by(f64::total_cmp);
        // Both copies inside, though the point asked for outside the first.
        assert_eq!(radii.len(), 4, "{radii:?}");
        assert!((radii[0] - 0.008).abs() < 1e-12 && (radii[1] - 0.008).abs() < 1e-12);
    }

    /// A mirror's distance moves its line away from what is mirrored: the
    /// copy lands twice that further.
    #[test]
    fn a_mirrors_distance_moves_the_copy_away() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.circle(centre=(0.02, 0, 0), radius=0.005)")
            .unwrap();
        b.run("draft.line(points=[0, -0.05, 0, 0.05])").unwrap();
        b.run("draft.mirror(ids=[1], axis=2, distance=0.01)")
            .unwrap();
        let centres: Vec<DVec2> = b
            .drawing()
            .profile_curves()
            .into_iter()
            .filter_map(|(_, c)| match c {
                Curve2D::Circle { c, .. } => Some(*c),
                _ => None,
            })
            .collect();
        assert_eq!(centres.len(), 2);
        assert!(
            centres
                .iter()
                .any(|c| c.distance(DVec2::new(-0.04, 0.0)) < 1e-12),
            "{centres:?}"
        );
    }

    /// A free line's end goes where it is dragged; a held one only as far
    /// as what holds it lets it.
    #[test]
    fn dragging_moves_free_ends_freely_and_held_ends_held() {
        let mut b = Bench::new();
        b.run("draft.new()").unwrap();
        b.run("draft.line(points=[0, 0, 0.03, 0.01])").unwrap();
        b.run("draft.drag(at=\"1.end\", to=(0.05, 0.05, 0))")
            .unwrap();
        let Some(Curve2D::Line { b: end, .. }) = b.drawing().curve(EntityId(1)).cloned() else {
            panic!()
        };
        assert!(end.distance(DVec2::new(0.05, 0.05)) < 1e-12);
        // The start held first, where it is, then the line made level: it
        // turns about its start.
        b.run("draft.constrain(kind=\"fixed\", refs=\"1.start\")")
            .unwrap();
        b.run("draft.constrain(kind=\"horizontal\", refs=\"1\")")
            .unwrap();
        b.run("draft.drag(at=\"1.end\", to=(0.06, 0.02, 0))")
            .unwrap();
        let Some(Curve2D::Line { b: end, .. }) = b.drawing().curve(EntityId(1)).cloned() else {
            panic!()
        };
        assert!(end.y.abs() < 1e-9 && (end.x - 0.06).abs() < 1e-6, "{end}");
    }

    #[test]
    fn three_points_make_the_arc_through_them() {
        let arc = arc_through(
            DVec2::new(1.0, 0.0),
            DVec2::new(0.0, 1.0),
            DVec2::new(-1.0, 0.0),
        )
        .unwrap();
        assert!(arc.point(0.5).distance(DVec2::new(0.0, 1.0)) < 1e-12);
        let back = arc_through(
            DVec2::new(1.0, 0.0),
            DVec2::new(0.0, -1.0),
            DVec2::new(-1.0, 0.0),
        )
        .unwrap();
        assert!(
            back.point(0.5).distance(DVec2::new(0.0, -1.0)) < 1e-12,
            "the other way round"
        );
        assert!(arc_through(DVec2::ZERO, DVec2::X, DVec2::X * 2.0).is_none());
        // Away from the origin, where a centre found with the wrong sign
        // lands somewhere else: each point on the arc, and the arc on the
        // side of the one it passes.
        let (a, m, b) = (
            DVec2::new(0.05, 0.02),
            DVec2::new(0.07, 0.035),
            DVec2::new(0.09, 0.02),
        );
        let Some(Curve2D::Arc { c, r, .. }) = arc_through(a, m, b) else {
            panic!()
        };
        for p in [a, m, b] {
            assert!((c.distance(p) - r).abs() < 1e-12, "{c} {r} {p}");
        }
        let arc = arc_through(a, m, b).unwrap();
        assert!(arc.point(0.0).distance(a) < 1e-12 && arc.point(1.0).distance(b) < 1e-12);
        let (lo, hi) = arc.bounds();
        assert!(hi.y >= m.y - 1e-12 && lo.y >= 0.02 - 1e-12, "{lo} {hi}");
        let _ = (PropertyMap::new(), PropertyValue::Bool(true));
    }
}

#[cfg(test)]
mod feature_tests {
    use super::*;
    use crate::history::History;
    use crate::operator::{Mode, OperatorRegistry};
    use kreate_scene::modifier::{EvalCtx, ModifierCache};

    fn run(r: &OperatorRegistry, h: &mut History, doc: &mut Document, line: &str) {
        let call = crate::script::parse_call(r, line).unwrap_or_else(|e| panic!("{line}: {e}"));
        h.dispatch(
            r,
            doc,
            &Context { mode: Mode::Object },
            call.op_id,
            &call.params,
        )
        .unwrap_or_else(|e| panic!("{line}: {e}"));
    }

    fn body_volume(doc: &Document) -> f64 {
        let (id, _) = doc
            .objects()
            .find(|(_, o)| !o.features.is_empty())
            .expect("a body");
        let mesh = ModifierCache::new()
            .evaluated(doc, id, &EvalCtx::still())
            .expect("its solid");
        assert!(kreate_mesh::measure::is_closed(&mesh), "a closed solid");
        kreate_mesh::measure::mass_properties(&mesh, |p| p).volume
    }

    /// The flow the sketch had, on a drawing: a plate with a hole, 10 mm
    /// up; its width changed on its dimension, and the body following.
    #[test]
    fn a_plate_with_a_hole_drawn_and_extruded_follows_its_dimension() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "draft.new()");
        run(
            &r,
            &mut h,
            &mut doc,
            "draft.rectangle(a=(0, 0, 0), b=(0.04, 0.02, 0))",
        );
        run(
            &r,
            &mut h,
            &mut doc,
            "draft.constrain(kind=\"fixed\", refs=\"1.start\")",
        );
        run(
            &r,
            &mut h,
            &mut doc,
            "draft.dimension(kind=\"aligned\", refs=\"1\", value=0.04)",
        );
        run(
            &r,
            &mut h,
            &mut doc,
            "draft.circle(centre=(0.02, 0.01, 0), radius=0.005)",
        );
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.extrude(seeds=[0.002, 0.002], distance=0.01)",
        );
        let disc = std::f64::consts::PI * 0.005f64.powi(2) * 0.01;
        let want = 0.04 * 0.02 * 0.01 - disc;
        let v = body_volume(&doc);
        assert!((v - want).abs() < want * 1e-3, "{v} against {want}");
        // Wider, by its dimension: the body follows.
        let drawing = doc
            .objects()
            .find(|(_, o)| o.drawing.is_some())
            .map(|(id, _)| id)
            .unwrap();
        let dim = doc
            .object(drawing)
            .unwrap()
            .drawing
            .as_deref()
            .unwrap()
            .entities
            .iter()
            .find(|e| matches!(e.kind, EntityKind::Dimension(_)))
            .unwrap()
            .id;
        doc.selection.active = Some(drawing);
        run(
            &r,
            &mut h,
            &mut doc,
            &format!(
                "draft.dimension_set(id={}, value=0.06, driving=true)",
                dim.0
            ),
        );
        let want = 0.06 * 0.02 * 0.01 - disc;
        let v = body_volume(&doc);
        assert!((v - want).abs() < want * 1e-3, "{v} against {want}");
    }

    /// An open profile turned about one of the drawing's lines.
    #[test]
    fn an_open_profile_turned_about_a_drawn_line_is_a_solid() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        run(&r, &mut h, &mut doc, "draft.new()");
        // The axis first (entity 1), then the profile beside it.
        run(&r, &mut h, &mut doc, "draft.line(points=[0, 0, 0, 0.05])");
        run(
            &r,
            &mut h,
            &mut doc,
            "draft.line(points=[0, 0, 0.03, 0, 0.03, 0.05, 0, 0.05])",
        );
        run(
            &r,
            &mut h,
            &mut doc,
            "feature.revolve(seeds=[0.015, 0.025], axis=[1, 1], about=\"line\", angle=6.283185307179586)",
        );
        let v = body_volume(&doc);
        let want = std::f64::consts::PI * 0.03f64.powi(2) * 0.05;
        assert!((v - want).abs() < want * 3e-3, "{v} against {want}");
    }
}

#[cfg(test)]
mod parameter_tests {
    use super::*;
    use crate::history::History;
    use crate::operator::{Mode, OperatorRegistry};

    /// A dimension held to a parameter: change the parameter and the
    /// drawing follows, saved and loaded.
    #[test]
    fn a_drawing_dimension_follows_its_parameter() {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let mut h = History::new();
        let mut doc = Document::new();
        let mut run = |doc: &mut Document, line: &str| {
            let call = crate::script::parse_call(&r, line).unwrap();
            h.dispatch(
                &r,
                doc,
                &Context { mode: Mode::Object },
                call.op_id,
                &call.params,
            )
            .unwrap_or_else(|e| panic!("{line}: {e}"));
        };
        run(&mut doc, "scene.units_set(length=\"millimetres\")");
        run(
            &mut doc,
            "design.parameter_set(name=\"width\", expression=\"40\")",
        );
        run(&mut doc, "draft.new()");
        run(&mut doc, "draft.rectangle(a=(0, 0, 0), b=(0.03, 0.02, 0))");
        run(
            &mut doc,
            "draft.constrain(kind=\"fixed\", refs=\"1.start\")",
        );
        run(&mut doc, "draft.dimension(kind=\"aligned\", refs=\"1\")");
        let dim = active_drawing(&doc)
            .and_then(|id| doc.object(id)?.drawing.as_deref())
            .and_then(|d| {
                d.entities
                    .iter()
                    .find(|e| matches!(e.kind, EntityKind::Dimension(_)))
                    .map(|e| e.id.0)
            })
            .expect("the dimension");
        run(
            &mut doc,
            &format!("design.bind(kind=\"drawing\", object=\"Drawing\", index={dim}, expression=\"width / 2 + 10\")"),
        );
        let area = |doc: &Document| {
            let id = active_drawing(doc).unwrap();
            doc.object(id)
                .unwrap()
                .drawing
                .as_deref()
                .unwrap()
                .regions(1e-9)[0]
                .area
        };
        assert!(
            (area(&doc) - 0.03 * 0.02).abs() < 1e-9,
            "30 mm wide: {}",
            area(&doc)
        );
        run(
            &mut doc,
            "design.parameter_set(name=\"width\", expression=\"60\")",
        );
        assert!(
            (area(&doc) - 0.04 * 0.02).abs() < 1e-9,
            "40 mm wide: {}",
            area(&doc)
        );
        // Through a file.
        let bytes =
            kreate_io::container::write(&doc, &kreate_io::container::Manifest::default(), &[])
                .unwrap();
        let mut back = kreate_io::container::read(std::io::Cursor::new(bytes))
            .unwrap()
            .document;
        let drawing = back
            .objects()
            .find(|(_, o)| o.drawing.is_some())
            .map(|(id, _)| id);
        back.selection.active = drawing;
        assert_eq!(back.design.bindings, doc.design.bindings);
        back.design.parameters[0].expression = "80".into();
        back.apply_parameters();
        assert!(
            (area(&back) - 0.05 * 0.02).abs() < 1e-9,
            "50 mm wide: {}",
            area(&back)
        );
    }
    /// A pattern along a path: copies spread over an L of two lines, each
    /// turned as the path turns; a given spacing instead; the copies drawn
    /// by the operator; and an offset shown before it is made.
    #[test]
    fn a_pattern_follows_a_path_and_an_offset_is_shown_first() {
        let mut d = Drawing::new();
        // The path: 30 mm along X, then 30 mm up, joined at the corner.
        let a = d.add_curve(Curve2D::Line {
            a: DVec2::new(0.0, 0.0),
            b: DVec2::new(0.03, 0.0),
        });
        let b = d.add_curve(Curve2D::Line {
            a: DVec2::new(0.03, 0.0),
            b: DVec2::new(0.03, 0.03),
        });
        let path = [a.0, b.0];
        // Seven over the whole 60 mm: every 10 mm, the last on the end.
        let moves = path_moves(&d, &path, 7, 0.0, true);
        assert_eq!(moves.len(), 6, "the original's own place left out");
        let at = |m: &glam::DAffine2| m.transform_point2(DVec2::ZERO);
        let near = |p: DVec2, q: DVec2| p.distance(q) < 1e-6;
        assert!(
            near(at(&moves[0]), DVec2::new(0.01, 0.0)),
            "{:?}",
            at(&moves[0])
        );
        assert!(near(at(&moves[2]), DVec2::new(0.03, 0.0)));
        assert!(near(at(&moves[5]), DVec2::new(0.03, 0.03)));
        // Past the corner the path runs up, and so does what was along X.
        let along = moves[4].transform_vector2(DVec2::X);
        assert!(near(along, DVec2::Y), "{along:?}");
        // Not turned when not asked to be.
        let flat = path_moves(&d, &path, 7, 0.0, false);
        assert!(near(flat[4].transform_vector2(DVec2::X), DVec2::X));
        // 25 mm apart: at 25 and 50, and no further than the path goes.
        let spaced = path_moves(&d, &path, 10, 0.025, true);
        assert_eq!(spaced.len(), 2);
        assert!(near(at(&spaced[1]), DVec2::new(0.03, 0.02)));
        // No path, no copies.
        assert!(path_moves(&d, &[], 5, 0.0, true).is_empty());

        // An offset shown: the two lines 5 mm to the inside, meeting at
        // their corner — and the drawing as it was.
        let before = d.entities.len();
        let shown = offset_preview(&d, &path, 0.005, DVec2::new(0.01, 0.01));
        assert_eq!(shown.len(), 2);
        assert_eq!(d.entities.len(), before, "nothing was drawn");
        assert!(shown.iter().any(|c| matches!(c, Curve2D::Line { a, b }
            if near(*a, DVec2::new(0.0, 0.005)) && near(*b, DVec2::new(0.025, 0.005))
                || near(*b, DVec2::new(0.0, 0.005)) && near(*a, DVec2::new(0.025, 0.005)))));
        assert!(offset_preview(&d, &path, 0.0, DVec2::ZERO).is_empty());
    }

    /// The operator draws a pattern along a path, and says so when there is
    /// no path.
    #[test]
    fn the_pattern_operator_draws_along_a_path() {
        use crate::history::History;
        use crate::operator::{Mode, OperatorRegistry};
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        let mut history = History::new();
        let mut doc = Document::new();
        let mut go = |doc: &mut Document, line: &str| {
            let call = crate::script::parse_call(&registry, line)
                .unwrap_or_else(|e| panic!("{line}: {e}"));
            history.dispatch(
                &registry,
                doc,
                &Context { mode: Mode::Object },
                call.op_id,
                &call.params,
            )
        };
        go(&mut doc, "kreate.ops.draft.new()").unwrap();
        go(
            &mut doc,
            "kreate.ops.draft.line(points=[0.0, 0.0, 0.04, 0.0])",
        )
        .unwrap();
        go(
            &mut doc,
            "kreate.ops.draft.circle(centre=(0.0, 0.005, 0.0), radius=0.002)",
        )
        .unwrap();
        let drawing = |doc: &Document| {
            let id = active_drawing(doc).expect("a drawing");
            doc.object(id).unwrap().drawing.as_deref().unwrap().clone()
        };
        let ids: Vec<u32> = drawing(&doc).entities.iter().map(|e| e.id.0).collect();
        let (line, circle) = (ids[0], ids[1]);
        assert!(go(
            &mut doc,
            &format!(
                "kreate.ops.draft.pattern(ids=[{circle}], kind=\"path\", count=5, spacing=0.0)"
            ),
        )
        .is_err());
        go(
            &mut doc,
            &format!(
                "kreate.ops.draft.pattern(ids=[{circle}], kind=\"path\", path=[{line}], count=5, spacing=0.0)"
            ),
        )
        .unwrap();
        let centres: Vec<f64> = drawing(&doc)
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Curve(Curve2D::Circle { c, .. }) => Some(c.x),
                _ => None,
            })
            .collect();
        assert_eq!(centres.len(), 5, "the original and four copies");
        // And on the path, the original with them: it stood 5 mm off the
        // line, and its middle is on it now.
        let heights: Vec<f64> = drawing(&doc)
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Curve(Curve2D::Circle { c, .. }) => Some(c.y),
                _ => None,
            })
            .collect();
        assert!(heights.iter().all(|y| y.abs() < 1e-6), "{heights:?}");
        for x in [0.0, 0.01, 0.02, 0.03, 0.04] {
            assert!(
                centres.iter().any(|c| (c - x).abs() < 1e-6),
                "{x}: {centres:?}"
            );
        }
    }
    /// A rectangle's side trimmed between its corner and a line across it:
    /// the piece beyond the line is left, and nothing at the corner — a
    /// piece of no length there was a point with no line to it. Trimmed
    /// again, the side is gone and so are its ends.
    #[test]
    fn a_trim_at_a_corner_leaves_no_point_behind() {
        let mut d = Drawing::new();
        let pts = [(0.0, 0.0), (0.04, 0.0), (0.04, 0.02), (0.0, 0.02)];
        for k in 0..4 {
            let (a, b) = (pts[k], pts[(k + 1) % 4]);
            d.add_curve(Curve2D::Line {
                a: DVec2::new(a.0, a.1),
                b: DVec2::new(b.0, b.1),
            });
        }
        d.add_curve(Curve2D::Line {
            a: DVec2::new(0.02, -0.01),
            b: DVec2::new(0.02, 0.03),
        });
        let (keep, _) = trim_plan(&d, EntityId(1), DVec2::new(0.01, 0.0)).unwrap();
        assert_eq!(keep.len(), 1, "only the piece beyond the line");
        assert!((keep[0].length() - 0.02).abs() < 1e-12);
        assert!(keep.iter().all(|c| c.length() > 1e-9));
    }
}
