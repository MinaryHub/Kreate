//! A robot in the document, given to the simulation and read back from it.
//!
//! What hangs together without a joint that moves between is one limb: a base
//! with its covers and its bolts. Its weight is what its description says, or
//! else what its closed meshes weigh for what they are made of; its shape is
//! its collision meshes, or else the ones that are seen.
//!
//! What comes back is written on the joints, not on the parts: a robot that has
//! been simulated is the same robot in another pose, so its sliders, its keys
//! and what is written from it are all still right.

use std::collections::{HashMap, HashSet};

use kreate_math::{DAffine3, DQuat, DTransform, DVec3};
use kreate_reflect::Uid;

use super::limbs::{Follow, Frame, Limb, Machine, Motors, Stand, Turn, Way};
use super::rigid::{Body, RigidWorld};
use super::{CollisionShape, RobotBody};
use crate::document::{Document, ObjectId};
use crate::modifier::{EvalCtx, ModifierCache};
use crate::robot::{Dof, Heft, Joint, JointKind, RobotPart};

/// One joint of a robot being simulated.
struct Jointed {
    object: ObjectId,
    uid: Uid,
    limb: usize,
    joint: Joint,
    /// The ways it slides, and how much longer a metre of each is in the world
    /// than where the joint is.
    slides: Vec<(Dof, f64)>,
    /// Where its keys, its bones or the user's hand have it.
    meant: DTransform,
    frames: Vec<DTransform>,
}

/// A robot being simulated.
pub(super) struct Robot {
    root: ObjectId,
    uid: Uid,
    /// Which of the world's machines it is.
    machine: usize,
    free: bool,
    /// Its root's own transform in its frame: how large it is.
    sized: DAffine3,
    meant: DTransform,
    frames: Vec<DTransform>,
    joints: Vec<Jointed>,
}

fn affine(f: &Frame) -> DAffine3 {
    DAffine3::from_rotation_translation(f.rot, f.pos)
}

/// The objects of every simulated robot in `scene`: they are the robots' to
/// move, whatever else they are said to be.
pub(super) fn parts(scene: &Document) -> HashSet<ObjectId> {
    let roots = roots(scene);
    scene
        .objects()
        .map(|(id, _)| id)
        .filter(|id| {
            roots
                .iter()
                .any(|(r, _)| r == id || scene.is_ancestor(*r, *id))
        })
        .collect()
}

fn roots(scene: &Document) -> Vec<(ObjectId, RobotBody)> {
    let all: Vec<(ObjectId, RobotBody)> = scene
        .objects()
        .filter_map(|(id, o)| Some((id, o.physics.robot?)))
        .filter(|(id, _)| scene.is_shown(*id))
        .collect();
    // One that is part of another goes with that.
    all.iter()
        .filter(|(id, _)| !all.iter().any(|(o, _)| scene.is_ancestor(*o, *id)))
        .copied()
        .collect()
}

fn way(joint: &Joint, index: usize, slides: bool, scale: f64) -> Way {
    let (lower, upper) = joint.limits(index);
    let scale = if slides { scale } else { 1.0 };
    let some = |v: f64| (v > 0.0 && v.is_finite()).then_some(v);
    Way {
        lower: lower.map(|v| v * scale),
        upper: upper.map(|v| v * scale),
        effort: some(joint.effort),
        speed: some(joint.velocity).map(|v| v * scale),
        damping: joint.damping.max(0.0),
        friction: joint.friction.max(0.0),
    }
}

/// Where `t` has a joint.
fn stand(j: &Jointed, t: &DTransform) -> Stand {
    let back = j.joint.rest.rotation.inverse();
    let slid = back * (t.translation - j.joint.rest.translation);
    let turn = (back * t.rotation).normalize();
    let mut out = Stand {
        ball: turn,
        angle: {
            let a = 2.0 * turn.z.atan2(turn.w);
            let tau = std::f64::consts::TAU;
            a - tau * (a / tau).round()
        },
        ..Stand::default()
    };
    for (k, (dof, scale)) in j.slides.iter().enumerate() {
        out.slides[k] = slid.dot(along(*dof)) * scale;
    }
    out
}

