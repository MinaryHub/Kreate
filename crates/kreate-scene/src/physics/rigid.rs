//! Rigid bodies: shapes that fall, hit, slide and come to rest.
//!
//! # The method
//!
//! Sequential impulses (Catto), over several small steps a frame. Each step:
//! gravity and damping change the velocities, the contacts are found, each
//! contact's impulse is solved a few times round — never pulling, and
//! friction never more than the friction coefficient times the push — and the
//! bodies move. A small velocity bias pushes overlapping bodies apart.
//!
//! A robot's parts are bodies too, moved by its joints: see [`super::limbs`]. A
//! push on one is a push on all of its joints at once.
//!
//! # The contacts
//!
//! A convex body is held two ways at once: as the planes bounding it, and as
//! points on its corners and edges. A contact is a point of one body inside
//! the other's planes, so a box lying on a box touches at four corners, which
//! is what lets a stack stand. What that misses is two edges crossing with no
//! corner inside either body; with a box's edge midpoints among its points the
//! cases that matter for falling and stacking are held.
//!
//! A convex hull is approximated by the 26 planes of a k-DOP — the axes, the
//! diagonals of the faces and of the box — with its extreme vertices as its
//! points. That is a little fuller than the true hull at its corners and is
//! what a renderer's eye cannot tell from it once the object is moving.
//!
//! A passive body's own triangles (`CollisionShape::Mesh`) are a two-sided
//! surface: a point is in contact when it is behind the triangle nearest it,
//! as seen from the moving body's middle.

use std::collections::HashMap;

use kreate_math::{DMat3, DQuat, DVec3, Vec3};
use rayon::prelude::*;

use super::collide::Collider;
use super::limbs::{Frame, Machine};
use super::CollisionShape;

/// A body's shape, in its own frame — its centre at the origin.
#[derive(Clone, Debug)]
pub enum Shape {
    Sphere {
        radius: f64,
    },
    Hull {
        /// Corners (and edge middles) tested against other bodies.
        points: Vec<DVec3>,
        /// Outward unit normal and distance from the centre, `n·x <= d` inside.
        planes: Vec<(DVec3, f64)>,
        /// Half the box round it.
        half: DVec3,
        /// Its edges, end to end, where they are known — a box's — for the
        /// contact two edges make crossing with no corner inside either.
        edges: Vec<[DVec3; 2]>,
    },
    /// Triangles in the world. Passive only.
    Mesh(Box<Collider>),
}

/// One body.
#[derive(Clone, Debug)]
pub struct Body {
    /// Centre of mass, in the world.
    pub pos: DVec3,
    pub rot: DQuat,
    pub vel: DVec3,
    /// Angular velocity, radians a second, in the world.
    pub spin: DVec3,
    pub inv_mass: f64,
    /// The inverse of the inertia about the body's own axes.
    pub inv_inertia: DVec3,
    pub shape: Shape,
    pub friction: f64,
    pub bounciness: f64,
    pub linear_damping: f64,
    pub angular_damping: f64,
    /// The fraction of the world's gravity that pulls it.
    pub gravity: f64,
    /// A ball round the shape, for a quick "can these two touch".
    reach: f64,
    /// Resting dynamic bodies sleep until something moving touches them.
    pub sleeping: bool,
    sleep_timer: f64,
    /// The machine's limb it is a shape of: that moves it, not the pushes on
    /// it.
    held: Option<Held>,
}

/// Which limb of which machine a body is a shape of, and where on it.
#[derive(Clone, Copy, Debug)]
struct Held {
    machine: usize,
    limb: usize,
    at: Frame,
}

/// The 26 directions of a k-DOP: the axes, and the diagonals of the faces and
/// of the box.
fn dop_directions() -> Vec<DVec3> {
    let mut out = Vec::new();
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                if (x, y, z) != (0, 0, 0) {
                    out.push(DVec3::new(x as f64, y as f64, z as f64).normalize());
                }
            }
        }
    }
    out
}

impl Body {
    /// A box of half size `half`, centred at `pos`.
    pub fn cuboid(pos: DVec3, rot: DQuat, half: DVec3, mass: f64) -> Self {
        let h = half.max(DVec3::splat(1e-4));
        let mut points = Vec::new();
        for x in [-1.0, 1.0] {
            for y in [-1.0, 1.0] {
                for z in [-1.0, 1.0] {
                    points.push(h * DVec3::new(x, y, z));
                }
            }
        }
        // The edges' middles: a box landing on an edge.
        let pairs = [
            (0, 1),
            (2, 3),
            (4, 5),
            (6, 7),
            (0, 2),
            (1, 3),
            (4, 6),
            (5, 7),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];
        let edges: Vec<[DVec3; 2]> = pairs
            .iter()
            .map(|(a, b)| [points[*a], points[*b]])
            .collect();
        for (a, b) in pairs {
            points.push((points[a] + points[b]) * 0.5);
        }
        let planes = vec![
            (DVec3::X, h.x),
            (-DVec3::X, h.x),
            (DVec3::Y, h.y),
            (-DVec3::Y, h.y),
            (DVec3::Z, h.z),
            (-DVec3::Z, h.z),
        ];
        Self::with_shape(
            pos,
            rot,
            Shape::Hull {
                points,
                planes,
                half: h,
                edges,
            },
            mass,
        )
    }

    /// A ball.
    pub fn ball(pos: DVec3, radius: f64, mass: f64) -> Self {
        Self::with_shape(
            pos,
            DQuat::IDENTITY,
            Shape::Sphere {
                radius: radius.max(1e-4),
            },
            mass,
        )
    }

    /// The convex shape round `points`, given in the world; the body is
    /// turned as `rot` says, and centred on the middle of the points' box in
    /// that frame.
    pub fn hull(points: &[DVec3], rot: DQuat, mass: f64) -> Self {
        Self::hull_by(points, rot, mass, 0)
    }

