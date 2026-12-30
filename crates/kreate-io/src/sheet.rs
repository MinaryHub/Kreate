//! A drawing sheet: the parts drawn on paper as a workshop or a building
//! site wants them — the views laid out by a projection method, sections,
//! details, their sizes, a border, a title block and a parts list — at a
//! standard scale. See design/2d-drafting.md §9.
//!
//! What goes on a sheet is the document's to say
//! ([`kreate_scene::sheet::Sheet`]). It is composed afresh from the parts as
//! they stand, every time it is asked for, so a sheet is never behind its
//! model. What it makes is a [`Drawing`] in paper space — a millimetre of
//! paper a millimetre of the drawing — which the DXF writer
//! ([`crate::dxf_write`]) and the PDF writer ([`crate::pdf`]) both take, and
//! which the drafting mode can open.
//!
//! The sizes are written as numbers of the model (a 40 mm part drawn at
//! 1:2 is 20 mm on paper and says 40). They are drawn out as lines and text;
//! what each of them measures is told beside the drawing
//! ([`Page::sizes`]), so a DXF has them as dimensions.
//!
//! The paper and its margins are ISO 5457's (A4 to A0, 20 mm on the left
//! for binding, 10 elsewhere); the scales ISO 5455's; the projections ISO
//! 128-30's first angle (Europe) and third angle (Korea's KS B 0001, the
//! Americas, Japan).

use std::collections::HashMap;
use std::sync::Arc;

use kreate_geom2d::{Curve2D, DVec2};
use kreate_math::{DAffine3, DVec3};
use kreate_mesh::MeshData;
use kreate_occt::{HlrCurve, HlrEdge};
use kreate_scene::drawing::{ColorRef, Drawing, EntityKind, LayerId, Text, TextAlign, Tolerance};
use kreate_scene::Uid;

pub use kreate_scene::sheet::{
    scale_label, standard_scale, Anchor, Hold, Item, Look, Paper, Projection, Sheet, SheetView,
    Side, SizeKind, TableKind, SCALES,
};

mod building;
mod fit;
mod pen;
mod pick;
mod rounds;
mod sizes;
mod table;

pub use building::{
    swing, Band, Building, Element, Fill, Mark, RoomTag, Sign, StairSign, Tag, WallLine,
};
pub use pen::SizeMark;
use pen::{Ground, Layers, Pen, Words};
pub use pick::{catch, resolve, tie, touch, Caught};
use rounds::Round;
pub use rounds::Thread;
pub use table::{Head, RowKind, Table, TableRow, WORDS};

/// A part to draw, placed in the world.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    pub mesh: &'a MeshData,
    pub place: DAffine3,
    /// Its exact shape, in the world, where it has one.
    pub solid: Option<&'a kreate_occt::Shape>,
    /// The object it is, for what is tied to it.
    pub of: Option<Uid>,
    /// Its line in the parts list.
    pub row: Option<usize>,
}

impl<'a> From<(&'a MeshData, DAffine3)> for Part<'a> {
    fn from((mesh, place): (&'a MeshData, DAffine3)) -> Self {
        Part {
            mesh,
            place,
            solid: None,
            of: None,
            row: None,
        }
    }
}

/// One line of the parts list.
#[derive(Clone, Debug, PartialEq)]
pub struct PartRow {
    pub name: String,
    pub count: u32,
    pub material: String,
}

/// The words of the title block, the parts list and the views, in the
/// reader's language.
#[derive(Clone, Debug, PartialEq)]
pub struct Labels {
    pub title: String,
    pub number: String,
    pub revision: String,
    pub scale: String,
    pub projection: String,
    pub first_angle: String,
    pub third_angle: String,
    pub material: String,
    pub drawn: String,
    pub date: String,
    pub unit: String,
    pub item: String,
    pub part: String,
    pub quantity: String,
    pub more: String,
    /// What a section is called, `{a}` its letter: "SECTION {a}-{a}".
    pub section: String,
    pub detail: String,
    /// What is cut from above without a letter is called.
    pub plan: String,
    /// The same of a building, `{storey}` the storey's name: "{storey} PLAN".
    pub storey_plan: String,
    /// What a building is called from the front, from the right, from the
    /// left and from the back.
    pub elevations: [String; 4],
    /// Which way a stair goes from where it is seen.
    pub up: String,
    pub down: String,
    /// What a hole that goes through says.
    pub through: String,
    /// The words of the tables, by the names in [`WORDS`]; those that are not
    /// here are in English.
    pub words: HashMap<String, String>,
}

impl Labels {
    /// Words with the names in braces that stand for others put in: `{width}
    /// (mm)`. What is in braces and no such name is left as it is.
    pub fn say(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('{') {
            let (before, from) = rest.split_at(at);
            out.push_str(before);
            let name = from.find('}').map(|end| &from[1..end]);
            let of = name.and_then(|n| {
                let own = self.words.get(n).map(String::as_str);
                own.or_else(|| WORDS.iter().find(|(w, _)| *w == n).map(|(_, e)| *e))
            });
            match (name, of) {
                (Some(n), Some(words)) => {
                    out.push_str(words);
                    rest = &from[n.len() + 2..];
                }
                _ => {
                    out.push('{');
                    rest = &from[1..];
                }
            }
        }
        out + rest
    }
}

impl Default for Labels {
    fn default() -> Self {
        let s = |t: &str| t.to_string();
        Labels {
            title: s("TITLE"),
            number: s("DWG NO."),
            revision: s("REV"),
            scale: s("SCALE"),
            projection: s("PROJECTION"),
            first_angle: s("1st angle"),
            third_angle: s("3rd angle"),
            material: s("MATERIAL"),
            drawn: s("DRAWN"),
            date: s("DATE"),
            unit: s("UNIT"),
            item: s("NO."),
            part: s("PART"),
            quantity: s("QTY"),
            more: s("and {n} more"),
            section: s("SECTION {a}-{a}"),
            detail: s("DETAIL {a}"),
            plan: s("PLAN"),
            storey_plan: s("{storey} PLAN"),
            elevations: [
                s("FRONT ELEVATION"),
                s("RIGHT ELEVATION"),
                s("LEFT ELEVATION"),
                s("BACK ELEVATION"),
            ],
            up: s("UP"),
            down: s("DN"),
            through: s("THRU"),
            words: HashMap::new(),
        }
    }
}

/// What a sheet is made from, beside what the document says of it.
#[derive(Clone)]
pub struct Job<'a> {
    pub parts: &'a [Part<'a>],
    /// All the parts as one exact shape, when each has one: its lines are
    /// true arcs, where a mesh's are chords.
    pub exact: Option<&'a kreate_occt::Shape>,
    /// The parts list, when there is to be one.
    pub rows: Vec<PartRow>,
    /// The holes that are tapped.
    pub threads: Vec<Thread>,
    /// What the parts are to a building, when they are one: it is drawn the
    /// way buildings are.
    pub building: Option<&'a Building>,
    /// What the tables on the sheet say.
    pub tables: &'a [Table],
    /// The unit sizes are written in: metres to one, and its symbol.
    pub metres_per_unit: f64,
    pub unit: String,
    pub labels: Labels,
}

impl<'a> Job<'a> {
    /// These parts, their sizes in millimetres.
    pub fn new(parts: &'a [Part<'a>]) -> Job<'a> {
        Job {
            parts,
            exact: None,
            rows: Vec::new(),
            threads: Vec::new(),
            building: None,
            tables: &[],
            metres_per_unit: 1e-3,
            unit: "mm".into(),
            labels: Labels::default(),
        }
    }

    /// A length as it is written: a hundredth of a millimetre told apart, or
    /// as near to that as the unit has it, and no noughts at its end.
    fn length(&self, metres: f64) -> String {
        let places = if self.metres_per_unit < 2e-3 { 2 } else { 3 };
        let v = metres / self.metres_per_unit;
        let s = format!("{v:.places$}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0" } else { s }.to_string()
    }
}

/// A view as it was laid on the paper.
#[derive(Clone, Debug)]
pub struct Placed {
    /// The view's identity in its sheet.
    pub id: u32,
    pub look: Look,
    /// The side it is seen from.
    pub side: Side,
    /// The box it takes on the paper, in millimetres.
    pub lo: DVec2,
    pub hi: DVec2,
    /// Paper length over model length.
    pub scale: f64,
    /// Where the box's lowest corner is on the view's page, in metres.
    from: DVec2,
    /// How near the viewer what is shown goes, when the rest is cut away.
    depth: Option<f64>,
}

impl Placed {
    /// A point of the view's page, in metres, on the paper.
    pub fn to_paper(&self, p: DVec2) -> DVec2 {
        self.lo + (p - self.from) * 1e3 * self.scale
    }

    /// A point of the paper on the view's page.
    pub fn to_page(&self, p: DVec2) -> DVec2 {
        self.from + (p - self.lo) / (1e3 * self.scale)
    }

    /// A point of the world on the paper.
    pub fn see(&self, p: DVec3) -> DVec2 {
        self.to_paper(self.side.project(p))
    }

    pub fn has(&self, p: DVec2) -> bool {
        p.cmpge(self.lo).all() && p.cmple(self.hi).all()
    }
}

/// A sheet composed: the drawing in paper space (metres of paper), its size,
/// and the scale it was drawn at.
#[derive(Clone, Debug)]
pub struct Page {
    pub drawing: Drawing,
    pub views: Vec<Placed>,
    /// Each thing written on it, by its identity, and the box it takes.
    pub items: Vec<(u32, DVec2, DVec2)>,
    /// Which of the drawing's entities each of them is.
    drawn: Vec<(u32, std::ops::Range<usize>)>,
    /// Those of them whose part, or whose corner of it, is there no more.
    /// They are drawn red.
    pub lost: Vec<u32>,
    /// The sizes on it, for a program that keeps them as such.
    pub sizes: Vec<SizeMark>,
    /// The tables on it by their views, as rows of words, the headings first.
    pub tables: Vec<(u32, Vec<Vec<String>>)>,
    pub width_mm: f64,
    pub height_mm: f64,
    pub scale: f64,
}

impl Page {
    /// What is written at a place on the paper, no more than `reach`
    /// millimetres from its lines or its words: the last of those there.
    pub fn item_at(&self, at: DVec2, reach: f64) -> Option<u32> {
        let near = |(id, range): &(u32, std::ops::Range<usize>)| {
            let entities = self.drawing.entities.get(range.clone())?;
            let off = entities.iter().map(|e| pen::off(&e.kind, at));
            let off = off.fold(f64::MAX, f64::min);
            (off <= reach).then_some((off, *id))
        };
        self.drawn
            .iter()
            .rev()
            .filter_map(near)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }

    /// The words of something written on it, as they are read.
    pub fn words_of(&self, id: u32) -> String {
        let of = self.drawn.iter().find(|(i, _)| *i == id);
        let entities = of.and_then(|(_, r)| self.drawing.entities.get(r.clone()));
        let words = entities
            .into_iter()
            .flatten()
            .filter_map(|e| match &e.kind {
                EntityKind::Text(t) => Some(t.content.as_str()),
                _ => None,
            });
        words.collect::<Vec<_>>().join(" ")
    }
}

