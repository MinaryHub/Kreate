//! 2D drawings: the parts seen square from the top, the front or the right,
//! as lines a drafting program can dimension — DXF, or SVG.
//!
//! What is drawn is what a draughtsman draws: the outline (edges with one
//! face), the creases (edges whose faces meet at more than an angle) and the
//! silhouette (edges between a face turned toward the viewer and one turned
//! away — a cylinder's sides). Each line is split where something in front
//! of it starts or stops hiding it; the hidden runs go on a layer of their
//! own, dashed, so they can be shown or turned off.
//!
//! The visibility is sampled along each edge, a ray toward the viewer from
//! each step, which is exact for straight cover and close for curved.

use std::fmt::Write as _;

use kreate_math::{Bvh, DAffine3, DVec3, Ray, Vec3};
use kreate_mesh::MeshData;
use kreate_scene::sheet::Side;

/// Which way the drawing looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// From above, looking down Z: X across, Y up the page.
    Top,
    /// From the front, looking along +Y: X across, Z up.
    Front,
    /// From the right, looking along -X: Y across, Z up.
    Right,
    /// Isometric, from the front, the right and above: Z up the page, X
    /// running down to the right and Y up to the right.
    Iso,
}

impl View {
    pub const ALL: [View; 3] = [View::Top, View::Front, View::Right];

    fn side(self) -> Side {
        match self {
            View::Top => Side::Top,
            View::Front => Side::Front,
            View::Right => Side::Right,
            View::Iso => Side::Iso,
        }
    }
}

/// One line on the page, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line2 {
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub hidden: bool,
}

/// Precomputed world-space triangles, BVH, face geometry and edge adjacency
/// shared across multiple orthographic/isometric views of the same assembly.
pub struct PreparedDrawing {
    middle: DVec3,
    size: f64,
    local: Vec<Vec3>,
    tris: Vec<[u32; 3]>,
    bvh: Bvh,
    parts: Vec<PreparedPart>,
}

struct PreparedPart {
    points: Vec<DVec3>,
    normals: Vec<DVec3>,
    edges: Vec<[u32; 2]>,
    faces_of: Vec<Vec<usize>>,
}

impl PreparedDrawing {
    pub fn new(parts: &[(&MeshData, DAffine3)]) -> Option<Self> {
        let mut world: Vec<Vec<DVec3>> = Vec::with_capacity(parts.len());
        let mut total_pts = 0usize;
        for (mesh, place) in parts {
            let pts: Vec<DVec3> = mesh
                .positions()
                .iter()
                .map(|p| place.transform_point3(p.as_dvec3()))
                .collect();
            total_pts += pts.len();
            world.push(pts);
        }
        if total_pts == 0 {
            return None;
        }
        let (lo, hi) = world.iter().flatten().fold(
            (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        );
        let middle = (lo + hi) * 0.5;
        let size = (hi - lo).length().max(1e-9);
        let mut local: Vec<Vec3> = Vec::with_capacity(total_pts);
        let mut tris: Vec<[u32; 3]> = Vec::new();
        let mut prepared = Vec::with_capacity(parts.len());

        for ((mesh, place), points) in parts.iter().zip(world) {
            let base = local.len() as u32;
            local.extend(points.iter().map(|p| (*p - middle).as_vec3()));
            let t = mesh.triangulate();
            tris.extend(
                t.indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|t| t.map(|v| v + base)),
            );

            let flip = place.matrix3.determinant() < 0.0;
            let normals: Vec<DVec3> = (0..mesh.num_faces())
                .map(|f| {
                    let ring = mesh.face_verts(f);
                    let mut n = DVec3::ZERO;
                    for i in 0..ring.len() {
                        n += points[ring[i] as usize]
                            .cross(points[ring[(i + 1) % ring.len()] as usize]);
                    }
                    let n = n.normalize_or_zero();
                    if flip {
                        -n
                    } else {
                        n
                    }
                })
                .collect();

            // O(corners) linear face-to-edge sweep instead of O(corners log faces) binary search.
            let mut faces_of: Vec<Vec<usize>> = vec![Vec::new(); mesh.num_edges() as usize];
            let corner_edges = mesh.corner_edges();
            let offsets = mesh.face_offsets();
            for f in 0..mesh.num_faces() as usize {
                let start = offsets[f] as usize;
                let end = offsets[f + 1] as usize;
                for &e in &corner_edges[start..end] {
                    faces_of[e as usize].push(f);
                }
            }
            prepared.push(PreparedPart {
                points,
                normals,
                edges: mesh.edges().to_vec(),
                faces_of,
            });
        }

        let bvh = Bvh::build(&local, &tris);
        Some(Self {
            middle,
            size,
            local,
            tris,
            bvh,
            parts: prepared,
        })
    }

