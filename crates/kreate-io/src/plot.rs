//! A drawing as marks on white paper: strokes with their weight, colour and
//! dashes, and words. What a page of a PDF is made of, what the screen shows
//! of a sheet, and, drawn into pixels here, a picture of one.

use kreate_geom2d::{Curve2D, DVec2};
use kreate_scene::drawing::{
    ColorRef, Drawing, EntityKind, LinetypeRef, Lineweight, Text, TextAlign,
};

/// How far a curve's strokes stray from it on paper: a hundredth of a
/// millimetre, under what a printer resolves.
const CHORD: f64 = 1e-5;

/// How a mark is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    pub colour: [u8; 3],
    /// How wide the pen is, in metres of paper.
    pub width: f64,
    /// Dash, gap, dash and so on, in metres of paper; empty for a line
    /// without gaps.
    pub dashes: Vec<f64>,
}

/// One thing on the paper, in metres of paper from its lower left corner.
#[derive(Clone, Debug)]
pub enum Mark {
    Stroke {
        points: Vec<DVec2>,
        /// Back to where it began.
        closed: bool,
        ink: Ink,
    },
    Words {
        text: Text,
        colour: [u8; 3],
    },
}

/// What is to be seen of a drawing on paper, in the order it is drawn.
/// Dimensions are drawn out as the DXF writer draws them.
pub fn marks(drawing: &Drawing) -> Vec<Mark> {
    let mut out = Vec::new();
    for e in &drawing.entities {
        if e.construction {
            continue;
        }
        let layer = drawing.layer(e.layer);
        if layer.is_some_and(|l| !l.on || l.frozen || !l.plot) {
            continue;
        }
        let colour = on_paper(match (&e.color, layer) {
            (ColorRef::ByLayer, Some(l)) => &l.color,
            (c, _) => c,
        });
        let weight = match (&e.lineweight, layer) {
            (Lineweight::Mm(w), _) => *w as f64,
            (_, Some(l)) => match l.lineweight {
                Lineweight::Mm(w) => w as f64,
                _ => 0.25,
            },
            _ => 0.25,
        };
        let width = weight * 1e-3;
        let linetype = match (&e.linetype, layer) {
            (LinetypeRef::Named(n), _) => n.to_uppercase(),
            (_, Some(l)) => l.linetype.to_uppercase(),
            _ => String::new(),
        };
        let (_, pattern) = crate::dxf_write::linetype_pattern(&linetype);
        let ink = Ink {
            colour,
            width,
            // A dot is a dash as long as the pen is wide.
            dashes: pattern
                .iter()
                .map(|v| (v.abs() * 1e-3).max(width))
                .collect(),
        };
        match &e.kind {
            // A point as a dot the pen's width.
            EntityKind::Point(p) => out.push(Mark::Stroke {
                points: vec![*p, *p],
                closed: false,
                ink,
            }),
            EntityKind::Curve(c) => out.extend(stroke(c, ink)),
            EntityKind::Text(t) => out.push(Mark::Words {
                text: t.clone(),
                colour,
            }),
            EntityKind::Dimension(d) => {
                let Some(shape) = crate::dxf_write::dimension_shape(drawing, d) else {
                    continue;
                };
                let ink = Ink {
                    dashes: Vec::new(),
                    ..ink
                };
                for [a, b] in &shape.lines {
                    out.extend(stroke(&Curve2D::Line { a: *a, b: *b }, ink.clone()));
                }
                if let Some((c, r, from, to)) = shape.arc {
                    let arc = Curve2D::Arc {
                        c,
                        r,
                        start: from,
                        sweep: to - from,
                    };
                    out.extend(stroke(&arc, ink));
                }
                out.push(Mark::Words {
                    text: Text {
                        at: shape.at,
                        height: shape.height,
                        rotation: shape.angle,
                        content: plain(&crate::dxf_write::dimension_text(d, 1e-3)),
                        align: TextAlign::Center,
                        font: String::new(),
                    },
                    colour,
                });
            }
        }
    }
    out
}

