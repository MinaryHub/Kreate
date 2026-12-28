//! One strand through one step of time.
//!
//! A strand is a thin elastic rod: a chain of short pieces, each of which
//! lies somewhere and is turned some way. It hardly stretches, and it is held
//! at its root, where it leaves the skin in a direction of its own. A piece
//! would rather be turned from the one before it as it is at rest, and what
//! it takes to turn it otherwise is the strand's stiffness; so a lock that is
//! curled at rest is so again when nothing pulls. (Those are the Cosserat
//! rods of Pai and of Kugelstadt and Schömer.)
//!
//! The step is an implicit one: where everything is at its end is where what
//! it weighs, what bends it and what it lies on come to a balance. That is a
//! system of equations in which a piece has to do only with its neighbours,
//! and such a one is solved outright, from root to tip and back. So a strand
//! is as stiff and as long as it is said to be, however many pieces it has
//! and however few the steps are, where one that is put right piece by piece
//! is slack when it has many.

use kreate_math::{DMat3, DQuat, DVec3};

/// The weight of a metre of hair is its measure: stiffness is given as what
/// holds up so much of its own length, on this world whatever the scene's
/// gravity is.
const WEIGHT: f64 = 9.81;

/// How much a strand gives, hanging by its root, as a part of its length.
const GIVE: f64 = 2e-4;

/// How long bending goes on after what bent it, seconds: what quietens a
/// strand that nothing touches.
const TIRED: f64 = 0.015;

/// The least of its own length a strand's stiffness holds up: something has
/// to say how a piece is turned about itself.
const SLACK: f64 = 0.01;

/// How far from its root a strand that is held there is, as a part of its
/// length.
const HELD: f64 = 0.45;

/// How hard a strand is kept off what it lies on, as against how hard it is
/// to move in one step.
const HARD: f64 = 200.0;

/// How slow a point goes that friction holds, metres a second.
const CREEP: f64 = 2e-3;

/// How often the balance is looked for again from where it was last found.
const ROUNDS: usize = 6;

/// How far a piece is turned at once, radians: what was worked out for the
/// way it lies says little about others.
const TURN: f64 = 0.7;

/// How many things at once a point is kept off.
pub const MOST: usize = 2;

/// What a strand is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rod {
    /// The length of one of its pieces.
    pub piece: f64,
    /// The length of it that its stiffness holds up: a strand a good deal
    /// shorter stands, one a good deal longer hangs.
    pub stands: f64,
    /// How much more than that it holds up where it leaves the skin. It has
    /// none of it left from [`HELD`] of its length on.
    pub hold: f64,
    /// How much of a point's speed the air takes each second, as the rate of
    /// it.
    pub drag: f64,
}

/// A plane a point stays in front of.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Plane {
    pub normal: DVec3,
    /// `normal · x` is at least this.
    pub at: f64,
    /// How far what it lies on moves there in the step.
    pub slip: DVec3,
    /// How much of the push friction can hold sideways.
    pub grip: f64,
}

/// What a point may touch in a step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Touch {
    planes: [Plane; MOST],
    count: usize,
}

impl Touch {
    pub fn add(&mut self, plane: Plane) {
        if self.count < MOST {
            self.planes[self.count] = plane;
            self.count += 1;
        }
    }

    fn planes(&self) -> &[Plane] {
        &self.planes[..self.count]
    }
}

/// What a strand is asked to do in a step.
#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    /// How each piece is turned from the one before at rest, the first from
    /// the frame at the root.
    pub rest: &'a [DQuat],
    /// That frame, before the step and after it. Its last axis is the skin's
    /// normal.
    pub before: DQuat,
    pub after: DQuat,
    /// How fast each point would go if the strand did not hold it.
    pub speed: &'a [DVec3],
    /// The air's speed at each.
    pub air: &'a [DVec3],
    /// What the hair round each pushes it by, metres a second squared, and
    /// how much less that is a metre along the way it pushes.
    pub push: &'a [DVec3],
    pub less: f64,
    pub touch: &'a [Touch],
    /// Seconds.
    pub step: f64,
}

/// Room to work in, kept from one strand to the next.
#[derive(Clone, Debug, Default)]
pub struct Room {
    start: Vec<DVec3>,
    bent: Vec<DVec3>,
    /// Two rows of the system for each piece, how it is turned and where its
    /// end is: a row's share in itself, in the row before, and in the one
    /// before that, which is alike in all directions.
    own: Vec<DMat3>,
    one: Vec<DMat3>,
    two: Vec<f64>,
    push: Vec<DVec3>,
}