    /// The shape an object is said to collide as, round its points in the
    /// world, turned as `rot` says. A hull with enough corners round each of
    /// its axes for a wheel to roll.
    pub fn shaped(shape: CollisionShape, points: &[DVec3], rot: DQuat, mass: f64) -> Self {
        if shape == CollisionShape::ConvexHull || shape == CollisionShape::Mesh {
            return Self::hull_by(points, rot, mass, 48);
        }
        let inv = rot.inverse();
        let (lo, hi) = points.iter().map(|p| inv * *p).fold(
            (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
            |(lo, hi), p| (lo.min(p), hi.max(p)),
        );
        let (centre, half) = (rot * ((lo + hi) * 0.5), (hi - lo) * 0.5);
        match shape {
            CollisionShape::Sphere => Self::ball(centre, half.max_element(), mass),
            _ => Self::cuboid(centre, rot, half, mass),
        }
    }

    fn hull_by(points: &[DVec3], rot: DQuat, mass: f64, round: usize) -> Self {
        let inv = rot.inverse();
        let local: Vec<DVec3> = points.iter().map(|p| inv * *p).collect();
        let (lo, hi) = local.iter().fold(
            (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        );
        if local.is_empty() {
            return Self::cuboid(DVec3::ZERO, rot, DVec3::splat(0.5), mass);
        }
        let centre = (lo + hi) * 0.5;
        let local: Vec<DVec3> = local.iter().map(|p| *p - centre).collect();
        let half = ((hi - lo) * 0.5).max(DVec3::splat(1e-4));
        let dirs = dop_directions();
        let planes: Vec<(DVec3, f64)> = dirs
            .iter()
            .map(|d| (*d, local.iter().map(|p| p.dot(*d)).fold(f64::MIN, f64::max)))
            .collect();
        // The extreme vertices in many directions: the hull's corners.
        let mut extremes: Vec<DVec3> = Vec::new();
        let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
        let mut sample = dirs.clone();
        for i in 0..64 {
            let z = 1.0 - 2.0 * (i as f64 + 0.5) / 64.0;
            let r = (1.0 - z * z).sqrt();
            sample.push(DVec3::new(
                r * (golden * i as f64).cos(),
                r * (golden * i as f64).sin(),
                z,
            ));
        }
        for i in 0..round {
            let a = std::f64::consts::TAU * i as f64 / round as f64;
            let (s, c) = a.sin_cos();
            // A little to either side of straight out, for the rim on each.
            for tilt in [-0.1, 0.1] {
                sample.extend([
                    DVec3::new(c, s, tilt),
                    DVec3::new(tilt, c, s),
                    DVec3::new(s, tilt, c),
                ]);
            }
        }
        for d in sample {
            let best = local
                .iter()
                .copied()
                .max_by(|a, b| a.dot(d).total_cmp(&b.dot(d)))
                .unwrap_or(DVec3::ZERO);
            if !extremes.iter().any(|e| e.distance_squared(best) < 1e-12) {
                extremes.push(best);
            }
        }
        Self::with_shape(
            rot * centre,
            rot,
            Shape::Hull {
                points: extremes,
                planes,
                half,
                edges: Vec::new(),
            },
            mass,
        )
    }

    /// The convex shape round points that lie in a plane, given depth on the
    /// side gravity pulls to: a floor that is a plane. A body is held up by
    /// being inside of another, and a plane has no inside. `None` when they do
    /// not lie in a plane, or when it stands upright and either side of it is
    /// the front.
    pub fn slab(points: &[DVec3], rot: DQuat, gravity: DVec3) -> Option<Self> {
        let normal = flat(points)?;
        let along = normal.dot(gravity.normalize_or_zero());
        if along.abs() < 0.2 {
            return None;
        }
        let first = points[0];
        let reach = points.iter().map(|p| p.distance(first));
        let depth = (reach.fold(0.0, f64::max) * 0.1).clamp(0.1, 0.3);
        let below = normal * (depth * along.signum());
        // Its own axes along the plane, or the planes round it would not be.
        let square = [DVec3::X, DVec3::Y, DVec3::Z].map(|a| (rot * a).dot(normal).abs());
        let rot = match square.iter().any(|d| *d > 1.0 - 1e-6) {
            true => rot,
            false => DQuat::from_rotation_arc(DVec3::Z, normal),
        };
        let all: Vec<DVec3> = points.iter().flat_map(|p| [*p, *p + below]).collect();
        // A rectangle's is a box, which knows its edges.
        let inv = rot.inverse();
        let local: Vec<DVec3> = all.iter().map(|p| inv * *p).collect();
        let (lo, hi) = local.iter().fold(
            (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        );
        let near = (hi - lo).length() * 1e-5;
        let cornered = [0, 1, 2, 3, 4, 5, 6, 7].iter().all(|i| {
            let side = |axis: usize| {
                if i & (1 << axis) == 0 {
                    lo[axis]
                } else {
                    hi[axis]
                }
            };
            let corner = DVec3::new(side(0), side(1), side(2));
            local.iter().any(|p| p.distance(corner) <= near)
        });
        let body = match cornered {
            true => Self::cuboid(rot * ((lo + hi) * 0.5), rot, (hi - lo) * 0.5, 0.0),
            false => Self::hull(&all, rot, 0.0),
        };
        Some(body.fixed())
    }

    /// A passive body of triangles.
    pub fn mesh(collider: Collider) -> Self {
        let b = collider.bounds();
        let centre = ((b.min + b.max) * 0.5).as_dvec3();
        let mut body = Self::with_shape(
            centre,
            DQuat::IDENTITY,
            Shape::Mesh(Box::new(collider)),
            0.0,
        );
        body.reach = ((b.max - b.min) * 0.5).as_dvec3().length();
        body
    }

    fn with_shape(pos: DVec3, rot: DQuat, shape: Shape, mass: f64) -> Self {
        let (inertia, reach) = match &shape {
            Shape::Sphere { radius } => (DVec3::splat(0.4 * mass * radius * radius), *radius),
            Shape::Hull { half, points, .. } => {
                let h2 = *half * *half;
                (
                    DVec3::new(h2.y + h2.z, h2.x + h2.z, h2.x + h2.y) * (mass / 3.0),
                    points
                        .iter()
                        .map(|p| p.length())
                        .fold(half.length(), f64::max),
                )
            }
            Shape::Mesh(_) => (DVec3::ZERO, 0.0),
        };
        let dynamic = mass > 0.0 && !matches!(shape, Shape::Mesh(_));
        Self {
            pos,
            rot,
            vel: DVec3::ZERO,
            spin: DVec3::ZERO,
            inv_mass: if dynamic { 1.0 / mass } else { 0.0 },
            inv_inertia: if dynamic {
                DVec3::ONE / inertia.max(DVec3::splat(1e-12))
            } else {
                DVec3::ZERO
            },
            shape,
            friction: 0.5,
            bounciness: 0.0,
            linear_damping: 0.04,
            angular_damping: 0.1,
            gravity: 1.0,
            reach,
            sleeping: false,
            sleep_timer: 0.0,
            held: None,
        }
    }

    /// Makes it not move: a passive body.
    pub fn fixed(mut self) -> Self {
        self.inv_mass = 0.0;
        self.inv_inertia = DVec3::ZERO;
        self
    }

    pub fn is_dynamic(&self) -> bool {
        self.inv_mass > 0.0
    }

    /// Half of how thick it is, where it is thinnest; of a sheet, a part of
    /// how wide it is.
    fn thickness(&self) -> f64 {
        match &self.shape {
            Shape::Sphere { radius } => *radius,
            Shape::Hull { half, .. } => half.min_element().max(self.reach * 0.1),
            Shape::Mesh(_) => f64::MAX,
        }
    }

    /// Wakes a sleeping dynamic body so it participates in the next step.
    pub fn wake(&mut self) {
        self.sleeping = false;
        self.sleep_timer = 0.0;
    }

    /// Conservative world-space axis-aligned bounding box for broadphase culling.
    fn aabb(&self) -> (DVec3, DVec3) {
        match &self.shape {
            Shape::Mesh(m) => {
                let b = m.bounds();
                (b.min.as_dvec3(), b.max.as_dvec3())
            }
            Shape::Sphere { radius } => {
                let r = DVec3::splat(*radius);
                (self.pos - r, self.pos + r)
            }
            Shape::Hull { .. } => {
                let r = DVec3::splat(self.reach);
                (self.pos - r, self.pos + r)
            }
        }
    }

    fn velocity_at(&self, r: DVec3) -> DVec3 {
        self.vel + self.spin.cross(r)
    }
}

/// Which way points that lie in a plane look, if they do.
pub(super) fn flat(points: &[DVec3]) -> Option<DVec3> {
    let first = *points.first()?;
    let furthest = |of: &dyn Fn(DVec3) -> DVec3| {
        let each = points.iter().map(|p| of(*p));
        each.max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
    };
    let across = furthest(&|p| p - first)?;
    let normal = furthest(&|p| (p - first).cross(across))?.normalize_or_zero();
    let thick = across.length() * 1e-3;
    let lies = |p: &DVec3| (*p - first).dot(normal).abs() <= thick;
    (normal != DVec3::ZERO && points.iter().all(lies)).then_some(normal)
}

/// Where two bodies touch: `normal` points from `b` to `a`.
#[derive(Clone, Copy, Debug)]
struct Contact {
    a: usize,
    b: usize,
    point: DVec3,
    normal: DVec3,
    depth: f64,
}

/// Whether `p` is inside a hull body, or no further out of it than `near`.
fn inside_hull(body: &Body, planes: &[(DVec3, f64)], p: DVec3, near: f64) -> bool {
    let local = body.rot.inverse() * (p - body.pos);
    planes.iter().all(|(n, d)| n.dot(local) - d < near)
}

/// How far a sphere's centre `c` is outside a hull, and the face it is over.
fn hull_distance(body: &Body, planes: &[(DVec3, f64)], c: DVec3) -> (DVec3, f64) {
    let local = body.rot.inverse() * (c - body.pos);
    let mut best = (DVec3::Z, f64::MIN);
    for (n, d) in planes {
        let s = n.dot(local) - d;
        if s > best.1 {
            best = (*n, s);
        }
    }
    (body.rot * best.0, best.1)
}

/// A point of a moving body against a passive surface: the normal turned to
/// face the body's middle, and how deep the point is behind it.
fn against_mesh(
    collider: &Collider,
    centre: DVec3,
    p: DVec3,
    reach: f64,
    near: f64,
) -> Option<(DVec3, f64)> {
    let (q, n) = collider.nearest(p.as_vec3(), reach as f32)?;
    let (q, mut n) = (q.as_dvec3(), n.as_dvec3());
    if (centre - q).dot(n) < 0.0 {
        n = -n;
    }
    let s = (p - q).dot(n);
    (s < near).then_some((n, -s))
}

/// How far one of two bodies is let sink into the other, which keeps it from
/// trembling: two millimetres of a crate; of a die or a coin as much less as it
/// is smaller.
fn let_in(a: &Body, b: &Body) -> f64 {
    (a.thickness().min(b.thickness()) * 0.04).min(0.002)
}

fn contacts_between(bodies: &[Body], a: usize, b: usize, out: &mut Vec<Contact>) {
    let (ba, bb) = (&bodies[a], &bodies[b]);
    // A little before they touch: a corner that lifts by a hair and comes back
    // is one contact all along, and what it held is not lost in between. Its
    // depth is below nought, by how far there is still to go.
    let near = let_in(ba, bb) * 0.5;
    let mut push = |point: DVec3, normal: DVec3, depth: f64| {
        out.push(Contact {
            a,
            b,
            point,
            normal,
            depth,
        })
    };
    match (&ba.shape, &bb.shape) {
        (Shape::Sphere { radius: ra }, Shape::Sphere { radius: rb }) => {
            let d = ba.pos - bb.pos;
            let dist = d.length();
            if dist < ra + rb + near {
                let n = if dist > 1e-9 { d / dist } else { DVec3::Z };
                push(ba.pos - n * *ra, n, ra + rb - dist);
            }
        }
        (Shape::Sphere { radius }, Shape::Hull { planes, .. }) => {
            let (n, s) = hull_distance(bb, planes, ba.pos);
            if s < *radius + near {
                push(ba.pos - n * *radius, n, radius - s);
            }
        }
        (Shape::Hull { planes, .. }, Shape::Sphere { radius }) => {
            let (n, s) = hull_distance(ba, planes, bb.pos);
            if s < *radius + near {
                push(bb.pos - n * *radius, -n, radius - s);
            }
        }
        (
            Shape::Hull {
                points: pa,
                planes: qa,
                edges: ea,
                ..
            },
            Shape::Hull {
                points: pb,
                planes: qb,
                edges: eb,
                ..
            },
        ) => {
            let world_edges = |b: &Body, e: &[[DVec3; 2]]| -> Vec<[DVec3; 2]> {
                e.iter()
                    .map(|[p, q]| [b.pos + b.rot * *p, b.pos + b.rot * *q])
                    .collect()
            };
            let (wea, web) = (world_edges(ba, ea), world_edges(bb, eb));
            // Edge against edge: their directions' crosses are axes too, and
            // the one that separates two crossed bars.
            let mut cross_axes: Vec<DVec3> = Vec::new();
            for [p, q] in &wea {
                for [r, s] in &web {
                    let c = (*q - *p).cross(*s - *r);
                    if c.length_squared() > 1e-18 {
                        let c = c.normalize();
                        if !cross_axes.iter().any(|x| x.dot(c).abs() > 1.0 - 1e-9) {
                            cross_axes.push(c);
                        }
                    }
                }
            }
            let wa: Vec<DVec3> = pa.iter().map(|p| ba.pos + ba.rot * *p).collect();
            let wb: Vec<DVec3> = pb.iter().map(|p| bb.pos + bb.rot * *p).collect();
            // One normal for the pair: the face direction, of either body,
            // along which they overlap least — the separating-axis answer.
            // Choosing per point instead goes wrong exactly where it matters:
            // a box squarely on a box has its corners on the other's side
            // faces, where "the nearest face" is a coin toss and a sideways
            // push holds nothing up.
            let along = |points: &[DVec3], n: DVec3| {
                points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
                    (lo.min(p.dot(n)), hi.max(p.dot(n)))
                })
            };
            let mut best: Option<(DVec3, f64)> = None;
            let mut edge_axis = false;
            for (n, from_edges) in qa
                .iter()
                .map(|(n, _)| (ba.rot * *n, false))
                .chain(qb.iter().map(|(n, _)| (bb.rot * *n, false)))
                .chain(cross_axes.iter().map(|n| (*n, true)))
            {
                let (alo, ahi) = along(&wa, n);
                let (blo, bhi) = along(&wb, n);
                let overlap = ahi.min(bhi) - alo.max(blo);
                if overlap < -near {
                    return;
                }
                // Turned to point from b to a.
                let n = if (ba.pos - bb.pos).dot(n) >= 0.0 {
                    n
                } else {
                    -n
                };
                if best.is_none_or(|(_, o)| overlap < o - 1e-9) {
                    best = Some((n, overlap));
                    edge_axis = from_edges;
                }
            }
            let Some((n, overlap)) = best else { return };
            let (_, b_top) = along(&wb, n);
            let (a_bottom, _) = along(&wa, n);
            let mut found = false;
            if !edge_axis {
                for w in &wa {
                    if inside_hull(bb, qb, *w, near) {
                        push(*w, n, b_top - w.dot(n));
                        found = true;
                    }
                }
                for w in &wb {
                    if inside_hull(ba, qa, *w, near) {
                        push(*w, n, w.dot(n) - a_bottom);
                        found = true;
                    }
                }
            }
            // No corner in either, or the overlap is least across two
            // edges: the edges' nearest points, the contact half way between.
            if !found {
                let mut nearest: Option<(f64, DVec3)> = None;
                for [p, q] in &wea {
                    for [r, s] in &web {
                        let (x, y) = closest_on_segments(*p, *q, *r, *s);
                        let d = x.distance(y);
                        if d <= overlap.abs() + 1e-6 && nearest.is_none_or(|(b, _)| d < b) {
                            nearest = Some((d, (x + y) * 0.5));
                        }
                    }
                }
                if let Some((_, at)) = nearest {
                    push(at, n, overlap);
                }
            }
        }
        (Shape::Hull { points, .. }, Shape::Mesh(m)) => {
            for p in points {
                let w = ba.pos + ba.rot * *p;
                if let Some((n, depth)) = against_mesh(m, ba.pos, w, ba.reach * 0.5, near) {
                    push(w, n, depth);
                }
            }
        }
        (Shape::Mesh(m), Shape::Hull { points, .. }) => {
            for p in points {
                let w = bb.pos + bb.rot * *p;
                if let Some((n, depth)) = against_mesh(m, bb.pos, w, bb.reach * 0.5, near) {
                    push(w, -n, depth);
                }
            }
        }
        (Shape::Sphere { radius }, Shape::Mesh(m)) => {
            if let Some((q, n)) = m.nearest(ba.pos.as_vec3(), (*radius + near) as f32) {
                let (q, n) = (q.as_dvec3(), n.as_dvec3());
                let d = ba.pos - q;
                let dist = d.length();
                let n = if dist > 1e-9 {
                    d / dist
                } else if n.dot(d) >= 0.0 {
                    n
                } else {
                    -n
                };
                push(ba.pos - n * *radius, n, radius - dist);
            }
        }
        (Shape::Mesh(m), Shape::Sphere { radius }) => {
            if let Some((q, n)) = m.nearest(bb.pos.as_vec3(), (*radius + near) as f32) {
                let (q, n) = (q.as_dvec3(), n.as_dvec3());
                let d = bb.pos - q;
                let dist = d.length();
                let n = if dist > 1e-9 {
                    d / dist
                } else if n.dot(d) >= 0.0 {
                    n
                } else {
                    -n
                };
                push(bb.pos - n * *radius, -n, radius - dist);
            }
        }
        (Shape::Mesh(_), Shape::Mesh(_)) => {}
    }
}

/// The nearest points of segments `pq` and `rs`.
fn closest_on_segments(p: DVec3, q: DVec3, r: DVec3, s: DVec3) -> (DVec3, DVec3) {
    let (d1, d2, w) = (q - p, s - r, p - r);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(w));
    let (b, c) = (d1.dot(d2), d1.dot(w));
    let denom = a * e - b * b;
    let mut sc = if denom > 1e-18 {
        ((b * f - c * e) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut tc = if e > 1e-18 { (b * sc + f) / e } else { 0.0 };
    if tc < 0.0 {
        tc = 0.0;
        sc = if a > 1e-18 {
            (-c / a).clamp(0.0, 1.0)
        } else {
            0.0
        };
    } else if tc > 1.0 {
        tc = 1.0;
        sc = if a > 1e-18 {
            ((b - c) / a).clamp(0.0, 1.0)
        } else {
            0.0
        };
    }
    (p + d1 * sc, r + d2 * tc)
}

/// The bodies, the machines some of them are parts of, and what pulls them.
#[derive(Clone, Debug)]
pub struct RigidWorld {
    pub bodies: Vec<Body>,
    pub machines: Vec<Machine>,
    pub gravity: DVec3,
    pub iterations: u32,
    /// The last step's contacts: what held a stack up a moment ago is where
    /// the next step begins, so that a few rounds are enough.
    last: HashMap<(usize, usize), Vec<Was>>,
}

/// A contact made ready to solve.
struct Prepared {
    normal: DVec3,
    one: Side,
    other: Side,
    /// How fast the two part for a push of one between them.
    gives: DMat3,
    normal_mass: f64,
    soft: f64,
    target: f64,
    friction: f64,
    /// All the push so far this step, and all the rubbing.
    pushed: f64,
    rubbed: DVec3,
    /// Which bodies, and where it is on each: what it is known by in the next
    /// step.
    pair: (usize, usize),
    on: [DVec3; 2],
}

/// What a contact came to in the step before, as pushes a second.
#[derive(Clone, Copy, Debug)]
struct Was {
    on: [DVec3; 2],
    pushed: f64,
    rubbed: DVec3,
}

const SLEEP_LIN_SPEED: f64 = 0.03;
const SLEEP_ANG_SPEED: f64 = 0.05;
const SLEEP_TIME: f64 = 0.5;
const WAKE_LIN_SPEED: f64 = 0.06;
const WAKE_ANG_SPEED: f64 = 0.1;

/// One side of a contact: what a push there moves.
enum Side {
    /// Nothing: both sides were one machine's, and the first says all.
    None,
    Body {
        i: usize,
        r: DVec3,
    },
    /// A part of a machine: how the point moves with each of its joints, how
    /// it moves with none, and what a push does to them.
    Limb {
        machine: usize,
        moves: Vec<DVec3>,
        drift: DVec3,
        answers: Vec<DVec3>,
    },
}

/// What a body does when pushed, for a step: nothing, when it is passive or
/// asleep.
#[derive(Clone, Copy)]
struct Answer {
    inv_mass: f64,
    inv_inertia: DMat3,
}

impl Answer {
    fn of(b: &Body) -> Self {
        if !b.is_dynamic() || b.sleeping || b.held.is_some() {
            return Self {
                inv_mass: 0.0,
                inv_inertia: DMat3::ZERO,
            };
        }
        let turn = DMat3::from_quat(b.rot);
        Self {
            inv_mass: b.inv_mass,
            inv_inertia: turn * DMat3::from_diagonal(b.inv_inertia) * turn.transpose(),
        }
    }

    /// The speed of the point `r` from the centre for a push of one there.
    fn at(&self, r: DVec3) -> DMat3 {
        if self.inv_mass == 0.0 {
            return DMat3::ZERO;
        }
        let column = |p: DVec3| p * self.inv_mass + (self.inv_inertia * r.cross(p)).cross(r);
        DMat3::from_cols(column(DVec3::X), column(DVec3::Y), column(DVec3::Z))
    }
}

impl RigidWorld {
    pub fn new(gravity: DVec3, iterations: u32) -> Self {
        Self {
            bodies: Vec::new(),
            machines: Vec::new(),
            gravity,
            iterations: iterations.max(1),
            last: HashMap::new(),
        }
    }

    /// Puts a machine in the world, its limbs' shapes given as bodies standing
    /// where they are now, each with the limb it is part of. Limbs hit one
    /// another only if `hits` says so — and not those a joint joins, nor any
    /// that touch as it stands: their shapes, rounder than what they stand
    /// for, would fight from the first step.
    pub fn add_machine(&mut self, mut machine: Machine, shapes: Vec<(usize, Body)>, hits: bool) {
        let m = self.machines.len();
        let mut touching = Vec::new();
        if hits {
            let pieces: Vec<Body> = shapes.iter().map(|(_, b)| b.clone()).collect();
            for i in 0..pieces.len() {
                for j in i + 1..pieces.len() {
                    let (a, b) = (shapes[i].0, shapes[j].0);
                    if a == b {
                        continue;
                    }
                    touching.clear();
                    let near =
                        pieces[i].pos.distance(pieces[j].pos) <= pieces[i].reach + pieces[j].reach;
                    if near {
                        contacts_between(&pieces, i, j, &mut touching);
                    }
                    if touching.is_empty() {
                        continue;
                    }
                    machine.set_hits(a, b, true);
                }
            }
            // Marked above are those that touch now: the rest are the ones that
            // may hit.
            for a in 0..machine.len() {
                for b in 0..machine.len() {
                    if a < b {
                        let now = machine.hits(a, b);
                        machine.set_hits(a, b, !now && !machine.joined(a, b));
                    }
                }
            }
        }
        for (limb, mut body) in shapes {
            let place = machine.place(limb);
            body.held = Some(Held {
                machine: m,
                limb,
                at: place.inverse().then(&Frame::new(body.pos, body.rot)),
            });
            // Only whether it can be moved is read of this: how it moves is
            // the machine's to say.
            body.inv_mass = if machine.is_moved(limb) {
                1.0 / machine.limb(limb).mass.max(1e-3)
            } else {
                0.0
            };
            self.bodies.push(body);
        }
        self.machines.push(machine);
        self.carry();
    }

    /// Puts the shapes that are parts of machines where those are.
    fn carry(&mut self) {
        for b in &mut self.bodies {
            let Some(held) = b.held else { continue };
            let machine = &self.machines[held.machine];
            let now = machine.place(held.limb).then(&held.at);
            (b.pos, b.rot) = (now.pos, now.rot);
            (b.vel, b.spin) = machine.speed_at(held.limb, b.pos);
        }
    }

    /// Whether two bodies are looked at together at all.
    fn may_touch(&self, a: &Body, b: &Body) -> bool {
        match (a.held, b.held) {
            (Some(x), Some(y)) if x.machine == y.machine => {
                self.machines[x.machine].hits(x.limb, y.limb)
            }
            _ => true,
        }
    }

    fn side(&self, i: usize, point: DVec3) -> Side {
        let b = &self.bodies[i];
        match b.held {
            Some(held) if b.is_dynamic() => {
                let machine = &self.machines[held.machine];
                let (moves, drift) = machine.point_moves(held.limb, point);
                Side::Limb {
                    machine: held.machine,
                    answers: machine.answers(&moves),
                    moves,
                    drift,
                }
            }
            _ => Side::Body {
                i,
                r: point - b.pos,
            },
        }
    }

    fn speed(&self, side: &Side) -> DVec3 {
        match side {
            Side::None => DVec3::ZERO,
            Side::Body { i, r } => self.bodies[*i].velocity_at(*r),
            Side::Limb {
                machine,
                moves,
                drift,
                ..
            } => *drift + self.machines[*machine].speed_of(moves),
        }
    }

    fn push(&mut self, answers: &[Answer], side: &Side, by: DVec3) {
        match side {
            Side::None => {}
            Side::Body { i, r } => {
                let a = &answers[*i];
                if a.inv_mass > 0.0 {
                    let b = &mut self.bodies[*i];
                    b.vel += by * a.inv_mass;
                    b.spin += a.inv_inertia * r.cross(by);
                }
            }
            Side::Limb {
                machine, answers, ..
            } => self.machines[*machine].push(answers, by),
        }
    }

    /// One frame of `dt` seconds, in `substeps` steps: in more of them when
    /// something small goes so fast that it would be through a floor between
    /// one step and the next.
    pub fn advance(&mut self, dt: f64, substeps: u32) {
        const FINER_AT_MOST: u32 = 10;
        let pull = self.gravity.length() * dt;
        let awake = self.bodies.iter().filter(|b| b.is_dynamic() && !b.sleeping);
        let goes = awake.map(|b| (b.vel.length() + pull * b.gravity.abs()) * dt / b.thickness());
        let needed = goes.fold(0.0, f64::max).ceil();
        let most = substeps.max(1).saturating_mul(FINER_AT_MOST);
        let n = substeps.max(1).max(needed.min(f64::from(most)) as u32);
        for _ in 0..n {
            self.step(dt / n as f64);
        }
    }

    /// X-axis Sweep-and-Prune AABB broadphase (`O(N log N)`) followed by narrowphase.
    fn contacts(&self) -> Vec<Contact> {
        let n = self.bodies.len();
        if n < 2 {
            return Vec::new();
        }
        let mut entries: Vec<(usize, DVec3, DVec3)> = self
            .bodies
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let (lo, hi) = b.aabb();
                (i, lo, hi)
            })
            .collect();
        entries.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));

        let mut pairs = Vec::new();
        for i in 0..n {
            let (ia, lo_a, hi_a) = entries[i];
            let ba = &self.bodies[ia];
            let a_awake_dyn = ba.is_dynamic() && !ba.sleeping;
            for &(ib, lo_b, hi_b) in &entries[i + 1..] {
                if lo_b.x > hi_a.x {
                    break;
                }
                if hi_a.y < lo_b.y || hi_b.y < lo_a.y || hi_a.z < lo_b.z || hi_b.z < lo_a.z {
                    continue;
                }
                let bb = &self.bodies[ib];
                let b_awake_dyn = bb.is_dynamic() && !bb.sleeping;
                // Skip static-static, static-sleeping, and sleeping-sleeping pairs.
                if !a_awake_dyn && !b_awake_dyn {
                    continue;
                }
                let (first, second) = if ia < ib { (ia, ib) } else { (ib, ia) };
                let (bf, bs) = (&self.bodies[first], &self.bodies[second]);
                if !self.may_touch(bf, bs) {
                    continue;
                }
                let near = match (&bf.shape, &bs.shape) {
                    (Shape::Mesh(m), _) => overlaps_box(m, bs.pos, bs.reach),
                    (_, Shape::Mesh(m)) => overlaps_box(m, bf.pos, bf.reach),
                    _ => bf.pos.distance(bs.pos) <= bf.reach + bs.reach + 0.001,
                };
                if near {
                    pairs.push((first, second));
                }
            }
        }
        let touching = |pairs: &[(usize, usize)]| {
            let mut out = Vec::new();
            for (a, b) in pairs {
                contacts_between(&self.bodies, *a, *b, &mut out);
            }
            out
        };
        // On every core where there are enough to be worth it, in the same
        // order on any number of them.
        if pairs.len() < 64 {
            return touching(&pairs);
        }
        let each: Vec<Vec<Contact>> = pairs.par_chunks(16).map(touching).collect();
        each.concat()
    }

    /// Gives each contact that was there in the last step — the same place on
    /// either body — the push it had then.
    fn begin_where_it_was(&mut self, answers: &[Answer], prepared: &mut [Prepared], dt: f64) {
        for p in prepared {
            let Some(was) = self.last.get(&p.pair) else {
                continue;
            };
            let near = |b: usize| (self.bodies[b].thickness().min(1.0) * 0.02).powi(2);
            let near = near(p.pair.0).min(near(p.pair.1));
            let same = was.iter().find(|w| {
                let off = |k: usize| w.on[k].distance_squared(p.on[k]);
                off(0).min(off(1)) < near
            });
            let Some(same) = same.copied() else { continue };
            p.pushed = same.pushed * dt;
            let along = same.rubbed * dt;
            let along = along - p.normal * along.dot(p.normal);
            p.rubbed = along.clamp_length_max(p.friction * p.pushed);
            let by = p.normal * p.pushed + p.rubbed;
            self.push(answers, &p.one, by);
            self.push(answers, &p.other, -by);
        }
    }

    /// One step of `dt` seconds.
    pub fn step(&mut self, dt: f64) {
        if dt <= 0.0 {
            return;
        }
        for b in self
            .bodies
            .iter_mut()
            .filter(|b| b.is_dynamic() && !b.sleeping && b.held.is_none())
        {
            b.vel += self.gravity * b.gravity * dt;
            b.vel *= (1.0 - b.linear_damping.clamp(0.0, 1.0)).powf(dt);
            b.spin *= (1.0 - b.angular_damping.clamp(0.0, 1.0)).powf(dt);
        }

        let raw_contacts = self.contacts();
        // Wake what is asleep when something moving strikes it — and whenever
        // a machine touches it: what lies in a gripper is not at rest because
        // the gripper is slow.
        let fast = |b: &Body| b.vel.length() > WAKE_LIN_SPEED || b.spin.length() > WAKE_ANG_SPEED;
        let mut kept_awake = vec![false; self.bodies.len()];
        for c in &raw_contacts {
            for (one, other) in [(c.a, c.b), (c.b, c.a)] {
                let (by, on) = (&self.bodies[one], &self.bodies[other]);
                if !on.is_dynamic() || on.held.is_some() {
                    continue;
                }
                let machine = by.held.is_some() && by.is_dynamic();
                kept_awake[other] |= machine;
                let struck = by.is_dynamic() && !by.sleeping && (machine || fast(by));
                if on.sleeping && struck {
                    self.bodies[other].wake();
                }
            }
        }

        for m in &mut self.machines {
            m.start(dt);
        }
        // Once, unless a motor turns out to have been counted on for more than
        // it can do.
        let speeds: Vec<(DVec3, DVec3)> = match self.machines.is_empty() {
            true => Vec::new(),
            false => self.bodies.iter().map(|b| (b.vel, b.spin)).collect(),
        };
        let mut prepared = self.solve(dt, &raw_contacts);
        for _ in 0..4 {
            let mut again = false;
            for m in &mut self.machines {
                again |= m.overdone(dt);
            }
            if !again {
                break;
            }
            for (b, (vel, spin)) in self.bodies.iter_mut().zip(&speeds) {
                (b.vel, b.spin) = (*vel, *spin);
            }
            prepared = self.solve(dt, &raw_contacts);
        }
        self.last.clear();
        for p in prepared.iter().filter(|p| p.pushed > 0.0) {
            self.last.entry(p.pair).or_default().push(Was {
                on: p.on,
                pushed: p.pushed / dt,
                rubbed: p.rubbed / dt,
            });
        }

        for (idx, b) in self.bodies.iter_mut().enumerate() {
            if !b.is_dynamic() || b.sleeping || b.held.is_some() {
                continue;
            }
            b.pos += b.vel * dt;
            let w = DQuat::from_xyzw(b.spin.x, b.spin.y, b.spin.z, 0.0);
            let dq = w * b.rot;
            b.rot = DQuat::from_xyzw(
                b.rot.x + 0.5 * dq.x * dt,
                b.rot.y + 0.5 * dq.y * dt,
                b.rot.z + 0.5 * dq.z * dt,
                b.rot.w + 0.5 * dq.w * dt,
            )
            .normalize();

            if !kept_awake[idx]
                && b.vel.length_squared() < SLEEP_LIN_SPEED * SLEEP_LIN_SPEED
                && b.spin.length_squared() < SLEEP_ANG_SPEED * SLEEP_ANG_SPEED
            {
                b.sleep_timer += dt;
                if b.sleep_timer >= SLEEP_TIME {
                    b.sleeping = true;
                    b.vel = DVec3::ZERO;
                    b.spin = DVec3::ZERO;
                }
            } else {
                b.sleep_timer = 0.0;
            }
        }
        if !self.machines.is_empty() {
            for m in &mut self.machines {
                m.finish(dt);
            }
            self.carry();
        }
    }

    /// The pushes of a step of `dt` seconds at these contacts, and the speeds
    /// they leave everything with.
    fn solve(&mut self, dt: f64, raw_contacts: &[Contact]) -> Vec<Prepared> {
        for m in &mut self.machines {
            m.begin(dt, self.gravity);
        }
        let answers: Vec<Answer> = self.bodies.iter().map(Answer::of).collect();
        let mut prepared: Vec<Prepared> = raw_contacts
            .iter()
            .map(|c| {
                let (a, b) = (&self.bodies[c.a], &self.bodies[c.b]);
                let n = c.normal;
                let (mut one, mut other) = (self.side(c.a, c.point), self.side(c.b, c.point));
                // Two parts of one machine: the push on both is one push on it.
                if let (
                    Side::Limb {
                        machine: x,
                        moves,
                        drift,
                        answers,
                    },
                    Side::Limb {
                        machine: y,
                        moves: away,
                        drift: along,
                        answers: back,
                    },
                ) = (&mut one, &other)
                {
                    if x == y {
                        for (m, o) in moves.iter_mut().zip(away) {
                            *m -= *o;
                        }
                        for (m, o) in answers.iter_mut().zip(back) {
                            *m -= *o;
                        }
                        *drift -= *along;
                        other = Side::None;
                    }
                }
                let gives = |side: &Side| match side {
                    Side::None => DMat3::ZERO,
                    Side::Body { i, r } => answers[*i].at(*r),
                    Side::Limb { moves, answers, .. } => {
                        let each = moves.iter().zip(answers);
                        each.fold(DMat3::ZERO, |sum, (m, a)| {
                            sum + DMat3::from_cols(*m * a.x, *m * a.y, *m * a.z)
                        })
                    }
                };
                let gives = gives(&one) + gives(&other);
                let k = n.dot(gives * n);
                let vn = (self.speed(&one) - self.speed(&other)).dot(n);
                let bounce = a.bounciness.max(b.bounciness).clamp(0.0, 1.0);
                // Coming in fast enough to bounce; slower is resting, and a
                // resting contact that bounced would never settle.
                let rebound = if vn < -0.5 { -bounce * vn } else { 0.0 };
                // The corners of a face share what it carries: whichever is
                // solved first would take it all, and a box held by one corner
                // of a gripper's pad swings round it. One that carries more
                // gives by a little more, which evens them out.
                let gives_way = if rebound > 0.0 { 0.0 } else { 0.02 };
                let push_out = if c.depth < 0.0 {
                    // Not touching yet: on until it does, in this step.
                    c.depth / dt
                } else {
                    (0.2 / dt * (c.depth - let_in(a, b)).max(0.0)).min(2.0)
                };
                Prepared {
                    normal: n,
                    one,
                    other,
                    gives,
                    normal_mass: if k > 1e-12 {
                        1.0 / (k * (1.0 + gives_way))
                    } else {
                        0.0
                    },
                    soft: k * gives_way,
                    target: rebound.max(push_out),
                    friction: (a.friction * b.friction).max(0.0).sqrt(),
                    pushed: 0.0,
                    rubbed: DVec3::ZERO,
                    pair: (c.a, c.b),
                    on: [a, b].map(|b| b.rot.inverse() * (c.point - b.pos)),
                }
            })
            .collect();
        self.begin_where_it_was(&answers, &mut prepared, dt);

        for _ in 0..self.iterations {
            for m in &mut self.machines {
                m.hold();
            }
            for p in prepared.iter_mut() {
                let n = p.normal;
                let vn = (self.speed(&p.one) - self.speed(&p.other)).dot(n);
                let short = p.target - vn - p.soft * p.pushed;
                let total = (p.pushed + short * p.normal_mass).max(0.0);
                let by = n * (total - p.pushed);
                p.pushed = total;
                self.push(&answers, &p.one, by);
                self.push(&answers, &p.other, -by);
                // Friction, against the sliding, and all of it together no more
                // than μ times the push.
                let rel = self.speed(&p.one) - self.speed(&p.other);
                let along = rel - n * rel.dot(n);
                let speed = along.length();
                let most = p.friction * p.pushed;
                let mut rubbed = p.rubbed;
                if speed > 1e-9 {
                    let t = along / speed;
                    let k = t.dot(p.gives * t);
                    if k > 1e-12 {
                        rubbed -= t * (speed / k);
                    }
                }
                rubbed = rubbed.clamp_length_max(most);
                let by = rubbed - p.rubbed;
                if by != DVec3::ZERO {
                    p.rubbed = rubbed;
                    self.push(&answers, &p.one, by);
                    self.push(&answers, &p.other, -by);
                }
            }
        }
        prepared
    }
}

