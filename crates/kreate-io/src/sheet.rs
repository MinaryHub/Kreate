//! A drawing sheet: the parts drawn on paper as a workshop wants them — the
//! three views a projection method places, an isometric view, the overall
//! sizes, a border, a title block and a parts list — at a standard scale.
//! See design/2d-drafting.md §9.
//!
//! Composed afresh from the parts as they stand, every time it is asked
//! for, so a sheet is never behind its model. What it makes is a
//! [`Drawing`] in paper space — a millimetre of paper a millimetre of the
//! drawing — which the DXF writer ([`crate::dxf_write`]) and the PDF writer
//! ([`crate::pdf`]) both take, and which the drafting mode can open.
//!
//! The sizes are written as numbers of the model (a 40 mm part drawn at
//! 1:2 is 20 mm on paper and says 40), drawn out as lines and text rather
//! than as the drawing's own dimensions, which would measure the paper.
//!
//! The paper and its margins are ISO 5457's (A4 to A0, 20 mm on the left
//! for binding, 10 elsewhere); the scales ISO 5455's; the projections ISO
//! 128-30's first angle (Europe) and third angle (Korea's KS B 0001, the
//! Americas, Japan).

use kreate_geom2d::{Curve2D, DVec2};
use kreate_math::{DAffine3, DVec3};
use kreate_mesh::MeshData;
use kreate_scene::drawing::{ColorRef, Drawing, EntityKind, LayerId, Lineweight, Text, TextAlign};

use crate::drawing::{Line2, View};

/// A sheet of the ISO A series.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Paper {
    A4,
    #[default]
    A3,
    A2,
    A1,
    A0,
}

impl Paper {
    pub const ALL: [Paper; 5] = [Paper::A4, Paper::A3, Paper::A2, Paper::A1, Paper::A0];

    pub fn name(self) -> &'static str {
        match self {
            Paper::A4 => "A4",
            Paper::A3 => "A3",
            Paper::A2 => "A2",
            Paper::A1 => "A1",
            Paper::A0 => "A0",
        }
    }

    /// Width and height upright, in millimetres.
    pub fn size_mm(self) -> (f64, f64) {
        match self {
            Paper::A4 => (210.0, 297.0),
            Paper::A3 => (297.0, 420.0),
            Paper::A2 => (420.0, 594.0),
            Paper::A1 => (594.0, 841.0),
            Paper::A0 => (841.0, 1189.0),
        }
    }
}

/// Where the views go about the front: ISO 128-30.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Projection {
    /// The top view below the front, the view from the right on its left.
    First,
    /// The top view above the front, the view from the right on its right:
    /// KS B 0001's.
    #[default]
    Third,
}

/// One line of the parts list.
#[derive(Clone, Debug, PartialEq)]
pub struct PartRow {
    pub name: String,
    pub count: u32,
    pub material: String,
}

/// The title block's and the parts list's headings, in the reader's
/// language.
#[derive(Clone, Debug, PartialEq)]
pub struct Labels {
    pub title: String,
    pub number: String,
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
    /// What a section view is called: "SECTION A-A".
    pub section: String,
}

impl Default for Labels {
    fn default() -> Self {
        let s = |t: &str| t.to_string();
        Labels {
            title: s("TITLE"),
            number: s("DWG NO."),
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
            section: s("SECTION A-A"),
        }
    }
}

/// Magnified circular detail view extracted from a region of the Front view.
#[derive(Clone, Debug, PartialEq)]
pub struct DetailSpec {
    /// Normalised `[u, v]` centre inside the Front view bounding box (`0..1`).
    pub center_norm: [f64; 2],
    /// Circle radius as a fraction of the Front view's smaller dimension (`0.08..0.45`).
    pub radius_norm: f64,
    /// Magnification multiplier relative to the sheet scale (e.g. `2.0` -> `2:1`).
    pub scale_factor: f64,
    /// Callout letter (e.g. `"A"` -> `"DETAIL A (2:1)"`).
    pub label: String,
}

impl Default for DetailSpec {
    fn default() -> Self {
        Self {
            center_norm: [0.5, 0.5],
            radius_norm: 0.22,
            scale_factor: 2.0,
            label: "A".into(),
        }
    }
}

/// What the sheet is to be.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetSpec {
    pub paper: Paper,
    pub landscape: bool,
    /// Paper length over model length (`0.5` is 1:2); `None` picks the
    /// largest standard scale the views fit at.
    pub scale: Option<f64>,
    pub projection: Projection,
    /// An isometric view beside the three.
    pub iso: bool,
    /// A section beside the three, in the isometric view's place: the
    /// parts cut through their middle front to back, the cut hatched, its
    /// line marked A–A on the top view.
    pub section: bool,
    /// Optional magnified circular Detail View extracted from the Front view.
    pub detail: Option<DetailSpec>,
    pub title: String,
    pub number: String,
    pub material: String,
    pub author: String,
    pub date: String,
    /// The unit sizes are written in: metres to one, and its symbol.
    pub metres_per_unit: f64,
    pub unit: String,
    pub parts: Vec<PartRow>,
    pub labels: Labels,
}

impl Default for SheetSpec {
    fn default() -> Self {
        SheetSpec {
            paper: Paper::A3,
            landscape: true,
            scale: None,
            projection: Projection::Third,
            iso: true,
            section: false,
            detail: None,
            title: String::new(),
            number: String::new(),
            material: String::new(),
            author: String::new(),
            date: String::new(),
            metres_per_unit: 1e-3,
            unit: "mm".into(),
            parts: Vec::new(),
            labels: Labels::default(),
        }
    }
}

/// A composed sheet: the drawing in paper space (metres of paper), its
/// size, and the scale it was drawn at.
#[derive(Clone, Debug)]
pub struct Sheet {
    pub drawing: Drawing,
    /// Each view drawn and the box it takes on the paper, in millimetres:
    /// its lowest corner and its highest.
    pub views: Vec<(View, DVec2, DVec2)>,
    pub width_mm: f64,
    pub height_mm: f64,
    pub scale: f64,
}

/// ISO 5455's scales, largest first.
pub const SCALES: [f64; 16] = [
    50.0, 20.0, 10.0, 5.0, 2.0, 1.0, 0.5, 0.2, 0.1, 0.05, 0.02, 0.01, 0.005, 0.002, 0.001, 0.0005,
];

/// A scale as a drawing writes it: `1:2`, `5:1`, `1:1`.
pub fn scale_label(scale: f64) -> String {
    let trim = |v: f64| {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    if scale >= 1.0 {
        format!("{}:1", trim(scale))
    } else {
        format!("1:{}", trim(1.0 / scale))
    }
}

/// The largest standard scale not above `fit`; the smallest there is when
/// none is.
pub fn standard_scale(fit: f64) -> f64 {
    SCALES
        .iter()
        .copied()
        .find(|s| *s <= fit * (1.0 + 1e-9))
        .unwrap_or(SCALES[SCALES.len() - 1])
}

// Paper measures, in millimetres.
const MARGIN_LEFT: f64 = 20.0;
const MARGIN: f64 = 10.0;
const TITLE_W: f64 = 180.0;
const TITLE_H: f64 = 36.0;
const ROW_H: f64 = 7.0;
/// The most parts the list shows before it says how many more.
const MAX_ROWS: usize = 12;
/// Room about each view for its sizes.
const PAD: f64 = 16.0;
const TEXT: f64 = 3.5;
const SMALL: f64 = 2.5;

/// A view to place: which, its lines, their bounds, and its cell.
type Placed<'a> = (View, &'a [Line2], DVec2, DVec2, (usize, usize));

/// The most round things one view is given marks and sizes for, and the
/// most places across or up it is given dimensions to: a sheet is to be
/// read, and a plate of two hundred holes dimensioned each way is not.
const MAX_ROUNDS: usize = 40;
const MAX_PLACES: usize = 3;

/// A round edge of a part, in the world: the rim of a hole, of a boss or of
/// a shaft's end.
struct Round {
    centre: DVec3,
    /// Square to its plane, of length one.
    axis: DVec3,
    radius: f64,
}