/// What is worked out of the parts and holds while they stand as they are,
/// so that moving a view does not look at them all again. Not to be used
/// with other parts than it was first.
#[derive(Default)]
pub struct Seen {
    solid: Option<Option<crate::drawing::PreparedDrawing>>,
    bounds: Option<(DVec3, DVec3)>,
    rounds: Option<Arc<Vec<Round>>>,
    marks: Option<Arc<pick::Marks>>,
    /// The lines from a side, whole or cut somewhere along it.
    lines: HashMap<(Side, Option<u64>), Arc<Strokes>>,
}

/// The lines of a view on its page, in metres, and where the parts are cut.
struct Strokes {
    edges: Vec<HlrEdge>,
    /// For each part that is cut, the loops of the cut.
    loops: Vec<(usize, Vec<Vec<DVec2>>)>,
    lo: DVec2,
    hi: DVec2,
}

impl Seen {
    /// The box about the parts, in the world.
    fn bounds(&mut self, parts: &[Part]) -> Option<(DVec3, DVec3)> {
        let around = || {
            parts
                .iter()
                .flat_map(|p| {
                    p.mesh
                        .positions()
                        .iter()
                        .map(|v| p.place.transform_point3(v.as_dvec3()))
                })
                .fold(
                    (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
                    |(lo, hi), p| (lo.min(p), hi.max(p)),
                )
        };
        let (lo, hi) = *self.bounds.get_or_insert_with(around);
        lo.is_finite().then_some((lo, hi))
    }

    fn rounds(&mut self, job: &Job) -> Arc<Vec<Round>> {
        self.rounds
            .get_or_insert_with(|| Arc::new(rounds::find(job.parts, &job.threads)))
            .clone()
    }

    fn marks(&mut self, job: &Job) -> Arc<pick::Marks> {
        self.marks
            .get_or_insert_with(|| Arc::new(pick::Marks::of(job)))
            .clone()
    }

    /// What is needed to find what the pointer is at, worked out now for one
    /// who does not want to wait for it then.
    pub fn for_pointing(&mut self, job: &Job) -> Seen {
        Seen {
            rounds: Some(self.rounds(job)),
            marks: Some(self.marks(job)),
            ..Seen::default()
        }
    }

    /// The lines from a side; with `cut`, of what is beyond that place on
    /// the axis it looks along.
    fn strokes(&mut self, job: &Job, side: Side, cut: Option<f64>) -> Arc<Strokes> {
        let key = (side, cut.map(f64::to_bits));
        if let Some(s) = self.lines.get(&key) {
            return s.clone();
        }
        let (toward, right) = side.basis();
        let along = cut.map(|c| toward.dot(DVec3::splat(c)));
        // A plan of a building has signs for some of it.
        let plan = job.building.zip(cut).filter(|_| side == Side::Top);
        let mut edges = Vec::new();
        if let (Some(solid), None) = (job.exact, cut) {
            edges = solid
                .project_hlr(toward.to_array(), right.to_array())
                .unwrap_or_default();
        }
        if edges.is_empty() {
            let of_plan;
            let solid = if let Some((b, cut)) = plan {
                let under = job.parts.iter().enumerate();
                let meshes: Vec<_> = under
                    .filter(|(i, _)| b.beyond(*i, cut))
                    .map(|(_, p)| (p.mesh, p.place))
                    .collect();
                of_plan = crate::drawing::PreparedDrawing::new(&meshes);
                &of_plan
            } else {
                let meshes: Vec<_> = job.parts.iter().map(|p| (p.mesh, p.place)).collect();
                self.solid
                    .get_or_insert_with(|| crate::drawing::PreparedDrawing::new(&meshes))
            };
            edges = solid
                .as_ref()
                .map(|p| p.project(side, along, 30f64.to_radians()))
                .unwrap_or_default()
                .into_iter()
                .map(|l| HlrEdge {
                    curve: HlrCurve::Line { a: l.a, b: l.b },
                    hidden: l.hidden,
                    silhouette: false,
                })
                .collect();
        }
        let mut loops = match along {
            Some(at) => section_loops(job.parts, side, at),
            None => Vec::new(),
        };
        if let Some((b, cut)) = plan {
            loops.retain(|(part, _)| !b.signed(*part, cut));
        }
        if !loops.is_empty() {
            edges = covered(edges, &loops);
        }
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = DVec2::splat(f64::NEG_INFINITY);
        for (a, b) in edges.iter().flat_map(chords) {
            lo = lo.min(a).min(b);
            hi = hi.max(a).max(b);
        }
        for p in loops.iter().flat_map(|(_, l)| l).flatten() {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        let made = Arc::new(Strokes {
            edges,
            loops,
            lo,
            hi,
        });
        self.lines.insert(key, made.clone());
        made
    }
}

/// The parts cut square to the way a side looks, `at` along the way to the
/// viewer: each closed loop of each part's cut on the side's page.
fn section_loops(parts: &[Part], side: Side, at: f64) -> Vec<(usize, Vec<Vec<DVec2>>)> {
    let (toward, _) = side.basis();
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let to_local = part.place.inverse();
        let point = to_local.transform_point3(toward * at);
        // A normal goes through the transpose of the inverse.
        let normal = part.place.matrix3.transpose() * toward;
        let normal = normal.normalize_or_zero();
        let cut = kreate_mesh::section::section_loops(part.mesh, point.as_vec3(), normal.as_vec3());
        let loops: Vec<Vec<DVec2>> = cut
            .iter()
            .filter(|l| l.len() >= 3)
            .map(|l| {
                l.iter()
                    .map(|p| side.project(part.place.transform_point3(p.as_dvec3())))
                    .collect()
            })
            .collect();
        if !loops.is_empty() {
            out.push((i, loops));
        }
    }
    out
}

/// Closed loops as rows of their edges, to ask what is within them.
struct Within {
    edges: Vec<(DVec2, DVec2)>,
    from: f64,
    row: f64,
    rows: Vec<Vec<u32>>,
}

impl Within {
    fn of(loops: &[Vec<DVec2>]) -> Within {
        let edges: Vec<(DVec2, DVec2)> = loops
            .iter()
            .flat_map(|l| (0..l.len()).map(move |k| (l[k], l[(k + 1) % l.len()])))
            .collect();
        let (lo, hi) = edges
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (a, _)| {
                (lo.min(a.y), hi.max(a.y))
            });
        let n = (edges.len() / 4).clamp(1, 1024);
        let mut within = Within {
            edges,
            from: lo,
            row: ((hi - lo) / n as f64).max(1e-12),
            rows: vec![Vec::new(); n],
        };
        for i in 0..within.edges.len() {
            let (a, b) = within.edges[i];
            for r in within.span(a.y, b.y) {
                within.rows[r].push(i as u32);
            }
        }
        within
    }

    /// The rows between two heights.
    fn span(&self, a: f64, b: f64) -> std::ops::RangeInclusive<usize> {
        let row =
            |y: f64| (((y - self.from) / self.row).max(0.0) as usize).min(self.rows.len() - 1);
        row(a.min(b))..=row(a.max(b))
    }

    /// Whether a point is within them, a loop within another being a hole.
    fn has(&self, p: DVec2) -> bool {
        let mut odd = false;
        for i in &self.rows[*self.span(p.y, p.y).start()] {
            let (a, b) = self.edges[*i as usize];
            if (a.y <= p.y) != (b.y <= p.y) && a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) > p.x {
                odd = !odd;
            }
        }
        odd
    }

    /// The parts of a line that are within them.
    fn inside(&self, a: DVec2, b: DVec2) -> Vec<(DVec2, DVec2)> {
        let mut at = vec![0.0, 1.0];
        self.crossed(a, b, &mut at);
        at.sort_by(f64::total_cmp);
        at.windows(2)
            .filter(|w| w[1] - w[0] > 1e-9 && self.has(a.lerp(b, (w[0] + w[1]) * 0.5)))
            .map(|w| (a.lerp(b, w[0]), a.lerp(b, w[1])))
            .collect()
    }

    /// Where along a line from 0 to 1 it crosses them.
    fn crossed(&self, a: DVec2, b: DVec2, out: &mut Vec<f64>) {
        let d = b - a;
        for r in self.span(a.y, b.y) {
            for i in &self.rows[r] {
                let (p, q) = self.edges[*i as usize];
                let e = q - p;
                let w = d.perp_dot(e);
                if w.abs() < 1e-24 {
                    continue;
                }
                let t = (p - a).perp_dot(e) / w;
                let u = (p - a).perp_dot(d) / w;
                if t > 0.0 && t < 1.0 && (-1e-9..=1.0 + 1e-9).contains(&u) {
                    out.push(t);
                }
            }
        }
    }
}

/// What is cut hides everything behind it: the pieces of the lines that are
/// within a part's cut are hidden ones.
fn covered(edges: Vec<HlrEdge>, loops: &[(usize, Vec<Vec<DVec2>>)]) -> Vec<HlrEdge> {
    let cuts: Vec<Within> = loops.iter().map(|(_, l)| Within::of(l)).collect();
    let mut out = Vec::with_capacity(edges.len());
    let mut at: Vec<f64> = Vec::new();
    for e in edges {
        if e.hidden {
            out.push(e);
            continue;
        }
        for (a, b) in chords(&e) {
            at.clear();
            at.push(0.0);
            cuts.iter().for_each(|c| c.crossed(a, b, &mut at));
            at.push(1.0);
            at.sort_by(f64::total_cmp);
            let mut from = 0.0;
            let mut was: Option<bool> = None;
            let mut put = |from: f64, to: f64, hidden: bool| {
                if to - from > 1e-9 {
                    out.push(HlrEdge {
                        curve: HlrCurve::Line {
                            a: a.lerp(b, from).into(),
                            b: a.lerp(b, to).into(),
                        },
                        hidden,
                        silhouette: e.silhouette,
                    });
                }
            };
            for w in at.windows(2) {
                if w[1] - w[0] < 1e-9 {
                    continue;
                }
                let middle = a.lerp(b, (w[0] + w[1]) * 0.5);
                let hidden = cuts.iter().any(|c| c.has(middle));
                if let Some(before) = was.filter(|b| *b != hidden) {
                    put(from, w[0], before);
                    from = w[0];
                }
                was = Some(hidden);
            }
            if let Some(last) = was {
                put(from, 1.0, last);
            }
        }
    }
    out
}

/// An edge as straight lines.
fn chords(e: &HlrEdge) -> Vec<(DVec2, DVec2)> {
    match &e.curve {
        HlrCurve::Line { a, b } => vec![((*a).into(), (*b).into())],
        HlrCurve::Arc {
            centre,
            radius,
            start,
            sweep,
        } => {
            let n = ((sweep.abs() / (std::f64::consts::PI / 16.0)).ceil() as usize).clamp(4, 64);
            let at = |k: usize| {
                let turn = start + sweep * (k as f64 / n as f64);
                DVec2::from(*centre) + DVec2::from_angle(turn) * *radius
            };
            (0..n).map(|k| (at(k), at(k + 1))).collect()
        }
        HlrCurve::Polyline(points) => points
            .windows(2)
            .map(|w| (w[0].into(), w[1].into()))
            .collect(),
    }
}

