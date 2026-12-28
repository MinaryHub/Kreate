//! Hair: strands grown on a mesh, how they move, and what they are drawn as.
//!
//! A hair system is strewn over its emitter by area with a seeded sequence,
//! so the same settings grow the same hair every time. Its roots are places
//! on the emitter's triangles ([`ground`]), found on the mesh as it is before
//! a pose bends it: hair on a body that walks goes with it.
//!
//! When it is moved by physics, every strand is a thin elastic rod solved
//! outright, root to tip ([`strand`]), that is held off whatever is in its
//! way and off the skin it grows on, slides along both, takes up room among
//! the others ([`crowd`]) and goes with the wind.
//!
//! What is worked out are the strands that were asked for. What is drawn
//! ([`look`]) may be a great many more, filled in between them, and curled,
//! clumped or ruffled on the way: none of that costs the bake anything, and
//! all of it can be changed after.

mod crowd;
mod ground;
pub mod look;
mod strand;
#[cfg(test)]
mod tests;

use kreate_math::{DAffine3, DQuat, DVec3, Vec3};
use kreate_mesh::MeshData;
use rayon::prelude::*;

use super::collide::{grip, Collider, On, Sides};
use super::{Particle, ParticleSettings, PhysicsWorld, Rng};
use crowd::Crowd;
use ground::{Ground, Root};
use strand::{Ask, Plane, Rod, Room, Touch, MOST};

/// How fast hair that starts out too near something is let out of it,
/// metres a second: at once would throw it.
const LET_OUT: f64 = 1.0;

/// How fast hair pushes apart where there is twice as much of it as fits,
/// metres a second.
const APART: f64 = 1.0;

/// How fast strands that hold on to one another as hard as they can come to
/// go together, a second.
const TOGETHER: f64 = 30.0;

/// As fast as any of it goes, metres a second.
const FASTEST: f64 = 60.0;

/// How much of its speed hair loses a second, over what the air takes, while
/// it is left to settle.
const SETTLING: f64 = 6.0;

/// How far from straight a strand leaves its root, radians.
const LEANS: f64 = 0.01;

/// How many strands a core takes at a time.
const BATCH: usize = 32;

/// Strands grown on `ground`, the mesh as nothing has bent it, where it is
/// bent to `shown`: each root and its pieces' ends, strand after strand.
pub fn hair_rest(ground: &MeshData, shown: &[Vec3], settings: &ParticleSettings) -> Vec<Particle> {
    let ground = Ground::new(ground, settings);
    let roots = ground.roots(settings.count, u64::from(settings.seed) + 1, false);
    standing(&ground, &roots, shown, settings)
}

/// The strands of `roots` as they are combed, with nothing pulling at them.
fn standing(
    ground: &Ground,
    roots: &[Root],
    shown: &[Vec3],
    settings: &ParticleSettings,
) -> Vec<Particle> {
    let piece = settings.hair_length / ground::pieces(settings) as f64;
    let each = |(id, root): (usize, &Root)| {
        let rest = ground.combed(root, settings);
        let frame = ground.frame(root, shown);
        let mut at = ground.place(root, shown);
        let mut out = Vec::with_capacity(rest.len() + 1);
        for turn in strand::grown(frame, &rest) {
            let way = strand::way(turn);
            out.push((at, way));
            at += way * piece;
        }
        let last = out.last().map_or(DVec3::Z, |(_, way)| *way);
        out.push((at, last));
        out.into_iter().map(move |(at, way)| Particle {
            position: at.as_vec3(),
            heading: way.as_vec3(),
            id: id as u32,
        })
    };
    let strands: Vec<_> = roots.par_iter().enumerate().map(each).collect();
    strands.into_iter().flatten().collect()
}

/// What pulls at all the hair there is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Weather {
    pub gravity: DVec3,
    /// Metres a second.
    pub wind: DVec3,
    /// How much that comes and goes, 0 to 1.
    pub gusts: f64,
}

impl Weather {
    pub fn of(world: &PhysicsWorld) -> Self {
        Self {
            gravity: world.gravity,
            wind: world.wind,
            gusts: world.gusts,
        }
    }