/// The round edges of the parts: closed runs of sharp or open edges, eight
/// or more, lying in a plane at one distance from their middle. From the
/// meshes, which is what a sheet is made from — so a hole is found whether
/// a feature, a boolean or an import made it.
fn round_edges(parts: &[(&MeshData, DAffine3)]) -> Vec<Round> {
    use std::collections::BTreeMap;
    let mut out: Vec<Round> = Vec::new();
    for (mesh, place) in parts {
        // Points that are one point, one number: a mesh built from pieces
        // repeats them.
        let mut ids: BTreeMap<[i64; 3], u32> = BTreeMap::new();
        let mut points: Vec<DVec3> = Vec::new();
        let welded: Vec<u32> = mesh
            .positions()
            .iter()
            .map(|p| {
                let w = place.transform_point3(p.as_dvec3());
                let key = [w.x, w.y, w.z].map(|c| (c * 1e6).round() as i64);
                *ids.entry(key).or_insert_with(|| {
                    points.push(w);
                    points.len() as u32 - 1
                })
            })
            .collect();
        // Each edge with the faces on it, by their normals.
        let mut edges: BTreeMap<(u32, u32), Vec<DVec3>> = BTreeMap::new();
        for f in 0..mesh.num_faces() {
            let ring: Vec<u32> = mesh
                .face_verts(f)
                .iter()
                .map(|v| welded[*v as usize])
                .collect();
            let mut normal = DVec3::ZERO;
            for i in 0..ring.len() {
                let (a, b) = (
                    points[ring[i] as usize],
                    points[ring[(i + 1) % ring.len()] as usize],
                );
                normal += a.cross(b);
            }
            let normal = normal.normalize_or_zero();
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                if a != b {
                    edges.entry((a.min(b), a.max(b))).or_default().push(normal);
                }
            }
        }
        // Sharp, or open: a rim's edges are; a cylinder's own facets, of
        // eight sides or more, are not.
        let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for ((a, b), normals) in &edges {
            let sharp = match normals.as_slice() {
                [_] => true,
                [n, m] => n.dot(*m) < 0.5,
                _ => false,
            };
            if sharp {
                next.entry(*a).or_default().push(*b);
                next.entry(*b).or_default().push(*a);
            }
        }
        // Closed runs through points with just two such edges.
        let mut used: std::collections::BTreeSet<u32> = Default::default();
        for (&start, ways) in &next {
            if ways.len() != 2 || used.contains(&start) {
                continue;
            }
            let mut ring = vec![start];
            let (mut before, mut at) = (start, ways[0]);
            let closed = loop {
                if at == start {
                    break true;
                }
                let Some(w) = next.get(&at).filter(|w| w.len() == 2) else {
                    break false;
                };
                if ring.len() > points.len() {
                    break false;
                }
                ring.push(at);
                let on = if w[0] == before { w[1] } else { w[0] };
                before = at;
                at = on;
            };
            used.extend(ring.iter().copied());
            if !closed || ring.len() < 8 {
                continue;
            }
            let centre =
                ring.iter().map(|v| points[*v as usize]).sum::<DVec3>() / ring.len() as f64;
            let radii: Vec<f64> = ring
                .iter()
                .map(|v| points[*v as usize].distance(centre))
                .collect();
            let radius = radii.iter().sum::<f64>() / radii.len() as f64;
            let (least, most) = radii.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), r| {
                (lo.min(*r), hi.max(*r))
            });
            if radius < 1e-6 || most - least > radius * 0.02 {
                continue;
            }
            let mut axis = DVec3::ZERO;
            for i in 0..ring.len() {
                let (a, b) = (
                    points[ring[i] as usize] - centre,
                    points[ring[(i + 1) % ring.len()] as usize] - centre,
                );
                axis += a.cross(b);
            }
            let axis = axis.normalize_or_zero();
            let flat = ring
                .iter()
                .all(|v| (points[*v as usize] - centre).dot(axis).abs() <= radius * 0.02);
            if axis == DVec3::ZERO || !flat {
                continue;
            }
            out.push(Round {
                centre,
                axis,
                radius,
            });
        }
    }
    out
}

struct Layers {
    border: LayerId,
    visible: LayerId,
    hidden: LayerId,
    dim: LayerId,
    text: LayerId,
}

/// The parts cut by the plane square to Y at `y`, each closed loop of the
/// cut as the front view draws it.
fn section_loops_front(parts: &[(&MeshData, DAffine3)], y: f64) -> Vec<Vec<[f64; 2]>> {
    let mut out = Vec::new();
    for (mesh, place) in parts {
        let to_local = place.inverse();
        let point = to_local.transform_point3(DVec3::new(0.0, y, 0.0));
        // A normal goes through the transpose of the inverse.
        let normal = place
            .matrix3
            .transpose()
            .mul_vec3(DVec3::Y)
            .normalize_or_zero();
        for l in kreate_mesh::section::section_loops(mesh, point.as_vec3(), normal.as_vec3()) {
            let loop2: Vec<[f64; 2]> = l
                .iter()
                .map(|p| View::Front.project(place.transform_point3(p.as_dvec3())))
                .collect();
            if loop2.len() >= 3 {
                out.push(loop2);
            }
        }
    }
    out
}

/// Hatching for the region `loops` bound — even-odd, so a hole is left
/// clear — as lines at 45°, `gap` apart.
fn hatch(loops: &[Vec<DVec2>], gap: f64) -> Vec<(DVec2, DVec2)> {
    // Turned so the hatch runs level: rows across at every `gap`.
    let (c, s) = (
        std::f64::consts::FRAC_1_SQRT_2,
        std::f64::consts::FRAC_1_SQRT_2,
    );
    let turn = |p: DVec2| DVec2::new(p.x * c + p.y * s, -p.x * s + p.y * c);
    let back = |p: DVec2| DVec2::new(p.x * c - p.y * s, p.x * s + p.y * c);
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

/// Returns the OCCT `(view_dir, right_dir)` basis matching [`View::project`].
fn view_basis(v: View) -> ([f64; 3], [f64; 3]) {
    match v {
        View::Top => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        View::Front => ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0]),
        View::Right => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        View::Iso => {
            let t = DVec3::new(1.0, -1.0, 1.0).normalize();
            let r = DVec3::Z.cross(t).normalize();
            ([t.x, t.y, t.z], [r.x, r.y, r.z])
        }
    }
}

/// Flattens an OCCT HLR edge list into bounding-box / clipping line segments,
/// while preserving the exact `HlrEdge` vector for native arc emission.
fn hlr_to_lines(edges: &[kreate_occt::HlrEdge]) -> Vec<Line2> {
    let mut out = Vec::with_capacity(edges.len() * 2);
    for e in edges {
        match &e.curve {
            kreate_occt::HlrCurve::Line { a, b } => out.push(Line2 {
                a: *a,
                b: *b,
                hidden: e.hidden,
            }),
            kreate_occt::HlrCurve::Arc {
                centre,
                radius,
                start,
                sweep,
            } => {
                let segs =
                    ((sweep.abs() / (std::f64::consts::PI / 16.0)).ceil() as usize).clamp(4, 64);
                let mut prev = [
                    centre[0] + radius * start.cos(),
                    centre[1] + radius * start.sin(),
                ];
                for k in 1..=segs {
                    let ang = start + sweep * (k as f64 / segs as f64);
                    let cur = [
                        centre[0] + radius * ang.cos(),
                        centre[1] + radius * ang.sin(),
                    ];
                    out.push(Line2 {
                        a: prev,
                        b: cur,
                        hidden: e.hidden,
                    });
                    prev = cur;
                }
            }
            kreate_occt::HlrCurve::Polyline(pts) => {
                for w in pts.windows(2) {
                    out.push(Line2 {
                        a: w[0],
                        b: w[1],
                        hidden: e.hidden,
                    });
                }
            }
        }
    }
    out
}

/// The sheet of `parts` (meshes placed in the world) as `spec` asks.
pub fn compose(parts: &[(&MeshData, DAffine3)], spec: &SheetSpec) -> Sheet {
    compose_with_exact(parts, None, spec)
}

