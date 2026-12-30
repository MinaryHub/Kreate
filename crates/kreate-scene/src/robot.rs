//! What an object is to a robot: a link, a joint, or a link's collision
//! shape — as a robot description (URDF) says them, kept so a robot can be
//! posed within its limits and written back out.
//!
//! # A joint is an empty that turns about its own Z
//!
//! A joint's object sits where the joint's origin is, turned so that the
//! joint's axis is its local Z, and its child link sits under it. Its
//! position — an angle for a revolute or continuous joint, a distance for a
//! prismatic one — is a turn about, or a slide along, that Z from its
//! [`Joint::rest`]. [`Joint::place`] is the one place that says how, and
//! [`Joint::position_of`] reads one back from a transform the user moved by
//! hand.

use std::collections::HashMap;

use kreate_math::{DAffine3, DMat3, DQuat, DTransform, DVec3};
use kreate_reflect::Uid;

use crate::armature::{
    self, Armature, Bone, BoneConstraint, ConstraintKind, IkConstraint, PoseBone,
};
use crate::document::{Object, ObjectData, ObjectId};
use crate::Document;

/// How a joint moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JointKind {
    #[default]
    Fixed,
    /// Turns, between its limits.
    Revolute,
    /// Turns, without limits.
    Continuous,
    /// Slides, between its limits.
    Prismatic,
    /// Moves every way: placed by hand.
    Floating,
    /// Slides in its plane, its X and Y, and turns about its Z.
    Planar,
    /// Turns about its Z and slides along it: a shaft in a bore. Fusion's
    /// Cylindrical.
    Cylindrical,
    /// Turns about its Z and slides along its X: a pin in a slot. Fusion's
    /// Pin-Slot.
    PinSlot,
    /// Turns every way about its origin: a ball in a socket. Fusion's Ball.
    Ball,
}

/// One way a joint can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dof {
    /// A turn about the joint's own axis, in radians.
    TurnZ,
    /// A turn about its X, then its Y — the ball's other two.
    TurnX,
    TurnY,
    /// A slide along its Z, X or Y, in metres.
    SlideZ,
    SlideX,
    SlideY,
}

impl Dof {
    /// Whether it is a distance rather than an angle.
    pub fn slides(self) -> bool {
        matches!(self, Dof::SlideZ | Dof::SlideX | Dof::SlideY)
    }
}

impl JointKind {
    pub const ALL: [Self; 9] = [
        Self::Fixed,
        Self::Revolute,
        Self::Continuous,
        Self::Prismatic,
        Self::Floating,
        Self::Planar,
        Self::Cylindrical,
        Self::PinSlot,
        Self::Ball,
    ];

    /// URDF's name for it.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Revolute => "revolute",
            Self::Continuous => "continuous",
            Self::Prismatic => "prismatic",
            Self::Floating => "floating",
            Self::Planar => "planar",
            Self::Cylindrical => "cylindrical",
            Self::PinSlot => "pin_slot",
            Self::Ball => "ball",
        }
    }

    /// The ways it moves, in the order its positions are given: the
    /// first is the one its limits hold.
    pub fn dofs(self) -> &'static [Dof] {
        match self {
            Self::Fixed | Self::Floating => &[],
            Self::Revolute | Self::Continuous => &[Dof::TurnZ],
            Self::Prismatic => &[Dof::SlideZ],
            Self::Cylindrical => &[Dof::TurnZ, Dof::SlideZ],
            Self::PinSlot => &[Dof::TurnZ, Dof::SlideX],
            Self::Planar => &[Dof::SlideX, Dof::SlideY, Dof::TurnZ],
            Self::Ball => &[Dof::TurnZ, Dof::TurnX, Dof::TurnY],
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.tag() == tag)
    }

    /// Whether it has one position to set: a turn or a slide.
    pub fn moves(self) -> bool {
        matches!(self, Self::Revolute | Self::Continuous | Self::Prismatic)
    }

    /// Whether its position is a distance rather than an angle.
    pub fn slides(self) -> bool {
        self == Self::Prismatic
    }

    /// Whether its limits hold it.
    pub fn limited(self) -> bool {
        matches!(self, Self::Revolute | Self::Prismatic)
    }
}

/// Another joint this one follows: `position = multiplier · theirs + offset`.
#[derive(Clone, Debug, PartialEq)]
pub struct Mimic {
    /// The joint followed, by its object's name.
    pub joint: String,
    pub multiplier: f64,
    pub offset: f64,
}

/// A joint between two links.
#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    pub kind: JointKind,
    /// Where the joint's object sits at position zero, in its parent's
    /// space: the joint's origin, turned so its axis is local Z.
    pub rest: DTransform,
    /// Radians or metres.
    pub lower: f64,
    pub upper: f64,
    /// What the description says it can push and how fast, nought for not
    /// said: what its motor does when the robot is simulated.
    pub effort: f64,
    pub velocity: f64,
    pub mimic: Option<Mimic>,
    /// The second way it moves held between these — a cylindrical joint's
    /// slide, a pin-slot's — when the lower is under the upper; free
    /// otherwise.
    pub lower2: f64,
    pub upper2: f64,
    /// What it moves is stopped by the parts it would go into, as Fusion's
    /// contact sets stop it: a slider or a drag goes as far as touching.
    pub contact: bool,
    /// URDF `<dynamics damping="..." friction="..."/>` parameters.
    pub damping: f64,
    pub friction: f64,
    /// No motor holds it when the robot is simulated: a castor, a chain, a
    /// door left to swing.
    pub loose: bool,
}