/// The way a piece that is turned so goes.
#[inline]
pub fn way(turn: DQuat) -> DVec3 {
    turn * DVec3::Z
}

/// How each piece of a strand that goes `ways` is turned from the one before,
/// unit length each, where its root's frame is `root`: not twisted anywhere.
pub fn at_rest(root: DQuat, ways: impl Iterator<Item = DVec3>) -> impl Iterator<Item = DQuat> {
    let mut frame = root;
    ways.map(move |to| {
        let next = (DQuat::from_rotation_arc(way(frame), to) * frame).normalize();
        let turned = frame.conjugate() * next;
        frame = next;
        turned
    })
}

/// How each piece of a strand at rest is turned, where its root's frame is
/// `root`.
pub fn grown(root: DQuat, rest: &[DQuat]) -> impl Iterator<Item = DQuat> + '_ {
    let mut frame = root;
    rest.iter().map(move |turned| {
        frame = (frame * *turned).normalize();
        frame
    })
}

/// `a bᵀ`.
fn outer(a: DVec3, b: DVec3) -> DMat3 {
    DMat3::from_cols(a * b.x, a * b.y, a * b.z)
}

/// What `v` is crossed with by `a`, as a matrix.
fn crossed(a: DVec3) -> DMat3 {
    DMat3::from_cols(
        DVec3::new(0.0, a.z, -a.y),
        DVec3::new(-a.z, 0.0, a.x),
        DVec3::new(a.y, -a.x, 0.0),
    )
}

fn even(by: f64) -> DMat3 {
    DMat3::from_diagonal(DVec3::splat(by))
}

/// The turn that takes `from` to `to`, about its axis and as long as its
/// angle.
fn between(from: DQuat, to: DQuat) -> DVec3 {
    let q = to * from.conjugate();
    let q = if q.w < 0.0 { -q } else { q };
    let v = DVec3::new(q.x, q.y, q.z);
    let s = v.length();
    if s < 1e-9 {
        v * 2.0
    } else {
        v * (2.0 * s.atan2(q.w) / s)
    }
}

