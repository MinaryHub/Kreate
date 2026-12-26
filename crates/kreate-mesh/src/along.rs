//! How a cross-section stands along a path: what a sweep, a bevelled curve
//! and the exact kernel's sweep all go by, so that they make one shape.
//!
//! A path is points with straight legs between them, and each leg is a
//! straight prism of the section. At a corner the section lies in the plane
//! that halves the turn, and is drawn out in it by as much as that plane is
//! slanted, as two mitred mouldings meet. Without that both legs are thinner
//! than the section: a square frame's, seven tenths of its width all round.

use glam::DVec3;

/// How far a corner draws the section out, at most. It is reached where the
/// path turns by 151 degrees; past that the point would run on and on.
const LONGEST: f64 = 4.0;

/// Points this near to each other, for a section that reaches one from its
/// path, show where the path goes but not which way: what is left between
/// two curves drawn end to end can point anywhere.
const FINE: f64 = 1e-3;

/// A turn too small to be one, in radians: rounding makes as much.
const STRAIGHT: f64 = 1e-5;

/// The cosine between two directions that are near enough to one another, 25
/// degrees or so, for a section to go by the one as by the other.
pub const ALIKE: f64 = 0.9;

/// The way a section's x points, as near as it can square to the path, where
/// the path sets out along `first`: up, and for a path that goes up itself,
/// along x.
pub fn up(first: DVec3) -> DVec3 {
    if first.z.abs() < ALIKE {
        DVec3::Z
    } else {
        DVec3::X
    }
}

/// `v`, square to `a`, turned with it by the shortest way to `b`.
fn turned(v: DVec3, a: DVec3, b: DVec3) -> DVec3 {
    let whole = 1.0 + a.dot(b);
    // Right back again: as good one way as another, and square to both as
    // it is.
    if whole < 1e-9 {
        return v;
    }
    v - (a + b) * (v.dot(b) / whole)
}

/// `v` without what of it runs along `way`, as long as one.
pub fn square_to(v: DVec3, way: DVec3) -> DVec3 {
    (v - way * v.dot(way)).normalize_or(way.any_orthonormal_vector())
}

/// A leg of a path: the way it goes, and the section's x along it. Its y is
/// square to both, `way` × `x`.
#[derive(Clone, Copy, Debug)]
pub struct Leg {
    pub way: DVec3,
    pub x: DVec3,
}

/// A path, as a section is carried along it.
#[derive(Clone, Debug)]
pub struct Along {
    /// The points that say which way it goes, by their places among all.
    stops: Vec<usize>,
    /// From each stop to the next, and for a closed path from the last back
    /// to the first.
    legs: Vec<Leg>,
    closed: bool,
    points: usize,
    /// How far a section carried once round a closed path comes back turned
    /// against itself, in radians.
    twist: f64,
}

impl Along {
    /// The path through `points`, back to the first of them when `closed`,
    /// for a section that reaches `reach` from it. `up` gives the way the
    /// section's x is to point, as nearly as it can, where the path sets out
    /// in a direction. `None` when it goes nowhere.
    pub fn new(
        points: &[DVec3],
        closed: bool,
        reach: f64,
        up: impl Fn(DVec3) -> DVec3,
    ) -> Option<Along> {
        let n = points.len();
        if n < 2 {
            return None;
        }
        let near = |a: usize, b: usize| points[a].distance(points[b]) <= reach * FINE;
        let mut stops = vec![0usize];
        for i in 1..n {
            if !near(stops[stops.len() - 1], i) {
                stops.push(i);
            }
        }
        // It ends where it ends: a stop too near to that is none.
        let end = if closed { 0 } else { n - 1 };
        while stops.len() > 1 && stops[stops.len() - 1] != end && near(stops[stops.len() - 1], end)
        {
            stops.pop();
        }
        if !closed && stops[stops.len() - 1] != end {
            stops.push(end);
        }
        let count = if closed { stops.len() } else { stops.len() - 1 };
        let ways: Vec<DVec3> = (0..count)
            .map(|k| {
                let (a, b) = (stops[k], stops[(k + 1) % stops.len()]);
                (points[b] - points[a]).normalize_or_zero()
            })
            .collect();
        // Round to where it began takes three.
        if closed && ways.len() < 3 || ways.contains(&DVec3::ZERO) {
            return None;
        }
        let last = ways.len() - 1;
        // A closed path sets out between its last leg and its first.
        let first = if closed {
            (points[stops[1]] - points[stops[last]]).normalize_or(ways[0])
        } else {
            ways[0]
        };
        let mut x = square_to(turned(square_to(up(first), first), first, ways[0]), ways[0]);
        let mut legs = vec![Leg { way: ways[0], x }];
        for w in ways.windows(2) {
            x = square_to(turned(x, w[0], w[1]), w[1]);
            legs.push(Leg { way: w[1], x });
        }
        let twist = if closed {
            let back = turned(x, ways[last], ways[0]);
            let x = legs[0].x;
            back.cross(x).dot(ways[0]).atan2(back.dot(x))
        } else {
            0.0
        };
        Some(Along {
            stops,
            legs,
            closed,
            points: n,
            twist,
        })
    }