fn overlaps_box(m: &Collider, centre: DVec3, reach: f64) -> bool {
    let b = m.bounds();
    let r = Vec3::splat(reach as f32);
    let c = centre.as_vec3();
    (c + r).cmpge(b.min).all() && (c - r).cmple(b.max).all()
}

#[cfg(test)]
mod tests {
    /// Two bars crossed, each turned on its length to stand on an edge: they
    /// meet edge to edge, no corner of either inside the other. The upper
    /// one comes to rest on the lower's edge rather than falling through.
    #[test]
    fn crossed_bars_meet_edge_to_edge() {
        let mut w = world();
        let turn = |axis: DVec3| DQuat::from_axis_angle(axis, std::f64::consts::FRAC_PI_4);
        let half = 0.1 * std::f64::consts::SQRT_2;
        w.bodies.push(
            Body::cuboid(DVec3::ZERO, turn(DVec3::X), DVec3::new(1.0, 0.1, 0.1), 0.0).fixed(),
        );
        // The upper bar along Y, its lower edge a little above the lower's top.
        let mut upper = Body::cuboid(
            DVec3::new(0.0, 0.0, 2.0 * half + 0.02),
            turn(DVec3::Y),
            DVec3::new(0.1, 1.0, 0.1),
            1.0,
        );
        upper.angular_damping = 5.0;
        w.bodies.push(upper);
        run(&mut w, 0.6);
        let z = w.bodies[1].pos.z;
        assert!(z > 2.0 * half - 0.03, "fell through: {z}");
    }

