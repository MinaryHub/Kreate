//! What draws on a sheet, in millimetres of paper: lines, words, sizes with
//! their arrows, and the signs a workshop reads — depth, counterbore, surface
//! finish, geometrical tolerances — which few fonts have and so are drawn.

use std::f64::consts::{FRAC_PI_2, TAU};

use kreate_geom2d::{Curve2D, DVec2};
use kreate_scene::drawing::{
    ColorRef, Drawing, EntityId, EntityKind, LayerId, Lineweight, Text, TextAlign,
};
use kreate_scene::sheet::{Characteristic, Condition, Finishing, SizeKind};

/// Metres in a millimetre: the drawing holds metres.
pub(super) const MM: f64 = 1e-3;

/// The layers of a sheet.
pub(super) struct Layers {
    pub border: LayerId,
    pub visible: LayerId,
    pub hidden: LayerId,
    /// The outline of what is cut, which is drawn heaviest, and the lines
    /// that fill it.
    pub cut: LayerId,
    pub hatch: LayerId,
    pub centre: LayerId,
    pub dim: LayerId,
    pub text: LayerId,
    /// Of a building: its signs and its elevations; what is beyond a cut; and
    /// the lines it is set out by.
    pub sign: LayerId,
    pub beyond: LayerId,
    pub grid: LayerId,
}

impl Layers {
    /// Those of a building are made for one only.
    pub fn of(d: &mut Drawing, building: bool) -> Layers {
        let mut layer = |name: &str, colour: u8, linetype: &str, weight: f32| {
            let id = d.add_layer(name);
            if let Some(l) = d.layers.iter_mut().find(|l| l.id == id) {
                l.color = ColorRef::Index(colour);
                l.linetype = linetype.into();
                l.lineweight = Lineweight::Mm(weight);
            }
            id
        };
        let mut layers = Layers {
            border: layer("BORDER", 7, "CONTINUOUS", 0.7),
            visible: layer("VISIBLE", 7, "CONTINUOUS", 0.5),
            hidden: layer("HIDDEN", 7, "HIDDEN", 0.25),
            cut: layer("SECTION", 7, "CONTINUOUS", 0.7),
            hatch: layer("HATCH", 8, "CONTINUOUS", 0.13),
            centre: layer("CENTER", 7, "CONTINUOUS", 0.18),
            dim: layer("DIM", 7, "CONTINUOUS", 0.18),
            text: layer("TEXT", 7, "CONTINUOUS", 0.25),
            sign: LayerId(0),
            beyond: LayerId(0),
            grid: LayerId(0),
        };
        if building {
            layers.sign = layer("SYMBOL", 7, "CONTINUOUS", 0.25);
            layers.beyond = layer("BEYOND", 7, "CONTINUOUS", 0.13);
            layers.grid = layer("GRID", 7, "CONTINUOUS", 0.13);
        }
        layers
    }
}

/// A size as a drafting program takes one: what it is drawn with, and what
/// it measures, so it can be told again there.
#[derive(Clone, Debug)]
pub struct SizeMark {
    pub kind: SizeKind,
    /// What it measures, in millimetres of paper: two points; a circle's
    /// middle and a point of it; or an angle's corner and a point each way.
    pub points: Vec<DVec2>,
    /// A point its line goes through, and the middle of its number.
    pub line: DVec2,
    pub text_at: DVec2,
    /// Its words, `<>` standing for the number.
    pub text: String,
    /// What a millimetre of the paper is, in the unit it is written in.
    pub factor: f64,
    /// What it is drawn with.
    pub drawn: Vec<EntityId>,
}

/// A sign or a word of a callout.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Bit {
    Word(String),
    /// ⌴, ⌵ and ↧.
    Bore,
    Sink,
    Deep,
}

/// How wide words are at a height, in millimetres.
pub(super) fn width(words: &str, height: f64) -> f64 {
    // A capital stands seven tenths of the em, as in the PDF.
    kreate_mesh::text::layout(
        kreate_fonts::DEFAULT_FONT,
        words,
        (height / 0.7) as f32,
        kreate_mesh::text::Align::Left,
        1.2,
    )
    .map_or(words.chars().count() as f64 * height * 0.8, |l| {
        f64::from(l.width)
    })
}