/// The transform that has it standing so.
fn placed(j: &Jointed, s: &Stand) -> DTransform {
    let rest = &j.joint.rest;
    let slid: DVec3 = j
        .slides
        .iter()
        .enumerate()
        .map(|(k, (dof, scale))| along(*dof) * (s.slides[k] / scale))
        .sum();
    let turn = match j.joint.kind {
        JointKind::Ball | JointKind::Floating => s.ball,
        JointKind::Prismatic => DQuat::IDENTITY,
        _ => DQuat::from_rotation_z(s.angle),
    };
    DTransform {
        translation: rest.translation + rest.rotation * slid,
        rotation: (rest.rotation * turn).normalize(),
        scale: rest.scale,
    }
}

fn along(dof: Dof) -> DVec3 {
    match dof {
        Dof::SlideX | Dof::TurnX => DVec3::X,
        Dof::SlideY | Dof::TurnY => DVec3::Y,
        Dof::SlideZ | Dof::TurnZ => DVec3::Z,
    }
}

/// Puts every simulated robot of `scene` in `world`, as it stands.
pub(super) fn gather(
    scene: &Document,
    eval: &mut ModifierCache,
    ctx: &EvalCtx,
    world: &mut RigidWorld,
) -> Vec<Robot> {
    roots(scene)
        .into_iter()
        .filter_map(|(root, settings)| Robot::new(scene, eval, ctx, world, root, &settings))
        .collect()
}

