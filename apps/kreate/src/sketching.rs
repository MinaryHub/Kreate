//! The sketch tools' state and their decisions: which tool is in hand, what
//! has been clicked, what is under the pointer, what a set of picks
//! constrains or dimensions, and what a typed number means.
//!
//! Kept apart from the window so it can be tested without one: the
//! application turns the pointer into a point on the sketch's plane and
//! into the sketch's points on screen, and hands both in; what comes back is
//! an operator to run, or nothing yet.

use kreate_geom2d::Curve2D;
use kreate_math::DVec2;
use kreate_scene::drawing::{Drawing, EntityId, EntityKind, EntityRef, Part};
use kreate_scene::sketch::Constraint;

/// The tool in hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Click a point, a line or a circle to select it, Shift to add; drag
    /// what is selected to move it.
    #[default]
    Select,
    Line,
    Rectangle,
    /// A rectangle from its centre out to a corner.
    RectangleCentre,
    Circle,
    /// A circle by the two ends of a diameter.
    Circle2,
    /// A circle through three points.
    Circle3,
    Arc,
    /// An arc about a centre: the centre, where it starts (its radius),
    /// where it ends, anticlockwise.
    ArcCentre,
    /// An arc on from the end of a line or curve, tangent to it: the end,
    /// then where it ends.
    TangentArc,
    Point,
    /// A smooth curve through the points clicked: Fusion's fit-point spline.
    Spline,
    /// A regular polygon: its centre, then a corner.
    Polygon,
    /// A slot: one end's centre, the other's, then how wide.
    Slot,
    /// Click a corner to round it.
    Fillet,
    /// What is selected, mirrored across the line clicked.
    Mirror,
    /// The selected lines, copied a distance to the side clicked.
    Offset,
    /// Click a line, circle or arc to take out the piece between the
    /// crossings either side.
    Trim,
    /// Click a line or an arc near an end to carry that end on to what it
    /// meets.
    Extend,
    /// Click a curve to split it where the curves either side cross it.
    Break,
    /// Click a corner of two lines to cut it straight.
    Chamfer,
    /// What is selected turned, scaled and moved about the point clicked —
    /// or copied — its numbers then the last operation's to change.
    Transform,
    /// Click a part: its outline and edges seen square to the drawing come
    /// in, held, and follow it.
    Project,
    /// Click a part: where the drawing's plane cuts it comes in, held, and
    /// follows it.
    Intersect,
    /// A rectangle at any angle: one side's ends, then how far across.
    Rectangle3,
    /// A regular polygon round a circle: its centre, then an edge's middle.
    PolygonOuter,
    /// A regular polygon by one edge: its two ends.
    PolygonEdge,
    /// An ellipse: its centre, an axis's end, then how far the other
    /// reaches.
    Ellipse,
    /// A slot round an arc: the arc's centre, the slot's start, its end,
    /// then how wide.
    SlotArc,
    /// A circle tangent to two lines: click them, then the corner it goes
    /// in (its radius typed, or as far as the click is from the first).
    TangentCircle2,
    /// A circle tangent to three lines: click them.
    TangentCircle3,
    /// A conic: its two ends, then where their tangents meet; how full
    /// typed (one half, a parabola, when not).
    Conic,
    /// Text along a curve: click the curve.
    TextPath,
    /// A spline by its control points, as the spline tool takes points.
    ControlSpline,
    /// A constraint, by its tag in `kreate_scene::sketch::KINDS` — or
    /// `concentric`, which is a coincidence of two centres.
    Constrain(&'static str),
    Dimension,
    Extrude,
    Revolve,
    /// Copies of what is selected, in rows and columns or round a centre.
    Pattern,
    /// Text, put where it is clicked.
    Text,
}

impl Tool {
    /// From the name the menus and keys use.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "select" => Tool::Select,
            "line" => Tool::Line,
            "rectangle" => Tool::Rectangle,
            "rectangle_centre" => Tool::RectangleCentre,
            "circle" => Tool::Circle,
            "circle_2pt" => Tool::Circle2,
            "circle_3pt" => Tool::Circle3,
            "arc" => Tool::Arc,
            "arc_centre" => Tool::ArcCentre,
            "arc_tangent" => Tool::TangentArc,
            "point" => Tool::Point,
            "spline" => Tool::Spline,
            "polygon" => Tool::Polygon,
            "slot" => Tool::Slot,
            "fillet" => Tool::Fillet,
            "mirror" => Tool::Mirror,
            "offset" => Tool::Offset,
            "trim" => Tool::Trim,
            "extend" => Tool::Extend,
            "break" => Tool::Break,
            "chamfer" => Tool::Chamfer,
            "transform" => Tool::Transform,
            "project" => Tool::Project,
            "intersect" => Tool::Intersect,
            "rectangle_3pt" => Tool::Rectangle3,
            "polygon_outer" => Tool::PolygonOuter,
            "polygon_edge" => Tool::PolygonEdge,
            "ellipse" => Tool::Ellipse,
            "slot_arc" => Tool::SlotArc,
            "circle_tangent2" => Tool::TangentCircle2,
            "circle_tangent3" => Tool::TangentCircle3,
            "conic" => Tool::Conic,
            "text_path" => Tool::TextPath,
            "spline_cv" => Tool::ControlSpline,
            "collinear" => Tool::Constrain("collinear"),
            "dimension" => Tool::Dimension,
            "extrude" => Tool::Extrude,
            "revolve" => Tool::Revolve,
            "pattern" => Tool::Pattern,
            "text" => Tool::Text,
            "coincident" => Tool::Constrain("coincident"),
            "horizontal" => Tool::Constrain("horizontal"),
            "vertical" => Tool::Constrain("vertical"),
            "parallel" => Tool::Constrain("parallel"),
            "perpendicular" => Tool::Constrain("perpendicular"),
            "equal" => Tool::Constrain("equal"),
            "tangent" => Tool::Constrain("tangent"),
            "concentric" => Tool::Constrain("concentric"),
            "fixed" => Tool::Constrain("fixed"),
            "midpoint" => Tool::Constrain("midpoint"),
            "symmetric" => Tool::Constrain("symmetric"),
            _ => return Self::from_cad_alias(name),
        })
    }

    /// Resolves standard 2D CAD command-line aliases (AutoCAD / Fusion / SolidWorks
    /// shorthand, case-insensitive) into a sketch [`Tool`].
    pub fn from_cad_alias(cmd: &str) -> Option<Self> {
        let upper = cmd.trim().to_ascii_uppercase();
        Some(match upper.as_str() {
            "S" | "SEL" | "SELECT" => Tool::Select,
            "L" | "LINE" => Tool::Line,
            "PL" | "PLINE" | "SPL" | "SPLINE" => Tool::Spline,
            "CV" | "SPLINECV" => Tool::ControlSpline,
            "REC" | "RECT" | "RECTANGLE" => Tool::Rectangle,
            "RC" | "CREC" => Tool::RectangleCentre,
            "R3" => Tool::Rectangle3,
            "C" | "CI" | "CIRCLE" => Tool::Circle,
            "C2" => Tool::Circle2,
            "C3" => Tool::Circle3,
            "A" | "ARC" => Tool::Arc,
            "AC" => Tool::ArcCentre,
            "TA" | "TARC" => Tool::TangentArc,
            "EL" | "ELLIPSE" => Tool::Ellipse,
            "POL" | "PGP" | "POLYGON" => Tool::Polygon,
            "SL" | "SLOT" => Tool::Slot,
            "PT" | "PO" | "POINT" => Tool::Point,
            "F" | "FIL" | "FILLET" => Tool::Fillet,
            "CHA" | "CHAM" | "CHAMFER" => Tool::Chamfer,
            "TR" | "TRIM" => Tool::Trim,
            "EX" | "EXT" | "EXTEND" => Tool::Extend,
            "BR" | "BREAK" => Tool::Break,
            "O" | "OFF" | "OFFSET" => Tool::Offset,
            "MI" | "MIR" | "MIRROR" => Tool::Mirror,
            "M" | "MOVE" | "RO" | "ROT" | "ROTATE" | "SC" | "SCALE" | "TRFM" => Tool::Transform,
            "AR" | "ARRAY" | "PAT" | "PATTERN" => Tool::Pattern,
            "D" | "DIM" | "DLI" | "DAL" | "DIMENSION" => Tool::Dimension,
            "E" | "EXTRUDE" => Tool::Extrude,
            "REV" | "REVOLVE" => Tool::Revolve,
            "PRJ" | "PROJ" | "PROJECT" => Tool::Project,
            "INT" | "INTERSECT" => Tool::Intersect,
            "TXT" | "TEXT" => Tool::Text,
            "H" | "HOR" => Tool::Constrain("horizontal"),
            "V" | "VER" => Tool::Constrain("vertical"),
            "CO" | "COIN" => Tool::Constrain("coincident"),
            "TAN" => Tool::Constrain("tangent"),
            "PER" | "PERP" => Tool::Constrain("perpendicular"),
            "PAR" => Tool::Constrain("parallel"),
            "EQ" | "EQUAL" => Tool::Constrain("equal"),
            "CON" | "CONC" => Tool::Constrain("concentric"),
            "COL" => Tool::Constrain("collinear"),
            "MID" => Tool::Constrain("midpoint"),
            "SYM" => Tool::Constrain("symmetric"),
            "FIX" => Tool::Constrain("fixed"),
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => "select",
            Tool::Line => "line",
            Tool::Rectangle => "rectangle",
            Tool::RectangleCentre => "rectangle_centre",
            Tool::Circle => "circle",
            Tool::Circle2 => "circle_2pt",
            Tool::Circle3 => "circle_3pt",
            Tool::Arc => "arc",
            Tool::ArcCentre => "arc_centre",
            Tool::TangentArc => "arc_tangent",
            Tool::Point => "point",
            Tool::Spline => "spline",
            Tool::Polygon => "polygon",
            Tool::Slot => "slot",
            Tool::Fillet => "fillet",
            Tool::Mirror => "mirror",
            Tool::Offset => "offset",
            Tool::Trim => "trim",
            Tool::Extend => "extend",
            Tool::Break => "break",
            Tool::Chamfer => "chamfer",
            Tool::Transform => "transform",
            Tool::Project => "project",
            Tool::Intersect => "intersect",
            Tool::Rectangle3 => "rectangle_3pt",
            Tool::PolygonOuter => "polygon_outer",
            Tool::PolygonEdge => "polygon_edge",
            Tool::Ellipse => "ellipse",
            Tool::SlotArc => "slot_arc",
            Tool::TangentCircle2 => "circle_tangent2",
            Tool::TangentCircle3 => "circle_tangent3",
            Tool::Conic => "conic",
            Tool::TextPath => "text_path",
            Tool::ControlSpline => "spline_cv",
            Tool::Dimension => "dimension",
            Tool::Extrude => "extrude",
            Tool::Revolve => "revolve",
            Tool::Pattern => "pattern",
            Tool::Text => "text",
            Tool::Constrain(kind) => kind,
        }
    }

    /// Whether it draws: what the clicks are points of, and what a typed
    /// number measures.
    pub fn draws(self) -> bool {
        matches!(
            self,
            Tool::Line
                | Tool::Rectangle
                | Tool::RectangleCentre
                | Tool::TangentArc
                | Tool::Circle
                | Tool::Circle2
                | Tool::Circle3
                | Tool::Arc
                | Tool::ArcCentre
                | Tool::Point
                | Tool::Spline
                | Tool::Polygon
                | Tool::Slot
                | Tool::Rectangle3
                | Tool::PolygonOuter
                | Tool::PolygonEdge
                | Tool::Ellipse
                | Tool::SlotArc
                | Tool::Conic
                | Tool::ControlSpline
        )
    }
}

/// The arc about `c` from `start` anticlockwise to the direction of
/// `toward`, at the radius `start` is at: AutoCAD's and Fusion's centre-point
/// arc. `None` for a start on the centre or an end along the start.
pub fn arc_about(c: DVec2, start: DVec2, toward: DVec2) -> Option<kreate_geom2d::Curve2D> {
    let r = c.distance(start);
    if r < 1e-12 || c.distance(toward) < 1e-12 {
        return None;
    }
    let a0 = (start - c).y.atan2((start - c).x);
    let a1 = (toward - c).y.atan2((toward - c).x);
    let sweep = (a1 - a0).rem_euclid(std::f64::consts::TAU);
    (sweep > 1e-9).then_some(kreate_geom2d::Curve2D::Arc {
        c,
        r,
        start: a0,
        sweep,
    })
}

/// A drag of the select tool: the points that move, and the place on the
/// plane that follows the pointer — the point taken, or where a line or a
/// circle was taken.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SketchDrag {
    pub points: Vec<u32>,
    pub anchor: DVec2,
    /// The one point taken, when a single point is dragged: what is joined to
    /// a point it is dropped on.
    pub single: Option<u32>,
    /// In a drawing: the part the one point is, dragged through the solver;
    /// otherwise the entities that move whole.
    pub at: Option<EntityRef>,
    pub entities: Vec<u32>,
}

/// Something of the sketch under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Point(u32),
    /// A line, by its place in the sketch's list.
    Line(u32),
    /// A circle or an arc: its centre and its first point.
    Round {
        centre: u32,
        on: u32,
    },
}

/// The sketch as the tools see it: its points in its plane and on screen,
/// its lines, and its circles and arcs.
#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub points: Vec<DVec2>,
    /// Each point on screen, in interface points; `None` behind the camera.
    pub screen: Vec<Option<DVec2>>,
    pub lines: Vec<[u32; 2]>,
    /// Centre, ring, and whether it goes all the way round (a circle) or
    /// not (an arc).
    pub rounds: Vec<(u32, Vec<u32>, bool)>,
    /// Points that lie along a spline between the points it passes through:
    /// not picked as points, as a circle's ring is not.
    pub along: Vec<u32>,
    /// For a drawing, what each point, line and round is in it.
    pub map: Option<DrawingMap>,
}

/// What a drawing's points, lines and rounds stand for, when the tools see
/// a drawing as a sketch: each point is the parts of entities at that
/// place, each line a straight piece of one curve, each round a circle or
/// an arc. See [`Geometry::from_drawing`].
#[derive(Clone, Debug, Default)]
pub struct DrawingMap {
    pub refs: Vec<Vec<EntityRef>>,
    pub line_entity: Vec<EntityId>,
    pub round_entity: Vec<EntityId>,
    /// Where drawing snaps that is no entity's point: a line's or an arc's
    /// middle, and where two curves cross — exactly, not where two chords do.
    pub snaps: Vec<DVec2>,
}

impl Geometry {
    /// From a sketch's points, lines and constraints; `project` puts a point
    /// of the plane on screen.
    pub fn new(
        points: Vec<DVec2>,
        lines: Vec<[u32; 2]>,
        constraints: &[Constraint],
        project: impl Fn(DVec2) -> Option<DVec2>,
    ) -> Self {
        let screen = points.iter().map(|p| project(*p)).collect();
        let rounds = constraints
            .iter()
            .filter_map(|c| match c {
                Constraint::Circle { centre, ring } => Some((*centre, ring.clone(), true)),
                Constraint::Arc { centre, ring } => Some((*centre, ring.clone(), false)),
                _ => None,
            })
            .collect();
        let along = constraints
            .iter()
            .filter_map(|c| match c {
                Constraint::Spline { ring, .. } => Some(ring.iter().copied()),
                _ => None,
            })
            .flatten()
            .collect();
        Self {
            points,
            screen,
            lines,
            rounds,
            along,
            map: None,
        }
    }