    /// The lines of the parts from a side. With a `cut`, of what is left of
    /// them when everything nearer to the viewer than that — along the way
    /// to them, in the world — is taken away.
    pub fn project(&self, view: Side, cut: Option<f64>, crease: f64) -> Vec<Line2> {
        use rayon::prelude::*;

        let (toward, _) = view.basis();
        let lift = self.size * 1e-5;
        let hidden_at = |p: DVec3| -> bool {
            // What the cut takes away hides nothing.
            let reach = cut.map_or(f64::MAX, |c| c - p.dot(toward) - lift);
            if reach <= 0.0 {
                return false;
            }
            let start = (p - self.middle + toward * lift).as_vec3();
            self.bvh
                .raycast(
                    &self.local,
                    &self.tris,
                    &Ray::new(start, toward.as_vec3()),
                    reach as f32,
                )
                .is_some()
        };
        // What is left of an edge.
        let kept = |a: DVec3, b: DVec3| -> Option<(DVec3, DVec3)> {
            let Some(c) = cut else { return Some((a, b)) };
            let (da, db) = (c - a.dot(toward), c - b.dot(toward));
            match (da > lift, db > lift) {
                (true, true) => Some((a, b)),
                (false, false) => None,
                (true, false) => Some((a, a.lerp(b, da / (da - db)))),
                (false, true) => Some((b.lerp(a, db / (db - da)), b)),
            }
        };

        let mut lines: Vec<Line2> = Vec::new();
        for part in &self.parts {
            let part_lines: Vec<Line2> = part
                .edges
                .par_iter()
                .enumerate()
                .flat_map_iter(|(e, &[a, b])| {
                    let drawn = match part.faces_of[e].as_slice() {
                        [_] => true,
                        [f, g] => {
                            let (nf, ng) = (part.normals[*f], part.normals[*g]);
                            nf.angle_between(ng) > crease
                                || (nf.dot(toward) > 0.0) != (ng.dot(toward) > 0.0)
                        }
                        _ => true,
                    };
                    let mut out = Vec::new();
                    if !drawn {
                        return out;
                    }
                    let ends = kept(part.points[a as usize], part.points[b as usize]);
                    let Some((pa, pb)) = ends else {
                        return out;
                    };
                    if view.project(pa).distance(view.project(pb)) < self.size * 1e-9 {
                        return out;
                    }
                    let steps =
                        ((pa.distance(pb) / (self.size / 200.0)).ceil() as usize).clamp(1, 64);
                    let mut run_start = 0usize;
                    let mut run_hidden = hidden_at(pa.lerp(pb, 0.5 / steps as f64));
                    for k in 1..=steps {
                        let hidden = if k < steps {
                            hidden_at(pa.lerp(pb, (k as f64 + 0.5) / steps as f64))
                        } else {
                            !run_hidden
                        };
                        if hidden != run_hidden || k == steps {
                            let (t0, t1) =
                                (run_start as f64 / steps as f64, k as f64 / steps as f64);
                            out.push(Line2 {
                                a: view.project(pa.lerp(pb, t0)).to_array(),
                                b: view.project(pa.lerp(pb, t1)).to_array(),
                                hidden: run_hidden,
                            });
                            run_start = k;
                            run_hidden = hidden;
                        }
                    }
                    out
                })
                .collect();
            lines.extend(part_lines);
        }
        tidy(lines, self.size * 1e-6)
    }
}

/// The drawing of `parts` (meshes placed in the world) from `view`. Creases
/// are edges whose faces turn by more than `crease` radians.
pub fn project_drawing(parts: &[(&MeshData, DAffine3)], view: View, crease: f64) -> Vec<Line2> {
    let Some(prepared) = PreparedDrawing::new(parts) else {
        return Vec::new();
    };
    prepared.project(view.side(), None, crease)
}

/// Exact analytic hidden-line projection of an OCCT B-rep `solid` from `view`,
/// preserving true circular arcs, lines, and hidden/silhouette tags.
pub fn project_solid_hlr(
    solid: &kreate_occt::Shape,
    view: View,
) -> Option<Vec<kreate_occt::HlrEdge>> {
    let (toward, right) = view.side().basis();
    solid.project_hlr(toward.to_array(), right.to_array())
}