/// Like [`compose`], but when `exact_compound` is provided (and compiled with
/// `--features occt`), projects true analytical HLR arcs and lines from the
/// OpenCASCADE B-rep assembly so circular holes/fillets draw as smooth arcs
/// with exact multi-part hidden-line occlusion.
pub fn compose_with_exact(
    parts: &[(&MeshData, DAffine3)],
    exact_compound: Option<&kreate_occt::Shape>,
    spec: &SheetSpec,
) -> Sheet {
    let (mut w, mut h) = spec.paper.size_mm();
    if spec.landscape {
        std::mem::swap(&mut w, &mut h);
    }
    let mut d = Drawing::new();
    let layer = |d: &mut Drawing, name: &str, colour: u8, linetype: &str, weight: f32| {
        let id = d.add_layer(name);
        if let Some(l) = d.layers.iter_mut().find(|l| l.id == id) {
            l.color = ColorRef::Index(colour);
            l.linetype = linetype.into();
            l.lineweight = Lineweight::Mm(weight);
        }
        id
    };
    let layers = Layers {
        border: layer(&mut d, "BORDER", 7, "CONTINUOUS", 0.7),
        visible: layer(&mut d, "VISIBLE", 7, "CONTINUOUS", 0.5),
        hidden: layer(&mut d, "HIDDEN", 8, "DASHED", 0.25),
        dim: layer(&mut d, "DIM", 7, "CONTINUOUS", 0.18),
        text: layer(&mut d, "TEXT", 7, "CONTINUOUS", 0.25),
    };
    let mut pen = Pen { d: &mut d };

    // The frame, and the band at its foot for the title block and the list.
    let (x0, y0, x1, y1) = (MARGIN_LEFT, MARGIN, w - MARGIN, h - MARGIN);
    pen.rect(layers.border, [x0, y0], [x1, y1]);
    let rows = spec.parts.len().min(MAX_ROWS) + usize::from(spec.parts.len() > MAX_ROWS);
    let list_h = if spec.parts.is_empty() {
        0.0
    } else {
        (rows + 1) as f64 * ROW_H
    };

    // The section, when asked for: where the cut is, and the cut itself
    // as the front view sees it. It takes the isometric view's corner.
    let cut_y = {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for (mesh, place) in parts {
            for p in mesh.positions() {
                let y = place.transform_point3(p.as_dvec3()).y;
                lo = lo.min(y);
                hi = hi.max(y);
            }
        }
        (lo + hi) * 0.5
    };
    let section: Vec<Vec<[f64; 2]>> = if spec.section && cut_y.is_finite() {
        section_loops_front(parts, cut_y)
    } else {
        Vec::new()
    };
    let show_iso = spec.iso && section.is_empty();
    // Exact OCCT HLR curves per view when an exact compound solid is available.
    let mut exact_hlr_by_view: Vec<(View, Vec<kreate_occt::HlrEdge>)> = Vec::new();
    if let Some(solid) = exact_compound {
        for v in [View::Front, View::Top, View::Right]
            .into_iter()
            .chain(show_iso.then_some(View::Iso))
        {
            let (vd, rd) = view_basis(v);
            if let Some(edges) = solid.project_hlr(vd, rd) {
                if !edges.is_empty() {
                    exact_hlr_by_view.push((v, edges));
                }
            }
        }
    }
    // The views, each in model metres on its page — sharing one world BVH when
    // falling back to mesh projection.
    let prepared = if exact_hlr_by_view.is_empty() {
        crate::drawing::PreparedDrawing::new(parts)
    } else {
        None
    };
    let mut views: Vec<(View, Vec<Line2>)> = [View::Front, View::Top, View::Right]
        .into_iter()
        .chain(show_iso.then_some(View::Iso))
        .map(|v| {
            let lines = if let Some((_, edges)) = exact_hlr_by_view.iter().find(|(ev, _)| *ev == v)
            {
                hlr_to_lines(edges)
            } else {
                prepared
                    .as_ref()
                    .map(|p| p.project(v, 30f64.to_radians()))
                    .unwrap_or_default()
            };
            (v, lines)
        })
        .collect();
    views.retain(|(_, lines)| !lines.is_empty());
    let bounds = |lines: &[Line2]| {
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = DVec2::splat(f64::NEG_INFINITY);
        for l in lines {
            for p in [l.a, l.b] {
                lo = lo.min(DVec2::from(p));
                hi = hi.max(DVec2::from(p));
            }
        }
        (lo, hi)
    };
    // Where each view sits: column and row, row 0 at the top of the page.
    let cell = |v: View| match (spec.projection, v) {
        (Projection::Third, View::Top) => (0, 0),
        (Projection::Third, View::Iso) => (1, 0),
        (Projection::Third, View::Front) => (0, 1),
        (Projection::Third, View::Right) => (1, 1),
        (Projection::First, View::Right) => (0, 0),
        (Projection::First, View::Front) => (1, 0),
        (Projection::First, View::Iso) => (0, 1),
        (Projection::First, View::Top) => (1, 1),
    };
    let mut col_w = [0.0f64; 2];
    let mut row_h = [0.0f64; 2];
    // The three views set the grid and the scale; the isometric view goes
    // in the corner they leave, at their scale if it fits there and at a
    // smaller one if not, so it never shrinks them.
    let iso = views
        .iter()
        .position(|(v, _)| *v == View::Iso)
        .map(|i| views.remove(i));
    let placed: Vec<Placed<'_>> = views
        .iter()
        .map(|(v, lines)| {
            let (lo, hi) = bounds(lines);
            let c = cell(*v);
            col_w[c.0] = col_w[c.0].max(hi.x - lo.x);
            row_h[c.1] = row_h[c.1].max(hi.y - lo.y);
            (*v, lines.as_slice(), lo, hi, c)
        })
        .collect();
    let cols = col_w.iter().filter(|w| **w > 0.0).count().max(1) as f64;
    let rows_n = row_h.iter().filter(|h| **h > 0.0).count().max(1) as f64;
    // The room for views: the frame less the band, in millimetres.
    let band = TITLE_H + list_h + 4.0;
    let (area_w, area_h) = (x1 - x0, y1 - y0 - band);
    let model_w: f64 = col_w.iter().sum::<f64>() * 1e3;
    let model_h: f64 = row_h.iter().sum::<f64>() * 1e3;
    let fit = ((area_w - cols * 2.0 * PAD) / model_w.max(1e-9))
        .min((area_h - rows_n * 2.0 * PAD) / model_h.max(1e-9));
    let scale = spec
        .scale
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or_else(|| standard_scale(fit.max(1e-9)));
    // Each cell's size on paper, and the grid centred in the room.
    let cw = col_w.map(|w| {
        if w > 0.0 {
            w * 1e3 * scale + 2.0 * PAD
        } else {
            0.0
        }
    });
    let ch = row_h.map(|h| {
        if h > 0.0 {
            h * 1e3 * scale + 2.0 * PAD
        } else {
            0.0
        }
    });
    let grid_w = cw[0] + cw[1];
    let grid_h = ch[0] + ch[1];
    let left = x0 + ((area_w - grid_w) * 0.5).max(0.0);
    let top = y1 - ((area_h - grid_h) * 0.5).max(0.0);
    let mut boxes = Vec::new();
    let rounds = round_edges(parts);
    let length = |metres: f64| {
        let v = metres / spec.metres_per_unit;
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let mut front_detail_src: Option<(DVec2, DVec2, DVec2, &[Line2])> = None;
    for (v, lines, lo, hi, (c, r)) in placed.iter().copied() {
        let size = (hi - lo) * 1e3 * scale;
        let cell_x = left + if c == 0 { 0.0 } else { cw[0] };
        let cell_top = top - if r == 0 { 0.0 } else { ch[0] };
        // Centred in its cell: a column's views share their width, a row's
        // their height, so the centring keeps them in line.
        let col_size = if c == 0 { cw[0] } else { cw[1] };
        let row_size = if r == 0 { ch[0] } else { ch[1] };
        let origin = DVec2::new(
            cell_x + (col_size - size.x) * 0.5,
            cell_top - row_size + (row_size - size.y) * 0.5,
        );
        let to_paper = |p: [f64; 2]| origin + (DVec2::from(p) - lo) * 1e3 * scale;
        boxes.push((v, origin, origin + size));
        if v == View::Front {
            front_detail_src = Some((origin, size, lo, lines));
        }
        // Hidden first, so the visible lines lie over them.
        if let Some((_, exact_edges)) = exact_hlr_by_view.iter().find(|(ev, _)| *ev == v) {
            for hidden in [true, false] {
                let layer = if hidden {
                    layers.hidden
                } else {
                    layers.visible
                };
                for edge in exact_edges.iter().filter(|e| e.hidden == hidden) {
                    match &edge.curve {
                        kreate_occt::HlrCurve::Line { a, b } => {
                            pen.line(layer, to_paper(*a), to_paper(*b));
                        }
                        kreate_occt::HlrCurve::Arc {
                            centre,
                            radius,
                            start,
                            sweep,
                        } => {
                            let c_mm = to_paper(*centre);
                            let r_mm = *radius * 1e3 * scale;
                            if (sweep.abs() - std::f64::consts::TAU).abs() < 1e-4 {
                                pen.circle(layer, c_mm, r_mm);
                            } else {
                                pen.arc(layer, c_mm, r_mm, *start, *sweep);
                            }
                        }
                        kreate_occt::HlrCurve::Polyline(pts) => {
                            for w in pts.windows(2) {
                                pen.line(layer, to_paper(w[0]), to_paper(w[1]));
                            }
                        }
                    }
                }
            }
        } else {
            for hidden in [true, false] {
                for l in lines.iter().filter(|l| l.hidden == hidden) {
                    let layer = if hidden {
                        layers.hidden
                    } else {
                        layers.visible
                    };
                    pen.line(layer, to_paper(l.a), to_paper(l.b));
                }
            }
        }
        // The cutting line, on the top view: a chain line across at the cut,
        // a little past the part each side, with A at each end and arrows
        // looking the way the section is seen.
        if v == View::Top && !section.is_empty() {
            let y = to_paper([lo.x, cut_y]).y;
            let (a, b) = (
                DVec2::new(origin.x - 6.0, y),
                DVec2::new(origin.x + size.x + 6.0, y),
            );
            let mut x = a.x;
            let mut long = true;
            while x < b.x {
                let step = if long { 8.0 } else { 1.5 };
                if long {
                    pen.line(
                        layers.dim,
                        DVec2::new(x, y),
                        DVec2::new((x + step).min(b.x), y),
                    );
                }
                x += step + 1.5;
                long = !long;
            }
            for end in [a, b] {
                pen.arrow(layers.dim, end + DVec2::new(0.0, 4.0), DVec2::new(0.0, 1.0));
                pen.line(layers.dim, end, end + DVec2::new(0.0, 4.0));
                pen.text(
                    layers.text,
                    end + DVec2::new(0.0, 6.0),
                    TEXT,
                    "A",
                    TextAlign::Center,
                );
            }
        }
        // The overall sizes: the front's width and height, the right
        // view's depth.
        let _ = r;
        let (bl, tr) = (origin, origin + size);
        match v {
            View::Front => {
                pen.dim_h(
                    layers.dim,
                    bl,
                    DVec2::new(tr.x, bl.y),
                    -10.0,
                    &length(hi.x - lo.x),
                );
                pen.dim_v(
                    layers.dim,
                    bl,
                    DVec2::new(bl.x, tr.y),
                    -10.0,
                    &length(hi.y - lo.y),
                );
            }
            View::Right => {
                pen.dim_h(
                    layers.dim,
                    bl,
                    DVec2::new(tr.x, bl.y),
                    -10.0,
                    &length(hi.x - lo.x),
                );
            }
            _ => {}
        }
        // What is round and seen end on in this view — a hole, a boss, a
        // shaft: its centre marked, its diameter written once for all of
        // that size, and where it is from the view's lower left corner.
        let mut seen: Vec<(DVec2, f64)> = Vec::new();
        for round in &rounds {
            // End on: its axis is the way this view looks.
            let along = DVec2::from(v.project(round.axis));
            if along.length() > 0.02 {
                continue;
            }
            let at = DVec2::from(v.project(round.centre));
            if !seen
                .iter()
                .any(|(c, r)| c.distance(at) < 1e-5 && (r - round.radius).abs() < 1e-5)
            {
                seen.push((at, round.radius));
            }
        }
        seen.truncate(MAX_ROUNDS);
        let mut sizes: Vec<f64> = Vec::new();
        for (at, radius) in &seen {
            let centre = to_paper((*at).into());
            let r = radius * 1e3 * scale;
            let reach = r + 2.0;
            pen.line(
                layers.dim,
                centre - DVec2::X * reach,
                centre + DVec2::X * reach,
            );
            pen.line(
                layers.dim,
                centre - DVec2::Y * reach,
                centre + DVec2::Y * reach,
            );
            if sizes.iter().any(|s| (s - radius).abs() < 1e-5) {
                continue;
            }
            sizes.push(*radius);
            let count = seen
                .iter()
                .filter(|(_, other)| (other - radius).abs() < 1e-5)
                .count();
            let diameter = format!("Ø{}", length(radius * 2.0));
            let note = if count > 1 {
                format!("{count}x {diameter}")
            } else {
                diameter
            };
            // A leader up and to the right from the rim, its note at the end.
            let out = DVec2::new(
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            );
            let (from, to) = (centre + out * r, centre + out * (r + 5.0));
            pen.line(layers.dim, from, to);
            pen.arrow(layers.dim, from, -out);
            pen.text(
                layers.dim,
                to + DVec2::new(1.0, 0.0),
                SMALL,
                &note,
                TextAlign::Left,
            );
        }
        // Where they are: each distinct place across, and each up, from the
        // corner — the nearest innermost. Not for what fills the view, a
        // shaft seen end on, which is where the view is.
        let fills = |at: DVec2, radius: f64| {
            let mid = (lo + hi) * 0.5;
            at.distance(mid) < 1e-5 && radius * 2.0 >= (hi.x - lo.x).min(hi.y - lo.y) * 0.98
        };
        let mut across: Vec<f64> = Vec::new();
        let mut up: Vec<f64> = Vec::new();
        for (at, radius) in seen.iter().filter(|(at, r)| !fills(*at, *r)) {
            let _ = radius;
            if !across.iter().any(|x| (x - at.x).abs() < 1e-5) {
                across.push(at.x);
            }
            if !up.iter().any(|y| (y - at.y).abs() < 1e-5) {
                up.push(at.y);
            }
        }
        across.sort_by(f64::total_cmp);
        up.sort_by(f64::total_cmp);
        for (i, x) in across.iter().take(MAX_PLACES).enumerate() {
            let to = to_paper([*x, hi.y]);
            pen.dim_h(
                layers.dim,
                DVec2::new(bl.x, tr.y),
                DVec2::new(to.x, tr.y),
                4.0 + 4.5 * i as f64,
                &length(x - lo.x),
            );
        }
        for (i, y) in up.iter().take(MAX_PLACES).enumerate() {
            let to = to_paper([hi.x, *y]);
            pen.dim_v(
                layers.dim,
                DVec2::new(tr.x, bl.y),
                DVec2::new(tr.x, to.y),
                4.0 + 4.5 * i as f64,
                &length(y - lo.y),
            );
        }
        // Cylinder axis centerlines when seen side-on: pair coaxial rims of
        // matching radius whose axis projects nearly in the view plane.
        let mut drawn_axes: Vec<(DVec2, DVec2)> = Vec::new();
        for i in 0..rounds.len() {
            let ri = &rounds[i];
            let along_i = DVec2::from(v.project(ri.axis));
            if along_i.length() < 0.95 {
                continue;
            }
            for rj in rounds.iter().skip(i + 1) {
                if (ri.radius - rj.radius).abs() > 1e-4 {
                    continue;
                }
                if ri.axis.dot(rj.axis).abs() < 0.99 {
                    continue;
                }
                let diff = rj.centre - ri.centre;
                let axial = diff.dot(ri.axis);
                if axial.abs() < 1e-5 {
                    continue;
                }
                let radial = (diff - ri.axis * axial).length();
                if radial > 1e-4 {
                    continue;
                }
                let pa = to_paper(v.project(ri.centre));
                let pb = to_paper(v.project(rj.centre));
                let span = pb - pa;
                let slen = span.length();
                if slen < 1.0 {
                    continue;
                }
                let dup = drawn_axes.iter().any(|(a, b)| {
                    (a.distance(pa) < 0.5 && b.distance(pb) < 0.5)
                        || (a.distance(pb) < 0.5 && b.distance(pa) < 0.5)
                });
                if dup {
                    continue;
                }
                drawn_axes.push((pa, pb));
                let dir = span / slen;
                pen.centerline(layers.dim, pa - dir * 2.5, pb + dir * 2.5);
                if drawn_axes.len() >= MAX_ROUNDS {
                    break;
                }
            }
            if drawn_axes.len() >= MAX_ROUNDS {
                break;
            }
        }
        // Part callout balloons on the Front view for multi-part assemblies:
        // numbered circles matching the Parts List with leader arrows to each
        // part's projected center.
        if v == View::Front && parts.len() > 1 && !spec.parts.is_empty() {
            let balloon_r = 2.75;
            let count = parts.len().min(spec.parts.len()).min(12);
            let step_x = (size.x / count.max(1) as f64).max(balloon_r * 2.6);
            let start_x = origin.x + (size.x - step_x * (count.saturating_sub(1)) as f64) * 0.5;
            let balloon_y = tr.y + 8.0;
            for (idx, (mesh, place)) in parts.iter().take(count).enumerate() {
                let b = mesh.bounds();
                let mid_world = place.transform_point3(((b.min + b.max) * 0.5).as_dvec3());
                let target = to_paper(v.project(mid_world));
                let bc = DVec2::new(start_x + idx as f64 * step_x, balloon_y);
                let to_target = (target - bc).normalize_or_zero();
                if to_target != DVec2::ZERO {
                    let rim = bc + to_target * balloon_r;
                    pen.line(layers.dim, rim, target);
                    pen.arrow(layers.dim, target, to_target);
                }
                pen.circle(layers.dim, bc, balloon_r);
                pen.text(
                    layers.text,
                    bc - DVec2::new(0.0, SMALL * 0.45),
                    SMALL,
                    &(idx + 1).to_string(),
                    TextAlign::Center,
                );
            }
        }
    }
    // The section, in the corner the grid leaves: the cut outline, hatched
    // at 45°, at the views' scale where it fits.
    if !section.is_empty() {
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = DVec2::splat(f64::NEG_INFINITY);
        for p in section.iter().flatten() {
            lo = lo.min(DVec2::from(*p));
            hi = hi.max(DVec2::from(*p));
        }
        let model = (hi - lo) * 1e3;
        let (rx, ry) = match spec.projection {
            Projection::Third => ([left + cw[0], x1], [top - ch[0], y1]),
            Projection::First => ([x0, left + cw[0]], [y0 + band, top - ch[0]]),
        };
        let room = DVec2::new(rx[1] - rx[0], ry[1] - ry[0]) - DVec2::splat(2.0 * PAD + 8.0);
        let fits = (room.x / model.x.max(1e-9)).min(room.y / model.y.max(1e-9));
        let s = if fits >= scale {
            scale
        } else {
            standard_scale(fits.max(1e-9))
        };
        let size = model * s;
        let origin = DVec2::new(
            (rx[0] + rx[1] - size.x) * 0.5,
            (ry[0] + ry[1] - size.y) * 0.5 + 4.0,
        );
        let place = |p: [f64; 2]| origin + (DVec2::from(p) - lo) * 1e3 * s;
        let paper: Vec<Vec<DVec2>> = section
            .iter()
            .map(|l| l.iter().map(|p| place(*p)).collect())
            .collect();
        for l in &paper {
            for k in 0..l.len() {
                pen.line(layers.visible, l[k], l[(k + 1) % l.len()]);
            }
        }
        for (a, b) in hatch(&paper, 2.5) {
            pen.line(layers.dim, a, b);
        }
        let mut caption = spec.labels.section.clone();
        if s != scale {
            caption = format!("{caption} ({})", scale_label(s));
        }
        pen.text(
            layers.text,
            DVec2::new(origin.x + size.x * 0.5, origin.y - 7.0),
            TEXT,
            &caption,
            TextAlign::Center,
        );
    }
    if let Some((_, lines)) = &iso {
        let (lo, hi) = bounds(lines);
        let model = (hi - lo) * 1e3;
        // The corner the grid leaves: beside the top view, toward the
        // frame's edge.
        let (rx, ry) = match spec.projection {
            Projection::Third => ([left + cw[0], x1], [top - ch[0], y1]),
            Projection::First => ([x0, left + cw[0]], [y0 + band, top - ch[0]]),
        };
        let room = DVec2::new(rx[1] - rx[0], ry[1] - ry[0]) - DVec2::splat(2.0 * PAD);
        let fits = (room.x / model.x.max(1e-9)).min(room.y / model.y.max(1e-9));
        let iso_scale = if fits >= scale {
            scale
        } else {
            standard_scale(fits.max(1e-9))
        };
        let size = model * iso_scale;
        let origin = DVec2::new(
            (rx[0] + rx[1] - size.x) * 0.5,
            (ry[0] + ry[1] - size.y) * 0.5,
        );
        boxes.push((View::Iso, origin, origin + size));
        // Its visible lines only, as an isometric view is drawn.
        for l in lines.iter().filter(|l| !l.hidden) {
            pen.line(
                layers.visible,
                origin + (DVec2::from(l.a) - lo) * 1e3 * iso_scale,
                origin + (DVec2::from(l.b) - lo) * 1e3 * iso_scale,
            );
        }
        if iso_scale != scale {
            pen.text(
                layers.text,
                DVec2::new(origin.x + size.x * 0.5, origin.y - 6.0),
                TEXT,
                &format!("({})", scale_label(iso_scale)),
                TextAlign::Center,
            );
        }
    }

    // Magnified circular Detail View (ISO 128-34): draws a callout circle + letter
    // on the Front view and places the scaled, circle-clipped detail in the open
    // lower-left sheet margin beside the title block.
    if let (Some(det), Some((f_origin, f_size, f_lo, f_lines))) =
        (spec.detail.as_ref(), front_detail_src)
    {
        let u = det.center_norm[0].clamp(0.05, 0.95);
        let v = det.center_norm[1].clamp(0.05, 0.95);
        let src_center_mm = f_origin + DVec2::new(f_size.x * u, f_size.y * v);
        let src_r_mm = (f_size.x.min(f_size.y) * det.radius_norm.clamp(0.08, 0.45)).max(4.0);
        let factor = det.scale_factor.clamp(1.25, 10.0);
        let label = if det.label.trim().is_empty() {
            "A"
        } else {
            det.label.trim()
        };

        // Callout circle + letter on the Front view.
        pen.circle(layers.dim, src_center_mm, src_r_mm);
        let tag_at = src_center_mm
            + DVec2::new(
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            ) * (src_r_mm + 2.5);
        pen.text(layers.text, tag_at, TEXT, label, TextAlign::Left);

        // Place magnified detail view in the lower-left room beside the title block
        // (or top-right margin if the sheet is narrow).
        let left_room_w = (x1 - TITLE_W) - x0 - 8.0;
        let max_r = (left_room_w * 0.42).clamp(14.0, 30.0);
        let dst_r_mm = (src_r_mm * factor).min(max_r);
        let eff_factor = dst_r_mm / src_r_mm;
        let dst_center_mm = if left_room_w >= dst_r_mm * 2.0 + 8.0 {
            DVec2::new(x0 + dst_r_mm + 6.0, y0 + dst_r_mm + 11.0)
        } else {
            DVec2::new(x1 - dst_r_mm - 6.0, y1 - dst_r_mm - 8.0)
        };

        pen.circle(layers.dim, dst_center_mm, dst_r_mm);
        for hidden in [true, false] {
            let layer = if hidden {
                layers.hidden
            } else {
                layers.visible
            };
            for l in f_lines.iter().filter(|l| l.hidden == hidden) {
                let pa = f_origin + (DVec2::from(l.a) - f_lo) * 1e3 * scale;
                let pb = f_origin + (DVec2::from(l.b) - f_lo) * 1e3 * scale;
                if let Some((ca, cb)) = clip_segment_to_circle(pa, pb, src_center_mm, src_r_mm) {
                    let da = dst_center_mm + (ca - src_center_mm) * eff_factor;
                    let db = dst_center_mm + (cb - src_center_mm) * eff_factor;
                    pen.line(layer, da, db);
                }
            }
        }
        let caption = format!("DETAIL {label} ({})", scale_label(scale * eff_factor));
        pen.text(
            layers.text,
            DVec2::new(dst_center_mm.x, dst_center_mm.y - dst_r_mm - 5.5),
            TEXT,
            &caption,
            TextAlign::Center,
        );
    }

    // The title block, at the frame's bottom right.
    let tb = [x1 - TITLE_W, y0];
    pen.rect(layers.border, tb, [x1, y0 + TITLE_H]);
    let l = &spec.labels;
    let split = 110.0;
    pen.line(
        layers.border,
        DVec2::new(tb[0], y0 + 12.0),
        DVec2::new(x1, y0 + 12.0),
    );
    pen.line(
        layers.border,
        DVec2::new(tb[0] + split, y0 + 12.0),
        DVec2::new(tb[0] + split, y0 + TITLE_H),
    );
    pen.line(
        layers.border,
        DVec2::new(tb[0] + split, y0 + 24.0),
        DVec2::new(x1, y0 + 24.0),
    );
    for x in [60.0, 120.0] {
        pen.line(
            layers.border,
            DVec2::new(tb[0] + x, y0),
            DVec2::new(tb[0] + x, y0 + 12.0),
        );
    }
    let field = |pen: &mut Pen, at: [f64; 2], label: &str, value: &str, big: f64| {
        pen.text(
            layers.text,
            DVec2::new(at[0] + 1.5, at[1] - 3.5),
            SMALL,
            label,
            TextAlign::Left,
        );
        if !value.is_empty() {
            pen.text(
                layers.text,
                DVec2::new(at[0] + 3.0, at[1] - 4.5 - big - 1.0),
                big,
                value,
                TextAlign::Left,
            );
        }
    };
    field(&mut pen, [tb[0], y0 + TITLE_H], &l.title, &spec.title, 5.0);
    let projection = match spec.projection {
        Projection::First => &l.first_angle,
        Projection::Third => &l.third_angle,
    };
    field(
        &mut pen,
        [tb[0] + split, y0 + TITLE_H],
        &l.scale,
        &format!("{}   ({} {})", scale_label(scale), l.unit, spec.unit),
        TEXT,
    );
    field(
        &mut pen,
        [tb[0] + split, y0 + 24.0],
        &l.projection,
        projection,
        TEXT,
    );
    pen.projection_symbol(
        layers.text,
        DVec2::new(x1 - 14.0, y0 + 17.5),
        spec.projection,
    );
    field(&mut pen, [tb[0], y0 + 12.0], &l.number, &spec.number, TEXT);
    field(
        &mut pen,
        [tb[0] + 60.0, y0 + 12.0],
        &l.material,
        &spec.material,
        TEXT,
    );
    let drawn = match (spec.author.is_empty(), spec.date.is_empty()) {
        (false, false) => format!("{}  {}", spec.author, spec.date),
        _ => format!("{}{}", spec.author, spec.date),
    };
    field(&mut pen, [tb[0] + 120.0, y0 + 12.0], &l.drawn, &drawn, TEXT);

    // The parts list, above the title block, its heading at the foot as
    // ISO 7573 has it.
    if !spec.parts.is_empty() {
        let base = y0 + TITLE_H;
        let cols = [0.0, 15.0, 120.0, 140.0, TITLE_W];
        let heads = [&l.item, &l.part, &l.quantity, &l.material];
        let mut shown: Vec<[String; 4]> = spec
            .parts
            .iter()
            .take(MAX_ROWS)
            .enumerate()
            .map(|(i, p)| {
                [
                    (i + 1).to_string(),
                    p.name.clone(),
                    p.count.to_string(),
                    p.material.clone(),
                ]
            })
            .collect();
        if spec.parts.len() > MAX_ROWS {
            let n = (spec.parts.len() - MAX_ROWS).to_string();
            shown.push([
                String::new(),
                l.more.replace("{n}", &n),
                String::new(),
                String::new(),
            ]);
        }
        let top_y = base + list_h;
        pen.rect(layers.border, [tb[0], base], [x1, top_y]);
        for (k, row) in std::iter::once(heads.map(|s| s.to_string()))
            .chain(shown.into_iter().rev())
            .enumerate()
        {
            let y = base + k as f64 * ROW_H;
            if k > 0 {
                pen.line(layers.border, DVec2::new(tb[0], y), DVec2::new(x1, y));
            }
            for (i, value) in row.iter().enumerate() {
                pen.text(
                    layers.text,
                    DVec2::new(tb[0] + cols[i] + 1.5, y + (ROW_H - SMALL) * 0.5),
                    SMALL,
                    value,
                    TextAlign::Left,
                );
            }
        }
        for x in &cols[1..4] {
            pen.line(
                layers.border,
                DVec2::new(tb[0] + x, base),
                DVec2::new(tb[0] + x, top_y),
            );
        }
    }

    d.current_layer = LayerId(0);
    Sheet {
        drawing: d,
        views: boxes,
        width_mm: w,
        height_mm: h,
        scale,
    }
}

/// Clips 2D segment `a..b` to the disk centred at `c` with radius `r`.
fn clip_segment_to_circle(a: DVec2, b: DVec2, c: DVec2, r: f64) -> Option<(DVec2, DVec2)> {
    let d = b - a;
    let f = a - c;
    let qa = d.dot(d);
    if qa < 1e-12 {
        return None;
    }
    let qb = 2.0 * f.dot(d);
    let qc = f.dot(f) - r * r;
    let disc = qb * qb - 4.0 * qa * qc;
    if disc <= 0.0 {
        return None;
    }
    let s = disc.sqrt();
    let t0 = ((-qb - s) / (2.0 * qa)).clamp(0.0, 1.0);
    let t1 = ((-qb + s) / (2.0 * qa)).clamp(0.0, 1.0);
    if t1 - t0 < 1e-6 {
        return None;
    }
    Some((a + d * t0, a + d * t1))
}

/// Draws on a sheet in millimetres of paper; the drawing holds metres.
struct Pen<'a> {
    d: &'a mut Drawing,
}