    /// How fast the air goes at `p`, `time` seconds on.
    pub fn air(&self, p: DVec3, time: f64) -> DVec3 {
        if self.wind == DVec3::ZERO || self.gusts <= 0.0 {
            return self.wind;
        }
        // Eddies of a few sizes, carried along by it. Sines whose lengths
        // have nothing to do with one another do not come round again.
        let q = p - self.wind * (time * 0.7);
        let wave = |k: DVec3, turn: f64, on: f64| (q.dot(k) + time * turn + on).sin();
        let much = wave(DVec3::new(0.7, 0.5, 0.3), 1.3, 0.0) * 0.5
            + wave(DVec3::new(-1.9, 2.3, 1.1), 2.9, 1.7) * 0.3
            + wave(DVec3::new(6.1, -4.7, 5.3), 5.7, 4.1) * 0.2;
        let aside = DVec3::new(
            wave(DVec3::new(1.3, 2.9, -2.1), 2.1, 0.6),
            wave(DVec3::new(-2.7, 1.1, 3.1), 2.6, 2.4),
            wave(DVec3::new(2.3, -3.3, 1.7), 1.9, 5.2),
        );
        let gusts = self.gusts.min(1.0);
        self.wind * (1.0 + gusts * much) + aside * (self.wind.length() * gusts * 0.35)
    }
}

/// Something hair touches.
#[derive(Clone, Debug)]
pub struct Body {
    collider: Collider,
    sides: Sides,
    /// It is there for this hair only: the skin it grows on, where that is
    /// nothing to collide with for anything else.
    only: Option<usize>,
}

impl Body {
    pub fn new(collider: Collider) -> Self {
        Self {
            sides: collider.sides(),
            collider,
            only: None,
        }
    }

    /// The skin the hair at `only` in the list grows on.
    pub fn skin(collider: Collider, only: usize) -> Self {
        Self {
            only: Some(only),
            ..Self::new(collider)
        }
    }

    /// Sets it on its way to where `now` is, by the end of the coming frame.
    pub fn follow(&mut self, now: &Collider) {
        if !self.collider.follow(now) {
            *self = Self {
                only: self.only,
                ..Self::new(now.clone())
            };
        }
    }

    /// The same, its own mesh being bent to `shape` and placed by `world`.
    pub fn bend(&mut self, shape: &[Vec3], world: DAffine3) {
        if self.collider.bend(shape) {
            self.collider.head_for(world);
        }
    }
}

/// Something near a point of a strand.
#[derive(Clone, Copy, Debug, Default)]
struct Near {
    body: u32,
    on: On,
    /// Where that point of it was, and how far out from it the hair.
    point: DVec3,
    apart: f64,
    /// The way out, along the triangle's own axes, so that it turns with it.
    way: DVec3,
    gap: f64,
}

/// Where a root is, and how it is turned.
#[derive(Clone, Copy, Debug)]
struct Held {
    at: DVec3,
    turn: DQuat,
}

impl Held {
    fn between(&self, to: &Held, t: f64) -> (DVec3, DQuat) {
        (self.at.lerp(to.at, t), self.turn.slerp(to.turn, t))
    }
}

/// A hair system's strands, moving.
#[derive(Clone, Debug)]
pub struct HairSim {
    ground: Ground,
    roots: Vec<Root>,
    /// How each strand's pieces are turned from one another as it is combed:
    /// see [`Ground::combed`].
    rest: Vec<DQuat>,
    pieces: usize,
    x: Vec<DVec3>,
    /// How each piece is turned.
    turn: Vec<DQuat>,
    v: Vec<DVec3>,
    /// Each root as the frame begins, and as it ends.
    from: Vec<Held>,
    to: Vec<Held>,
    rod: Rod,
    /// How much of the world's gravity it feels.
    gravity: f64,
    friction: f64,
    /// How wide a strip of skin each strand has to itself, and how much of
    /// that its hair fills.
    apart: f64,
    volume: f64,
    /// How far it is kept off what it lies on, over what that asks.
    thick: f64,
    /// Which of the bodies it grows on.
    skin: Option<usize>,
    crowd: Crowd,
    /// What each point is near, what it would do by itself, and the air's
    /// speed there: made for a step.
    near: Vec<([Near; MOST], usize)>,
    speed: Vec<DVec3>,
    air: Vec<DVec3>,
    /// What the hair round it pushes it by: see [`Ask::push`].
    push: Vec<DVec3>,
}