impl Robot {
    fn new(
        scene: &Document,
        eval: &mut ModifierCache,
        ctx: &EvalCtx,
        world: &mut RigidWorld,
        root: ObjectId,
        settings: &RobotBody,
    ) -> Option<Self> {
        let o = scene.object(root)?;
        let whole = scene.world_transform(root);
        let base = Frame::of(whole);
        let mut limbs = vec![Limb::new(None, Frame::IDENTITY)];
        let mut places = vec![base];
        if settings.free {
            limbs[0].slides = [DVec3::X, DVec3::Y, DVec3::Z]
                .map(|a| (a, Way::default()))
                .to_vec();
            limbs[0].turn = Turn::Every(Way::default());
        }
        let mut joints: Vec<Jointed> = Vec::new();
        // Which limb each object is part of, whose link's, and whether it is a
        // collision shape.
        let mut of: HashMap<ObjectId, (usize, ObjectId, bool)> = HashMap::new();
        of.insert(root, (0, root, false));
        let mut within = vec![root];
        for (id, _) in scene.hierarchy() {
            let Some(o) = scene.object(id).filter(|_| id != root) else {
                continue;
            };
            let Some((limb, link, collision)) = o.parent.and_then(|p| of.get(&p)).copied() else {
                continue;
            };
            let mut here = (limb, link, collision);
            match &o.robot {
                Some(RobotPart::Collision) => here.2 = true,
                Some(RobotPart::Link { .. }) => here.1 = id,
                Some(RobotPart::Joint(j)) if j.kind != JointKind::Fixed => {
                    let above = scene.above(id);
                    let kind = j.kind;
                    let dofs: Vec<Dof> = match kind {
                        JointKind::Floating => vec![Dof::SlideX, Dof::SlideY, Dof::SlideZ],
                        _ => kind.dofs().to_vec(),
                    };
                    let scale = |dof: Dof| {
                        let long = above.matrix3 * (j.rest.rotation * along(dof));
                        long.length().max(1e-9)
                    };
                    let index = |dof: Dof| dofs.iter().position(|d| *d == dof).unwrap_or(9);
                    let slides: Vec<(Dof, f64)> = dofs
                        .iter()
                        .filter(|d| d.slides())
                        .map(|d| (*d, scale(*d)))
                        .collect();
                    let rest = Frame::of(above * j.rest.to_affine());
                    let mut next = Limb::new(Some(limb), places[limb].inverse().then(&rest));
                    next.slides = slides
                        .iter()
                        .map(|(d, s)| (along(*d), way(j, index(*d), true, *s)))
                        .collect();
                    next.turn = match kind {
                        JointKind::Ball | JointKind::Floating => {
                            // Its limits are of its three angles in turn, which
                            // no one turn of it is.
                            let mut free = way(j, 9, false, 1.0);
                            (free.lower, free.upper) = (None, None);
                            Turn::Every(free)
                        }
                        _ if dofs.contains(&Dof::TurnZ) => {
                            Turn::About(way(j, index(Dof::TurnZ), false, 1.0))
                        }
                        _ => Turn::No,
                    };
                    next.motor = settings.motors && !j.loose && kind != JointKind::Floating;
                    places.push(Frame::of(scene.world_transform(id)));
                    here = (limbs.len(), id, false);
                    joints.push(Jointed {
                        object: id,
                        uid: o.uid,
                        limb: limbs.len(),
                        joint: j.clone(),
                        slides,
                        meant: o.transform,
                        frames: vec![o.transform],
                    });
                    limbs.push(next);
                }
                _ => {}
            }
            of.insert(id, here);
            within.push(id);
        }
        // The joints that follow others.
        for j in &joints {
            let Some(m) = j.joint.mimic.as_ref().filter(|_| j.joint.kind.moves()) else {
                continue;
            };
            let named = |k: &&Jointed| {
                k.joint.kind.moves()
                    && k.limb != j.limb
                    && scene.object(k.object).is_some_and(|o| o.name == m.joint)
            };
            if let Some(lead) = joints.iter().find(named) {
                let own = j.slides.first().map_or(1.0, |(_, s)| *s);
                let theirs = lead.slides.first().map_or(1.0, |(_, s)| *s);
                limbs[j.limb].follow = Some(Follow {
                    limb: lead.limb,
                    multiplier: m.multiplier * own / theirs,
                    offset: m.offset * own,
                });
            }
        }

        // What each weighs, and its shape.
        let said = |link: ObjectId| match &scene.object(link)?.robot {
            Some(RobotPart::Link { inertial }) => inertial.as_ref(),
            _ => None,
        };
        let has_collision: HashSet<ObjectId> = within
            .iter()
            .filter(|id| scene.object(**id).is_some_and(|o| o.mesh().is_some()))
            .filter_map(|id| of.get(id))
            .filter(|(_, _, collision)| *collision)
            .map(|(_, link, _)| *link)
            .collect();
        let mut hefts: Vec<Vec<Heft>> = vec![Vec::new(); limbs.len()];
        let mut shapes: Vec<(usize, Body)> = Vec::new();
        for &id in &within {
            let (limb, link, collision) = of[&id];
            let Some(o) = scene.object(id) else { continue };
            let into = affine(&places[limb].inverse()) * scene.world_transform(id);
            if let Some(inertial) = said(id).filter(|i| i.mass > 0.0) {
                hefts[limb].push(Heft::said(inertial, into));
            }
            if o.mesh().is_none() || !(collision || scene.is_shown(id)) {
                continue;
            }
            let Some(mesh) = eval.evaluated_base(scene, id, ctx) else {
                continue;
            };
            if mesh.positions().is_empty() {
                continue;
            }
            let rigid = o.physics.rigid;
            if !collision && said(link).is_none_or(|i| i.mass <= 0.0) {
                let mut heft = Heft::of(&mesh, scene.density_of(id), into);
                if let Some(r) = rigid {
                    heft = heft.weighing(r.mass);
                }
                hefts[limb].push(heft);
            }
            if !collision && has_collision.contains(&link) {
                continue;
            }
            let w = scene.world_transform(id);
            let points: Vec<DVec3> = mesh
                .positions()
                .iter()
                .map(|p| w.transform_point3(p.as_dvec3()))
                .collect();
            for p in &points {
                limbs[limb].reach = limbs[limb].reach.max(p.distance(places[limb].pos));
            }
            let shape = rigid.map_or(CollisionShape::ConvexHull, |r| r.shape);
            let mut body = Body::shaped(shape, &points, Frame::of(w).rot, 1.0);
            body.friction = rigid.map_or(settings.friction, |r| r.friction);
            body.bounciness = rigid.map_or(0.0, |r| r.bounciness);
            shapes.push((limb, body));
        }
        for (limb, hefts) in limbs.iter_mut().zip(&hefts) {
            if let Some(h) = Heft::joined(hefts) {
                (limb.mass, limb.centre, limb.inertia) = (h.mass, h.centre, h.inertia);
            }
        }

        let mut stands = vec![Stand::default(); limbs.len()];
        for j in &joints {
            let mut s = stand(j, &j.meant);
            // A turn past half way round reads as the other way about: the one
            // of the two its limits allow.
            if let Turn::About(way) = &limbs[j.limb].turn {
                let tau = std::f64::consts::TAU;
                let (lo, hi) = (way.lower.unwrap_or(f64::MIN), way.upper.unwrap_or(f64::MAX));
                if s.angle < lo - 1e-6 && s.angle + tau <= hi + 1e-6 {
                    s.angle += tau;
                } else if s.angle > hi + 1e-6 && s.angle - tau >= lo - 1e-6 {
                    s.angle -= tau;
                }
            }
            stands[j.limb] = s;
        }
        let motors = Motors {
            stiffness: settings.stiffness,
        };
        let machine = Machine::new(limbs, stands, base, motors);
        world.add_machine(machine, shapes, settings.self_collision);
        Some(Self {
            root,
            uid: o.uid,
            machine: world.machines.len() - 1,
            free: settings.free,
            sized: affine(&base).inverse() * whole,
            meant: o.transform,
            frames: vec![o.transform],
            joints,
        })
    }