    use super::*;
    use kreate_math::DAffine3;

    fn world() -> RigidWorld {
        RigidWorld::new(DVec3::new(0.0, 0.0, -9.81), 10)
    }

    fn run(w: &mut RigidWorld, seconds: f64) {
        let frames = (seconds * 24.0) as usize;
        for _ in 0..frames {
            w.advance(1.0 / 24.0, 10);
        }
    }

    #[test]
    fn a_box_falls_onto_a_box_and_stays_on_it() {
        let mut w = world();
        w.bodies.push(
            Body::cuboid(DVec3::ZERO, DQuat::IDENTITY, DVec3::new(2.0, 2.0, 0.5), 0.0).fixed(),
        );
        w.bodies.push(Body::cuboid(
            DVec3::new(0.0, 0.0, 3.0),
            DQuat::IDENTITY,
            DVec3::splat(0.5),
            1.0,
        ));
        run(&mut w, 3.0);
        let b = &w.bodies[1];
        assert!(
            (b.pos.z - 1.0).abs() < 0.03,
            "rests on the top at 1.0: {}",
            b.pos.z
        );
        assert!(b.vel.length() < 0.05, "at rest: {:?}", b.vel);
        assert!(
            b.pos.truncate().length() < 0.05,
            "did not wander: {:?}",
            b.pos
        );
    }