impl Default for Joint {
    fn default() -> Self {
        Self {
            kind: JointKind::Fixed,
            rest: DTransform::IDENTITY,
            lower: 0.0,
            upper: 0.0,
            effort: 0.0,
            velocity: 0.0,
            mimic: None,
            lower2: 0.0,
            upper2: 0.0,
            contact: false,
            damping: 0.0,
            friction: 0.0,
            loose: false,
        }
    }
}

impl Joint {
    /// `position` held to the limits, for a joint that has them.
    pub fn clamp(&self, position: f64) -> f64 {
        if self.kind.limited() && self.lower <= self.upper {
            position.clamp(self.lower, self.upper)
        } else {
            position
        }
    }

    /// Position `index` of its ways of moving held to its limits: the
    /// first by the joint's own, the second by `lower2`/`upper2`, a
    /// turn of a joint that turns all the way round not at all.
    pub fn clamp_at(&self, index: usize, position: f64) -> f64 {
        match self.limits(index) {
            (Some(lower), Some(upper)) => position.clamp(lower, upper),
            _ => position,
        }
    }

    /// What position `index` of its ways of moving is held between, if it is.
    pub fn limits(&self, index: usize) -> (Option<f64>, Option<f64>) {
        match index {
            0 if matches!(
                self.kind,
                JointKind::Revolute
                    | JointKind::Prismatic
                    | JointKind::Cylindrical
                    | JointKind::PinSlot
            ) && self.lower <= self.upper
                && (self.lower != 0.0 || self.upper != 0.0) =>
            {
                (Some(self.lower), Some(self.upper))
            }
            1 if self.lower2 < self.upper2 => (Some(self.lower2), Some(self.upper2)),
            _ => (None, None),
        }
    }

    /// The joint's object's transform with its ways of moving at
    /// `positions`, in [`JointKind::dofs`]'s order; one missing is nought.
    pub fn place_all(&self, positions: &[f64]) -> DTransform {
        let at = |i: usize| positions.get(i).copied().unwrap_or(0.0);
        let mut slide = DVec3::ZERO;
        let mut turn = DQuat::IDENTITY;
        let (mut tx, mut ty, mut tz) = (0.0, 0.0, 0.0);
        for (i, dof) in self.kind.dofs().iter().enumerate() {
            match dof {
                Dof::SlideX => slide.x = at(i),
                Dof::SlideY => slide.y = at(i),
                Dof::SlideZ => slide.z = at(i),
                Dof::TurnX => tx = at(i),
                Dof::TurnY => ty = at(i),
                Dof::TurnZ => tz = at(i),
            }
        }
        if tx != 0.0 || ty != 0.0 {
            turn = DQuat::from_euler(kreate_math::glam::EulerRot::ZXY, tz, tx, ty);
        } else if tz != 0.0 {
            turn = DQuat::from_rotation_z(tz);
        }
        let mut t = self.rest;
        t.translation = self.rest.translation + self.rest.rotation * slide;
        t.rotation = (self.rest.rotation * turn).normalize();
        t
    }

    /// Every position a transform puts the joint at, in
    /// [`JointKind::dofs`]'s order: the inverse of [`Joint::place_all`].
    pub fn positions_of(&self, t: &DTransform) -> Vec<f64> {
        let local = self.rest.rotation.inverse() * (t.translation - self.rest.translation);
        let turn = (self.rest.rotation.inverse() * t.rotation).normalize();
        let (tz, tx, ty) = turn.to_euler(kreate_math::glam::EulerRot::ZXY);
        let pi = std::f64::consts::PI;
        let wrap = |a: f64| (a + pi).rem_euclid(2.0 * pi) - pi;
        self.kind
            .dofs()
            .iter()
            .map(|dof| match dof {
                Dof::SlideX => local.x,
                Dof::SlideY => local.y,
                Dof::SlideZ => local.z,
                Dof::TurnX => tx,
                Dof::TurnY => ty,
                // The twist about Z alone, as the one-way joints read it.
                Dof::TurnZ if self.kind != JointKind::Ball => wrap(2.0 * turn.z.atan2(turn.w)),
                Dof::TurnZ => wrap(tz),
            })
            .collect()
    }

    /// The joint's object's transform at `position`.
    pub fn place(&self, position: f64) -> DTransform {
        let mut t = self.rest;
        match self.kind {
            JointKind::Revolute | JointKind::Continuous => {
                t.rotation = (self.rest.rotation * DQuat::from_rotation_z(position)).normalize();
            }
            JointKind::Prismatic => {
                t.translation = self.rest.translation + self.rest.rotation * (DVec3::Z * position);
            }
            _ => {}
        }
        t
    }

    /// The position a transform puts the joint at: the turn about the rest's
    /// Z (or the slide along it) that brings the rest there.
    pub fn position_of(&self, t: &DTransform) -> f64 {
        match self.kind {
            JointKind::Revolute | JointKind::Continuous => {
                let turn = self.rest.rotation.inverse() * t.rotation;
                // The twist about Z: the turn's Z part, as an angle.
                let (z, w) = (turn.z, turn.w);
                let angle = 2.0 * z.atan2(w);
                // Into (-π, π]: a turn and its negative quaternion agree.
                let pi = std::f64::consts::PI;
                (angle + pi).rem_euclid(2.0 * pi) - pi
            }
            JointKind::Prismatic => {
                (self.rest.rotation.inverse() * (t.translation - self.rest.translation)).z
            }
            _ => 0.0,
        }
    }
}