/// Hatching for the region `loops` bound — even-odd, so a hole is left
/// clear — as lines at an angle, `gap` apart.
fn hatch(loops: &[Vec<DVec2>], gap: f64, angle: f64) -> Vec<(DVec2, DVec2)> {
    // Turned so the hatch runs level: rows across at every `gap`.
    let way = DVec2::from_angle(angle);
    let turn = |p: DVec2| DVec2::new(p.dot(way), p.dot(way.perp()));
    let back = |p: DVec2| way * p.x + way.perp() * p.y;
    let turned: Vec<Vec<DVec2>> = loops
        .iter()
        .map(|l| l.iter().map(|p| turn(*p)).collect())
        .collect();
    let (lo, hi) = turned
        .iter()
        .flatten()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p.y), hi.max(p.y))
        });
    let mut out = Vec::new();
    if !lo.is_finite() || gap <= 0.0 {
        return out;
    }
    let mut y = (lo / gap).ceil() * gap;
    while y <= hi {
        let mut xs: Vec<f64> = Vec::new();
        for l in &turned {
            for k in 0..l.len() {
                let (a, b) = (l[k], l[(k + 1) % l.len()]);
                if (a.y <= y) != (b.y <= y) {
                    xs.push(a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x));
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            out.push((back(DVec2::new(pair[0], y)), back(DVec2::new(pair[1], y))));
        }
        y += gap;
    }
    out
}

/// The part of a line that is within a circle.
fn within(a: DVec2, b: DVec2, c: DVec2, r: f64) -> Option<(DVec2, DVec2)> {
    let d = b - a;
    let f = a - c;
    let qa = d.length_squared();
    if qa < 1e-18 {
        return None;
    }
    let half = f.dot(d);
    let left = half * half - qa * (f.length_squared() - r * r);
    if left <= 0.0 {
        return None;
    }
    let s = left.sqrt();
    let from = ((-half - s) / qa).clamp(0.0, 1.0);
    let to = ((-half + s) / qa).clamp(0.0, 1.0);
    (to - from > 1e-9).then(|| (a + d * from, a + d * to))
}

// Paper measures, in millimetres.
const MARGIN_LEFT: f64 = 20.0;
const MARGIN: f64 = 10.0;
const TITLE_W: f64 = 180.0;
const TITLE_H: f64 = 36.0;
const ROW_H: f64 = 7.0;
const TEXT: f64 = 3.5;
const SMALL: f64 = 2.5;

/// The room a view wants about it, in millimetres of paper.
#[derive(Clone, Copy, Debug, Default)]
struct Room {
    left: f64,
    right: f64,
    below: f64,
    above: f64,
}

/// A view on its way to the paper.
struct Laid<'a> {
    view: &'a SheetView,
    side: Side,
    /// Where it is cut along the axis its side looks along.
    cut: Option<f64>,
    strokes: Arc<Strokes>,
    /// What of it is shown, on its page in metres; a detail's is a circle.
    lo: DVec2,
    hi: DVec2,
    circle: Option<(DVec2, f64)>,
    sizes: sizes::Sizes,
    /// What a building has in their place.
    chains: Option<building::Chains>,
    /// What there is of it when it is a table.
    table: Option<table::Laying>,
    room: Room,
    /// How far out from it its sizes go.
    out: Room,
    scale: f64,
    /// Its middle on the paper.
    at: DVec2,
}

impl Laid<'_> {
    fn size(&self) -> DVec2 {
        self.hi - self.lo
    }

    /// The scale it has whatever the sheet's is. A table's is that of the
    /// paper.
    fn own_scale(&self) -> Option<f64> {
        match self.table {
            Some(_) => Some(1.0),
            None => self.view.scale,
        }
    }

    /// Its table written again with letters `height` tall, in no more than
    /// `room`.
    fn table_at(&self, job: &Job, height: f64, room: DVec2) -> Option<table::Laying> {
        let was = self.table.as_ref()?;
        let kind = self.view.look.table()?;
        let said = job.tables.iter().find(|t| t.kind == kind)?;
        let mut table = table::Laying::of(said, &job.labels, height, room);
        table.title.clone_from(&was.title);
        Some(table)
    }

    fn is_cut(&self) -> bool {
        matches!(self.view.look, Look::Cut { .. })
    }

    fn placed(&self) -> Placed {
        let half = self.size() * 0.5e3 * self.scale;
        Placed {
            id: self.view.id,
            look: self.view.look.clone(),
            side: self.side,
            lo: self.at - half,
            hi: self.at + half,
            scale: self.scale,
            from: self.lo,
            depth: self.cut.map(|c| self.side.basis().0.dot(DVec3::splat(c))),
        }
    }

    /// Its lines, those of a detail only as far as its circle goes.
    fn lines(&self, hidden: bool) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
        self.strokes
            .edges
            .iter()
            .filter(move |e| e.hidden == hidden)
            .flat_map(chords)
            .filter_map(|(a, b)| match self.circle {
                Some((c, r)) => within(a, b, c, r),
                None => Some((a, b)),
            })
    }
}

/// The sheet as the document has it, of the parts as they stand.
pub fn compose(sheet: &Sheet, job: &Job) -> Page {
    compose_again(sheet, job, &mut Seen::default())
}

/// The same, with what an earlier look at the same parts found.
pub fn compose_again(sheet: &Sheet, job: &Job, seen: &mut Seen) -> Page {
    let (mut w, mut h) = sheet.paper.size_mm();
    if sheet.landscape {
        std::mem::swap(&mut w, &mut h);
    }
    let mut d = Drawing::new();
    let layers = Layers::of(&mut d, job.building.is_some());
    // The paper an arm's length off is written on larger.
    let height = match sheet.paper {
        Paper::A4 | Paper::A3 => SMALL,
        _ => TEXT,
    };
    let mut pen = Pen::new(&mut d, height);
    let frame = (
        DVec2::new(MARGIN_LEFT, MARGIN),
        DVec2::new(w - MARGIN, h - MARGIN),
    );
    let rows: &[PartRow] = if sheet.list { &job.rows } else { &[] };
    let list = PartsList::of(rows, frame);
    let (mut laid, scale) = lay_out(sheet, job, seen, height, frame, &list);

    let mut ground = Ground {
        frame,
        ..Default::default()
    };
    ground.take(
        DVec2::new(frame.1.x - TITLE_W, frame.0.y),
        DVec2::new(frame.1.x, frame.0.y + TITLE_H),
    );
    list.boxes.iter().for_each(|b| ground.take(b.0, b.1));
    let placed: Vec<Placed> = laid.iter().map(Laid::placed).collect();

    let signs: Vec<Vec<(DVec2, DVec2)>> = laid
        .iter()
        .zip(&placed)
        .map(|(l, at)| draw_lines(&mut pen, &layers, l, at, job))
        .collect();
    let building = job.building.is_some();
    marks(&mut pen, &layers, &mut ground, &laid, &placed, building);
    for i in 0..laid.len() {
        // Other views' boxes are not to be written over, nor this one's own
        // lines, if there is anywhere else.
        let mut there = Ground {
            frame,
            boxes: ground.boxes.clone(),
            lines: laid[i]
                .lines(false)
                .map(|(a, b)| (placed[i].to_paper(a), placed[i].to_paper(b)))
                .chain(signs[i].iter().copied())
                .chain(ground.lines.iter().copied())
                .collect(),
        };
        for (j, o) in placed.iter().enumerate() {
            if i != j {
                there.take(o.lo - DVec2::ONE, o.hi + DVec2::ONE);
            }
        }
        let before = there.boxes.len();
        let sizes = std::mem::take(&mut laid[i].sizes);
        sizes.draw(&mut pen, &layers, &mut there, job, &placed[i]);
        if let Some(chains) = laid[i].chains.take() {
            chains.draw(&mut pen, &layers, &mut there, job, &placed[i]);
        }
        caption(
            &mut pen, &layers, &mut there, job, &laid[i], &placed[i], scale,
        );
        ground.boxes.extend(there.boxes.drain(before..));
    }
    balloons(
        &mut pen,
        &layers,
        &mut ground,
        job,
        &laid,
        &placed,
        list.shown,
    );
    let written = write_items(&mut pen, &layers, sheet, job, seen, &placed);

    pen.rect(layers.border, frame.0, frame.1);
    let drawn_to = laid.iter().any(|l| l.table.is_none()).then_some(scale);
    title_block(&mut pen, &layers, sheet, job, drawn_to, frame);
    list.draw(&mut pen, &layers, &job.labels, rows);

    let sizes = std::mem::take(&mut pen.sizes);
    let mut tables = Vec::new();
    for view in &sheet.views {
        let said = view.look.table();
        let said = said.and_then(|k| job.tables.iter().find(|t| t.kind == k));
        tables.extend(said.map(|t| (view.id, t.read(&job.labels))));
    }
    d.current_layer = LayerId(0);
    Page {
        drawing: d,
        views: placed,
        items: written.items,
        drawn: written.drawn,
        lost: written.lost,
        sizes,
        tables,
        width_mm: w,
        height_mm: h,
        scale,
    }
}

/// Where a side's view goes about the front one: columns to the right of it
/// and rows below it.
fn cell(projection: Projection, side: Side) -> Option<(i32, i32)> {
    // The first angle has every view on the far side of the front one.
    let s = if projection == Projection::Third {
        1
    } else {
        -1
    };
    Some(match side {
        Side::Front => (0, 0),
        Side::Right => (s, 0),
        Side::Left => (-s, 0),
        Side::Back => (2, 0),
        Side::Top => (0, -s),
        Side::Bottom => (0, s),
        Side::Iso => return None,
    })
}

/// The views at their places, and the sheet's scale.
fn lay_out<'a>(
    sheet: &'a Sheet,
    job: &Job,
    seen: &mut Seen,
    height: f64,
    frame: (DVec2, DVec2),
    list: &PartsList,
) -> (Vec<Laid<'a>>, f64) {
    let bounds = seen.bounds(job.parts);
    // As much of the paper as a table may take.
    let across = frame.1 - frame.0 - DVec2::new(12.0, 0.0);
    let room = across - DVec2::Y * (TITLE_H.max(list.height) + 16.0);
    let mut laid = views_of(sheet, job, seen, bounds, height, room);
    if laid.is_empty() {
        return (laid, sheet.scale.unwrap_or(1.0));
    }
    if laid.iter().all(|l| l.table.is_some()) {
        stack(&mut laid, job, height, frame);
        return (laid, sheet.scale.unwrap_or(1.0));
    }
    if job.building.is_some() {
        line_up(&mut laid);
    }
    sizes_of(&mut laid, job, seen, height, list);
    if job.building.is_some() {
        // Row by row, in as many columns as let it be drawn the largest; of
        // those that do as few as there are.
        let most = laid.iter().filter(|l| l.circle.is_none()).count().max(1);
        let mut best = (0.0, false, 1);
        for across in 1..=most {
            let (scale, fits) = arrange(&mut laid, sheet, frame, list, f64::INFINITY, Some(across));
            if (fits, scale * (1.0 - 1e-9)) > (best.1, best.0) {
                best = (scale, fits, across);
            }
        }
        let rows = arrange(&mut laid, sheet, frame, list, f64::INFINITY, Some(best.2));
        let scale = fit::fit(&mut laid, sheet, job, frame, list, rows).unwrap_or(rows.0);
        return (laid, scale);
    }
    let in_rows = rows_and_columns(&mut laid, sheet, frame, list);
    let scale = fit::fit(&mut laid, sheet, job, frame, list, in_rows).unwrap_or(in_rows.0);
    (laid, scale)
}