impl HairSim {
    /// The hair `settings` grows on `ground`, which is the emitter as nothing
    /// has bent it, where it is bent to `shown` and placed by `world`.
    pub fn new(
        ground: &MeshData,
        shown: &[Vec3],
        settings: &ParticleSettings,
        world: DAffine3,
    ) -> Self {
        Self::on(Ground::new(ground, settings), shown, settings, world)
    }

    fn on(ground: Ground, shown: &[Vec3], settings: &ParticleSettings, world: DAffine3) -> Self {
        let roots = ground.roots(settings.count, u64::from(settings.seed) + 1, false);
        let pieces = ground::pieces(settings);
        // An emitter that is scaled has its hair scaled with it.
        let scale = world.matrix3.determinant().abs().cbrt();
        let long = settings.hair_length.max(0.0) * scale;
        // No strand grows quite straight: one that did would stand on its
        // root like a pencil on its tip, however soft it is.
        let mut rng = Rng::new((u64::from(settings.seed) << 1) ^ 0xBE4D);
        let leans: Vec<DQuat> = roots
            .iter()
            .map(|_| {
                let (sin, cos) = (rng.unit() * std::f64::consts::TAU).sin_cos();
                DQuat::from_scaled_axis(DVec3::new(cos, sin, 0.0) * LEANS)
            })
            .collect();
        let grow = |(root, leans): (&Root, &DQuat)| {
            let mut rest = ground.combed(root, settings);
            if let Some(first) = rest.first_mut() {
                *first = *leans * *first;
            }
            rest
        };
        let rest: Vec<Vec<DQuat>> = roots.par_iter().zip(&leans).map(grow).collect();
        let rest = rest.concat();
        let apart = (ground.area() / roots.len().max(1) as f64).sqrt() * scale;
        let stiff = settings.hair_stiffness.clamp(0.0, 1.0);
        let piece = long / pieces as f64;
        let wide = settings.size.max(0.0) * scale * 0.5;
        // Strands that are filled in round one that is worked out go in
        // under it as well as over it.
        let filled = if settings.hair_children > 0 {
            0.35 * apart * (1.0 - 0.7 * settings.hair_clump.clamp(0.0, 1.0))
        } else {
            0.0
        };
        let mut sim = Self {
            pieces,
            rod: Rod {
                piece,
                stands: 2.0 * stiff * stiff * long,
                hold: 2.0 * settings.hair_hold.clamp(0.0, 1.0) * long,
                drag: -(1.0 - settings.drag.clamp(0.0, 0.9999)).ln(),
            },
            gravity: settings.gravity,
            friction: settings.hair_friction.clamp(0.0, 1.0),
            apart,
            volume: settings.hair_volume.max(0.0),
            thick: wide + filled,
            skin: None,
            crowd: Crowd::default(),
            near: Vec::new(),
            speed: Vec::new(),
            air: Vec::new(),
            push: Vec::new(),
            x: Vec::new(),
            turn: Vec::new(),
            v: Vec::new(),
            from: Vec::new(),
            to: Vec::new(),
            rest,
            ground,
            roots,
        };
        sim.to = sim.held(shown, world);
        sim.from.clone_from(&sim.to);
        for (held, rest) in sim.to.iter().zip(sim.rest.chunks_exact(pieces)) {
            let mut at = held.at;
            sim.x.push(at);
            for turn in strand::grown(held.turn, rest) {
                at += strand::way(turn) * piece;
                sim.turn.push(turn);
                sim.x.push(at);
            }
        }
        sim.v = vec![DVec3::ZERO; sim.x.len()];
        sim.air.clone_from(&sim.v);
        sim.push.clone_from(&sim.v);
        sim.speed.clone_from(&sim.v);
        sim.near = vec![Default::default(); sim.x.len()];
        sim
    }

