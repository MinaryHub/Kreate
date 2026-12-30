//! Drawing walls by clicking their corners: Architecture ▸ Draw Walls.
//!
//! The pen is on a floor, at one height. Where it points is held to what a
//! wall is likely to go to — the ends of the walls there are, the lines of
//! the grid, the four ways and those between them, whole centimetres — and a
//! length typed goes that way. What it draws is one wall round its corners,
//! or, when it comes back to where it started, a room.

use glam::DVec2;
use kreate_ops::ops::walls::WallRun;
use kreate_reflect::{PropertyMap, PropertyValue};
use kreate_scene::design::GridLine;

/// How near the four ways a wall is taken to be meant that way, and how near
/// the ways between them.
const SQUARE: f64 = 0.16;
const SLANT: f64 = 0.06;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WallPen {
    /// The floor it draws on, along Z in the world.
    pub level: f64,
    pub height: f64,
    pub thickness: f64,
    /// The corners taken, the middle of the wall.
    pub points: Vec<DVec2>,
    /// Where the next would go.
    pub next: Option<DVec2>,
    /// What `next` was brought in line with.
    pub guides: Vec<[DVec2; 2]>,
    /// A length being typed.
    pub typed: String,
}

/// What there is to go by.
#[derive(Clone, Debug, Default)]
pub struct Around {
    /// The walls that stand on the floor.
    pub walls: Vec<WallRun>,
    pub grid: Vec<GridLine>,
}

impl Around {
    /// The places a wall is likeliest to go to: where walls end, where the
    /// lines of the grid cross.
    fn marks(&self) -> impl Iterator<Item = DVec2> + '_ {
        let ends = self.walls.iter().flat_map(|w| [w.from, w.to]);
        let along = |axis: u32| self.grid.iter().filter(move |g| g.axis == axis);
        let crossings = along(0).flat_map(move |x| along(1).map(|y| DVec2::new(x.at, y.at)));
        ends.chain(crossings)
    }
}

/// A round length no shorter than `least`: 1, 5, 10, 50, 100 or 500 mm.
fn step(least: f64) -> f64 {
    [0.001, 0.005, 0.01, 0.05, 0.1, 0.5]
        .into_iter()
        .find(|s| *s >= least)
        .unwrap_or(1.0)
}

/// What came of finishing.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub op: &'static str,
    pub params: PropertyMap,
}

impl WallPen {
    pub fn on(level: f64, height: f64, thickness: f64) -> WallPen {
        WallPen {
            level,
            height,
            thickness,
            ..Default::default()
        }
    }

    /// Where the pointer is on the floor, and `reach`, how far a few pixels
    /// go there: finds where the next corner goes. `free` holds it to
    /// nothing.
    pub fn point_at(&mut self, raw: DVec2, around: &Around, reach: f64, free: bool) {
        self.guides.clear();
        self.next = Some(if free {
            raw
        } else {
            self.aim(raw, around, reach)
        });
    }

