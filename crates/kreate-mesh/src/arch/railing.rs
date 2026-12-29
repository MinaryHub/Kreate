//! Railings: posts on plates, a handrail over them, and balusters, glass or
//! bars between — on the level, up a slope, or along a stair of any shape.

use kreate_math::{Vec2, Vec3};

use super::parts::rose;
use super::pieces::{exceeds, v, v2, within, Pieces};
use crate::mesh_data::MeshData;
use crate::primitives::circle_profile;

/// Slots of a railing: 0 the posts and what is between them, 1 the handrail,
/// 2 the glass.
pub const RAILING_SLOTS: [&str; 3] = ["Railing Steel", "Handrail", "Glass"];

/// What fills a railing between its posts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Infill {
    /// Upright, on a bottom rail.
    Balusters,
    /// Sheets of it, clamped to the posts.
    Glass,
    /// Rods along it, one over another.
    Bars,
}

/// How many spaces, none wider than `most`, go into `length`.
fn spaces(length: f32, most: f32) -> u32 {
    // A hair more than a whole number is that number.
    ((length / most.max(0.03) - 1e-3).ceil().clamp(1.0, 600.0)) as u32
}

/// A railing, as its parameters say it.
#[derive(Clone, Copy, Debug)]
pub struct Railing {
    pub length: f32,
    pub height: f32,
    pub infill: Infill,
    /// How far apart the balusters stand, or the bars lie, at most.
    pub spacing: f32,
    /// The posts', the balusters' and the handrail's widths.
    pub post: f32,
    pub baluster: f32,
    pub rail: f32,
    /// How far apart the posts stand, at most.
    pub post_spacing: f32,
    /// Round posts and rails, not square ones.
    pub round: bool,
    /// How much higher its right end is than its left: a ramp's.
    pub rise: f32,
}

impl Default for Railing {
    fn default() -> Self {
        Self {
            length: 3.0,
            height: 1.0,
            infill: Infill::Balusters,
            spacing: 0.11,
            post: 0.05,
            baluster: 0.014,
            rail: 0.06,
            post_spacing: 1.5,
            round: false,
            rise: 0.0,
        }
    }
}

/// A railing `length` long about its origin, along X.
pub fn railing(r: &Railing) -> MeshData {
    let mut p = Pieces::default();
    let post = within(r.post, 0.005, r.length * 0.4);
    let half = r.length * 0.5;
    let end = half - post * 0.5;
    let at = |x: f32| v(x, 0.0, r.rise * (x / r.length + 0.5));
    let along = Along {
        r: &Railing { post, ..*r },
        slots: [0, 1, 2],
        ends: [true, true],
        past: post * 0.5,
    };
    along.run(&mut p, &[at(-end), at(end)], &|q| q.z);
    p.finish()
}

/// A line of straight legs, read by how far along it a point is.
struct Line {
    points: Vec<Vec3>,
    gone: Vec<f32>,
}

impl Line {
    fn new(path: &[Vec3]) -> Option<Self> {
        let mut points: Vec<Vec3> = path.to_vec();
        points.dedup_by(|a, b| a.distance(*b) < 1e-4);
        if points.len() < 2 || !points.iter().all(|p| p.is_finite()) {
            return None;
        }
        let mut gone = vec![0.0];
        for pair in points.windows(2) {
            gone.push(gone[gone.len() - 1] + pair[0].distance(pair[1]));
        }
        Some(Self { points, gone })
    }

    fn length(&self) -> f32 {
        self.gone[self.gone.len() - 1]
    }

    /// The point `d` along it, and the way it runs there; past an end, on
    /// from it.
    fn at(&self, d: f32) -> (Vec3, Vec3) {
        let legs = self.points.len() - 1;
        let leg = (1..legs).find(|i| self.gone[*i] > d).unwrap_or(legs) - 1;
        let way = (self.points[leg + 1] - self.points[leg]).normalize();
        (self.points[leg] + way * (d - self.gone[leg]), way)
    }

    /// The points from `a` to `b` along it, its corners between them.
    fn between(&self, a: f32, b: f32) -> Vec<Vec3> {
        let mut out = vec![self.at(a).0];
        for (p, gone) in self.points.iter().zip(&self.gone) {
            if *gone > a + 1e-3 && *gone < b - 1e-3 {
                out.push(*p);
            }
        }
        out.push(self.at(b).0);
        out
    }