/// The words of a size: its number with what goes about it, and a tolerance
/// that is written small beside it, one line over the other.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Words {
    pub main: String,
    pub stack: Option<(String, String)>,
}

impl Words {
    pub fn width(&self, height: f64) -> f64 {
        let stack = self.stack.as_ref().map_or(0.0, |(a, b)| {
            width(a, height * 0.65).max(width(b, height * 0.65)) + height * 0.3
        });
        width(&self.main, height) + stack
    }
}

impl From<String> for Words {
    fn from(main: String) -> Self {
        Words { main, stack: None }
    }
}

/// How many millimetres of paper something drawn is from a place.
pub(super) fn off(kind: &EntityKind, at: DVec2) -> f64 {
    let line = |a: DVec2, b: DVec2| {
        let d = b - a;
        let t = (at - a).dot(d) / d.length_squared().max(1e-18);
        at.distance(a + d * t.clamp(0.0, 1.0))
    };
    match kind {
        EntityKind::Curve(c) => {
            let points: Vec<DVec2> = c.tessellate(1e-4).iter().map(|p| *p / MM).collect();
            let along = points.windows(2).map(|w| line(w[0], w[1]));
            let round = c
                .is_closed()
                .then(|| line(points[points.len() - 1], points[0]));
            along.chain(round).fold(f64::MAX, f64::min)
        }
        EntityKind::Text(t) => {
            let (h, along) = (t.height / MM, DVec2::from_angle(t.rotation));
            let w = width(&t.content, h);
            let from = match t.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => -0.5,
                TextAlign::Right => -1.0,
            } * w;
            let d = at - t.at / MM;
            let p = DVec2::new(d.dot(along) - from, d.dot(along.perp()));
            p.distance(p.clamp(DVec2::ZERO, DVec2::new(w, h)))
        }
        EntityKind::Point(p) => at.distance(*p / MM),
        EntityKind::Dimension(_) => f64::MAX,
    }
}

/// Draws on a sheet in millimetres of paper.
pub(super) struct Pen<'a> {
    pub d: &'a mut Drawing,
    /// How tall the words about the parts are.
    pub height: f64,
    pub sizes: Vec<SizeMark>,
    /// The box about what was drawn since [`Pen::begin`], and the entities.
    since: usize,
}