    fn aim(&mut self, raw: DVec2, around: &Around, reach: f64) -> DVec2 {
        let near = |p: &DVec2| p.distance(raw) < reach;
        // Back to the start, to close it.
        if let Some(first) = self.points.first().filter(|_| self.points.len() > 2) {
            if near(first) {
                return *first;
            }
        }
        let mark = around
            .marks()
            .filter(near)
            .min_by(|a, b| a.distance(raw).total_cmp(&b.distance(raw)));
        let step = step(reach * 0.35);
        let Some(from) = self.points.last().copied() else {
            if let Some(mark) = mark {
                return mark;
            }
            // On a wall there is, or on a line of the grid.
            if let Some(on) = on_wall(raw, around, reach) {
                return on;
            }
            let mut p = (raw / step).round() * step;
            for g in &around.grid {
                let axis = g.axis.min(1) as usize;
                if (raw[axis] - g.at).abs() < reach {
                    p[axis] = g.at;
                }
            }
            return p;
        };
        let to = raw - from;
        if to.length() < 1e-9 {
            return raw;
        }
        // The four ways, and those between them.
        let eighth = std::f64::consts::FRAC_PI_4;
        let turn = to.to_angle();
        let k = (turn / eighth).round();
        let off = (turn - k * eighth).abs();
        let square = k as i64 % 2 == 0;
        let way = (off < if square { SQUARE } else { SLANT }).then(|| {
            let v = DVec2::from_angle(k * eighth);
            // Not a hair off, over ten metres.
            if square {
                v.round()
            } else {
                v
            }
        });
        let Some(way) = way else {
            if let Some(mark) = mark {
                return mark;
            }
            let long = (to.length() / step).round() * step;
            return from + to.normalize() * long;
        };
        let along = to.dot(way);
        // In line with something, square to the way it goes.
        let lines = around
            .marks()
            .chain(self.points.iter().copied())
            .map(|m| (m, (m - from).dot(way)))
            .chain(around.grid.iter().filter_map(|g| {
                let axis = g.axis.min(1) as usize;
                let on = way[axis];
                let t = (g.at - from[axis]) / on;
                (on.abs() > 1e-6).then_some((from + way * t, t))
            }))
            .filter(|(_, t)| *t > 1e-6 && (*t - along).abs() < reach)
            .min_by(|a, b| (a.1 - along).abs().total_cmp(&(b.1 - along).abs()));
        // As far as a wall it comes to.
        let met = around
            .walls
            .iter()
            .filter_map(|w| {
                let e = w.to - w.from;
                let across = way.perp_dot(e);
                if across.abs() < 1e-9 {
                    return None;
                }
                let t = (w.from - from).perp_dot(e) / across;
                let u = (w.from - from).perp_dot(way) / across;
                (t > 1e-6 && (-1e-6..=1.0 + 1e-6).contains(&u)).then_some(t)
            })
            .filter(|t| (*t - along).abs() < reach)
            .min_by(|a, b| (a - along).abs().total_cmp(&(b - along).abs()));
        match (lines, met) {
            (_, Some(t)) => from + way * t,
            (Some((m, t)), None) => {
                let p = from + way * t;
                if m.distance(p) > 1e-6 {
                    self.guides.push([m, p]);
                }
                p
            }
            _ => from + way * ((along / step).round() * step).max(step),
        }
    }

    /// Takes the corner pointed at. Says whether that closes it.
    pub fn click(&mut self) -> bool {
        let Some(at) = self.next else { return false };
        self.typed.clear();
        self.take(at)
    }

    fn take(&mut self, at: DVec2) -> bool {
        if self.points.len() > 2 && at.distance(self.points[0]) < 1e-6 {
            return true;
        }
        if self.points.last().is_none_or(|p| p.distance(at) > 1e-4) {
            self.points.push(at);
        }
        false
    }

    /// A key of the length being typed. Says whether it was one.
    pub fn type_in(&mut self, c: char) -> bool {
        let good = c.is_ascii_digit() || (matches!(c, '.' | ',') && !self.typed.contains('.'));
        if good && !self.points.is_empty() && self.typed.len() < 12 {
            self.typed.push(if c == ',' { '.' } else { c });
        }
        good
    }

    /// The length typed, in metres, `one` being what a one stands for.
    fn length(&self, one: f64) -> Option<f64> {
        let v: f64 = self.typed.parse().ok()?;
        (v > 0.0 && v.is_finite()).then_some(v * one)
    }

    /// Goes the length typed the way it points. Says whether there was one.
    pub fn go(&mut self, one: f64) -> bool {
        let (Some(long), Some(from)) = (self.length(one), self.points.last().copied()) else {
            return false;
        };
        let way = self.next.map_or(DVec2::X, |n| n - from);
        self.typed.clear();
        self.take(from + way.normalize_or(DVec2::X) * long);
        true
    }

    /// Takes back what was typed last, or the last corner. Says whether there
    /// was anything.
    pub fn back(&mut self) -> bool {
        self.typed.pop().is_some() || self.points.pop().is_some()
    }

    /// The corners and what is pointed at after them, to be shown.
    pub fn shown(&self, one: f64) -> Vec<DVec2> {
        let mut p = self.points.clone();
        if let Some(next) = self.next {
            match (self.length(one), p.last().copied()) {
                (Some(long), Some(from)) => {
                    p.push(from + (next - from).normalize_or(DVec2::X) * long);
                }
                _ => p.push(next),
            }
        }
        p
    }