/// A curve stroked: a line as itself, anything curved as fine chords.
fn stroke(c: &Curve2D, ink: Ink) -> Option<Mark> {
    let points = match c {
        Curve2D::Line { a, b } => vec![*a, *b],
        _ => c.tessellate(CHORD),
    };
    (!points.is_empty()).then(|| Mark::Stroke {
        points,
        closed: c.is_closed(),
        ink,
    })
}

/// A colour as it is on white paper: AutoCAD's colour 7, white on a dark
/// screen, prints black, as every plotting program prints it.
fn on_paper(c: &ColorRef) -> [u8; 3] {
    match c {
        ColorRef::Rgb(rgb) => *rgb,
        ColorRef::Index(i) => match i {
            1 => [255, 0, 0],
            2 => [200, 160, 0],
            3 => [0, 150, 0],
            4 => [0, 150, 170],
            5 => [0, 0, 255],
            6 => [200, 0, 200],
            8 => [128, 128, 128],
            9 => [160, 160, 160],
            _ => [0, 0, 0],
        },
        ColorRef::ByLayer | ColorRef::ByBlock => [0, 0, 0],
    }
}

/// DXF's escapes as the characters they stand for.
pub(crate) fn plain(s: &str) -> String {
    s.replace("%%c", "Ø")
        .replace("%%d", "°")
        .replace("%%p", "±")
        .replace("%%%", "%")
        .replace("%%", "%")
}

/// Text as its letters' outlines on the paper, to be filled by the non-zero
/// rule — the font's own, which marks a counter by winding it the other way.
pub fn letters(t: &Text) -> Vec<Vec<DVec2>> {
    if t.content.trim().is_empty() {
        return Vec::new();
    }
    // Laid out in millimetres, where `f32` holds a letter's curves finely;
    // a capital stands seven tenths of the em.
    let size_mm = (t.height * 1e3 / 0.7) as f32;
    let align = match t.align {
        TextAlign::Left => kreate_mesh::text::Align::Left,
        TextAlign::Center => kreate_mesh::text::Align::Center,
        TextAlign::Right => kreate_mesh::text::Align::Right,
    };
    let Ok(layout) =
        kreate_mesh::text::layout(kreate_fonts::DEFAULT_FONT, &t.content, size_mm, align, 1.2)
    else {
        return Vec::new();
    };
    let (sin, cos) = t.rotation.sin_cos();
    let place = |p: &kreate_math::Vec2| {
        let (u, v) = (f64::from(p.x) * 1e-3, f64::from(p.y) * 1e-3);
        t.at + DVec2::new(u * cos - v * sin, u * sin + v * cos)
    };
    let contours = layout.contours.iter().filter(|c| !c.is_empty());
    contours.map(|c| c.iter().map(place).collect()).collect()
}

/// A drawing drawn into pixels: red, green, blue, a row after another from
/// the top.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// The part of the paper from `lo` to `hi`, in metres, at so many pixels to
/// a millimetre.
pub fn picture(drawing: &Drawing, lo: DVec2, hi: DVec2, per_mm: f64) -> Picture {
    let scale = per_mm * 1e3;
    let size = ((hi - lo) * scale)
        .round()
        .clamp(DVec2::ONE, DVec2::splat(16384.0));
    let (width, height) = (size.x as usize, size.y as usize);
    let mut p = Pixels {
        width,
        height,
        rgb: vec![255; width * height * 3],
    };
    // Pixels go down where the paper goes up.
    let on = |v: &DVec2| DVec2::new((v.x - lo.x) * scale, size.y - (v.y - lo.y) * scale);
    for mark in marks(drawing) {
        match mark {
            Mark::Stroke {
                points,
                closed,
                ink,
            } => {
                let mut points: Vec<DVec2> = points.iter().map(on).collect();
                if closed {
                    points.extend(points.first().copied());
                }
                // No thinner than can be made out.
                let half = (ink.width * scale * 0.5).max(0.45);
                let dashes: Vec<f64> = ink.dashes.iter().map(|d| d * scale).collect();
                for (a, b) in dashed(&points, &dashes) {
                    p.line(a, b, half, ink.colour);
                }
            }
            Mark::Words { text, colour } => {
                let outline: Vec<Vec<DVec2>> = letters(&text)
                    .iter()
                    .map(|c| c.iter().map(on).collect())
                    .collect();
                p.fill(&outline, colour);
            }
        }
    }
    Picture {
        width: width as u32,
        height: height as u32,
        rgb: p.rgb,
    }
}