/// Projects an OCCT B-rep `solid` through `HLRBRep_Algo` and tessellates any
/// analytic arcs into fine `Line2` segments for sheet layout compatibility.
pub fn project_solid_lines(solid: &kreate_occt::Shape, view: View) -> Option<Vec<Line2>> {
    let edges = project_solid_hlr(solid, view)?;
    let mut lines = Vec::new();
    for e in edges {
        match e.curve {
            kreate_occt::HlrCurve::Line { a, b } => {
                lines.push(Line2 {
                    a,
                    b,
                    hidden: e.hidden,
                });
            }
            kreate_occt::HlrCurve::Arc {
                centre,
                radius,
                start,
                sweep,
            } => {
                let steps = ((sweep.abs() / 0.1).ceil() as usize).clamp(4, 128);
                for i in 0..steps {
                    let a0 = start + sweep * (i as f64 / steps as f64);
                    let a1 = start + sweep * ((i + 1) as f64 / steps as f64);
                    lines.push(Line2 {
                        a: [centre[0] + radius * a0.cos(), centre[1] + radius * a0.sin()],
                        b: [centre[0] + radius * a1.cos(), centre[1] + radius * a1.sin()],
                        hidden: e.hidden,
                    });
                }
            }
            kreate_occt::HlrCurve::Polyline(pts) => {
                for w in pts.windows(2) {
                    lines.push(Line2 {
                        a: w[0],
                        b: w[1],
                        hidden: e.hidden,
                    });
                }
            }
        }
    }
    Some(lines)
}

/// Lines that fall on the same place on the page, drawn once: an edge seen
/// straight behind another — a box's bottom under its top — is the same
/// line, and where a visible and a hidden line coincide the visible one is
/// drawn, as a draughtsman would.
fn tidy(lines: Vec<Line2>, tolerance: f64) -> Vec<Line2> {
    let key = |l: &Line2| {
        let q = |v: f64| (v / tolerance).round() as i64;
        let (a, b) = ([q(l.a[0]), q(l.a[1])], [q(l.b[0]), q(l.b[1])]);
        if a <= b {
            (a, b)
        } else {
            (b, a)
        }
    };
    let mut seen: std::collections::HashMap<([i64; 2], [i64; 2]), usize> = Default::default();
    let mut out: Vec<Line2> = Vec::new();
    for l in lines {
        match seen.get(&key(&l)) {
            Some(&i) => {
                if !l.hidden {
                    out[i].hidden = false;
                }
            }
            None => {
                seen.insert(key(&l), out.len());
                out.push(l);
            }
        }
    }
    out
}

/// A dimension on a drawing: the distance between two points, written on a
/// line set `offset` away from them (to the left of `a` → `b`, a negative
/// offset to the right), in the drawing's units.
#[derive(Clone, Debug, PartialEq)]
pub struct Dimension2 {
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub offset: f64,
    pub text: String,
}