const MM: f64 = 1e-3;

impl Pen<'_> {
    fn line(&mut self, layer: LayerId, a: DVec2, b: DVec2) {
        if (a - b).length() < 1e-9 {
            return;
        }
        self.d.current_layer = layer;
        self.d.add_curve(Curve2D::Line {
            a: a * MM,
            b: b * MM,
        });
    }

    fn circle(&mut self, layer: LayerId, c: DVec2, r: f64) {
        if r <= 1e-6 {
            return;
        }
        self.d.current_layer = layer;
        self.d.add_curve(Curve2D::Circle {
            c: c * MM,
            r: r * MM,
        });
    }

    fn arc(&mut self, layer: LayerId, c: DVec2, r: f64, start: f64, sweep: f64) {
        if r <= 1e-6 || sweep.abs() <= 1e-7 {
            return;
        }
        self.d.current_layer = layer;
        self.d.add_curve(Curve2D::Arc {
            c: c * MM,
            r: r * MM,
            start,
            sweep,
        });
    }

    /// ISO long-dash short-dot centerline from `a` to `b` (in mm).
    fn centerline(&mut self, layer: LayerId, a: DVec2, b: DVec2) {
        let delta = b - a;
        let len = delta.length();
        if len < 1e-6 {
            return;
        }
        let dir = delta / len;
        let mut s = 0.0;
        let mut long = true;
        while s < len {
            let dash = if long { 6.0 } else { 1.2 };
            let end = (s + dash).min(len);
            self.line(layer, a + dir * s, a + dir * end);
            s = end + 1.5;
            long = !long;
        }
    }

    fn rect(&mut self, layer: LayerId, a: [f64; 2], b: [f64; 2]) {
        let (a, b) = (DVec2::from(a), DVec2::from(b));
        let c = [a, DVec2::new(b.x, a.y), b, DVec2::new(a.x, b.y)];
        for i in 0..4 {
            self.line(layer, c[i], c[(i + 1) % 4]);
        }
    }

    fn text(&mut self, layer: LayerId, at: DVec2, height: f64, content: &str, align: TextAlign) {
        self.text_turned(layer, at, height, content, align, 0.0);
    }

    fn text_turned(
        &mut self,
        layer: LayerId,
        at: DVec2,
        height: f64,
        content: &str,
        align: TextAlign,
        rotation: f64,
    ) {
        if content.trim().is_empty() {
            return;
        }
        self.d.current_layer = layer;
        self.d.add(EntityKind::Text(Text {
            at: at * MM,
            height: height * MM,
            rotation,
            content: content.to_string(),
            align,
            font: String::new(),
        }));
    }

    /// An open arrowhead at `tip`, pointing along `dir`.
    fn arrow(&mut self, layer: LayerId, tip: DVec2, dir: DVec2) {
        let back = -dir * 3.0;
        let side = dir.perp() * 0.9;
        self.line(layer, tip, tip + back + side);
        self.line(layer, tip, tip + back - side);
    }

    /// A horizontal size from `a` to `b`, its line `offset` mm below them
    /// (negative) or above, its number over the middle.
    fn dim_h(&mut self, layer: LayerId, a: DVec2, b: DVec2, offset: f64, text: &str) {
        let y = a.y.min(b.y) + offset;
        let (pa, pb) = (DVec2::new(a.x, y), DVec2::new(b.x, y));
        let out = offset.signum() * 2.0;
        self.line(
            layer,
            a + DVec2::new(0.0, offset.signum() * 1.0),
            pa + DVec2::new(0.0, out),
        );
        self.line(
            layer,
            b + DVec2::new(0.0, offset.signum() * 1.0),
            pb + DVec2::new(0.0, out),
        );
        self.line(layer, pa, pb);
        self.arrow(layer, pa, DVec2::NEG_X);
        self.arrow(layer, pb, DVec2::X);
        self.text(
            layer,
            DVec2::new((a.x + b.x) * 0.5, y + 1.0),
            TEXT,
            text,
            TextAlign::Center,
        );
    }

    /// A vertical size from `a` to `b`, its line `offset` mm to the left
    /// (negative) or right, its number along it, read from the right.
    fn dim_v(&mut self, layer: LayerId, a: DVec2, b: DVec2, offset: f64, text: &str) {
        let x = a.x.min(b.x) + offset;
        let (pa, pb) = (DVec2::new(x, a.y), DVec2::new(x, b.y));
        let out = offset.signum() * 2.0;
        self.line(
            layer,
            a + DVec2::new(offset.signum() * 1.0, 0.0),
            pa + DVec2::new(out, 0.0),
        );
        self.line(
            layer,
            b + DVec2::new(offset.signum() * 1.0, 0.0),
            pb + DVec2::new(out, 0.0),
        );
        self.line(layer, pa, pb);
        self.arrow(layer, pa, DVec2::NEG_Y);
        self.arrow(layer, pb, DVec2::Y);
        self.text_turned(
            layer,
            DVec2::new(x - 1.0, (a.y + b.y) * 0.5),
            TEXT,
            text,
            TextAlign::Center,
            std::f64::consts::FRAC_PI_2,
        );
    }

    /// ISO 128-30's projection symbol: a truncated cone seen from its side
    /// and from its end, the side view where the method puts it.
    fn projection_symbol(&mut self, layer: LayerId, centre: DVec2, projection: Projection) {
        let (big, small, long) = (4.0, 2.0, 7.0);
        let side_x = if projection == Projection::Third {
            -6.0
        } else {
            6.0
        };
        let end_x = -side_x;
        let s = centre + DVec2::new(side_x, 0.0);
        // The cone from its side, narrow end to the left in either method;
        // only where the end view goes tells them apart.
        let wide = long * 0.5;
        let a = s + DVec2::new(wide, big);
        let b = s + DVec2::new(wide, -big);
        let c = s + DVec2::new(-wide, -small);
        let e = s + DVec2::new(-wide, small);
        for (p, q) in [(a, b), (b, c), (c, e), (e, a)] {
            self.line(layer, p, q);
        }
        self.d.current_layer = layer;
        for r in [big, small] {
            self.d.add_curve(Curve2D::Circle {
                c: (centre + DVec2::new(end_x, 0.0)) * MM,
                r: r * MM,
            });
        }
    }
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
                "UP {:.0}° R{} {}",
                f64::from(b.angle).to_degrees(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn block(x: f64, y: f64, z: f64) -> (MeshData, DAffine3) {
        (
            kreate_mesh::primitives::cube(1.0),
            DAffine3::from_scale(kreate_math::DVec3::new(x, y, z)),
        )
    }

    #[test]
    fn a_scale_is_the_largest_standard_one_that_fits() {
        assert_eq!(standard_scale(1.3), 1.0);
        assert_eq!(standard_scale(0.37), 0.2);
        assert_eq!(standard_scale(7.0), 5.0);
        assert_eq!(scale_label(0.5), "1:2");
        assert_eq!(scale_label(5.0), "5:1");
        assert_eq!(scale_label(1.0), "1:1");
    }

    fn texts(sheet: &Sheet) -> Vec<String> {
        sheet
            .drawing
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Text(t) => Some(t.content.clone()),
                _ => None,
            })
            .collect()
    }

    /// Asked for, a section of a block with a hole through it: captioned,
    /// hatched, the hole left clear, the cut marked A on the top view —
    /// and no isometric view, whose place it takes.
    #[test]
    fn a_section_is_cut_hatched_and_marked() {
        // A tube: a box with a box-shaped hole through it along Y, made by
        // two closed boxes the second inside out — enough for the cut.
        let outer = kreate_mesh::primitives::cube(1.0);
        let mut inner = kreate_mesh::primitives::cube(1.0);
        for p in inner.positions_mut() {
            *p *= kreate_math::Vec3::new(0.5, 1.2, 0.5);
        }
        let inner = kreate_mesh::MeshData::from_faces(
            inner.positions().to_vec(),
            &inner
                .faces()
                .map(|f| f.iter().rev().copied().collect::<Vec<u32>>())
                .collect::<Vec<_>>(),
        );
        let at = DAffine3::from_scale(kreate_math::DVec3::new(0.04, 0.06, 0.04));
        let spec = SheetSpec {
            section: true,
            ..Default::default()
        };
        let sheet = compose(&[(&outer, at), (&inner, at)], &spec);
        let words = texts(&sheet);
        assert!(
            words.iter().any(|w| w.starts_with("SECTION A-A")),
            "{words:?}"
        );
        assert_eq!(words.iter().filter(|w| *w == "A").count(), 2);
        assert!(!sheet.views.iter().any(|(v, _, _)| *v == View::Iso));
        // Hatched: 45° lines; none crossing the hole's middle.
        let loops = section_loops_front(&[(&outer, at), (&inner, at)], 0.0);
        assert_eq!(loops.len(), 2, "the outside and the hole");
        let paper: Vec<Vec<DVec2>> = loops
            .iter()
            .map(|l| l.iter().map(|p| DVec2::from(*p) * 1000.0).collect())
            .collect();
        let lines = hatch(&paper, 2.0);
        assert!(!lines.is_empty());
        let middle = DVec2::ZERO;
        assert!(lines.iter().all(|(a, b)| {
            let ab = *b - *a;
            let t = ((middle - *a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
            (*a + ab * t).distance(middle) > 1.0
        }));
    }

    /// A 120 × 60 × 40 mm block on A3: drawn at a standard scale, every
    /// line inside the frame, its sizes written as the model's, and the
    /// title block filled.
    #[test]
    fn a_block_is_drawn_inside_the_frame_with_its_own_sizes() {
        let (mesh, at) = block(0.12, 0.06, 0.04);
        let spec = SheetSpec {
            title: "브래킷".into(),
            number: "KR-001".into(),
            parts: vec![PartRow {
                name: "Block".into(),
                count: 1,
                material: "AL6061".into(),
            }],
            ..Default::default()
        };
        let sheet = compose(&[(&mesh, at)], &spec);
        assert_eq!((sheet.width_mm, sheet.height_mm), (420.0, 297.0));
        assert!(SCALES.contains(&sheet.scale));
        let (lo, hi) = sheet.drawing.extents().expect("something drawn");
        assert!(lo.x >= MARGIN_LEFT * MM - 1e-9 && lo.y >= MARGIN * MM - 1e-9);
        assert!(hi.x <= (420.0 - MARGIN) * MM + 1e-9 && hi.y <= (297.0 - MARGIN) * MM + 1e-9);
        let t = texts(&sheet);
        for size in ["120", "60", "40"] {
            assert!(t.iter().any(|s| s == size), "{size} not written: {t:?}");
        }
        assert!(t.iter().any(|s| s == "브래킷"));
        assert!(t.iter().any(|s| s.starts_with(&scale_label(sheet.scale))));
        assert!(t.iter().any(|s| s == "AL6061"));
    }

    /// A plate with two posts standing on it: the top view marks each
    /// post's centre, writes their diameter once for the two, and says
    /// where they are from the corner; the front view, which sees them from
    /// the side, writes no diameter.
    #[test]
    fn round_things_are_marked_sized_and_placed_where_they_are_seen_end_on() {
        let plate = block(0.12, 0.06, 0.01);
        let post = kreate_mesh::primitives::cylinder(0.005, 0.02, 32);
        let stand = |x: f64, y: f64| DAffine3::from_translation(DVec3::new(x, y, 0.015));
        let parts = [
            (&plate.0, plate.1),
            (&post, stand(-0.03, 0.0)),
            (&post, stand(0.03, 0.01)),
        ];
        let rounds = round_edges(&parts);
        // Each post's two rims; the plate, all corners, has none.
        assert_eq!(rounds.len(), 4, "{}", rounds.len());
        assert!(rounds
            .iter()
            .all(|r| (r.radius - 0.005).abs() < 1e-5 && r.axis.cross(DVec3::Z).length() < 1e-6));
        let sheet = compose(&parts, &SheetSpec::default());
        let t = texts(&sheet);
        assert_eq!(
            t.iter().filter(|s| s.contains('Ø')).collect::<Vec<_>>(),
            ["2x Ø10"],
            "{t:?}"
        );
        // From the plate's left edge at x = -60: 30 and 90 across; from its
        // near edge at y = -30: 30 and 40 up.
        for place in ["30", "90", "40"] {
            assert!(t.iter().any(|s| s == place), "{place} not written: {t:?}");
        }
        let (lo, hi) = sheet.drawing.extents().expect("something drawn");
        assert!(lo.x >= MARGIN_LEFT * MM - 1e-9 && lo.y >= MARGIN * MM - 1e-9);
        assert!(hi.x <= (420.0 - MARGIN) * MM + 1e-9 && hi.y <= (297.0 - MARGIN) * MM + 1e-9);
        // To look at: `KREATE_SHEET_OUT=sheet.pdf cargo test -p kreate-io round_things`.
        if let Some(path) = std::env::var_os("KREATE_SHEET_OUT") {
            let pdf = crate::pdf::write(&sheet.drawing, sheet.width_mm * MM, sheet.height_mm * MM);
            std::fs::write(&path, pdf).expect("written");
            // And its lines and words as plain text, for a script to draw.
            let mut plain = String::new();
            for e in &sheet.drawing.entities {
                match &e.kind {
                    EntityKind::Curve(Curve2D::Line { a, b }) => {
                        plain += &format!(
                            "L {} {} {} {}
",
                            a.x, a.y, b.x, b.y
                        );
                    }
                    EntityKind::Text(t) => {
                        plain += &format!(
                            "T {} {} {} {} {}
",
                            t.at.x, t.at.y, t.height, t.rotation, t.content
                        );
                    }
                    _ => {}
                }
            }
            let mut txt = std::path::PathBuf::from(path);
            txt.set_extension("txt");
            std::fs::write(txt, plain).expect("written");
        }
    }

    /// In third angle the top view is above the front and the right view
    /// to its right; in first angle, below and to its left — each in line
    /// with the front, and none overlapping another.
    #[test]
    fn the_views_go_where_the_projection_puts_them() {
        let (mesh, at) = block(0.1, 0.05, 0.03);
        for projection in [Projection::Third, Projection::First] {
            let spec = SheetSpec {
                projection,
                ..Default::default()
            };
            let sheet = compose(&[(&mesh, at)], &spec);
            let get = |v: View| {
                sheet
                    .views
                    .iter()
                    .find(|(w, _, _)| *w == v)
                    .map(|(_, lo, hi)| (*lo, *hi))
                    .unwrap_or_else(|| panic!("no {v:?} view"))
            };
            let (front, top, right) = (get(View::Front), get(View::Top), get(View::Right));
            let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
            // In line: the top view over the front's width, the right view
            // across the front's height.
            assert!(near(top.0.x, front.0.x) && near(top.1.x, front.1.x));
            assert!(near(right.0.y, front.0.y) && near(right.1.y, front.1.y));
            match projection {
                Projection::Third => {
                    assert!(top.0.y > front.1.y, "the top view above the front");
                    assert!(right.0.x > front.1.x, "the right view to its right");
                }
                Projection::First => {
                    assert!(top.1.y < front.0.y, "the top view below the front");
                    assert!(right.1.x < front.0.x, "the right view to its left");
                }
            }
            let iso = get(View::Iso);
            for other in [front, top, right] {
                let apart = iso.1.x < other.0.x
                    || iso.0.x > other.1.x
                    || iso.1.y < other.0.y
                    || iso.0.y > other.1.y;
                assert!(apart, "the isometric view overlaps another");
            }
        }
    }
    /// A square plate with two flanges: its blank has the plate's two bare
    /// edges, each flange unrolled, two bend lines and a note on each.
    #[test]
    fn a_flat_pattern_has_its_cut_its_bends_and_their_notes() {
        use kreate_math::Vec2;
        let p = kreate_mesh::mech::Plate {
            outline: vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(0.1, 0.0),
                Vec2::new(0.1, 0.1),
                Vec2::new(0.0, 0.1),
            ],
            holes: Vec::new(),
            thickness: 0.002,
            radius: 0.002,
            k_factor: 0.5,
            flanges: [0, 2]
                .map(|edge| kreate_mesh::mech::Flange {
                    edge,
                    angle: std::f32::consts::FRAC_PI_2,
                    height: 0.02,
                })
                .to_vec(),
            flat: true,
        };
        let d = flat_pattern(&p, 1e-3, "mm");
        let on = |name: &str| {
            let id = d.layers.iter().find(|l| l.name == name).unwrap().id;
            d.entities.iter().filter(move |e| e.layer == id)
        };
        // Two bare edges and three lines for each flange.
        assert_eq!(on("CUT").count(), 2 + 3 + 3);
        assert_eq!(on("BEND").count(), 2);
        let notes: Vec<String> = on("NOTE")
            .filter_map(|e| match &e.kind {
                EntityKind::Text(t) => Some(t.content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(notes, ["UP 90° R2 mm", "UP 90° R2 mm"]);
        // The blank is the plate and each flange's allowance and height
        // long: 100 + 2 × (π/2 × 3 + 20) mm.
        let (lo, hi) = d.extents().unwrap();
        let want = 0.1 + 2.0 * (std::f64::consts::FRAC_PI_2 * 0.003 + 0.02);
        assert!(((hi.y - lo.y) - want).abs() < 1e-6, "{}", hi.y - lo.y);
    }

    #[test]
    fn gdt_feature_control_frame_draws_compartments_and_leader() {
        let mut d = Drawing::new();
        let frame = GdtFrame {
            symbol: GdtSymbol::Position,
            tolerance: 0.05,
            diameter: true,
            material_condition: MaterialCondition::Mmc,
            datums: vec!["A".into(), "B".into()],
            at_mm: [40.0, 60.0],
            leader_to_mm: Some([25.0, 50.0]),
        };
        add_gdt_frame(&mut d, &frame);
        let texts: Vec<String> = d
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Text(t) => Some(t.content.clone()),
                _ => None,
            })
            .collect();
        assert!(texts
            .iter()
            .any(|t| t.contains("0.05") && t.contains("(M)")));
        assert!(texts.iter().any(|t| t == "A"));
        assert!(texts.iter().any(|t| t == "B"));
        assert!(
            d.entities.len() >= 10,
            "expected frame borders, dividers, and leader"
        );
    }

    #[test]
    fn detail_view_and_multi_gdt_callouts_render_cleanly() {
        let m = kreate_mesh::primitives::cube(0.04);
        let spec = SheetSpec {
            detail: Some(DetailSpec {
                center_norm: [0.25, 0.75],
                radius_norm: 0.25,
                scale_factor: 2.0,
                label: "A".into(),
            }),
            ..SheetSpec::default()
        };
        let mut sheet = compose(&[(&m, DAffine3::IDENTITY)], &spec);
        let labels = texts(&sheet);
        assert!(
            labels.iter().any(|t| t.starts_with("DETAIL A (")),
            "expected DETAIL A caption, got {labels:?}"
        );
        let callouts = vec![
            GdtCallout {
                symbol: GdtSymbol::Flatness,
                tolerance: 0.02,
                diameter: false,
                material_condition: MaterialCondition::None,
                datums: Vec::new(),
            },
            GdtCallout {
                symbol: GdtSymbol::Position,
                tolerance: 0.05,
                diameter: true,
                material_condition: MaterialCondition::Mmc,
                datums: vec!["A".into(), "B".into()],
            },
        ];
        add_gdt_frames_on_front(&mut sheet, &callouts);
        let after = texts(&sheet);
        assert!(after.iter().any(|t| t.contains('⏥')));
        assert!(after.iter().any(|t| t.contains('⌖')));
        assert!(after.iter().any(|t| t.contains("(M)")));
    }

    #[cfg(feature = "occt")]
    #[test]
    fn exact_occt_hlr_sheet_emits_true_arcs_for_cylinder() {
        use kreate_occt::{Piece, Shape as Solid};
        let cyl = Solid::face(
            &vec![Piece::Circle {
                centre: [0.0, 0.0],
                radius: 0.02,
            }],
            &[],
        )
        .unwrap()
        .extrude([0.0, 0.0, 0.05])
        .unwrap();
        let m = kreate_mesh::primitives::cube(0.04);
        let spec = SheetSpec::default();
        let sheet = compose_with_exact(&[(&m, DAffine3::IDENTITY)], Some(&cyl), &spec);
        let arc_or_circle_count = sheet
            .drawing
            .entities
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    EntityKind::Curve(Curve2D::Arc { .. } | Curve2D::Circle { .. })
                )
            })
            .count();
        assert!(
            arc_or_circle_count >= 1,
            "expected exact OCCT HLR arc/circle entities on drawing sheet"
        );
    }

    #[test]
    fn multi_part_sheet_draws_callout_balloons_and_cylinder_centerlines() {
        let shaft = kreate_mesh::primitives::cylinder(0.015, 0.08, 24);
        let block = kreate_mesh::primitives::cube(0.04);
        let parts: Vec<(&MeshData, DAffine3)> = vec![
            (
                &shaft,
                DAffine3::from_translation(kreate_math::DVec3::new(-0.04, 0.0, 0.0)),
            ),
            (
                &block,
                DAffine3::from_translation(kreate_math::DVec3::new(0.04, 0.0, 0.0)),
            ),
        ];
        let spec = SheetSpec {
            parts: vec![
                PartRow {
                    name: "Shaft".into(),
                    count: 1,
                    material: "Steel".into(),
                },
                PartRow {
                    name: "Block".into(),
                    count: 1,
                    material: "Aluminum".into(),
                },
            ],
            ..SheetSpec::default()
        };
        let sheet = compose(&parts, &spec);
        let circle_count = sheet
            .drawing
            .entities
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::Curve(Curve2D::Circle { .. })))
            .count();
        assert!(
            circle_count >= 2,
            "expected at least 2 callout balloon circles on multi-part front view, got {circle_count}"
        );
        let labels = texts(&sheet);
        assert!(labels.iter().any(|t| t == "1"));
        assert!(labels.iter().any(|t| t == "2"));
    }
}