    /// Where the roots are on the emitter bent to `shown` and placed by
    /// `world`.
    fn held(&self, shown: &[Vec3], world: DAffine3) -> Vec<Held> {
        let points: Vec<Vec3> = shown
            .iter()
            .map(|p| world.transform_point3(p.as_dvec3()).as_vec3())
            .collect();
        // Seen in a mirror, a face's corners go round the other way: half a
        // turn about the way across it puts the skin's outside out again.
        let mirrored = world.matrix3.determinant() < 0.0;
        let over = DQuat::from_rotation_x(std::f64::consts::PI);
        let each = |r: &Root| {
            let turn = self.ground.frame(r, &points);
            Held {
                at: self.ground.place(r, &points),
                turn: if mirrored { turn * over } else { turn },
            }
        };
        self.roots.par_iter().map(each).collect()
    }

    /// Says which of the bodies it grows on: there it has the room its roots
    /// need, however thick that is made for the rest.
    pub fn grows_on(&mut self, body: usize) {
        self.skin = Some(body);
    }

    /// The emitter as it is at the end of the coming frame.
    pub fn head_for(&mut self, shown: &[Vec3], world: DAffine3) {
        std::mem::swap(&mut self.from, &mut self.to);
        self.to = if shown.len() == self.ground.points().len() {
            self.held(shown, world)
        } else {
            // Another mesh by now: the hair stays on the one it grew on.
            self.held(self.ground.points(), world)
        };
    }

    /// Lays the strands, which are as they grow, over whatever they would grow
    /// into: hair that was in the middle of something would never be let out.
    fn lay(&mut self, bodies: &[Body], me: usize) {
        let (pieces, piece) = (self.pieces, self.rod.piece);
        let (thick, skin) = (self.thick, self.skin);
        let each = |(x, turn): (&mut [DVec3], &mut [DQuat])| {
            let mut near = Vec::new();
            // The side of each body it is on, and which way it lies there.
            let mut side = vec![None::<Vec3>; bodies.len()];
            let mut lies = None::<DVec3>;
            for k in 0..pieces {
                let grows = strand::way(turn[k]);
                let mut to = x[k] + grows * piece;
                let mut up = None;
                for (b, body) in bodies.iter().enumerate() {
                    if body.only.is_some_and(|o| o != me) {
                        continue;
                    }
                    let gap = f64::from(body.collider.thickness) + thick;
                    let gap = if skin == Some(b) {
                        gap.min(0.4 * piece * (k + 1) as f64)
                    } else {
                        gap
                    };
                    let reach = (gap + piece * 1.5) as f32;
                    let found = |p: DVec3, near: &mut Vec<u32>| {
                        let c = &body.collider;
                        c.beside(&body.sides, p.as_vec3(), reach, None, near)
                    };
                    if k == 0 {
                        side[b] = found(x[0], &mut near).map(|at| at.normal);
                    }
                    let Some(at) = found(to, &mut near) else {
                        side[b] = None;
                        continue;
                    };
                    // A sheet has no inside: what comes out on its other
                    // side has gone through it.
                    let through =
                        at.apart > 0.0 && side[b].is_some_and(|s| s.dot(at.normal) < -0.5);
                    let (out, apart) = if through {
                        (-at.normal, -at.apart)
                    } else {
                        (at.normal, at.apart)
                    };
                    side[b] = Some(out);
                    let deep = gap - f64::from(apart);
                    if deep > 0.0 {
                        to += out.as_dvec3() * deep;
                        up = Some(out.as_dvec3());
                    }
                }
                let Some(up) = up else {
                    lies = None;
                    x[k + 1] = to;
                    continue;
                };
                // Where it comes straight down on something it goes on the
                // way it went, or some way.
                let on = lies.unwrap_or_else(|| turn[k] * DVec3::X);
                let on = (on - up * on.dot(up)).normalize_or_zero();
                let goes = ((to - x[k]) / piece + on * 0.3).normalize_or(up);
                lies = Some(goes);
                turn[k] = (DQuat::from_rotation_arc(grows, goes) * turn[k]).normalize();
                x[k + 1] = x[k] + goes * piece;
            }
        };
        self.x
            .par_chunks_mut(pieces + 1)
            .zip(self.turn.par_chunks_mut(pieces))
            .for_each(each);
    }