impl<'a> Pen<'a> {
    pub fn new(d: &'a mut Drawing, height: f64) -> Pen<'a> {
        Pen {
            d,
            height,
            sizes: Vec::new(),
            since: 0,
        }
    }

    /// Starts something whose lines are asked for after.
    pub fn begin(&mut self) {
        self.since = self.d.entities.len();
    }

    /// The entities drawn since then.
    pub fn drawn(&self) -> std::ops::Range<usize> {
        self.since..self.d.entities.len()
    }

    /// What was drawn since then red, whatever its layer has.
    pub fn redden(&mut self) {
        for e in &mut self.d.entities[self.since..] {
            e.color = ColorRef::Index(1);
        }
    }

    /// The box about what was drawn since then, words and all.
    pub fn extent(&self) -> Option<(DVec2, DVec2)> {
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = DVec2::splat(f64::NEG_INFINITY);
        for e in &self.d.entities[self.since..] {
            let mut add = |p: DVec2| {
                lo = lo.min(p / MM);
                hi = hi.max(p / MM);
            };
            match &e.kind {
                EntityKind::Curve(c) => c.tessellate(1e-4).into_iter().for_each(add),
                EntityKind::Text(t) => {
                    let w = width(&t.content, t.height / MM) * MM;
                    let from = match t.align {
                        TextAlign::Left => 0.0,
                        TextAlign::Center => -0.5,
                        TextAlign::Right => -1.0,
                    } * w;
                    let along = DVec2::from_angle(t.rotation);
                    for (u, v) in [(from, 0.0), (from + w, 0.0), (from, t.height)] {
                        add(t.at + along * u + along.perp() * v);
                    }
                    add(t.at + along * (from + w) + along.perp() * t.height);
                }
                EntityKind::Point(p) => add(*p),
                EntityKind::Dimension(_) => {}
            }
        }
        lo.is_finite().then_some((lo, hi))
    }

    pub fn line(&mut self, layer: LayerId, a: DVec2, b: DVec2) {
        if (a - b).length() < 1e-9 {
            return;
        }
        self.d.current_layer = layer;
        self.d.add_curve(Curve2D::Line {
            a: a * MM,
            b: b * MM,
        });
    }

    /// Lines from point to point, and back to the first when `closed`.
    pub fn path(&mut self, layer: LayerId, points: &[DVec2], closed: bool) {
        for w in points.windows(2) {
            self.line(layer, w[0], w[1]);
        }
        if let (true, [first, .., last]) = (closed, points) {
            self.line(layer, *last, *first);
        }
    }

    pub fn circle(&mut self, layer: LayerId, c: DVec2, r: f64) {
        if r <= 1e-6 {
            return;
        }
        self.d.current_layer = layer;
        self.d.add_curve(Curve2D::Circle {
            c: c * MM,
            r: r * MM,
        });
    }

    pub fn arc(&mut self, layer: LayerId, c: DVec2, r: f64, start: f64, sweep: f64) {
        if r <= 1e-6 || sweep.abs() <= 1e-7 {
            return;
        }
        if (sweep.abs() - TAU).abs() < 1e-4 {
            return self.circle(layer, c, r);
        }
        self.d.current_layer = layer;
        self.d.add_curve(Curve2D::Arc {
            c: c * MM,
            r: r * MM,
            start,
            sweep,
        });
    }

    /// A chain line, long and short by turns, that ends as it starts: an axis,
    /// a pitch circle's chords, where a cut goes.
    pub fn chain(&mut self, layer: LayerId, a: DVec2, b: DVec2) {
        let len = a.distance(b);
        if len < 1e-6 {
            return;
        }
        // As many whole repeats as go in, stretched to end on a long dash.
        let (long, short, gap) = (6.0, 1.2, 1.2);
        let repeat = long + short + 2.0 * gap;
        let n = ((len - long) / repeat).round().max(0.0);
        let k = len / (n * repeat + long);
        let dir = (b - a) / len;
        let mut s = 0.0;
        for i in 0..=n as usize {
            self.line(layer, a + dir * s, a + dir * (s + long * k));
            s += (long + gap) * k;
            if i < n as usize {
                self.line(layer, a + dir * s, a + dir * (s + short * k));
                s += (short + gap) * k;
            }
        }
    }

    /// The same round a circle.
    pub fn chain_circle(&mut self, layer: LayerId, c: DVec2, r: f64) {
        let round = TAU * r;
        let n = (round / 9.6).round().max(3.0);
        let each = TAU / n;
        for i in 0..n as usize {
            let at = each * i as f64;
            self.arc(layer, c, r, at, each * 0.625);
            self.arc(layer, c, r, at + each * 0.75, each * 0.125);
        }
    }

    pub fn rect(&mut self, layer: LayerId, a: DVec2, b: DVec2) {
        let c = [a, DVec2::new(b.x, a.y), b, DVec2::new(a.x, b.y)];
        self.path(layer, &c, true);
    }

    pub fn text(&mut self, layer: LayerId, at: DVec2, height: f64, words: &str, align: TextAlign) {
        self.text_turned(layer, at, height, words, align, 0.0);
    }

    pub fn text_turned(
        &mut self,
        layer: LayerId,
        at: DVec2,
        height: f64,
        words: &str,
        align: TextAlign,
        rotation: f64,
    ) {
        if words.trim().is_empty() {
            return;
        }
        self.d.current_layer = layer;
        self.d.add(EntityKind::Text(Text {
            at: at * MM,
            height: height * MM,
            rotation,
            content: words.to_string(),
            align,
            font: String::new(),
        }));
    }

    /// Words no wider than there is room for: smaller, when they would be.
    pub fn text_in(
        &mut self,
        layer: LayerId,
        at: DVec2,
        height: f64,
        words: &str,
        align: TextAlign,
        room: f64,
    ) {
        let w = width(words, height);
        let height = if w > room {
            height * (room / w).max(0.4)
        } else {
            height
        };
        self.text(layer, at, height, words, align);
    }

    /// An open arrowhead at `tip`, pointing along `dir`.
    pub fn arrow(&mut self, layer: LayerId, tip: DVec2, dir: DVec2) {
        let long = self.height;
        let back = -dir * long;
        let side = dir.perp() * long * 0.18;
        self.line(layer, tip, tip + back + side);
        self.line(layer, tip, tip + back - side);
    }

    /// The words of a size with their middle at `at`, along `angle`.
    fn words(&mut self, layer: LayerId, at: DVec2, words: &Words, angle: f64) {
        let h = self.height;
        let along = DVec2::from_angle(angle);
        let start = at - along * words.width(h) * 0.5;
        self.text_turned(layer, start, h, &words.main, TextAlign::Left, angle);
        if let Some((over, under)) = &words.stack {
            let x = start + along * (width(&words.main, h) + h * 0.3);
            let up = along.perp();
            let small = h * 0.65;
            self.text_turned(
                layer,
                x + up * h * 0.55,
                small,
                over,
                TextAlign::Left,
                angle,
            );
            self.text_turned(
                layer,
                x - up * h * 0.3,
                small,
                under,
                TextAlign::Left,
                angle,
            );
        }
    }

    /// A length from `a` to `b` along `along`, its line through `level`, its
    /// words over the middle of it or where `level` has them, and outside it
    /// when they do not go in. Returns the box of the words.
    #[allow(clippy::too_many_arguments)]
    pub fn length(
        &mut self,
        layer: LayerId,
        kind: SizeKind,
        a: DVec2,
        b: DVec2,
        level: DVec2,
        words: &Words,
        factor: f64,
    ) -> (DVec2, DVec2) {
        let first = self.d.entities.len();
        let h = self.height;
        let along = match kind {
            SizeKind::Vertical => DVec2::Y,
            SizeKind::Horizontal => DVec2::X,
            _ => {
                let d = (b - a).normalize_or(DVec2::X);
                // Read from the bottom or the right.
                if d.x < -1e-9 || (d.x.abs() <= 1e-9 && d.y < 0.0) {
                    -d
                } else {
                    d
                }
            }
        };
        let across = along.perp();
        let foot = |p: DVec2| p + across * (level - p).dot(across);
        let (mut p, mut q) = (a, b);
        if (q - p).dot(along) < 0.0 {
            std::mem::swap(&mut p, &mut q);
        }
        let (fp, fq) = (foot(p), foot(q));
        for (from, to) in [(p, fp), (q, fq)] {
            let away = to - from;
            if away.length() > 1.5 {
                let way = away.normalize();
                self.line(layer, from + way, to + way * 1.5);
            }
        }
        let long = fp.distance(fq);
        let wide = words.width(h);
        let inside = long >= h * 3.0;
        if inside {
            self.line(layer, fp, fq);
            self.arrow(layer, fp, -along);
            self.arrow(layer, fq, along);
        } else {
            // No room for the arrows between: they come from outside.
            self.line(layer, fp - along * h * 2.0, fq + along * h * 2.0);
            self.arrow(layer, fp, along);
            self.arrow(layer, fq, -along);
        }
        let middle = (fp + fq) * 0.5;
        // Where along it the words were asked to be.
        let asked = (level - middle).dot(along);
        let at = if asked.abs() > 1e-6 {
            let beyond = asked.abs() + wide * 0.5 - long * 0.5;
            if beyond > 0.0 && inside {
                let end = if asked > 0.0 { fq } else { fp };
                self.line(
                    layer,
                    end,
                    middle + along * (asked + asked.signum() * wide * 0.5),
                );
            }
            middle + along * asked
        } else if wide + 0.5 <= long {
            middle
        } else {
            let from = if inside { 0.8 } else { h * 2.0 };
            let at = fq + along * (from + wide * 0.5);
            self.line(layer, fq, fq + along * (from + wide));
            at
        } + across * h * 0.4;
        let angle = along.y.atan2(along.x);
        self.words(layer, at, words, angle);
        self.mark(
            kind,
            vec![a, b],
            middle,
            at + across * h * 0.5,
            words,
            factor,
            first,
        );
        let (u, v) = (along * wide * 0.5, across * h);
        let corners = [at - u, at + u, at - u + v, at + u + v];
        corners.iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        )
    }