/// A link's mass, where its centre is and how it resists turning — kept to
/// be written back.
#[derive(Clone, Debug, PartialEq)]
pub struct Inertial {
    /// The centre of mass and the inertia's axes, in the link's space.
    pub origin: DTransform,
    /// Kilograms.
    pub mass: f64,
    /// ixx, ixy, ixz, iyy, iyz, izz.
    pub inertia: [f64; 6],
}

/// What a part weighs, where its middle is and how it resists turning, in
/// some frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heft {
    /// Kilograms.
    pub mass: f64,
    pub centre: DVec3,
    /// About the centre.
    pub inertia: DMat3,
    /// Whether it was measured or said, rather than guessed of a mesh that
    /// holds no volume.
    pub sure: bool,
}

impl Heft {
    /// As a description says it, its link placed by `into`.
    pub fn said(i: &Inertial, into: DAffine3) -> Self {
        let (_, turn, _) = into.to_scale_rotation_translation();
        let turn = DMat3::from_quat((turn * i.origin.rotation).normalize());
        let [xx, xy, xz, yy, yz, zz] = i.inertia;
        let own = DMat3::from_cols(
            DVec3::new(xx, xy, xz),
            DVec3::new(xy, yy, yz),
            DVec3::new(xz, yz, zz),
        );
        Self {
            mass: i.mass,
            centre: into.transform_point3(i.origin.translation),
            inertia: turn * own * turn.transpose(),
            sure: true,
        }
    }

    /// Of a solid of this shape and density, kilograms a cubic metre, placed
    /// by `into`. An open mesh has no inside to weigh: it is taken for half of
    /// the box round it.
    pub fn of(mesh: &kreate_mesh::MeshData, density: f64, into: DAffine3) -> Self {
        let m = kreate_mesh::measure::mass_properties(mesh, |p| into.transform_point3(p));
        // A mirrored part is wound inside out and measures a volume below
        // nothing: it weighs what it weighs all the same.
        let volume = m.volume.abs();
        if m.closed && volume > 0.0 {
            let [xx, yy, zz, xy, xz, yz] = m.inertia;
            return Self {
                mass: volume * density,
                centre: m.centroid,
                inertia: DMat3::from_cols(
                    DVec3::new(xx, xy, xz),
                    DVec3::new(xy, yy, yz),
                    DVec3::new(xz, yz, zz),
                ) * density,
                sure: true,
            };
        }
        let b = mesh.bounds();
        let (lo, hi) = match b.is_empty() {
            true => (DVec3::ZERO, DVec3::ZERO),
            false => (b.min.as_dvec3(), b.max.as_dvec3()),
        };
        let (scale, turn, _) = into.to_scale_rotation_translation();
        let size = ((hi - lo) * scale.abs()).max(DVec3::splat(1e-3));
        let mass = 0.5 * density * size.x * size.y * size.z;
        let s = size * size;
        let own = DVec3::new(s.y + s.z, s.x + s.z, s.x + s.y) * (mass / 12.0);
        let turn = DMat3::from_quat(turn);
        Self {
            mass,
            centre: into.transform_point3((lo + hi) * 0.5),
            inertia: turn * DMat3::from_diagonal(own) * turn.transpose(),
            sure: false,
        }
    }

    /// The same shape weighing `mass`.
    pub fn weighing(self, mass: f64) -> Self {
        let by = if self.mass > 0.0 {
            mass / self.mass
        } else {
            0.0
        };
        Self {
            mass,
            inertia: self.inertia * by,
            ..self
        }
    }

    /// Several, as one: each one's inertia moved to the middle of them all.
    /// `None` when they weigh nothing.
    pub fn joined(parts: &[Heft]) -> Option<Heft> {
        let mass: f64 = parts.iter().map(|p| p.mass).sum();
        if !(mass > 0.0 && mass.is_finite()) {
            return None;
        }
        let centre = parts.iter().map(|p| p.centre * p.mass).sum::<DVec3>() / mass;
        let inertia = parts.iter().fold(DMat3::ZERO, |sum, p| {
            let r = p.centre - centre;
            let along = DMat3::from_cols(r * r.x, r * r.y, r * r.z);
            let off = DMat3::from_diagonal(DVec3::splat(r.length_squared())) - along;
            sum + p.inertia + off * p.mass
        });
        Some(Heft {
            mass,
            centre,
            inertia,
            sure: parts.iter().all(|p| p.sure),
        })
    }
}

/// What an object is to a robot.
#[derive(Clone, Debug, PartialEq)]
pub enum RobotPart {
    /// A link: the frame its visuals and its child joints hang from.
    Link {
        inertial: Option<Inertial>,
    },
    Joint(Joint),
    /// A link's collision shape: a mesh, hidden, kept to be written back.
    Collision,
    /// An armature that poses the robot: a bone for each joint that moves,
    /// whose turn (or slide) is the joint's position. See
    /// [`Document::rig_robot`].
    Rig {
        joints: Vec<RigJoint>,
    },
}

/// One joint as a rig's pose puts it.
#[derive(Clone, Debug, PartialEq)]
pub struct RigReading {
    /// The joint's object.
    pub joint: ObjectId,
    /// Its bone.
    pub bone: String,
    pub kind: JointKind,
    /// Whether it mimics another joint rather than following its own bone.
    pub mimic: bool,
    /// Radians or metres, within its limits.
    pub position: f64,
    /// The joint's object's transform at that position.
    pub placed: DTransform,
}

/// One joint a rig's bone moves.
#[derive(Clone, Debug, PartialEq)]
pub struct RigJoint {
    /// The bone, by name, as a pose names it.
    pub bone: String,
    /// The joint's object, by identity: its name can change.
    pub joint: Uid,
}