/// ISO 1101 / ASME Y14.5 material condition modifier inside a GD&T tolerance cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MaterialCondition {
    #[default]
    None,
    /// Maximum Material Condition (`(M)`).
    Mmc,
    /// Least Material Condition (`(L)`).
    Lmc,
}

impl MaterialCondition {
    pub fn suffix(self) -> &'static str {
        match self {
            MaterialCondition::None => "",
            MaterialCondition::Mmc => " (M)",
            MaterialCondition::Lmc => " (L)",
        }
    }
}

/// ISO 1101 / ASME Y14.5 geometric tolerancing characteristic symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GdtSymbol {
    Flatness,
    Perpendicularity,
    Parallelism,
    Concentricity,
    Position,
    Runout,
    Cylindricity,
    ProfileSurface,
}

impl GdtSymbol {
    pub fn glyph(self) -> &'static str {
        match self {
            GdtSymbol::Flatness => "⏥",
            GdtSymbol::Perpendicularity => "⊥",
            GdtSymbol::Parallelism => "∥",
            GdtSymbol::Concentricity => "◎",
            GdtSymbol::Position => "⌖",
            GdtSymbol::Runout => "↗",
            GdtSymbol::Cylindricity => "⌭",
            GdtSymbol::ProfileSurface => "⌓",
        }
    }
}