    /// How wide a cell its crowd is spread over.
    fn cell(&self) -> f64 {
        self.rod.piece.max(self.apart)
    }

    /// How much less of a push there is a metre along it. Where hair makes
    /// way there is that much less of it; and a push that knows can be as
    /// hard as it has to be, however long the step.
    fn less(&self) -> f64 {
        2.0 * (APART / self.crowd.cell().max(1e-9)).powi(2)
    }

    /// Works out what every point is about to do, and what is near it, while
    /// the bodies are where they were. They go on to `done` of their way in
    /// this step of `h` seconds.
    fn look(&mut self, bodies: &[Body], me: usize, done: f64, h: f64, time: f64, sky: &Weather) {
        let per = self.pieces + 1;
        let cell = self.cell();
        // Without any volume it still knows what it is among.
        let wide = self.volume.max(0.02) * self.apart * self.apart;
        self.crowd
            .spread(&self.x, &self.v, per, wide * self.rod.piece, cell);
        let hard = if self.volume > 0.0 {
            APART * APART
        } else {
            0.0
        };
        let less = self.less();
        let hold = 1.0 - (-self.friction * TOGETHER * h).exp();
        let fall = sky.gravity * (self.gravity * h);
        let (crowd, x, v, rod) = (&self.crowd, &self.x, &self.v, self.rod);
        let (thick, skin) = (self.thick, self.skin);
        self.speed
            .par_chunks_mut(per * BATCH)
            .zip(self.air.par_chunks_mut(per * BATCH))
            .zip(self.push.par_chunks_mut(per * BATCH))
            .zip(self.near.par_chunks_mut(per * BATCH))
            .enumerate()
            .for_each_init(Vec::new, |room, (batch, (((speed, air), push), near))| {
                let first = batch * per * BATCH;
                let all = speed.iter_mut().zip(air).zip(push).zip(near);
                for (k, (((speed, air), push), near)) in all.enumerate() {
                    let i = first + k;
                    let (last, touched) = *near;
                    near.1 = 0;
                    if k % per == 0 {
                        continue;
                    }
                    let among = crowd.at(x[i]);
                    *push = among.out * hard;
                    let mut go = v[i] + fall;
                    go += (among.flow - go) * hold;
                    let go = go.clamp_length_max(FASTEST);
                    *speed = go;
                    *air = sky.air(x[i], time);
                    // Near its root it has less room than anywhere.
                    let root = 0.4 * rod.piece * (k % per) as f64;
                    for (b, body) in bodies.iter().enumerate() {
                        if body.only.is_some_and(|o| o != me) {
                            continue;
                        }
                        let c = &body.collider;
                        let gap = f64::from(c.thickness) + thick;
                        let gap = if skin == Some(b) { gap.min(root) } else { gap };
                        let gap = gap.max(1e-5);
                        let goes = go.length() * h * 1.5 + push.length() / less;
                        let reach = gap * 1.1 + goes + c.stride_to(done);
                        let p = x[i].as_vec3();
                        let was = last[..touched].iter().find(|n| n.body == b as u32);
                        let was = was.map(|n| n.on.triangle);
                        let Some(at) = c.beside(&body.sides, p, reach as f32, was, room) else {
                            continue;
                        };
                        let axes = c.axes(at.on.triangle);
                        let found = Near {
                            body: b as u32,
                            on: at.on,
                            point: c.point(at.on).as_dvec3(),
                            apart: f64::from(at.apart),
                            way: axes.transpose() * at.normal.as_dvec3(),
                            gap,
                        };
                        // The nearest ones, should there be more than are kept.
                        let slack = |n: &Near| n.apart - n.gap;
                        let (list, count) = near;
                        let place = (0..*count)
                            .find(|k| slack(&list[*k]) > slack(&found))
                            .unwrap_or(*count);
                        if place < MOST {
                            list[place..].rotate_right(1);
                            list[place] = found;
                            *count = (*count + 1).min(MOST);
                        }
                    }
                }
            });
    }