    /// The wall drawn, or the room when it is `closed`, and the pen ready
    /// for another. `None` when there is not enough of it.
    pub fn finish(&mut self, closed: bool) -> Option<Drawn> {
        let points = std::mem::take(&mut self.points);
        self.typed.clear();
        self.guides.clear();
        let floats = |p: &[DVec2]| {
            let flat = p.iter().flat_map(|p| p.to_array()).collect();
            PropertyValue::Floats(flat)
        };
        let mut params = PropertyMap::new();
        params.set("height", PropertyValue::Float(self.height));
        params.set("thickness", PropertyValue::Float(self.thickness));
        let stands = |params: &mut PropertyMap, at: DVec2| {
            params.set("location", PropertyValue::Vec3([at.x, at.y, self.level]));
        };
        if closed && points.len() > 2 {
            let inside = inset(&points, self.thickness * 0.5)?;
            let (lo, hi) = bounds(&inside);
            let middle = (lo + hi) * 0.5;
            let boxed = inside.len() == 4
                && inside.iter().all(|p| {
                    let d = (*p - middle).abs() - (hi - lo) * 0.5;
                    d.abs().max_element() < 1e-6
                });
            if boxed {
                params.set("width", PropertyValue::Float(hi.x - lo.x));
                params.set("length", PropertyValue::Float(hi.y - lo.y));
            } else {
                let about: Vec<DVec2> = inside.iter().map(|p| *p - middle).collect();
                params.set("outline", floats(&about));
            }
            stands(&mut params, middle);
            return Some(Drawn {
                op: "object.add_room",
                params,
            });
        }
        match points[..] {
            [a, b] => {
                params.set("length", PropertyValue::Float(a.distance(b)));
                let turn = (b - a).to_angle();
                params.set("rotation", PropertyValue::Vec3([0.0, 0.0, turn]));
                stands(&mut params, (a + b) * 0.5);
            }
            [_, _, ..] => {
                let (lo, hi) = bounds(&points);
                let middle = (lo + hi) * 0.5;
                let about: Vec<DVec2> = points.iter().map(|p| *p - middle).collect();
                params.set("path", floats(&about));
                stands(&mut params, middle);
            }
            _ => return None,
        }
        Some(Drawn {
            op: "object.add_wall",
            params,
        })
    }
}

/// The place on the middle of a wall there is, within reach.
fn on_wall(p: DVec2, around: &Around, reach: f64) -> Option<DVec2> {
    around
        .walls
        .iter()
        .map(|w| {
            let e = w.to - w.from;
            let t = ((p - w.from).dot(e) / e.length_squared().max(1e-12)).clamp(0.0, 1.0);
            w.from + e * t
        })
        .filter(|q| q.distance(p) < reach)
        .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
}

fn bounds(points: &[DVec2]) -> (DVec2, DVec2) {
    points
        .iter()
        .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(*p), hi.max(*p))
        })
}