/// The views of a part in rows and columns about the front one: the scale
/// they have there, and whether there is room for them.
fn rows_and_columns(
    laid: &mut [Laid],
    sheet: &Sheet,
    frame: (DVec2, DVec2),
    list: &PartsList,
) -> (f64, bool) {
    let first = arrange(laid, sheet, frame, list, f64::INFINITY, None);
    // A detail no larger than what it is of tells nothing: the views give it
    // room.
    let cramped = |laid: &[Laid]| {
        laid.iter().any(|l| match l.view.look {
            Look::Detail { of, .. } if l.view.scale.is_none() => laid
                .iter()
                .any(|o| o.view.id == of && l.scale < o.scale * 1.5),
            _ => false,
        })
    };
    let mut now = first;
    for _ in 0..3 {
        if sheet.scale.is_some() || !cramped(laid) {
            return now;
        }
        let less = standard_scale(now.0 * 0.99);
        now = arrange(laid, sheet, frame, list, less, None);
    }
    if cramped(laid) {
        now = arrange(laid, sheet, frame, list, first.0, None);
    }
    now
}

/// A sheet of tables alone: one under another as they were asked for, in as
/// many columns as they take, written smaller where the paper is not enough.
/// The columns before the title block go down past it.
fn stack(laid: &mut [Laid], job: &Job, height: f64, frame: (DVec2, DVec2)) {
    const ABOUT: f64 = 8.0;
    let (lo, hi) = (frame.0 + ABOUT, frame.1 - ABOUT);
    let title = frame.0.y + TITLE_H + 4.0;
    let mut h = height;
    loop {
        // Where each one's upper left corner is.
        let mut at: Vec<DVec2> = Vec::new();
        let (mut left, mut y, mut wide) = (lo.x, hi.y, 0.0f64);
        let mut over = false;
        for l in laid.iter_mut() {
            let room = DVec2::new(hi.x - lo.x, hi.y - title);
            if let Some(table) = l.table_at(job, h, room) {
                l.hi = table.size * 1e-3;
                l.table = Some(table);
            }
            let size = l.size() * 1e3;
            let foot = |right: f64| match right > frame.1.x - TITLE_W - 4.0 {
                true => title,
                false => lo.y,
            };
            if y < hi.y && y - size.y < foot(left + wide.max(size.x)) {
                (left, y, wide) = (left + wide + ABOUT, hi.y, 0.0);
            }
            at.push(DVec2::new(left, y));
            wide = wide.max(size.x);
            over |= left + wide > hi.x + 1e-6;
            y -= size.y + ABOUT;
        }
        if over && h > 1.3 {
            h *= 0.92;
            continue;
        }
        for (l, at) in laid.iter_mut().zip(at) {
            l.scale = l.own_scale().unwrap_or(1.0);
            let half = l.size() * 5e2;
            l.at = l.view.at.unwrap_or(at + DVec2::new(half.x, -half.y));
        }
        return;
    }
}

/// The plans of a building all show as much, so that one lies as another
/// does; and its elevations and sections go from the same foot to the same
/// top.
fn line_up(laid: &mut [Laid]) {
    let over = |l: &Laid| match l.side {
        _ if l.circle.is_some() => None,
        Side::Top if l.is_cut() => Some(true),
        Side::Front | Side::Back | Side::Left | Side::Right => Some(false),
        _ => None,
    };
    for plans in [true, false] {
        let mut lo = DVec2::INFINITY;
        let mut hi = DVec2::NEG_INFINITY;
        for l in laid.iter().filter(|l| over(l) == Some(plans)) {
            lo = lo.min(l.lo);
            hi = hi.max(l.hi);
        }
        for l in laid.iter_mut().filter(|l| over(l) == Some(plans)) {
            (l.lo.y, l.hi.y) = (lo.y, hi.y);
            if plans {
                (l.lo.x, l.hi.x) = (lo.x, hi.x);
            }
        }
    }
}

/// The order a building's views come in: its plans from the lowest up, its
/// elevations, its sections, and what else there is.
fn building_order(laid: &[Laid]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..laid.len())
        .filter(|i| laid[*i].circle.is_none())
        .collect();
    order.sort_by(|a, b| {
        let rank = |l: &Laid| match (l.side, l.is_cut()) {
            _ if l.table.is_some() => 5,
            (Side::Top, true) => 0,
            (Side::Iso, _) => 4,
            (Side::Top | Side::Bottom, _) => 3,
            (_, true) => 2,
            _ => 1,
        };
        let (a, b) = (&laid[*a], &laid[*b]);
        let high = |l: &Laid| l.cut.filter(|_| l.side == Side::Top).unwrap_or(0.0);
        rank(a).cmp(&rank(b)).then(high(a).total_cmp(&high(b)))
    });
    order
}

/// The cell of each view that has one about the front: as it is seen from
/// there, or, when that is not on the sheet, cut there.
fn cells_about(laid: &[Laid], projection: Projection) -> Vec<Option<(i32, i32)>> {
    let mut cells: Vec<Option<(i32, i32)>> = vec![None; laid.len()];
    for cut in [false, true] {
        for (i, l) in laid.iter().enumerate() {
            let side = match l.view.look {
                Look::From(side) if !cut => side,
                Look::Cut { side, .. } if cut => side,
                _ => continue,
            };
            let c = cell(projection, side);
            if c.is_some() && !cells.contains(&c) {
                cells[i] = c;
            }
        }
    }
    cells
}

/// Puts the views where they go at the largest scale they fit at, up to
/// `most`, and says which that is and whether they do. A building's go row by
/// row, so many `across`.
fn arrange(
    laid: &mut [Laid],
    sheet: &Sheet,
    frame: (DVec2, DVec2),
    list: &PartsList,
    most: f64,
    across: Option<usize>,
) -> (f64, bool) {
    // Each view's cell. Those about the front have theirs; what else there is
    // takes the corners they leave, or columns of its own.
    let mut cells = match across {
        None => cells_about(laid, sheet.projection),
        Some(_) => vec![None; laid.len()],
    };
    if let Some(n) = across {
        for (k, i) in building_order(laid).into_iter().enumerate() {
            cells[i] = Some(((k % n) as i32, (k / n) as i32));
        }
    }
    let mut sized: Vec<bool> = cells.iter().map(Option::is_some).collect();
    let others: Vec<usize> = (0..laid.len())
        .filter(|i| cells[*i].is_none() && laid[*i].circle.is_none())
        .collect();
    // The details that have no corner.
    let mut strip: Vec<usize> = Vec::new();
    if sized.contains(&true) {
        let (mut lo, mut hi) = ((0, 0), (0, 0));
        for (c, r) in cells.iter().flatten() {
            lo = (lo.0.min(*c), lo.1.min(*r));
            hi = (hi.0.max(*c), hi.1.max(*r));
        }
        let deep = hi.1 - lo.1 + 1;
        let mut free: Vec<(i32, i32)> = (lo.1..=hi.1)
            .flat_map(|r| (lo.0..=hi.0).map(move |c| (c, r)))
            .filter(|c| !cells.contains(&Some(*c)))
            .collect();
        free.sort_by_key(|(c, r)| c.abs() + r.abs());
        let mut free = free.into_iter();
        let mut more = 0;
        for i in others {
            // What is as large as it is wants the room for it, and so does a
            // section, which is as large as what it is cut through.
            sized[i] = laid[i].table.is_some() || laid[i].is_cut();
            cells[i] = Some(free.next().unwrap_or_else(|| {
                sized[i] = true;
                let at = (hi.0 + 1 + more / deep, lo.1 + more % deep);
                more += 1;
                at
            }));
        }
        for (i, cell) in cells.iter_mut().enumerate() {
            if cell.is_none() {
                *cell = free.next();
                if cell.is_none() {
                    strip.push(i);
                }
            }
        }
    } else {
        // Nothing about a front: side by side, as near square as they go.
        let across = (others.len().max(1) as f64).sqrt().ceil() as i32;
        for (k, i) in others.into_iter().enumerate() {
            cells[i] = Some((k as i32 % across, k as i32 / across));
            sized[i] = true;
        }
        strip.extend((0..laid.len()).filter(|i| cells[*i].is_none()));
    }

    let (x0, x1) = (frame.0.x, frame.1.x);
    let (y0, y1) = (frame.0.y + TITLE_H.max(list.height) + 4.0, frame.1.y);
    let span = |of: fn(&(i32, i32)) -> i32| {
        let all = cells.iter().flatten().map(of);
        let lo = all.clone().min().unwrap_or(0);
        (lo, (all.max().unwrap_or(0) - lo + 1) as usize)
    };
    let ((c0, cols), (r0, rows)) = (span(|c| c.0), span(|c| c.1));
    // The columns and the rows at a scale: the room before the views in it,
    // the most any of them takes, and the room after.
    let grid = |scale: f64| {
        let mut col = vec![[0.0f64; 3]; cols];
        let mut row = vec![[0.0f64; 3]; rows];
        for (i, l) in laid.iter().enumerate().filter(|(i, _)| sized[*i]) {
            let Some((c, r)) = cells[i] else { continue };
            let size = l.size() * 1e3 * l.own_scale().unwrap_or(scale);
            let c = &mut col[(c - c0) as usize];
            *c = [
                c[0].max(l.room.left),
                c[1].max(size.x),
                c[2].max(l.room.right),
            ];
            let r = &mut row[(r - r0) as usize];
            *r = [
                r[0].max(l.room.above),
                r[1].max(size.y),
                r[2].max(l.room.below),
            ];
        }
        (col, row)
    };
    let whole = |g: &[[f64; 3]]| g.iter().flatten().sum::<f64>();
    let fits = |scale: f64| {
        let (col, row) = grid(scale);
        whole(&col) <= x1 - x0 && whole(&row) <= y1 - y0
    };
    let least = SCALES[SCALES.len() - 1];
    let scale = sheet
        .scale
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or_else(|| {
            let mut at = SCALES[0].min(most);
            while !fits(at) && at > least {
                at = standard_scale(at * 0.99);
            }
            at
        });
    let there_is_room = fits(scale);
    let (mut col, mut row) = grid(scale);
    // What is over goes between them, up to a point, and then about them.
    for (g, room) in [(&mut col, x1 - x0), (&mut row, y1 - y0)] {
        let more = (room - whole(g)) / (g.len() as f64 * 2.0);
        let more = more.clamp(0.0, 14.0);
        for v in g.iter_mut() {
            v[0] += more;
            v[2] += more;
        }
    }
    let starts = |g: &[[f64; 3]]| {
        let mut at = 0.0;
        let step = |v: &[f64; 3]| {
            let from = at;
            at += v.iter().sum::<f64>();
            (from, at)
        };
        g.iter().map(step).collect::<Vec<_>>()
    };
    let (xs, ys) = (starts(&col), starts(&row));
    let left = x0 + ((x1 - x0 - whole(&col)) * 0.5).max(0.0);
    let top = y1 - ((y1 - y0 - whole(&row)) * 0.5).max(0.0);
    let bottom = top - whole(&row);

    // Those that set the grid at its cells; for the others, where they go.
    let mut boxes: Vec<Option<(DVec2, DVec2)>> = vec![None; laid.len()];
    for i in 0..laid.len() {
        let Some((c, r)) = cells[i] else { continue };
        let (c, r) = ((c - c0) as usize, (r - r0) as usize);
        if sized[i] {
            laid[i].scale = laid[i].own_scale().unwrap_or(scale);
            laid[i].at = DVec2::new(
                left + xs[c].0 + col[c][0] + col[c][1] * 0.5,
                top - ys[r].0 - row[r][0] - row[r][1] * 0.5,
            );
            continue;
        }
        // A corner goes on to the edge of the paper.
        let lo = DVec2::new(
            if c == 0 { x0 } else { left + xs[c].0 },
            if r + 1 == rows { y0 } else { top - ys[r].1 },
        );
        let hi = DVec2::new(
            if c + 1 == cols { x1 } else { left + xs[c].1 },
            if r == 0 { y1 } else { top - ys[r].0 },
        );
        boxes[i] = Some((lo, hi));
    }
    // Beside the title block.
    let from = DVec2::new(x0, frame.0.y);
    let to = DVec2::new(x1 - TITLE_W * list.columns as f64 - 4.0, bottom.max(y0));
    let each = (to.x - from.x) / strip.len().max(1) as f64;
    for (k, i) in strip.into_iter().enumerate() {
        let lo = from + DVec2::X * each * k as f64;
        boxes[i] = Some((lo, DVec2::new(lo.x + each, to.y)));
    }
    for i in 0..laid.len() {
        let Some((lo, hi)) = boxes[i] else { continue };
        let of = match &laid[i].view.look {
            Look::Detail { of, .. } => laid.iter().find(|l| l.view.id == *of).map(|l| l.scale),
            _ => None,
        };
        let l = &mut laid[i];
        let room = l.room;
        let free = hi - lo - DVec2::new(room.left + room.right, room.above + room.below);
        let model = (l.size() * 1e3).max(DVec2::splat(1e-9));
        let fit = (free / model).min_element().max(1e-9);
        // A detail is drawn larger than what it is of; the others as the
        // rest are, when there is room.
        let want = match of {
            Some(s) => SCALES.iter().rev().copied().find(|v| *v >= s * 1.99),
            None => Some(scale),
        };
        l.scale = l.own_scale().unwrap_or_else(|| {
            want.filter(|w| *w <= fit)
                .unwrap_or_else(|| standard_scale(fit))
        });
        l.at = (lo + hi) * 0.5 + DVec2::new(room.left - room.right, room.below - room.above) * 0.5;
    }
    let about = match across {
        None => cells_about(laid, sheet.projection),
        Some(_) => vec![None; laid.len()],
    };
    by_hand(laid, &about);
    (scale, there_is_room)
}