/// A bone's own transform for a joint at `position`: a turn about the bone's
/// Z, or a slide along it. The rig's bones stand with Z along the joint's
/// axis, so this is the joint's own motion.
fn bone_motion(kind: JointKind, position: f64) -> DTransform {
    match kind {
        JointKind::Prismatic => DTransform {
            translation: DVec3::Z * position,
            ..DTransform::IDENTITY
        },
        _ => DTransform {
            rotation: DQuat::from_rotation_z(position),
            ..DTransform::IDENTITY
        },
    }
}

impl Document {
    /// The robot's root link at or above `id`: the topmost link on the way
    /// up.
    pub fn robot_root(&self, id: ObjectId) -> Option<ObjectId> {
        let mut at = Some(id);
        let mut root = None;
        for _ in 0..=self.object_count() {
            let Some(i) = at else { break };
            let o = self.object(i)?;
            if matches!(o.robot, Some(RobotPart::Link { .. })) {
                root = Some(i);
            }
            at = o.parent;
        }
        root
    }

    /// The part everything `id` is joined to hangs from, a robot's or any
    /// assembly's: the highest object at or above it with a joint right under
    /// it. `None` when there is no joint about it.
    pub fn machine_root(&self, id: ObjectId) -> Option<ObjectId> {
        let bears: std::collections::HashSet<ObjectId> = self
            .objects()
            .filter(|(_, o)| matches!(o.robot, Some(RobotPart::Joint(_))))
            .filter_map(|(_, o)| o.parent)
            .collect();
        let mut at = Some(id);
        let mut root = None;
        for _ in 0..=self.object_count() {
            let Some(i) = at else { break };
            if bears.contains(&i) {
                root = Some(i);
            }
            at = self.object(i)?.parent;
        }
        root
    }

    /// Where `id` stands with every joint of its robot at rest, in world
    /// space: the robot as its description draws it.
    pub fn robot_rest_world(&self, id: ObjectId) -> DAffine3 {
        let mut chain = Vec::new();
        let mut at = Some(id);
        while let Some(i) = at {
            if chain.len() > self.object_count() {
                break;
            }
            chain.push(i);
            at = self.object(i).and_then(|o| o.parent);
        }
        let mut world = DAffine3::IDENTITY;
        for i in chain.into_iter().rev() {
            let Some(o) = self.object(i) else { continue };
            let local = match &o.robot {
                Some(RobotPart::Joint(j)) => j.rest,
                _ => o.transform,
            };
            world = match o.parent {
                Some(_) => world * o.parent_inverse * local.to_affine(),
                None => local.to_affine(),
            };
        }
        world
    }

    /// The armature posing the robot `id` is part of, if it has one.
    pub fn robot_rig(&self, id: ObjectId) -> Option<ObjectId> {
        let root = self.robot_root(id)?;
        self.objects()
            .find(|(_, o)| o.parent == Some(root) && matches!(o.robot, Some(RobotPart::Rig { .. })))
            .map(|(i, _)| i)
    }

    /// Makes an armature that poses the robot `id` belongs to: a bone at each
    /// joint that moves, its head on the joint, its Z along the joint's axis,
    /// parented as the joints are; a fixed joint is no bone, its links riding
    /// on the bone above. The joints' limits become the bones' Limit Rotation
    /// (and, for a slider, Limit Location) constraints; each arm's last bone
    /// gets an IK target and an IK constraint, off until it is wanted. The
    /// bones start where the joints stand now, and from then on the bones
    /// are what the joints follow — see [`Document::sync_robot_rigs`].
    ///
    /// The robot's own objects are left where they are, linked as before:
    /// links under joints under links, which is what a URDF is written from.
    /// The armature hangs from the root link, so moving the robot moves it.
    pub fn rig_robot(&mut self, id: ObjectId) -> Result<ObjectId, String> {
        let root = self.robot_root(id).ok_or("not part of a robot")?;
        if self.robot_rig(root).is_some() {
            return Err("the robot already has an armature".into());
        }
        let root_world = self.world_transform(root);
        let to_root = root_world.inverse();

        // The joints that move, parents first, each with the nearest one above.
        struct Found {
            name: String,
            uid: Uid,
            joint: Joint,
            frame: DAffine3,
            parent: Option<usize>,
            position: f64,
        }
        let mut found: Vec<Found> = Vec::new();
        let mut index_of: HashMap<ObjectId, usize> = HashMap::new();
        for (oid, _) in self.hierarchy() {
            if oid == root || !self.is_ancestor(root, oid) {
                continue;
            }
            let Some(o) = self.object(oid) else { continue };
            let Some(RobotPart::Joint(j)) = &o.robot else {
                continue;
            };
            if !j.kind.moves() {
                continue;
            }
            let mut parent = None;
            let mut up = o.parent;
            while let Some(u) = up.filter(|u| *u != root) {
                if let Some(k) = index_of.get(&u) {
                    parent = Some(*k);
                    break;
                }
                up = self.object(u).and_then(|x| x.parent);
            }
            index_of.insert(oid, found.len());
            found.push(Found {
                name: o.name.clone(),
                uid: o.uid,
                joint: j.clone(),
                frame: to_root * self.robot_rest_world(oid),
                parent,
                position: j.clamp(j.position_of(&o.transform)),
            });
        }
        if found.is_empty() {
            return Err("the robot has no joints that move".into());
        }

        // Each joint's parts at rest, in the root's space: where a bone with
        // no joint below it points.
        let mut part_lo = vec![DVec3::splat(f64::MAX); found.len()];
        let mut part_hi = vec![DVec3::splat(f64::MIN); found.len()];
        let (mut all_lo, mut all_hi) = (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN));
        for (oid, o) in self.objects() {
            let Some(mesh) = o.mesh().and_then(|m| self.mesh(m)) else {
                continue;
            };
            if !o.visible || !self.is_ancestor(root, oid) {
                continue;
            }
            let b = mesh.bounds();
            if b.is_empty() {
                continue;
            }
            let at = to_root * self.robot_rest_world(oid);
            let mut owner = None;
            let mut up = Some(oid);
            while let Some(u) = up {
                if let Some(k) = index_of.get(&u) {
                    owner = Some(*k);
                    break;
                }
                up = self.object(u).and_then(|x| x.parent);
            }
            for corner in 0..8 {
                let c = DVec3::new(
                    if corner & 1 == 0 { b.min.x } else { b.max.x } as f64,
                    if corner & 2 == 0 { b.min.y } else { b.max.y } as f64,
                    if corner & 4 == 0 { b.min.z } else { b.max.z } as f64,
                );
                let p = at.transform_point3(c);
                all_lo = all_lo.min(p);
                all_hi = all_hi.max(p);
                if let Some(k) = owner {
                    part_lo[k] = part_lo[k].min(p);
                    part_hi[k] = part_hi[k].max(p);
                }
            }
        }
        let size = if all_hi.x >= all_lo.x {
            (all_hi - all_lo).length().max(1e-3)
        } else {
            1.0
        };