impl Rod {
    /// Takes a strand through a step. `x` is where its points were and `turn`
    /// how its pieces were turned, and they are left as they are after it.
    /// The first point is the root, which the caller has moved already.
    pub fn step(&self, x: &mut [DVec3], turn: &mut [DQuat], ask: &Ask<'_>, room: &mut Room) {
        let n = ask.rest.len();
        debug_assert!(x.len() == n + 1 && turn.len() == n);
        let (h, piece) = (ask.step, self.piece);
        if n == 0 || h <= 0.0 || piece <= 0.0 {
            return;
        }
        let long = piece * n as f64;
        let stretch = WEIGHT * long / (GIVE * piece);
        // How hard it is to bend where a piece begins.
        let bends = |k: usize| {
            let near = (1.0 - k as f64 / (n as f64 * HELD)).max(0.0);
            let stands = self.stands.max(SLACK * long) + self.hold * near * near;
            WEIGHT * stands.powi(3) / piece
        };
        let tired = TIRED / h;
        let hold = 1.0 / (h * h) + self.drag / h;
        // How far each piece is turned from where the one before would have
        // it.
        let off = |turn: &[DQuat], root: DQuat, k: usize| {
            let on = if k == 0 { root } else { turn[k - 1] };
            between(on * ask.rest[k], turn[k])
        };
        room.start.clear();
        room.start.extend_from_slice(x);
        room.bent.clear();
        room.bent.extend((0..n).map(|k| off(turn, ask.before, k)));
        for (x, speed) in x.iter_mut().zip(ask.speed).skip(1) {
            *x += *speed * h;
        }
        for _ in 0..ROUNDS {
            for list in [&mut room.own, &mut room.one] {
                list.clear();
                list.resize(2 * n, DMat3::ZERO);
            }
            room.two.clear();
            room.two.resize(2 * n, 0.0);
            room.push.clear();
            room.push.resize(2 * n, DVec3::ZERO);
            for k in 0..n {
                let i = k + 1;
                let (row, end) = (2 * k, 2 * k + 1);
                // What its end would do by itself, and the air it goes
                // through. An end has half of each piece it is an end of.
                let m = if i < n { piece } else { piece * 0.5 };
                let was = room.start[i];
                let free = was + ask.speed[i] * h;
                let with = was + ask.air[i] * h;
                let goal = (free / (h * h) + with * (self.drag / h)) / hold;
                room.own[end] += even(m * hold);
                room.push[end] -= (x[i] - goal) * (m * hold);
                // What the hair round it does.
                if let Some(out) = ask.push[i].try_normalize() {
                    let gone = out.dot(x[i] - was);
                    let push = ask.push[i].length() - ask.less * gone;
                    room.push[end] += out * (push * m);
                    room.own[end] += outer(out, out) * (ask.less * m);
                }
                // What it lies on.
                for p in ask.touch[i].planes() {
                    let deep = p.at - p.normal.dot(x[i]);
                    if deep <= 0.0 {
                        continue;
                    }
                    let hard = HARD * m / (h * h);
                    room.push[end] += p.normal * (hard * deep);
                    let across = outer(p.normal, p.normal);
                    room.own[end] += across * hard;
                    let slid = x[i] - was - p.slip;
                    let slid = slid - p.normal * slid.dot(p.normal);
                    let grip = p.grip * hard * deep / slid.length().max(CREEP * h);
                    room.push[end] -= slid * grip;
                    room.own[end] += (DMat3::IDENTITY - across) * grip;
                }
                // It reaches from end to end, the way it is turned.
                let d = way(turn[k]);
                let pull = (x[i] - x[i - 1] - d * piece) * stretch;
                let lever = crossed(d) * (stretch * piece);
                room.push[end] -= pull;
                room.push[row] += d.cross(pull) * piece;
                room.own[end] += even(stretch);
                room.one[end] = lever;
                // Pulled, it is harder to turn; pushed, it gives way.
                let taut = stretch * piece * piece + pull.dot(d).max(0.0) * piece;
                room.own[row] += (DMat3::IDENTITY - outer(d, d)) * taut;
                if k > 0 {
                    room.push[end - 2] += pull;
                    room.own[end - 2] += even(stretch);
                    room.two[end] = -stretch;
                    room.one[row] = lever;
                }
                // Its bend and its twist. The skin holds the direction at the
                // root itself, half a piece away.
                let b = if k == 0 { 2.0 * bends(0) } else { bends(k) };
                let by = off(turn, ask.after, k);
                let force = by * b + (by - room.bent[k]) * (b * tired);
                let b = b * (1.0 + tired);
                room.push[row] -= force;
                room.own[row] += even(b);
                if k > 0 {
                    room.push[row - 2] += force;
                    room.own[row - 2] += even(b);
                    room.two[row] = -b;
                }
            }
            solve(room);
            let mut most: f64 = 0.0;
            for k in 0..n {
                let by = room.push[2 * k];
                if by.is_finite() {
                    let by = by.clamp_length_max(TURN);
                    turn[k] = (DQuat::from_scaled_axis(by) * turn[k]).normalize();
                }
                let by = room.push[2 * k + 1];
                if by.is_finite() {
                    most = most.max(by.length());
                    // No further at once than a piece is long.
                    x[k + 1] += by.clamp_length_max(piece);
                }
            }
            if most < piece * 1e-4 {
                break;
            }
        }
    }
}