/// Puts the views that somebody put somewhere there. Those with a cell
/// `about` the front one go with it.
fn by_hand(laid: &mut [Laid], about: &[Option<(i32, i32)>]) {
    let front = laid
        .iter()
        .zip(about)
        .find(|(l, cell)| **cell == Some((0, 0)) && l.view.look == Look::From(Side::Front))
        .and_then(|(l, _)| Some(l.view.at? - l.at));
    for (l, cell) in laid.iter_mut().zip(about) {
        match (l.view.at, front) {
            (Some(at), _) => l.at = at,
            (None, Some(by)) if cell.is_some() => l.at += by,
            _ => {}
        }
    }
}

/// Where a cut is along the axis its side looks along.
fn cut_at(view: &SheetView, side: Side, bounds: (DVec3, DVec3)) -> Option<f64> {
    match (&view.look, side.axis()) {
        (Look::Cut { at, .. }, Some(axis)) => {
            Some(at.unwrap_or((bounds.0[axis] + bounds.1[axis]) * 0.5))
        }
        _ => None,
    }
}

/// What each view shows: the lines, and how far they go.
fn views_of<'a>(
    sheet: &'a Sheet,
    job: &Job,
    seen: &mut Seen,
    bounds: Option<(DVec3, DVec3)>,
    height: f64,
    room: DVec2,
) -> Vec<Laid<'a>> {
    let mut laid: Vec<Laid<'a>> = Vec::new();
    for view in &sheet.views {
        if let Some(kind) = view.look.table() {
            let empty = Table {
                kind,
                heads: vec![Head {
                    words: String::new(),
                    number: false,
                }],
                rows: Vec::new(),
            };
            let said = job.tables.iter().find(|t| t.kind == kind);
            let mut table = table::Laying::of(said.unwrap_or(&empty), &job.labels, height, room);
            if !view.caption.trim().is_empty() {
                table.title = view.caption.trim().into();
            }
            laid.push(Laid {
                view,
                side: Side::Iso,
                cut: None,
                strokes: Arc::new(Strokes {
                    edges: Vec::new(),
                    loops: Vec::new(),
                    lo: DVec2::ZERO,
                    hi: table.size * 1e-3,
                }),
                lo: DVec2::ZERO,
                hi: table.size * 1e-3,
                circle: None,
                sizes: Default::default(),
                chains: None,
                table: Some(table),
                room: Room::default(),
                out: Room::default(),
                scale: 1.0,
                at: DVec2::ZERO,
            });
            continue;
        }
        let (Some(side), Some(bounds)) = (view.look.side(), bounds) else {
            continue;
        };
        let cut = cut_at(view, side, bounds);
        let strokes = seen.strokes(job, side, cut);
        if strokes.lo.is_finite() {
            laid.push(Laid {
                view,
                side,
                cut,
                lo: strokes.lo,
                hi: strokes.hi,
                strokes,
                circle: None,
                sizes: Default::default(),
                chains: None,
                table: None,
                room: Room::default(),
                out: Room::default(),
                scale: 1.0,
                at: DVec2::ZERO,
            });
        }
    }
    // The details, each after what it is of, which may be another.
    loop {
        let next = sheet.views.iter().find_map(|view| {
            let Look::Detail {
                of, centre, radius, ..
            } = &view.look
            else {
                return None;
            };
            if laid.iter().any(|l| l.view.id == view.id) {
                return None;
            }
            let parent = laid.iter().find(|l| l.view.id == *of)?;
            let size = parent.size();
            let (least, most) = Look::DETAIL_RADIUS;
            let r = size.min_element() * radius.clamp(least, most);
            let c = parent.lo + size * centre.clamp(DVec2::ZERO, DVec2::ONE);
            Some(Laid {
                view,
                side: parent.side,
                cut: parent.cut,
                strokes: parent.strokes.clone(),
                lo: c - DVec2::splat(r),
                hi: c + DVec2::splat(r),
                circle: Some((c, r)),
                sizes: Default::default(),
                chains: None,
                table: None,
                room: Room::default(),
                out: Room::default(),
                scale: 1.0,
                at: DVec2::ZERO,
            })
        });
        match next {
            Some(l) => laid.push(l),
            None => return laid,
        }
    }
}

/// What sizes there are to write, each once, on the view that is likeliest to
/// be looked at for it; and the room they want.
fn sizes_of(laid: &mut [Laid], job: &Job, seen: &mut Seen, height: f64, list: &PartsList) {
    let rounds = seen.rounds(job);
    let mut told = sizes::Told::new(rounds.len());
    let mut order: Vec<usize> = (0..laid.len()).collect();
    order.sort_by_key(|i| {
        // The front and the right view say how large it is, before the top.
        let rank = match laid[*i].side {
            Side::Front => 0,
            Side::Right => 1,
            Side::Left => 2,
            Side::Back => 3,
            Side::Top => 4,
            Side::Bottom => 5,
            Side::Iso => 6,
        };
        (laid[*i].circle.is_some(), laid[*i].is_cut(), rank)
    });
    for i in order {
        let l = &mut laid[i];
        let named = l.is_cut() || !name_of(l, job).is_empty();
        let sized = l.circle.is_none() && l.side != Side::Iso;
        if let (Some(b), true) = (job.building, sized) {
            let chains = building::Chains::of(l, b, job);
            l.room = chains.room(height);
            l.out = chains.out(height);
            l.chains = Some(chains);
        } else if sized {
            let behind = l.cut.map(|at| l.side.basis().0.dot(DVec3::splat(at)));
            l.sizes = sizes::Sizes::of(l, behind, &rounds, job, &mut told);
            l.room = l.sizes.room(height);
            l.out = l.sizes.out(height);
        } else if l.table.is_some() {
            l.room = Room {
                left: 4.0,
                right: 4.0,
                below: 6.0,
                above: 6.0,
            };
        } else {
            l.room = Room {
                left: 5.0,
                right: 5.0,
                below: 10.0,
                above: 6.0,
            };
        }
        if named && sized {
            l.room.below += TEXT + 4.0;
        }
    }
    if let (Some(i), true) = (numbered(laid), list.shown > 1) {
        laid[i].room.above += balloon_rows(list.shown) as f64 * BALLOON * 2.9;
    }
}

/// How far what is drawn goes: a detail as far as its circle, on the paper.
#[derive(Clone, Copy)]
struct Clip(Option<(DVec2, f64)>);

impl Clip {
    /// The part of a line that is drawn.
    fn part(self, a: DVec2, b: DVec2) -> Option<(DVec2, DVec2)> {
        match self.0 {
            // What only just reaches into the circle would be a dot on its rim.
            Some((c, r)) => within(a, b, c, r).filter(|(a, b)| a.distance(*b) > 0.1),
            None => Some((a, b)),
        }
    }
}