    /// The width across a circle or out to it, its words at `at`: a line from
    /// there to the rim, and on through the middle when they are inside.
    #[allow(clippy::too_many_arguments)]
    pub fn round(
        &mut self,
        layer: LayerId,
        kind: SizeKind,
        centre: DVec2,
        radius: f64,
        at: DVec2,
        words: &Words,
        factor: f64,
    ) {
        let first = self.d.entities.len();
        let h = self.height;
        let way = (at - centre).normalize_or(DVec2::from_angle(0.8));
        let rim = centre + way * radius;
        let wide = words.width(h);
        let side = if way.x < 0.0 { -1.0 } else { 1.0 };
        if at.distance(centre) > radius {
            // From outside, with a level end for the words to stand on.
            self.line(layer, rim, at);
            self.arrow(layer, rim, -way);
            self.line(layer, at, at + DVec2::X * side * (wide + 1.0));
            if kind == SizeKind::Radius {
                self.line(layer, centre, rim);
            }
            let middle = at + DVec2::new(side * (wide * 0.5 + 0.5), h * 0.35);
            self.words(layer, middle, words, 0.0);
        } else {
            let from = if kind == SizeKind::Diameter {
                centre - way * radius
            } else {
                centre
            };
            self.line(layer, from, rim);
            self.arrow(layer, rim, way);
            if kind == SizeKind::Diameter {
                self.arrow(layer, from, -way);
            }
            let mut angle = way.y.atan2(way.x);
            if angle > FRAC_PI_2 + 1e-9 || angle <= -FRAC_PI_2 + 1e-9 {
                angle += std::f64::consts::PI;
            }
            let up = DVec2::from_angle(angle).perp();
            self.words(layer, at + up * h * 0.4, words, angle);
        }
        self.mark(kind, vec![centre, rim], rim, at, words, factor, first);
    }

