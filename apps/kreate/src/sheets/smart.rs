//! What size is meant by what was pointed at, and by where it is put: one
//! tool for them all, as a draughtsman thinks of them. An edge is as long as
//! it is, a circle has its diameter and a rounded corner its radius; two
//! points or two lines have a distance, across the page, up it or straight,
//! by the side the number is put on; and two lines that meet, an angle.

use kreate_io::sheet::{Caught, Placed, SizeKind};
use kreate_math::{DVec2, DVec3};
use kreate_scene::sheet::Anchor;

/// A size as `sheet.add_size` takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub kind: SizeKind,
    pub points: Vec<Anchor>,
    /// How far its line or its number is from what it measures, in
    /// millimetres of paper.
    pub offset: DVec2,
    pub text: String,
}

/// Under this two places on the paper are one across it or up it.
const LEVEL: f64 = 0.05;

/// The size meant when the number is put at `at` on the paper. None while
/// something more is to be pointed at.
pub fn plan(picks: &[Caught], view: &Placed, at: DVec2) -> Option<Plan> {
    match picks {
        [Caught::Edge { ends, across }] => {
            let mut plan = between(ends.clone(), view, at)?;
            if *across {
                plan.text = "Ø<>".into();
            }
            Some(plan)
        }
        [Caught::Circle { middle, rim, whole }] => Some(Plan {
            kind: match whole {
                true => SizeKind::Diameter,
                false => SizeKind::Radius,
            },
            offset: at - view.see(middle.at),
            points: vec![middle.clone(), rim.clone()],
            text: String::new(),
        }),
        [Caught::Edge { ends: a, .. }, Caught::Edge { ends: b, .. }] => {
            lines(a, b, view, at).or_else(|| off_line(&b[0], a, view, at))
        }
        [Caught::Edge { ends, .. }, other] | [other, Caught::Edge { ends, .. }] => {
            off_line(point(other)?, ends, view, at)
        }
        [a, b] => between([point(a)?.clone(), point(b)?.clone()], view, at),
        _ => None,
    }
}

/// The point of what was pointed at that a distance is taken to.
fn point(c: &Caught) -> Option<&Anchor> {
    match c {
        Caught::Point(p) => Some(p),
        Caught::Circle { middle, .. } => Some(middle),
        Caught::Edge { .. } => None,
    }
}

/// The angle between two lines, unless they are side by side.
fn lines(a: &[Anchor; 2], b: &[Anchor; 2], view: &Placed, at: DVec2) -> Option<Plan> {
    let on = |p: &Anchor| view.see(p.at);
    let (from, u) = (on(&a[0]), (on(&a[1]) - on(&a[0])).normalize_or_zero());
    let v = (on(&b[1]) - on(&b[0])).normalize_or_zero();
    let turn = u.perp_dot(v);
    if turn.abs() < 1e-4 {
        return None;
    }
    let corner = from + u * ((on(&b[0]) - from).perp_dot(v) / turn);
    Some(Plan {
        kind: SizeKind::Angle,
        points: a.iter().chain(b).cloned().collect(),
        offset: at - corner,
        text: String::new(),
    })
}

/// How far a point is from a line, square to it.
fn off_line(p: &Anchor, line: &[Anchor; 2], view: &Placed, at: DVec2) -> Option<Plan> {
    let on = |p: &Anchor| view.see(p.at);
    let d = on(&line[1]) - on(&line[0]);
    let kind = if d.y.abs() < LEVEL {
        SizeKind::Vertical
    } else if d.x.abs() < LEVEL {
        SizeKind::Horizontal
    } else {
        // The foot of it on a slanted line, in the world.
        let t = (on(p) - on(&line[0])).dot(d) / d.length_squared();
        let foot: DVec3 = line[0].at.lerp(line[1].at, t);
        if view.see(foot).distance(on(p)) < LEVEL {
            return None;
        }
        return put(SizeKind::Aligned, [Anchor::free(foot), p.clone()], view, at);
    };
    // From the end of the line that is nearer.
    let [a, b] = line;
    let near = if on(a).distance(on(p)) <= on(b).distance(on(p)) {
        a
    } else {
        b
    };
    put(kind, [near.clone(), p.clone()], view, at)
}

/// Between two points: across the page when the number is over or under
/// them, up it when it is beside them, straight when it is between.
fn between(points: [Anchor; 2], view: &Placed, at: DVec2) -> Option<Plan> {
    let (a, b) = (view.see(points[0].at), view.see(points[1].at));
    let d = b - a;
    let kind = if d.length() < LEVEL {
        return None;
    } else if d.y.abs() < LEVEL {
        SizeKind::Horizontal
    } else if d.x.abs() < LEVEL {
        SizeKind::Vertical
    } else {
        let (lo, hi) = (a.min(b), a.max(b));
        let over = at.x > lo.x && at.x < hi.x && (at.y < lo.y || at.y > hi.y);
        let beside = at.y > lo.y && at.y < hi.y && (at.x < lo.x || at.x > hi.x);
        match (over, beside) {
            (true, _) => SizeKind::Horizontal,
            (_, true) => SizeKind::Vertical,
            _ => SizeKind::Aligned,
        }
    };
    put(kind, points, view, at)
}