    /// Before the frame's keys are read: the joints back where they are meant
    /// to be, not where the simulation last had them, so that one with no keys
    /// is still meant to be where it was.
    pub(super) fn before_keys(&self, scene: &mut Document) {
        for j in &self.joints {
            if let Some(o) = scene.object_untouched_mut(j.object) {
                o.transform = j.meant;
            }
        }
        if let Some(o) = scene.object_untouched_mut(self.root).filter(|_| self.free) {
            o.transform = self.meant;
        }
    }

    /// After them: what they say, for the motors to go to.
    pub(super) fn after_keys(&mut self, scene: &Document, world: &mut RigidWorld, dt: f64) {
        let machine = &mut world.machines[self.machine];
        let mut aims = vec![Stand::default(); machine.len()];
        for j in &mut self.joints {
            if let Some(o) = scene.object(j.object) {
                j.meant = o.transform;
            }
            aims[j.limb] = stand(j, &j.meant);
        }
        let base = match self.free {
            true => {
                if let Some(o) = scene.object(self.root) {
                    self.meant = o.transform;
                }
                machine.base()
            }
            false => Frame::of(scene.world_transform(self.root)),
        };
        machine.aim(&aims, base, dt);
    }

    /// Puts it where the simulation has it, and keeps that as a frame.
    pub(super) fn write(&mut self, scene: &mut Document, world: &mut RigidWorld) {
        let machine = &mut world.machines[self.machine];
        machine.arrive();
        let local = match self.free {
            true => {
                let now = affine(&machine.place(0)) * self.sized;
                super::bake::local_for(scene, self.root, now)
            }
            false => scene
                .object(self.root)
                .map_or(DTransform::IDENTITY, |o| o.transform),
        };
        if let Some(o) = scene.object_untouched_mut(self.root) {
            o.transform = local;
        }
        self.frames.push(local);
        for j in &mut self.joints {
            let t = placed(j, &machine.stand(j.limb));
            if let Some(o) = scene.object_untouched_mut(j.object) {
                o.transform = t;
            }
            j.frames.push(t);
        }
    }

    /// What it did, object by object: its joints, and its root if that moved.
    pub(super) fn tracks(self) -> Vec<super::RigidTrack> {
        let root = self.free.then_some((self.uid, self.frames));
        let joints = self.joints.into_iter().map(|j| (j.uid, j.frames));
        root.into_iter()
            .chain(joints)
            .map(|(object, frames)| super::RigidTrack { object, frames })
            .collect()
    }
}

#[cfg(test)]
mod tests;
