//! DXF write of a drawing: what was drawn in the drafting mode, out to the
//! file every drafting program reads. See design/2d-drafting.md §10.
//!
//! Written as R12 (AC1009): the version every drafting program, and nearly
//! every laser cutter's, plasma table's and router's software, reads — the
//! design's "for the machine shop" choice, taken first because it is the
//! one nothing refuses. What R12 has no entity for is drawn with what it
//! has, to the same hundredth of a millimetre a feature is built to:
//!
//! - lines, circles, arcs, points and text as themselves;
//! - polylines as POLYLINE with their bulges, so their arcs stay arcs;
//! - ellipses and splines as polylines through points on them;
//! - dimensions as DIMENSION, each with its picture — extension lines, the
//!   dimension line and its number — in a block of its own, as DXF has them:
//!   shown as drawn, and measured again where they are changed;
//! - construction geometry left out, as it is from a plot.
//!
//! Layers keep their names, colours, linetypes and whether they are on (a
//! layer turned off is written with its colour negative, as DXF has it). A
//! colour given as RGB, which R12 cannot hold, becomes the nearest of
//! AutoCAD's numbered colours.
//!
//! [`crate::dxf_read`] reads all of it back.

use std::collections::HashMap;
use std::fmt::Write as _;

use kreate_geom2d::{Curve2D, DVec2};
use kreate_scene::drawing::{
    ColorRef, DimKind, Dimension, Drawing, Entity, EntityId, EntityKind, LinetypeRef, Text,
    TextAlign,
};
use kreate_scene::sheet::SizeKind;

use crate::sheet::SizeMark;

/// How far a curve R12 has no entity for may stray from its polyline: a
/// hundredth of a millimetre, as features are built to.
pub const CHORD: f64 = 1e-5;

/// The layer a dimension's lines and number go on when its own is "0":
/// where drafting programs keep them, so they can be turned off together.
const DIM_LAYER: &str = "DIM";

/// The drawing as an R12 DXF, its lengths in units of `metres_per_unit`
/// metres (`1e-3` for millimetres) — the unit the header names.
pub fn write(drawing: &Drawing, metres_per_unit: f64) -> String {
    write_with_sizes(drawing, &[], metres_per_unit)
}