    #[test]
    fn a_tilted_box_lands_flat() {
        let mut w = world();
        w.bodies.push(
            Body::cuboid(DVec3::ZERO, DQuat::IDENTITY, DVec3::new(3.0, 3.0, 0.5), 0.0).fixed(),
        );
        let tilt = DQuat::from_rotation_x(0.5) * DQuat::from_rotation_y(0.3);
        w.bodies.push(Body::cuboid(
            DVec3::new(0.0, 0.0, 2.0),
            tilt,
            DVec3::splat(0.5),
            1.0,
        ));
        run(&mut w, 4.0);
        let b = &w.bodies[1];
        assert!((b.pos.z - 1.0).abs() < 0.05, "on a face: {}", b.pos.z);
        // A face down: the body's up is one of its axes.
        let up = b.rot.inverse() * DVec3::Z;
        let biggest = up.abs().max_element();
        assert!(biggest > 0.99, "flat: {up:?}");
    }

    #[test]
    fn three_boxes_stand_in_a_stack() {
        let mut w = world();
        w.bodies.push(
            Body::cuboid(DVec3::ZERO, DQuat::IDENTITY, DVec3::new(3.0, 3.0, 0.5), 0.0).fixed(),
        );
        for i in 0..3 {
            w.bodies.push(Body::cuboid(
                DVec3::new(0.0, 0.0, 1.0 + i as f64 * 1.01),
                DQuat::IDENTITY,
                DVec3::splat(0.5),
                1.0,
            ));
        }
        run(&mut w, 3.0);
        for i in 0..3 {
            let b = &w.bodies[i + 1];
            assert!(
                (b.pos.z - (1.0 + i as f64)).abs() < 0.08,
                "box {i} at {}",
                b.pos.z
            );
            assert!(b.pos.truncate().length() < 0.1, "box {i} slid: {:?}", b.pos);
        }
    }

