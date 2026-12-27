//! What a vertex of a cloth lies on: the planes it may not go behind in the
//! coming step.
//!
//! Looked for before the colliders move and used after. A collider that
//! comes at the cloth would otherwise be past it by the time anything is
//! looked for; and a point of it that was under a vertex says, by where it
//! went, how the vertex is carried along.

use kreate_math::DVec3;

use crate::physics::collide::{Collider, On};

/// How many colliders at once a vertex is held off.
const MOST: usize = 2;

/// How fast one that starts out too near is let out, metres a second: at
/// once would throw it.
const LET_OUT: f64 = 0.5;

/// A collider near a vertex.
#[derive(Clone, Copy, Debug, Default)]
struct Near {
    collider: u32,
    on: On,
    /// Where that point of it was, and how far from it the vertex.
    point: DVec3,
    apart: f64,
    /// The way from it to the vertex, along the triangle's own axes, so that
    /// it turns with it.
    way: DVec3,
}

/// A plane a vertex stays in front of.
#[derive(Clone, Copy, Debug, Default)]
pub struct Plane {
    pub normal: DVec3,
    /// `normal · x` is at least this, before the collider has moved.
    pub at: f64,
    /// How much more by when it has.
    pub rise: f64,
    /// How far the collider moves there in the step.
    pub slip: DVec3,
    /// Friction: how much of the push it can hold sideways.
    pub grip: f64,
}

/// What a vertex may touch in a step.
#[derive(Clone, Copy, Debug, Default)]
pub struct Touch {
    near: [Near; MOST],
    planes: [Plane; MOST],
    count: usize,
    /// How far it may go without having to be looked at again.
    clear: f64,
}

/// Friction as the settings have it, 0 slides and 1 sticks, as what it can
/// hold of the push.
pub fn grip(friction: f64) -> f64 {
    let f = friction.clamp(0.0, 1.0);
    if f >= 0.999 {
        1e9
    } else {
        f / (1.0 - f)
    }
}

impl Touch {
    /// What is near `x`, which is about to go `by` while the colliders go on
    /// to `done` of their way. `room` is a list to use, whatever is in it.
    pub fn look(
        x: DVec3,
        by: DVec3,
        done: f64,
        colliders: &[&Collider],
        room: &mut Vec<u32>,
    ) -> Self {
        let mut out = Self {
            clear: f64::INFINITY,
            ..Self::default()
        };
        let p = x.as_vec3();
        for (c, collider) in colliders.iter().enumerate() {
            let gap = f64::from(collider.gap());
            let go = by.length() * 1.5 + collider.stride_to(done);
            let reach = gap + go;
            out.clear = out.clear.min(go);
            let Some(on) = collider.nearest_on(p, reach as f32, room) else {
                continue;
            };
            let point = collider.point(on).as_dvec3();
            let off = x - point;
            let apart = off.length();
            let axes = collider.axes(on.triangle);
            let way = if apart > 1e-7 {
                off / apart
            } else {
                axes.z_axis
            };
            let near = Near {
                collider: c as u32,
                on,
                point,
                apart,
                way: axes.transpose() * way,
            };
            // The nearest ones, should there be more than are kept.
            let slack = apart - gap;
            let at = (0..out.count)
                .find(|k| {
                    let o = &out.near[*k];
                    o.apart - f64::from(colliders[o.collider as usize].gap()) > slack
                })
                .unwrap_or(out.count);
            if at < MOST {
                out.near[at..].rotate_right(1);
                out.near[at] = near;
                out.count = (out.count + 1).min(MOST);
            }
        }
        out
    }

    /// The planes, now that the colliders are where they will be at the end
    /// of a step of `dt` seconds.
    pub fn place(&mut self, colliders: &[&Collider], dt: f64) {
        for (near, plane) in self.near.iter().zip(&mut self.planes).take(self.count) {
            let c = colliders[near.collider as usize];
            let point = c.point(near.on).as_dvec3();
            let normal = (c.axes(near.on.triangle) * near.way).normalize_or_zero();
            let gap = f64::from(c.gap());
            let from = gap.min(near.apart);
            let slip = point - near.point;
            *plane = Plane {
                normal,
                at: normal.dot(near.point) + from,
                rise: normal.dot(slip) + gap.min(from + LET_OUT * dt) - from,
                slip,
                grip: grip(f64::from(c.friction)),
            };
        }
    }

    pub fn planes(&self) -> &[Plane] {
        &self.planes[..self.count]
    }

    /// `to`, or where a vertex that `start`ed a part of the step elsewhere is
    /// kept in front of its planes. The part is `part` of the step and ends
    /// `done` of the way through it.
    #[inline]
    pub fn hold(&self, mut to: DVec3, start: DVec3, part: f64, done: f64) -> DVec3 {
        // Twice when there is more than one: out of the one may be into the
        // other.
        for p in self.planes().iter().cycle().take(match self.count {
            0 | 1 => self.count,
            n => n * 2,
        }) {
            let short = p.at + p.rise * done - p.normal.dot(to);
            if short <= 0.0 {
                continue;
            }
            to += p.normal * short;
            let slid = to - start - p.slip * part;
            let along = slid - p.normal * slid.dot(p.normal);
            let far = along.length();
            if far > 1e-12 {
                // Held back by as much as the push can hold.
                to -= along * (short * p.grip / far).min(1.0);
            }
        }
        to
    }

    /// `x`, or if it went through a collider or hard up against it on the
    /// way from `start`, where it is kept.
    pub fn keep_out(
        &self,
        start: DVec3,
        x: DVec3,
        colliders: &[&Collider],
        room: &mut Vec<u32>,
    ) -> DVec3 {
        if self.count == 0 && x.distance(start) <= self.clear {
            return x;
        }
        let mut x = x;
        for (k, c) in colliders.iter().enumerate() {
            let carried = self
                .near
                .iter()
                .zip(&self.planes)
                .take(self.count)
                .find(|(n, _)| n.collider as usize == k)
                .map_or(DVec3::ZERO, |(_, p)| p.slip);
            let from = (start + carried).as_vec3();
            if let Some(out) = c.keep_out(from, x.as_vec3(), room) {
                x = out.as_dvec3();
            }
        }
        x
    }
}
