//! The bake: every simulation in the scene, run from the first frame of the
//! range to the last, into a [`PhysicsCache`].
//!
//! Run on a copy of the document, played frame by frame as the timeline
//! would — so an animated collider, a pinned corner on an animated object
//! and an emitter on the move all are where their keys put them — and
//! evaluated without the last bake, so a bake never reads its own output.

use std::sync::Arc;

use kreate_math::{DAffine3, DQuat, DTransform, DVec3, Vec3};
use kreate_reflect::Uid;

use super::cloth::{self, ClothSim};
use super::collide::Collider;
use super::fluid::{world_triangles, LiquidSim};
use super::gas::{Emission, GasSettings, GasSim};
use super::hair::{self, HairSim, Weather};
use super::particles::ParticleSim;
use super::rigid::{Body, RigidWorld};
use super::robots;
use super::soft::SoftSim;
use super::{
    BodyKind, CollisionShape, FluidTrack, GasFrame, GasTrack, ParticleKind, ParticleTrack,
    PhysicsCache, RigidTrack, SoftKind, SoftTrack, Substance,
};
use crate::document::{Document, ObjectId};
use crate::modifier::{EvalCtx, ModifierCache};

/// What a bake did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BakeSummary {
    pub frames: usize,
    pub rigid: usize,
    pub soft: usize,
    pub particles: usize,
    pub fluid: usize,
}

/// A rigid body being baked, and how to turn where it is into its object's
/// transform.
struct Tracked {
    object: ObjectId,
    uid: Uid,
    body: usize,
    /// Where the body's frame was, and the object, when the bake began.
    centre: DVec3,
    turn: DQuat,
    world: DAffine3,
    frames: Vec<DTransform>,
    /// Where the simulation has the object now, for what follows it.
    now: DAffine3,
}

/// A passive rigid body that follows its object's animation: a door that
/// swings, a paddle that sweeps. Where it was when the bake began, to move
/// it by as much as the object has moved since.
struct Kinematic {
    object: ObjectId,
    body: usize,
    pos: DVec3,
    rot: DQuat,
    world: DAffine3,
}

/// Baked frames of vertices, and of particles.
type Frames<T> = Vec<Arc<[T]>>;
/// A cloth or soft body being baked.
type Baking<S> = (ObjectId, Uid, S, Frames<Vec3>);
/// A particle system being baked: its object, which system, the sim.
type Emitting<S> = (ObjectId, Uid, usize, S, Frames<super::Particle>);

/// A gas domain being baked.
struct Gas {
    object: ObjectId,
    uid: Uid,
    sim: GasSim,
    frames: Vec<GasFrame>,
}

/// A liquid domain being baked.
struct Liquid {
    object: ObjectId,
    uid: Uid,
    sim: LiquidSim,
    frames: Vec<Arc<kreate_mesh::MeshData>>,
    /// From the world into the domain's own turned frame, which the
    /// simulation's grid lies along: a domain turned on the floor fills
    /// its own box, not the box round it.
    into: DAffine3,
    /// Gravity in that frame.
    gravity: kreate_math::Vec3,
}

/// The liquid's surface in the domain object's own space: empty when there
/// is no liquid, so an emptied domain shows nothing rather than its box.
fn surface_of(sim: &LiquidSim, to_local: DAffine3) -> Arc<kreate_mesh::MeshData> {
    let mut mesh = sim
        .surface()
        .unwrap_or_else(|| kreate_mesh::MeshData::from_faces(Vec::new(), &[]));
    for p in mesh.positions_mut() {
        *p = to_local.transform_point3(p.as_dvec3()).as_vec3();
    }
    Arc::new(mesh)
}

/// Triangles moved by `by`.
fn moved(tris: &[[kreate_math::Vec3; 3]], by: DAffine3) -> Vec<[kreate_math::Vec3; 3]> {
    tris.iter()
        .map(|t| t.map(|p| by.transform_point3(p.as_dvec3()).as_vec3()))
        .collect()
}

/// The object's transform that puts it at `world`, given its parent.
pub(super) fn local_for(doc: &Document, id: ObjectId, world: DAffine3) -> DTransform {
    if doc.object(id).is_none() {
        return DTransform::from_affine(world);
    }
    let above = doc.above(id);
    DTransform::from_affine(above.inverse() * world)
}

/// Puts the rigid bodies the last bake plays back where it found them: a
/// body with no keys is wherever playback last left it, and a bake begun with
/// the playhead at the end would start with everything already on the floor.
/// One that is not where playback put it was moved since, and starts there.
fn to_first_frames(scene: &mut Document) {
    let cache = scene.physics_cache.clone();
    let frame = scene.playback.frame;
    for track in &cache.rigid {
        let (Some(id), Some(at), Some(first)) = (
            scene.object_by_uid(track.object),
            cache.index(frame, track.frames.len()),
            track.frames.first(),
        ) else {
            continue;
        };
        if scene
            .object(id)
            .is_some_and(|o| o.transform == track.frames[at])
        {
            if let Some(o) = scene.object_untouched_mut(id) {
                o.transform = *first;
            }
        }
    }
}

/// Which simulations a bake runs: all of them, or one kind — the rest of
/// the cache kept as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BakeOnly {
    #[default]
    All,
    Rigid,
    /// Cloth and soft bodies.
    Soft,
    /// Emitters and hair.
    Particles,
    /// Liquid and gas domains.
    Fluid,
}

impl BakeOnly {
    /// By the operators' number: all, rigid, soft, particles, fluid.
    pub fn from_index(i: u32) -> Self {
        match i {
            1 => Self::Rigid,
            2 => Self::Soft,
            3 => Self::Particles,
            4 => Self::Fluid,
            _ => Self::All,
        }
    }

    /// Whether a bake of this kind made anything, by what it says it made.
    pub fn made_any(self, s: &BakeSummary) -> bool {
        match self {
            Self::All => s.rigid + s.soft + s.particles + s.fluid > 0,
            Self::Rigid => s.rigid > 0,
            Self::Soft => s.soft > 0,
            Self::Particles => s.particles > 0,
            Self::Fluid => s.fluid > 0,
        }
    }

    /// `old` with this kind's tracks taken from `fresh` — all of it, for
    /// all, or when the two do not start on the same frame.
    pub fn merged(self, old: &PhysicsCache, fresh: PhysicsCache) -> PhysicsCache {
        if self == Self::All || old.is_empty() || old.start != fresh.start {
            if self == Self::All {
                return fresh;
            }
            let mut out = PhysicsCache {
                start: fresh.start,
                ..PhysicsCache::default()
            };
            self.take(&mut out, fresh);
            return out;
        }
        let mut out = old.clone();
        self.take(&mut out, fresh);
        out
    }

    fn take(self, out: &mut PhysicsCache, fresh: PhysicsCache) {
        match self {
            Self::All => *out = fresh,
            Self::Rigid => out.rigid = fresh.rigid,
            Self::Soft => out.soft = fresh.soft,
            Self::Particles => out.particles = fresh.particles,
            Self::Fluid => {
                out.fluid = fresh.fluid;
                out.gas = fresh.gas;
            }
        }
    }

    /// `cache` with this kind's tracks gone.
    pub fn freed(self, cache: &PhysicsCache) -> PhysicsCache {
        let mut out = cache.clone();
        self.take(
            &mut out,
            PhysicsCache {
                start: cache.start,
                ..PhysicsCache::default()
            },
        );
        out
    }
}

/// One kind of simulation baked, every object's other kinds set aside —
/// colliders kept, so what it falls on is still there — and merged into
/// `doc`'s cache. `None` when `progress` said to stop.
pub fn bake_only_with(
    doc: &Document,
    only: BakeOnly,
    progress: impl FnMut(usize, usize) -> bool,
) -> Option<(PhysicsCache, BakeSummary)> {
    if only == BakeOnly::All {
        return bake_with(doc, progress);
    }
    let mut kept = doc.clone();
    let ids: Vec<ObjectId> = kept.objects().map(|(id, _)| id).collect();
    for id in ids {
        if let Some(o) = kept.object_untouched_mut(id) {
            let p = &mut o.physics;
            if only != BakeOnly::Rigid {
                p.rigid = None;
                p.robot = None;
            }
            if only != BakeOnly::Soft {
                p.soft = None;
            }
            if only != BakeOnly::Particles {
                p.particles.clear();
            }
            if only != BakeOnly::Fluid {
                p.fluid = None;
            }
        }
    }
    let (fresh, summary) = bake_with(&kept, progress)?;
    Some((only.merged(&doc.physics_cache, fresh), summary))
}