    #[test]
    fn a_ball_rests_on_a_mesh_floor_and_a_bouncy_one_bounces() {
        let floor = Collider::new(
            &kreate_mesh::primitives::plane(10.0),
            DAffine3::IDENTITY,
            0.0,
            0.5,
            0.0,
        );
        let mut w = world();
        w.bodies.push(Body::mesh(floor.clone()));
        w.bodies
            .push(Body::ball(DVec3::new(0.0, 0.0, 2.0), 0.5, 1.0));
        run(&mut w, 3.0);
        assert!(
            (w.bodies[1].pos.z - 0.5).abs() < 0.03,
            "{}",
            w.bodies[1].pos.z
        );

        let mut w = world();
        w.bodies.push(Body::mesh(floor));
        let mut ball = Body::ball(DVec3::new(0.0, 0.0, 2.0), 0.5, 1.0);
        ball.bounciness = 0.8;
        w.bodies.push(ball);
        // Down for about 0.6 s; then on the way up again.
        let mut lowest = f64::MAX;
        let mut rose = false;
        for _ in 0..36 {
            w.advance(1.0 / 24.0, 10);
            let z = w.bodies[1].pos.z;
            if z < lowest {
                lowest = z;
            } else if z > lowest + 0.3 {
                rose = true;
            }
        }
        assert!(rose, "it bounced");
    }