/// The drawing's overall width, under it, and height, beside it: the two
/// dimensions every drawing of a part carries. `format` writes a length.
pub fn overall_dimensions(lines: &[Line2], format: impl Fn(f64) -> String) -> Vec<Dimension2> {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for l in lines {
        for p in [l.a, l.b] {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
    }
    if lines.is_empty() {
        return Vec::new();
    }
    let size = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    let gap = size * 0.12;
    let mut out = Vec::new();
    if hi[0] - lo[0] > 1e-9 {
        // Under the drawing: from the right-hand corner to the left, so
        // "to the left" of the run is downward.
        out.push(Dimension2 {
            a: [hi[0], lo[1]],
            b: [lo[0], lo[1]],
            offset: gap,
            text: format(hi[0] - lo[0]),
        });
    }
    if hi[1] - lo[1] > 1e-9 {
        // Beside it, on the right: upward, so "to the right" is outward.
        out.push(Dimension2 {
            a: [hi[0], lo[1]],
            b: [hi[0], hi[1]],
            offset: -gap,
            text: format(hi[1] - lo[1]),
        });
    }
    out
}

/// A dimension as lines — two extension lines, the dimension line, a tick at
/// each end — and where its text goes, which way, and how tall.
fn dimension_lines(d: &Dimension2) -> (Vec<[[f64; 2]; 2]>, [f64; 2], f64, f64) {
    let (a, b) = (
        DVec3::new(d.a[0], d.a[1], 0.0),
        DVec3::new(d.b[0], d.b[1], 0.0),
    );
    let run = b - a;
    let len = run.length().max(1e-12);
    let along = run / len;
    let left = DVec3::new(-along.y, along.x, 0.0);
    let out = left * d.offset;
    let (pa, pb) = (a + out, b + out);
    let beyond = left * d.offset.signum() * (d.offset.abs() * 0.15);
    let tick = (along + left).normalize() * (d.offset.abs() * 0.12);
    let two = |p: DVec3| [p.x, p.y];
    let lines = vec![
        [
            two(a + left * d.offset.signum() * d.offset.abs() * 0.1),
            two(pa + beyond),
        ],
        [
            two(b + left * d.offset.signum() * d.offset.abs() * 0.1),
            two(pb + beyond),
        ],
        [two(pa), two(pb)],
        [two(pa - tick), two(pa + tick)],
        [two(pb - tick), two(pb + tick)],
    ];
    let mid = (pa + pb) * 0.5 + left * d.offset.signum() * d.offset.abs() * 0.25;
    let mut angle = along.y.atan2(along.x).to_degrees();
    // Text reads left to right or bottom to top, never upside down.
    if !(-90.0..=90.0).contains(&angle) {
        angle -= 180.0f64.copysign(angle);
    }
    (lines, two(mid), angle, d.offset.abs() * 0.35)
}

/// AutoCAD's code for a length unit, for `$INSUNITS`.
fn insunits(metres_per_unit: f64) -> u32 {
    [(0.0254, 1), (0.3048, 2), (1e-3, 4), (1e-2, 5), (1.0, 6)]
        .iter()
        .find(|(m, _)| (m - metres_per_unit).abs() < 1e-12)
        .map(|(_, c)| *c)
        .unwrap_or(0)
}

/// The drawing as DXF (R12 entities, with the unit in the header): visible
/// lines on layer VISIBLE, hidden ones on HIDDEN, dashed.
pub fn write_dxf(lines: &[Line2], metres_per_unit: f64) -> String {
    write_dxf_with(lines, &[], metres_per_unit)
}

/// The same, with dimensions on layer DIM.
pub fn write_dxf_with(lines: &[Line2], dims: &[Dimension2], metres_per_unit: f64) -> String {
    let s = 1.0 / metres_per_unit;
    let mut out = String::new();
    let pair = |out: &mut String, code: u32, value: &str| {
        let _ = write!(out, "{code}\n{value}\n");
    };
    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "HEADER");
    pair(&mut out, 9, "$INSUNITS");
    pair(&mut out, 70, &insunits(metres_per_unit).to_string());
    pair(&mut out, 0, "ENDSEC");
    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "TABLES");
    pair(&mut out, 0, "TABLE");
    pair(&mut out, 2, "LTYPE");
    pair(&mut out, 70, "2");
    for (name, text, elements) in [
        ("CONTINUOUS", "Solid line", Vec::<f64>::new()),
        (
            "DASHED",
            "Dashed __ __",
            vec![0.5 * s * 0.01, -0.25 * s * 0.01],
        ),
    ] {
        pair(&mut out, 0, "LTYPE");
        pair(&mut out, 2, name);
        pair(&mut out, 70, "0");
        pair(&mut out, 3, text);
        pair(&mut out, 72, "65");
        pair(&mut out, 73, &elements.len().to_string());
        pair(
            &mut out,
            40,
            &format!("{}", elements.iter().map(|e| e.abs()).sum::<f64>()),
        );
        for e in elements {
            pair(&mut out, 49, &format!("{e}"));
        }
    }
    pair(&mut out, 0, "ENDTAB");
    pair(&mut out, 0, "TABLE");
    pair(&mut out, 2, "LAYER");
    pair(&mut out, 70, "3");
    for (name, colour, ltype) in [
        ("VISIBLE", "7", "CONTINUOUS"),
        ("HIDDEN", "8", "DASHED"),
        ("DIM", "3", "CONTINUOUS"),
    ] {
        pair(&mut out, 0, "LAYER");
        pair(&mut out, 2, name);
        pair(&mut out, 70, "0");
        pair(&mut out, 62, colour);
        pair(&mut out, 6, ltype);
    }
    pair(&mut out, 0, "ENDTAB");
    pair(&mut out, 0, "ENDSEC");
    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "ENTITIES");
    for l in lines {
        pair(&mut out, 0, "LINE");
        pair(&mut out, 8, if l.hidden { "HIDDEN" } else { "VISIBLE" });
        for (code, v) in [
            (10, l.a[0]),
            (20, l.a[1]),
            (30, 0.0),
            (11, l.b[0]),
            (21, l.b[1]),
            (31, 0.0),
        ] {
            pair(&mut out, code, &format!("{:.6}", v * s));
        }
    }
    for d in dims {
        let (segments, at, angle, height) = dimension_lines(d);
        for [p, q] in segments {
            pair(&mut out, 0, "LINE");
            pair(&mut out, 8, "DIM");
            for (code, v) in [
                (10, p[0]),
                (20, p[1]),
                (30, 0.0),
                (11, q[0]),
                (21, q[1]),
                (31, 0.0),
            ] {
                pair(&mut out, code, &format!("{:.6}", v * s));
            }
        }
        pair(&mut out, 0, "TEXT");
        pair(&mut out, 8, "DIM");
        // Centred on its point: horizontal justification 1, alignment point
        // 11/21 the same as the insertion point.
        for (code, v) in [
            (10, at[0]),
            (20, at[1]),
            (30, 0.0),
            (11, at[0]),
            (21, at[1]),
            (31, 0.0),
        ] {
            pair(&mut out, code, &format!("{:.6}", v * s));
        }
        pair(&mut out, 40, &format!("{:.6}", height * s));
        pair(&mut out, 50, &format!("{angle:.3}"));
        pair(&mut out, 72, "1");
        pair(&mut out, 1, &d.text);
    }
    pair(&mut out, 0, "ENDSEC");
    pair(&mut out, 0, "EOF");
    out
}