        let mut rig = Armature::new(format!(
            "{} Rig",
            self.object(root)
                .map(|o| o.name.as_str())
                .unwrap_or("Robot")
        ));
        rig.bones.clear();
        rig.in_front = true;
        for (k, f) in found.iter().enumerate() {
            let head = f.frame.translation;
            let axis = f.frame.matrix3.mul_vec3(DVec3::Z).normalize_or_zero();
            let flat = |v: DVec3| v - axis * v.dot(axis);
            // Towards the farthest joint below, seen across the axis; for the
            // last joint of an arm, towards its parts.
            let toward = found
                .iter()
                .filter(|c| c.parent == Some(k))
                .map(|c| c.frame.translation)
                .max_by(|a, b| {
                    flat(*a - head)
                        .length_squared()
                        .total_cmp(&flat(*b - head).length_squared())
                })
                .or_else(|| {
                    (part_hi[k].x >= part_lo[k].x).then(|| (part_lo[k] + part_hi[k]) * 0.5)
                });
            let (dir, length) = match toward {
                Some(p) if flat(p - head).length() > size * 1e-3 => (
                    flat(p - head).normalize(),
                    (p - head).length().max(size * 0.02),
                ),
                _ => (
                    flat(f.frame.matrix3.mul_vec3(DVec3::Y))
                        .try_normalize()
                        .unwrap_or_else(|| axis.any_orthonormal_vector()),
                    size * 0.05,
                ),
            };
            // The roll that makes the bone's Z the joint's axis.
            let want = DQuat::from_mat3(&DMat3::from_cols(dir.cross(axis), dir, axis)).normalize();
            let align = if dir.dot(DVec3::Y) < -1.0 + 1e-12 {
                DQuat::from_rotation_z(std::f64::consts::PI)
            } else {
                DQuat::from_rotation_arc(DVec3::Y, dir)
            };
            let rem = align.inverse() * want;
            let roll = 2.0 * rem.y.atan2(rem.w);
            rig.add_bone(Bone {
                name: f.name.clone(),
                parent: f.parent,
                head,
                tail: head + dir * length,
                roll,
                ..Bone::default()
            });
        }

        // The pose the robot stands in now, and the joints' limits.
        let mut pose = armature::Pose::default();
        for f in &found {
            pose.bones.push(PoseBone {
                name: f.name.clone(),
                transform: bone_motion(f.joint.kind, f.position),
                selected: false,
                euler: None,
            });
            let held = DVec3::ZERO;
            let limit = |min: DVec3, max: DVec3| ConstraintKind::LimitRotation { min, max };
            let mut add = |kind| {
                pose.constraints.push(BoneConstraint {
                    bone: f.name.clone(),
                    kind,
                    target: String::new(),
                    target_object: None,
                    influence: 1.0,
                    enabled: true,
                })
            };
            match f.joint.kind {
                JointKind::Revolute => add(limit(
                    DVec3::new(0.0, 0.0, f.joint.lower.min(f.joint.upper)),
                    DVec3::new(0.0, 0.0, f.joint.upper.max(f.joint.lower)),
                )),
                JointKind::Continuous => {
                    let pi = std::f64::consts::PI;
                    add(limit(DVec3::new(0.0, 0.0, -pi), DVec3::new(0.0, 0.0, pi)))
                }
                JointKind::Prismatic => {
                    add(limit(held, held));
                    add(ConstraintKind::LimitLocation {
                        min: DVec3::new(0.0, 0.0, f.joint.lower.min(f.joint.upper)),
                        max: DVec3::new(0.0, 0.0, f.joint.upper.max(f.joint.lower)),
                    });
                }
                _ => {}
            }
        }