    /// The angle at `corner` between the ways to `a` and `b`, its arc through
    /// `at`, where its words are.
    pub fn angle(
        &mut self,
        layer: LayerId,
        corner: DVec2,
        a: DVec2,
        b: DVec2,
        at: DVec2,
        words: &Words,
    ) {
        let first = self.d.entities.len();
        let h = self.height;
        let (u, v) = (
            (a - corner).normalize_or(DVec2::X),
            (b - corner).normalize_or(DVec2::Y),
        );
        let radius = at.distance(corner).max(h * 2.0);
        let (from, to) = (u.y.atan2(u.x), v.y.atan2(v.x));
        // The smaller way round, anticlockwise.
        let turn = (to - from).rem_euclid(TAU);
        let (from, turn) = if turn <= std::f64::consts::PI {
            (from, turn)
        } else {
            (to, TAU - turn)
        };
        self.arc(layer, corner, radius, from, turn);
        for (p, way, tip) in [(a, u, from), (b, v, from + turn)] {
            // The lines it is between, carried on to it.
            let far = p.distance(corner);
            if far + 1.0 < radius {
                self.line(layer, p + way, corner + way * (radius + 1.5));
            }
            let _ = tip;
        }
        if turn * radius > h * 2.5 {
            let lean = h * 0.5 / radius;
            for (tip, sign) in [(from, -1.0), (from + turn, 1.0)] {
                let on = DVec2::from_angle(tip);
                let way = DVec2::from_angle(tip - sign * lean).perp() * sign;
                self.arrow(layer, corner + on * radius, way);
            }
        }
        let middle = DVec2::from_angle(from + turn * 0.5);
        let out = corner + middle * (radius + h * 0.6);
        let wide = words.width(h);
        // Beside the arc whichever way it bulges.
        let at = out
            + DVec2::new(
                middle.x * wide * 0.5,
                h * 0.5 * middle.y - h * 0.5 + middle.y.min(0.0) * h * 0.5,
            );
        self.words(layer, at, words, 0.0);
        self.mark(
            SizeKind::Angle,
            vec![corner, a, b],
            corner + middle * radius,
            at,
            words,
            1.0,
            first,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn mark(
        &mut self,
        kind: SizeKind,
        points: Vec<DVec2>,
        line: DVec2,
        text_at: DVec2,
        words: &Words,
        factor: f64,
        first: usize,
    ) {
        let mut text = words.main.clone();
        if let Some((over, under)) = &words.stack {
            text += &format!(" {over}/{under}");
        }
        let drawn = self.d.entities[first..].iter().map(|e| e.id).collect();
        self.sizes.push(SizeMark {
            kind,
            points,
            line,
            text_at,
            text,
            factor,
            drawn,
        });
    }

    /// How wide a line of a callout is.
    pub fn bits_width(&self, bits: &[Bit]) -> f64 {
        let h = self.height;
        bits.iter()
            .map(|b| match b {
                Bit::Word(w) => width(w, h),
                Bit::Bore | Bit::Sink => h * 1.6,
                Bit::Deep => h * 1.2,
            })
            .sum()
    }

    /// A line of a callout, from the left, on the line `at` is on.
    pub fn bits(&mut self, layer: LayerId, at: DVec2, bits: &[Bit]) {
        let h = self.height;
        let mut x = at.x;
        for b in bits {
            let p = |u: f64, v: f64| DVec2::new(x + u * h, at.y + v * h);
            match b {
                Bit::Word(w) => {
                    self.text(layer, DVec2::new(x, at.y), h, w, TextAlign::Left);
                    x += width(w, h);
                }
                Bit::Bore => {
                    let u = [p(0.0, 0.75), p(0.0, 0.1), p(1.2, 0.1), p(1.2, 0.75)];
                    self.path(layer, &u, false);
                    x += h * 1.6;
                }
                Bit::Sink => {
                    let v = [p(0.0, 0.8), p(0.6, 0.1), p(1.2, 0.8)];
                    self.path(layer, &v, false);
                    x += h * 1.6;
                }
                Bit::Deep => {
                    self.line(layer, p(0.0, 0.95), p(0.8, 0.95));
                    self.line(layer, p(0.4, 0.95), p(0.4, 0.0));
                    self.path(layer, &[p(0.15, 0.35), p(0.4, 0.0), p(0.65, 0.35)], false);
                    x += h * 1.2;
                }
            }
        }
    }

    /// A line from `from` to what it is about at `tip`, with an arrow on it.
    pub fn leader(&mut self, layer: LayerId, from: DVec2, tip: DVec2) {
        let way = (tip - from).normalize_or_zero();
        if way != DVec2::ZERO {
            self.line(layer, from, tip);
            self.arrow(layer, tip, way);
        }
    }

    /// ISO 21920's sign for a surface, standing on `foot`, with its Ra.
    pub fn finish(&mut self, layer: LayerId, foot: DVec2, how: Finishing, words: &str) {
        let h = self.height * 1.4;
        let p = |u: f64, v: f64| foot + DVec2::new(u, v) * h;
        let k = 60f64.to_radians().tan().recip();
        // The short leg and the long one, 60° from the surface.
        self.path(layer, &[p(-k, 1.0), p(0.0, 0.0), p(2.1 * k, 2.1)], false);
        match how {
            Finishing::Machined => self.line(layer, p(-k, 1.0), p(k, 1.0)),
            Finishing::Unmachined => self.circle(layer, p(0.0, 0.66), h * 0.33),
            Finishing::Any => {}
        }
        let wide = width(words, self.height) + 1.0;
        self.line(
            layer,
            p(2.1 * k, 2.1),
            p(2.1 * k, 2.1) + DVec2::new(wide, 0.0),
        );
        let at = p(2.1 * k, 2.1) + DVec2::new(0.5, -self.height * 1.35);
        self.text(layer, at, self.height, words, TextAlign::Left);
    }

    /// The letter a surface is called by, boxed, on a triangle that stands on
    /// `foot` and points back along `out`.
    pub fn datum(&mut self, layer: LayerId, foot: DVec2, at: DVec2, letter: &str) {
        let h = self.height;
        let out = (at - foot).normalize_or(DVec2::Y);
        let side = out.perp() * h * 0.6;
        let top = foot + out * h;
        self.path(layer, &[foot + side, foot - side, top], true);
        let half = h * 0.9;
        let from = at - out * half;
        if (from - top).dot(out) > 0.0 {
            self.line(layer, top, from);
        }
        let half = DVec2::splat(half);
        self.rect(layer, at - half, at + half);
        self.text(
            layer,
            at - DVec2::new(0.0, h * 0.5),
            h,
            letter,
            TextAlign::Center,
        );
    }

    /// A geometrical tolerance's frame, from its lower left corner. Returns
    /// how wide and how high it is.
    pub fn frame(
        &mut self,
        layer: LayerId,
        at: DVec2,
        what: Characteristic,
        tolerance: &str,
        condition: Condition,
        datums: &[String],
    ) -> DVec2 {
        let h = self.height;
        let tall = h * 2.0;
        let ring = if condition == Condition::None {
            0.0
        } else {
            h * 1.7
        };
        let mut cells = vec![tall, width(tolerance, h) + ring + h];
        cells.extend(datums.iter().map(|d| (width(d, h) + h).max(tall)));
        let size = DVec2::new(cells.iter().sum(), tall);
        self.rect(layer, at, at + size);
        let mut x = at.x;
        for (i, w) in cells.iter().enumerate() {
            if i > 0 {
                self.line(layer, DVec2::new(x, at.y), DVec2::new(x, at.y + tall));
            }
            let base = at.y + h * 0.5;
            match i {
                0 => self.characteristic(layer, DVec2::new(x + w * 0.5, at.y + h), what),
                1 => {
                    let start = DVec2::new(x + h * 0.5, base);
                    self.text(layer, start, h, tolerance, TextAlign::Left);
                    if ring > 0.0 {
                        let letter = if condition == Condition::Most {
                            "M"
                        } else {
                            "L"
                        };
                        let c = DVec2::new(x + w - h, at.y + h);
                        self.circle(layer, c, h * 0.75);
                        let small = h * 0.8;
                        self.text(
                            layer,
                            c - DVec2::new(0.0, small * 0.5),
                            small,
                            letter,
                            TextAlign::Center,
                        );
                    }
                }
                _ => self.text(
                    layer,
                    DVec2::new(x + w * 0.5, base),
                    h,
                    &datums[i - 2],
                    TextAlign::Center,
                ),
            }
            x += w;
        }
        size
    }

    /// ISO 1101's sign for what a tolerance holds, about `c`.
    fn characteristic(&mut self, layer: LayerId, c: DVec2, what: Characteristic) {
        use Characteristic as C;
        let r = self.height * 0.6;
        let p = |u: f64, v: f64| c + DVec2::new(u, v) * r;
        let l = layer;
        match what {
            C::Straightness => self.line(l, p(-1.0, 0.0), p(1.0, 0.0)),
            C::Flatness => {
                let q = [p(-1.2, -0.6), p(0.6, -0.6), p(1.2, 0.6), p(-0.6, 0.6)];
                self.path(l, &q, true);
            }
            C::Roundness => self.circle(l, c, r * 0.9),
            C::Cylindricity => {
                self.circle(l, c, r * 0.6);
                self.line(l, p(-1.2, -0.9), p(-0.3, 0.9));
                self.line(l, p(0.3, -0.9), p(1.2, 0.9));
            }
            C::LineProfile => self.arc(l, p(0.0, -0.5), r, 0.0, TAU / 2.0),
            C::SurfaceProfile => {
                self.arc(l, p(0.0, -0.5), r, 0.0, TAU / 2.0);
                self.line(l, p(-1.0, -0.5), p(1.0, -0.5));
            }
            C::Parallelism => {
                self.line(l, p(-0.8, -0.9), p(0.1, 0.9));
                self.line(l, p(-0.1, -0.9), p(0.8, 0.9));
            }
            C::Perpendicularity => {
                self.line(l, p(-1.0, -0.8), p(1.0, -0.8));
                self.line(l, p(0.0, -0.8), p(0.0, 0.9));
            }
            C::Angularity => {
                self.path(l, &[p(1.0, -0.7), p(-1.0, -0.7), p(0.9, 0.7)], false);
            }
            C::Position => {
                self.circle(l, c, r * 0.65);
                self.line(l, p(-1.1, 0.0), p(1.1, 0.0));
                self.line(l, p(0.0, -1.1), p(0.0, 1.1));
            }
            C::Concentricity => {
                self.circle(l, c, r * 0.9);
                self.circle(l, c, r * 0.45);
            }
            C::Symmetry => {
                self.line(l, p(-1.0, 0.0), p(1.0, 0.0));
                self.line(l, p(-0.6, 0.5), p(0.6, 0.5));
                self.line(l, p(-0.6, -0.5), p(0.6, -0.5));
            }
            C::Runout | C::TotalRunout => {
                let slant = DVec2::new(0.8, 1.0).normalize();
                let feet: &[f64] = if what == C::Runout {
                    &[0.0]
                } else {
                    &[-0.5, 0.5]
                };
                for x in feet {
                    let foot = p(x - 0.5, -0.9);
                    let tip = foot + slant * r * 2.0;
                    self.line(l, foot, tip);
                    self.line(
                        l,
                        tip,
                        tip - DVec2::from_angle(slant.to_angle() + 0.35) * r * 0.8,
                    );
                    self.line(
                        l,
                        tip,
                        tip - DVec2::from_angle(slant.to_angle() - 0.35) * r * 0.8,
                    );
                }
                if let [a, b] = feet {
                    self.line(l, p(a - 0.5, -0.9), p(b - 0.5, -0.9));
                }
            }
        }
    }
}

/// Where words can go: what is taken already, on the paper.
#[derive(Default)]
pub(super) struct Ground {
    /// Boxes nothing may lie over: words, sizes, other views.
    pub boxes: Vec<(DVec2, DVec2)>,
    /// Lines that are better not lain over.
    pub lines: Vec<(DVec2, DVec2)>,
    /// The frame, which nothing goes out of.
    pub frame: (DVec2, DVec2),
}

impl Ground {
    pub fn take(&mut self, lo: DVec2, hi: DVec2) {
        self.boxes.push((lo, hi));
    }

    /// How bad a place for words is: none of it matters below one, and from
    /// a hundred up they would lie over something.
    pub fn cost(&self, lo: DVec2, hi: DVec2) -> f64 {
        let mut cost = 0.0;
        if lo.x < self.frame.0.x
            || lo.y < self.frame.0.y
            || hi.x > self.frame.1.x
            || hi.y > self.frame.1.y
        {
            cost += 1000.0;
        }
        for (a, b) in &self.boxes {
            let over = hi.min(*b) - lo.max(*a);
            if over.x > 0.0 && over.y > 0.0 {
                cost += 100.0 + over.x * over.y;
            }
        }
        for (a, b) in &self.lines {
            if meets_box(*a, *b, lo, hi) {
                cost += 6.0;
            }
        }
        cost
    }

    /// How bad a line is: what words it goes through.
    pub fn line_cost(&self, a: DVec2, b: DVec2) -> f64 {
        self.boxes
            .iter()
            .filter(|(lo, hi)| meets_box(a, b, *lo, *hi))
            .count() as f64
            * 40.0
    }
}

/// Whether a line comes into a box.
fn meets_box(a: DVec2, b: DVec2, lo: DVec2, hi: DVec2) -> bool {
    let d = b - a;
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for i in 0..2 {
        if d[i].abs() < 1e-12 {
            if a[i] < lo[i] || a[i] > hi[i] {
                return false;
            }
            continue;
        }
        let (s, t) = ((lo[i] - a[i]) / d[i], (hi[i] - a[i]) / d[i]);
        from = from.max(s.min(t));
        to = to.min(s.max(t));
    }
    from <= to
}