    /// The first leg: how the section stands where the path sets out.
    pub fn start(&self) -> Leg {
        self.legs[0]
    }

    /// How far a section carried once round comes back turned against itself,
    /// in radians: none for a closed path in a plane, or an open one.
    pub fn twist(&self) -> f64 {
        self.twist
    }

    /// The points the path turns at, by their places, with its first and, when
    /// it is open, its last: the path without what it runs straight through.
    pub fn corners(&self) -> Vec<usize> {
        let mut out = vec![self.stops[0]];
        let mut way = self.legs[0].way;
        for (stop, leg) in self.stops.iter().zip(&self.legs).skip(1) {
            if way.cross(leg.way).length() > STRAIGHT || way.dot(leg.way) < 0.0 {
                out.push(*stop);
                way = leg.way;
            }
        }
        if !self.closed {
            out.push(self.stops[self.stops.len() - 1]);
        }
        out
    }

    /// What the section's x and y come to at each of the points: `(x, y)` of
    /// it is at the point and `x` of the first and `y` of the second. A
    /// closed path has what twist there is spread evenly round it, so its
    /// ends meet.
    pub fn axes(&self) -> Vec<[DVec3; 2]> {
        let mut out = Vec::with_capacity(self.points);
        let mut k = 0;
        for i in 0..self.points {
            if self.stops.get(k + 1).is_some_and(|next| *next == i) {
                k += 1;
            }
            let part = self.twist * i as f64 / self.points as f64;
            // The legs before the point and after it: the same one for a
            // point it passes through, and at the ends of an open path.
            let after = k.min(self.legs.len() - 1);
            let before = match (self.stops[k] == i, k, self.closed) {
                (true, 0, true) => self.legs.len() - 1,
                (true, 1.., _) => k - 1,
                _ => after,
            };
            out.push(self.section(before, after, part));
        }
        out
    }