    /// Takes every strand through a step of `h` seconds that goes from one
    /// part of the frame to another, the bodies being where they are at the
    /// end of it.
    fn step(&mut self, bodies: &[Body], part: (f64, f64), h: f64) {
        let per = self.pieces + 1;
        let own = grip(self.friction);
        let (near, speed, air, rest) = (&self.near, &self.speed, &self.air, &self.rest);
        let (push, less) = (&self.push, self.less());
        let (from, to, rod, skin) = (&self.from, &self.to, self.rod, self.skin);
        let pieces = self.pieces;
        self.x
            .par_chunks_mut(per * BATCH)
            .zip(self.v.par_chunks_mut(per * BATCH))
            .zip(self.turn.par_chunks_mut(pieces * BATCH))
            .enumerate()
            .for_each_init(Worker::default, |w, (batch, ((x, v), turn))| {
                for (k, ((x, v), turn)) in x
                    .chunks_exact_mut(per)
                    .zip(v.chunks_exact_mut(per))
                    .zip(turn.chunks_exact_mut(pieces))
                    .enumerate()
                {
                    let s = batch * BATCH + k;
                    let run = s * per..(s + 1) * per;
                    w.touch.clear();
                    w.touch
                        .extend(near[run.clone()].iter().map(|(near, count)| {
                            let mut touch = Touch::default();
                            for n in &near[..*count] {
                                let c = &bodies[n.body as usize].collider;
                                let point = c.point(n.on).as_dvec3();
                                let normal = (c.axes(n.on.triangle) * n.way).normalize_or_zero();
                                let out = n.gap.min(n.apart.min(n.gap) + LET_OUT * h);
                                touch.add(Plane {
                                    normal,
                                    at: normal.dot(point) + out,
                                    slip: point - n.point,
                                    grip: if skin == Some(n.body as usize) {
                                        own
                                    } else {
                                        grip(f64::from(c.friction))
                                    },
                                });
                            }
                            touch
                        }));
                    w.was.clear();
                    w.was.extend_from_slice(x);
                    let (_, before) = from[s].between(&to[s], part.0);
                    let (root, after) = from[s].between(&to[s], part.1);
                    x[0] = root;
                    let ask = Ask {
                        rest: &rest[s * pieces..(s + 1) * pieces],
                        before,
                        after,
                        speed: &speed[run.clone()],
                        air: &air[run.clone()],
                        push: &push[run],
                        less,
                        touch: &w.touch,
                        step: h,
                    };
                    rod.step(x, turn, &ask, &mut w.room);
                    for ((v, x), was) in v.iter_mut().zip(x.iter()).zip(&w.was) {
                        *v = ((*x - *was) / h).clamp_length_max(FASTEST);
                    }
                }
            });
    }

    /// The strands' points, in the emitter's own space.
    pub fn snapshot(&self, world: DAffine3) -> Vec<Particle> {
        let back = world.inverse();
        let per = self.pieces + 1;
        let each = |(s, strand): (usize, &[DVec3])| {
            let mut out = Vec::with_capacity(per);
            for (k, x) in strand.iter().enumerate() {
                let way = if k < self.pieces {
                    strand[k + 1] - *x
                } else {
                    *x - strand[k - 1]
                };
                out.push(Particle {
                    position: back.transform_point3(*x).as_vec3(),
                    heading: (back.matrix3 * way).normalize_or_zero().as_vec3(),
                    id: s as u32,
                });
            }
            out
        };
        let strands: Vec<_> = self.x.par_chunks(per).enumerate().map(each).collect();
        strands.into_iter().flatten().collect()
    }
}

/// What a core works with.
#[derive(Default)]
struct Worker {
    room: Room,
    was: Vec<DVec3>,
    touch: Vec<Touch>,
}

/// Takes all the hair there is through a frame of `dt` seconds that begins
/// `time` seconds on, cut into `steps`. The bodies are on their way
/// ([`Body::follow`]), and so are the roots ([`HairSim::head_for`]).
pub fn frame(
    hairs: &mut [&mut HairSim],
    bodies: &mut [Body],
    (time, dt): (f64, f64),
    steps: u32,
    sky: &Weather,
) {
    let n = steps.max(1);
    let h = dt / f64::from(n);
    for k in 0..n {
        let part = (f64::from(k) / f64::from(n), f64::from(k + 1) / f64::from(n));
        for (me, sim) in hairs.iter_mut().enumerate() {
            sim.look(bodies, me, part.1, h, time + dt * part.0, sky);
        }
        for b in bodies.iter_mut() {
            b.collider.go(part.1);
        }
        for sim in hairs.iter_mut() {
            sim.step(bodies, part, h);
        }
    }
}