    #[test]
    fn a_hull_of_a_box_mesh_behaves_as_the_box() {
        let mesh = kreate_mesh::primitives::cube(1.0);
        let points: Vec<DVec3> = mesh
            .positions()
            .iter()
            .map(|p| p.as_dvec3() + DVec3::new(0.0, 0.0, 3.0))
            .collect();
        let mut w = world();
        w.bodies.push(
            Body::cuboid(DVec3::ZERO, DQuat::IDENTITY, DVec3::new(2.0, 2.0, 0.5), 0.0).fixed(),
        );
        w.bodies.push(Body::hull(&points, DQuat::IDENTITY, 1.0));
        run(&mut w, 3.0);
        assert!(
            (w.bodies[1].pos.z - 1.0).abs() < 0.03,
            "{}",
            w.bodies[1].pos.z
        );
    }

    #[test]
    fn friction_holds_a_box_on_a_slope_that_a_slippery_one_slides_down() {
        let slide = |friction: f64| {
            let mut w = world();
            let slope = DQuat::from_rotation_y(0.3);
            let mut ground =
                Body::cuboid(DVec3::ZERO, slope, DVec3::new(5.0, 5.0, 0.5), 0.0).fixed();
            ground.friction = friction;
            w.bodies.push(ground);
            let mut b = Body::cuboid(
                slope * DVec3::new(0.0, 0.0, 1.0),
                slope,
                DVec3::splat(0.5),
                1.0,
            );
            b.friction = friction;
            let start = b.pos;
            w.bodies.push(b);
            run(&mut w, 1.0);
            w.bodies[1].pos.distance(start)
        };
        let held = slide(1.0);
        let slid = slide(0.0);
        assert!(held < 0.1, "held: {held}");
        assert!(slid > 1.0, "slid: {slid}");
    }