/// Solves the system in `room` for how far everything goes, and leaves that
/// in `push`.
fn solve(room: &mut Room) {
    let Room {
        own,
        one,
        two,
        push,
        ..
    } = room;
    let n = own.len();
    // Each row less what the two above it account for; `own` becomes the
    // inverse of what is left, and `one` how much of the row above was taken.
    for i in 0..n {
        let mut left = own[i];
        let mut rhs = push[i];
        if i >= 2 && two[i] != 0.0 {
            let c = two[i];
            let (above, inverse) = (one[i - 1].transpose(), own[i - 2]);
            one[i] -= above * c;
            left -= inverse * (c * c);
            rhs -= inverse * push[i - 2] * c;
        }
        if i >= 1 {
            let b = one[i];
            let l = b * own[i - 1];
            left -= b * l.transpose();
            rhs -= l * push[i - 1];
            one[i] = l;
        }
        own[i] = left.inverse();
        push[i] = rhs;
    }
    for i in (0..n).rev() {
        let mut by = push[i];
        if i + 2 < n {
            by -= push[i + 2] * two[i + 2];
        }
        let mut by = own[i] * by;
        if i + 1 < n {
            by -= one[i + 1].transpose() * push[i + 1];
        }
        push[i] = by;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: DVec3 = DVec3::new(0.0, 0.0, -9.81);

    /// A strand that goes `ways` at rest, let go from `x` and come to rest.
    fn settled(
        rod: Rod,
        ways: &[DVec3],
        x: Option<Vec<DVec3>>,
        fall: DVec3,
        (step, seconds): (f64, f64),
    ) -> Vec<DVec3> {
        let n = ways.len();
        let root = DQuat::from_rotation_arc(DVec3::Z, ways[0]);
        let rest: Vec<DQuat> = at_rest(root, ways.iter().copied()).collect();
        let mut turn: Vec<DQuat> = grown(root, &rest).collect();
        for (t, w) in turn.iter().zip(ways) {
            assert!(way(*t).distance(*w) < 1e-9, "the same ways come out of it");
        }
        let mut x = x.unwrap_or_else(|| {
            let mut at = DVec3::ZERO;
            let ends = ways.iter().map(|w| {
                at += *w * rod.piece;
                at
            });
            std::iter::once(DVec3::ZERO).chain(ends).collect()
        });
        for (k, t) in turn.iter_mut().enumerate() {
            let to = (x[k + 1] - x[k]).normalize();
            *t = DQuat::from_rotation_arc(way(*t), to) * *t;
        }
        let (air, touch) = (vec![DVec3::ZERO; n + 1], vec![Touch::default(); n + 1]);
        let mut v = vec![DVec3::ZERO; n + 1];
        let mut room = Room::default();
        for _ in 0..(seconds / step) as usize {
            let was = x.clone();
            let speed: Vec<DVec3> = v.iter().map(|v| *v + fall * step).collect();
            let ask = Ask {
                rest: &rest,
                before: root,
                after: root,
                speed: &speed,
                air: &air,
                push: &air,
                less: 0.0,
                touch: &touch,
                step,
            };
            rod.step(&mut x, &mut turn, &ask, &mut room);
            for i in 1..=n {
                v[i] = (x[i] - was[i]) / step;
            }
        }
        assert!(x.iter().all(|p| p.is_finite()));
        x
    }

    fn rod(long: f64, pieces: usize, stands: f64) -> Rod {
        Rod {
            piece: long / pieces as f64,
            stands,
            hold: 0.0,
            drag: 8.0,
        }
    }

    #[test]
    fn a_stiff_strand_sags_as_a_beam_does_whatever_it_is_cut_into() {
        // A beam held at one end sinks at the other by w·L⁴ ∕ 8B, and here
        // B ∕ w is `stands` cubed.
        let (long, stands) = (0.2, 0.4);
        let beam = f64::powi(long, 4) / (8.0 * f64::powi(stands, 3));
        for pieces in [6, 12, 40] {
            for step in [0.004, 0.02] {
                let ways = vec![DVec3::X; pieces];
                let x = settled(rod(long, pieces, stands), &ways, None, G, (step, 4.0));
                let sunk = -x[pieces].z;
                assert!(
                    (sunk / beam - 1.0).abs() < 0.08,
                    "{pieces} pieces, {step} s: {sunk} for {beam}"
                );
            }
        }
    }

    #[test]
    fn a_soft_strand_hangs_and_keeps_its_length() {
        for pieces in [4, 16, 64] {
            let ways = vec![DVec3::X; pieces];
            let x = settled(rod(0.5, pieces, 0.02), &ways, None, G, (0.005, 5.0));
            let long: f64 = x.windows(2).map(|w| w[0].distance(w[1])).sum();
            assert!((long - 0.5).abs() < 0.5 * 0.002, "{pieces}: {long}");
            assert!(x[pieces].z < -0.42, "{pieces}: hangs to {}", x[pieces].z);
        }
    }

    #[test]
    fn a_curl_is_a_curl_again_when_nothing_pulls() {
        let pieces = 20;
        let ways: Vec<DVec3> = (0..pieces)
            .map(|k| {
                let a = k as f64 * 0.5;
                DVec3::new(a.cos(), a.sin(), 0.4).normalize()
            })
            .collect();
        let made = rod(0.2, pieces, 0.1);
        let curl = settled(made, &ways, None, DVec3::ZERO, (0.005, 0.005));
        // Pulled out straight, and let go.
        let straight = (0..=pieces).map(|k| DVec3::Z * (0.01 * k as f64)).collect();
        let x = settled(made, &ways, Some(straight), DVec3::ZERO, (0.005, 4.0));
        for (a, b) in x.iter().zip(&curl) {
            assert!(a.distance(*b) < 0.002, "{a} for {b}");
        }
    }
}