        // An IK target at the end of each arm. The arm ends at a joint that
        // turns with none below it that does — a wrist, whatever gripper
        // slides on it — and the arm is the run up from there to a branch.
        // Its effector is a bone of its own, held fixed on the wrist and
        // reaching to the middle of what the wrist carries: a bone's own
        // length has to lie across its joint's axis, and a wrist's hand lies
        // along it. The IK is off: the bones turn by hand until it is on.
        let turns = |k: usize| {
            matches!(
                found[k].joint.kind,
                JointKind::Revolute | JointKind::Continuous
            ) && found[k].joint.mimic.is_none()
        };
        let descends = |d: usize, a: usize| {
            let mut at = Some(d);
            for _ in 0..=found.len() {
                match at {
                    Some(x) if x == a => return true,
                    Some(x) => at = found[x].parent,
                    None => return false,
                }
            }
            false
        };
        let carries_turn = |k: usize| (0..found.len()).any(|d| descends(d, k) && turns(d));
        let branches = |p: usize| {
            (0..found.len())
                .filter(|c| found[*c].parent == Some(p) && carries_turn(*c))
                .count()
        };
        let posed = armature::posed(&rig, &pose);
        let mut arms = Vec::new();
        for e in 0..found.len() {
            if !turns(e) || (0..found.len()).any(|d| d != e && descends(d, e) && turns(d)) {
                continue;
            }
            let mut chain = 1u32;
            let mut at = e;
            while let Some(p) = found[at].parent {
                if branches(p) > 1 {
                    break;
                }
                chain += 1;
                at = p;
            }
            if chain < 2 {
                continue;
            }
            let (mut lo, mut hi) = (DVec3::splat(f64::MAX), DVec3::splat(f64::MIN));
            for d in (0..found.len()).filter(|d| descends(*d, e)) {
                lo = lo.min(part_lo[d]);
                hi = hi.max(part_hi[d]);
            }
            let head = found[e].frame.translation;
            let axis = found[e]
                .frame
                .matrix3
                .mul_vec3(DVec3::Z)
                .normalize_or_zero();
            let point = Some((lo + hi) * 0.5)
                .filter(|p| hi.x >= lo.x && p.distance(head) > size * 1e-3)
                .unwrap_or(head + axis * size * 0.05);
            arms.push((e, chain, head, point));
        }
        for (e, chain, head, point) in arms {
            let end = found[e].name.clone();
            let tip = rig.unique_name(&format!("{end} tip"));
            rig.add_bone(Bone {
                name: tip.clone(),
                parent: Some(e),
                head,
                tail: point,
                ..Bone::default()
            });
            pose.constraints.push(BoneConstraint {
                bone: tip.clone(),
                kind: ConstraintKind::LimitRotation {
                    min: DVec3::ZERO,
                    max: DVec3::ZERO,
                },
                target: String::new(),
                target_object: None,
                influence: 1.0,
                enabled: true,
            });
            // The target where the tip is now, the robot as it stands.
            let at = (posed[e] * rig.bones[e].rest().inverse()).transform_point3(point);
            let target = rig.unique_name(&format!("{end} IK"));
            rig.add_bone(Bone {
                name: target.clone(),
                parent: None,
                head: at,
                tail: at + DVec3::Z * size * 0.03,
                ..Bone::default()
            });
            pose.ik.push(IkConstraint {
                bone: tip,
                target,
                chain: chain + 1,
                enabled: false,
                influence: 1.0,
                pole: String::new(),
            });
        }