/// A view's lines, the hidden first, so the visible ones lie over them; and
/// what is cut, filled. The lines of the signs a building's plan has are
/// told.
fn draw_lines(
    pen: &mut Pen,
    layers: &Layers,
    l: &Laid,
    at: &Placed,
    job: &Job,
) -> Vec<(DVec2, DVec2)> {
    let clip = Clip(l.circle.map(|(c, r)| (at.to_paper(c), r * 1e3 * at.scale)));
    let shown = |a: DVec2, b: DVec2| clip.part(a, b);
    let walls = |part: &usize| {
        let of = job.building.map(|b| b.element(*part));
        of == Some(Element::Wall)
    };
    let on = |l: &Vec<DVec2>| l.iter().map(|p| at.to_paper(*p)).collect();
    let cut: Vec<(usize, Vec<Vec<DVec2>>)> = l
        .strokes
        .loops
        .iter()
        .map(|(part, loops)| (*part, loops.iter().map(on).collect()))
        .collect();
    for (part, loops) in &cut {
        let layered = job
            .building
            .is_some_and(|b| building::draw_layers(pen, layers, clip, b, l, at, (*part, loops)));
        if layered {
            continue;
        }
        // Parts beside each other are told apart by their hatching; walls
        // are one.
        let (angle, gap) = match part % 4 {
            _ if walls(part) => (45.0, 1.5),
            0 => (45.0, 2.5),
            1 => (135.0, 2.5),
            2 => (45.0, 1.6),
            _ => (135.0, 1.6),
        };
        // Bars and glass are too thin to be filled.
        let glazed = job.building.map(|b| b.element(*part)) == Some(Element::Glazing);
        if glazed {
            continue;
        }
        for (a, b) in hatch(loops, gap, f64::to_radians(angle)) {
            if let Some((a, b)) = shown(a, b) {
                pen.line(layers.hatch, a, b);
            }
        }
    }
    for hidden in [true, false] {
        if hidden && !l.view.hidden {
            continue;
        }
        let layer = match job.building {
            _ if hidden => layers.hidden,
            // Of a building what is cut stands out, not what is behind it.
            Some(_) if l.cut.is_some() => layers.beyond,
            Some(_) => layers.sign,
            None => layers.visible,
        };
        for e in l.strokes.edges.iter().filter(|e| e.hidden == hidden) {
            if let (
                HlrCurve::Arc {
                    centre,
                    radius,
                    start,
                    sweep,
                },
                None,
            ) = (&e.curve, clip.0)
            {
                let c = at.to_paper((*centre).into());
                pen.arc(layer, c, radius * 1e3 * at.scale, *start, *sweep);
                continue;
            }
            for (a, b) in chords(e) {
                if let Some((a, b)) = shown(at.to_paper(a), at.to_paper(b)) {
                    pen.line(layer, a, b);
                }
            }
        }
    }
    let own = cut.iter().filter(|(part, _)| !walls(part));
    for l in own.flat_map(|(_, loops)| loops) {
        for k in 0..l.len() {
            if let Some((a, b)) = shown(l[k], l[(k + 1) % l.len()]) {
                pen.line(layers.cut, a, b);
            }
        }
    }
    let joined = l.strokes.loops.iter().filter(|(part, _)| walls(part));
    let joined: Vec<&Vec<Vec<DVec2>>> = joined.map(|(_, loops)| loops).collect();
    for (a, b) in building::outline_of(&joined) {
        if let Some((a, b)) = shown(at.to_paper(a), at.to_paper(b)) {
            pen.line(layers.cut, a, b);
        }
    }
    let signs = match (job.building, l.cut) {
        (Some(b), Some(cut)) if l.side == Side::Top => {
            building::draw_signs(pen, layers, clip, b, cut, at, job)
        }
        _ => Vec::new(),
    };
    if let Some((c, r)) = clip.0 {
        pen.circle(layers.dim, c, r);
    }
    signs
}

/// Which view the line of a section is drawn on, if it has a letter to be
/// found by: one that sees the cut from its edge.
fn line_on(laid: &[Laid], l: &Laid, building: bool) -> Option<usize> {
    let Look::Cut { letter, .. } = &l.view.look else {
        return None;
    };
    let axis = l.side.axis().filter(|_| !letter.trim().is_empty())?;
    let on = match axis {
        0 => [Side::Front, Side::Top, Side::Back, Side::Bottom],
        1 => [Side::Top, Side::Right, Side::Left, Side::Bottom],
        _ => [Side::Front, Side::Right, Side::Left, Side::Back],
    };
    let whole = |s: &Side| {
        laid.iter()
            .position(|o| o.side == *s && !o.is_cut() && o.circle.is_none())
    };
    // On a building's plan, when it has one.
    let plan = laid.iter().position(|o| {
        let plain = matches!(&o.view.look, Look::Cut { letter, .. }
            if letter.trim().is_empty());
        let whole = o.side == Side::Top && o.circle.is_none();
        building && axis != 2 && plain && whole
    });
    plan.or_else(|| on.iter().find_map(whole))
}

/// Where the cuts go and what the details are of, marked with their letters
/// on the other views.
fn marks(
    pen: &mut Pen,
    layers: &Layers,
    ground: &mut Ground,
    laid: &[Laid],
    placed: &[Placed],
    building: bool,
) {
    let half = DVec2::splat(TEXT * 0.6);
    let letter_at = |pen: &mut Pen, ground: &mut Ground, letter: &str, at: DVec2| {
        let base = at - DVec2::new(0.0, TEXT * 0.5);
        pen.text(layers.text, base, TEXT, letter.trim(), TextAlign::Center);
        ground.take(at - half, at + half);
    };
    for l in laid {
        match &l.view.look {
            Look::Cut { letter, .. } if !letter.trim().is_empty() => {
                let (Some(axis), Some(at)) = (l.side.axis(), l.cut) else {
                    continue;
                };
                let Some(o) = line_on(laid, l, building) else {
                    continue;
                };
                let (side, seen) = (laid[o].side, &placed[o]);
                let mut p = DVec3::ZERO;
                p[axis] = at;
                let c = seen.see(p);
                let look = side.project(-l.side.basis().0);
                // Across the view and a little past it each side.
                let k = usize::from(look.x.abs() > 0.5);
                let out = laid[o].out;
                let past = [[out.left, out.right], [out.below, out.above]][k];
                let (mut a, mut b) = (c, c);
                a[k] = seen.lo[k] - past[0] - 5.0;
                b[k] = seen.hi[k] + past[1] + 5.0;
                // Through a building's plan the line would be over its sizes.
                if !building {
                    pen.chain(layers.centre, a, b);
                    ground.lines.push((a, b));
                }
                let inward = (b - a).normalize_or_zero();
                for (e, inward) in [(a, inward), (b, -inward)] {
                    let tip = e + look * 7.0;
                    ground.take(
                        e.min(tip).min(e + inward * 5.0) - DVec2::splat(0.5),
                        e.max(tip).max(e + inward * 5.0) + DVec2::splat(0.5),
                    );
                    pen.line(layers.cut, e, e + inward * 5.0);
                    pen.line(layers.dim, e, e + look * 7.0);
                    pen.arrow(layers.dim, e + look * 7.0, look);
                    letter_at(pen, ground, letter, e + look * 9.5);
                }
            }
            Look::Detail { of, letter, .. } => {
                let Some(o) = placed.iter().find(|o| o.id == *of) else {
                    continue;
                };
                let Some((c, r)) = l.circle else { continue };
                let (c, r) = (o.to_paper(c), r * 1e3 * o.scale);
                pen.circle(layers.dim, c, r);
                let out = DVec2::from_angle(std::f64::consts::FRAC_PI_4);
                letter_at(pen, ground, letter, c + out * (r + 3.0));
            }
            _ => {}
        }
    }
}