    /// A drawing as the tools see a sketch: point 0 its origin, then every
    /// entity's points — one point for parts held coincident — and after
    /// them the points along curves, each curve drawn as straight pieces
    /// within `tol`, each circle and arc a round whose ring is those
    /// pieces' ends. The drawing's points keep their numbers while a drag
    /// moves them, since neither where they are nor how finely a curve is
    /// drawn counts them.
    pub fn from_drawing(d: &Drawing, tol: f64, project: impl Fn(DVec2) -> Option<DVec2>) -> Self {
        use std::collections::HashMap;
        let mut g = Geometry::default();
        let mut map = DrawingMap::default();
        g.points.push(DVec2::ZERO);
        map.refs.push(Vec::new());
        // The parts, one point for each set held together.
        let parts: Vec<(EntityRef, DVec2)> =
            d.entities.iter().flat_map(|e| d.parts(e.id)).collect();
        let slot: HashMap<EntityRef, usize> = parts
            .iter()
            .enumerate()
            .map(|(i, (r, _))| (*r, i))
            .collect();
        let mut parent: Vec<usize> = (0..parts.len()).collect();
        fn root(parent: &mut [usize], i: usize) -> usize {
            let mut r = i;
            while parent[r] != r {
                r = parent[r];
            }
            parent[i] = r;
            r
        }
        for c in &d.constraints {
            if let kreate_scene::drawing::Constraint::Coincident(a, b) = c {
                if let (Some(&i), Some(&j)) = (slot.get(a), slot.get(b)) {
                    let (ri, rj) = (root(&mut parent, i), root(&mut parent, j));
                    if ri != rj {
                        parent[ri.max(rj)] = ri.min(rj);
                    }
                }
            }
        }
        let mut index: HashMap<EntityRef, u32> = HashMap::new();
        let mut of_root: HashMap<usize, u32> = HashMap::new();
        for (i, (r, p)) in parts.iter().enumerate() {
            let k = root(&mut parent, i);
            let v = *of_root.entry(k).or_insert_with(|| {
                g.points.push(*p);
                map.refs.push(Vec::new());
                (g.points.len() - 1) as u32
            });
            map.refs[v as usize].push(*r);
            index.insert(*r, v);
        }
        let idx = |r: EntityRef| index.get(&r).copied();
        // A curve's pieces from point `from` to point `to`, through points
        // of its own along the way.
        let pieces = |g: &mut Geometry,
                      map: &mut DrawingMap,
                      c: &Curve2D,
                      from: u32,
                      to: u32,
                      id: EntityId,
                      mark: bool|
         -> Vec<u32> {
            let pts = c.tessellate(tol);
            let mut ring = vec![from];
            if pts.len() > 2 {
                for p in &pts[1..pts.len() - 1] {
                    g.points.push(*p);
                    map.refs.push(Vec::new());
                    let v = (g.points.len() - 1) as u32;
                    if mark {
                        g.along.push(v);
                    }
                    ring.push(v);
                }
            }
            ring.push(to);
            for w in ring.windows(2) {
                if w[0] != w[1] {
                    g.lines.push([w[0], w[1]]);
                    map.line_entity.push(id);
                }
            }
            ring
        };
        for e in &d.entities {
            let id = e.id;
            let at = |part| idx(EntityRef::at(id, part));
            let EntityKind::Curve(c) = &e.kind else {
                continue;
            };
            match c {
                Curve2D::Line { .. } => {
                    if let (Some(a), Some(b)) = (at(Part::Start), at(Part::End)) {
                        g.lines.push([a, b]);
                        map.line_entity.push(id);
                    }
                }
                Curve2D::Circle { .. } | Curve2D::Ellipse { .. } if c.is_closed() => {
                    let Some(centre) = at(Part::Center) else {
                        continue;
                    };
                    // The ring begins at a point of its own, not the drawing's.
                    g.points.push(c.start());
                    map.refs.push(Vec::new());
                    let first = (g.points.len() - 1) as u32;
                    let mut ring = pieces(&mut g, &mut map, c, first, first, id, false);
                    ring.pop();
                    g.rounds.push((centre, ring, true));
                    map.round_entity.push(id);
                }
                Curve2D::Circle { .. } => {}
                Curve2D::Arc { .. } | Curve2D::Ellipse { .. } => {
                    let (Some(centre), Some(s), Some(t)) =
                        (at(Part::Center), at(Part::Start), at(Part::End))
                    else {
                        continue;
                    };
                    let ring = pieces(&mut g, &mut map, c, s, t, id, false);
                    g.rounds.push((centre, ring, false));
                    map.round_entity.push(id);
                }
                Curve2D::Polyline { verts, closed } => {
                    let vs: Vec<Option<u32>> = (0..verts.len())
                        .map(|i| at(Part::Vertex(i as u32)))
                        .collect();
                    let n = vs.len();
                    let segments = if *closed { n } else { n.saturating_sub(1) };
                    for k in 0..segments {
                        let (Some(a), Some(b)) = (vs[k], vs[(k + 1) % n]) else {
                            continue;
                        };
                        if verts[k].1 == 0.0 {
                            g.lines.push([a, b]);
                            map.line_entity.push(id);
                        } else {
                            let seg = c.sub(k as f64, (k + 1) as f64);
                            pieces(&mut g, &mut map, &seg, a, b, id, true);
                        }
                    }
                }
                Curve2D::Spline(_) => {
                    let ends: Vec<u32> = d
                        .parts(id)
                        .into_iter()
                        .filter_map(|(r, _)| idx(r))
                        .collect();
                    let (Some(first), Some(last)) = (ends.first(), ends.last()) else {
                        continue;
                    };
                    let last = if c.is_closed() { *first } else { *last };
                    pieces(&mut g, &mut map, c, *first, last, id, true);
                }
            }
        }
        let curves: Vec<&Curve2D> = d
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Curve(c) => Some(c),
                _ => None,
            })
            .collect();
        for c in &curves {
            if matches!(c, Curve2D::Line { .. } | Curve2D::Arc { .. }) {
                let (lo, hi) = c.domain();
                map.snaps.push(c.point((lo + hi) / 2.0));
            }
        }
        // Crossings via 2D bounding-box sweep-and-prune (`O(N log N + K)`),
        // keeping exact intersection snaps active on large CAD/DXF drawings
        // well past the former 400-curve cutoff while capping pathological
        // pile-ups per curve.
        let mut boxed: Vec<(DVec2, DVec2, usize)> = curves
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| {
                let (lo, hi) = c.bounds();
                (lo.is_finite() && hi.is_finite() && lo.x <= hi.x && lo.y <= hi.y)
                    .then_some((lo, hi, idx))
            })
            .collect();
        boxed.sort_unstable_by(|a, b| a.0.x.total_cmp(&b.0.x));
        let eps = 1e-7;
        for (i, &(alo, ahi, ai)) in boxed.iter().enumerate() {
            let mut candidates = 0usize;
            for &(blo, bhi, bi) in &boxed[i + 1..] {
                if blo.x > ahi.x + eps {
                    break;
                }
                if blo.y > ahi.y + eps || bhi.y < alo.y - eps {
                    continue;
                }
                candidates += 1;
                if candidates > 256 {
                    break;
                }
                let (first, second) = if ai < bi {
                    (curves[ai], curves[bi])
                } else {
                    (curves[bi], curves[ai])
                };
                for hit in kreate_geom2d::intersect(first, second) {
                    if let kreate_geom2d::Intersection::Point { p, .. } = hit {
                        map.snaps.push(p);
                    }
                }
            }
        }
        g.screen = g.points.iter().map(|p| project(*p)).collect();
        g.map = Some(map);
        g
    }

    /// The drawing's entity a line is a piece of.
    pub fn entity_of_line(&self, l: u32) -> Option<EntityId> {
        self.map.as_ref()?.line_entity.get(l as usize).copied()
    }

    /// The drawing's entity a round is: the circle or arc round `centre`
    /// whose ring holds `on`.
    pub fn entity_of_round(&self, centre: u32, on: u32) -> Option<EntityId> {
        let map = self.map.as_ref()?;
        let k = self
            .rounds
            .iter()
            .position(|(c, ring, _)| *c == centre && ring.contains(&on))?;
        map.round_entity.get(k).copied()
    }

    /// A drawing's point as a part of one of its entities — of a curve
    /// before a lone point, which is what a constraint means by it.
    pub fn point_ref(&self, v: u32) -> Option<EntityRef> {
        let refs = self.map.as_ref()?.refs.get(v as usize)?;
        refs.iter()
            .find(|r| r.part != Part::Whole)
            .or(refs.first())
            .copied()
    }

    /// What a pick is in a drawing: its entity, for a line or a round.
    pub fn entity_of(&self, pick: Pick) -> Option<EntityId> {
        match pick {
            Pick::Line(l) => self.entity_of_line(l),
            Pick::Round { centre, on } => self.entity_of_round(centre, on),
            Pick::Point(_) => None,
        }
    }

    /// The lines a pick selects: a line alone in a sketch, every piece of
    /// its curve in a drawing; a round's ring.
    pub fn lines_of(&self, pick: Pick) -> Vec<u32> {
        match (pick, &self.map) {
            (Pick::Point(_), _) => Vec::new(),
            (Pick::Round { centre, on }, None) => self.lines_of_round(centre, on),
            (Pick::Line(l), None) => vec![l],
            (_, Some(map)) => match self.entity_of(pick) {
                Some(e) => (0..map.line_entity.len() as u32)
                    .filter(|l| map.line_entity[*l as usize] == e)
                    .collect(),
                None => Vec::new(),
            },
        }
    }

    /// The curves joined end to end with entity `e`, itself among them: what
    /// a double-click selects, and what an offset takes when nothing is
    /// selected — Fusion's chain.
    pub fn chain_of(&self, e: EntityId) -> Vec<EntityId> {
        let Some(map) = &self.map else {
            return Vec::new();
        };
        let mut chain = vec![e];
        let mut k = 0;
        while k < chain.len() {
            let here = chain[k];
            for refs in &map.refs {
                let ends =
                    |r: &EntityRef| matches!(r.part, Part::Start | Part::End | Part::Vertex(_));
                if !refs.iter().any(|r| r.entity == here && ends(r)) {
                    continue;
                }
                for r in refs.iter().filter(|r| ends(r)) {
                    if !chain.contains(&r.entity) {
                        chain.push(r.entity);
                    }
                }
            }
            k += 1;
        }
        chain
    }

    /// A drawing's entities among selected points and lines: each line's
    /// curve, and the lone points.
    /// The lines these entities are drawn as, now: a selection kept by what
    /// is selected. A curve's pieces are numbered as the whole drawing is
    /// drawn, and a drag that changes its size redraws its circles in more
    /// pieces or fewer — the numbers a selection held then named other
    /// curves, and Delete took one of those.
    pub fn lines_of_entities(&self, entities: &[u32]) -> Vec<u32> {
        let Some(map) = &self.map else {
            return Vec::new();
        };
        (0..map.line_entity.len() as u32)
            .filter(|l| entities.contains(&map.line_entity[*l as usize].0))
            .collect()
    }

    pub fn entities_in(&self, points: &[u32], lines: &[u32]) -> Vec<u32> {
        let Some(map) = &self.map else {
            return Vec::new();
        };
        let mut out: Vec<u32> = lines
            .iter()
            .filter_map(|l| map.line_entity.get(*l as usize))
            .map(|e| e.0)
            .collect();
        for v in points {
            for r in map.refs.get(*v as usize).into_iter().flatten() {
                if r.part == Part::Whole {
                    out.push(r.entity.0);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether a point is a ring point of a circle or arc but not an end of
    /// one: what a click on a curve should not pick as a point.
    fn inner_ring_point(&self, v: u32) -> bool {
        if self.along.contains(&v) {
            return true;
        }
        self.rounds.iter().any(|(_, ring, closed)| {
            if *closed {
                ring.contains(&v)
            } else {
                ring.len() > 2 && ring[1..ring.len() - 1].contains(&v)
            }
        })
    }

    /// The nearest point to `at` on screen within `radius`, skipping the
    /// points a circle is made of.
    pub fn point_near(&self, at: DVec2, radius: f64) -> Option<u32> {
        self.screen
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((i as u32, (*s)?.distance(at))))
            .filter(|(i, d)| *d <= radius && !self.inner_ring_point(*i))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// What is under the pointer: a point first, then a curve, then a line.
    pub fn pick(&self, at: DVec2) -> Option<Pick> {
        if let Some(p) = self.point_near(at, 8.0) {
            return Some(Pick::Point(p));
        }
        let near_segment = |a: u32, b: u32| -> Option<f64> {
            let (pa, pb) = (
                (*self.screen.get(a as usize)?)?,
                (*self.screen.get(b as usize)?)?,
            );
            let d = pb - pa;
            let t = ((at - pa).dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0);
            Some((pa + d * t).distance(at))
        };
        // A curve is its ring's segments.
        let mut best: Option<(Pick, f64)> = None;
        for (centre, ring, closed) in &self.rounds {
            let n = ring.len();
            let pairs = if *closed { n } else { n.saturating_sub(1) };
            for k in 0..pairs {
                if let Some(d) = near_segment(ring[k], ring[(k + 1) % n]) {
                    if d <= 6.0 && best.is_none_or(|b| d < b.1) {
                        best = Some((
                            Pick::Round {
                                centre: *centre,
                                on: ring[0],
                            },
                            d,
                        ));
                    }
                }
            }
        }
        if best.is_some() {
            return best.map(|b| b.0);
        }
        for (i, l) in self.lines.iter().enumerate() {
            if let Some(d) = near_segment(l[0], l[1]) {
                if d <= 6.0 && best.is_none_or(|b| d < b.1) {
                    best = Some((Pick::Line(i as u32), d));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// The sketch without what is being dragged: what a dragged point can
    /// snap to is everything but itself and the lines that move with it.
    pub fn without(&self, moving: &[u32]) -> Geometry {
        let mut g = self.clone();
        for v in moving {
            if let Some(s) = g.screen.get_mut(*v as usize) {
                *s = None;
            }
        }
        // The lines and rounds stay, numbered as they were: with no place
        // on screen for their points they are passed over anyway, and taken
        // out, every line after them answered to the number of another —
        // a dragged end snapped onto the wrong curve.
        g
    }

    /// The points a pick stands for when it is dragged: a point, a line's
    /// two ends, a circle's centre and ring.
    pub fn points_of(&self, pick: Pick) -> Vec<u32> {
        match pick {
            Pick::Point(v) => vec![v],
            Pick::Line(l) => self
                .lines
                .get(l as usize)
                .map(|l| l.to_vec())
                .unwrap_or_default(),
            Pick::Round { centre, on } => self
                .rounds
                .iter()
                .find(|(c, ring, _)| *c == centre && ring.contains(&on))
                .map(|(c, ring, _)| std::iter::once(*c).chain(ring.iter().copied()).collect())
                .unwrap_or_default(),
        }
    }

    /// The lines of a circle or arc, by their place in the list.
    pub fn lines_of_round(&self, centre: u32, on: u32) -> Vec<u32> {
        let Some((_, ring, _)) = self
            .rounds
            .iter()
            .find(|(c, ring, _)| *c == centre && ring.contains(&on))
        else {
            return Vec::new();
        };
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, l)| ring.contains(&l[0]) && ring.contains(&l[1]))
            .map(|(i, _)| i as u32)
            .collect()
    }

    /// Where drawing can snap that is not a point of the sketch: each line's
    /// middle and every place two lines cross, in the plane.
    pub fn snap_points(&self) -> Vec<DVec2> {
        if let Some(map) = &self.map {
            return map.snaps.clone();
        }
        let seg = |l: &[u32; 2]| -> Option<(DVec2, DVec2)> {
            Some((
                *self.points.get(l[0] as usize)?,
                *self.points.get(l[1] as usize)?,
            ))
        };
        let segments: Vec<(DVec2, DVec2)> = self.lines.iter().filter_map(seg).collect();
        let mut out: Vec<DVec2> = segments.iter().map(|(a, b)| (*a + *b) * 0.5).collect();
        // Crossings via 2D segment bounding-box sweep-and-prune (`O(N log N + K)`),
        // keeping exact line-intersection snaps active even on large sketches
        // well past the former 600-segment cutoff.
        let mut boxed: Vec<(DVec2, DVec2, usize)> = segments
            .iter()
            .enumerate()
            .filter_map(|(idx, (a, b))| {
                (a.is_finite() && b.is_finite()).then_some((a.min(*b), a.max(*b), idx))
            })
            .collect();
        boxed.sort_unstable_by(|a, b| a.0.x.total_cmp(&b.0.x));
        let eps = 1e-7;
        for (i, &(alo, ahi, ai)) in boxed.iter().enumerate() {
            let (p0, p1) = segments[ai];
            let mut candidates = 0usize;
            for &(blo, bhi, bi) in &boxed[i + 1..] {
                if blo.x > ahi.x + eps {
                    break;
                }
                if blo.y > ahi.y + eps || bhi.y < alo.y - eps {
                    continue;
                }
                candidates += 1;
                if candidates > 256 {
                    break;
                }
                let (q0, q1) = segments[bi];
                if let Some(x) = crossing(p0, p1, q0, q1) {
                    out.push(x);
                }
            }
        }
        out
    }

    /// The point of a line nearest `on_plane`, for a line within `radius`
    /// of `at` on screen.
    pub fn on_line(&self, at: DVec2, on_plane: DVec2, radius: f64) -> Option<DVec2> {
        let line = self.line_near(at, radius)?;
        let [a, b] = *self.lines.get(line as usize)?;
        let (pa, pb) = (*self.points.get(a as usize)?, *self.points.get(b as usize)?);
        let d = pb - pa;
        let t = ((on_plane - pa).dot(d) / d.length_squared().max(1e-24)).clamp(0.0, 1.0);
        Some(pa + d * t)
    }

    /// The line nearest `at` on screen within `radius`, points or no points:
    /// what the trim tool acts on.
    pub fn line_near(&self, at: DVec2, radius: f64) -> Option<u32> {
        self.lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let pa = (*self.screen.get(l[0] as usize)?)?;
                let pb = (*self.screen.get(l[1] as usize)?)?;
                let d = pb - pa;
                let t = ((at - pa).dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0);
                Some((i as u32, (pa + d * t).distance(at)))
            })
            .filter(|(_, d)| *d <= radius)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    fn ends(&self, line: u32) -> Option<[u32; 2]> {
        self.lines.get(line as usize).copied()
    }
}

/// Picks that can never make what the tool makes: a point fixed as a line,
/// two circles made perpendicular.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CannotConstrain;

/// What a set of picks makes under a constraint tool: the operator's kind,
/// by its tag, and its points — or `None` while more picks are wanted.
/// `Err` when the picks can never make it.
pub fn constraint_for(
    kind: &'static str,
    picks: &[Pick],
    g: &Geometry,
) -> Result<Option<(&'static str, Vec<u32>)>, CannotConstrain> {
    use Pick::*;
    let line = |l: u32| g.ends(l).ok_or(CannotConstrain);
    Ok(Some(match (kind, picks) {
        ("horizontal" | "vertical", [Line(l)]) => (kind, line(*l)?.to_vec()),
        ("horizontal" | "vertical", [Point(a), Point(b)]) => (kind, vec![*a, *b]),
        ("fixed", [Point(a)]) => ("fixed", vec![*a]),
        ("coincident", [Point(a), Point(b)]) => ("coincident", vec![*a, *b]),
        ("coincident", [Point(p), Line(l)] | [Line(l), Point(p)]) => {
            let [a, b] = line(*l)?;
            ("on_line", vec![*p, a, b])
        }
        ("coincident", [Point(p), Round { centre, .. }] | [Round { centre, .. }, Point(p)]) => {
            ("coincident", vec![*p, *centre])
        }
        ("concentric", [Round { centre: a, .. }, Round { centre: b, .. }]) => {
            ("coincident", vec![*a, *b])
        }
        ("parallel" | "perpendicular" | "equal", [Line(x), Line(y)]) => {
            let ([a, b], [c, d]) = (line(*x)?, line(*y)?);
            (kind, vec![a, b, c, d])
        }
        ("equal", [Round { centre: a, on: b }, Round { centre: c, on: d }]) => {
            ("equal", vec![*a, *b, *c, *d])
        }
        ("tangent", [Line(l), Round { centre, on }] | [Round { centre, on }, Line(l)]) => {
            let [a, b] = line(*l)?;
            ("tangent", vec![a, b, *centre, *on])
        }
        (_, []) => return Ok(None),
        // One pick of a pair: wait for the second, if it could still make it.
        ("coincident" | "concentric" | "parallel" | "perpendicular" | "equal" | "tangent", [_]) => {
            return Ok(None)
        }
        ("horizontal" | "vertical", [Point(_)]) => return Ok(None),
        _ => return Err(CannotConstrain),
    }))
}

/// What the dimension tool makes of its picks: a distance between two
/// points (a line's ends, a circle's centre and rim), or an angle between
/// two lines — or `None` while it waits for a second pick.
pub fn dimension_for(
    picks: &[Pick],
    g: &Geometry,
) -> Result<Option<(&'static str, Vec<u32>)>, CannotConstrain> {
    use Pick::*;
    Ok(Some(match picks {
        [Line(l)] => ("distance", g.ends(*l).ok_or(CannotConstrain)?.to_vec()),
        [Round { centre, on }] => ("distance", vec![*centre, *on]),
        [Point(a), Point(b)] => ("distance", vec![*a, *b]),
        [Line(x), Line(y)] => {
            let ([a, b], [c, d]) = (
                g.ends(*x).ok_or(CannotConstrain)?,
                g.ends(*y).ok_or(CannotConstrain)?,
            );
            ("angle", vec![a, b, c, d])
        }
        [Point(_)] | [] => return Ok(None),
        _ => return Err(CannotConstrain),
    }))
}

/// [`constraint_for`] in a drawing: the `draft.constrain` kind, by its tag,
/// and what it holds. A point on a line or a circle is held on it, as in a
/// CAD program; a point that is no entity's (the origin) holds nothing.
pub fn drawing_constraint_for(
    kind: &'static str,
    picks: &[Pick],
    g: &Geometry,
) -> Result<Option<(&'static str, Vec<EntityRef>)>, CannotConstrain> {
    use Pick::*;
    let point = |v: u32| g.point_ref(v).ok_or(CannotConstrain);
    let whole = |p: Pick| g.entity_of(p).map(EntityRef::whole).ok_or(CannotConstrain);
    let curve = |p: &Pick| matches!(p, Line(_) | Round { .. });
    Ok(Some(match (kind, picks) {
        ("horizontal" | "vertical", [l @ Line(_)]) => (kind, vec![whole(*l)?]),
        ("horizontal" | "vertical", [Point(a), Point(b)]) => (kind, vec![point(*a)?, point(*b)?]),
        ("fixed", [Point(a)]) => ("fixed", vec![point(*a)?]),
        ("coincident", [Point(a), Point(b)]) => ("coincident", vec![point(*a)?, point(*b)?]),
        ("coincident", [Point(p), c] | [c, Point(p)]) if curve(c) => {
            ("point_on", vec![point(*p)?, whole(*c)?])
        }
        ("concentric", [a @ Round { .. }, b @ Round { .. }]) => {
            ("concentric", vec![whole(*a)?, whole(*b)?])
        }
        ("parallel" | "perpendicular" | "collinear", [a @ Line(_), b @ Line(_)]) => {
            (kind, vec![whole(*a)?, whole(*b)?])
        }
        ("equal", [a, b]) if curve(a) && curve(b) => ("equal", vec![whole(*a)?, whole(*b)?]),
        ("tangent", [a, b]) if curve(a) && curve(b) => ("tangent", vec![whole(*a)?, whole(*b)?]),
        ("midpoint", [Point(p), l @ Line(_)] | [l @ Line(_), Point(p)]) => {
            ("midpoint", vec![point(*p)?, whole(*l)?])
        }
        ("symmetric", [Point(a), Point(b), l @ Line(_)]) => {
            ("symmetric", vec![point(*a)?, point(*b)?, whole(*l)?])
        }
        ("midpoint", [_]) | ("symmetric", [Point(_)] | [Point(_), Point(_)]) => return Ok(None),
        (_, []) => return Ok(None),
        (
            "coincident" | "concentric" | "parallel" | "perpendicular" | "collinear" | "equal"
            | "tangent",
            [_],
        ) => return Ok(None),
        ("horizontal" | "vertical", [Point(_)]) => return Ok(None),
        _ => return Err(CannotConstrain),
    }))
}

/// [`dimension_for`] in a drawing: the `draft.dimension` kind, by its tag,
/// and what it measures — a line's length, a circle's diameter, an arc's
/// radius, two points apart, two lines' angle.
pub fn drawing_dimension_for(
    picks: &[Pick],
    g: &Geometry,
    d: &Drawing,
) -> Result<Option<(&'static str, Vec<EntityRef>)>, CannotConstrain> {
    use Pick::*;
    let point = |v: u32| g.point_ref(v).ok_or(CannotConstrain);
    let entity = |p: Pick| g.entity_of(p).ok_or(CannotConstrain);
    let is_line = |p: Pick| {
        g.entity_of(p)
            .is_some_and(|e| matches!(d.curve(e), Some(Curve2D::Line { .. })))
    };
    Ok(Some(match picks {
        [l @ Line(_)] if is_line(*l) => ("aligned", vec![EntityRef::whole(entity(*l)?)]),
        // A piece of a polyline: between its ends.
        [Line(l)] => {
            let [a, b] = g.ends(*l).ok_or(CannotConstrain)?;
            ("aligned", vec![point(a)?, point(b)?])
        }
        [r @ Round { .. }] => {
            let e = entity(*r)?;
            let kind = match d.curve(e) {
                Some(Curve2D::Circle { .. }) => "diameter",
                Some(Curve2D::Arc { .. }) => "radius",
                _ => return Err(CannotConstrain),
            };
            (kind, vec![EntityRef::whole(e)])
        }
        [Point(a), Point(b)] => ("aligned", vec![point(*a)?, point(*b)?]),
        [x @ Line(_), y @ Line(_)] if is_line(*x) && is_line(*y) => {
            let (ex, ey) = (entity(*x)?, entity(*y)?);
            // Two lines that run the same way have no angle between them
            // to hold — nought or a half turn was what they got. Upright or
            // level, they are a distance apart: a rectangle's width, taken
            // from two of its sides.
            let along = |e| match d.curve(e) {
                Some(Curve2D::Line { a, b }) => (*b - *a).normalize_or_zero(),
                _ => DVec2::ZERO,
            };
            let (u, v) = (along(ex), along(ey));
            if u.perp_dot(v).abs() < 1e-6 {
                let kind = if u.x.abs() < 1e-6 {
                    "horizontal"
                } else if u.y.abs() < 1e-6 {
                    "vertical"
                } else {
                    return Err(CannotConstrain);
                };
                (
                    kind,
                    vec![
                        EntityRef::at(ex, Part::Start),
                        EntityRef::at(ey, Part::Start),
                    ],
                )
            } else {
                ("angular", vec![EntityRef::whole(ex), EntityRef::whole(ey)])
            }
        }
        [Point(_)] | [] => return Ok(None),
        _ => return Err(CannotConstrain),
    }))
}

/// A length typed with its unit — `20mm`, `1.5 in`, `2 cm` — as so many
/// of the scene's own unit, which is `unit` metres; a bare number is
/// itself. `None` for what is neither: a parameter's name, an expression.
/// What a person arriving from Fusion or SolidWorks types into a
/// dimension, in whatever unit the drawing they are reading from uses.
pub fn typed_with_unit(text: &str, unit: f64) -> Option<f64> {
    let t = text.trim();
    if let Ok(v) = t.parse::<f64>() {
        return Some(v);
    }
    let split = t.find(|c: char| c.is_alphabetic() || c == '"' || c == '\'')?;
    let (number, name) = t.split_at(split);
    let v: f64 = number.trim().parse().ok()?;
    let metres = match name.trim().to_lowercase().as_str() {
        "mm" => 1e-3,
        "cm" => 1e-2,
        "m" => 1.0,
        "um" | "µm" | "μm" => 1e-6,
        "in" | "inch" | "inches" | "\"" => 0.0254,
        "ft" | "foot" | "feet" | "'" => 0.3048,
        "mil" | "thou" => 2.54e-5,
        _ => return None,
    };
    (unit > 0.0).then_some(v * metres / unit)
}

/// `3.start`: a reference as the drafting operators read it.
pub fn ref_text(r: EntityRef) -> String {
    let part = match r.part {
        Part::Whole => return r.entity.0.to_string(),
        Part::Start => "start".to_string(),
        Part::End => "end".to_string(),
        Part::Center => "center".to_string(),
        Part::Mid => "mid".to_string(),
        Part::Vertex(i) => format!("v{i}"),
    };
    format!("{}.{part}", r.entity.0)
}

/// How near, in radians, the line tool's next segment has to come to a
/// direction to be turned onto it: two degrees.
pub const INFER_ANGLE: f64 = 2.0 * std::f64::consts::PI / 180.0;

/// The line tool's next segment from `from` toward `to`, turned onto the
/// nearest of what Fusion infers while drawing — level, upright, along or
/// square to a line of the drawing, on along an arc that ends at `from` —
/// when it comes within [`INFER_ANGLE`] of it. The point it then goes to
/// (as far along as `to` is) and what it was turned square to; `None` when
/// nothing is near enough.
pub fn infer_segment(d: &Drawing, from: DVec2, to: DVec2) -> Option<(DVec2, &'static str)> {
    let run = to - from;
    let len = run.length();
    if len < 1e-12 {
        return None;
    }
    let angle = run.y.atan2(run.x);
    // Each direction a line may be turned onto, the same either way along.
    let mut ways: Vec<(DVec2, &'static str)> = vec![(DVec2::X, "H"), (DVec2::Y, "V")];
    for e in &d.entities {
        match &e.kind {
            EntityKind::Curve(Curve2D::Line { a, b }) => {
                let dir = (*b - *a).normalize_or_zero();
                if dir != DVec2::ZERO {
                    ways.push((dir, "//"));
                    ways.push((dir.perp(), "⊥"));
                }
            }
            // An arc ending where the segment starts: on along it.
            EntityKind::Curve(c @ Curve2D::Arc { .. }) => {
                let (lo, hi) = c.domain();
                for t in [lo, hi] {
                    if c.point(t).distance(from) <= 1e-9 * from.length().max(1.0) {
                        let dir = c.derivative(t).normalize_or_zero();
                        if dir != DVec2::ZERO {
                            ways.push((dir, "T"));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let off = |dir: DVec2| {
        let a = dir.y.atan2(dir.x);
        // The difference either way along, folded into [0, π/2].
        let d = (angle - a).rem_euclid(std::f64::consts::PI);
        d.min(std::f64::consts::PI - d)
    };
    // Level and upright first, as Fusion prefers them, then the nearest.
    let best = ways
        .iter()
        .filter(|(dir, _)| off(*dir) <= INFER_ANGLE)
        .min_by(|a, b| {
            let rank = |g: &str| u8::from(!matches!(g, "H" | "V"));
            (rank(a.1), off(a.0))
                .partial_cmp(&(rank(b.1), off(b.0)))
                .unwrap_or(std::cmp::Ordering::Equal)
        })?;
    let dir = if run.dot(best.0) >= 0.0 {
        best.0
    } else {
        -best.0
    };
    Some((from + dir * run.dot(dir), best.1))
}

/// A typed length in the scene's unit, as metres: "40", "12.5", "2cm", or
/// "40,20" for two. Commas and spaces separate.
pub fn typed_lengths(text: &str, unit_metres: f64) -> Vec<f64> {
    text.split([',', ' ', ';'])
        .filter(|t| !t.trim().is_empty())
        .filter_map(|t| typed_with_unit(t.trim(), unit_metres).map(|v| v * unit_metres))
        .filter(|v| v.is_finite())
        .collect()
}

/// Structured 2D CAD coordinate entry: absolute (`#x,y`), relative (`@dx,dy`),
/// or polar (`dist<angle_deg` / `@dist<angle_deg`), with components in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CadCoord {
    Absolute(DVec2),
    Relative(DVec2),
    Polar { length: f64, angle_deg: f64 },
}

impl CadCoord {
    /// Resolves this coordinate relative to `base` (ignored for `Absolute`).
    pub fn resolve(self, base: DVec2) -> DVec2 {
        match self {
            Self::Absolute(p) => p,
            Self::Relative(d) => base + d,
            Self::Polar { length, angle_deg } => {
                let rad = angle_deg.to_radians();
                base + DVec2::new(rad.cos(), rad.sin()) * length
            }
        }
    }
}

/// Parses CAD coordinate notation (`@dx,dy`, `#x,y`, or `length<angle_deg`)
/// into metres. Plain bare numbers without `@`, `#`, or `<` return `None` so
/// tool-specific dimension semantics (`typed_lengths`) continue unchanged.
pub fn parse_cad_coord(text: &str, unit_metres: f64) -> Option<CadCoord> {
    let s = text.trim();
    if s.is_empty() {
        return None;
    }
    let metres = |part: &str| typed_with_unit(part.trim(), unit_metres).map(|v| v * unit_metres);
    if let Some((dist_s, ang_s)) = s.strip_prefix('@').unwrap_or(s).split_once('<') {
        let length = metres(dist_s)?;
        let angle_deg = ang_s
            .trim()
            .trim_end_matches("deg")
            .trim_end_matches('°')
            .trim()
            .parse::<f64>()
            .ok()?;
        if length.is_finite() && angle_deg.is_finite() {
            return Some(CadCoord::Polar { length, angle_deg });
        }
        return None;
    }
    if let Some(rest) = s.strip_prefix('#') {
        let (xs, ys) = rest.split_once([',', ' ', ';'])?;
        let x = metres(xs)?;
        let y = metres(ys)?;
        if x.is_finite() && y.is_finite() {
            return Some(CadCoord::Absolute(DVec2::new(x, y)));
        }
        return None;
    }
    if let Some(rest) = s.strip_prefix('@') {
        let (xs, ys) = rest.split_once([',', ' ', ';'])?;
        let dx = metres(xs)?;
        let dy = metres(ys)?;
        if dx.is_finite() && dy.is_finite() {
            return Some(CadCoord::Relative(DVec2::new(dx, dy)));
        }
        return None;
    }
    None
}

/// Whether a key's text belongs in a typed number or CAD coordinate.
pub fn typing(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '.' | '-' | ',' | ' ' | '@' | '#' | '<')
}

/// Where the next point of a line goes when a length is typed: from the
/// last point toward the pointer, that far.
pub fn along(from: DVec2, toward: DVec2, length: f64) -> DVec2 {
    let d = (toward - from).normalize_or(DVec2::X);
    from + d * length
}

/// A drawn rectangle's far corner when a width and a height are typed: the
/// pointer says which way each goes.
pub fn corner(from: DVec2, toward: DVec2, w: f64, h: f64) -> DVec2 {
    let sx = if toward.x < from.x { -1.0 } else { 1.0 };
    let sy = if toward.y < from.y { -1.0 } else { 1.0 };
    from + DVec2::new(sx * w.abs(), sy * h.abs())
}

/// The tools' state.
#[derive(Clone, Debug, Default)]
pub struct SketchUi {
    pub tool: Tool,
    /// Where a drawing tool's first point is measured from, when it is
    /// typed rather than clicked: the point the pointer was on when the
    /// first number was typed — a corner of a face's outline, an end, a
    /// centre — or the sketch's origin when it was on none. The point goes
    /// as far from it as is typed, across and up: "20, 10" and Enter.
    pub from: Option<DVec2>,
    /// Points clicked so far by a drawing tool, each with the existing point
    /// it landed on (plus one; zero for none).
    pub clicks: Vec<(DVec2, u32)>,
    /// The pointer on the plane, snapped, and what it snapped to.
    pub hover: Option<(DVec2, u32)>,
    /// What a constraint or dimension tool has picked so far.
    pub picks: Vec<Pick>,
    /// What has been typed since the last click.
    pub typed: String,
    /// Active CAD command-line input buffer (opened with `/` or `:`), e.g. `REC`, `CHA`, `TR`.
    pub command: Option<String>,
    /// The regions picked for an extrude or a revolve: a point in each.
    pub seeds: Vec<DVec2>,
    /// The revolve's axis: a line's two points.
    pub axis: Option<[u32; 2]>,
    /// Selected points and lines.
    pub points: Vec<u32>,
    pub lines: Vec<u32>,
    /// What is being dragged, if anything.
    pub drag: Option<SketchDrag>,
    /// Whether the drag was taken up with G and follows the pointer with no
    /// button held: a click sets it down, Escape or the right button puts
    /// it back.
    pub grab: bool,
    /// The line the trim tool is over, and where on the plane.
    pub trim: Option<(u32, DVec2)>,
    /// The hover was caught by snapping — a midpoint, a crossing, the grid,
    /// the scene — rather than by a point of the sketch.
    pub snapped: bool,
    /// The line tool's pointer is on the first point of the outline being
    /// drawn: a click there closes it.
    pub closing: bool,
    /// A drag-box: where it began and where the pointer is, on screen.
    pub band: Option<[DVec2; 2]>,
    /// What the line tool's next segment was turned square to, as Fusion
    /// shows it by the pointer: "H", "V", "//", "⊥" or "T".
    pub inferred: Option<&'static str>,
    /// The line tool's next segment is a tangent arc on from the last one
    /// (A while drawing), as Fusion's drag from a line's end draws.
    pub arc_next: bool,
    /// The tangent arc's start: the end it runs on from, where that is, and
    /// the way it leaves.
    pub tangent: Option<(EntityRef, DVec2, DVec2)>,
    /// The line tool's segments whose length was typed: each is dimensioned.
    pub typed_segments: Vec<u32>,
    /// When and where the select tool was last pressed, on screen: a second
    /// press soon after, at the same place, is a double-click.
    pub last_press: Option<(std::time::Instant, DVec2)>,
}

impl SketchUi {
    /// A tool taken up: whatever the last one was doing is dropped.
    /// A tool in hand. One that acts on what is selected — mirror, offset,
    /// pattern — keeps the selection, so choosing what to work on first and
    /// the tool after works; the rest start clean.
    pub fn take(&mut self, tool: Tool) {
        let keeps = matches!(tool, Tool::Mirror | Tool::Offset | Tool::Pattern);
        let (points, lines) = if keeps {
            (
                std::mem::take(&mut self.points),
                std::mem::take(&mut self.lines),
            )
        } else {
            Default::default()
        };
        *self = SketchUi {
            tool,
            hover: self.hover,
            points,
            lines,
            ..Default::default()
        };
    }

    /// Clicks, picks and typing dropped; the tool stays in hand.
    pub fn reset(&mut self) {
        let (tool, hover) = (self.tool, self.hover);
        *self = SketchUi {
            tool,
            hover,
            ..Default::default()
        };
    }
}

// --- the overlay's picture of the sketches, and the feature list ------------

/// How finely a drawing's curves are drawn: a thousandth of its size.
pub fn drawing_tolerance(d: &Drawing) -> f64 {
    let (lo, hi) = d
        .entities
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Curve(c) => Some(c.bounds()),
            EntityKind::Point(p) => Some((*p, *p)),
            _ => None,
        })
        .fold(
            (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
            |(lo, hi), (a, b)| (lo.min(a), hi.max(b)),
        );
    if lo.x > hi.x {
        return 1e-5;
    }
    ((hi - lo).length() * 1e-3).max(1e-7)
}

/// A drawing's curves as straight pieces in its own plane, a thousandth of
/// its size off at the most: what is drawn of it when it is not being drawn
/// in, and what is snapped to and clicked.
/// Whether an entity of a drawing is reference, not drawing: brought in to
/// draw against — a face's outline, a part's edges projected — on the
/// PROJECTED layer, or (in drawings made before that layer was used for
/// it) a curve every point of which is held where it is.
pub fn is_reference(d: &Drawing, e: &kreate_scene::drawing::Entity) -> bool {
    use kreate_scene::drawing::Constraint;
    if d.layer(e.layer).is_some_and(|l| l.name == "PROJECTED") {
        return true;
    }
    // Before that layer was used for it, a face's outline was one closed
    // polyline with every corner held. Only that: a circle whose centre is
    // fixed, a line held at both ends, are the user's own, held.
    if !matches!(
        e.kind,
        EntityKind::Curve(Curve2D::Polyline { closed: true, .. })
    ) {
        return false;
    }
    let parts = d.parts(e.id);
    !parts.is_empty()
        && parts.iter().all(|(r, _)| {
            d.constraints
                .iter()
                .any(|c| matches!(c, Constraint::Fixed(at, _) if at == r))
        })
}

/// [`drawing_pieces`] without what is only reference: what was drawn.
pub fn drawing_own_pieces(d: &Drawing) -> Vec<[DVec2; 2]> {
    let tol = drawing_tolerance(d);
    let mut out = Vec::new();
    for e in d.entities.iter().filter(|e| !is_reference(d, e)) {
        if let EntityKind::Curve(c) = &e.kind {
            for w in c.tessellate(tol).windows(2) {
                out.push([w[0], w[1]]);
            }
        }
    }
    out
}

pub fn drawing_pieces(d: &Drawing) -> Vec<[DVec2; 2]> {
    let tol = drawing_tolerance(d);
    let curves = d.entities.iter().filter_map(|e| match &e.kind {
        EntityKind::Curve(c) => Some(c),
        _ => None,
    });
    let mut out = Vec::new();
    for c in curves {
        let pts = c.tessellate(tol);
        for w in pts.windows(2) {
            out.push([w[0], w[1]]);
        }
    }
    out
}

/// Every sketch's and drawing's lines in the world, with the object they
/// are of: sketches by their line list, drawings by [`drawing_pieces`].
pub fn world_lines(
    doc: &kreate_scene::Document,
    id: kreate_scene::document::ObjectId,
    o: &kreate_scene::document::Object,
) -> Vec<[kreate_math::DVec3; 2]> {
    use kreate_math::DVec3;
    let world = doc.world_transform(id);
    let w = |p: DVec2| world.transform_point3(DVec3::new(p.x, p.y, 0.0));
    if let Some(d) = o.drawing.as_deref() {
        // Not what it was drawn against: a face's outline lies on the
        // face's own edges, and drawn again as the sketch it was a
        // rectangle nobody drew.
        return drawing_own_pieces(d)
            .into_iter()
            .map(|[a, b]| [w(a), w(b)])
            .collect();
    }
    let pts = kreate_ops::ops::sketch_draw::points(doc, id);
    o.sketch_lines
        .iter()
        .filter_map(|[a, b]| Some([w(*pts.get(*a as usize)?), w(*pts.get(*b as usize)?)]))
        .collect()
}

/// One sketch's points to catch or to be caught by, in the world: a
/// drawing's ends, centres and middles; an older sketch's points.
pub fn world_points(
    doc: &kreate_scene::Document,
    id: kreate_scene::document::ObjectId,
    o: &kreate_scene::document::Object,
) -> Vec<kreate_math::DVec3> {
    use kreate_math::DVec3;
    let world = doc.world_transform(id);
    let w = |p: DVec2| world.transform_point3(DVec3::new(p.x, p.y, 0.0));
    if let Some(d) = o.drawing.as_deref() {
        return d
            .entities
            .iter()
            .flat_map(|e| d.parts(e.id))
            .map(|(_, p)| w(p))
            .collect();
    }
    kreate_ops::ops::sketch_draw::points(doc, id)
        .into_iter()
        .skip(1)
        .map(w)
        .collect()
}

/// Whether an object is a sketch: an older one's lines, or a drawing.
pub fn is_sketch(o: &kreate_scene::document::Object) -> bool {
    !o.sketch_lines.is_empty() || o.drawing.is_some()
}

/// Of `seeds`, those inside what is selected — `picked`, the points and
/// lines picked — by the box round it. `None` when nothing is selected,
/// and when what is selected holds none of them.
pub fn seeds_inside(
    g: &Geometry,
    picked: &(Vec<u32>, Vec<u32>),
    seeds: &[DVec2],
) -> Option<Vec<DVec2>> {
    let (points, lines) = picked;
    let mut lo = DVec2::splat(f64::INFINITY);
    let mut hi = DVec2::splat(f64::NEG_INFINITY);
    let corners = points.iter().copied().chain(
        lines
            .iter()
            .filter_map(|l| g.lines.get(*l as usize))
            .flatten()
            .copied(),
    );
    for v in corners {
        if let Some(p) = g.points.get(v as usize) {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    let reach = (hi - lo).max_element() * 1e-6;
    let inside: Vec<DVec2> = seeds
        .iter()
        .filter(|s| {
            s.x >= lo.x - reach && s.y >= lo.y - reach && s.x <= hi.x + reach && s.y <= hi.y + reach
        })
        .copied()
        .collect();
    (!inside.is_empty()).then_some(inside)
}

/// Every sketch's lines but `active`'s, in the world: what the overlay draws
/// thin, since a sketch has no faces for the renderer to draw.
pub fn other_lines(
    doc: &kreate_scene::Document,
    active: Option<kreate_scene::document::ObjectId>,
) -> Vec<[kreate_math::DVec3; 2]> {
    let mut others = Vec::new();
    for (id, o) in doc.objects() {
        if (o.sketch_lines.is_empty() && o.drawing.is_none())
            || Some(id) == active
            || !doc.is_shown(id)
        {
            continue;
        }
        others.extend(world_lines(doc, id, o));
    }
    others
}

/// The shown sketch whose line passes nearest `at` on screen, within
/// `reach` points: what a click in object mode selects. A sketch has no
/// surface, so the id buffer never finds it.
pub fn sketch_under(
    doc: &kreate_scene::Document,
    projector: &kreate_ui::object_glyph::Projector,
    at: egui::Pos2,
    reach: f32,
) -> Option<kreate_scene::document::ObjectId> {
    let mut best: Option<(f32, kreate_scene::document::ObjectId)> = None;
    for (id, o) in doc.objects() {
        if (o.sketch_lines.is_empty() && o.drawing.is_none()) || !doc.is_shown(id) {
            continue;
        }
        for [p, q] in world_lines(doc, id, o) {
            let (Some(p), Some(q)) = (projector.project(p), projector.project(q)) else {
                continue;
            };
            let d = segment_distance(at, p, q);
            if d <= reach && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, id));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// How far `at` is from the segment `p`–`q`, on screen.
fn segment_distance(at: egui::Pos2, p: egui::Pos2, q: egui::Pos2) -> f32 {
    let (d, w) = (q - p, at - p);
    let t = if d.length_sq() > 1e-12 {
        (w.dot(d) / d.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p + d * t).distance(at)
}

/// [`other_lines`], each with how it is selected: 0 not, 1 its sketch is
/// selected, 2 its sketch is the active object — for the overlay to draw a
/// selected sketch as a selected object is drawn.
pub fn other_lines_marked(
    doc: &kreate_scene::Document,
    active: Option<kreate_scene::document::ObjectId>,
) -> Vec<([kreate_math::DVec3; 2], u8)> {
    let mut out = Vec::new();
    for (id, o) in doc.objects() {
        if (o.sketch_lines.is_empty() && o.drawing.is_none())
            || Some(id) == active
            || !doc.is_shown(id)
        {
            continue;
        }
        let mark = if doc.selection.active == Some(id) && doc.selection.contains(id) {
            2
        } else if doc.selection.contains(id) {
            1
        } else {
            0
        };
        out.extend(world_lines(doc, id, o).into_iter().map(|l| (l, mark)));
    }
    out
}

/// The other sketches' points a drawing can start from, in the world: their
/// ends and corners, lone points and the centres of their circles and arcs
/// — not the points round a circle, which are only how it is drawn, nor any
/// sketch's origin.
pub fn other_points(
    doc: &kreate_scene::Document,
    active: Option<kreate_scene::document::ObjectId>,
) -> Vec<kreate_math::DVec3> {
    use kreate_math::DVec3;
    let mut out = Vec::new();
    for (id, o) in doc.objects() {
        if (o.sketch_lines.is_empty() && o.sketch.is_empty() && o.drawing.is_none())
            || Some(id) == active
            || !doc.is_shown(id)
        {
            continue;
        }
        let world = doc.world_transform(id);
        if let Some(d) = o.drawing.as_deref() {
            for e in &d.entities {
                for (_, p) in d.parts(e.id) {
                    out.push(world.transform_point3(DVec3::new(p.x, p.y, 0.0)));
                }
            }
            continue;
        }
        let pts = kreate_ops::ops::sketch_draw::points(doc, id);
        let mut along = vec![false; pts.len()];
        for c in &o.sketch {
            match c {
                Constraint::Circle { ring, .. } => {
                    for v in ring {
                        if let Some(a) = along.get_mut(*v as usize) {
                            *a = true;
                        }
                    }
                }
                Constraint::Arc { ring, .. } if ring.len() > 2 => {
                    for v in &ring[1..ring.len() - 1] {
                        if let Some(a) = along.get_mut(*v as usize) {
                            *a = true;
                        }
                    }
                }
                Constraint::Spline { ring, .. } => {
                    for v in ring {
                        if let Some(a) = along.get_mut(*v as usize) {
                            *a = true;
                        }
                    }
                }
                _ => {}
            }
        }
        for (i, p) in pts.iter().enumerate().skip(1) {
            if !along[i] {
                out.push(world.transform_point3(DVec3::new(p.x, p.y, 0.0)));
            }
        }
    }
    out
}

/// The feature list: every feature, and each sketch just before the first
/// feature made from it, in the order they were made.
pub fn feature_rows(
    doc: &kreate_scene::Document,
    catalog: &kreate_i18n::Catalog,
    status: &dyn Fn(kreate_scene::Uid) -> Vec<kreate_scene::feature::FeatureStatus>,
) -> Vec<crate::shell::FeatureRow> {
    let mut rows = Vec::new();
    for (_, o) in doc.objects() {
        let failed = if o.features.is_empty() {
            Vec::new()
        } else {
            status(o.uid)
        };
        for (i, f) in o.features.iter().enumerate() {
            let mut aux_u32 = 0u32;
            let mut aux_u32_b = 0u32;
            let mut aux_f64 = 0.0f64;
            let mut aux_vec = [0.0f64; 3];
            let mut aux_vec2 = [0.0f64; 3];
            let (revolve, amount, symmetric) = match &f.shape {
                kreate_scene::feature::Shape::Extrude {
                    distance,
                    symmetric,
                    ..
                } => (false, *distance, *symmetric),
                kreate_scene::feature::Shape::Revolve { angle, .. } => (true, *angle, false),
                kreate_scene::feature::Shape::Round {
                    radius,
                    chamfer,
                    distance2,
                    ..
                } => {
                    aux_u32 = u32::from(*chamfer);
                    aux_f64 = *distance2;
                    (false, *radius, false)
                }
                kreate_scene::feature::Shape::Shell {
                    thickness, open, ..
                } => {
                    aux_u32 = *open;
                    (false, *thickness, false)
                }
                kreate_scene::feature::Shape::Draft { angle, pull, .. } => {
                    aux_vec = *pull;
                    (true, *angle, false)
                }
                kreate_scene::feature::Shape::Rib {
                    thickness,
                    depth,
                    flip,
                } => {
                    aux_f64 = *depth;
                    (false, *thickness, *flip)
                }
                kreate_scene::feature::Shape::ImportedBrep { .. } => (false, 0.0, false),
                kreate_scene::feature::Shape::Pattern {
                    count,
                    step,
                    count2,
                    step2,
                    ..
                } => {
                    aux_u32 = *count2;
                    aux_vec = *step;
                    aux_vec2 = *step2;
                    (false, f64::from(*count), false)
                }
                kreate_scene::feature::Shape::Circular {
                    count, axis, angle, ..
                } => {
                    aux_u32 = *axis;
                    aux_f64 = *angle;
                    (false, f64::from(*count), false)
                }
                kreate_scene::feature::Shape::Mirror { axis, .. } => {
                    aux_u32 = *axis;
                    (false, 0.0, false)
                }
                kreate_scene::feature::Shape::Split { other, .. } => (false, 0.0, *other),
                kreate_scene::feature::Shape::Loft { .. } => (false, 0.0, false),
                kreate_scene::feature::Shape::Sweep {
                    scale_end, caps, ..
                } => (false, *scale_end, *caps),
                kreate_scene::feature::Shape::SheetMetal {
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
                    (false, *height, *flat)
                }
                kreate_scene::feature::Shape::Hole {
                    kind,
                    size,
                    diameter,
                    depth,
                    through,
                } => {
                    aux_u32 = *kind;
                    aux_u32_b = *size;
                    aux_f64 = *diameter;
                    (false, *depth, *through)
                }
            };
            let kind = catalog.get(match f.kind_tag() {
                "revolve" => "sketch-tool-revolve",
                "fillet" => "feature-fillet",
                "chamfer" => "feature-chamfer",
                "shell" => "feature-shell",
                "draft" => "feature-draft",
                "rib" => "feature-rib",
                "imported_brep" => "feature-imported-brep",
                "pattern" => "feature-pattern",
                "circular" => "feature-circular",
                "mirror" => "feature-mirror",
                "split" => "feature-split",
                "sweep" => "feature-sweep",
                "loft" => "feature-loft",
                "sheet_metal" => "feature-sheet-metal",
                "hole" => "feature-hole",
                _ => "sketch-tool-extrude",
            });
            let more = match f.shape {
                kreate_scene::feature::Shape::Extrude { more, .. } => more,
                _ => Default::default(),
            };
            let operation = match f.operation {
                kreate_scene::feature::Operation::Join => 0,
                kreate_scene::feature::Operation::Cut => 1,
                kreate_scene::feature::Operation::Intersect => 2,
            };
            rows.push(crate::shell::FeatureRow {
                order: f.order * 2 + 1,
                // Its own name, given; else its kind and its place.
                // i18n-exempt: a translated name and its place on the timeline
                label: if f.name.is_empty() {
                    format!("{kind} {}", f.order)
                } else {
                    f.name.clone()
                },
                feature_order: f.order,
                failed: failed.get(i).copied().flatten().map(|key| catalog.get(key)),
                made: failed.get(i).copied().flatten() == Some(kreate_scene::feature::NOT_EXACT),
                rolled_out: doc.design.rollback.is_some_and(|r| f.order > r),
                body: o.name.clone(),
                index: i as u32,
                is_sketch: false,
                kind: f.kind_tag().to_string(),
                revolve,
                amount,
                symmetric,
                cut: operation == 1,
                operation,
                through: more.through,
                second: more.second,
                offset: more.offset,
                taper: more.taper,
                aux_u32,
                aux_u32_b,
                aux_f64,
                aux_vec,
                aux_vec2,
                suppressed: f.suppressed,
                count: o.features.len() as u32,
                expression: doc
                    .design
                    .binding(&kreate_scene::design::Bound::FeatureAmount {
                        body: o.uid,
                        order: f.order,
                    })
                    .map(|b| b.expression.clone()),
            });
        }
    }
    // Each sketch just before the first feature made from it.
    for (_, o) in doc.objects() {
        if o.sketch_lines.is_empty() && o.sketch.is_empty() && o.drawing.is_none() {
            continue;
        }
        let first = doc
            .objects()
            .flat_map(|(_, b)| b.features.iter())
            .filter(|f| Some(f.sketch) == Some(o.uid))
            .map(|f| f.order * 2)
            .min()
            .unwrap_or(u64::MAX);
        rows.push(crate::shell::FeatureRow {
            order: first,
            label: o.name.clone(),
            body: String::new(),
            index: 0,
            is_sketch: true,
            kind: "sketch".to_string(),
            revolve: false,
            amount: 0.0,
            symmetric: false,
            cut: false,
            operation: 0,
            through: false,
            second: 0.0,
            offset: 0.0,
            taper: 0.0,
            aux_u32: 0,
            aux_u32_b: 0,
            aux_f64: 0.0,
            aux_vec: [0.0; 3],
            aux_vec2: [0.0; 3],
            suppressed: false,
            count: 0,
            expression: None,
            feature_order: 0,
            failed: None,
            made: true,
            rolled_out: false,
        });
    }
    rows.sort_by_key(|r| r.order);
    rows
}

/// The sketch being drawn as the overlay draws it: its lines and points by
/// how pinned they are, its marks and dimensions, and what the tool in hand
/// would draw. `pinned` is `kreate_scene::sketch::pinned` of its points.
/// Which points the constraints hold, for colouring: as
/// [`kreate_scene::sketch::pinned`], but a circle's points count as held once
/// its centre and size are. Turning a circle round its centre changes
/// nothing anyone drew, so the freedom is real to the solver and invisible to
/// the user, and a circle that showed blue however fully it was dimensioned
/// would make the colour mean nothing.
pub fn pinned(points: &[DVec2], constraints: &[Constraint]) -> Vec<bool> {
    let mut held = constraints.to_vec();
    for c in constraints {
        if let Constraint::Circle { centre, ring } = c {
            if let Some(first) = ring.first() {
                held.push(Constraint::Horizontal {
                    a: *centre,
                    b: *first,
                });
            }
        }
    }
    kreate_scene::sketch::pinned(points, &held)
}

pub fn view(
    doc: &kreate_scene::Document,
    id: kreate_scene::document::ObjectId,
    ui: &SketchUi,
    catalog: &kreate_i18n::Catalog,
    pinned: &[bool],
) -> crate::shell::SketchView {
    use crate::shell::{DimKind, SketchDim, SketchView};
    use kreate_math::DVec3;
    let world = doc.world_transform(id);
    let Some(object) = doc.object(id) else {
        return SketchView::default();
    };
    let points = kreate_ops::ops::sketch_draw::points(doc, id);
    let constraints = object.sketch.clone();
    let lines = object.sketch_lines.clone();
    let to_world = |p: DVec2| world.transform_point3(DVec3::new(p.x, p.y, 0.0));
    let pin = |v: u32| pinned.get(v as usize).copied().unwrap_or(false);
    // A dimension held to the parameters shows what holds it.
    let bound = |index: usize| {
        doc.design
            .binding(&kreate_scene::design::Bound::SketchDimension {
                sketch: object.uid,
                index: index as u32,
            })
            .map(|b| b.expression.clone())
    };
    let ring_point = |v: u32| {
        constraints.iter().any(|c| match c {
            Constraint::Circle { ring, .. } => ring.contains(&v),
            Constraint::Arc { ring, .. } => ring.len() > 2 && ring[1..ring.len() - 1].contains(&v),
            Constraint::Spline { ring, .. } => ring.contains(&v),
            _ => false,
        })
    };
    let mut view = SketchView {
        unit: (
            doc.design.length_unit.metres(),
            doc.design.length_unit.symbol(),
        ),
        tool: ui.tool.name(),
        typed: ui.typed.clone(),
        ..Default::default()
    };
    for (i, [a, b]) in lines.iter().enumerate() {
        let (Some(p), Some(q)) = (points.get(*a as usize), points.get(*b as usize)) else {
            continue;
        };
        view.lines.push((
            [to_world(*p), to_world(*q)],
            pin(*a) && pin(*b),
            ui.lines.contains(&(i as u32)),
            Constraint::is_construction(&constraints, [*a, *b]),
        ));
    }
    for (i, p) in points.iter().enumerate() {
        let v = i as u32;
        if !ring_point(v) {
            view.points
                .push((to_world(*p), pin(v), ui.points.contains(&v)));
        }
    }
    // The marks and the dimensions.
    let at = |v: u32| points.get(v as usize).copied().unwrap_or_default();
    let mid = |a: u32, b: u32| (at(a) + at(b)) * 0.5;
    let (m, sym) = view.unit;
    // The drawing's middle and size: a length's label goes on the side of
    // its line away from the middle, outside the shape, the way a drawing is
    // dimensioned, and stands off by a share of the whole.
    let centroid = if points.is_empty() {
        DVec2::ZERO
    } else {
        points.iter().copied().sum::<DVec2>() / points.len() as f64
    };
    let extent = points
        .iter()
        .map(|p| (*p - centroid).length())
        .fold(0.0f64, f64::max);
    let line_of_pair = |u: u32, v: u32| -> Vec<usize> {
        lines
            .iter()
            .enumerate()
            .filter_map(|(li, [x, y])| ((*x == u && *y == v) || (*x == v && *y == u)).then_some(li))
            .collect()
    };
    let mut push_badge = |at_pt: DVec2, label: &str, index: usize, assoc_lines: Vec<usize>| {
        view.badges.push(crate::shell::ConstraintBadge {
            at: to_world(at_pt),
            label: label.into(),
            index,
            drafting: false,
            lines: assoc_lines,
        });
    };
    for (index, c) in constraints.iter().enumerate() {
        match c {
            Constraint::Horizontal { a, b } => {
                push_badge(mid(*a, *b), "H", index, line_of_pair(*a, *b));
            }
            Constraint::Vertical { a, b } => {
                push_badge(mid(*a, *b), "V", index, line_of_pair(*a, *b));
            }
            Constraint::Parallel { a, b, c, d } => {
                let mut both = line_of_pair(*a, *b);
                both.extend(line_of_pair(*c, *d));
                push_badge(mid(*a, *b), "//", index, both.clone());
                push_badge(mid(*c, *d), "//", index, both);
            }
            Constraint::Perpendicular { a, b, c, d } => {
                let mut both = line_of_pair(*a, *b);
                both.extend(line_of_pair(*c, *d));
                push_badge(mid(*a, *b), "⊥", index, both.clone());
                push_badge(mid(*c, *d), "⊥", index, both);
            }
            Constraint::Equal { a, b, c, d } => {
                let mut both = line_of_pair(*a, *b);
                both.extend(line_of_pair(*c, *d));
                push_badge(mid(*a, *b), "=", index, both.clone());
                push_badge(mid(*c, *d), "=", index, both);
            }
            Constraint::Tangent { a, b, .. } => {
                push_badge(mid(*a, *b), "T", index, line_of_pair(*a, *b));
            }
            Constraint::OnLine { p, a, b } => {
                push_badge(at(*p), "∘", index, line_of_pair(*a, *b));
            }
            Constraint::Coincident { a, .. } => {
                push_badge(at(*a), "∘", index, Vec::new());
            }
            Constraint::Fixed { a, .. } if *a != 0 => {
                push_badge(at(*a), "F", index, Vec::new());
            }
            Constraint::Distance { a, b, value } => {
                let diameter = constraints.iter().any(|k| {
                        matches!(k, Constraint::Circle { centre, ring } if centre == a && ring.contains(b))
                    });
                let (shown, text, kind) = if diameter {
                    let d = value * 2.0 / m;
                    (d, format!("Ø{d:.2}"), DimKind::Diameter)
                } else {
                    let d = value / m;
                    // i18n-exempt: a number and its unit
                    (d, format!("{d:.2} {sym}"), DimKind::Length)
                };
                let (pa, pb) = (at(*a), at(*b));
                let mut side = (pb - pa).perp().normalize_or_zero();
                let middle = (pa + pb) * 0.5;
                if side.dot(middle - centroid) < 0.0 {
                    side = -side;
                }
                let span = (pb - pa).length();
                let label = if diameter {
                    pb + (pb - pa).normalize_or_zero() * span * 0.4
                } else {
                    middle + side * (span * 0.12).max(extent * 0.3).max(1e-6)
                };
                let expression = bound(index);
                let text = match &expression {
                    // i18n-exempt: an expression and its value
                    Some(e) => format!("{e} = {text}"),
                    None => text,
                };
                view.dims.push(SketchDim {
                    index,
                    at: to_world(label),
                    ends: [to_world(pa), to_world(pb)],
                    text,
                    shown,
                    kind,
                    expression,
                });
            }
            Constraint::Angle { a, b, c, d, value } => {
                let deg = value.to_degrees();
                let expression = bound(index);
                let text = match &expression {
                    // i18n-exempt: an expression and its value
                    Some(e) => format!("{e} = {deg:.1}°"),
                    None => format!("{deg:.1}°"),
                };
                view.dims.push(SketchDim {
                    index,
                    at: to_world((mid(*a, *b) + mid(*c, *d)) * 0.5),
                    ends: [to_world(at(*b)), to_world(at(*c))],
                    text,
                    shown: deg,
                    kind: DimKind::Angle,
                    expression,
                });
            }
            _ => {}
        }
    }
    overlay(&mut view, doc, id, ui, catalog, &points, &to_world, None);
    view
}

/// What every sketch and drawing shows over its geometry: what the tool in
/// hand would draw, the trim's piece, the regions picked, the prompt.
/// `points` are the plane's points, for the size of things; `drawing` is
/// the geometry when the sketch is a drawing.
#[allow(clippy::too_many_arguments)]
fn overlay(
    view: &mut crate::shell::SketchView,
    doc: &kreate_scene::Document,
    id: kreate_scene::document::ObjectId,
    ui: &SketchUi,
    catalog: &kreate_i18n::Catalog,
    points: &[DVec2],
    to_world: &dyn Fn(DVec2) -> kreate_math::DVec3,
    drawing: Option<&Geometry>,
) {
    // What the tool would draw.
    let hover = ui.hover;
    if let Some((h, join)) = hover {
        if join > 0 || ui.snapped {
            view.snap = Some(to_world(h));
        }
        if let Some(glyph) = ui.inferred {
            view.glyphs.push((to_world(h), glyph.to_string()));
        }
        let clicks: Vec<DVec2> = ui.clicks.iter().map(|c| c.0).collect();
        let unit = view.unit.0;
        let typed = typed_lengths(&ui.typed, unit);
        let polyline = |pts: Vec<DVec2>| pts.into_iter().map(to_world).collect::<Vec<_>>();
        let circle = |c: DVec2, r: f64| {
            (0..=48)
                .map(|i| {
                    let a = i as f64 * std::f64::consts::TAU / 48.0;
                    to_world(c + DVec2::new(a.cos(), a.sin()) * r)
                })
                .collect::<Vec<_>>()
        };
        match (ui.tool, clicks.as_slice()) {
            (Tool::Line, [.., before, last]) if ui.arc_next => {
                if let Some(arc) =
                    kreate_ops::ops::draft::edit_tools::tangent_arc(*last, *last - *before, h)
                {
                    let mut pts = clicks.clone();
                    pts.pop();
                    pts.push(*last);
                    view.preview.push(polyline(pts));
                    view.preview
                        .push(arc.tessellate(1e-4).into_iter().map(to_world).collect());
                }
            }
            (Tool::Line, [.., last]) => {
                let next = parse_cad_coord(&ui.typed, unit)
                    .map(|c| c.resolve(*last))
                    .or_else(|| typed.first().map(|l| along(*last, h, *l)))
                    .unwrap_or(h);
                let mut pts = clicks.clone();
                pts.push(next);
                view.preview.push(polyline(pts));
            }
            // The curve so far and on to the pointer, smooth through them.
            (Tool::Spline, [_, ..]) => {
                let mut pts = clicks.clone();
                pts.push(h);
                let ring = kreate_scene::sketch::spline_ring(&pts, (pts.len() - 1) * 8, false);
                let mut line = Vec::with_capacity(pts.len() + ring.len());
                for (i, p) in pts.iter().enumerate() {
                    line.push(*p);
                    if i + 1 < pts.len() {
                        line.extend_from_slice(&ring[i * 8..(i + 1) * 8]);
                    }
                }
                view.preview.push(polyline(line));
            }
            (Tool::Rectangle, [a]) => {
                let b = match typed.as_slice() {
                    [w, hh, ..] => corner(*a, h, *w, *hh),
                    _ => h,
                };
                view.preview.push(polyline(vec![
                    *a,
                    DVec2::new(b.x, a.y),
                    b,
                    DVec2::new(a.x, b.y),
                    *a,
                ]));
            }
            (Tool::Circle, [c]) => {
                let r = typed
                    .first()
                    .map(|d| d.abs() * 0.5)
                    .unwrap_or(c.distance(h));
                view.preview.push(circle(*c, r));
            }
            (Tool::Polygon, [c]) => {
                let r = typed.first().map(|d| d.abs()).unwrap_or(c.distance(h));
                let a0 = (h - *c).y.atan2((h - *c).x);
                let pts: Vec<DVec2> = (0..=6)
                    .map(|i| {
                        let a = a0 + i as f64 * std::f64::consts::TAU / 6.0;
                        *c + DVec2::new(a.cos(), a.sin()) * r
                    })
                    .collect();
                view.preview.push(polyline(pts));
            }
            (Tool::Slot, [a]) => view.preview.push(polyline(vec![*a, h])),
            (Tool::Slot, [a, b]) => {
                let d = *b - *a;
                let dir = d.normalize_or_zero();
                let side = DVec2::new(-dir.y, dir.x);
                let r = typed
                    .first()
                    .map(|w| w.abs() * 0.5)
                    .unwrap_or_else(|| (h - *a).dot(side).abs().max(1e-6));
                let mut pts = Vec::new();
                for k in 0..=12 {
                    let t = std::f64::consts::FRAC_PI_2 - std::f64::consts::PI * k as f64 / 12.0;
                    let (s, c) = t.sin_cos();
                    pts.push(*b + dir * (c * r) + side * (s * r));
                }
                for k in 0..=12 {
                    let t = -std::f64::consts::FRAC_PI_2 - std::f64::consts::PI * k as f64 / 12.0;
                    let (s, c) = t.sin_cos();
                    pts.push(*a + dir * (c * r) + side * (s * r));
                }
                pts.push(pts[0]);
                view.preview.push(polyline(pts));
            }
            (Tool::RectangleCentre, [c]) => {
                let a = *c * 2.0 - h;
                view.preview.push(polyline(vec![
                    a,
                    DVec2::new(h.x, a.y),
                    h,
                    DVec2::new(a.x, h.y),
                    a,
                ]));
            }
            (Tool::TangentArc, _) => {
                if let Some((_, start, along)) = ui.tangent {
                    if let Some(arc) =
                        kreate_ops::ops::draft::edit_tools::tangent_arc(start, along, h)
                    {
                        let tol = start.distance(h).max(1e-6) * 1e-3;
                        view.preview.push(polyline(arc.tessellate(tol)));
                    }
                }
            }
            (Tool::Circle2, [a]) => view
                .preview
                .push(circle((*a + h) * 0.5, a.distance(h) * 0.5)),
            (Tool::Circle3, [a]) => view.preview.push(polyline(vec![*a, h])),
            (Tool::Circle3, [a, b]) => {
                if let Some(c) = kreate_ops::ops::sketch_draw::circumcentre(*a, *b, h) {
                    view.preview.push(circle(c, c.distance(*a)));
                }
            }
            (Tool::ArcCentre, [c]) => view.preview.push(polyline(vec![*c, h])),
            (Tool::ArcCentre, [c, s]) => {
                if let Some(arc) = arc_about(*c, *s, h) {
                    let tol = c.distance(*s).max(1e-6) * 1e-3;
                    view.preview.push(polyline(arc.tessellate(tol)));
                }
            }
            (Tool::Arc, [s]) => view.preview.push(polyline(vec![*s, h])),
            // The arc it will make, from the start by the pointer to the
            // end — not the whole circle it lies on.
            (Tool::Arc, [s, e]) => {
                if let Some(arc) = kreate_ops::ops::draft::arc_through(*s, h, *e) {
                    let tol = s.distance(*e).max(1e-6) * 1e-3;
                    view.preview.push(polyline(arc.tessellate(tol)));
                }
            }
            _ => {}
        }
        // Offset: what the click would make, drawn as the pointer moves —
        // as far as the pointer is from the nearest of what is picked, or
        // as far as is typed, on the pointer's side — with the distance
        // written by it.
        if let (Tool::Offset, Some(g)) = (ui.tool, drawing) {
            let ids = g.entities_in(&[], &ui.lines);
            let d = doc.object(id).and_then(|o| o.drawing.as_deref());
            let near = d.and_then(|d| {
                ids.iter()
                    .filter_map(|i| d.curve(kreate_scene::drawing::EntityId(*i)))
                    .map(|c| c.closest(h).1)
                    .min_by(|a, b| a.distance(h).total_cmp(&b.distance(h)))
            });
            if let (Some(d), Some(near)) = (d, near) {
                let distance = typed.first().map(|t| t.abs()).unwrap_or(near.distance(h));
                let tol = trim_tolerance(points);
                for curve in kreate_ops::ops::draft::offset_preview(d, &ids, distance, h) {
                    view.preview.push(polyline(curve.tessellate(tol)));
                }
                if distance > 1e-9 {
                    let shown = format!("{:.3}", distance / unit);
                    let shown = shown.trim_end_matches('0').trim_end_matches('.');
                    view.glyphs
                        .push((to_world(h), format!("{shown} {}", view.unit.1)));
                }
            }
        }
        // A first point typed from a point: the line from that point to
        // where it lands, and the place caught there.
        if let (Some(from), true) = (ui.from, ui.clicks.is_empty()) {
            let to = parse_cad_coord(&ui.typed, unit)
                .map(|c| c.resolve(from))
                .unwrap_or_else(|| {
                    let across = typed.first().copied().unwrap_or(0.0);
                    let up = typed.get(1).copied().unwrap_or(0.0);
                    from + DVec2::new(across, up)
                });
            let delta = to - from;
            view.preview
                .push(polyline(vec![from, DVec2::new(to.x, from.y), to]));
            view.snap = Some(to_world(to));
            let show = |v: f64| {
                let s = format!("{:.3}", v / unit);
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            };
            view.glyphs.push((
                to_world(to),
                format!("{}, {} {}", show(delta.x), show(delta.y), view.unit.1),
            ));
        }
        if let Some(cmd) = &ui.command {
            let hint = Tool::from_cad_alias(cmd)
                .map(|t| format!(" → {}", t.name()))
                .unwrap_or_default();
            view.glyphs
                .push((to_world(h), format!(":{}{hint}", cmd.to_ascii_uppercase())));
        }
        if let (Tool::Trim, Some((line, on))) = (ui.tool, ui.trim) {
            match drawing {
                Some(g) => {
                    let gone = g.entity_of_line(line).and_then(|e| {
                        let d = doc.object(id)?.drawing.as_deref()?;
                        kreate_ops::ops::draft::trim_plan(d, e, on).ok()
                    });
                    if let Some((_, gone)) = gone {
                        let pts = gone.tessellate(trim_tolerance(points));
                        for w in pts.windows(2) {
                            view.cut.push([to_world(w[0]), to_world(w[1])]);
                        }
                    }
                }
                None => {
                    for [a, b] in kreate_ops::ops::sketch_trim::preview(doc, id, line as usize, on)
                    {
                        view.cut.push([to_world(a), to_world(b)]);
                    }
                }
            }
        }
    }
    // The regions picked, and the one under the pointer.
    if matches!(ui.tool, Tool::Extrude | Tool::Revolve) {
        let regions = match (ui.tool, ui.axis) {
            (Tool::Revolve, Some(axis)) => {
                // The axis, drawn across the sketch and past it.
                if let Some((origin, dir)) = kreate_scene::feature::revolve_axis(doc, id, axis) {
                    let (origin, dir) = (origin.as_dvec2(), dir.normalize_or_zero().as_dvec2());
                    let reach = points
                        .iter()
                        .fold(0.01f64, |m, p| m.max((*p - origin).length()))
                        * 1.5;
                    view.axis_line = Some([
                        to_world(origin - dir * reach),
                        to_world(origin + dir * reach),
                    ]);
                }
                kreate_scene::feature::shape_regions(doc, id, &revolve_shape(axis))
            }
            _ => kreate_scene::feature::sketch_regions(doc, id),
        };
        // Each region as its rings and its triangles, holes and all: a fan
        // from one corner filled outside a concave outline and over a hole.
        let outline = |r: &kreate_mesh::regions::Region| {
            let rings: Vec<Vec<DVec2>> = std::iter::once(&r.outline)
                .chain(r.holes.iter())
                .map(|ring| ring.iter().map(|p| p.as_dvec2()).collect())
                .collect();
            let flat: Vec<DVec2> = rings.iter().flatten().copied().collect();
            crate::shell::RegionShape {
                rings: rings
                    .iter()
                    .map(|ring| ring.iter().map(|p| to_world(*p)).collect())
                    .collect(),
                tris: kreate_mesh::earcut::triangulate(&rings)
                    .into_iter()
                    .map(|t| t.map(|i| to_world(flat[i])))
                    .collect(),
            }
        };
        for s in &ui.seeds {
            if let Some(i) = kreate_mesh::regions::region_at(&regions, s.as_vec2()) {
                view.regions.push(outline(&regions[i]));
            }
        }
        if let Some(i) =
            hover.and_then(|(h, _)| kreate_mesh::regions::region_at(&regions, h.as_vec2()))
        {
            view.hover_region = Some(outline(&regions[i]));
        }
        view.seeds = ui.seeds.iter().map(|s| [s.x, s.y]).collect();
        view.axis = ui.axis;
    }
    let prompt_key = match (ui.tool, ui.clicks.len()) {
        (t, 0) if t.draws() && ui.from.is_some() => "sketch-prompt-from",
        (Tool::Spline | Tool::ControlSpline, 0) => "sketch-prompt-spline-start",
        (Tool::Spline | Tool::ControlSpline, _) => "sketch-prompt-spline-next",
        (Tool::Rectangle3, 0) => "sketch-prompt-corner",
        (Tool::Rectangle3, 1) => "sketch-prompt-rect3-side",
        (Tool::Rectangle3, _) => "sketch-prompt-rect3-across",
        (Tool::PolygonOuter, 0) => "sketch-prompt-centre",
        (Tool::PolygonOuter, _) => "sketch-prompt-polygon-edge-mid",
        (Tool::PolygonEdge, 0) => "sketch-prompt-corner",
        (Tool::PolygonEdge, _) => "sketch-prompt-polygon-edge-end",
        (Tool::Ellipse, 0) => "sketch-prompt-centre",
        (Tool::Ellipse, 1) => "sketch-prompt-ellipse-axis",
        (Tool::Ellipse, _) => "sketch-prompt-ellipse-other",
        (Tool::SlotArc, 0) => "sketch-prompt-centre",
        (Tool::SlotArc, 1) => "sketch-prompt-slot-start",
        (Tool::SlotArc, 2) => "sketch-prompt-slot-end",
        (Tool::SlotArc, _) => "sketch-prompt-slot-width",
        (Tool::TangentCircle2, _) => "sketch-prompt-tangent2",
        (Tool::TangentCircle3, _) => "sketch-prompt-tangent3",
        (Tool::Conic, 0) => "sketch-prompt-conic-start",
        (Tool::Conic, 1) => "sketch-prompt-conic-end",
        (Tool::Conic, _) => "sketch-prompt-conic-apex",
        (Tool::TextPath, _) => "sketch-prompt-text-path",
        (Tool::Line, 0) => "sketch-prompt-line-start",
        (Tool::Line, _) => "sketch-prompt-line-next",
        (Tool::Rectangle, 0) => "sketch-prompt-corner",
        (Tool::Rectangle, _) => "sketch-prompt-rectangle-far",
        (Tool::RectangleCentre, 0) => "sketch-prompt-centre",
        (Tool::RectangleCentre, _) => "sketch-prompt-rectangle-far",
        (Tool::TangentArc, _) if ui.tangent.is_none() => "sketch-prompt-tangent-start",
        (Tool::TangentArc, _) => "sketch-prompt-arc-end",
        (Tool::Circle, 0) => "sketch-prompt-centre",
        (Tool::Circle, _) => "sketch-prompt-diameter",
        (Tool::Circle2, 0) => "sketch-prompt-circle2-first",
        (Tool::Circle2, _) => "sketch-prompt-circle2-second",
        (Tool::Circle3, _) => "sketch-prompt-circle3",
        (Tool::ArcCentre, 0) => "sketch-prompt-centre",
        (Tool::ArcCentre, 1) => "sketch-prompt-arc-centre-start",
        (Tool::ArcCentre, _) => "sketch-prompt-arc-centre-end",
        (Tool::Arc, 0) => "sketch-prompt-arc-start",
        (Tool::Arc, 1) => "sketch-prompt-arc-end",
        (Tool::Arc, _) => "sketch-prompt-arc-through",
        (Tool::Point, _) => "sketch-prompt-point",
        (Tool::Text, _) => "sketch-prompt-text",
        (Tool::Polygon, 0) => "sketch-prompt-centre",
        (Tool::Polygon, _) => "sketch-prompt-polygon-corner",
        (Tool::Slot, 0) => "sketch-prompt-slot-start",
        (Tool::Slot, 1) => "sketch-prompt-slot-end",
        (Tool::Slot, _) => "sketch-prompt-slot-width",
        (Tool::Fillet, _) => "sketch-prompt-fillet",
        (Tool::Mirror, _) => "sketch-prompt-mirror",
        (Tool::Offset, _) => "sketch-prompt-offset",
        (Tool::Trim, _) => "sketch-prompt-trim",
        (Tool::Extend, _) => "sketch-prompt-extend",
        (Tool::Break, _) => "sketch-prompt-break",
        (Tool::Chamfer, _) => "sketch-prompt-chamfer",
        (Tool::Transform, _) => "sketch-prompt-transform",
        (Tool::Project, _) => "sketch-prompt-project",
        (Tool::Intersect, _) => "sketch-prompt-intersect",
        (Tool::Dimension, _) => "sketch-prompt-dimension",
        (Tool::Constrain(_), _) => "sketch-prompt-constrain",
        (Tool::Extrude, _) => "sketch-prompt-region",
        (Tool::Revolve, _) => {
            if ui.axis.is_none() {
                "sketch-prompt-axis"
            } else {
                "sketch-prompt-region"
            }
        }
        (Tool::Select, _) => "sketch-prompt-select",
        (Tool::Pattern, _) => "sketch-prompt-pattern",
    };
    view.prompt = format!(
        "{} — {}",
        catalog.get(&format!("sketch-tool-{}", ui.tool.name())),
        catalog.get(prompt_key)
    );
    view.picked_points = ui.points.clone();
    view.picked_lines = ui.lines.clone();
    view.band = ui.band;
    view.drawing = ui.tool.draws();
}

/// How many of a drawing's own curves and points can still move: none is
/// Fusion's fully defined sketch, SolidWorks's Fully Defined. What it was
/// drawn against — a face's outline, projected edges — is not counted.
pub fn still_free(d: &Drawing, pinned: &[EntityId]) -> usize {
    d.entities
        .iter()
        .filter(|e| matches!(e.kind, EntityKind::Curve(_) | EntityKind::Point(_)))
        .filter(|e| !is_reference(d, e) && !pinned.contains(&e.id))
        .count()
}

/// How finely a preview draws a curve: a thousandth of the drawing's size.
fn trim_tolerance(points: &[DVec2]) -> f64 {
    let (lo, hi) = points.iter().fold(
        (DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    ((hi - lo).length() * 1e-3).max(1e-7)
}

/// The entities of a drawing nothing can move: those of every piece the
/// solver finds held all round. What draws in the text colour, the rest
/// blue, as Fusion colours a sketch.
pub fn drawing_pinned(d: &Drawing) -> Vec<EntityId> {
    let mut d = d.clone();
    d.solve()
        .into_iter()
        .filter(|p| p.converged && p.freedom == 0)
        .flat_map(|p| p.entities)
        .collect()
}

/// [`view`] for a drawing, seen through `g` ([`Geometry::from_drawing`]).
pub fn drawing_view(
    doc: &kreate_scene::Document,
    id: kreate_scene::document::ObjectId,
    ui: &SketchUi,
    catalog: &kreate_i18n::Catalog,
    g: &Geometry,
    pinned: &[EntityId],
) -> crate::shell::SketchView {
    use crate::shell::{DimKind, SketchDim, SketchView};
    use kreate_math::DVec3;
    use kreate_scene::drawing::{Constraint as C, DimKind as K};
    let world = doc.world_transform(id);
    let (Some(object), Some(map)) = (doc.object(id), g.map.as_ref()) else {
        return SketchView::default();
    };
    let Some(d) = object.drawing.as_deref() else {
        return SketchView::default();
    };
    let to_world = |p: DVec2| world.transform_point3(DVec3::new(p.x, p.y, 0.0));
    let held = |e: EntityId| pinned.contains(&e);
    let construction = |e: EntityId| d.entity(e).is_some_and(|x| x.construction);
    let mut view = SketchView {
        unit: (
            doc.design.length_unit.metres(),
            doc.design.length_unit.symbol(),
        ),
        tool: ui.tool.name(),
        typed: ui.typed.clone(),
        ..Default::default()
    };
    view.free = Some(still_free(d, pinned));
    for (i, [a, b]) in g.lines.iter().enumerate() {
        let e = map.line_entity[i];
        view.reference
            .push(d.entity(e).is_some_and(|x| is_reference(d, x)));
        view.lines.push((
            [
                to_world(g.points[*a as usize]),
                to_world(g.points[*b as usize]),
            ],
            held(e),
            ui.lines.contains(&(i as u32)),
            construction(e),
        ));
    }
    for (v, p) in g.points.iter().enumerate().skip(1) {
        let refs = &map.refs[v];
        if refs.is_empty() {
            continue;
        }
        view.points.push((
            to_world(*p),
            refs.iter().all(|r| held(r.entity)),
            ui.points.contains(&(v as u32)),
        ));
    }
    for e in &d.entities {
        let kreate_scene::drawing::EntityKind::Text(t) = &e.kind else {
            continue;
        };
        let along = DVec2::new(t.rotation.cos(), t.rotation.sin());
        let up = DVec2::new(-along.y, along.x);
        view.texts.push(crate::shell::SketchText {
            at: to_world(t.at),
            up: to_world(t.at + up * t.height),
            along: to_world(t.at + along * t.height),
            content: t.content.clone(),
            anchor: match t.align {
                kreate_scene::drawing::TextAlign::Left => 0.0,
                kreate_scene::drawing::TextAlign::Center => 0.5,
                kreate_scene::drawing::TextAlign::Right => 1.0,
            },
        });
    }
    // The marks: at a point for what holds a point, at a curve's middle for
    // what holds a curve.
    let at = |r: EntityRef| d.point_of(r);
    let mid = |e: EntityId| {
        d.point_of(EntityRef::at(e, Part::Mid))
            .or_else(|| d.point_of(EntityRef::at(e, Part::Center)))
    };
    let lines_of_entities = |ents: &[EntityId]| -> Vec<usize> {
        map.line_entity
            .iter()
            .enumerate()
            .filter_map(|(li, e)| ents.contains(e).then_some(li))
            .collect()
    };
    for (index, c) in d.constraints.iter().enumerate() {
        let assoc = lines_of_entities(&c.entities());
        let mut mark = |p: Option<DVec2>, text: &str| {
            if let Some(p) = p {
                view.badges.push(crate::shell::ConstraintBadge {
                    at: to_world(p),
                    label: text.to_string(),
                    index,
                    drafting: true,
                    lines: assoc.clone(),
                });
            }
        };
        match c {
            // Ends held together are plainly one corner: a mark on every
            // one is clutter, and Fusion draws none.
            C::Coincident(..) => {}
            C::Horizontal(a, None) => mark(mid(a.entity), "H"),
            C::Vertical(a, None) => mark(mid(a.entity), "V"),
            C::Horizontal(a, Some(_)) => mark(at(*a), "H"),
            C::Vertical(a, Some(_)) => mark(at(*a), "V"),
            C::Parallel(a, b) => {
                mark(mid(*a), "//");
                mark(mid(*b), "//");
            }
            C::Perpendicular(a, b) => {
                mark(mid(*a), "⊥");
                mark(mid(*b), "⊥");
            }
            C::Equal(a, b) => {
                mark(mid(*a), "=");
                mark(mid(*b), "=");
            }
            C::Tangent(a, _) => mark(mid(*a), "T"),
            C::Smooth(a, _) => mark(mid(*a), "G2"),
            C::Concentric(a, _) => mark(mid(*a), "C"),
            C::PointOn(p, _) => mark(at(*p), "∘"),
            C::Midpoint(p, _) => mark(at(*p), "M"),
            C::Symmetric(a, b, _) => {
                mark(at(*a), "S");
                mark(at(*b), "S");
            }
            C::Fixed(p, _) => mark(at(*p), "F"),
        }
    }
    let (m, sym) = view.unit;
    for e in &d.entities {
        let EntityKind::Dimension(dim) = &e.kind else {
            continue;
        };
        // What it measures, end to end, as the overlay draws its line.
        let ends: Option<[DVec2; 2]> = match (dim.kind, dim.refs.as_slice()) {
            (K::Radius | K::Diameter | K::ArcLength, [r]) => match d.curve(r.entity) {
                Some(Curve2D::Circle { c, r: radius })
                | Some(Curve2D::Arc { c, r: radius, .. }) => {
                    let toward = (dim.text_at - *c).normalize_or(DVec2::X);
                    let far = *c + toward * *radius;
                    Some(if dim.kind == K::Diameter {
                        [*c - toward * *radius, far]
                    } else {
                        [*c, far]
                    })
                }
                _ => None,
            },
            (K::Angular, [a, b]) => mid(a.entity).zip(mid(b.entity)).map(|(p, q)| [p, q]),
            (_, [a, b]) => at(*a).zip(at(*b)).map(|(p, q)| [p, q]),
            (_, [r]) => d.curve(r.entity).map(|c| [c.start(), c.end()]),
            _ => None,
        };
        let Some([pa, pb]) = ends else {
            continue;
        };
        let expression = doc
            .design
            .binding(&kreate_scene::design::Bound::DrawingDimension {
                drawing: object.uid,
                dim: e.id.0,
            })
            .map(|b| b.expression.clone());
        let (shown, number, kind) = match dim.kind {
            K::Angular => {
                let deg = dim.value.to_degrees();
                (deg, format!("{deg:.1}°"), DimKind::Angle)
            }
            K::Diameter => {
                let v = dim.value / m;
                (v, format!("Ø{v:.2}"), DimKind::Length)
            }
            K::Radius => {
                let v = dim.value / m;
                (v, format!("R{v:.2}"), DimKind::Length)
            }
            _ => {
                let v = dim.value / m;
                // i18n-exempt: a number and its unit
                (v, format!("{v:.2} {sym}"), DimKind::Length)
            }
        };
        // A driven dimension only measures: shown in brackets, as a
        // reference dimension is on a drawing.
        let number = if dim.driving {
            number
        } else {
            format!("({number})")
        };
        let text = match &expression {
            // i18n-exempt: an expression and its value
            Some(x) => format!("{x} = {number}"),
            None => number,
        };
        let label = if dim.text_at == DVec2::ZERO {
            (pa + pb) * 0.5
        } else {
            dim.text_at
        };
        view.dims.push(SketchDim {
            index: e.id.0 as usize,
            at: to_world(label),
            ends: [to_world(pa), to_world(pb)],
            text,
            shown,
            kind,
            expression,
        });
    }
    view.drafting = true;
    view.picked_entities = g.entities_in(&ui.points, &ui.lines);
    overlay(
        &mut view,
        doc,
        id,
        ui,
        catalog,
        &g.points,
        &to_world,
        Some(g),
    );
    view
}

/// A whole turn about `axis`: the shape a revolve's regions are found for,
/// which does not depend on the angle.
pub fn revolve_shape(axis: [u32; 2]) -> kreate_scene::feature::Shape {
    kreate_scene::feature::Shape::Revolve {
        axis,
        angle: std::f64::consts::TAU,
    }
}

/// What a drag-box from `a` to `b` on screen takes: the points inside it,
/// and every line with both ends inside — a circle or an arc whole. Drawn
/// right to left it is a crossing box, as in Fusion and AutoCAD: a line it
/// touches at all is taken, and in a drawing the whole curve with it.
pub fn in_band(g: &Geometry, a: DVec2, b: DVec2) -> (Vec<u32>, Vec<u32>) {
    let crossing_box = b.x < a.x;
    let (lo, hi) = (a.min(b), a.max(b));
    let inside = |v: u32| {
        g.screen
            .get(v as usize)
            .copied()
            .flatten()
            .is_some_and(|q| q.x >= lo.x && q.x <= hi.x && q.y >= lo.y && q.y <= hi.y)
    };
    let ring: Vec<u32> = g
        .rounds
        .iter()
        .flat_map(|(_, ring, _)| ring.iter().copied())
        .collect();
    // The origin is not something to select; a circle's ring points are
    // its, not points of their own.
    let points: Vec<u32> = (1..g.points.len() as u32)
        .filter(|v| inside(*v) && !ring.contains(v))
        .filter(|v| {
            g.map
                .as_ref()
                .is_none_or(|m| !m.refs[*v as usize].is_empty())
        })
        .collect();
    let corners = [lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)];
    let touches = |p: u32, q: u32| {
        if inside(p) || inside(q) {
            return true;
        }
        let (Some(Some(sp)), Some(Some(sq))) = (
            g.screen.get(p as usize).copied(),
            g.screen.get(q as usize).copied(),
        ) else {
            return false;
        };
        (0..4).any(|k| crossing(sp, sq, corners[k], corners[(k + 1) % 4]).is_some())
    };
    let mut lines: Vec<u32> = g
        .lines
        .iter()
        .enumerate()
        .filter(|(_, [p, q])| {
            if crossing_box {
                touches(*p, *q)
            } else {
                inside(*p) && inside(*q)
            }
        })
        .map(|(i, _)| i as u32)
        .collect();
    // In a drawing a curve is taken whole or not at all: whole inside a
    // window, touched by a crossing box.
    if g.map.is_some() {
        let all = lines.clone();
        if crossing_box {
            for l in &all {
                for k in g.lines_of(Pick::Line(*l)) {
                    if !lines.contains(&k) {
                        lines.push(k);
                    }
                }
            }
        } else {
            lines.retain(|l| g.lines_of(Pick::Line(*l)).iter().all(|k| all.contains(k)));
        }
    }
    (points, lines)
}

/// Where two segments cross, strictly inside both: two lines meeting at an
/// end already have a point there to snap to.
fn crossing(p0: DVec2, p1: DVec2, q0: DVec2, q1: DVec2) -> Option<DVec2> {
    let (r, s) = (p1 - p0, q1 - q0);
    let denom = r.perp_dot(s);
    if denom.abs() < 1e-18 {
        return None;
    }
    let qp = q0 - p0;
    let (t, u) = (qp.perp_dot(s) / denom, qp.perp_dot(r) / denom);
    let inside = |x: f64| x > 1e-9 && x < 1.0 - 1e-9;
    (inside(t) && inside(u)).then(|| p0 + r * t)
}

#[cfg(test)]
mod tests {
    /// A length typed with its unit is that length in the scene's own; a
    /// bare number is itself; a name is neither.
    #[test]
    fn a_length_is_typed_in_any_unit() {
        let mm = 1e-3;
        assert_eq!(typed_with_unit("20", mm), Some(20.0));
        assert_eq!(typed_with_unit(" 20mm ", mm), Some(20.0));
        assert!((typed_with_unit("2 cm", mm).unwrap() - 20.0).abs() < 1e-9);
        assert!((typed_with_unit("1in", mm).unwrap() - 25.4).abs() < 1e-9);
        assert!((typed_with_unit("0.5\"", mm).unwrap() - 12.7).abs() < 1e-9);
        assert!((typed_with_unit("25.4mm", 0.0254).unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(typed_with_unit("width", mm), None);
        assert_eq!(typed_with_unit("2 * width", mm), None);
        assert_eq!(typed_with_unit("20furlongs", mm), None);
    }

    /// What is selected stays selected when a tool that works on it is
    /// taken — so choosing first and the tool after works — and goes when
    /// one that draws is.
    #[test]
    fn a_tool_that_works_on_the_selection_keeps_it() {
        use super::{SketchUi, Tool};
        for (tool, keeps) in [
            (Tool::Offset, true),
            (Tool::Mirror, true),
            (Tool::Pattern, true),
            (Tool::Line, false),
        ] {
            let mut ui = SketchUi {
                points: vec![1, 2],
                lines: vec![3],
                ..Default::default()
            };
            ui.take(tool);
            assert_eq!(
                !ui.lines.is_empty() && ui.points.len() == 2,
                keeps,
                "{tool:?}"
            );
        }
    }

    /// A centre-point arc runs anticlockwise from its start to the end's
    /// direction, at the start's radius, wherever the centre is.
    #[test]
    fn a_centre_point_arc_turns_anticlockwise_from_its_start() {
        use super::{arc_about, DVec2};
        let c = DVec2::new(0.05, 0.03);
        let arc = arc_about(c, c + DVec2::new(0.01, 0.0), c + DVec2::new(0.0, 0.02)).unwrap();
        let kreate_geom2d::Curve2D::Arc { r, sweep, .. } = arc else {
            panic!()
        };
        assert!((r - 0.01).abs() < 1e-12);
        assert!((sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        // The end at the start's radius, along the end's direction.
        assert!(arc.point(1.0).distance(c + DVec2::new(0.0, 0.01)) < 1e-12);
        // Ended below, it goes the long way round: three quarters.
        let long = arc_about(c, c + DVec2::new(0.01, 0.0), c - DVec2::new(0.0, 1.0)).unwrap();
        let kreate_geom2d::Curve2D::Arc { sweep, .. } = long else {
            panic!()
        };
        assert!((sweep - 1.5 * std::f64::consts::PI).abs() < 1e-12);
        assert!(arc_about(c, c, c + DVec2::X).is_none());
    }

    #[test]
    fn a_selected_sketchs_lines_are_marked_so_and_the_active_ones_more() {
        let mut doc = kreate_scene::Document::new();
        let mut add = |name: &str| {
            let m = doc.add_mesh(kreate_mesh::MeshData::from_faces(
                vec![kreate_math::Vec3::ZERO, kreate_math::Vec3::X],
                &[],
            ));
            let mut o = kreate_scene::document::Object::new(
                name,
                kreate_scene::document::ObjectData::Mesh(m),
            );
            o.sketch_lines = vec![[0, 1]];
            doc.add_object(o)
        };
        let (a, b, c) = (add("A"), add("B"), add("C"));
        doc.selection.add(a);
        doc.selection.add(b);
        doc.selection.active = Some(b);
        let marks: Vec<u8> = other_lines_marked(&doc, None)
            .iter()
            .map(|(_, m)| *m)
            .collect();
        assert_eq!(marks, vec![1, 2, 0]);
        let _ = c;
    }

    #[test]
    fn a_click_near_a_sketchs_line_finds_the_sketch() {
        let mut doc = kreate_scene::Document::new();
        let mut mesh = kreate_mesh::MeshData::from_faces(
            vec![
                kreate_math::Vec3::new(-1.0, 0.0, 0.0),
                kreate_math::Vec3::new(1.0, 0.0, 0.0),
            ],
            &[],
        );
        let _ = &mut mesh;
        let m = doc.add_mesh(mesh);
        let mut o = kreate_scene::document::Object::new(
            "Sketch",
            kreate_scene::document::ObjectData::Mesh(m),
        );
        o.sketch_lines = vec![[0, 1]];
        let id = doc.add_object(o);
        // Looking straight down at the line from above.
        let camera = kreate_render::Camera {
            pivot: kreate_math::DVec3::ZERO,
            rotation: kreate_math::DQuat::IDENTITY,
            distance: 5.0,
            ..kreate_render::Camera::default()
        };
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));
        let projector = kreate_ui::object_glyph::Projector {
            eye: camera.eye(),
            rotation: camera.rotation,
            projection: camera.projection_matrix(1.0).as_dmat4(),
            rect,
        };
        let on = projector
            .project(kreate_math::DVec3::new(0.3, 0.0, 0.0))
            .unwrap();
        assert_eq!(
            sketch_under(&doc, &projector, on + egui::vec2(0.0, 3.0), 6.0),
            Some(id)
        );
        assert_eq!(
            sketch_under(&doc, &projector, on + egui::vec2(0.0, 30.0), 6.0),
            None
        );
    }

    use super::*;

    /// The line tool's next segment turns onto level within two degrees,
    /// onto along or square to a line of the drawing, and onto on along an
    /// arc it leaves; further off, it goes where it is pointed.
    #[test]
    fn a_segment_near_a_direction_is_turned_onto_it() {
        let mut d = Drawing::new();
        let slant = DVec2::new(1.0, 0.5).normalize();
        d.add_curve(Curve2D::Line {
            a: DVec2::ZERO,
            b: slant * 0.02,
        });
        let from = DVec2::new(0.0, 0.05);
        let turn = |deg: f64, len: f64| {
            let a = deg.to_radians();
            from + DVec2::new(a.cos(), a.sin()) * len
        };
        let (p, g) = infer_segment(&d, from, turn(1.5, 0.01)).unwrap();
        assert_eq!(g, "H");
        assert!((p.y - from.y).abs() < 1e-12);
        let along = slant.y.atan2(slant.x).to_degrees();
        let (p, g) = infer_segment(&d, from, turn(along + 1.0, 0.01)).unwrap();
        assert_eq!(g, "//");
        assert!((p - from).normalize().perp_dot(slant).abs() < 1e-12);
        let (_, g) = infer_segment(&d, from, turn(along + 90.0 - 1.0, 0.01)).unwrap();
        assert_eq!(g, "⊥");
        assert!(infer_segment(&d, from, turn(along + 10.0, 0.01)).is_none());
        // On from a quarter arc's end, round toward -X.
        let mut d = Drawing::new();
        d.add_curve(Curve2D::Arc {
            c: DVec2::ZERO,
            r: 0.01,
            start: 0.0,
            sweep: std::f64::consts::FRAC_PI_2 - 0.3,
        });
        let end = DVec2::new(
            (std::f64::consts::FRAC_PI_2 - 0.3).cos(),
            (std::f64::consts::FRAC_PI_2 - 0.3).sin(),
        ) * 0.01;
        let tangent = DVec2::new(-end.y, end.x).normalize();
        let a = tangent.y.atan2(tangent.x) + 0.01;
        let (p, g) = infer_segment(&d, end, end + DVec2::new(a.cos(), a.sin()) * 0.01).unwrap();
        assert_eq!(g, "T");
        assert!((p - end).normalize().perp_dot(tangent).abs() < 1e-12);
    }

    /// A unit square on screen at 100 px a unit, and a circle.
    /// A rectangle's corners joined, a circle and an arc: one point per
    /// corner, each line its entity, the round its circle.
    fn drawn() -> Drawing {
        use kreate_scene::drawing::Constraint as C;
        let mut d = Drawing::new();
        let corners = [
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 1.0),
            DVec2::new(0.0, 1.0),
        ];
        let ids: Vec<EntityId> = (0..4)
            .map(|k| {
                d.add_curve(Curve2D::Line {
                    a: corners[k],
                    b: corners[(k + 1) % 4],
                })
            })
            .collect();
        for k in 0..4 {
            d.constraints.push(C::Coincident(
                EntityRef::at(ids[k], Part::End),
                EntityRef::at(ids[(k + 1) % 4], Part::Start),
            ));
        }
        d.add_curve(Curve2D::Circle {
            c: DVec2::new(5.0, 0.0),
            r: 1.0,
        });
        d.add_curve(Curve2D::Arc {
            c: DVec2::new(8.0, 0.0),
            r: 1.0,
            start: 0.0,
            sweep: std::f64::consts::PI,
        });
        d
    }

    #[test]
    fn a_drawing_is_seen_as_points_lines_and_rounds() {
        let d = drawn();
        let g = Geometry::from_drawing(&d, 1e-3, |p| Some(p * 100.0));
        let map = g.map.as_ref().unwrap();
        // The origin, four corners, the circle's centre, the arc's centre
        // and two ends; then the points along the curves.
        let real = map.refs.iter().filter(|r| !r.is_empty()).count();
        assert_eq!(real, 8);
        assert!(map.refs[1..9].iter().all(|r| !r.is_empty()));
        assert_eq!(map.refs[1].len(), 2, "a corner is two lines' ends");
        // Each line its entity; a click near the rectangle's bottom is line 1.
        match g.pick(DVec2::new(100.0, 1.0)) {
            Some(p @ Pick::Line(_)) => assert_eq!(g.entity_of(p), Some(EntityId(1))),
            other => panic!("{other:?}"),
        }
        // The circle as a round, and all its pieces selected with it.
        let at = DVec2::new(500.0, 100.0);
        let pick = g.pick(at).expect("the circle");
        assert!(matches!(pick, Pick::Round { .. }));
        assert_eq!(g.entity_of(pick), Some(EntityId(5)));
        let lines = g.lines_of(pick);
        assert!(lines.len() > 8);
        assert!(lines
            .iter()
            .all(|l| g.entity_of_line(*l) == Some(EntityId(5))));
        // A corner is a curve's part, never a lone point.
        assert_eq!(g.point_ref(1).map(|r| r.part), Some(Part::Start));
        assert_eq!(g.entities_in(&[1], &[0]), vec![1]);
    }

    /// The rectangle's four sides are one chain; the circle is its own.
    /// A box drawn right to left takes what it touches, left to right only
    /// what it holds.
    #[test]
    fn a_chain_and_a_crossing_box_take_whole_curves() {
        let d = drawn();
        let g = Geometry::from_drawing(&d, 1e-3, |p| Some(p * 100.0));
        let mut chain = g.chain_of(EntityId(2));
        chain.sort();
        assert_eq!(chain, (1..=4).map(EntityId).collect::<Vec<_>>());
        assert_eq!(g.chain_of(EntityId(5)), vec![EntityId(5)]);
        // A box over the rectangle's right side only: the window holds
        // nothing whole, the crossing box takes that side.
        let (a, b) = (DVec2::new(150.0, -50.0), DVec2::new(250.0, 150.0));
        let (_, window) = in_band(&g, a, b);
        assert!(window
            .iter()
            .all(|l| g.entity_of_line(*l) == Some(EntityId(2))));
        let (_, crossing) = in_band(&g, b, a);
        let mut taken: Vec<EntityId> = crossing
            .iter()
            .filter_map(|l| g.entity_of_line(*l))
            .collect();
        taken.sort();
        taken.dedup();
        assert_eq!(taken, vec![EntityId(1), EntityId(2), EntityId(3)]);
    }

    /// The drawing's points keep their numbers when it moves: a drag finds
    /// the point it took hold of on every step.
    #[test]
    fn a_drawings_points_keep_their_numbers_as_it_moves() {
        let d = drawn();
        let before = Geometry::from_drawing(&d, 1e-3, Some);
        let mut moved = d.clone();
        if let Some(e) = moved.entity_mut(EntityId(6)) {
            e.kind = EntityKind::Curve(Curve2D::Arc {
                c: DVec2::new(8.0, 0.0),
                r: 3.0,
                start: 0.0,
                sweep: std::f64::consts::PI,
            });
        }
        let after = Geometry::from_drawing(&moved, 1e-3, Some);
        let (a, b) = (before.map.unwrap(), after.map.unwrap());
        assert_eq!(a.refs[..9], b.refs[..9]);
        assert!(after.points.len() > before.points.len(), "drawn finer");
    }

    #[test]
    fn picks_in_a_drawing_become_the_drafting_constraint_they_mean() {
        let d = drawn();
        let g = Geometry::from_drawing(&d, 1e-3, |p| Some(p * 100.0));
        let (bottom, right) = (Pick::Line(0), Pick::Line(1));
        let circle = g.pick(DVec2::new(500.0, 100.0)).unwrap();
        let whole = |i| EntityRef::whole(EntityId(i));
        assert_eq!(
            drawing_constraint_for("perpendicular", &[bottom, right], &g),
            Ok(Some(("perpendicular", vec![whole(1), whole(2)])))
        );
        assert_eq!(
            drawing_constraint_for("tangent", &[bottom, circle], &g),
            Ok(Some(("tangent", vec![whole(1), whole(5)])))
        );
        // A point on a curve is held on it.
        assert_eq!(
            drawing_constraint_for("coincident", &[Pick::Point(1), circle], &g),
            Ok(Some((
                "point_on",
                vec![EntityRef::at(EntityId(1), Part::Start), whole(5)]
            )))
        );
        assert_eq!(
            drawing_constraint_for("fixed", &[bottom], &g),
            Err(CannotConstrain)
        );
        // A line's length, a circle's diameter, two lines' angle.
        assert_eq!(
            drawing_dimension_for(&[bottom], &g, &d),
            Ok(Some(("aligned", vec![whole(1)])))
        );
        assert_eq!(
            drawing_dimension_for(&[circle], &g, &d),
            Ok(Some(("diameter", vec![whole(5)])))
        );
        assert_eq!(
            drawing_dimension_for(&[bottom, right], &g, &d),
            Ok(Some(("angular", vec![whole(1), whole(2)])))
        );
        assert_eq!(
            ref_text(EntityRef::at(EntityId(3), Part::Vertex(2))),
            "3.v2"
        );
    }

    fn geometry() -> Geometry {
        let mut points = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(1.0, 0.0),
            DVec2::new(1.0, 1.0),
            DVec2::new(0.0, 1.0),
            DVec2::new(3.0, 0.5), // 4: a centre
        ];
        let ring: Vec<u32> = (0..8)
            .map(|i| {
                let a = i as f64 * std::f64::consts::TAU / 8.0;
                points.push(DVec2::new(3.0, 0.5) + DVec2::new(a.cos(), a.sin()) * 0.5);
                points.len() as u32 - 1
            })
            .collect();
        let mut lines = vec![[0, 1], [1, 2], [2, 3], [3, 0]];
        for k in 0..8 {
            lines.push([ring[k], ring[(k + 1) % 8]]);
        }
        Geometry::new(
            points,
            lines,
            &[Constraint::Circle { centre: 4, ring }],
            |p| Some(p * 100.0),
        )
    }

    #[test]
    fn a_drag_box_takes_the_points_inside_and_the_lines_wholly_in_it() {
        let g = geometry();
        // Round the square's right half: its two right corners and the side
        // between them, not the origin's sides.
        let (points, lines) = in_band(&g, DVec2::new(50.0, -10.0), DVec2::new(150.0, 110.0));
        assert_eq!(points, vec![1, 2]);
        assert_eq!(lines, vec![1]);
        // Round the circle, drawn either way: its centre and every piece of
        // it, but not the points it is drawn through.
        let (points, lines) = in_band(&g, DVec2::new(360.0, 110.0), DVec2::new(240.0, -10.0));
        assert_eq!(points, vec![4]);
        assert_eq!(lines, (4..12).collect::<Vec<u32>>());
        // The origin is never taken.
        let (points, _) = in_band(&g, DVec2::new(-10.0, -10.0), DVec2::new(10.0, 10.0));
        assert!(points.is_empty());
    }

    #[test]
    fn drawing_snaps_to_a_lines_middle_and_where_two_lines_cross() {
        let mut g = geometry();
        // A diagonal across the square, crossing nothing but at its corners;
        // and a line across the middle, crossing the diagonal at the centre.
        g.lines.push([0, 2]);
        g.points.push(DVec2::new(0.0, 0.5));
        g.points.push(DVec2::new(1.0, 0.5));
        let n = g.points.len() as u32;
        g.lines.push([n - 2, n - 1]);
        let snaps = g.snap_points();
        let has = |p: DVec2| snaps.iter().any(|q| q.distance(p) < 1e-9);
        assert!(has(DVec2::new(0.5, 0.0)), "the bottom's middle");
        assert!(has(DVec2::new(0.5, 0.5)), "the crossing at the centre");
        // Where lines meet at an end is a point already, not a crossing.
        assert!(
            !snaps
                .iter()
                .any(|q| q.distance(DVec2::new(1.0, 0.0)) < 1e-9),
            "{snaps:?}"
        );
    }

    #[test]
    fn a_line_drags_by_its_ends_and_a_circle_with_its_centre() {
        let g = geometry();
        assert_eq!(g.points_of(Pick::Line(1)), vec![1, 2]);
        let circle = g.points_of(Pick::Round { centre: 4, on: 5 });
        assert_eq!(circle.len(), 9, "the centre and its eight: {circle:?}");
        assert_eq!(circle[0], 4);
        assert_eq!(g.lines_of_round(4, 5), (4..12).collect::<Vec<u32>>());
    }

    #[test]
    fn what_is_dragged_is_not_snapped_to() {
        let g = geometry().without(&[1, 2]);
        // Point 1 is under the pointer but moving: not caught.
        assert_eq!(g.point_near(DVec2::new(101.0, 1.0), 10.0), None);
        // The lines on the moving points are not caught either, wherever
        // the pointer is — and every line keeps its number, which is what
        // names the curve it belongs to.
        assert_eq!(g.lines, geometry().lines);
        let caught = g.line_near(DVec2::new(101.0, 1.0), 1e9).expect("a line");
        let ends = g.lines[caught as usize];
        assert!(!ends.contains(&1) && !ends.contains(&2), "{ends:?}");
        assert!(g.lines.contains(&[3, 0]));
        assert_eq!(g.point_near(DVec2::new(1.0, 1.0), 10.0), Some(0));
    }

    #[test]
    fn drawing_snaps_onto_a_line_under_the_pointer() {
        let g = geometry();
        // 3 px under the bottom edge on screen, a little off it on the plane.
        let on = g
            .on_line(DVec2::new(40.0, 3.0), DVec2::new(0.4, 0.03), 6.0)
            .unwrap();
        assert!(on.distance(DVec2::new(0.4, 0.0)) < 1e-9, "{on:?}");
        assert_eq!(
            g.on_line(DVec2::new(40.0, 30.0), DVec2::new(0.4, 0.3), 6.0),
            None
        );
    }

    #[test]
    fn a_point_beats_a_line_and_a_circle_is_picked_as_a_circle() {
        let g = geometry();
        assert_eq!(g.pick(DVec2::new(102.0, 3.0)), Some(Pick::Point(1)));
        assert_eq!(g.pick(DVec2::new(50.0, 2.0)), Some(Pick::Line(0)));
        // On the circle's rim, near one of its ring points: the circle.
        assert!(matches!(
            g.pick(DVec2::new(350.0, 50.0)),
            Some(Pick::Round { centre: 4, .. })
        ));
        assert_eq!(g.pick(DVec2::new(200.0, 300.0)), None);
    }

    #[test]
    fn picks_become_the_constraint_they_mean() {
        let g = geometry();
        let round = Pick::Round { centre: 4, on: 5 };
        assert_eq!(
            constraint_for("horizontal", &[Pick::Line(0)], &g),
            Ok(Some(("horizontal", vec![0, 1])))
        );
        assert_eq!(
            constraint_for("perpendicular", &[Pick::Line(0)], &g),
            Ok(None),
            "waits for the second line"
        );
        assert_eq!(
            constraint_for("perpendicular", &[Pick::Line(0), Pick::Line(1)], &g),
            Ok(Some(("perpendicular", vec![0, 1, 1, 2])))
        );
        assert_eq!(
            constraint_for("tangent", &[Pick::Line(2), round], &g),
            Ok(Some(("tangent", vec![2, 3, 4, 5])))
        );
        assert_eq!(
            constraint_for("coincident", &[Pick::Point(4), Pick::Line(0)], &g),
            Ok(Some(("on_line", vec![4, 0, 1])))
        );
        assert_eq!(
            constraint_for("concentric", &[round, round], &g),
            Ok(Some(("coincident", vec![4, 4])))
        );
        assert!(constraint_for("fixed", &[Pick::Line(0)], &g).is_err());
    }

    #[test]
    fn a_dimension_is_a_length_a_radius_or_an_angle() {
        let g = geometry();
        assert_eq!(
            dimension_for(&[Pick::Line(1)], &g),
            Ok(Some(("distance", vec![1, 2])))
        );
        assert_eq!(
            dimension_for(&[Pick::Round { centre: 4, on: 5 }], &g),
            Ok(Some(("distance", vec![4, 5])))
        );
        assert_eq!(
            dimension_for(&[Pick::Line(0), Pick::Line(1)], &g),
            Ok(Some(("angle", vec![0, 1, 1, 2])))
        );
        assert_eq!(dimension_for(&[Pick::Point(0)], &g), Ok(None));
    }

    #[test]
    fn typed_numbers_are_in_the_scenes_unit() {
        let mm = 0.001;
        assert_eq!(typed_lengths("40", mm), vec![0.04]);
        assert_eq!(typed_lengths("40, 20", mm), vec![0.04, 0.02]);
        assert_eq!(typed_lengths("abc", mm), Vec::<f64>::new());
        let p = along(DVec2::ZERO, DVec2::new(0.0, 5.0), 0.02);
        assert!((p - DVec2::new(0.0, 0.02)).length() < 1e-12);
        let c = corner(DVec2::ZERO, DVec2::new(-1.0, 1.0), 0.04, 0.02);
        assert_eq!(c, DVec2::new(-0.04, 0.02));
    }

    #[test]
    fn cad_aliases_and_coordinates_resolve_cleanly() {
        assert_eq!(Tool::from_cad_alias("rec"), Some(Tool::Rectangle));
        assert_eq!(Tool::from_cad_alias("CHA"), Some(Tool::Chamfer));
        assert_eq!(Tool::from_cad_alias("tr"), Some(Tool::Trim));
        assert_eq!(Tool::from_cad_alias("EX"), Some(Tool::Extend));
        assert_eq!(Tool::from_cad_alias("pl"), Some(Tool::Spline));
        assert_eq!(Tool::from_cad_alias("EL"), Some(Tool::Ellipse));
        assert_eq!(Tool::from_cad_alias("POL"), Some(Tool::Polygon));
        assert_eq!(Tool::from_cad_alias("O"), Some(Tool::Offset));
        assert_eq!(Tool::from_cad_alias("F"), Some(Tool::Fillet));
        assert_eq!(Tool::from_cad_alias("MI"), Some(Tool::Mirror));
        assert_eq!(Tool::from_cad_alias("DIM"), Some(Tool::Dimension));
        assert_eq!(Tool::from_name("rec"), Some(Tool::Rectangle));

        let mm = 0.001;
        let base = DVec2::new(0.1, 0.2);
        let rel = parse_cad_coord("@30,-10", mm).unwrap().resolve(base);
        assert!((rel - DVec2::new(0.13, 0.19)).length() < 1e-12);
        let rel_units = parse_cad_coord("@3cm,-10mm", mm).unwrap().resolve(base);
        assert!((rel_units - DVec2::new(0.13, 0.19)).length() < 1e-12);
        assert!((typed_lengths("2cm", mm)[0] - 0.02).abs() < 1e-12);

        let abs = parse_cad_coord("#50,25", mm).unwrap().resolve(base);
        assert!((abs - DVec2::new(0.05, 0.025)).length() < 1e-12);

        let polar = parse_cad_coord("100<60", mm).unwrap().resolve(DVec2::ZERO);
        assert!((polar.x - 0.05).abs() < 1e-9);
        assert!((polar.y - 0.1 * 60.0f64.to_radians().sin()).abs() < 1e-9);
    }

    #[test]
    fn large_drawings_keep_intersection_snaps_past_six_hundred_segments() {
        let mut points = vec![DVec2::ZERO];
        let mut lines = Vec::new();
        // 700 non-overlapping vertical ticks along X = 10..710, plus two crossing
        // diagonals at X in 0..2 that intersect at (1.0, 1.0).
        for k in 0..700 {
            let x = 10.0 + k as f64;
            let a = points.len() as u32;
            points.push(DVec2::new(x, 0.0));
            points.push(DVec2::new(x, 1.0));
            lines.push([a, a + 1]);
        }
        let a = points.len() as u32;
        points.push(DVec2::new(0.0, 0.0));
        points.push(DVec2::new(2.0, 2.0));
        points.push(DVec2::new(0.0, 2.0));
        points.push(DVec2::new(2.0, 0.0));
        lines.push([a, a + 1]);
        lines.push([a + 2, a + 3]);

        let g = Geometry::new(points, lines, &[], |p| Some(p * 100.0));
        let snaps = g.snap_points();
        assert!(
            snaps
                .iter()
                .any(|q| q.distance(DVec2::new(1.0, 1.0)) < 1e-9),
            "crossing snap must stay active past 600 segments"
        );

        let mut drawing = Drawing::new();
        for k in 0..450 {
            let x = 10.0 + k as f64;
            drawing.add_curve(Curve2D::Line {
                a: DVec2::new(x, 0.0),
                b: DVec2::new(x, 1.0),
            });
        }
        drawing.add_curve(Curve2D::Line {
            a: DVec2::new(0.0, 0.0),
            b: DVec2::new(2.0, 2.0),
        });
        drawing.add_curve(Curve2D::Line {
            a: DVec2::new(0.0, 2.0),
            b: DVec2::new(2.0, 0.0),
        });
        let gd = Geometry::from_drawing(&drawing, 0.001, |p| Some(p * 100.0));
        assert!(
            gd.snap_points()
                .iter()
                .any(|q| q.distance(DVec2::new(1.0, 1.0)) < 1e-9),
            "drawing crossing snap must stay active past 400 curves"
        );
    }
}