/// Lets hair hang from where it is until it is still, `frames` frames long,
/// nothing else moving.
pub fn settle(hair: &mut HairSim, me: usize, bodies: &[Body], frames: u32, dt: f64, sky: &Weather) {
    /// It is slow on its way there: a frame needs no more steps than this.
    const STEPS: u32 = 2;
    /// How slow it is when it is still, metres a second.
    const STILL: f64 = 2e-3;
    hair.lay(bodies, me);
    let h = dt / f64::from(STEPS);
    let drag = hair.rod.drag;
    hair.rod.drag += SETTLING;
    hair.from.clone_from(&hair.to);
    for _ in 0..frames * STEPS {
        hair.look(bodies, me, 1.0, h, 0.0, sky);
        hair.step(bodies, (1.0, 1.0), h);
        let fast: f64 = hair.v.iter().map(|v| v.length_squared()).sum();
        if (fast / hair.v.len().max(1) as f64).sqrt() < STILL {
            break;
        }
    }
    hair.rod.drag = drag;
    hair.v.fill(DVec3::ZERO);
}

/// The most frames hair that is not baked is left to hang for: it is waited
/// for.
const HANGS: u32 = 100;

/// What hair that moves hangs by until it is baked: how its emitter is
/// turned, and what pulls at it.
#[derive(Clone, Copy, Debug)]
pub struct Hang {
    world: DAffine3,
    sky: Weather,
    dt: f64,
}

impl Hang {
    pub fn new(world: DAffine3, settings: &PhysicsWorld, fps: f64) -> Self {
        Self {
            world: DAffine3::from_mat3(world.matrix3),
            sky: Weather::of(settings),
            dt: 1.0 / fps.max(1.0),
        }
    }

    /// Whether hair hangs the same by both, as the emitter sees it: turned
    /// about the way things fall it does.
    fn alike(&self, other: &Hang) -> bool {
        let of = |h: &Hang| {
            let back = h.world.matrix3.inverse();
            let size = h.world.matrix3.determinant();
            (back * h.sky.gravity, back * h.sky.wind, size)
        };
        let ((g, w, s), (g2, w2, s2)) = (of(self), of(other));
        let near = |a: DVec3, b: DVec3| a.distance(b) <= 1e-3 * a.length().max(b.length());
        near(g, g2)
            && near(w, w2)
            && (s - s2).abs() <= 1e-3 * s.abs()
            && self.sky.gusts == other.sky.gusts
            && self.dt == other.dt
    }
}

/// The strands of `settings` as they hang when nothing moves, each point as
/// the frame its root grows in has it ([`Ground::frame`]): hair that is not
/// baked goes along stiffly with what it grows on.
fn hung(mesh: &MeshData, ground: &Ground, settings: &ParticleSettings, hang: &Hang) -> Vec<Vec3> {
    let mut sim = HairSim::on(ground.clone(), mesh.positions(), settings, hang.world);
    let skin = Collider::new(mesh, hang.world, 0.0, 0.0, 0.0);
    sim.grows_on(0);
    let frames = settings.hair_settle.min(HANGS);
    let bodies = [Body::skin(skin, 0)];
    settle(&mut sim, 0, &bodies, frames, hang.dt, &hang.sky);
    let back = hang.world.inverse();
    let points = sim.ground.points();
    let each = |(root, strand): (&Root, &[DVec3])| {
        let turn = sim.ground.frame(root, points).inverse();
        let from = sim.ground.place(root, points);
        let to = |x: &DVec3| (turn * (back.transform_point3(*x) - from)).as_vec3();
        strand.iter().map(to).collect::<Vec<_>>()
    };
    let strands = sim.x.par_chunks(sim.pieces + 1);
    let strands: Vec<_> = sim.roots.par_iter().zip(strands).map(each).collect();
    strands.into_iter().flatten().collect()
}