/// With its line through `at`, and its number in the middle of it unless
/// `at` is well to one side.
fn put(kind: SizeKind, points: [Anchor; 2], view: &Placed, at: DVec2) -> Option<Plan> {
    let (a, b) = (view.see(points[0].at), view.see(points[1].at));
    let along = match kind {
        SizeKind::Horizontal => DVec2::X,
        SizeKind::Vertical => DVec2::Y,
        _ => (b - a).normalize_or(DVec2::X),
    };
    let across = along.perp();
    let long = (b - a).dot(along).abs();
    if long < LEVEL {
        return None;
    }
    let from = at - (a + b) * 0.5;
    let level = from.dot(across);
    // What it measures from is taken off: the offset is from the farther.
    let far = (b - a).dot(across).abs() * 0.5;
    let off = (level.abs() - far).max(1.0) * if level < 0.0 { -1.0 } else { 1.0 };
    let slid = from.dot(along);
    let slid = if slid.abs() < long * 0.5 { 0.0 } else { slid };
    Some(Plan {
        kind,
        points: points.into(),
        offset: across * off + along * slid,
        text: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_io::sheet::{catch, compose_again, Job, Part, Seen, Sheet, Side};
    use kreate_mesh::primitives;
    use kreate_scene::sheet::Look;

    /// A cube of 40 mm from the front, at 1:1, and what is caught at places
    /// on it.
    fn cube(look: &[[f64; 2]]) -> (Placed, Vec<Caught>) {
        let m = primitives::cube(0.04);
        let parts = [Part::from((&m, kreate_math::DAffine3::IDENTITY))];
        let job = Job::new(&parts);
        let mut seen = Seen::default();
        let mut sheet = Sheet::with(&[Look::From(Side::Front)]);
        sheet.scale = Some(1.0);
        let page = compose_again(&sheet, &job, &mut seen);
        let view = page.views[0].clone();
        let caught = look
            .iter()
            .map(|[x, z]| {
                let at = view.see(DVec3::new(*x, 0.0, *z) * 1e-3);
                catch(at, &view, 2.0, &job, &mut seen).expect("something there")
            })
            .collect();
        (view, caught)
    }

    #[test]
    fn where_it_is_put_says_which_size_is_meant() {
        let (view, points) = cube(&[[-20.0, -20.0], [20.0, 20.0]]);
        let middle = (view.lo + view.hi) * 0.5;
        let kind = |x: f64, y: f64| {
            let p = plan(&points, &view, middle + DVec2::new(x, y)).expect("a size");
            // The mesh's own places are single numbers.
            (p.kind, (p.offset * 1e3).round() * 1e-3)
        };
        assert_eq!(
            kind(5.0, 30.0),
            (SizeKind::Horizontal, DVec2::new(0.0, 10.0))
        );
        assert_eq!(
            kind(5.0, -28.0),
            (SizeKind::Horizontal, DVec2::new(0.0, -8.0))
        );
        let (up, off) = kind(32.0, 0.0);
        assert_eq!(up, SizeKind::Vertical);
        // Across the page's up is to the left.
        assert!((off.x - 12.0).abs() < 1e-9 && off.y == 0.0, "{off}");
        assert_eq!(kind(3.0, -3.0).0, SizeKind::Aligned);
        // Well past its end the number goes there.
        assert_eq!(kind(-19.0, 30.0).1.x, 0.0);
    }

    #[test]
    fn an_edge_is_enough_and_two_have_a_distance() {
        let (view, edges) = cube(&[[8.0, 20.0], [8.0, -20.0], [20.0, 8.0]]);
        assert!(
            edges.iter().all(|e| matches!(e, Caught::Edge { .. })),
            "{edges:?}"
        );
        let at = view.hi + DVec2::new(-10.0, 12.0);
        let one = plan(&edges[..1], &view, at).expect("its length");
        assert_eq!(one.kind, SizeKind::Horizontal);
        let two = plan(&edges[..2], &view, at + DVec2::X * 30.0).expect("the height");
        assert_eq!(two.kind, SizeKind::Vertical);
        let square = plan(&edges[1..], &view, at).expect("an angle");
        assert_eq!((square.kind, square.points.len()), (SizeKind::Angle, 4));
        assert_eq!(plan(&[], &view, at), None);
    }
}