/// The same of a sheet composed: what is drawn for each of `sizes` is a
/// dimension there, which measures the paper and says what the parts are.
pub fn write_with_sizes(drawing: &Drawing, sizes: &[SizeMark], metres_per_unit: f64) -> String {
    let s = 1.0 / metres_per_unit;
    let mut w = Writer {
        out: String::new(),
        s,
    };
    let mut dims: Vec<Dim> = Vec::new();
    let mut of: HashMap<EntityId, usize> = HashMap::new();
    for size in sizes {
        if let Some(dim) = Dim::of_size(size, metres_per_unit) {
            of.extend(size.drawn.iter().map(|id| (*id, dims.len())));
            dims.push(dim);
        }
    }
    let drawn = dims.len();
    let layer_of = |e: &Entity| {
        drawing
            .layer(e.layer)
            .map(|l| layer_name(&l.name))
            .unwrap_or_else(|| "0".into())
    };
    for e in drawing.entities.iter().filter(|e| !e.construction) {
        let EntityKind::Dimension(d) = &e.kind else {
            continue;
        };
        if let Some(mut dim) = Dim::of_drawing(drawing, d, metres_per_unit) {
            let layer = layer_of(e);
            dim.layer = if layer == "0" {
                DIM_LAYER.into()
            } else {
                layer
            };
            of.insert(e.id, dims.len());
            dims.push(dim);
        }
    }
    // What a size measures over what it says, each once: a style of its own.
    let mut factors: Vec<f64> = Vec::new();
    for d in &mut dims {
        let same = |f: &f64| (f / d.factor - 1.0).abs() < 1e-9;
        d.style = factors.iter().position(same).unwrap_or_else(|| {
            factors.push(d.factor);
            factors.len() - 1
        });
    }
    w.pair(0, "SECTION");
    w.pair(2, "HEADER");
    w.pair(9, "$ACADVER");
    w.pair(1, "AC1009");
    w.pair(9, "$INSUNITS");
    w.pair(70, &insunits(metres_per_unit).to_string());
    if let Some((lo, hi)) = drawing.extents() {
        w.pair(9, "$EXTMIN");
        w.point(10, lo);
        w.pair(9, "$EXTMAX");
        w.point(10, hi);
    }
    if !dims.is_empty() {
        // Three places after the point, as they are written.
        w.pair(9, "$LUPREC");
        w.pair(70, "3");
    }
    w.pair(0, "ENDSEC");

    // Tables: the linetypes the layers and entities name, and the layers.
    let mut linetypes: Vec<String> = vec!["CONTINUOUS".into()];
    let mut note = |name: &str| {
        let name = name.trim().to_uppercase();
        if !name.is_empty() && !linetypes.contains(&name) {
            linetypes.push(name);
        }
    };
    for l in &drawing.layers {
        note(&l.linetype);
    }
    for e in &drawing.entities {
        if let LinetypeRef::Named(n) = &e.linetype {
            note(n);
        }
    }
    let has_dims = dims.len() > drawn;
    w.pair(0, "SECTION");
    w.pair(2, "TABLES");
    w.pair(0, "TABLE");
    w.pair(2, "LTYPE");
    w.pair(70, &linetypes.len().to_string());
    for name in &linetypes {
        let (text, pattern) = linetype_pattern(name);
        w.pair(0, "LTYPE");
        w.pair(2, name);
        w.pair(70, "0");
        w.pair(3, text);
        w.pair(72, "65");
        w.pair(73, &pattern.len().to_string());
        // The pattern in the file's unit, from millimetres.
        let scale = 1e-3 * s;
        w.pair(
            40,
            &num(pattern.iter().map(|e| e.abs()).sum::<f64>() * scale),
        );
        for e in pattern {
            w.pair(49, &num(e * scale));
        }
    }
    w.pair(0, "ENDTAB");
    w.pair(0, "TABLE");
    w.pair(2, "LAYER");
    w.pair(
        70,
        &(drawing.layers.len() + usize::from(has_dims)).to_string(),
    );
    for l in &drawing.layers {
        let colour = aci(&l.color).unwrap_or(7) as i32;
        w.pair(0, "LAYER");
        w.pair(2, &layer_name(&l.name));
        w.pair(70, if l.frozen { "1" } else { "0" });
        w.pair(62, &(if l.on { colour } else { -colour }).to_string());
        let linetype = l.linetype.trim().to_uppercase();
        w.pair(
            6,
            if linetype.is_empty() {
                "CONTINUOUS"
            } else {
                &linetype
            },
        );
    }
    if has_dims && !drawing.layers.iter().any(|l| l.name == DIM_LAYER) {
        w.pair(0, "LAYER");
        w.pair(2, DIM_LAYER);
        w.pair(70, "0");
        w.pair(62, "3");
        w.pair(6, "CONTINUOUS");
    }
    w.pair(0, "ENDTAB");
    if !factors.is_empty() {
        w.pair(0, "TABLE");
        w.pair(2, "DIMSTYLE");
        w.pair(70, &factors.len().to_string());
        for (i, factor) in factors.iter().enumerate() {
            w.style(i, *factor);
        }
        w.pair(0, "ENDTAB");
    }
    w.pair(0, "ENDSEC");

    if !dims.is_empty() {
        w.pair(0, "SECTION");
        w.pair(2, "BLOCKS");
        for (i, dim) in dims.iter().enumerate() {
            let name = format!("*D{}", i + 1);
            w.pair(0, "BLOCK");
            w.pair(8, "0");
            w.pair(2, &name);
            w.pair(70, "1");
            w.point(10, DVec2::ZERO);
            w.pair(3, &name);
            for e in drawing
                .entities
                .iter()
                .filter(|e| of.get(&e.id) == Some(&i))
            {
                match &e.kind {
                    EntityKind::Curve(c) => w.curve(c, &layer_of(e), e),
                    EntityKind::Text(t) => w.text(t, &layer_of(e), e),
                    EntityKind::Dimension(d) => {
                        w.drawn_out(drawing, d, &dim.layer, e, metres_per_unit);
                    }
                    EntityKind::Point(_) => {}
                }
            }
            w.pair(0, "ENDBLK");
            w.pair(8, "0");
        }
        w.pair(0, "ENDSEC");
    }

    w.pair(0, "SECTION");
    w.pair(2, "ENTITIES");
    let mut told = vec![false; dims.len()];
    for e in &drawing.entities {
        if e.construction {
            continue;
        }
        let layer = layer_of(e);
        if let Some(i) = of.get(&e.id) {
            if !std::mem::replace(&mut told[*i], true) {
                let dim = &dims[*i];
                let layer = if dim.layer.is_empty() {
                    &layer
                } else {
                    &dim.layer
                };
                w.dimension(dim, *i, layer, e);
            }
            continue;
        }
        match &e.kind {
            EntityKind::Point(p) => {
                w.start("POINT", &layer, e);
                w.point(10, *p);
            }
            EntityKind::Curve(c) => w.curve(c, &layer, e),
            EntityKind::Text(t) => w.text(t, &layer, e),
            // One there is no such thing for: an arc's length.
            EntityKind::Dimension(d) => {
                let layer = if layer == "0" { DIM_LAYER } else { &layer };
                w.drawn_out(drawing, d, layer, e, metres_per_unit);
            }
        }
    }
    w.pair(0, "ENDSEC");
    w.pair(0, "EOF");
    w.out
}

/// AutoCAD's code for a length unit, for `$INSUNITS`; 0 for one it has
/// none for.
fn insunits(metres_per_unit: f64) -> u32 {
    [(0.0254, 1), (0.3048, 2), (1e-3, 4), (1e-2, 5), (1.0, 6)]
        .iter()
        .find(|(m, _)| (m - metres_per_unit).abs() < 1e-12)
        .map(|(_, c)| *c)
        .unwrap_or(0)
}

/// A layer's name as DXF allows it: no characters its tables reserve.
fn layer_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if "<>/\\\":;?*|=`".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    if clean.trim().is_empty() {
        "0".into()
    } else {
        clean
    }
}

/// A linetype's description and dash pattern in millimetres (dashes
/// positive, gaps negative, dots zero), for the ones drafting uses; an
/// unknown name is written solid under its own name.
pub(crate) fn linetype_pattern(name: &str) -> (&'static str, Vec<f64>) {
    match name {
        "DASHED" => ("Dashed __ __ __", vec![5.0, -2.5]),
        // Shorter, so the hidden edges of small features read as dashed.
        "HIDDEN" => ("Hidden _ _ _ _", vec![3.0, -1.0]),
        "CENTER" => ("Center ____ _ ____ _", vec![12.5, -2.5, 2.5, -2.5]),
        "PHANTOM" => (
            "Phantom ____ _ _ ____",
            vec![12.5, -2.5, 2.5, -2.5, 2.5, -2.5],
        ),
        "DOT" => ("Dot . . . .", vec![0.0, -2.5]),
        "DASHDOT" => ("Dash dot __ . __ .", vec![5.0, -2.5, 0.0, -2.5]),
        _ => ("Solid line", Vec::new()),
    }
}