    /// A box on a slope steeper than its friction holds goes down it as fast as
    /// what is left of its weight takes it: g (sin a - u cos a).
    #[test]
    fn a_box_slides_as_fast_as_its_friction_lets_it() {
        let (a, u) = (0.5f64, 0.3);
        let mut w = world();
        let slope = DQuat::from_rotation_y(a);
        let mut ground = Body::cuboid(DVec3::ZERO, slope, DVec3::new(50.0, 5.0, 0.5), 0.0).fixed();
        ground.friction = u;
        w.bodies.push(ground);
        let mut b = Body::cuboid(
            slope * DVec3::new(0.0, 0.0, 0.7),
            slope,
            DVec3::new(0.5, 0.5, 0.2),
            1.0,
        );
        (b.friction, b.linear_damping, b.angular_damping) = (u, 0.0, 0.0);
        w.bodies.push(b);
        run(&mut w, 1.0);
        let speed = w.bodies[1].vel.length();
        let should = 9.81 * (a.sin() - u * a.cos());
        assert!(
            (speed - should).abs() < 0.05 * should,
            "{speed} against {should}"
        );
    }

    /// A ball let go on a slope rolls down it, turning as it goes: 5/7 of what
    /// it would slide.
    #[test]
    fn a_ball_rolls_down_a_slope() {
        let a = 0.2f64;
        let mut w = world();
        let slope = DQuat::from_rotation_y(a);
        let ground = Body::cuboid(DVec3::ZERO, slope, DVec3::new(50.0, 5.0, 0.5), 0.0).fixed();
        w.bodies.push(ground);
        let mut ball = Body::ball(slope * DVec3::new(0.0, 0.0, 0.7), 0.2, 1.0);
        (ball.linear_damping, ball.angular_damping) = (0.0, 0.0);
        w.bodies.push(ball);
        run(&mut w, 1.0);
        let b = &w.bodies[1];
        let should = 9.81 * a.sin() * 5.0 / 7.0;
        let speed = b.vel.dot(slope * DVec3::X);
        assert!(
            (speed - should).abs() < 0.03 * should,
            "{speed} against {should}"
        );
        assert!((b.spin.y * 0.2 - speed).abs() < 0.03 * should, "{}", b.spin);
    }

    #[test]
    fn broadphase_and_sleeping_settle_many_bodies() {
        let mut w = world();
        // Wide static floor.
        w.bodies.push(
            Body::cuboid(
                DVec3::ZERO,
                DQuat::IDENTITY,
                DVec3::new(30.0, 30.0, 0.5),
                0.0,
            )
            .fixed(),
        );
        // 16 separated cubes dropped onto the floor.
        for i in 0..16 {
            let x = (i % 4) as f64 * 2.5 - 3.75;
            let y = (i / 4) as f64 * 2.5 - 3.75;
            w.bodies.push(Body::cuboid(
                DVec3::new(x, y, 1.4),
                DQuat::IDENTITY,
                DVec3::splat(0.4),
                1.0,
            ));
        }
        run(&mut w, 2.5);
        for (idx, b) in w.bodies[1..].iter().enumerate() {
            assert!(
                (b.pos.z - 0.9).abs() < 0.04,
                "box {idx} did not rest on floor: z={}",
                b.pos.z
            );
            assert!(b.sleeping, "box {idx} should have fallen asleep");
        }
    }
}