/// What a view is called: what was written, or what it is.
fn name_of(l: &Laid, job: &Job) -> String {
    let words = &job.labels;
    match (&l.view.look, job.building) {
        // It has it over it.
        (Look::Table(_), _) => String::new(),
        _ if !l.view.caption.trim().is_empty() => l.view.caption.trim().to_string(),
        (Look::Cut { letter, .. }, _) if !letter.trim().is_empty() => {
            words.section.replace("{a}", letter.trim())
        }
        (
            Look::Cut {
                side: Side::Top, ..
            },
            b,
        ) => match b.zip(l.cut).and_then(|(b, at)| b.storey_of(at)) {
            Some(s) => words.storey_plan.replace("{storey}", &s.name),
            None => words.plan.clone(),
        },
        (Look::Detail { letter, .. }, _) => words.detail.replace("{a}", letter.trim()),
        (Look::From(side), Some(_)) => match side {
            Side::Front => words.elevations[0].clone(),
            Side::Right => words.elevations[1].clone(),
            Side::Left => words.elevations[2].clone(),
            Side::Back => words.elevations[3].clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// What a view is called, under it, with its scale when that is its own.
fn caption(
    pen: &mut Pen,
    layers: &Layers,
    ground: &mut Ground,
    job: &Job,
    l: &Laid,
    at: &Placed,
    scale: f64,
) {
    if let Some(table) = &l.table {
        table.draw(pen, layers, DVec2::new(at.lo.x, at.hi.y));
        return;
    }
    let name = name_of(l, job);
    let detail = matches!(l.view.look, Look::Detail { .. });
    let own = detail || (l.scale - scale).abs() > scale * 1e-6;
    let text = match (name.is_empty(), own) {
        (false, true) => format!("{name} ({})", scale_label(l.scale)),
        (false, false) => name,
        (true, true) => format!("({})", scale_label(l.scale)),
        (true, false) => return,
    };
    let mut base = DVec2::new(
        (at.lo.x + at.hi.x) * 0.5,
        at.lo.y - l.out.below - TEXT - 3.0,
    );
    let wide = DVec2::X * pen::width(&text, TEXT) * 0.5;
    let about = |base: DVec2| (base - wide, base + wide + DVec2::Y * TEXT);
    // Under the letter of a section, when one is where it would be.
    let lies_over = |base: DVec2| {
        let (lo, hi) = about(base);
        ground.cost(lo, hi) >= 100.0
    };
    let down = (0..=4).map(|k| base - DVec2::Y * 2.0 * f64::from(k));
    if let Some(free) = down.into_iter().find(|b| !lies_over(*b)) {
        base = free;
    }
    pen.text(layers.text, base, TEXT, &text, TextAlign::Center);
    let (lo, hi) = about(base);
    ground.take(lo, hi);
}

/// How far out a part's number is in its circle, in millimetres of paper.
const BALLOON: f64 = 2.75;

/// Which view the parts are numbered on: the first that shows them whole.
fn numbered(laid: &[Laid]) -> Option<usize> {
    let whole = |l: &Laid| l.circle.is_none() && l.table.is_none();
    laid.iter()
        .position(|l| whole(l) && !l.is_cut())
        .or_else(|| laid.iter().position(whole))
}

/// How many rows the numbers of `n` parts take over a view.
fn balloon_rows(n: usize) -> usize {
    n.div_ceil(14)
}

/// The parts' numbers in the list, in circles over a view, each with a line
/// to the first of its parts.
fn balloons(
    pen: &mut Pen,
    layers: &Layers,
    ground: &mut Ground,
    job: &Job,
    laid: &[Laid],
    placed: &[Placed],
    shown: usize,
) {
    let Some(i) = numbered(laid).filter(|_| shown > 1) else {
        return;
    };
    let (l, at) = (&laid[i], &placed[i]);
    let mut marks: Vec<(DVec2, usize)> = Vec::new();
    for part in job.parts {
        let Some(row) = part.row.filter(|r| *r < shown) else {
            continue;
        };
        if marks.iter().any(|(_, r)| *r == row) {
            continue;
        }
        let b = part.mesh.bounds();
        let middle = ((b.min + b.max) * 0.5).as_dvec3();
        marks.push((at.see(part.place.transform_point3(middle)), row));
    }
    if marks.is_empty() {
        return;
    }
    // From left to right as the parts are, so no line crosses another.
    marks.sort_by(|a, b| a.0.x.total_cmp(&b.0.x).then(b.0.y.total_cmp(&a.0.y)));
    let step = BALLOON * 2.9;
    let rows = balloon_rows(marks.len());
    let level = at.hi.y + l.room.above - rows as f64 * step + BALLOON;
    let each = marks.len().div_ceil(rows) as f64;
    let wide = ((at.hi.x - at.lo.x) / each).clamp(step, step * 2.5);
    let start = (at.lo.x + at.hi.x) * 0.5 - wide * (each - 1.0) * 0.5;
    for (k, (target, row)) in marks.into_iter().enumerate() {
        let up = k % rows;
        let c = DVec2::new(
            start + wide * ((k / rows) as f64 + up as f64 / rows as f64),
            level + up as f64 * step,
        );
        let way = (target - c).normalize_or(DVec2::NEG_Y);
        pen.line(layers.dim, c + way * BALLOON, target);
        // A dot where it is on the part, an arrow being for an edge.
        pen.circle(layers.dim, target, 0.4);
        pen.circle(layers.dim, c, BALLOON);
        pen.text(
            layers.text,
            c - DVec2::new(0.0, SMALL * 0.5),
            SMALL,
            &(row + 1).to_string(),
            TextAlign::Center,
        );
        ground.take(c - BALLOON, c + BALLOON);
    }
}

/// The parts list over the title block, in as many columns as it needs.
struct PartsList {
    /// How many rows are shown, and how many are not.
    shown: usize,
    left: usize,
    columns: usize,
    /// How high it goes over the frame's foot.
    height: f64,
    /// Each column, with how many rows it has.
    boxes: Vec<(DVec2, DVec2, usize)>,
}

impl PartsList {
    fn of(rows: &[PartRow], frame: (DVec2, DVec2)) -> PartsList {
        let mut list = PartsList {
            shown: 0,
            left: 0,
            columns: 1,
            height: 0.0,
            boxes: Vec::new(),
        };
        let need = rows.len();
        if need == 0 {
            return list;
        }
        let size = frame.1 - frame.0;
        let most = ((size.x / TITLE_W) as usize).max(1);
        // How many parts a column holds when the list goes `tall` rows over
        // the title block; the ones beside it start at the frame's foot.
        let holds = |tall: usize, column: usize| {
            let foot = if column == 0 { TITLE_H } else { 0.0 };
            ((TITLE_H - foot) / ROW_H + 1e-9) as usize + tall - 1
        };
        // Another column is begun when the list would take more than a third
        // of the page, and it ends at two thirds.
        let rows_to = |share: f64| (((size.y * share) - TITLE_H) / ROW_H).max(3.0) as usize;
        let (third, end) = (rows_to(1.0 / 3.0), rows_to(2.0 / 3.0));
        let (mut tall, mut columns) = ((need + 1).min(third), 1);
        let all = |tall: usize, columns: usize| (0..columns).map(|c| holds(tall, c)).sum::<usize>();
        while all(tall, columns) < need {
            if columns < most {
                columns += 1;
            } else if tall < end {
                tall += 1;
            } else {
                break;
            }
        }
        let room = all(tall, columns);
        list.columns = columns;
        list.height = TITLE_H + tall as f64 * ROW_H;
        list.shown = if room < need { room - 1 } else { need };
        list.left = need - list.shown;
        let mut rest = list.shown + usize::from(list.left > 0);
        for c in 0..columns {
            let n = holds(tall, c).min(rest);
            rest -= n;
            let foot = frame.0.y + if c == 0 { TITLE_H } else { 0.0 };
            let right = frame.1.x - TITLE_W * c as f64;
            list.boxes.push((
                DVec2::new(right - TITLE_W, foot),
                DVec2::new(right, foot + (n + 1) as f64 * ROW_H),
                n,
            ));
        }
        list
    }

    /// Its heading is at the foot and the parts are numbered upward, as ISO
    /// 7573 has it.
    fn draw(&self, pen: &mut Pen, layers: &Layers, words: &Labels, rows: &[PartRow]) {
        const COLS: [f64; 5] = [0.0, 15.0, 110.0, 128.0, TITLE_W];
        let mut from = 0;
        for (lo, hi, n) in &self.boxes {
            pen.rect(layers.border, *lo, *hi);
            for x in &COLS[1..4] {
                let x = lo.x + x;
                pen.line(layers.border, DVec2::new(x, lo.y), DVec2::new(x, hi.y));
            }
            for k in 0..=*n {
                let y = lo.y + k as f64 * ROW_H;
                if k > 0 {
                    pen.line(layers.text, DVec2::new(lo.x, y), DVec2::new(hi.x, y));
                }
                let number = from + k;
                let cells = if k == 0 {
                    [&words.item, &words.part, &words.quantity, &words.material].map(String::clone)
                } else if let Some(p) = rows.get(number - 1).filter(|_| number <= self.shown) {
                    [
                        number.to_string(),
                        p.name.clone(),
                        p.count.to_string(),
                        p.material.clone(),
                    ]
                } else {
                    let more = words.more.replace("{n}", &self.left.to_string());
                    [String::new(), more, String::new(), String::new()]
                };
                for (i, value) in cells.iter().enumerate() {
                    pen.text_in(
                        layers.text,
                        DVec2::new(lo.x + COLS[i] + 1.5, y + (ROW_H - SMALL) * 0.5),
                        SMALL,
                        value,
                        TextAlign::Left,
                        COLS[i + 1] - COLS[i] - 3.0,
                    );
                }
            }
            from += n;
        }
    }
}

/// The title block, at the frame's bottom right.
fn title_block(
    pen: &mut Pen,
    layers: &Layers,
    sheet: &Sheet,
    job: &Job,
    scale: Option<f64>,
    frame: (DVec2, DVec2),
) {
    let (x1, y0) = (frame.1.x, frame.0.y);
    let x = x1 - TITLE_W;
    let (foot, top, split) = (y0 + 12.0, y0 + TITLE_H, x + 110.0);
    let b = &sheet.block;
    let l = &job.labels;
    let p = DVec2::new;
    pen.rect(layers.border, p(x, y0), p(x1, top));
    let mut lines = vec![
        (p(x, foot), p(x1, foot)),
        (p(split, foot), p(split, top)),
        (p(split, y0 + 24.0), p(x1, y0 + 24.0)),
    ];
    lines.extend([52.0, 68.0, 120.0].map(|at| (p(x + at, y0), p(x + at, foot))));
    for (a, b) in lines {
        pen.line(layers.border, a, b);
    }
    // A heading in the corner of its box, and what it says under it.
    let mut field = |from: DVec2, wide: f64, label: &str, value: &str, big: f64| {
        let at = from + p(1.5, -3.2);
        pen.text(layers.text, at, 2.0, label, TextAlign::Left);
        let at = from + p(3.0, -5.0 - big);
        pen.text_in(layers.text, at, big, value, TextAlign::Left, wide - 4.0);
    };
    field(p(x, top), 110.0, &l.title, &b.title, 5.0);
    // Nothing but tables is drawn to no scale.
    let drawn_to = scale.map_or("-".into(), scale_label);
    let unit = format!("{drawn_to}   ({} {})", l.unit, job.unit);
    field(p(split, top), 70.0, &l.scale, &unit, TEXT);
    let projection = match sheet.projection {
        Projection::First => &l.first_angle,
        Projection::Third => &l.third_angle,
    };
    field(p(split, y0 + 24.0), 45.0, &l.projection, projection, TEXT);
    field(p(x, foot), 52.0, &l.number, &b.number, TEXT);
    field(p(x + 52.0, foot), 16.0, &l.revision, &b.revision, TEXT);
    field(p(x + 68.0, foot), 52.0, &l.material, &b.material, TEXT);
    let drawn = format!("{}  {}", b.author, b.date);
    field(p(x + 120.0, foot), 60.0, &l.drawn, drawn.trim(), TEXT);
    let general = b.general.trim();
    let at = p(x + 3.0, y0 + 14.5);
    pen.text_in(layers.text, at, SMALL, general, TextAlign::Left, 104.0);
    let at = p(x1 - 14.0, y0 + 18.0);
    projection_symbol(pen, layers.text, at, sheet.projection);
}

/// ISO 128-30's projection symbol: a truncated cone seen from its side and
/// from its end, the side view where the method puts it.
fn projection_symbol(pen: &mut Pen, layer: LayerId, centre: DVec2, projection: Projection) {
    let (big, small, long) = (4.0, 2.0, 7.0);
    let side = if projection == Projection::Third {
        -6.0
    } else {
        6.0
    };
    // The cone from its side, narrow end to the left in either method; only
    // where the end view goes tells them apart.
    let p = |u: f64, v: f64| centre + DVec2::new(side + u, v);
    let cone = [
        p(long * 0.5, big),
        p(long * 0.5, -big),
        p(-long * 0.5, -small),
        p(-long * 0.5, small),
    ];
    pen.path(layer, &cone, true);
    for r in [big, small] {
        pen.circle(layer, centre - DVec2::X * side, r);
    }
}

/// The `items`, `drawn` and `lost` of a [`Page`].
#[derive(Default)]
struct Written {
    items: Vec<(u32, DVec2, DVec2)>,
    drawn: Vec<(u32, std::ops::Range<usize>)>,
    lost: Vec<u32>,
}

/// What is written on the sheet beyond what the parts tell of themselves.
fn write_items(
    pen: &mut Pen,
    layers: &Layers,
    sheet: &Sheet,
    job: &Job,
    seen: &mut Seen,
    placed: &[Placed],
) -> Written {
    let mut out = Written::default();
    for item in &sheet.items {
        let view = placed.iter().find(|p| p.id == item.view);
        if item.view != 0 && view.is_none() {
            continue;
        }
        // Where what it is about is by now, and whether that is still there.
        let about: &[Anchor] = match &item.item {
            Item::Size { points, .. } => points,
            Item::Note { to, .. } | Item::Frame { to, .. } => to.as_slice(),
            Item::Finish { to, .. } | Item::Datum { to, .. } => std::slice::from_ref(to),
        };
        let (points, sure) = resolve(about, job, seen);
        let tip = view.and_then(|v| Some(v.see(*points.first()?)));
        pen.begin();
        match &item.item {
            Item::Size {
                kind,
                offset,
                text,
                tolerance,
                ..
            } => {
                let Some(view) = view else { continue };
                if points.len() >= kind.points() {
                    let say = |value| size_words(job, *kind, value, text, tolerance.as_ref());
                    write_size(pen, layers, job, view, *kind, &points, *offset, say);
                }
            }
            Item::Note { text, .. } => {
                write_note(pen, layers, text, item.at, tip);
            }
            Item::Finish { ra, how, .. } => {
                let Some(tip) = tip else { continue };
                let foot = tip + item.at;
                if item.at.length() > 1.0 {
                    pen.leader(layers.dim, foot, tip);
                    pen.line(layers.dim, foot - DVec2::X * 2.0, foot + DVec2::X * 2.0);
                }
                let s = format!("{ra:.3}");
                let s = s.trim_end_matches('0').trim_end_matches('.');
                pen.finish(layers.dim, foot, *how, &format!("Ra {s}"));
            }
            Item::Frame {
                what,
                tolerance,
                round,
                condition,
                datums,
                ..
            } => {
                let at = tip.unwrap_or(DVec2::ZERO) + item.at;
                let v = format!("{:.4}", tolerance / job.metres_per_unit);
                let v = v.trim_end_matches('0').trim_end_matches('.');
                let words = format!("{}{v}", if *round { "Ø" } else { "" });
                let size = pen.frame(layers.dim, at, *what, &words, *condition, datums);
                if let Some(tip) = tip {
                    // From the end of the frame that is nearer.
                    let middle = at.y + size.y * 0.5;
                    let (end, way) = if tip.x > at.x + size.x * 0.5 {
                        (DVec2::new(at.x + size.x, middle), 1.0)
                    } else {
                        (DVec2::new(at.x, middle), -1.0)
                    };
                    let knee = end + DVec2::X * way * 3.0;
                    pen.line(layers.dim, end, knee);
                    pen.leader(layers.dim, knee, tip);
                }
            }
            Item::Datum { letter, .. } => {
                let Some(tip) = tip else { continue };
                let by = if item.at.length() > 1.0 {
                    item.at
                } else {
                    DVec2::NEG_Y * 8.0
                };
                pen.datum(layers.dim, tip, tip + by, letter.trim());
            }
        }
        if !sure {
            pen.redden();
            out.lost.push(item.id);
        }
        if let Some((lo, hi)) = pen.extent() {
            out.items.push((item.id, lo, hi));
            out.drawn.push((item.id, pen.drawn()));
        }
    }
    out
}

/// Words, with a line to what they are about: from a level end beside them.
fn write_note(pen: &mut Pen, layers: &Layers, text: &str, by: DVec2, tip: Option<DVec2>) {
    let h = pen.height;
    let mut from = tip.unwrap_or(DVec2::ZERO) + by;
    if let Some(tip) = tip {
        let wide = text.lines().map(|l| pen::width(l, h)).fold(0.0, f64::max);
        let left = by.x < 0.0;
        let knee = from + DVec2::new(0.0, h * 0.5);
        let end = knee + DVec2::X * if left { -1.5 } else { 1.5 };
        pen.leader(layers.dim, knee, tip);
        pen.line(layers.dim, knee, end);
        from.x = if left {
            end.x - wide - 0.8
        } else {
            end.x + 0.8
        };
    }
    for (k, l) in text.lines().enumerate() {
        let at = from - DVec2::new(0.0, k as f64 * h * 1.7);
        pen.text(layers.text, at, h, l, TextAlign::Left);
    }
}

/// A size's words: its number, or what is to stand for it, and its tolerance.
fn size_words(
    job: &Job,
    kind: SizeKind,
    value: f64,
    text: &str,
    tolerance: Option<&Tolerance>,
) -> Words {
    let say = |v: f64| {
        if kind == SizeKind::Angle {
            let s = format!("{:.2}", v.to_degrees());
            format!("{}°", s.trim_end_matches('0').trim_end_matches('.'))
        } else {
            job.length(v)
        }
    };
    let sign = match kind {
        SizeKind::Diameter => "Ø",
        SizeKind::Radius => "R",
        _ => "",
    };
    let signed = |v: f64| match say(v.abs()) {
        s if s.trim_end_matches('°') == "0" => s,
        s if v < 0.0 => format!("-{s}"),
        s => format!("+{s}"),
    };
    let mut number = format!("{sign}{}", say(value));
    let mut stack = None;
    match tolerance {
        None => {}
        Some(Tolerance::Symmetric(t)) => number += &format!(" ±{}", say(*t)),
        Some(Tolerance::Deviation { upper, lower }) => {
            stack = Some((signed(*upper), signed(*lower)));
        }
        Some(Tolerance::Limits { upper, lower }) => {
            number = sign.to_string();
            stack = Some((say(*upper), say(*lower)));
        }
        Some(Tolerance::Fit(fit)) => number += &format!(" {}", fit.trim()),
    }
    let main = if text.trim().is_empty() {
        number
    } else {
        text.trim().replace("<>", &number)
    };
    Words { main, stack }
}

/// One size somebody put on a view.
#[allow(clippy::too_many_arguments)]
fn write_size(
    pen: &mut Pen,
    layers: &Layers,
    job: &Job,
    view: &Placed,
    kind: SizeKind,
    p: &[DVec3],
    offset: DVec2,
    say: impl Fn(f64) -> Words,
) {
    let on: Vec<DVec2> = p.iter().map(|p| view.see(*p)).collect();
    let page: Vec<DVec2> = p.iter().map(|p| view.side.project(*p)).collect();
    let factor = 1.0 / (1e3 * view.scale * job.metres_per_unit);
    let d = page[1] - page[0];
    match kind {
        SizeKind::Horizontal | SizeKind::Vertical | SizeKind::Aligned => {
            let value = match kind {
                SizeKind::Horizontal => d.x.abs(),
                SizeKind::Vertical => d.y.abs(),
                // Seen at an angle, a length is still as long as it is.
                _ if view.side == Side::Iso => p[0].distance(p[1]),
                _ => d.length(),
            };
            let along = match kind {
                SizeKind::Horizontal => DVec2::X,
                SizeKind::Vertical => DVec2::Y,
                _ => (on[1] - on[0]).normalize_or(DVec2::X),
            };
            let across = along.perp();
            let middle = (on[0] + on[1]) * 0.5;
            // Past both of what it is between, from the farther of them.
            let by = offset.dot(across);
            let far = on
                .iter()
                .map(|p| (*p - middle).dot(across) * by.signum())
                .fold(0.0, f64::max);
            let level = middle + across * (by.signum() * far + by) + along * offset.dot(along);
            let words = say(value);
            pen.length(layers.dim, kind, on[0], on[1], level, &words, factor);
        }
        SizeKind::Diameter | SizeKind::Radius => {
            let radius = p[0].distance(p[1]);
            let across = if kind == SizeKind::Diameter { 2.0 } else { 1.0 };
            let r = radius * 1e3 * view.scale;
            let words = say(radius * across);
            pen.round(layers.dim, kind, on[0], r, on[0] + offset, &words, factor);
        }
        SizeKind::Angle => {
            if let [a, b, c, d, ..] = page[..] {
                write_lines_angle(pen, layers, view, [a, b, c, d], offset, say);
                return;
            }
            let (u, v) = (page[1] - page[0], page[2] - page[0]);
            if u.length() < 1e-12 || v.length() < 1e-12 {
                return;
            }
            let words = say(u.angle_to(v).abs());
            pen.angle(layers.dim, on[0], on[1], on[2], on[0] + offset, &words);
        }
    }
}

/// The angle between the line of the first two points of a view's page and
/// that of the others: of the four there are where they cross, the one it is
/// written in, `offset` millimetres from there.
fn write_lines_angle(
    pen: &mut Pen,
    layers: &Layers,
    view: &Placed,
    [a, b, c, d]: [DVec2; 4],
    offset: DVec2,
    say: impl Fn(f64) -> Words,
) {
    let (u, v) = ((b - a).normalize_or_zero(), (d - c).normalize_or_zero());
    let turn = u.perp_dot(v);
    if turn.abs() < 1e-6 {
        return;
    }
    let corner = a + u * ((c - a).perp_dot(v) / turn);
    // Along each of them toward where it is written.
    let u = u * (offset.perp_dot(v) / turn).signum();
    let v = v * (u.perp_dot(offset) / u.perp_dot(v)).signum();
    let out = |way: DVec2, p: DVec2, q: DVec2| {
        let far = (p - corner).dot(way).max((q - corner).dot(way));
        view.to_paper(corner + way * far.max(2e-3 / view.scale))
    };
    let at = view.to_paper(corner);
    let words = say(u.angle_to(v).abs());
    let (one, other) = (out(u, a, b), out(v, c, d));
    pen.angle(layers.dim, at, one, other, at + offset, &words);
}

/// A sheet metal plate's blank as a drawing to cut it by: the outline and
/// the holes on a CUT layer, each bend's line on a BEND layer, dashed, and
/// beside it which way, how far and round what radius it is bent — in the
/// plate's own plane, a metre a metre, its sizes written in `unit`.
pub fn flat_pattern(p: &kreate_mesh::mech::Plate, metres_per_unit: f64, unit: &str) -> Drawing {
    let (cut, bends) = kreate_mesh::mech::plate_flat_pattern(p);
    let mut d = Drawing::new();
    let layer = |d: &mut Drawing, name: &str, colour: u8, linetype: &str| {
        let id = d.add_layer(name);
        if let Some(l) = d.layers.iter_mut().find(|l| l.id == id) {
            l.color = ColorRef::Index(colour);
            l.linetype = linetype.into();
        }
        id
    };
    let cut_layer = layer(&mut d, "CUT", 7, "CONTINUOUS");
    let bend_layer = layer(&mut d, "BEND", 1, "DASHED");
    let note_layer = layer(&mut d, "NOTE", 3, "CONTINUOUS");
    let v = |q: kreate_math::Vec2| DVec2::new(f64::from(q.x), f64::from(q.y));
    d.current_layer = cut_layer;
    for [a, b] in cut {
        d.add_curve(Curve2D::Line { a: v(a), b: v(b) });
    }
    let size = |m: f64| {
        let s = format!("{:.2}", m / metres_per_unit);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let height = (f64::from(p.thickness) * 2.0).max(0.002);
    for b in bends {
        let (a, e) = (v(b.a), v(b.b));
        d.current_layer = bend_layer;
        d.add_curve(Curve2D::Line { a, b: e });
        let along = (e - a).normalize_or(DVec2::X);
        let turn = along.y.atan2(along.x);
        // Readable from the bottom or the right.
        let turn = if turn.abs() > std::f64::consts::FRAC_PI_2 + 1e-9 {
            turn + std::f64::consts::PI
        } else {
            turn
        };
        d.current_layer = note_layer;
        d.add(EntityKind::Text(Text {
            at: (a + e) * 0.5 + along.perp() * height * 0.6,
            height,
            rotation: turn,
            content: format!(
                "{} {:.0}° R{} {}",
                if b.angle < 0.0 { "DOWN" } else { "UP" },
                f64::from(b.angle.abs()).to_degrees(),
                size(f64::from(b.radius)),
                unit
            ),
            align: TextAlign::Center,
            font: String::new(),
        }));
    }
    d.current_layer = LayerId(0);
    d
}