/// AutoCAD's colour number for a colour, `None` for "by layer"; "by block"
/// is 0. RGB, which R12 cannot hold, is the nearest numbered colour.
fn aci(c: &ColorRef) -> Option<u8> {
    match c {
        ColorRef::ByLayer => None,
        ColorRef::ByBlock => Some(0),
        ColorRef::Index(i) => Some(*i),
        ColorRef::Rgb(rgb) => {
            // The standard colours and greys, which every program shows the
            // same.
            const NAMED: [(u8, [u8; 3]); 9] = [
                (1, [255, 0, 0]),
                (2, [255, 255, 0]),
                (3, [0, 255, 0]),
                (4, [0, 255, 255]),
                (5, [0, 0, 255]),
                (6, [255, 0, 255]),
                (7, [255, 255, 255]),
                (8, [128, 128, 128]),
                (9, [192, 192, 192]),
            ];
            let d = |a: [u8; 3]| {
                (0..3)
                    .map(|i| (i32::from(a[i]) - i32::from(rgb[i])).pow(2))
                    .sum::<i32>()
            };
            NAMED.iter().min_by_key(|(_, c)| d(*c)).map(|(i, _)| *i)
        }
    }
}

/// A number as the file writes it: enough places for a micrometre in
/// metres, no trailing noise.
fn num(v: f64) -> String {
    let v = if v.abs() < 1e-12 { 0.0 } else { v };
    let s = format!("{v:.9}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

/// A dimension as DXF has one, its places in metres.
struct Dim {
    kind: SizeKind,
    /// The two ends; a circle's middle and a point of it; an angle's corner
    /// and a point each way.
    points: Vec<DVec2>,
    /// A point its line goes through, and the middle of its number.
    line: DVec2,
    text_at: DVec2,
    /// `<>` in it stands for the number; empty for that alone.
    text: String,
    /// What it says for a unit of the file.
    factor: f64,
    layer: String,
    style: usize,
}

impl Dim {
    fn of_size(size: &SizeMark, metres_per_unit: f64) -> Option<Dim> {
        let metres = |p: &DVec2| *p * 1e-3;
        let dim = Dim {
            kind: size.kind,
            points: size.points.iter().map(metres).collect(),
            line: metres(&size.line),
            text_at: metres(&size.text_at),
            text: String::new(),
            factor: size.factor * metres_per_unit / 1e-3,
            layer: String::new(),
            style: 0,
        };
        dim.saying(&escape(&size.text), metres_per_unit)
    }

    fn of_drawing(drawing: &Drawing, d: &Dimension, metres_per_unit: f64) -> Option<Dim> {
        let shape = dimension_shape(drawing, d)?;
        let line = shape.lines.first();
        let (kind, points, through) = match d.kind {
            DimKind::ArcLength => return None,
            DimKind::Angular => {
                let (c, r, from, to) = shape.arc?;
                let on = |t: f64| c + DVec2::from_angle(t) * r;
                (
                    SizeKind::Angle,
                    vec![c, on(from), on(to)],
                    on((from + to) * 0.5),
                )
            }
            DimKind::Radius => {
                let [c, rim] = *line?;
                (SizeKind::Radius, vec![c, rim], rim)
            }
            DimKind::Diameter => {
                let [far, rim] = *line?;
                (SizeKind::Diameter, vec![(far + rim) * 0.5, rim], rim)
            }
            _ => {
                let kind = match d.kind {
                    DimKind::Horizontal | DimKind::OrdinateX => SizeKind::Horizontal,
                    DimKind::Vertical | DimKind::OrdinateY => SizeKind::Vertical,
                    _ => SizeKind::Aligned,
                };
                // Its line first, and what it measures at the lines' feet.
                let [fa, fb] = *line?;
                let foot = |f: DVec2| {
                    let mut out = shape.lines[1..].iter();
                    let near = |l: &&[DVec2; 2]| {
                        let way = (l[1] - l[0]).normalize_or_zero();
                        (f - l[0]).perp_dot(way).abs() < 1e-9 && f.distance(l[1]) < 1e-2
                    };
                    out.find(near).map_or(f, |l| l[0])
                };
                (kind, vec![foot(fa), foot(fb)], fb)
            }
        };
        let dim = Dim {
            kind,
            points,
            line: through,
            text_at: shape.at + DVec2::from_angle(shape.angle).perp() * shape.height * 0.5,
            text: String::new(),
            factor: 1.0,
            layer: String::new(),
            style: 0,
        };
        dim.saying(&dimension_text(d, metres_per_unit), metres_per_unit)
    }

    /// With its words, the number it measures left for the program that
    /// reads it to put in.
    fn saying(mut self, words: &str, metres_per_unit: f64) -> Option<Dim> {
        let [a, b, ..] = self.points[..] else {
            return None;
        };
        let units = |d: f64| d / metres_per_unit * self.factor;
        let (value, before, after) = match self.kind {
            SizeKind::Horizontal => (units((b - a).x.abs()), "", ""),
            SizeKind::Vertical => (units((b - a).y.abs()), "", ""),
            SizeKind::Aligned => (units(b.distance(a)), "", ""),
            SizeKind::Diameter => (units(b.distance(a) * 2.0), "%%c", ""),
            SizeKind::Radius => (units(b.distance(a)), "R", ""),
            SizeKind::Angle => {
                let turn = (b - a).angle_to(*self.points.get(2)? - a);
                (turn.abs().to_degrees(), "", "%%d")
            }
        };
        let text = with_number(words, value, before, after);
        self.text = if text == "<>" { String::new() } else { text };
        Some(self)
    }
}

/// `words` with `<>` in place of the number that is `value` as it is
/// written there, and of what a program puts about it by itself.
fn with_number(words: &str, value: f64, before: &str, after: &str) -> String {
    let digit = |b: u8| b.is_ascii_digit() || b == b'.';
    let bytes = words.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !digit(bytes[i]) {
            i += 1;
            continue;
        }
        let end = i + bytes[i..].iter().take_while(|b| digit(**b)).count();
        let number = &words[i..end];
        let places = number.split_once('.').map_or(0, |(_, p)| p.len());
        let near = 0.5000001 * 10f64.powi(-(places as i32));
        if number
            .parse::<f64>()
            .is_ok_and(|n| (n - value).abs() <= near)
        {
            let from = i - if words[..i].ends_with(before) {
                before.len()
            } else {
                0
            };
            let to = end
                + if words[end..].starts_with(after) {
                    after.len()
                } else {
                    0
                };
            // Without its sign it would get one.
            if words[from..to].len() == before.len() + number.len() + after.len() {
                return format!("{}<>{}", &words[..from], &words[to..]);
            }
        }
        i = end;
    }
    words.to_string()
}

fn style_name(i: usize) -> String {
    match i {
        0 => "KREATE".into(),
        // i18n-exempt: a name in the file
        n => format!("KREATE-{}", n + 1),
    }
}

struct Writer {
    out: String,
    /// File units per metre.
    s: f64,
}

impl Writer {
    fn pair(&mut self, code: i32, value: &str) {
        let _ = write!(self.out, "{code}\n{value}\n");
    }

    /// A point at `code`, `code + 10`, `code + 20`, in the file's unit.
    fn point(&mut self, code: i32, p: DVec2) {
        let (x, y) = (num(p.x * self.s), num(p.y * self.s));
        self.pair(code, &x);
        self.pair(code + 10, &y);
        self.pair(code + 20, "0");
    }

    fn length(&mut self, code: i32, v: f64) {
        let v = num(v * self.s);
        self.pair(code, &v);
    }

    /// An entity's first lines: its kind, layer, linetype and colour.
    fn start(&mut self, kind: &str, layer: &str, e: &Entity) {
        self.pair(0, kind);
        self.pair(8, layer);
        if let LinetypeRef::Named(n) = &e.linetype {
            let n = n.trim().to_uppercase();
            if !n.is_empty() {
                self.pair(6, &n);
            }
        }
        if let Some(c) = aci(&e.color) {
            self.pair(62, &c.to_string());
        }
    }

    fn curve(&mut self, c: &Curve2D, layer: &str, e: &Entity) {
        match c {
            Curve2D::Line { a, b } => {
                self.start("LINE", layer, e);
                self.point(10, *a);
                self.point(11, *b);
            }
            Curve2D::Circle { c, r } => {
                self.start("CIRCLE", layer, e);
                self.point(10, *c);
                self.length(40, *r);
            }
            Curve2D::Arc { c, r, start, sweep } => {
                // DXF's arcs run anticlockwise; a clockwise one is the
                // same arc from its other end.
                let (from, to) = if *sweep >= 0.0 {
                    (*start, start + sweep)
                } else {
                    (start + sweep, *start)
                };
                if (to - from).abs() >= std::f64::consts::TAU - 1e-12 {
                    self.start("CIRCLE", layer, e);
                    self.point(10, *c);
                    self.length(40, *r);
                    return;
                }
                self.start("ARC", layer, e);
                self.point(10, *c);
                self.length(40, *r);
                self.pair(50, &num(from.to_degrees().rem_euclid(360.0)));
                self.pair(51, &num(to.to_degrees().rem_euclid(360.0)));
            }
            Curve2D::Polyline { verts, closed } => {
                self.polyline(verts, *closed, layer, e);
            }
            Curve2D::Ellipse { .. } | Curve2D::Spline(_) => {
                let points = c.tessellate(CHORD);
                let closed = c.is_closed() && points.len() > 2;
                let verts: Vec<(DVec2, f64)> = if closed {
                    points[..points.len() - 1]
                        .iter()
                        .map(|p| (*p, 0.0))
                        .collect()
                } else {
                    points.iter().map(|p| (*p, 0.0)).collect()
                };
                self.polyline(&verts, closed, layer, e);
            }
        }
    }

    /// R12's polyline: a POLYLINE, its VERTEXes with their bulges, SEQEND.
    fn polyline(&mut self, verts: &[(DVec2, f64)], closed: bool, layer: &str, e: &Entity) {
        if verts.len() < 2 {
            return;
        }
        self.start("POLYLINE", layer, e);
        self.pair(66, "1");
        self.point(10, DVec2::ZERO);
        self.pair(70, if closed { "1" } else { "0" });
        for (p, bulge) in verts {
            self.pair(0, "VERTEX");
            self.pair(8, layer);
            self.point(10, *p);
            if *bulge != 0.0 {
                self.pair(42, &num(*bulge));
            }
        }
        self.pair(0, "SEQEND");
        self.pair(8, layer);
    }

    fn text(&mut self, t: &Text, layer: &str, e: &Entity) {
        if t.content.trim().is_empty() {
            return;
        }
        // One line a TEXT: R12 has no multi-line text.
        let step = t.height * 5.0 / 3.0;
        let down = DVec2::new(t.rotation.sin(), -t.rotation.cos()) * step;
        for (i, line) in t.content.lines().enumerate() {
            let at = t.at + down * i as f64;
            self.start("TEXT", layer, e);
            self.point(10, at);
            self.length(40, t.height);
            self.pair(1, &escape(line));
            if t.rotation != 0.0 {
                self.pair(50, &num(t.rotation.to_degrees()));
            }
            let h = match t.align {
                TextAlign::Left => 0,
                TextAlign::Center => 1,
                TextAlign::Right => 2,
            };
            if h != 0 {
                self.pair(72, &h.to_string());
                self.point(11, at);
            }
        }
    }

    /// How dimensions look where they are drawn afresh: ISO's sizes, and
    /// what they say for a unit of the file.
    fn style(&mut self, i: usize, factor: f64) {
        self.pair(0, "DIMSTYLE");
        self.pair(2, &style_name(i));
        self.pair(70, "0");
        self.pair(40, "1");
        // Arrows, the gap before a line that goes out and what it goes past,
        // and the number's height.
        for (code, v) in [(41, 2.5e-3), (42, 1e-3), (44, 1.5e-3), (140, DIM_TEXT)] {
            self.length(code, v);
        }
        self.length(147, 0.8e-3);
        self.pair(144, &num(factor));
        // The number over the line and along it, with no noughts after it.
        for (code, v) in [(73, "0"), (74, "0"), (77, "1"), (78, "8"), (172, "1")] {
            self.pair(code, v);
        }
    }

    /// A dimension, its picture being the block of its number.
    fn dimension(&mut self, d: &Dim, i: usize, layer: &str, e: &Entity) {
        self.start("DIMENSION", layer, e);
        self.pair(2, &format!("*D{}", i + 1));
        let kind = match d.kind {
            SizeKind::Horizontal | SizeKind::Vertical => 0,
            SizeKind::Aligned => 1,
            SizeKind::Diameter => 3,
            SizeKind::Radius => 4,
            SizeKind::Angle => 5,
        };
        let (a, b) = (d.points[0], d.points[1]);
        let line = match d.kind {
            // Right over the second end, on its line.
            SizeKind::Horizontal => DVec2::new(b.x, d.line.y),
            SizeKind::Vertical => DVec2::new(d.line.x, b.y),
            SizeKind::Aligned => {
                let across = (b - a).normalize_or(DVec2::X).perp();
                b + across * (d.line - b).dot(across)
            }
            SizeKind::Diameter => a * 2.0 - b,
            SizeKind::Radius => a,
            SizeKind::Angle => d.line,
        };
        self.point(10, line);
        self.point(11, d.text_at);
        // Its number is where it was put.
        self.pair(70, &(kind + 128).to_string());
        if !d.text.is_empty() {
            self.pair(1, &d.text);
        }
        match d.kind {
            SizeKind::Diameter | SizeKind::Radius => {
                self.point(15, b);
                self.pair(40, "0");
            }
            SizeKind::Angle => {
                self.point(13, b);
                self.point(14, d.points[2]);
                self.point(15, a);
            }
            _ => {
                self.point(13, a);
                self.point(14, b);
                if d.kind == SizeKind::Vertical {
                    self.pair(50, "90");
                }
            }
        }
        self.pair(3, &style_name(d.style));
    }

    /// A dimension drawn out: extension lines, its line, and its number
    /// over the middle — what a program shows of one.
    fn drawn_out(
        &mut self,
        drawing: &Drawing,
        d: &Dimension,
        layer: &str,
        e: &Entity,
        metres_per_unit: f64,
    ) {
        let Some(shape) = dimension_shape(drawing, d) else {
            return;
        };
        for [a, b] in &shape.lines {
            self.start("LINE", layer, e);
            self.point(10, *a);
            self.point(11, *b);
        }
        if let Some((c, r, from, to)) = shape.arc {
            self.start("ARC", layer, e);
            self.point(10, c);
            self.length(40, r);
            self.pair(50, &num(from.to_degrees().rem_euclid(360.0)));
            self.pair(51, &num(to.to_degrees().rem_euclid(360.0)));
        }
        let text = dimension_text(d, metres_per_unit);
        let height = shape.height;
        self.start("TEXT", layer, e);
        self.point(10, shape.at);
        self.length(40, height);
        // Its codes are DXF's already; only what is not ASCII is left to do.
        self.pair(1, &coded(&text));
        if shape.angle != 0.0 {
            self.pair(50, &num(shape.angle.to_degrees()));
        }
        self.pair(72, "1");
        self.point(11, shape.at);
    }
}

/// Text as an R12 file carries it. `%` is DXF's escape, so one of the
/// user's is written `%%%`; the rest as [`coded`].
fn escape(s: &str) -> String {
    coded(&s.replace('%', "%%%"))
}

/// Text that may already hold DXF's own codes, in ASCII: R12 has no UTF-8,
/// and a reader takes other bytes for its code page's. Degrees, diameter
/// and plus-minus as `%%d`, `%%c`, `%%p`, anything else as `\U+XXXX`,
/// which is what `dxf_read` reads back.
fn coded(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            c if c.is_ascii() => out.push(c),
            '°' => out.push_str("%%d"),
            'Ø' | '⌀' => out.push_str("%%c"),
            '±' => out.push_str("%%p"),
            c if (c as u32) <= 0xFFFF => {
                let _ = write!(out, "\\U+{:04X}", c as u32);
            }
            _ => out.push('?'),
        }
    }
    out
}