    /// The section where one leg runs into another, turned by `by` about the
    /// path.
    fn section(&self, before: usize, after: usize, by: f64) -> [DVec3; 2] {
        let (a, b) = (self.legs[before], self.legs[after]);
        // Half the sum of the two ways lies in between them, and is as long
        // as the cosine of half the turn.
        let between = (a.way + b.way) * 0.5;
        let half = between.length();
        // Right back again: there is no plane between, and it stays square.
        let bent = before != after && half > 1e-6;
        let out = if bent { between / half } else { b.way };
        let x = square_to(turned(b.x, b.way, out), out);
        let (sin, cos) = by.sin_cos();
        let x = x * cos + out.cross(x) * sin;
        let y = out.cross(x);
        let across = (b.way - a.way).normalize_or_zero();
        let more = if bent {
            (1.0 / half).min(LONGEST) - 1.0
        } else {
            0.0
        };
        [x, y].map(|v| v + across * (v.dot(across) * more))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rings a square section, two across, makes of a path.
    fn rings(path: &[DVec3], closed: bool) -> Vec<[DVec3; 4]> {
        let along = Along::new(path, closed, 2f64.sqrt(), up).expect("a path");
        let axes = along.axes();
        assert_eq!(axes.len(), path.len());
        path.iter()
            .zip(axes)
            .map(|(p, [x, y])| [x + y, y - x, -x - y, x - y].map(|v| *p + v))
            .collect()
    }

    fn v(x: f64, y: f64, z: f64) -> DVec3 {
        DVec3::new(x, y, z)
    }

    /// Every leg is a straight prism of the section, whatever way the path
    /// turns next: each of its edges runs along it, and cut square across it
    /// is the section.
    #[test]
    fn every_leg_is_a_prism_of_the_section() {
        let bends = vec![
            v(0.0, 0.0, 0.0),
            v(20.0, 0.0, 0.0),
            v(20.0, 15.0, 0.0),
            v(20.0, 15.0, 25.0),
            v(5.0, 12.0, 40.0),
            v(30.0, 40.0, 45.0),
        ];
        let frame = vec![
            v(0.0, 0.0, 0.0),
            v(40.0, 0.0, 0.0),
            v(40.0, 0.0, 10.0),
            v(0.0, 0.0, 10.0),
        ];
        let up_first = vec![v(0.0, 0.0, 0.0), v(0.0, 0.0, 20.0), v(0.0, 9.0, 20.0)];
        for (path, closed) in [(bends, false), (frame, true), (up_first, false)] {
            let made = rings(&path, closed);
            let n = path.len();
            for i in 0..if closed { n } else { n - 1 } {
                let (a, b) = (&made[i], &made[(i + 1) % n]);
                let way = (path[(i + 1) % n] - path[i]).normalize();
                for k in 0..4 {
                    let edge = (b[k] - a[k]).normalize();
                    assert!(edge.cross(way).length() < 1e-9, "leg {i}: {edge} {way}");
                    let side = a[(k + 1) % 4] - a[k];
                    let side = side - way * side.dot(way);
                    assert!((side.length() - 2.0).abs() < 1e-9, "leg {i}: {side}");
                    let next = a[(k + 2) % 4] - a[(k + 1) % 4];
                    let next = next - way * next.dot(way);
                    assert!(side.dot(next).abs() < 1e-9, "leg {i}");
                }
            }
        }
    }

    /// A closed path out of a plane brings the section back turned: its ends
    /// meet all the same, the turn spread along it.
    #[test]
    fn a_closed_path_out_of_a_plane_joins_up() {
        let path: Vec<DVec3> = (0..40)
            .map(|i| {
                let a = std::f64::consts::TAU * f64::from(i) / 40.0;
                v(10.0 * a.cos(), 10.0 * a.sin(), 4.0 * (2.0 * a).sin())
                    + v(0.0, 3.0 * (3.0 * a).sin(), 0.0)
            })
            .collect();
        let along = Along::new(&path, true, 1.0, up).unwrap();
        assert!(along.twist().abs() > 0.05, "{}", along.twist());
        let axes = along.axes();
        // No step anywhere as you go round, the last to the first too.
        for i in 0..40 {
            let (a, b) = (axes[i][0].normalize(), axes[(i + 1) % 40][0].normalize());
            assert!(a.dot(b) > 0.9, "{i}: {a} {b}");
        }
        let flat: Vec<DVec3> = path.iter().map(|p| v(p.x, 0.0, p.y)).collect();
        assert!(Along::new(&flat, true, 1.0, up).unwrap().twist().abs() < 1e-9);
    }

    /// What lies between two points too near to matter turns nothing, and a
    /// path of nothing but such points still goes its way.
    #[test]
    fn a_step_too_small_to_matter_turns_nothing() {
        let jog = vec![
            v(0.0, 0.0, 0.0),
            v(10.0, 0.0, 0.0),
            v(9.9995, 0.0001, 0.0),
            v(20.0, 0.0, 0.0),
            v(20.0, 0.0, 0.0),
        ];
        let made = rings(&jog, false);
        for (ring, x) in made.iter().zip([0.0, 10.0, 10.0, 20.0, 20.0]) {
            assert!(ring.iter().all(|p| (p.x - x).abs() < 2e-3), "{ring:?}");
        }
        let along = Along::new(&jog, false, 1.0, up).unwrap();
        assert_eq!(along.corners().first(), Some(&0));
        assert_eq!(along.corners().last(), Some(&4));
        let fine: Vec<DVec3> = (0..=5000)
            .map(|i| v(f64::from(i) * 1e-4, 0.0, 0.0))
            .collect();
        for [x, y] in Along::new(&fine, false, 1.0, up).unwrap().axes() {
            assert!((x - DVec3::Z).length() < 1e-9 && (y + DVec3::Y).length() < 1e-9);
        }
        // Nowhere to go, or not enough to go round.
        let here = v(1.0, 2.0, 3.0);
        assert!(Along::new(&[here; 3], false, 1.0, up).is_none());
        assert!(Along::new(&[here], false, 1.0, up).is_none());
        assert!(Along::new(&[here; 3], true, 1.0, up).is_none());
    }

    /// The points a path runs straight through are not its corners; those of
    /// a gentle bend are.
    #[test]
    fn only_turns_are_corners() {
        let path = vec![
            v(0.0, 0.0, 0.0),
            v(5.0, 0.0, 0.0),
            v(10.0, 0.0, 0.0),
            v(10.0, 5.0, 0.0),
            v(10.0, 10.0, 0.0),
        ];
        let along = Along::new(&path, false, 1.0, up).unwrap();
        assert_eq!(along.corners(), [0, 2, 4]);
        let round: Vec<DVec3> = (0..=1000)
            .map(|i| {
                let a = f64::from(i) * 1e-4;
                v(100.0 * a.sin(), 100.0 * (1.0 - a.cos()), 0.0)
            })
            .collect();
        let along = Along::new(&round, false, 1.0, up).unwrap();
        assert!(along.corners().len() > 900, "{}", along.corners().len());
    }

    /// Where a path turns nearly back, the point is no longer than it may be,
    /// and where it turns right back there is none.
    #[test]
    fn a_sharp_turn_does_not_run_on() {
        for turn in [150.0f64, 170.0, 179.0, 179.999_99, 180.0] {
            let (s, c) = turn.to_radians().sin_cos();
            let path = [
                DVec3::ZERO,
                v(20.0, 0.0, 0.0),
                v(20.0 + 20.0 * c, 20.0 * s, 0.0),
            ];
            for ring in rings(&path, false) {
                let far = |p: &DVec3| {
                    path.iter()
                        .map(|q| p.distance(*q))
                        .fold(f64::INFINITY, f64::min)
                };
                assert!(ring.iter().all(|p| far(p) < 4.2), "{turn}: {ring:?}");
            }
        }
    }
}