/// A position-independent GD&T specification that [`add_gdt_frames_on_front`]
/// places cleanly beside the Front view with non-overlapping leader arrows.
#[derive(Clone, Debug, PartialEq)]
pub struct GdtCallout {
    pub symbol: GdtSymbol,
    pub tolerance: f64,
    pub diameter: bool,
    pub material_condition: MaterialCondition,
    pub datums: Vec<String>,
}

/// One ISO 1101 / ASME Y14.5 GD&T feature control frame placed on a drawing
/// sheet (coordinates in millimetres of paper).
#[derive(Clone, Debug, PartialEq)]
pub struct GdtFrame {
    pub symbol: GdtSymbol,
    pub tolerance: f64,
    /// Prefix tolerance with `⌀` (cylindrical tolerance zone).
    pub diameter: bool,
    /// Optional MMC/LMC material condition modifier.
    pub material_condition: MaterialCondition,
    /// Datum references (e.g. `["A", "B", "C"]`).
    pub datums: Vec<String>,
    /// Bottom-left corner of the frame in millimetres.
    pub at_mm: [f64; 2],
    /// Optional arrowhead target point in millimetres.
    pub leader_to_mm: Option<[f64; 2]>,
}

/// Places a list of GD&T callouts stacked cleanly to the left of the Front view
/// (or lower-left margin if no Front view box exists) with leader arrows
/// pointing to distinct edges of the Front view.
pub fn add_gdt_frames_on_front(sheet: &mut Sheet, callouts: &[GdtCallout]) {
    if callouts.is_empty() {
        return;
    }
    let front = sheet
        .views
        .iter()
        .find(|(v, _, _)| *v == View::Front)
        .map(|(_, lo, hi)| (*lo, *hi));
    let spacing_y = 9.5;
    for (idx, c) in callouts.iter().enumerate() {
        let (at_mm, leader_to_mm) = if let Some((lo, hi)) = front {
            let fy_t = (idx as f64 + 1.0) / (callouts.len() as f64 + 1.0);
            let target = [lo.x, lo.y + (hi.y - lo.y) * fy_t];
            let frame_x = (lo.x - 44.0).max(MARGIN_LEFT + 3.0);
            let frame_y = (lo.y + idx as f64 * spacing_y).min(sheet.height_mm - MARGIN - 10.0);
            ([frame_x, frame_y], Some(target))
        } else {
            (
                [MARGIN_LEFT + 4.0, MARGIN + 8.0 + idx as f64 * spacing_y],
                None,
            )
        };
        add_gdt_frame(
            &mut sheet.drawing,
            &GdtFrame {
                symbol: c.symbol,
                tolerance: c.tolerance,
                diameter: c.diameter,
                material_condition: c.material_condition,
                datums: c.datums.clone(),
                at_mm,
                leader_to_mm,
            },
        );
    }
}