/// The drawing as SVG, one unit of the scene to one user unit, the page's Y
/// running down as SVG's does; hidden lines grey and dashed.
pub fn write_svg(lines: &[Line2], metres_per_unit: f64, unit: &str) -> String {
    write_svg_with(lines, &[], metres_per_unit, unit)
}

/// The same, with dimensions in green.
pub fn write_svg_with(
    lines: &[Line2],
    dims: &[Dimension2],
    metres_per_unit: f64,
    unit: &str,
) -> String {
    let s = 1.0 / metres_per_unit;
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    let drawn: Vec<[[f64; 2]; 2]> = dims.iter().flat_map(|d| dimension_lines(d).0).collect();
    for p in lines
        .iter()
        .flat_map(|l| [l.a, l.b])
        .chain(drawn.iter().flatten().copied())
    {
        lo = [lo[0].min(p[0] * s), lo[1].min(p[1] * s)];
        hi = [hi[0].max(p[0] * s), hi[1].max(p[1] * s)];
    }
    if lines.is_empty() {
        lo = [0.0; 2];
        hi = [1.0; 2];
    }
    let margin = ((hi[0] - lo[0]).max(hi[1] - lo[1]) * 0.05).max(1e-6);
    let (w, h) = (hi[0] - lo[0] + 2.0 * margin, hi[1] - lo[1] + 2.0 * margin);
    let stroke = (w.max(h) / 400.0).max(1e-6);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.4}{unit}\" height=\"{h:.4}{unit}\" viewBox=\"{:.6} {:.6} {w:.6} {h:.6}\">",
        lo[0] - margin,
        -hi[1] - margin
    );
    for (hidden, style) in [
        (
            true,
            format!(
                "stroke=\"#888\" stroke-dasharray=\"{:.6} {:.6}\"",
                stroke * 6.0,
                stroke * 3.0
            ),
        ),
        (false, "stroke=\"#000\"".to_string()),
    ] {
        let _ = writeln!(
            out,
            " <g fill=\"none\" stroke-width=\"{stroke:.6}\" {style}>"
        );
        for l in lines.iter().filter(|l| l.hidden == hidden) {
            let _ = writeln!(
                out,
                "  <line x1=\"{:.6}\" y1=\"{:.6}\" x2=\"{:.6}\" y2=\"{:.6}\"/>",
                l.a[0] * s,
                -l.a[1] * s,
                l.b[0] * s,
                -l.b[1] * s
            );
        }
        out.push_str(" </g>\n");
    }
    if !dims.is_empty() {
        let _ = writeln!(
            out,
            " <g fill=\"none\" stroke-width=\"{stroke:.6}\" stroke=\"#1a7f37\">"
        );
        for [p, q] in &drawn {
            let _ = writeln!(
                out,
                "  <line x1=\"{:.6}\" y1=\"{:.6}\" x2=\"{:.6}\" y2=\"{:.6}\"/>",
                p[0] * s,
                -p[1] * s,
                q[0] * s,
                -q[1] * s
            );
        }
        out.push_str(" </g>\n");
        for d in dims {
            let (_, at, angle, height) = dimension_lines(d);
            let _ = writeln!(
                out,
                " <text x=\"{:.6}\" y=\"{:.6}\" font-size=\"{:.6}\" fill=\"#1a7f37\" text-anchor=\"middle\" dominant-baseline=\"middle\" transform=\"rotate({:.3} {:.6} {:.6})\">{}</text>",
                at[0] * s,
                -at[1] * s,
                height * s,
                -angle,
                at[0] * s,
                -at[1] * s,
                d.text
            );
        }
    }
    out.push_str("</svg>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(lines: &[Line2], hidden: bool) -> f64 {
        lines
            .iter()
            .filter(|l| l.hidden == hidden)
            .map(|l| (l.a[0] - l.b[0]).hypot(l.a[1] - l.b[1]))
            .sum()
    }

    #[test]
    fn a_drawing_carries_its_overall_width_and_height() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let lines = project_drawing(&[(&cube, DAffine3::IDENTITY)], View::Front, 0.5);
        let dims = overall_dimensions(&lines, |l| format!("{l:.0}"));
        assert_eq!(dims.len(), 2);
        assert!(dims.iter().all(|d| d.text == "2"));
        // The width under the drawing, the height to its right.
        let (w, h) = (&dimension_lines(&dims[0]), &dimension_lines(&dims[1]));
        assert!(w.1[1] < -1.0, "under: {:?}", w.1);
        assert!(h.1[0] > 1.0, "beside: {:?}", h.1);
        assert!(
            w.2.abs() < 1e-9 && (h.2 - 90.0).abs() < 1e-9,
            "read along their lines"
        );
        let dxf = write_dxf_with(&lines, &dims, 1.0);
        assert!(dxf.contains("DIM") && dxf.matches("\nTEXT\n").count() == 2);
        let svg = write_svg_with(&lines, &dims, 1.0, "");
        assert_eq!(svg.matches("<text").count(), 2);
    }

    #[test]
    fn a_cube_from_the_top_is_a_square_with_its_bottom_hidden() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let lines = project_drawing(&[(&cube, DAffine3::IDENTITY)], View::Top, 0.5);
        // The top's four edges, seen; the bottom's lie under them and are the
        // same lines; the uprights are seen end on and drawn not at all.
        assert!((total(&lines, false) - 8.0).abs() < 1e-6, "{lines:?}");
        assert_eq!(total(&lines, true), 0.0, "{lines:?}");
    }

    #[test]
    fn a_box_behind_another_is_drawn_hidden() {
        // From the front, a small cube straight behind a big one: its square
        // outline is all behind the big one's face, so all of it is hidden,
        // and the big one's outline is all seen.
        let big = kreate_mesh::primitives::cube(2.0);
        let small = kreate_mesh::primitives::cube(1.0);
        let parts = [
            (&big, DAffine3::IDENTITY),
            (
                &small,
                DAffine3::from_translation(DVec3::new(0.0, 3.0, 0.0)),
            ),
        ];
        let lines = project_drawing(&parts, View::Front, 0.5);
        assert!((total(&lines, false) - 8.0).abs() < 1e-6, "{lines:?}");
        assert!((total(&lines, true) - 4.0).abs() < 1e-6, "{lines:?}");
    }

    #[test]
    fn dxf_and_svg_carry_the_lines_in_the_unit() {
        let lines = [
            Line2 {
                a: [0.0, 0.0],
                b: [0.01, 0.0],
                hidden: false,
            },
            Line2 {
                a: [0.0, 0.0],
                b: [0.0, 0.02],
                hidden: true,
            },
        ];
        let dxf = write_dxf(&lines, 1e-3);
        assert!(dxf.contains("$INSUNITS\n70\n4\n"));
        assert!(dxf.contains("8\nVISIBLE\n") && dxf.contains("8\nHIDDEN\n"));
        assert!(dxf.contains("11\n10.000000\n"), "10 mm long");
        assert!(dxf.trim_end().ends_with("EOF"));
        let svg = write_svg(&lines, 1e-3, "mm");
        assert!(svg.contains("x2=\"10.000000\""));
        assert!(svg.contains("stroke-dasharray"));
    }
}