        let joints: Vec<RigJoint> = found
            .iter()
            .map(|f| RigJoint {
                bone: f.name.clone(),
                joint: f.uid,
            })
            .collect();
        let rig_name = rig.name.clone();
        let data = self.add_armature(rig);
        let mut object = Object::new(rig_name, ObjectData::Armature(data));
        object.transform = DTransform::from_affine(root_world);
        object.pose = pose;
        object.robot = Some(RobotPart::Rig { joints });
        let made = self.add_object(object);
        self.set_parent(made, Some(root))
            .map_err(|_| "the armature could not hang from the robot".to_string())?;
        Ok(made)
    }

    /// The joints rig `rig` moves, read from `pose`: each joint's position
    /// from its bone as posed — IK and limits included — and a joint that
    /// mimics another from that one's. What [`Document::sync_robot_rigs`]
    /// writes, and what a file's animation samples frame by frame.
    pub fn rig_readings(&self, rig: ObjectId, pose: &armature::Pose) -> Vec<RigReading> {
        let (Some((_, armature)), Some(RobotPart::Rig { joints })) = (
            self.armature_of(rig),
            self.object(rig).and_then(|o| o.robot.as_ref()),
        ) else {
            return Vec::new();
        };
        let frames = armature::posed(armature, pose);
        let mut found: Vec<(RigReading, String, Joint)> = Vec::new();
        for rj in joints {
            let (Some(id), Some(i)) = (self.object_by_uid(rj.joint), armature.bone_index(&rj.bone))
            else {
                continue;
            };
            let Some(o) = self.object(id) else { continue };
            let Some(RobotPart::Joint(j)) = &o.robot else {
                continue;
            };
            let local = armature::pose_base(armature, &frames, i).inverse() * frames[i];
            let position = match j.kind {
                JointKind::Prismatic => local.translation.z,
                _ => armature::twist_about_z(local.to_scale_rotation_translation().1),
            };
            let position = j.clamp(position);
            found.push((
                RigReading {
                    joint: id,
                    bone: rj.bone.clone(),
                    kind: j.kind,
                    mimic: j.mimic.is_some(),
                    position,
                    placed: j.place(position),
                },
                o.name.clone(),
                j.clone(),
            ));
        }
        // Mimics from what they follow — a chain of them settles in as many
        // passes as it is long.
        for _ in 0..found.len().max(1) {
            let mut changed = false;
            for k in 0..found.len() {
                let Some(m) = found[k].2.mimic.clone() else {
                    continue;
                };
                let leader = found
                    .iter()
                    .find(|f| f.1 == m.joint)
                    .map(|f| f.0.position)
                    .or_else(|| {
                        let (_, o) = self.objects().find(|(_, o)| o.name == m.joint)?;
                        match &o.robot {
                            Some(RobotPart::Joint(j)) => Some(j.position_of(&o.transform)),
                            _ => None,
                        }
                    });
                let Some(leader) = leader else { continue };
                let want = found[k].2.clamp(m.multiplier * leader + m.offset);
                if (want - found[k].0.position).abs() > 1e-12 {
                    found[k].0.position = want;
                    found[k].0.placed = found[k].2.place(want);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        found.into_iter().map(|f| f.0).collect()
    }

    /// Every rigged robot's joints put where its bones are (see
    /// [`Document::rig_readings`]), a mimicking joint's bone turned to match.
    /// Not an edit, like the drivers: what the pose says, made true. Returns
    /// how many objects moved.
    pub fn sync_robot_rigs(&mut self) -> usize {
        let rigs: Vec<ObjectId> = self
            .objects()
            .filter(|(_, o)| matches!(o.robot, Some(RobotPart::Rig { .. })))
            .map(|(id, _)| id)
            .collect();
        let mut moved = 0;
        for rig in rigs {
            let Some(mut pose) = self.object(rig).map(|o| o.pose.clone()) else {
                continue;
            };
            let readings = self.rig_readings(rig, &pose);
            let mut pose_changed = false;
            for r in &readings {
                if r.mimic {
                    let motion = bone_motion(r.kind, r.position);
                    let entry = pose.entry(&r.bone);
                    if !close(&entry.transform, &motion) {
                        entry.transform = motion;
                        pose_changed = true;
                    }
                }
                // One that was simulated is where the simulation had it, not
                // where its bone means it to be.
                if self.is_baked(r.joint) {
                    continue;
                }
                if let Some(o) = self.object_untouched_mut(r.joint) {
                    if !close(&o.transform, &r.placed) {
                        o.transform = r.placed;
                        moved += 1;
                    }
                }
            }
            if pose_changed {
                if let Some(o) = self.object_untouched_mut(rig) {
                    o.pose = pose;
                    moved += 1;
                }
            }
        }
        moved += self.hold_free_joints();
        if moved > 0 {
            self.touch_version();
        }
        moved
    }

    /// Whether the physics bake says where `id` is.
    fn is_baked(&self, id: ObjectId) -> bool {
        !self.physics_cache.rigid.is_empty()
            && self
                .object(id)
                .is_some_and(|o| self.physics_cache.rigid_of(o.uid).is_some())
    }

    /// Every joint no rig poses, held to what a joint can do however it was
    /// moved — the move and turn tools included: a turning joint turns only
    /// about its own Z and a sliding one slides only along it, within its
    /// limits; a fixed joint stays where it rests; a mimicking joint follows
    /// the joint it mimics. Floating and planar joints are left as placed.
    /// Returns how many moved.
    fn hold_free_joints(&mut self) -> usize {
        let free: Vec<(ObjectId, String, Joint, DTransform)> = self
            .objects()
            .filter_map(|(id, o)| match &o.robot {
                Some(RobotPart::Joint(j)) => Some((id, o.name.clone(), j.clone(), o.transform)),
                _ => None,
            })
            .filter(|(id, ..)| self.robot_rig(*id).is_none() && !self.is_baked(*id))
            .collect();
        if free.is_empty() {
            return 0;
        }
        // Where each stands, held; then the mimics, from their leaders.
        let mut position: std::collections::HashMap<String, f64> = free
            .iter()
            .filter(|(_, _, j, _)| j.kind.moves())
            .map(|(_, name, j, t)| (name.clone(), j.clamp(j.position_of(t))))
            .collect();
        for (_, name, j, _) in &free {
            if let Some(m) = &j.mimic {
                if let Some(lead) = position.get(&m.joint).copied() {
                    position.insert(name.clone(), j.clamp(m.multiplier * lead + m.offset));
                }
            }
        }
        let mut moved = 0;
        for (id, name, j, t) in free {
            let held = match j.kind {
                JointKind::Fixed => j.rest,
                k if k.moves() => {
                    let mut at = j.place(position.get(&name).copied().unwrap_or(0.0));
                    // A size the user gave it is theirs to keep.
                    at.scale = t.scale;
                    at
                }
                _ => continue,
            };
            if !close(&t, &held) {
                if let Some(o) = self.object_untouched_mut(id) {
                    o.transform = held;
                    moved += 1;
                }
            }
        }
        moved
    }

    /// After someone else's edit lands: each rigged joint it moved has its
    /// bone put where the joint now stands, so the next
    /// [`Document::sync_robot_rigs`] — which reads bones and writes joints —
    /// keeps the move instead of turning the joint back to its old bone and
    /// sending that back to the session. A joint whose rig the same edit
    /// posed is left to the sync: the pose is then what was meant. Returns
    /// how many bones moved.
    pub fn hold_remote_joints(&mut self, changes: &crate::Changes) -> usize {
        use crate::DatablockKind as K;
        let moved: Vec<(ObjectId, f64)> = changes
            .changed
            .iter()
            .filter(|(kind, _)| *kind == K::Object)
            .filter_map(|(_, uid)| {
                let id = self.object_by_uid(*uid)?;
                let o = self.object(id)?;
                let Some(RobotPart::Joint(j)) = &o.robot else {
                    return None;
                };
                let rig = self.robot_rig(id)?;
                let rig_uid = self.object_uid(rig)?;
                if changes.has(K::Object, rig_uid) {
                    return None;
                }
                Some((id, j.position_of(&o.transform)))
            })
            .collect();
        moved
            .into_iter()
            .filter(|(id, position)| self.hold_joint_in_rig(*id, *position))
            .count()
    }

    /// Puts the rig's bone for `joint` (if a rig poses it) at `position`, so
    /// setting a joint by its number and turning its bone agree. Returns
    /// whether a bone moved.
    pub fn hold_joint_in_rig(&mut self, joint: ObjectId, position: f64) -> bool {
        let (Some(rig), Some(uid)) = (self.robot_rig(joint), self.object_uid(joint)) else {
            return false;
        };
        let kind = match self.object(joint).and_then(|o| o.robot.as_ref()) {
            Some(RobotPart::Joint(j)) => j.kind,
            _ => return false,
        };
        let bone = match self.object(rig).and_then(|o| o.robot.as_ref()) {
            Some(RobotPart::Rig { joints }) => joints
                .iter()
                .find(|j| j.joint == uid)
                .map(|j| j.bone.clone()),
            _ => None,
        };
        let Some(bone) = bone else { return false };
        let motion = bone_motion(kind, position);
        let Some(o) = self.object_mut(rig) else {
            return false;
        };
        let entry = o.pose.entry(&bone);
        if close(&entry.transform, &motion) {
            return false;
        }
        entry.transform = motion;
        true
    }
}

/// Two transforms the same but for rounding.
fn close(a: &DTransform, b: &DTransform) -> bool {
    a.translation.distance(b.translation) < 1e-12
        && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-14
        && a.scale.distance(b.scale) < 1e-12
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_joint_turned_by_hand_is_held_to_its_axis_and_limits() {
        use crate::document::{Object, ObjectData};
        let mut doc = Document::new();
        let joint = |name: &str, kind: JointKind, mimic: Option<Mimic>| {
            let mut o = Object::new(name, ObjectData::Empty);
            let j = Joint {
                kind,
                rest: DTransform {
                    translation: DVec3::new(0.0, 0.0, 1.0),
                    ..DTransform::IDENTITY
                },
                lower: -0.5,
                upper: 0.5,
                mimic,
                ..Joint::default()
            };
            o.transform = j.rest;
            o.robot = Some(RobotPart::Joint(j));
            o
        };
        let elbow = doc.add_object(joint("elbow", JointKind::Revolute, None));
        let thumb = doc.add_object(joint(
            "thumb",
            JointKind::Revolute,
            Some(Mimic {
                joint: "elbow".into(),
                multiplier: -1.0,
                offset: 0.0,
            }),
        ));
        let bolt = doc.add_object(joint("bolt", JointKind::Fixed, None));
        // Turned past its limit, tipped off its axis and dragged aside.
        if let Some(o) = doc.object_mut(elbow) {
            o.transform.rotation = DQuat::from_rotation_z(2.0) * DQuat::from_rotation_x(0.3);
            o.transform.translation.x += 1.0;
        }
        if let Some(o) = doc.object_mut(bolt) {
            o.transform.rotation = DQuat::from_rotation_y(1.0);
        }
        doc.sync_robot_rigs();
        let read = |id| match &doc.object(id).unwrap().robot {
            Some(RobotPart::Joint(j)) => j.position_of(&doc.object(id).unwrap().transform),
            _ => unreachable!(),
        };
        assert!((read(elbow) - 0.5).abs() < 1e-9, "held at its upper limit");
        let t = doc.object(elbow).unwrap().transform;
        assert_eq!(
            t.translation,
            DVec3::new(0.0, 0.0, 1.0),
            "where its joint is"
        );
        assert!(
            (t.rotation * DVec3::Z - DVec3::Z).length() < 1e-9,
            "only about its Z"
        );
        assert!((read(thumb) + 0.5).abs() < 1e-9, "the mimic follows");
        assert_eq!(
            doc.object(bolt).unwrap().transform.rotation,
            DQuat::IDENTITY
        );
    }

    use super::*;

    fn arm() -> Joint {
        Joint {
            kind: JointKind::Revolute,
            rest: DTransform {
                translation: DVec3::new(0.0, 0.0, 1.0),
                rotation: DQuat::from_rotation_x(0.7),
                scale: DVec3::ONE,
            },
            lower: -1.0,
            upper: 2.0,
            ..Joint::default()
        }
    }

    #[test]
    fn a_turned_joint_reads_back_the_turn_it_was_given() {
        let j = arm();
        for a in [-1.0, 0.0, 0.5, 2.0] {
            let t = j.place(a);
            assert!((j.position_of(&t) - a).abs() < 1e-9, "{a}");
            assert_eq!(t.translation, j.rest.translation);
        }
        assert_eq!(j.clamp(3.0), 2.0);
        assert_eq!(j.clamp(-3.0), -1.0);
    }

    #[test]
    fn a_sliding_joint_slides_along_its_own_z() {
        let j = Joint {
            kind: JointKind::Prismatic,
            ..arm()
        };
        let t = j.place(0.25);
        let along = j.rest.rotation * DVec3::Z;
        assert!((t.translation - (j.rest.translation + along * 0.25)).length() < 1e-12);
        assert!((j.position_of(&t) - 0.25).abs() < 1e-12);
        assert_eq!(JointKind::from_tag("prismatic"), Some(JointKind::Prismatic));
    }

    #[test]
    fn a_continuous_joint_is_not_held() {
        let j = Joint {
            kind: JointKind::Continuous,
            ..arm()
        };
        assert_eq!(j.clamp(10.0), 10.0);
    }
}