/// What a dimension says: its own text, or its value in the file's unit
/// (degrees for an angle), with its tolerance.
pub(crate) fn dimension_text(d: &Dimension, metres_per_unit: f64) -> String {
    use kreate_scene::drawing::Tolerance;
    let length = |v: f64| {
        let v = v / metres_per_unit;
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let mut text = match &d.text {
        // The user's own words: a percent of theirs is not a code.
        Some(t) if !t.trim().is_empty() => t.replace('%', "%%%"),
        _ => match d.kind {
            DimKind::Angular => {
                let s = format!("{:.2}", d.value.to_degrees());
                format!("{}%%d", s.trim_end_matches('0').trim_end_matches('.'))
            }
            DimKind::Diameter => format!("%%c{}", length(d.value)),
            DimKind::Radius => format!("R{}", length(d.value)),
            _ => length(d.value),
        },
    };
    match &d.tolerance {
        Some(Tolerance::Symmetric(t)) => {
            let _ = write!(text, "%%p{}", length(*t));
        }
        Some(Tolerance::Deviation { upper, lower }) => {
            let _ = write!(text, " +{}/-{}", length(*upper), length(lower.abs()));
        }
        Some(Tolerance::Limits { upper, lower }) => {
            text = format!("{}/{}", length(*upper), length(*lower));
        }
        Some(Tolerance::Fit(fit)) => {
            let _ = write!(text, " {fit}");
        }
        None => {}
    }
    if !d.driving {
        text = format!("({text})");
    }
    text
}

/// A dimension's lines, an angle's arc (centre, radius, from, to in
/// radians, anticlockwise), and where its number goes, how tall and at what
/// angle.
pub(crate) struct DimShape {
    pub(crate) lines: Vec<[DVec2; 2]>,
    pub(crate) arc: Option<(DVec2, f64, f64, f64)>,
    pub(crate) at: DVec2,
    pub(crate) angle: f64,
    pub(crate) height: f64,
}

/// How tall a dimension's number is: 2.5 mm, ISO-25's, in metres.
const DIM_TEXT: f64 = 2.5e-3;

pub(crate) fn dimension_shape(drawing: &Drawing, d: &Dimension) -> Option<DimShape> {
    let point = |i: usize| d.refs.get(i).and_then(|r| drawing.point_of(*r));
    let curve = |i: usize| d.refs.get(i).and_then(|r| drawing.curve(r.entity));
    let height = DIM_TEXT;
    // A little past the dimension line, as ISO draws extension lines.
    let over = height * 0.8;
    match d.kind {
        DimKind::Horizontal
        | DimKind::Vertical
        | DimKind::Aligned
        | DimKind::OrdinateX
        | DimKind::OrdinateY => {
            let (a, b) = match (point(0), point(1)) {
                (Some(a), Some(b)) => (a, b),
                // One line measured end to end.
                _ => {
                    let c = curve(0)?;
                    (c.start(), c.end())
                }
            };
            let along = match d.kind {
                DimKind::Horizontal | DimKind::OrdinateX => DVec2::X,
                DimKind::Vertical | DimKind::OrdinateY => DVec2::Y,
                _ => (b - a).normalize_or(DVec2::X),
            };
            let across = along.perp();
            let text_at = if d.text_at == DVec2::ZERO {
                (a + b) * 0.5 + across * height * 3.0
            } else {
                d.text_at
            };
            // The dimension line through the number, along the measure.
            let level = across.dot(text_at);
            let foot = |p: DVec2| p + across * (level - across.dot(p));
            let (fa, fb) = (foot(a), foot(b));
            let mut lines = vec![[fa, fb]];
            for (p, f) in [(a, fa), (b, fb)] {
                let out = (f - p).normalize_or(across);
                if (f - p).length() > 1e-12 {
                    lines.push([p, f + out * over]);
                }
            }
            let angle = along.y.atan2(along.x);
            // Readable from the bottom or the right, as ISO has it.
            let angle = if angle > std::f64::consts::FRAC_PI_2 + 1e-9
                || angle <= -std::f64::consts::FRAC_PI_2 + 1e-9
            {
                angle + std::f64::consts::PI
            } else {
                angle
            };
            let at = foot(text_at) + across * height * 0.8;
            Some(DimShape {
                lines,
                arc: None,
                at,
                angle,
                height,
            })
        }
        DimKind::Radius | DimKind::Diameter | DimKind::ArcLength => {
            let (c, r) = match curve(0)? {
                Curve2D::Circle { c, r } | Curve2D::Arc { c, r, .. } => (*c, *r),
                _ => return None,
            };
            let toward = (d.text_at - c).normalize_or(DVec2::X);
            let far = c + toward * r;
            let near = if d.kind == DimKind::Diameter {
                c - toward * r
            } else {
                c
            };
            let at = if d.text_at == DVec2::ZERO || (d.text_at - c).length() < r {
                far + toward * height * 2.0
            } else {
                d.text_at
            };
            Some(DimShape {
                lines: vec![[near, far], [far, at]],
                arc: None,
                at: at + toward * height,
                angle: 0.0,
                height,
            })
        }
        DimKind::Angular => {
            // Between two lines, about where they meet.
            let (Some(Curve2D::Line { a: a0, b: b0 }), Some(Curve2D::Line { a: a1, b: b1 })) =
                (curve(0), curve(1))
            else {
                return None;
            };
            let (u, v) = (*b0 - *a0, *b1 - *a1);
            let cross = u.perp_dot(v);
            let centre = if cross.abs() < 1e-18 {
                (*a0 + *b1) * 0.5
            } else {
                *a0 + u * ((*a1 - *a0).perp_dot(v) / cross)
            };
            let r = if d.text_at == DVec2::ZERO {
                u.length().min(v.length()) * 0.5
            } else {
                (d.text_at - centre).length()
            }
            .max(height * 2.0);
            let (s, t) = (u.y.atan2(u.x), v.y.atan2(v.x));
            // The smaller way round, anticlockwise.
            let (from, to) = if (t - s).rem_euclid(std::f64::consts::TAU) <= std::f64::consts::PI {
                (s, s + (t - s).rem_euclid(std::f64::consts::TAU))
            } else {
                (t, t + (s - t).rem_euclid(std::f64::consts::TAU))
            };
            let mid = (from + to) * 0.5;
            Some(DimShape {
                lines: Vec::new(),
                arc: Some((centre, r, from, to)),
                at: centre + DVec2::new(mid.cos(), mid.sin()) * (r + height * 1.2),
                angle: 0.0,
                height,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::drawing::{EntityRef, Part};

    fn drawing() -> Drawing {
        let mut d = Drawing::new();
        let cut = d.add_layer("CUT");
        if let Some(l) = d.layers.iter_mut().find(|l| l.id == cut) {
            l.color = ColorRef::Index(1);
            l.linetype = "DASHED".into();
        }
        d.current_layer = cut;
        let line = d.add_curve(Curve2D::Line {
            a: DVec2::new(0.0, 0.0),
            b: DVec2::new(0.04, 0.0),
        });
        d.add_curve(Curve2D::Circle {
            c: DVec2::new(0.02, 0.01),
            r: 0.005,
        });
        // Clockwise: written from its other end.
        d.add_curve(Curve2D::Arc {
            c: DVec2::ZERO,
            r: 0.01,
            start: std::f64::consts::FRAC_PI_2,
            sweep: -std::f64::consts::FRAC_PI_2,
        });
        d.add_curve(Curve2D::Polyline {
            verts: vec![
                (DVec2::new(0.0, 0.02), 0.0),
                (DVec2::new(0.01, 0.02), 1.0),
                (DVec2::new(0.02, 0.02), 0.0),
            ],
            closed: false,
        });
        d.add_curve(Curve2D::Ellipse {
            c: DVec2::new(0.05, 0.05),
            major: DVec2::new(0.01, 0.0),
            ratio: 0.5,
            start: 0.0,
            sweep: std::f64::consts::TAU,
        });
        d.current_layer = kreate_scene::drawing::LayerId(0);
        d.add(EntityKind::Text(Text {
            at: DVec2::new(0.0, -0.01),
            height: 0.0025,
            rotation: 0.0,
            content: "50% PLATE".into(),
            align: TextAlign::Center,
            font: String::new(),
        }));
        d.add(EntityKind::Dimension(Dimension {
            kind: DimKind::Horizontal,
            refs: vec![
                EntityRef::at(line, Part::Start),
                EntityRef::at(line, Part::End),
            ],
            text_at: DVec2::new(0.02, -0.008),
            style: String::new(),
            driving: true,
            value: 0.04,
            text: None,
            tolerance: None,
        }));
        let guide = d.add_curve(Curve2D::Line {
            a: DVec2::new(-1.0, -1.0),
            b: DVec2::new(1.0, 1.0),
        });
        if let Some(e) = d.entity_mut(guide) {
            e.construction = true;
        }
        d
    }

    /// What is written in millimetres reads back as the same drawing, in
    /// metres: each curve as itself where R12 has one, the ellipse as a
    /// closed polyline on it, the dimension drawn out, construction left
    /// out.
    #[test]
    fn a_drawing_goes_out_and_comes_back_in_the_same_place() {
        let d = drawing();
        let text = write(&d, 1e-3);
        assert!(text.contains("AC1009") && text.contains("$INSUNITS\n70\n4\n"));
        assert!(text.contains("50%%% PLATE"), "the per cent sign escaped");
        // One dimension, from end to end, with its picture beside it.
        assert_eq!(text.matches("\nDIMENSION\n").count(), 1);
        let from = text.find("\nDIMENSION\n").expect("the dimension");
        let own = &text[from..];
        for part in ["\n2\n*D1\n", "\n13\n0\n23\n0\n", "\n14\n40\n24\n0\n"] {
            assert!(own.contains(part), "{part:?} in {own}");
        }
        let doc = crate::dxf_read::parse_dxf(&text, "back").expect("reads");
        let back = doc
            .objects()
            .find_map(|(_, o)| o.drawing.as_deref())
            .expect("a drawing");
        let curves: Vec<&Curve2D> = back
            .entities
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Curve(c) => Some(c),
                _ => None,
            })
            .collect();
        let near = |a: DVec2, b: DVec2| (a - b).length() < 1e-8;
        assert!(curves.iter().any(|c| matches!(c, Curve2D::Line { a, b }
            if near(*a, DVec2::ZERO) && near(*b, DVec2::new(0.04, 0.0)))));
        assert!(curves.iter().any(|c| matches!(c, Curve2D::Circle { c, r }
            if near(*c, DVec2::new(0.02, 0.01)) && (r - 0.005).abs() < 1e-9)));
        // The clockwise arc, anticlockwise from 0 to 90°.
        assert!(curves
            .iter()
            .any(|c| matches!(c, Curve2D::Arc { r, start, sweep, .. }
            if (r - 0.01).abs() < 1e-9 && start.abs() < 1e-6
                && (sweep - std::f64::consts::FRAC_PI_2).abs() < 1e-6)));
        // The bulged polyline keeps its bulge.
        assert!(curves
            .iter()
            .any(|c| matches!(c, Curve2D::Polyline { verts, .. }
            if verts.iter().any(|(_, b)| (b - 1.0).abs() < 1e-9))));
        // The ellipse, as a closed polyline every point of which is on it.
        let ellipse = curves
            .iter()
            .find_map(|c| match c {
                Curve2D::Polyline {
                    verts,
                    closed: true,
                } if verts.len() > 8 => Some(verts),
                _ => None,
            })
            .expect("the ellipse as a closed polyline");
        for (p, _) in ellipse {
            let q = *p - DVec2::new(0.05, 0.05);
            let on = (q.x / 0.01).powi(2) + (q.y / 0.005).powi(2);
            assert!((on - 1.0).abs() < 1e-3, "{p:?} is off the ellipse");
        }
        // The construction line is not there.
        assert!(!curves.iter().any(|c| matches!(c, Curve2D::Line { a, .. }
            if near(*a, DVec2::new(-1.0, -1.0)))));
        // The layer with its colour, and the dimensions' own.
        let cut = back.layers.iter().find(|l| l.name == "CUT").expect("CUT");
        assert_eq!(cut.color, ColorRef::Index(1));
        assert!(back.layers.iter().any(|l| l.name == DIM_LAYER));
        // The dimension's number, in millimetres.
        assert!(back.entities.iter().any(|e| matches!(&e.kind,
            EntityKind::Text(t) if t.content == "40")));
        // A layer's linetype and its frozen bit come back with it.
        let mut dashed = drawing();
        if let Some(l) = dashed.layers.iter_mut().find(|l| l.name == "CUT") {
            l.linetype = "HIDDEN".into();
            l.frozen = true;
        }
        let again = crate::dxf_read::parse_dxf(&write(&dashed, 1e-3), "back").expect("reads");
        let again = again
            .objects()
            .find_map(|(_, o)| o.drawing.as_deref())
            .expect("a drawing");
        let cut = again.layers.iter().find(|l| l.name == "CUT").expect("CUT");
        assert_eq!((cut.linetype.as_str(), cut.frozen), ("HIDDEN", true));
        // And the note as it was written, its per cent sign one sign.
        assert!(back.entities.iter().any(|e| matches!(&e.kind,
            EntityKind::Text(t) if t.content == "50% PLATE")));
    }

    /// Text goes out in ASCII, which is all an R12 file holds, and comes
    /// back the same: a degree, a diameter, Hangul. A dimension's own
    /// codes are written once, not escaped again.
    #[test]
    fn text_that_is_not_ascii_goes_out_coded_and_comes_back() {
        assert_eq!(escape("UP 90° R2"), "UP 90%%d R2");
        assert_eq!(
            escape("브래킷 Ø5 ±0.1 50%"),
            "\\U+BE0C\\U+B798\\U+D0B7 %%c5 %%p0.1 50%%%"
        );
        assert_eq!(coded("%%c12"), "%%c12");
        let mut d = Drawing::new();
        d.add(EntityKind::Text(Text {
            at: DVec2::ZERO,
            height: 0.003,
            rotation: 0.0,
            content: "브래킷 90° 50%".into(),
            align: TextAlign::Left,
            font: String::new(),
        }));
        let text = write(&d, 1e-3);
        assert!(text.is_ascii(), "an R12 file is ASCII");
        let doc = crate::dxf_read::parse_dxf(&text, "back").expect("reads");
        let back = doc
            .objects()
            .find_map(|(_, o)| o.drawing.as_deref())
            .expect("a drawing");
        assert!(back.entities.iter().any(|e| matches!(&e.kind,
            EntityKind::Text(t) if t.content == "브래킷 90° 50%")));
    }

    #[test]
    fn a_dimension_says_its_value_its_tolerance_and_whether_it_drives() {
        use kreate_scene::drawing::Tolerance;
        let mut d = Dimension {
            kind: DimKind::Diameter,
            refs: Vec::new(),
            text_at: DVec2::ZERO,
            style: String::new(),
            driving: true,
            value: 0.012,
            text: None,
            tolerance: Some(Tolerance::Fit("H7".into())),
        };
        assert_eq!(dimension_text(&d, 1e-3), "%%c12 H7");
        d.kind = DimKind::Horizontal;
        d.tolerance = Some(Tolerance::Symmetric(0.0001));
        d.driving = false;
        assert_eq!(dimension_text(&d, 1e-3), "(12%%p0.1)");
        d.kind = DimKind::Angular;
        d.value = std::f64::consts::FRAC_PI_4;
        d.tolerance = None;
        d.driving = true;
        assert_eq!(dimension_text(&d, 1e-3), "45%%d");
    }

    /// The number is left to the program that opens it, whatever is said
    /// about it; one that is not what is measured stays as it is.
    #[test]
    fn the_number_of_a_dimension_is_its_programs_to_put_in() {
        for (words, value, [before, after], is) in [
            ("40", 40.0, ["", ""], "<>"),
            ("40.13", 40.128, ["", ""], "<>"),
            ("%%c12 H7", 12.0, ["%%c", ""], "<> H7"),
            ("12 H7", 12.0, ["%%c", ""], "12 H7"),
            ("%%c12", 12.0, ["", ""], "%%c<>"),
            ("4x R2.5", 2.5, ["R", ""], "4x <>"),
            ("45%%d", 45.0, ["", "%%d"], "<>"),
            ("2x 30 (=60)", 60.0, ["", ""], "2x 30 (=<>)"),
            ("SEE NOTE 4", 40.0, ["", ""], "SEE NOTE 4"),
        ] {
            assert_eq!(with_number(words, value, before, after), is, "{words}");
        }
    }

    #[test]
    fn a_colour_r12_cannot_hold_is_the_nearest_it_can() {
        assert_eq!(aci(&ColorRef::Rgb([250, 10, 5])), Some(1));
        assert_eq!(aci(&ColorRef::Rgb([120, 130, 125])), Some(8));
        assert_eq!(aci(&ColorRef::ByLayer), None);
    }
}