/// A closed outline drawn in by `by` on every side, its corners mitred.
/// `None` when nothing is left of it.
fn inset(points: &[DVec2], by: f64) -> Option<Vec<DVec2>> {
    let twice = |p: &[DVec2]| -> f64 {
        (0..p.len())
            .map(|i| p[i].perp_dot(p[(i + 1) % p.len()]))
            .sum()
    };
    let mut points = points.to_vec();
    if twice(&points) < 0.0 {
        points.reverse();
    }
    // A corner that is none would have no mitre.
    let n = points.len();
    let turns = |i: usize| {
        let (a, b, c) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
        let (d, e) = ((b - a).normalize_or_zero(), (c - b).normalize_or_zero());
        d.perp_dot(e).abs() > 1e-6
    };
    let points: Vec<DVec2> = (0..n).filter(|i| turns(*i)).map(|i| points[i]).collect();
    let n = points.len();
    if n < 3 {
        return None;
    }
    let out: Vec<DVec2> = (0..n)
        .map(|i| {
            let (a, b, c) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            let (d, e) = ((b - a).normalize_or_zero(), (c - b).normalize_or_zero());
            // To the left of each side is in.
            let bend = 1.0 + d.dot(e);
            b + (d.perp() + e.perp()) * by / bend.max(0.05)
        })
        .collect();
    // Every side still runs its own way, and it is still wound as it was.
    let whole = (0..n).all(|i| {
        let j = (i + 1) % n;
        (out[j] - out[i]).dot(points[j] - points[i]) > 0.0
    });
    (whole && twice(&out) > 0.0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pen: &mut WallPen, around: &Around, x: f64, y: f64) -> DVec2 {
        pen.point_at(DVec2::new(x, y), around, 0.1, false);
        pen.next.expect("somewhere")
    }

    #[test]
    fn walls_go_square_and_to_whole_lengths() {
        let mut pen = WallPen::on(0.0, 2.7, 0.2);
        let none = Around::default();
        assert_eq!(at(&mut pen, &none, 0.03, 0.02), DVec2::new(0.05, 0.0));
        pen.points = vec![DVec2::ZERO];
        // Nearly level is level.
        assert_eq!(at(&mut pen, &none, 3.98, 0.21), DVec2::new(4.0, 0.0));
        // Askew stays askew.
        let p = at(&mut pen, &none, 3.0, 1.2);
        assert!((p.to_angle() - DVec2::new(3.0, 1.2).to_angle()).abs() < 1e-9);
        pen.point_at(DVec2::new(3.98, 0.21), &none, 0.1, true);
        assert_eq!(pen.next, Some(DVec2::new(3.98, 0.21)));
        // A length typed goes that way.
        at(&mut pen, &none, 3.98, 0.21);
        assert!("3250".chars().all(|c| pen.type_in(c)));
        assert_eq!(pen.shown(1e-3).last(), Some(&DVec2::new(3.25, 0.0)));
        assert!(pen.go(1e-3));
        assert_eq!(pen.points, [DVec2::ZERO, DVec2::new(3.25, 0.0)]);
        assert!(!pen.go(1e-3) && pen.typed.is_empty());
    }

    #[test]
    fn walls_go_to_what_is_there() {
        let run = |ax: f64, ay: f64, bx: f64, by: f64| WallRun {
            from: DVec2::new(ax, ay),
            to: DVec2::new(bx, by),
            thickness: 0.2,
            z: [0.0, 2.7],
        };
        let around = Around {
            walls: vec![run(0.0, 0.0, 4.13, 0.0)],
            grid: vec![GridLine {
                name: "A".into(),
                axis: 1,
                at: 3.07,
            }],
        };
        let mut pen = WallPen::on(0.0, 2.7, 0.2);
        // The end of a wall, and its middle.
        assert_eq!(at(&mut pen, &around, 4.1, 0.05), DVec2::new(4.13, 0.0));
        assert_eq!(at(&mut pen, &around, 2.0, 0.05), DVec2::new(2.0, 0.0));
        assert!(!pen.click());
        // Up to the grid's line.
        let p = at(&mut pen, &around, 2.03, 3.0);
        assert!(p.distance(DVec2::new(2.0, 3.07)) < 1e-9, "{p}");
        assert!(!pen.click());
        // Level with the wall's end, which is shown.
        let p = at(&mut pen, &around, 4.2, 3.1);
        assert!(p.distance(DVec2::new(4.13, 3.07)) < 1e-9, "{p}");
        assert_eq!(pen.guides.len(), 1);
        assert!(!pen.click());
        // Down to the wall itself.
        let p = at(&mut pen, &around, 4.1, 0.04);
        assert!(p.distance(DVec2::new(4.13, 0.0)) < 1e-9, "{p}");
        let drawn = pen.finish(false).expect("three corners");
        assert_eq!(drawn.op, "object.add_wall");
        assert!(matches!(drawn.params.get("path"), Some(PropertyValue::Floats(f)) if f.len() == 6));
        assert!(pen.points.is_empty());
    }

    #[test]
    fn coming_back_makes_a_room() {
        let none = Around::default();
        let mut pen = WallPen::on(3.0, 2.6, 0.2);
        for (x, y) in [(0.0, 0.0), (5.2, 0.0), (5.2, 4.2), (0.0, 4.2)] {
            at(&mut pen, &none, x, y);
            assert!(!pen.click());
        }
        at(&mut pen, &none, 0.06, 0.05);
        assert!(pen.click(), "the first corner again closes it");
        let room = pen.finish(true).expect("a room");
        assert_eq!(room.op, "object.add_room");
        let number = |n: &str| match room.params.get(n) {
            Some(PropertyValue::Float(v)) => (*v * 1e9).round() / 1e9,
            other => panic!("{n}: {other:?}"),
        };
        // Inside its walls, whose middles were drawn.
        assert_eq!((number("width"), number("length")), (5.0, 4.0));
        let stands = PropertyValue::Vec3([2.6, 2.1, 3.0]);
        assert_eq!(room.params.get("location"), Some(&stands));
        // An L, clockwise, is a room by its outline.
        for (x, y) in [
            (0.0, 0.0),
            (0.0, 4.0),
            (2.0, 4.0),
            (2.0, 2.0),
            (5.0, 2.0),
            (5.0, 0.0),
        ] {
            pen.take(DVec2::new(x, y));
        }
        let room = pen.finish(true).expect("a room");
        let Some(PropertyValue::Floats(outline)) = room.params.get("outline") else {
            panic!("no outline");
        };
        assert_eq!(outline.len(), 12);
        // Two corners make no room, and one no wall.
        pen.take(DVec2::ZERO);
        assert_eq!(pen.finish(false), None);
        assert!(inset(&[DVec2::ZERO, DVec2::X * 0.1, DVec2::new(0.1, 0.1)], 0.1).is_none());
    }
}