/// A path's pieces between its gaps.
pub fn dashed(points: &[DVec2], dashes: &[f64]) -> Vec<(DVec2, DVec2)> {
    let pieces = points.windows(2).map(|w| (w[0], w[1]));
    let round: f64 = dashes.iter().sum();
    if dashes.is_empty() || round <= 1e-9 {
        return pieces.collect();
    }
    let mut out = Vec::new();
    // Which dash or gap it is in, and how much of that is left.
    let (mut at, mut left) = (0, dashes[0]);
    for (a, b) in pieces {
        let long = a.distance(b);
        let mut from = 0.0;
        while from < long {
            let to = (from + left).min(long);
            if at % 2 == 0 {
                out.push((a.lerp(b, from / long), a.lerp(b, to / long)));
            }
            left -= to - from;
            from = to;
            if left <= 1e-9 {
                at = (at + 1) % dashes.len();
                // A pattern of an odd number would turn gaps to dashes.
                left = dashes[at].max(1e-6);
            }
        }
    }
    out
}

struct Pixels {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Pixels {
    fn blend(&mut self, x: usize, y: usize, colour: [u8; 3], cover: f64) {
        let i = (y * self.width + x) * 3;
        for (p, c) in self.rgb[i..i + 3].iter_mut().zip(colour) {
            let v = f64::from(*p);
            *p = (v + (f64::from(c) - v) * cover).round() as u8;
        }
    }