/// Draws a boxed GD&T feature control frame onto `drawing` (in paper metres).
pub fn add_gdt_frame(drawing: &mut Drawing, frame: &GdtFrame) {
    let layer = drawing
        .layers
        .iter()
        .find(|l| l.name == "DIM")
        .map(|l| l.id)
        .unwrap_or_else(|| drawing.add_layer("DIM"));
    let prev = drawing.current_layer;
    drawing.current_layer = layer;

    let h = 7.0 * 1e-3;
    let x0 = frame.at_mm[0] * 1e-3;
    let y0 = frame.at_mm[1] * 1e-3;
    let base_tol = if frame.diameter {
        format!("Ø{:.3}", frame.tolerance)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        format!("{:.3}", frame.tolerance)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    };
    let tol_str = format!("{base_tol}{}", frame.material_condition.suffix());
    let mut cells: Vec<(f64, String)> = vec![
        (h, frame.symbol.glyph().to_string()),
        (
            (tol_str.chars().count().max(4) as f64) * 2.4 * 1e-3 + 3.0 * 1e-3,
            tol_str,
        ),
    ];
    for datum in &frame.datums {
        cells.push((h, datum.clone()));
    }
    let total_w: f64 = cells.iter().map(|(w, _)| *w).sum();

    // Outer rectangle
    let rect = [
        DVec2::new(x0, y0),
        DVec2::new(x0 + total_w, y0),
        DVec2::new(x0 + total_w, y0 + h),
        DVec2::new(x0, y0 + h),
    ];
    for i in 0..4 {
        drawing.add_curve(Curve2D::Line {
            a: rect[i],
            b: rect[(i + 1) % 4],
        });
    }
    // Cell dividers + centred labels
    let mut cx = x0;
    for (idx, (w, label)) in cells.iter().enumerate() {
        if idx > 0 {
            drawing.add_curve(Curve2D::Line {
                a: DVec2::new(cx, y0),
                b: DVec2::new(cx, y0 + h),
            });
        }
        drawing.add(EntityKind::Text(Text {
            at: DVec2::new(cx + w * 0.5, y0 + h * 0.25),
            height: 3.0 * 1e-3,
            rotation: 0.0,
            content: label.clone(),
            align: TextAlign::Center,
            font: String::new(),
        }));
        cx += w;
    }

    // Optional leader line + filled-style V-arrow pointing to target feature
    if let Some([tx_mm, ty_mm]) = frame.leader_to_mm {
        let target = DVec2::new(tx_mm * 1e-3, ty_mm * 1e-3);
        let attach = if target.x < x0 + total_w * 0.5 {
            DVec2::new(x0, y0 + h * 0.5)
        } else {
            DVec2::new(x0 + total_w, y0 + h * 0.5)
        };
        let shoulder = DVec2::new(
            attach.x + if target.x < attach.x { -4.0e-3 } else { 4.0e-3 },
            attach.y,
        );
        drawing.add_curve(Curve2D::Line {
            a: attach,
            b: shoulder,
        });
        drawing.add_curve(Curve2D::Line {
            a: shoulder,
            b: target,
        });
        let dir = (shoulder - target).normalize_or_zero();
        if dir != DVec2::ZERO {
            let perp = DVec2::new(-dir.y, dir.x);
            let arrow_len = 2.5e-3;
            let arrow_w = 0.8e-3;
            drawing.add_curve(Curve2D::Line {
                a: target,
                b: target + dir * arrow_len + perp * arrow_w,
            });
            drawing.add_curve(Curve2D::Line {
                a: target,
                b: target + dir * arrow_len - perp * arrow_w,
            });
        }
    }

    drawing.current_layer = prev;
}