    /// The corners sharp enough, seen from above, to want a post.
    fn corners(&self) -> Vec<f32> {
        let flat = |i: usize| {
            (self.points[i + 1] - self.points[i])
                .truncate()
                .normalize_or_zero()
        };
        (1..self.points.len() - 1)
            .filter(|i| flat(i - 1).dot(flat(*i)) < 0.8)
            .map(|i| self.gone[i])
            .collect()
    }
}

/// A railing carried along a path: what is measured by its height.
pub(super) struct Along<'a> {
    pub r: &'a Railing,
    /// The slots of the steel, the handrail and the glass.
    pub slots: [i32; 3],
    /// Whether it has a post of its own at its start, and at its end.
    pub ends: [bool; 2],
    /// How far the handrail goes on past the last posts.
    pub past: f32,
}

impl Along<'_> {
    /// How deep the handrail is.
    fn deep(&self) -> f32 {
        if self.r.round {
            self.r.rail.max(0.01)
        } else {
            (self.r.rail * 0.65).clamp(0.01, 0.045)
        }
        .min(self.r.height * 0.2)
    }

    /// The railing along `path`, its height measured up from it; `foot` is
    /// how high the floor is under a point of it, where a post stands.
    pub(super) fn run(&self, p: &mut Pieces, path: &[Vec3], foot: &dyn Fn(Vec3) -> f32) {
        let r = self.r;
        let Some(line) = Line::new(path) else {
            return;
        };
        if !exceeds(r.height, 0.02) {
            return;
        }
        let steel = self.slots[0];
        // Posts at its ends and its corners, and between them where those
        // are too far apart.
        let mut posts = vec![0.0];
        let mut last = 0.0;
        for stop in line.corners().into_iter().chain([line.length()]) {
            let most = within(r.post_spacing, 0.1, 100.0);
            let n = ((stop - last) / most - 1e-3).ceil().clamp(1.0, 400.0) as u32;
            posts.extend((1..=n).map(|i| last + (stop - last) * i as f32 / n as f32));
            last = stop;
        }
        let half = r.post * 0.5;
        for (i, d) in posts.iter().enumerate() {
            let own = (i > 0 || self.ends[0]) && (i + 1 < posts.len() || self.ends[1]);
            if own {
                let (at, _) = line.at(*d);
                let top = at.z + r.height - self.deep() * 0.6;
                self.post(p, at.truncate().extend(foot(at)), top);
            }
        }
        for pair in posts.windows(2) {
            self.fill(p, &line, pair[0] + half, pair[1] - half, steel);
        }

        // The handrail over them all, in one.
        let up = |q: &Vec3| *q + Vec3::Z * r.height;
        let rail: Vec<Vec3> = line
            .between(-self.past, line.length() + self.past)
            .iter()
            .map(up)
            .collect();
        self.handrail(p, &rail);
    }

    /// A handrail whose top runs along `path`.
    pub(super) fn handrail(&self, p: &mut Pieces, path: &[Vec3]) {
        let deep = self.deep();
        let profile: Vec<Vec2> = if self.r.round {
            circle_profile(deep * 0.5, 16)
                .into_iter()
                .map(|q| q - v2(deep * 0.5, 0.0))
                .collect()
        } else {
            // Flat, its upper edges eased the most: a hand goes round them.
            let (w, e) = (self.r.rail.max(0.01) * 0.5, deep * 0.28);
            vec![
                v2(-deep + e * 0.4, -w),
                v2(-e, -w),
                v2(-e * 0.3, -w + e * 0.3),
                v2(0.0, -w + e),
                v2(0.0, w - e),
                v2(-e * 0.3, w - e * 0.3),
                v2(-e, w),
                v2(-deep + e * 0.4, w),
                v2(-deep, w - e * 0.4),
                v2(-deep, -w + e * 0.4),
            ]
        };
        p.bar(path, &profile, 1, self.slots[1]);
    }

    /// A post from the floor at `at` up to `top`, on a plate bolted down.
    pub(super) fn post(&self, p: &mut Pieces, at: Vec3, top: f32) {
        let (r, steel) = (self.r, self.slots[0]);
        let h = r.post * 0.5;
        if !exceeds(top - at.z, 0.02) || !exceeds(h, 0.001) {
            return;
        }
        let up = v(at.x, at.y, top);
        let plate = (h * 1.9).min(h + 0.03);
        if r.round {
            p.rod(at - Vec3::Z * 0.002, up, h, steel);
            rose(p, at, Vec3::Z, plate, 0.007, steel);
            return;
        }
        let flat = v(h, h, 0.0);
        p.block(at - flat - Vec3::Z * 0.002, up + flat, 0.002, steel);
        let wide = v(plate, plate, 0.0);
        p.block(
            at - wide - Vec3::Z * 0.001,
            at + wide + Vec3::Z * 0.007,
            0.0015,
            steel,
        );
        let bolt = (h + plate) * 0.5;
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let foot = at + v(x * bolt, y * bolt, 0.006);
            let head = (plate - h) * 0.32;
            p.turned(
                &[(0.0, 0.0), (head, 0.0), (head, 0.004), (0.0, 0.0055)],
                foot,
                Vec3::Z,
                6,
                steel,
            );
        }
    }

    /// What is between two posts, from `a` to `b` along the line.
    fn fill(&self, p: &mut Pieces, line: &Line, a: f32, b: f32, steel: i32) {
        let r = self.r;
        if !exceeds(b - a, 0.03) {
            return;
        }
        let under = r.height - self.deep() * 0.9;
        let up = |q: Vec3, z: f32| q + Vec3::Z * z;
        let bar = within(r.baluster, 0.002, r.post.max(0.004));
        match r.infill {
            Infill::Balusters => {
                // A bottom rail, and uprights from it to the handrail.
                let low = 0.09f32.min(r.height * 0.2);
                let (w, t) = ((r.post * 0.4).max(bar * 0.5 + 0.002), 0.006);
                let rail = [v2(-t, -w), v2(t, -w), v2(t, w), v2(-t, w)];
                let path: Vec<Vec3> = line
                    .between(a - r.post * 0.4, b + r.post * 0.4)
                    .iter()
                    .map(|q| up(*q, low))
                    .collect();
                p.bar(&path, &rail, 1, steel);
                // The same clear gap everywhere, beside the posts too.
                let n = spaces(b - a + bar, r.spacing);
                let pitch = (b - a + bar) / n as f32;
                for i in 1..n {
                    let (q, _) = line.at(a - bar * 0.5 + pitch * i as f32);
                    if r.round {
                        p.rod(up(q, low), up(q, under), bar * 0.5, steel);
                    } else {
                        let h = v(bar * 0.5, bar * 0.5, 0.0);
                        p.cuboid(up(q, low) - h, up(q, under) + h, steel);
                    }
                }
            }
            Infill::Bars => {
                let (low, high) = (0.1f32.min(r.height * 0.2), under - 0.06);
                let n = spaces(high - low, r.spacing).min(60);
                for i in 0..n {
                    let z = low + (high - low) * (i as f32 + 0.5) / n as f32;
                    let path: Vec<Vec3> = line
                        .between(a - r.post * 0.4, b + r.post * 0.4)
                        .iter()
                        .map(|q| up(*q, z))
                        .collect();
                    p.tube(&path, bar * 0.5, 1, steel);
                }
            }
            Infill::Glass => {
                let gap = 0.018f32.min((b - a) * 0.1);
                let (low, high) = (0.07f32.min(r.height * 0.15), under - 0.025);
                if !exceeds(high - low, 0.02) {
                    return;
                }
                let half = 0.0055;
                let path = line.between(a + gap, b - gap);
                let n = path.len();
                let rings: Vec<Vec<Vec3>> = (0..n)
                    .map(|i| {
                        let (from, to) = (path[i.max(1) - 1], path[(i + 1).min(n - 1)]);
                        let way = (to - from).truncate().normalize_or(Vec2::X);
                        let out = v(way.y, -way.x, 0.0) * half;
                        vec![
                            up(path[i] + out, low),
                            up(path[i] - out, low),
                            up(path[i] - out, high),
                            up(path[i] + out, high),
                        ]
                    })
                    .collect();
                p.loft(&rings, self.slots[2]);
                // Clamps, two at each post, that hold its edge.
                for (from, to) in [(a - 0.004, a + gap + 0.022), (b - gap - 0.022, b + 0.004)] {
                    for z in [0.2, 0.8] {
                        let z = low + (high - low) * z;
                        let path = [up(line.at(from).0, z), up(line.at(to).0, z)];
                        let (w, h) = (half + 0.007, 0.021);
                        let clamp = [
                            v2(-h, -w + 0.002),
                            v2(-h + 0.002, -w),
                            v2(h - 0.002, -w),
                            v2(h, -w + 0.002),
                            v2(h, w - 0.002),
                            v2(h - 0.002, w),
                            v2(-h + 0.002, w),
                            v2(-h, w - 0.002),
                        ];
                        p.bar(&path, &clamp, 1, steel);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pieces::tests::{closed_with_volume, part, reach};
    use super::*;

    const INFILLS: [Infill; 3] = [Infill::Balusters, Infill::Glass, Infill::Bars];

    #[test]
    fn a_railing_of_any_kind_is_solid_and_as_long_and_high_as_asked() {
        for infill in INFILLS {
            for (round, rise) in [(false, 0.0), (true, 0.0), (false, 1.2), (true, -0.6)] {
                let m = railing(&Railing {
                    infill,
                    round,
                    rise,
                    ..Railing::default()
                });
                closed_with_volume(&m);
                let b = m.bounds();
                let what = format!("{infill:?} {round} {rise}: {} {}", b.min, b.max);
                assert!((b.max.z - 1.0 - rise.max(0.0)).abs() < 0.03, "{what}");
                assert!((b.min.z - rise.min(0.0)).abs() < 0.03, "{what}");
                assert!((b.max.x - b.min.x - 3.0).abs() < 0.08, "{what}");
            }
        }
    }

    /// No gap a child's head goes through, and a post wherever two would be
    /// too far apart.
    #[test]
    fn balusters_and_posts_stand_as_close_as_asked() {
        let of = |length, post_spacing| {
            let m = railing(&Railing {
                length,
                post_spacing,
                ..Railing::default()
            });
            let mut at: Vec<f32> = part(&m, 0)
                .iter()
                .filter(|p| (p.z - 0.5).abs() < 0.5 && p.z > 0.9)
                .map(|p| p.x)
                .collect();
            at.sort_by(f32::total_cmp);
            at.windows(2).map(|p| p[1] - p[0]).fold(0.0, f32::max)
        };
        for length in [1.0, 1.7, 3.0, 4.4, 10.0] {
            for post in [0.9, 1.0, 1.5] {
                let gap = of(length, post);
                assert!(gap < 0.1, "{length} m, posts at {post}: {gap}");
            }
        }
        let posts = |length, post_spacing| {
            let m = railing(&Railing {
                length,
                post_spacing,
                infill: Infill::Glass,
                ..Railing::default()
            });
            part(&m, 2).len() / 24
        };
        assert_eq!(posts(3.0, 1.5), 2, "two sheets between three posts");
        assert_eq!(posts(3.0, 1.4), 3);
        assert_eq!(posts(3.0, 9.0), 1);
    }

    /// Along a path with a corner and a change of slope: the handrail stays
    /// its height over it, and a post stands at the corner.
    #[test]
    fn a_railing_goes_round_a_corner() {
        for infill in INFILLS {
            let r = Railing {
                infill,
                ..Railing::default()
            };
            let mut p = Pieces::default();
            let path = [v(0., 0., 0.), v(0., 2., 1.), v(0., 3., 1.), v(2., 3., 1.)];
            Along {
                r: &r,
                slots: [0, 1, 2],
                ends: [true, false],
                past: 0.0,
            }
            .run(&mut p, &path, &|q| q.z);
            let m = p.finish();
            closed_with_volume(&m);
            let (_, hi) = reach(&part(&m, 1));
            assert!((hi.z - 2.0).abs() < 0.02, "{hi}");
            let at_corner = part(&m, 0)
                .iter()
                .filter(|q| (q.x.abs() < 0.03) && (q.y - 3.0).abs() < 0.03 && q.z > 1.8)
                .count();
            assert!(at_corner > 0, "{infill:?}");
        }
    }

    #[test]
    fn sizes_that_leave_no_room_do_not_crash() {
        let nan = f32::NAN;
        for infill in INFILLS {
            for (length, height, post, spacing) in [
                (0.001, 1.0, 1.0, 0.1),
                (nan, 1.0, nan, nan),
                (3.0, nan, 0.05, 0.1),
                (3.0, 0.01, 0.05, 0.0),
                (900.0, 1.0, 0.05, 0.001),
            ] {
                let m = railing(&Railing {
                    length,
                    height,
                    post,
                    spacing,
                    infill,
                    post_spacing: nan,
                    ..Railing::default()
                });
                assert!(m.positions().iter().all(|p| p.is_finite()));
            }
        }
    }
}