    /// A line with round ends, `half` pixels to either side.
    fn line(&mut self, a: DVec2, b: DVec2, half: f64, colour: [u8; 3]) {
        let reach = half + 1.0;
        let (lo, hi) = (a.min(b) - reach, a.max(b) + reach);
        if hi.x < 0.0 || hi.y < 0.0 || lo.x > self.width as f64 || lo.y > self.height as f64 {
            return;
        }
        let d = b - a;
        let long2 = d.length_squared();
        let rows = lo.y.max(0.0) as usize..(hi.y.max(0.0).ceil() as usize).min(self.height);
        for y in rows {
            let cy = y as f64 + 0.5;
            // Only where the line is near this row, for a long slanted one.
            let (mut from, mut to) = (lo.x, hi.x);
            if d.y.abs() > 1e-9 {
                let at = |t: f64| a.x + d.x * t.clamp(0.0, 1.0);
                let (u, v) = (at((cy - reach - a.y) / d.y), at((cy + reach - a.y) / d.y));
                from = u.min(v) - reach;
                to = u.max(v) + reach;
            }
            let columns = from.max(0.0) as usize..(to.max(0.0).ceil() as usize).min(self.width);
            for x in columns {
                let p = DVec2::new(x as f64 + 0.5, cy);
                let t = if long2 > 0.0 {
                    ((p - a).dot(d) / long2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cover = (half + 0.5 - p.distance(a + d * t)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    self.blend(x, y, colour, cover);
                }
            }
        }
    }

    /// Outlines filled by the non-zero rule.
    fn fill(&mut self, contours: &[Vec<DVec2>], colour: [u8; 3]) {
        const ROWS: usize = 4;
        let points = || contours.iter().flatten();
        let lo = points().fold(DVec2::splat(f64::MAX), |m, p| m.min(*p));
        let hi = points().fold(DVec2::splat(f64::MIN), |m, p| m.max(*p));
        let (x0, x1) = (
            lo.x.max(0.0) as usize,
            (hi.x.max(0.0).ceil() as usize).min(self.width),
        );
        if x0 >= x1 {
            return;
        }
        let rows = lo.y.max(0.0) as usize..(hi.y.max(0.0).ceil() as usize).min(self.height);
        let mut cover = vec![0.0f64; x1 - x0];
        let mut crossings: Vec<(f64, i32)> = Vec::new();
        for y in rows {
            cover.fill(0.0);
            for k in 0..ROWS {
                let cy = y as f64 + (k as f64 + 0.5) / ROWS as f64;
                crossings.clear();
                for c in contours {
                    for (i, a) in c.iter().enumerate() {
                        let b = &c[(i + 1) % c.len()];
                        if (a.y <= cy) != (b.y <= cy) {
                            let x = a.x + (b.x - a.x) * (cy - a.y) / (b.y - a.y);
                            crossings.push((x, if b.y > a.y { 1 } else { -1 }));
                        }
                    }
                }
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut wound = 0;
                for w in crossings.windows(2) {
                    wound += w[0].1;
                    if wound == 0 {
                        continue;
                    }
                    let (from, to) = (w[0].0.max(x0 as f64), w[1].0.min(x1 as f64));
                    let mut x = from;
                    while x < to {
                        let end = (x.floor() + 1.0).min(to);
                        cover[x as usize - x0] += (end - x) / ROWS as f64;
                        x = end;
                    }
                }
            }
            for (i, c) in cover.iter().enumerate() {
                if *c > 0.0 {
                    self.blend(x0 + i, y, colour, c.min(1.0));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxfs_escapes_print_as_their_signs() {
        assert_eq!(plain("%%c12%%p0.1 45%%d"), "Ø12±0.1 45°");
    }

    /// A dashed line has its gaps, and goes on counting round a corner.
    #[test]
    fn dashes_go_on_round_a_corner() {
        let path = [DVec2::ZERO, DVec2::new(5.0, 0.0), DVec2::new(5.0, 5.0)];
        let got = dashed(&path, &[4.0, 2.0]);
        let want = [
            (DVec2::ZERO, DVec2::new(4.0, 0.0)),
            (DVec2::new(5.0, 1.0), DVec2::new(5.0, 5.0)),
        ];
        assert_eq!(got.len(), 2, "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(
                g.0.distance(w.0) < 1e-9 && g.1.distance(w.1) < 1e-9,
                "{got:?}"
            );
        }
        assert_eq!(dashed(&path, &[]).len(), 2);
    }

    /// A picture has the lines where they are and as wide as they are, the
    /// right way up, and letters filled with their holes left open.
    #[test]
    fn a_picture_is_the_paper() {
        let mut d = Drawing::new();
        d.add_curve(Curve2D::Line {
            a: DVec2::new(0.01, 0.005),
            b: DVec2::new(0.09, 0.005),
        });
        d.add(EntityKind::Text(Text {
            at: DVec2::new(0.02, 0.02),
            height: 0.02,
            rotation: 0.0,
            content: "O".into(),
            align: TextAlign::Left,
            font: String::new(),
        }));
        let p = picture(&d, DVec2::ZERO, DVec2::new(0.1, 0.05), 10.0);
        assert_eq!((p.width, p.height), (1000, 500));
        let at = |x_mm: f64, y_mm: f64| {
            let (x, y) = ((x_mm * 10.0) as usize, 499 - (y_mm * 10.0) as usize);
            p.rgb[(y * 1000 + x) * 3]
        };
        assert!(at(50.0, 5.0) < 80, "the line");
        assert_eq!(at(5.0, 5.0), 255, "and not before it begins");
        assert_eq!(at(50.0, 7.0), 255);
        // The O: black at its sides, white in its middle.
        let row: Vec<u8> = (200..500)
            .map(|x| p.rgb[((499 - 300) * 1000 + x) * 3])
            .collect();
        let dark = row.windows(2).filter(|w| w[0] > 128 && w[1] <= 128).count();
        assert_eq!(dark, 2, "two sides with a hole between");
    }
}