/// Runs every simulation in `doc` over its physics frame range.
pub fn bake(doc: &Document) -> (PhysicsCache, BakeSummary) {
    bake_with(doc, |_, _| true).expect("a bake that is never stopped finishes")
}

/// The same, telling `progress` how many frames of how many are done after
/// each one; it answers whether to go on. `None` when it said to stop.
pub fn bake_with(
    doc: &Document,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Option<(PhysicsCache, BakeSummary)> {
    let settings = doc.physics;
    let start = settings.frame_start;
    let end = settings.frame_end.max(start);
    let dt = 1.0 / doc.playback.fps.max(1.0);
    let substeps = settings.substeps.clamp(1, 100);
    let soft_iterations = (settings.iterations / 5).clamp(1, 20);
    let cloth_steps = (substeps, settings.iterations.div_ceil(4).clamp(1, 25));

    let mut scene = doc.clone();
    to_first_frames(&mut scene);
    scene.physics_cache = Arc::new(PhysicsCache::default());
    scene.animate(start as f64);
    let mut eval = ModifierCache::new();
    let ctx = EvalCtx::still();

    // Liquid flows count hidden too: a tap is usually kept out of sight.
    let ids: Vec<ObjectId> = scene
        .objects()
        .filter(|(id, o)| {
            o.mesh().is_some()
                && !o.physics.is_empty()
                && (scene.is_shown(*id) || o.physics.fluid.is_some())
        })
        .map(|(id, _)| id)
        .collect();

    // What collides with cloth, soft bodies and particles.
    let mut colliders: Vec<Collider> = Vec::new();
    // Whose each is, and the shape it has.
    let mut solids: Vec<(ObjectId, Arc<kreate_mesh::MeshData>)> = Vec::new();
    // Rigid bodies.
    let mut world = RigidWorld::new(settings.gravity, settings.iterations);
    let mut tracked: Vec<Tracked> = Vec::new();
    let mut kinematic: Vec<Kinematic> = Vec::new();
    // Robots, whose parts are theirs to move, rigid bodies or not.
    let theirs = robots::parts(&scene);
    let mut machines = robots::gather(&scene, &mut eval, &ctx, &mut world);
    let mut cloths: Vec<Baking<ClothSim>> = Vec::new();
    let mut softs: Vec<Baking<SoftSim>> = Vec::new();
    let mut emitters: Vec<Emitting<ParticleSim>> = Vec::new();
    let mut hairs: Vec<Emitting<HairSim>> = Vec::new();
    let sky = Weather::of(&settings);

    for &id in &ids {
        let Some(o) = scene.object(id) else { continue };
        let Some(mesh) = eval.evaluated_base(&scene, id, &ctx) else {
            continue;
        };
        let w = scene.world_transform(id);
        let p = o.physics.clone();
        if let Some(c) = p.collision {
            colliders.push(Collider::new(
                &mesh,
                w,
                c.thickness,
                c.friction,
                c.bounciness,
            ));
            solids.push((id, mesh.clone()));
        }
        if let Some(r) = p.rigid.filter(|_| !theirs.contains(&id)) {
            let (_, turn, _) = w.to_scale_rotation_translation();
            let points: Vec<DVec3> = mesh
                .positions()
                .iter()
                .map(|p| w.transform_point3(p.as_dvec3()))
                .collect();
            let mass = r.mass.max(1e-3);
            let box_of = || {
                let inv = turn.inverse();
                let (lo, hi) = points.iter().fold(
                    (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)),
                    |(lo, hi), p| (lo.min(inv * *p), hi.max(inv * *p)),
                );
                (turn * ((lo + hi) * 0.5), (hi - lo) * 0.5)
            };
            let surface = || Body::mesh(Collider::new(&mesh, w, 0.0, r.friction, r.bounciness));
            let passive = r.kind == BodyKind::Passive;
            let mut body = match (r.shape, r.kind) {
                (CollisionShape::Mesh, BodyKind::Passive) => surface(),
                (CollisionShape::ConvexHull | CollisionShape::Box, _)
                    if passive && super::rigid::flat(&points).is_some() =>
                {
                    Body::slab(&points, turn, settings.gravity).unwrap_or_else(surface)
                }
                (CollisionShape::Box, _) => {
                    let (centre, half) = box_of();
                    Body::cuboid(centre, turn, half, mass)
                }
                (CollisionShape::Sphere, _) => {
                    let (centre, half) = box_of();
                    Body::ball(centre, half.max_element(), mass)
                }
                _ => Body::hull(&points, turn, mass),
            };
            if passive {
                body = body.fixed();
            }
            body.friction = r.friction;
            body.bounciness = r.bounciness;
            body.linear_damping = r.linear_damping;
            body.angular_damping = r.angular_damping;
            body.gravity = r.gravity;
            let (centre, rot) = (body.pos, body.rot);
            world.bodies.push(body);
            if r.kind == BodyKind::Active {
                tracked.push(Tracked {
                    object: id,
                    uid: o.uid,
                    body: world.bodies.len() - 1,
                    centre,
                    turn: rot,
                    world: w,
                    frames: vec![o.transform],
                    now: w,
                });
            } else {
                kinematic.push(Kinematic {
                    object: id,
                    body: world.bodies.len() - 1,
                    pos: centre,
                    rot,
                    world: w,
                });
            }
        }
        if let Some(s) = &p.soft {
            let first: Arc<[Vec3]> = mesh.positions().into();
            match s.kind {
                SoftKind::Cloth => {
                    let mut sim = ClothSim::new(&mesh, w, s);
                    if let Some(engine) = cloth::away::engine() {
                        sim.hand_to(engine);
                    }
                    cloths.push((id, o.uid, sim, vec![first]));
                }
                SoftKind::Soft => {
                    softs.push((id, o.uid, SoftSim::new(&mesh, w, s), vec![first]));
                }
            }
        }
        for (i, s) in p.particles.iter().enumerate() {
            match s.kind {
                ParticleKind::Emitter => {
                    let mut sim = ParticleSim::new(&mesh, s);
                    // Those born on the first frame, not yet moved.
                    sim.advance(start as f64, 0.0, 1, &sky, w, &[]);
                    let first: Arc<[super::Particle]> = sim.snapshot(w).into();
                    emitters.push((id, o.uid, i, sim, vec![first]));
                }
                ParticleKind::Hair if s.hair_dynamic => {
                    let ground = eval.unbent(&scene, id, &mesh, &ctx);
                    let sim = HairSim::new(&ground, mesh.positions(), s, w);
                    hairs.push((id, o.uid, i, sim, Vec::new()));
                }
                ParticleKind::Hair => {}
            }
        }
    }

    // What hair touches: the same things, on a way of their own, since the
    // cloth has them where they end up before it is the hair's turn. And the
    // skin it grows on, which it lies on whether or not anything else does.
    let mut touched: Vec<hair::Body> = Vec::new();
    // Which of them follows which object's mesh, for those that are only
    // hair's.
    let mut skins: Vec<(usize, ObjectId)> = Vec::new();
    if !hairs.is_empty() {
        touched.extend(colliders.iter().cloned().map(hair::Body::new));
        for (k, (id, _, _, sim, _)) in hairs.iter_mut().enumerate() {
            let body = match solids.iter().position(|(of, _)| of == id) {
                Some(body) => body,
                None => {
                    let Some(mesh) = eval.evaluated_base(&scene, *id, &ctx) else {
                        continue;
                    };
                    let w = scene.world_transform(*id);
                    let skin = Collider::new(&mesh, w, 0.0, 0.0, 0.0);
                    touched.push(hair::Body::skin(skin, k));
                    skins.push((touched.len() - 1, *id));
                    touched.len() - 1
                }
            };
            sim.grows_on(body);
        }
        for (k, (id, _, system, sim, frames)) in hairs.iter_mut().enumerate() {
            let hangs = scene.object(*id).map_or(0, |o| {
                let s = o.physics.particles.get(*system);
                s.map_or(0, |s| s.hair_settle.min(1000))
            });
            hair::settle(sim, k, &touched, hangs, dt, &sky);
            frames.push(sim.snapshot(scene.world_transform(*id)).into());
        }
    }

    // Liquids: each domain with every flow in the scene, and every collision
    // object but itself for its obstacles.
    let mut flows: Vec<(super::FluidFlow, Vec<[kreate_math::Vec3; 3]>)> = Vec::new();
    for &id in &ids {
        let Some(o) = scene.object(id) else { continue };
        let Some(mesh) = eval.evaluated_base(&scene, id, &ctx) else {
            continue;
        };
        if let Some(super::Fluid::Flow(flow)) = o.physics.fluid {
            flows.push((flow, world_triangles(&mesh, scene.world_transform(id))));
        }
    }
    let mut liquids: Vec<Liquid> = Vec::new();
    let mut gases: Vec<Gas> = Vec::new();
    for &id in &ids {
        let Some(o) = scene.object(id) else { continue };
        let Some(super::Fluid::Domain(domain)) = o.physics.fluid else {
            continue;
        };
        let Some(mesh) = eval.evaluated_base(&scene, id, &ctx) else {
            continue;
        };
        let w = scene.world_transform(id);
        let bounds = kreate_math::Aabb::from_points(
            mesh.positions()
                .iter()
                .map(|p| w.transform_point3(p.as_dvec3()).as_vec3()),
        );
        if bounds.is_empty() {
            continue;
        }
        let walls: Vec<Vec<[kreate_math::Vec3; 3]>> = solids
            .iter()
            .filter(|(o, _)| *o != id)
            .map(|(o, m)| world_triangles(m, scene.world_transform(*o)))
            .collect();
        if domain.kind == super::DomainKind::Gas {
            let mut sim = GasSim::new(
                bounds,
                domain.resolution,
                GasSettings {
                    buoyancy: domain.buoyancy as f32,
                    vorticity: domain.vorticity as f32,
                    dissipation: domain.dissipation as f32,
                    turbulence: domain.turbulence as f32,
                    ..GasSettings::default()
                },
            );
            sim.set_obstacles(&walls);
            for (flow, tris) in flows
                .iter()
                .filter(|(f, _)| f.substance != Substance::Liquid)
            {
                let heat = flow.temperature.clamp(0.0, 2.0) as f32;
                let emission = match flow.substance {
                    Substance::Smoke => Emission {
                        smoke: 1.0,
                        heat,
                        fuel: 0.0,
                        velocity: flow.velocity.as_vec3(),
                    },
                    Substance::Fire => Emission {
                        smoke: 0.0,
                        heat,
                        fuel: 1.0,
                        velocity: flow.velocity.as_vec3(),
                    },
                    // Fire that smokes: a little smoke of its own, so the
                    // flame shows through it; its burning makes the rest.
                    _ => Emission {
                        smoke: 0.25,
                        heat,
                        fuel: 1.0,
                        velocity: flow.velocity.as_vec3(),
                    },
                };
                match flow.kind {
                    super::FlowKind::Geometry => sim.puff(tris, emission),
                    super::FlowKind::Inflow => sim.add_source(tris, emission),
                    super::FlowKind::Outflow => sim.add_sink(tris),
                }
            }
            let (smoke, flame) = sim.snapshot();
            gases.push(Gas {
                object: id,
                uid: o.uid,
                frames: vec![GasFrame {
                    smoke: smoke.into(),
                    flame: flame.into(),
                }],
                sim,
            });
            continue;
        }
        // The domain's own frame: its turn and place, not its size.
        let (_, turn, place) = w.to_scale_rotation_translation();
        let frame = DAffine3::from_rotation_translation(turn, place);
        let into = frame.inverse();
        let bounds = kreate_math::Aabb::from_points(
            mesh.positions()
                .iter()
                .map(|p| (into * w).transform_point3(p.as_dvec3()).as_vec3()),
        );
        let mut sim = LiquidSim::new(bounds, domain.resolution, domain.flip, o.uid.raw());
        sim.set_viscosity(domain.viscosity);
        let walls: Vec<Vec<[kreate_math::Vec3; 3]>> =
            walls.iter().map(|t| moved(t, into)).collect();
        sim.set_obstacles(&walls);
        for (flow, tris) in flows
            .iter()
            .filter(|(f, _)| f.substance == Substance::Liquid)
        {
            let tris = moved(tris, into);
            let speed = (turn.inverse() * flow.velocity).as_vec3();
            match flow.kind {
                super::FlowKind::Geometry => sim.fill(&tris, speed),
                super::FlowKind::Inflow => sim.add_inflow(&tris, speed),
                super::FlowKind::Outflow => sim.add_outflow(&tris),
            }
        }
        let first = surface_of(&sim, w.inverse() * frame);
        liquids.push(Liquid {
            object: id,
            uid: o.uid,
            sim,
            frames: vec![first],
            into,
            gravity: (turn.inverse() * settings.gravity).as_vec3(),
        });
    }

    // Parents before children: a body hanging from another is written back
    // through where the simulation has that one now, since that is what it
    // will be drawn under.
    let depth = |mut id: ObjectId| {
        let mut n = 0;
        while let Some(p) = scene.object(id).and_then(|o| o.parent) {
            (id, n) = (p, n + 1);
        }
        n
    };
    let mut order: Vec<usize> = (0..tracked.len()).collect();
    order.sort_by_key(|i| depth(tracked[*i].object));

    let total = (end - start) as usize;
    for frame in start + 1..=end {
        if !progress((frame - start - 1) as usize, total) {
            return None;
        }
        for m in &machines {
            m.before_keys(&mut scene);
        }
        scene.animate(frame as f64);
        for m in &mut machines {
            m.after_keys(&scene, &mut world, dt);
        }
        // A simulated body's keys are not where it is: what hangs from it
        // hangs from where the simulation left it.
        for t in &tracked {
            if let (Some(o), Some(last)) = (scene.object_untouched_mut(t.object), t.frames.last()) {
                o.transform = *last;
            }
        }
        // Passive bodies where their objects' keys put them, moving at the
        // speed that took them there, so what they push is pushed.
        for k in &kinematic {
            let w = scene.world_transform(k.object);
            let moved = w * k.world.inverse();
            let (_, turn, _) = moved.to_scale_rotation_translation();
            let b = &mut world.bodies[k.body];
            let (pos, rot) = (moved.transform_point3(k.pos), (turn * k.rot).normalize());
            b.vel = (pos - b.pos) / dt;
            let (axis, angle) = (rot * b.rot.inverse()).to_axis_angle();
            let angle = if angle > std::f64::consts::PI {
                angle - std::f64::consts::TAU
            } else {
                angle
            };
            b.spin = axis * (angle / dt);
            b.pos = pos;
            b.rot = rot;
            if let super::rigid::Shape::Mesh(c) = &mut b.shape {
                c.place(w);
            }
        }
        if !tracked.is_empty() || !machines.is_empty() {
            world.advance(dt, substeps);
            for i in &order {
                let t = &mut tracked[*i];
                let b = &world.bodies[t.body];
                let moved = DAffine3::from_rotation_translation(b.rot * t.turn.inverse(), b.pos)
                    * DAffine3::from_translation(-t.centre)
                    * t.world;
                t.now = moved;
                let local = local_for(&scene, t.object, moved);
                t.frames.push(local);
                if let Some(o) = scene.object_untouched_mut(t.object) {
                    o.transform = local;
                }
            }
            for m in &mut machines {
                m.write(&mut scene, &mut world);
            }
        }
        // Colliders where they are this frame, in the shape they have in it:
        // a body that walks, a cloth that has fallen. One that is also a
        // simulated rigid body is where the simulation has it, so cloth
        // lands on a box that is still falling.
        for (c, (id, mesh)) in colliders.iter_mut().zip(&mut solids) {
            let baked = cloths
                .iter()
                .map(|(id, _, _, frames)| (id, frames))
                .chain(softs.iter().map(|(id, _, _, frames)| (id, frames)))
                .find(|(of, _)| *of == id)
                .and_then(|(_, frames)| frames.last());
            if let Some(shape) = baked {
                c.bend(shape);
            } else if let Some(now) = eval.evaluated_base(&scene, *id, &ctx) {
                if !Arc::ptr_eq(&now, mesh) {
                    if now.num_faces() == mesh.num_faces() && c.bend(now.positions()) {
                        *mesh = now;
                    } else {
                        // Another mesh altogether: it is just there.
                        let (gap, grip) = (f64::from(c.thickness), f64::from(c.friction));
                        let w = scene.world_transform(*id);
                        *c = Collider::new(&now, w, gap, grip, f64::from(c.bounciness));
                        *mesh = now;
                    }
                }
            }
            let w = tracked
                .iter()
                .find(|t| t.object == *id)
                .map_or_else(|| scene.world_transform(*id), |t| t.now);
            if cloths.is_empty() {
                c.place(w);
            } else {
                c.head_for(w);
            }
        }
        // A cloth that is also a collider does not collide with itself.
        let own = |id: ObjectId| solids.iter().position(|(of, _)| *of == id);
        if !cloths.is_empty() {
            for (id, _, sim, _) in cloths.iter_mut() {
                if let Some(mesh) = eval.evaluated_base(&scene, *id, &ctx) {
                    sim.begin(&mesh, scene.world_transform(*id));
                }
            }
            let mut all: Vec<(&mut ClothSim, Option<usize>)> = cloths
                .iter_mut()
                .map(|(id, _, sim, _)| (sim, own(*id)))
                .collect();
            cloth::frame(&mut all, &mut colliders, dt, cloth_steps, settings.gravity);
            for (id, _, sim, frames) in cloths.iter_mut() {
                frames.push(sim.local(scene.world_transform(*id)).into());
            }
        }
        let near: Vec<&Collider> = colliders.iter().collect();
        for (id, _, sim, frames) in softs.iter_mut() {
            let own = own(*id);
            let others = colliders.iter().enumerate();
            let others: Vec<&Collider> = others
                .filter(|(k, _)| Some(*k) != own)
                .map(|(_, c)| c)
                .collect();
            let w = scene.world_transform(*id);
            sim.advance(dt, substeps, soft_iterations, settings.gravity, w, &others);
            frames.push(sim.local(w).into());
        }
        for (id, _, _, sim, frames) in emitters.iter_mut() {
            let w = scene.world_transform(*id);
            sim.advance(frame as f64, dt, substeps.min(10), &sky, w, &near);
            frames.push(sim.snapshot(w).into());
        }
        if !hairs.is_empty() {
            // A mesh as it is now: a cloth as it has fallen, and anything
            // else as it is posed.
            let mut shape = |scene: &Document, id: ObjectId| -> Option<Arc<[Vec3]>> {
                let fallen = cloths
                    .iter()
                    .map(|(id, _, _, frames)| (id, frames))
                    .chain(softs.iter().map(|(id, _, _, frames)| (id, frames)))
                    .find(|(of, _)| **of == id)
                    .and_then(|(_, frames)| frames.last().cloned());
                fallen.or_else(|| {
                    let now = eval.evaluated_base(scene, id, &ctx)?;
                    Some(now.positions().into())
                })
            };
            for (body, now) in touched.iter_mut().zip(&colliders) {
                body.follow(now);
            }
            for (body, id) in &skins {
                if let Some(now) = shape(&scene, *id) {
                    touched[*body].bend(&now, scene.world_transform(*id));
                }
            }
            for (id, _, _, sim, _) in hairs.iter_mut() {
                if let Some(now) = shape(&scene, *id) {
                    sim.head_for(&now, scene.world_transform(*id));
                }
            }
            let mut all: Vec<&mut HairSim> = hairs.iter_mut().map(|(_, _, _, s, _)| s).collect();
            let time = (frame - start - 1) as f64 * dt;
            // A strand is solved outright: it does with half the steps of what
            // is put right a piece at a time.
            let steps = substeps.div_ceil(2);
            hair::frame(&mut all, &mut touched, (time, dt), steps, &sky);
            for (id, _, _, sim, frames) in hairs.iter_mut() {
                frames.push(sim.snapshot(scene.world_transform(*id)).into());
            }
        }
        for liquid in liquids.iter_mut() {
            // Obstacles where they are this frame: a paddle sweeps.
            let walls: Vec<Vec<[kreate_math::Vec3; 3]>> = solids
                .iter()
                .filter(|(o, _)| *o != liquid.object)
                .map(|(o, m)| {
                    let w = tracked
                        .iter()
                        .find(|t| t.object == *o)
                        .map_or_else(|| scene.world_transform(*o), |t| t.now);
                    world_triangles(m, liquid.into * w)
                })
                .collect();
            if !walls.is_empty() {
                liquid.sim.set_obstacles(&walls);
            }
            liquid.sim.advance(dt as f32, liquid.gravity);
            let w = scene.world_transform(liquid.object);
            liquid
                .frames
                .push(surface_of(&liquid.sim, w.inverse() * liquid.into.inverse()));
        }
        for gas in gases.iter_mut() {
            let walls: Vec<Vec<[kreate_math::Vec3; 3]>> = solids
                .iter()
                .filter(|(o, _)| *o != gas.object)
                .map(|(o, m)| {
                    let w = tracked
                        .iter()
                        .find(|t| t.object == *o)
                        .map_or_else(|| scene.world_transform(*o), |t| t.now);
                    world_triangles(m, w)
                })
                .collect();
            if !walls.is_empty() {
                gas.sim.set_obstacles(&walls);
            }
            gas.sim.advance(dt as f32, settings.gravity.as_vec3());
            let (smoke, flame) = gas.sim.snapshot();
            gas.frames.push(GasFrame {
                smoke: smoke.into(),
                flame: flame.into(),
            });
        }
    }

    let summary = BakeSummary {
        frames: (end - start + 1) as usize,
        rigid: tracked.len() + machines.len(),
        soft: cloths.len() + softs.len(),
        particles: emitters.len() + hairs.len(),
        fluid: liquids.len() + gases.len(),
    };
    let cache = PhysicsCache {
        start,
        rigid: tracked
            .into_iter()
            .map(|t| RigidTrack {
                object: t.uid,
                frames: t.frames,
            })
            .chain(machines.into_iter().flat_map(|m| m.tracks()))
            .collect(),
        soft: cloths
            .into_iter()
            .map(|(_, uid, _, frames)| (uid, frames))
            .chain(softs.into_iter().map(|(_, uid, _, frames)| (uid, frames)))
            .map(|(object, frames)| SoftTrack { object, frames })
            .collect(),
        particles: emitters
            .into_iter()
            .map(|(_, uid, system, _, frames)| (uid, system, frames))
            .chain(
                hairs
                    .into_iter()
                    .map(|(_, uid, system, _, frames)| (uid, system, frames)),
            )
            .map(|(object, system, frames)| ParticleTrack {
                object,
                system,
                frames,
            })
            .collect(),
        fluid: liquids
            .into_iter()
            .map(|l| FluidTrack {
                object: l.uid,
                frames: l.frames,
            })
            .collect(),
        gas: gases
            .into_iter()
            .map(|g| GasTrack {
                object: g.uid,
                cells: g.sim.cells(),
                bounds: g.sim.bounds(),
                frames: g.frames,
            })
            .collect(),
    };
    progress(total, total);
    Some((cache, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Object, ObjectData};
    use crate::physics::{Collision, RigidBody, SoftBody, SoftKind};

    fn add(doc: &mut Document, name: &str, mesh: kreate_mesh::MeshData, at: DVec3) -> ObjectId {
        let m = doc.add_mesh(mesh);
        let mut o = Object::new(name, ObjectData::Mesh(m));
        o.transform.translation = at;
        doc.add_object(o)
    }

    fn short(doc: &mut Document, frames: i32) {
        doc.physics.frame_start = 1;
        doc.physics.frame_end = frames;
    }

    #[test]
    fn a_bake_reports_its_frames_and_stops_when_told() {
        let mut doc = Document::new();
        short(&mut doc, 20);
        let cube = add(
            &mut doc,
            "Cube",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(0.0, 0.0, 3.0),
        );
        doc.object_mut(cube).unwrap().physics.rigid = Some(RigidBody::default());
        let mut seen = Vec::new();
        assert!(bake_with(&doc, |done, total| {
            seen.push((done, total));
            true
        })
        .is_some());
        assert_eq!(seen.first(), Some(&(0, 19)));
        assert_eq!(seen.last(), Some(&(19, 19)));
        assert!(bake_with(&doc, |done, _| done < 5).is_none(), "stopped");
    }

    #[test]
    fn a_baked_cube_falls_onto_the_floor_and_plays_back() {
        let mut doc = Document::new();
        short(&mut doc, 60);
        let floor = add(
            &mut doc,
            "Floor",
            kreate_mesh::primitives::plane(10.0),
            DVec3::ZERO,
        );
        let cube = add(
            &mut doc,
            "Cube",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(0.0, 0.0, 3.0),
        );
        doc.object_mut(floor).unwrap().physics.rigid = Some(RigidBody {
            kind: BodyKind::Passive,
            shape: CollisionShape::Mesh,
            ..RigidBody::default()
        });
        doc.object_mut(cube).unwrap().physics.rigid = Some(RigidBody::default());
        let (cache, summary) = bake(&doc);
        assert_eq!(summary.rigid, 1, "the floor does not move");
        assert_eq!(cache.rigid[0].frames.len(), 60);
        assert_eq!(
            cache.rigid[0].frames[0].translation.z, 3.0,
            "starts where it was"
        );
        let last = cache.rigid[0].frames[59].translation.z;
        assert!((last - 0.5).abs() < 0.05, "rests on the floor: {last}");

        doc.physics_cache = Arc::new(cache);
        doc.animate(60.0);
        assert!((doc.object(cube).unwrap().transform.translation.z - 0.5).abs() < 0.05);
        doc.animate(1.0);
        assert_eq!(
            doc.object(cube).unwrap().transform.translation.z,
            3.0,
            "and back"
        );
    }

    /// What everybody makes first: a plane for a floor, passive, its shape as
    /// it comes. A plane has no inside for a corner to be in, and everything
    /// fell through it.
    #[test]
    fn a_plane_is_a_floor_whatever_its_collision_shape() {
        use kreate_mesh::primitives::{cube, plane};
        let shapes = [
            CollisionShape::ConvexHull,
            CollisionShape::Box,
            CollisionShape::Mesh,
        ];
        // How big the cube is and from how high it falls: a crate, and a die
        // that goes through its own size many times over in a frame.
        for (size, from) in [(0.5, 2.0), (0.02, 3.0)] {
            for shape in shapes {
                for tilt in [0.0, 0.2] {
                    let mut doc = Document::new();
                    short(&mut doc, 72);
                    // Wide enough for a die to roll out on.
                    let floor = add(&mut doc, "Floor", plane(40.0), DVec3::ZERO);
                    let below = DVec3::new(1.0, 1.0, -0.4);
                    let below = add(&mut doc, "Below", cube(0.1), below);
                    let cube = add(&mut doc, "Cube", cube(size), DVec3::new(0.0, 0.0, from));
                    let o = doc.object_mut(floor).unwrap();
                    o.transform.rotation = DQuat::from_rotation_x(tilt);
                    o.physics.rigid = Some(RigidBody {
                        kind: BodyKind::Passive,
                        shape,
                        ..RigidBody::default()
                    });
                    for (id, gravity) in [(cube, 1.0), (below, 0.0)] {
                        doc.object_mut(id).unwrap().physics.rigid = Some(RigidBody {
                            gravity,
                            ..RigidBody::default()
                        });
                    }
                    let (cache, _) = bake(&doc);
                    doc.physics_cache = Arc::new(cache);
                    doc.animate(72.0);
                    let told = format!("{size} m on a {shape:?} floor at {tilt}");
                    // How far over the floor its middle is.
                    let up = DQuat::from_rotation_x(tilt) * DVec3::Z;
                    let over = doc.world_transform(cube).translation.dot(up);
                    let half = f64::from(size) * 0.5;
                    // On a face or, on the slope, still rolling over an edge.
                    let most = half * if tilt > 0.0 { 1.8 } else { 1.02 };
                    assert!(over > half * 0.9 && over < most, "{told}: {over}");
                    // And what is under the floor is let be.
                    let moved = doc.world_transform(below).translation;
                    let moved = moved.distance(DVec3::new(1.0, 1.0, -0.4));
                    assert!(moved < 1e-6, "{told}: what is below moved {moved}");
                }
            }
        }
    }

    #[test]
    fn an_animated_passive_body_moves_and_carries_what_sits_on_it() {
        let mut doc = Document::new();
        short(&mut doc, 48);
        // A slab that slides along X under a box resting on it.
        let slab = add(
            &mut doc,
            "Slab",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(0.0, 0.0, 0.5),
        );
        {
            let o = doc.object_mut(slab).unwrap();
            o.physics.rigid = Some(RigidBody {
                kind: BodyKind::Passive,
                shape: CollisionShape::Box,
                friction: 1.0,
                ..RigidBody::default()
            });
            o.transform.scale = DVec3::new(4.0, 2.0, 1.0);
        }
        let mut action = crate::animation::Action::new("Slide");
        for (frame, x) in [(1.0, 0.0), (48.0, 2.0)] {
            action.curve_mut("location", 0).insert(
                frame,
                x,
                crate::animation::Interpolation::Linear,
            );
            action.curve_mut("location", 2).insert(
                frame,
                0.5,
                crate::animation::Interpolation::Linear,
            );
        }
        let a = doc.add_action(action);
        doc.object_mut(slab).unwrap().action = Some(a);
        let rider = add(
            &mut doc,
            "Rider",
            kreate_mesh::primitives::cube(0.5),
            DVec3::new(0.0, 0.0, 1.26),
        );
        doc.object_mut(rider).unwrap().physics.rigid = Some(RigidBody {
            shape: CollisionShape::Box,
            friction: 1.0,
            ..RigidBody::default()
        });
        let (cache, _) = bake(&doc);
        let x = cache.rigid[0].frames.last().unwrap().translation.x;
        assert!(x > 1.0, "carried along by the slab: {x}");
    }

    #[test]
    fn cloth_lands_on_a_box_that_is_still_falling() {
        let mut doc = Document::new();
        short(&mut doc, 36);
        let floor = add(
            &mut doc,
            "Floor",
            kreate_mesh::primitives::plane(10.0),
            DVec3::ZERO,
        );
        {
            let o = doc.object_mut(floor).unwrap();
            o.physics.rigid = Some(RigidBody {
                kind: BodyKind::Passive,
                shape: CollisionShape::Mesh,
                ..RigidBody::default()
            });
            o.physics.collision = Some(Collision::default());
        }
        let block = add(
            &mut doc,
            "Block",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(0.0, 0.0, 2.0),
        );
        {
            let o = doc.object_mut(block).unwrap();
            o.physics.rigid = Some(RigidBody {
                shape: CollisionShape::Box,
                ..RigidBody::default()
            });
            o.physics.collision = Some(Collision::default());
        }
        let cloth = add(
            &mut doc,
            "Cloth",
            kreate_mesh::primitives::grid(2.0, 12, 12),
            DVec3::new(0.0, 0.0, 2.8),
        );
        doc.object_mut(cloth).unwrap().physics.soft = Some(SoftBody::new(SoftKind::Cloth));
        let (cache, _) = bake(&doc);
        let block_z = cache.rigid[0].frames.last().unwrap().translation.z;
        assert!((block_z - 0.5).abs() < 0.1, "{block_z}");
        let last = cache.soft[0].frames.last().unwrap();
        let middle = last
            .iter()
            .filter(|p| p.x.abs() < 0.2 && p.y.abs() < 0.2)
            .map(|p| p.z + 2.8)
            .fold(f32::MAX, f32::min);
        assert!(
            middle > 0.95,
            "on the lid where the block came to rest: {middle}"
        );
    }

    #[test]
    fn a_child_body_is_written_back_through_its_parent() {
        let mut doc = Document::new();
        short(&mut doc, 48);
        let floor = add(
            &mut doc,
            "Floor",
            kreate_mesh::primitives::plane(10.0),
            DVec3::ZERO,
        );
        doc.object_mut(floor).unwrap().physics.rigid = Some(RigidBody {
            kind: BodyKind::Passive,
            shape: CollisionShape::Box,
            ..RigidBody::default()
        });
        let holder = add(
            &mut doc,
            "Holder",
            kreate_mesh::primitives::cube(0.1),
            DVec3::new(4.0, 0.0, 0.0),
        );
        let cube = add(
            &mut doc,
            "Cube",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(4.0, 0.0, 2.0),
        );
        doc.set_parent(cube, Some(holder)).unwrap();
        doc.object_mut(cube).unwrap().physics.rigid = Some(RigidBody {
            shape: CollisionShape::Box,
            ..RigidBody::default()
        });
        let (cache, _) = bake(&doc);
        doc.physics_cache = Arc::new(cache);
        doc.animate(48.0);
        let at = doc.world_transform(cube).translation;
        assert!(
            (at.z - 0.5).abs() < 0.05 && (at.x - 4.0).abs() < 0.05,
            "{at:?}"
        );
    }

    #[test]
    fn a_body_hung_from_a_falling_body_falls_as_far_and_no_further() {
        let mut doc = Document::new();
        short(&mut doc, 24);
        // The child first, so its parent comes after it in the document.
        let child = add(
            &mut doc,
            "Child",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(4.0, 0.0, 10.0),
        );
        let parent = add(
            &mut doc,
            "Parent",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(0.0, 0.0, 10.0),
        );
        let rider = add(
            &mut doc,
            "Rider",
            kreate_mesh::primitives::plane(1.0),
            DVec3::new(0.0, 0.0, 11.0),
        );
        doc.set_parent(child, Some(parent)).unwrap();
        doc.set_parent(rider, Some(parent)).unwrap();
        for id in [child, parent] {
            doc.object_mut(id).unwrap().physics.rigid = Some(RigidBody {
                shape: CollisionShape::Box,
                ..RigidBody::default()
            });
        }
        // What only rides on a body goes with it in the bake too: this one
        // is let go of as it falls, so it is born where the body has got to.
        let mut spray = crate::physics::ParticleSettings::new("Spray", ParticleKind::Emitter);
        (spray.count, spray.frame_start, spray.frame_end) = (1, 24, 24);
        (spray.normal_speed, spray.random_speed) = (0.0, 0.0);
        doc.object_mut(rider).unwrap().physics.particles = vec![spray];
        doc.physics_cache = Arc::new(bake(&doc).0);
        doc.animate(24.0);
        let (a, b) = (
            doc.world_transform(parent).translation,
            doc.world_transform(child).translation,
        );
        assert!(a.z < 7.0, "the parent did not fall: {a:?}");
        assert!((a.z - b.z).abs() < 0.01, "side by side: {a:?} {b:?}");
        let born = doc.physics_cache.particles[0].frames[23][0].position;
        assert!(born.z.abs() < 0.2, "on its emitter: {born:?}");
    }

    #[test]
    fn a_second_bake_starts_where_the_first_did() {
        let mut doc = Document::new();
        short(&mut doc, 24);
        let cube = add(
            &mut doc,
            "Cube",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(0.0, 0.0, 10.0),
        );
        doc.object_mut(cube).unwrap().physics.rigid = Some(RigidBody::default());
        let first = bake(&doc).0;
        doc.physics_cache = Arc::new(first.clone());
        doc.animate(24.0);
        assert!(doc.object(cube).unwrap().transform.translation.z < 8.0);
        assert_eq!(bake(&doc).0.rigid, first.rigid, "the playhead moved it");
        let rigid = bake_only_with(&doc, BakeOnly::Rigid, |_, _| true).unwrap();
        assert_eq!(rigid.0.rigid, first.rigid, "nor one kind at a time");
        // Moved by hand since, it falls from there.
        doc.object_mut(cube).unwrap().transform.translation.z = 20.0;
        assert_eq!(bake(&doc).0.rigid[0].frames[0].translation.z, 20.0);
    }

    #[test]
    fn a_body_with_no_gravity_floats_and_is_still_knocked_on() {
        // Two cubes side by side in the air: one falls, one with no gravity
        // stays — and a third, thrown at the floater, moves it.
        let mut doc = Document::new();
        short(&mut doc, 24);
        let faller = add(
            &mut doc,
            "Faller",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(-3.0, 0.0, 3.0),
        );
        let floater = add(
            &mut doc,
            "Floater",
            kreate_mesh::primitives::cube(1.0),
            DVec3::new(3.0, 0.0, 3.0),
        );
        for (id, gravity) in [(faller, 1.0), (floater, 0.0)] {
            doc.object_mut(id).unwrap().physics.rigid = Some(RigidBody {
                shape: CollisionShape::Box,
                gravity,
                ..RigidBody::default()
            });
        }
        let (cache, _) = bake(&doc);
        doc.physics_cache = Arc::new(cache);
        doc.animate(24.0);
        assert!(
            doc.world_transform(faller).translation.z < 2.0,
            "the faller did not fall"
        );
        let floats = doc.world_transform(floater).translation;
        assert!(
            (floats - DVec3::new(3.0, 0.0, 3.0)).length() < 1e-3,
            "the floater moved by itself: {floats:?}"
        );
    }

    #[test]
    fn baked_cloth_drapes_and_is_laid_onto_the_evaluated_mesh() {
        let mut doc = Document::new();
        short(&mut doc, 36);
        let block = add(
            &mut doc,
            "Block",
            kreate_mesh::primitives::cube(1.0),
            DVec3::ZERO,
        );
        doc.object_mut(block).unwrap().physics.collision = Some(Collision::default());
        let cloth = add(
            &mut doc,
            "Cloth",
            kreate_mesh::primitives::grid(2.0, 12, 12),
            DVec3::new(0.0, 0.0, 1.2),
        );
        doc.object_mut(cloth).unwrap().physics.soft = Some(SoftBody::new(SoftKind::Cloth));
        let (cache, summary) = bake(&doc);
        assert_eq!(summary.soft, 1);
        doc.physics_cache = Arc::new(cache);
        doc.animate(36.0);
        let mut eval = ModifierCache::new();
        let mesh = eval.evaluated(&doc, cloth, &EvalCtx::still()).unwrap();
        // In the cloth's own space, lifted 1.2: the lowest corner hangs below
        // the lid at 0.5, so below -0.7 here.
        let lowest = mesh
            .positions()
            .iter()
            .map(|p| p.z)
            .fold(f32::MAX, f32::min);
        assert!(lowest < -0.8, "draped: {lowest}");
        let middle = mesh
            .positions()
            .iter()
            .filter(|p| p.x.abs() < 0.2 && p.y.abs() < 0.2)
            .map(|p| p.z)
            .fold(f32::MAX, f32::min);
        assert!(middle > -0.75, "held by the lid: {middle}");
        // The same frame again is the same mesh: nothing is redone.
        let again = eval.evaluated(&doc, cloth, &EvalCtx::still()).unwrap();
        assert!(Arc::ptr_eq(&mesh, &again));
    }

    /// Puts a shape key on an object that moves all its vertices up by `by`,
    /// turned up from the first frame to the last.
    fn rises(doc: &mut Document, id: ObjectId, by: f32, frames: f64) {
        let mesh = doc.object(id).unwrap().mesh().unwrap();
        let mesh = doc.mesh_mut(mesh).unwrap();
        let up = vec![Vec3::Z * by; mesh.num_verts() as usize];
        mesh.attributes_mut().insert(
            &crate::shape::layer("Up"),
            kreate_mesh::attribute::Domain::Point,
            kreate_mesh::attribute::AttrData::F32x3(Arc::new(up)),
        );
        let mut action = crate::animation::Action::new("Rise");
        let curve = action.curve_mut(&crate::animation::shape_path("Up"), 0);
        for (frame, value) in [(1.0, 0.0), (frames, 1.0)] {
            curve.insert(frame, value, crate::animation::Interpolation::Linear);
        }
        let action = doc.add_action(action);
        let o = doc.object_mut(id).unwrap();
        o.shape_keys.push(crate::shape::ShapeKey {
            name: "Up".into(),
            value: 0.0,
        });
        o.action = Some(action);
    }

    /// A body in a pose is what its bones make of it, not what it was on the
    /// first frame: what it wears has to follow.
    #[test]
    fn cloth_is_lifted_by_a_body_that_changes_its_shape() {
        use kreate_mesh::primitives::{cube, grid};
        let mut doc = Document::new();
        short(&mut doc, 36);
        let body = add(&mut doc, "Body", cube(1.0), DVec3::ZERO);
        rises(&mut doc, body, 1.0, 36.0);
        doc.object_mut(body).unwrap().physics.collision = Some(Collision::default());
        let cloth = add(
            &mut doc,
            "Cloth",
            grid(2.0, 12, 12),
            DVec3::new(0.0, 0.0, 0.6),
        );
        doc.object_mut(cloth).unwrap().physics.soft = Some(SoftBody::new(SoftKind::Cloth));
        let (cache, _) = bake(&doc);
        let last = cache.soft[0].frames.last().unwrap();
        let middle = last.iter().filter(|p| p.x.abs().max(p.y.abs()) < 0.2);
        let middle = middle.map(|p| p.z + 0.6).fold(f32::MAX, f32::min);
        assert!((middle - 1.52).abs() < 0.05, "on the lid at 1.5: {middle}");
    }

    /// The waist of a skirt is pinned to the body the skirt is on.
    #[test]
    fn a_pinned_edge_follows_the_shape_of_its_own_mesh() {
        let mut doc = Document::new();
        short(&mut doc, 24);
        let mut mesh = kreate_mesh::primitives::grid(1.0, 8, 8);
        let held = mesh.positions().iter();
        let held: Vec<f32> = held.map(|p| f32::from(u8::from(p.y > 0.49))).collect();
        mesh.attributes_mut().insert(
            &crate::skin::weight_layer("Pin"),
            kreate_mesh::attribute::Domain::Point,
            kreate_mesh::attribute::AttrData::F32(Arc::new(held.clone())),
        );
        let cloth = add(&mut doc, "Cloth", mesh, DVec3::ZERO);
        rises(&mut doc, cloth, 0.5, 24.0);
        doc.object_mut(cloth).unwrap().physics.soft = Some(SoftBody {
            pin_group: Some("Pin".into()),
            ..SoftBody::new(SoftKind::Cloth)
        });
        let (cache, _) = bake(&doc);
        let last = cache.soft[0].frames.last().unwrap();
        for (p, held) in last.iter().zip(&held) {
            assert!(*held < 0.5 || (p.z - 0.5).abs() < 1e-5, "{p}");
        }
        let low = last.iter().map(|p| p.z).fold(f32::MAX, f32::min);
        assert!(low < 0.3, "and the rest hangs from it: {low}");
    }

    /// One cloth on another, which has itself fallen onto a box.
    #[test]
    fn a_cloth_lies_on_a_cloth_that_has_moved() {
        use kreate_mesh::primitives::{cube, grid};
        let mut doc = Document::new();
        short(&mut doc, 60);
        let lid = add(&mut doc, "Lid", cube(1.0), DVec3::ZERO);
        doc.object_mut(lid).unwrap().physics.collision = Some(Collision::default());
        let mut lay = |name: &str, size: f32, z: f64| {
            let at = DVec3::new(0.0, 0.0, z);
            let id = add(&mut doc, name, grid(size, 12, 12), at);
            let o = doc.object_mut(id).unwrap();
            o.physics.soft = Some(SoftBody::new(SoftKind::Cloth));
            o.physics.collision = Some(Collision::default());
        };
        lay("Under", 0.9, 0.8);
        lay("Over", 0.6, 1.0);
        let (cache, _) = bake(&doc);
        let middle = |track: usize, from: f32| {
            let last = cache.soft[track].frames.last().unwrap();
            let inner = last.iter().filter(|p| p.x.abs().max(p.y.abs()) < 0.2);
            let (sum, n) = inner.fold((0.0, 0.0), |(s, n), p| (s + p.z + from, n + 1.0));
            sum / n
        };
        let (under, over) = (middle(0, 0.8), middle(1, 1.0));
        assert!((under - 0.52).abs() < 0.015, "on the lid: {under}");
        assert!((over - under - 0.02).abs() < 0.015, "on the cloth: {over}");
    }

    #[test]
    fn particles_and_hair_appear_on_their_emitter() {
        let mut doc = Document::new();
        short(&mut doc, 10);
        let e = add(
            &mut doc,
            "Emitter",
            kreate_mesh::primitives::plane(1.0),
            DVec3::ZERO,
        );
        let mut spray = crate::physics::ParticleSettings::new("Spray", ParticleKind::Emitter);
        (spray.count, spray.frame_start, spray.frame_end) = (50, 1, 5);
        let hair = crate::physics::ParticleSettings::new("Fur", ParticleKind::Hair);
        // Three sides round.
        let strand = 3 * hair.hair_segments;
        doc.object_mut(e).unwrap().physics.particles = vec![spray, hair.clone()];
        let mut eval = ModifierCache::new();
        let before = eval.evaluated(&doc, e, &EvalCtx::still()).unwrap();
        let plane_faces = 1;
        assert_eq!(
            before.num_faces(),
            plane_faces + hair.count * strand,
            "hair at rest before any bake, no particles"
        );
        let (cache, _) = bake(&doc);
        doc.physics_cache = Arc::new(cache);
        doc.animate(10.0);
        let after = eval.evaluated(&doc, e, &EvalCtx::still()).unwrap();
        assert_eq!(
            after.num_faces(),
            before.num_faces() + 50 * 8,
            "fifty diamonds"
        );
    }

    #[test]
    fn baked_hair_moves_and_lies_on_what_is_in_its_way() {
        let mut doc = Document::new();
        short(&mut doc, 40);
        // Hair on the underside of a board, over a ball that is in its way.
        let e = add(
            &mut doc,
            "Board",
            kreate_mesh::primitives::plane(0.3),
            DVec3::Z,
        );
        let over = kreate_math::DQuat::from_rotation_x(std::f64::consts::PI);
        doc.object_mut(e).unwrap().transform.rotation = over;
        let ball = kreate_mesh::primitives::uv_sphere(0.15, 48, 32);
        let ball = add(&mut doc, "Ball", ball, DVec3::Z * 0.7);
        doc.object_mut(ball).unwrap().physics.collision = Some(crate::physics::Collision {
            thickness: 0.002,
            ..Default::default()
        });
        let hair = crate::physics::ParticleSettings {
            count: 200,
            hair_dynamic: true,
            hair_length: 0.4,
            hair_stiffness: 0.05,
            hair_segments: 16,
            hair_children: 0,
            hair_settle: 0,
            size: 0.0005,
            ..crate::physics::ParticleSettings::new("Fur", ParticleKind::Hair)
        };
        doc.object_mut(e).unwrap().physics.particles = vec![hair];
        let (cache, report) = bake(&doc);
        assert_eq!(report.particles, 1);
        doc.physics_cache = Arc::new(cache);
        let board = doc.world_transform(e);
        let track = &doc.physics_cache.particles[0];
        let last = track.frames.last().unwrap();
        let off = |p: &crate::physics::Particle| {
            let at = board.transform_point3(p.position.as_dvec3());
            at.distance(DVec3::Z * 0.7)
        };
        let near = last.iter().map(off).fold(f64::MAX, f64::min);
        assert!(near > 0.149, "none in the ball: {near}");
        let lie = last.iter().filter(|p| off(p) < 0.158).count();
        assert!(lie > 100, "and a good deal on it: {lie}");

        // From one frame to the next only its places change.
        let mut eval = ModifierCache::new();
        let still = EvalCtx::still();
        doc.animate(20.0);
        let a = eval.evaluated(&doc, e, &still).unwrap();
        doc.animate(21.0);
        let b = eval.evaluated(&doc, e, &still).unwrap();
        assert!(a.only_positions_differ(&b) && a.positions() != b.positions());

        // What is only drawn needs no other bake.
        doc.object_mut(e).unwrap().physics.particles[0].hair_children = 4;
        let more = eval.evaluated(&doc, e, &still).unwrap();
        assert_eq!(more.num_faces() - 1, (b.num_faces() - 1) * 5);

        // And while its surface is worked on, it is shown without.
        doc.selection.add(e);
        let bare = EvalCtx {
            bare: true,
            ..still
        };
        assert_eq!(eval.evaluated(&doc, e, &bare).unwrap().num_faces(), 1);
        doc.selection.clear();
        assert!(eval.evaluated(&doc, e, &bare).unwrap().num_faces() > 1);
    }

    #[test]
    fn baked_instances_arrive_mapped_and_in_their_own_material() {
        use kreate_mesh::attribute::names;
        let mut doc = Document::new();
        short(&mut doc, 10);
        let e = add(
            &mut doc,
            "Emitter",
            kreate_mesh::primitives::plane(1.0),
            DVec3::ZERO,
        );
        let leaf = add(
            &mut doc,
            "Leaf",
            kreate_mesh::primitives::cube(0.2),
            DVec3::new(5.0, 0.0, 0.0),
        );
        let bark = doc.add_material(crate::document::Material {
            name: "Bark".into(),
            ..Default::default()
        });
        let leaf_mesh = doc.object(leaf).unwrap().mesh().unwrap();
        doc.set_mesh_slots(leaf_mesh, vec![Some(bark)]);
        let mut spray = crate::physics::ParticleSettings::new("Spray", ParticleKind::Emitter);
        (spray.count, spray.frame_start, spray.frame_end) = (20, 1, 5);
        spray.instance = doc.object_uid(leaf);
        doc.object_mut(e).unwrap().physics.particles = vec![spray];
        let (cache, _) = bake(&doc);
        doc.physics_cache = Arc::new(cache);
        doc.animate(10.0);
        let mut eval = ModifierCache::new();
        let out = eval.evaluated(&doc, e, &EvalCtx::still()).unwrap();
        let cube_faces = 6;
        assert_eq!(out.num_faces(), 1 + 20 * cube_faces);
        assert!(out.attributes().get(names::UV).is_some(), "the copies' UVs");
        let slots = out.attributes().get_i32(names::MATERIAL_INDEX).unwrap();
        assert_eq!(slots[0], 0, "the emitter's own face");
        for s in &slots[1..] {
            assert_eq!(doc.material_id_at(e, *s as usize), Some(bark));
        }
    }

    #[test]
    fn a_liquid_falls_in_its_domain_and_the_domain_shows_it() {
        use crate::physics::{Fluid, FluidDomain, FluidFlow};
        let mut doc = Document::new();
        short(&mut doc, 24);
        let domain = add(
            &mut doc,
            "Domain",
            kreate_mesh::primitives::cube(2.0),
            DVec3::new(0.0, 0.0, 1.0),
        );
        let water = add(
            &mut doc,
            "Water",
            kreate_mesh::primitives::cube(0.8),
            DVec3::new(-0.5, 0.0, 1.4),
        );
        doc.object_mut(domain).unwrap().physics.fluid = Some(Fluid::Domain(FluidDomain {
            resolution: 16,
            ..Default::default()
        }));
        doc.object_mut(water).unwrap().physics.fluid = Some(Fluid::Flow(FluidFlow::default()));
        let (cache, summary) = bake(&doc);
        assert_eq!(summary.fluid, 1);
        assert_eq!(cache.fluid[0].frames.len(), 24);
        let top =
            |m: &kreate_mesh::MeshData| m.positions().iter().map(|p| p.z).fold(f32::MIN, f32::max);
        // In the domain's own space, which sits a metre up.
        let (first, last) = (&cache.fluid[0].frames[0], &cache.fluid[0].frames[23]);
        assert!(first.num_faces() > 0 && last.num_faces() > 0);
        assert!(
            top(last) < top(first) - 0.2,
            "{} from {}",
            top(last),
            top(first)
        );

        let uid = doc.object(domain).unwrap().uid;
        doc.physics_cache = Arc::new(cache);
        doc.animate(24.0);
        let shown = ModifierCache::new()
            .evaluated(&doc, domain, &EvalCtx::still())
            .unwrap();
        assert!(Arc::ptr_eq(
            &shown,
            doc.physics_cache.fluid_at(uid, 24.0).unwrap()
        ));
    }

    #[test]
    fn smoke_rises_in_its_domain_and_the_box_is_not_drawn() {
        use crate::physics::{DomainKind, FlowKind, Fluid, FluidDomain, FluidFlow, Substance};
        let mut doc = Document::new();
        short(&mut doc, 24);
        let domain = add(
            &mut doc,
            "Domain",
            kreate_mesh::primitives::cube(2.0),
            DVec3::new(0.0, 0.0, 1.0),
        );
        let fire = add(
            &mut doc,
            "Fire",
            kreate_mesh::primitives::cube(0.4),
            DVec3::new(0.0, 0.0, 0.3),
        );
        doc.object_mut(domain).unwrap().physics.fluid = Some(Fluid::Domain(FluidDomain {
            kind: DomainKind::Gas,
            resolution: 16,
            ..Default::default()
        }));
        doc.object_mut(fire).unwrap().physics.fluid = Some(Fluid::Flow(FluidFlow {
            kind: FlowKind::Inflow,
            substance: Substance::SmokeAndFire,
            ..Default::default()
        }));
        let (cache, summary) = bake(&doc);
        assert_eq!(summary.fluid, 1);
        assert!(cache.fluid.is_empty(), "a gas is not a liquid surface");
        let track = &cache.gas[0];
        assert_eq!(track.frames.len(), 24);
        let cells = track.cells.iter().product::<usize>();
        let last = &track.frames[23];
        assert_eq!(last.smoke.len(), cells);
        assert!(last.flame.iter().any(|f| *f > 64), "it burns");
        // Smoke in the upper half by the end.
        let [nx, ny, nz] = track.cells;
        let high = (nz / 2 * ny * nx..cells)
            .filter(|c| last.smoke[*c] > 10)
            .count();
        assert!(high > 0, "nothing rose");

        let uid = doc.object(domain).unwrap().uid;
        doc.physics_cache = Arc::new(cache);
        doc.animate(12.0);
        assert!(doc.physics_cache.gas_at(uid, 12.0).is_some());
        let shown = ModifierCache::new()
            .evaluated(&doc, domain, &EvalCtx::still())
            .unwrap();
        assert_eq!(shown.num_faces(), 0, "the box is not drawn");
    }

    #[test]
    fn a_turned_domain_keeps_its_liquid_in_its_own_box() {
        use crate::physics::{Fluid, FluidDomain, FluidFlow};
        let mut doc = Document::new();
        short(&mut doc, 24);
        let domain = add(
            &mut doc,
            "Domain",
            kreate_mesh::primitives::cube(2.0),
            DVec3::new(0.0, 0.0, 1.0),
        );
        // Turned an eighth about the up axis: its corners reach past where
        // a box along the world's axes round it would put its walls.
        doc.object_mut(domain).unwrap().transform.rotation =
            DQuat::from_rotation_z(std::f64::consts::FRAC_PI_4);
        let water = add(
            &mut doc,
            "Water",
            kreate_mesh::primitives::cube(0.8),
            DVec3::new(0.0, 0.0, 1.3),
        );
        doc.object_mut(domain).unwrap().physics.fluid = Some(Fluid::Domain(FluidDomain {
            resolution: 16,
            ..Default::default()
        }));
        doc.object_mut(water).unwrap().physics.fluid = Some(Fluid::Flow(FluidFlow::default()));
        let (cache, _) = bake(&doc);
        let last = &cache.fluid[0].frames[23];
        assert!(last.num_faces() > 0);
        // In the domain's own space, its box is -1..1: the water spread to
        // its walls and no further.
        let reach = last
            .positions()
            .iter()
            .map(|p| p.x.abs().max(p.y.abs()))
            .fold(0.0f32, f32::max);
        assert!(
            reach < 1.05,
            "the water went {reach} out, past the walls at 1"
        );
        assert!(reach > 0.8, "it spread to the walls: {reach}");
        let low = last
            .positions()
            .iter()
            .map(|p| p.z)
            .fold(f32::MAX, f32::min);
        assert!((low + 1.0).abs() < 0.1, "it lies on the floor: {low}");
    }
}
