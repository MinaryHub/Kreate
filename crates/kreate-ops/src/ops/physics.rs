//! Physics: what the selected objects are to the simulation, the scene's
//! world, and the bake. See `kreate_scene::physics`.
//!
//! Every setting goes through an operator, as everything does, so a change
//! is an undo step and a script line; the bake is one too, so a bad bake is
//! undone like anything else.

use std::sync::Arc;

use kreate_math::DVec3;
use kreate_scene::animation::{self, Interpolation};
use kreate_scene::physics::{
    BodyKind, Collision, CollisionShape, DomainKind, FlowKind, Fluid, FluidDomain, FluidFlow,
    ObjectPhysics, ParticleKind, ParticleSettings, PhysicsCache, PhysicsWorld, RigidBody,
    RobotBody, SoftBody, SoftKind, Substance,
};
use kreate_scene::{DocMut, Document, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::property::PropertyValue;
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<RigidBodySet>();
    registry.register::<CollisionSet>();
    registry.register::<SoftSet>();
    registry.register::<FluidSet>();
    registry.register::<ParticlesAdd>();
    registry.register::<ParticlesRemove>();
    registry.register::<ParticlesSet>();
    registry.register::<WorldSet>();
    registry.register::<Bake>();
    registry.register::<FreeBake>();
    registry.register::<BakeToKeys>();
    registry.register::<RobotSet>();
}

/// The selected objects with a mesh: what physics settings go on.
fn selected_meshes(doc: &Document) -> Vec<ObjectId> {
    doc.selection
        .objects
        .iter()
        .copied()
        .filter(|id| doc.object(*id).is_some_and(|o| o.mesh().is_some()))
        .collect()
}

fn active_physics(doc: &Document) -> Option<&ObjectPhysics> {
    let o = doc.object(doc.selection.active?)?;
    o.mesh().map(|_| &o.physics)
}

/// Sets something on every selected mesh — or on the active object alone —
/// or cancels when nothing changes.
fn on_selected(
    doc: &mut DocMut<'_>,
    active_only: bool,
    mut set: impl FnMut(&mut ObjectPhysics),
) -> OpResult {
    let ids = if active_only {
        let d = doc.document();
        d.selection
            .active
            .filter(|id| d.object(*id).is_some_and(|o| o.mesh().is_some()))
            .into_iter()
            .collect()
    } else {
        selected_meshes(doc.document())
    };
    let changing: Vec<ObjectId> = ids
        .into_iter()
        .filter(|id| {
            doc.document().object(*id).is_some_and(|o| {
                let mut p = o.physics.clone();
                set(&mut p);
                p != o.physics
            })
        })
        .collect();
    if changing.is_empty() {
        return OpResult::Cancelled;
    }
    let d = doc.document_mut();
    for id in changing {
        if let Some(o) = d.object_mut(id) {
            set(&mut o.physics);
        }
    }
    OpResult::Finished
}

// --- rigid body ------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct RigidBodyParams {
    /// Whether it is a rigid body at all.
    pub enabled: bool,
    /// Active falls and tumbles; passive stays put and is in the way.
    #[param(variants("active", "passive"))]
    pub kind: u32,
    /// The shape it collides as.
    #[param(variants("convex_hull", "box", "sphere", "mesh"))]
    pub shape: u32,
    /// Kilograms.
    #[param(min = 0.001, soft_max = 100.0)]
    pub mass: f64,
    /// How much it resists sliding.
    #[param(min = 0.0, max = 1.0)]
    pub friction: f64,
    /// How much of a hit's speed comes back.
    #[param(min = 0.0, max = 1.0)]
    pub bounciness: f64,
    /// The fraction of its speed lost each second.
    #[param(min = 0.0, max = 1.0)]
    pub linear_damping: f64,
    /// The fraction of its turning lost each second.
    #[param(min = 0.0, max = 1.0)]
    pub angular_damping: f64,
    /// How much gravity pulls it, as a fraction of the scene's: 0 floats
    /// but is still pushed and still in the way.
    #[param(min = -10.0, max = 10.0, soft_min = 0.0, soft_max = 2.0)]
    pub gravity: f64,
    /// The active object only, rather than every selected mesh: what the
    /// Physics tab sets, because the tab shows the active object's settings —
    /// applying them to the whole selection turned off the physics of every
    /// other selected object that the active one did not have.
    #[param(hidden)]
    pub active_only: bool,
}

impl Default for RigidBodyParams {
    fn default() -> Self {
        rigid_params(None)
    }
}

/// The parameters that leave a rigid body as it is; `None` is "not one",
/// with the defaults it would become.
pub fn rigid_params(body: Option<&RigidBody>) -> RigidBodyParams {
    let b = body.copied().unwrap_or_default();
    RigidBodyParams {
        enabled: body.is_some(),
        kind: match b.kind {
            BodyKind::Active => 0,
            BodyKind::Passive => 1,
        },
        shape: match b.shape {
            CollisionShape::ConvexHull => 0,
            CollisionShape::Box => 1,
            CollisionShape::Sphere => 2,
            CollisionShape::Mesh => 3,
        },
        mass: b.mass,
        friction: b.friction,
        bounciness: b.bounciness,
        linear_damping: b.linear_damping,
        angular_damping: b.angular_damping,
        gravity: b.gravity,
        active_only: false,
    }
}

/// Makes the selected meshes rigid bodies — or not — with these settings.
pub struct RigidBodySet;

impl Operator for RigidBodySet {
    type Params = RigidBodyParams;
    fn id() -> &'static str {
        "physics.rigid_body_set"
    }
    fn label() -> &'static str {
        "Rigid Body"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !selected_meshes(doc).is_empty()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::PropertyMap,
    ) -> Option<Self::Params> {
        Some(RigidBodyParams {
            // Saying what kind it is says that it is one.
            enabled: true,
            ..rigid_params(active_physics(doc)?.rigid.as_ref())
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let body = params.enabled.then(|| RigidBody {
            kind: if params.kind == 1 {
                BodyKind::Passive
            } else {
                BodyKind::Active
            },
            shape: match params.shape {
                1 => CollisionShape::Box,
                2 => CollisionShape::Sphere,
                3 => CollisionShape::Mesh,
                _ => CollisionShape::ConvexHull,
            },
            mass: params.mass.max(0.001),
            friction: params.friction.clamp(0.0, 1.0),
            bounciness: params.bounciness.clamp(0.0, 1.0),
            linear_damping: params.linear_damping.clamp(0.0, 1.0),
            angular_damping: params.angular_damping.clamp(0.0, 1.0),
            gravity: params.gravity.clamp(-10.0, 10.0),
        });
        Ok(on_selected(doc, params.active_only, |p| p.rigid = body))
    }
}

// --- robot -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct RobotBodyParams {
    /// Whether the robot is simulated at all.
    pub enabled: bool,
    /// Fixed goes where its base object goes; free stands on what it touches,
    /// and falls.
    #[param(variants("fixed", "free"))]
    pub base: u32,
    /// Motors take the joints where they are meant to be; without, the robot
    /// hangs loose.
    pub motors: bool,
    /// How stiffly the motors hold: how fast they answer, in cycles a second.
    /// No joint pushes harder than its effort, where it has one.
    #[param(min = 0.01, max = 1000.0, soft_min = 1.0, soft_max = 50.0)]
    pub stiffness: f64,
    /// How much its parts resist sliding, but for those with a rigid body's
    /// friction of their own.
    #[param(min = 0.0, max = 1.0)]
    pub friction: f64,
    /// Its parts hit one another.
    pub self_collision: bool,
}

impl Default for RobotBodyParams {
    fn default() -> Self {
        robot_params(None)
    }
}

pub fn robot_params(r: Option<&RobotBody>) -> RobotBodyParams {
    let d = r.copied().unwrap_or_default();
    RobotBodyParams {
        enabled: r.is_some(),
        base: u32::from(d.free),
        motors: d.motors,
        stiffness: d.stiffness,
        friction: d.friction,
        self_collision: d.self_collision,
    }
}

/// The part the active object's robot, or whatever else its joints hold
/// together, hangs from.
fn active_robot(doc: &Document) -> Option<ObjectId> {
    doc.machine_root(doc.selection.active?)
}

/// Makes the robot — or any assembly with joints — the active object is part
/// of something the physics moves, or not.
pub struct RobotSet;

impl Operator for RobotSet {
    type Params = RobotBodyParams;
    fn id() -> &'static str {
        "physics.robot_set"
    }
    fn label() -> &'static str {
        "Robot Physics"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_robot(doc).is_some()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::PropertyMap,
    ) -> Option<Self::Params> {
        let root = doc.object(active_robot(doc)?)?;
        Some(RobotBodyParams {
            enabled: true,
            ..robot_params(root.physics.robot.as_ref())
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(root) = active_robot(doc.document()) else {
            return Err(OpError::Failed(
                "the active object is not part of anything with joints".into(),
            ));
        };
        let robot = params.enabled.then(|| RobotBody {
            free: params.base == 1,
            motors: params.motors,
            stiffness: params.stiffness.clamp(0.01, 1000.0),
            friction: params.friction.clamp(0.0, 1.0),
            self_collision: params.self_collision,
        });
        let has = doc.document().object(root).map(|o| o.physics.robot);
        if has == Some(robot) {
            return Ok(OpResult::Cancelled);
        }
        if let Some(o) = doc.document_mut().object_mut(root) {
            o.physics.robot = robot;
        }
        Ok(OpResult::Finished)
    }
}

// --- collision ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct CollisionParams {
    /// Whether cloth, soft bodies and particles collide with it.
    pub enabled: bool,
    /// How far from the surface they are kept, metres.
    #[param(min = 0.0, soft_max = 0.2, unit = "length")]
    pub thickness: f64,
    /// 0 slides, 1 sticks.
    #[param(min = 0.0, max = 1.0)]
    pub friction: f64,
    /// How much of a particle's speed bounces off.
    #[param(min = 0.0, max = 1.0)]
    pub bounciness: f64,
    /// The active object only, rather than every selected mesh: what the
    /// Physics tab sets, because the tab shows the active object's settings —
    /// applying them to the whole selection turned off the physics of every
    /// other selected object that the active one did not have.
    #[param(hidden)]
    pub active_only: bool,
}

impl Default for CollisionParams {
    fn default() -> Self {
        collision_params(None)
    }
}

pub fn collision_params(c: Option<&Collision>) -> CollisionParams {
    let d = c.copied().unwrap_or_default();
    CollisionParams {
        enabled: c.is_some(),
        thickness: d.thickness,
        friction: d.friction,
        bounciness: d.bounciness,
        active_only: false,
    }
}

/// Makes the selected meshes something cloth and particles collide with.
pub struct CollisionSet;

impl Operator for CollisionSet {
    type Params = CollisionParams;
    fn id() -> &'static str {
        "physics.collision_set"
    }
    fn label() -> &'static str {
        "Collision"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !selected_meshes(doc).is_empty()
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::PropertyMap,
    ) -> Option<Self::Params> {
        Some(CollisionParams {
            enabled: true,
            ..collision_params(active_physics(doc)?.collision.as_ref())
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let c = params.enabled.then(|| Collision {
            thickness: params.thickness.max(0.0),
            friction: params.friction.clamp(0.0, 1.0),
            bounciness: params.bounciness.clamp(0.0, 1.0),
        });
        Ok(on_selected(doc, params.active_only, |p| p.collision = c))
    }
}

// --- cloth and soft body -----------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SoftParams {
    /// None, cloth, or a soft body.
    #[param(variants("none", "cloth", "soft_body"))]
    pub kind: u32,
    /// The whole object's mass, kilograms.
    #[param(min = 0.001, soft_max = 50.0)]
    pub mass: f64,
    /// How much its edges resist stretching.
    #[param(min = 0.0, max = 1.0)]
    pub stiffness: f64,
    /// How much it resists folding.
    #[param(min = 0.0, max = 1.0)]
    pub bending: f64,
    /// The fraction of its speed lost each second.
    #[param(min = 0.0, max = 1.0)]
    pub damping: f64,
    /// A soft body: how hard it springs back to its shape.
    #[param(min = 0.0, max = 1.0)]
    pub shape_stiffness: f64,
    /// A soft body: how much it is blown up; a closed mesh only.
    #[param(min = -1.0, max = 1.0)]
    pub pressure: f64,
    /// The vertex group whose vertices stay where the object puts them.
    /// Empty pins nothing.
    pub pin_group: String,
    /// It collides with itself.
    pub self_collision: bool,
    /// How far apart its own surfaces are kept, metres.
    #[param(min = 0.0, soft_max = 0.1, unit = "length")]
    pub self_distance: f64,
    /// The active object only, rather than every selected mesh: what the
    /// Physics tab sets, because the tab shows the active object's settings —
    /// applying them to the whole selection turned off the physics of every
    /// other selected object that the active one did not have.
    #[param(hidden)]
    pub active_only: bool,
}

impl Default for SoftParams {
    fn default() -> Self {
        soft_params(None)
    }
}

pub fn soft_params(s: Option<&SoftBody>) -> SoftParams {
    let d = s.cloned().unwrap_or_default();
    SoftParams {
        kind: match s.map(|s| s.kind) {
            None => 0,
            Some(SoftKind::Cloth) => 1,
            Some(SoftKind::Soft) => 2,
        },
        mass: d.mass,
        stiffness: d.stiffness,
        bending: d.bending,
        damping: d.damping,
        shape_stiffness: d.shape_stiffness,
        pressure: d.pressure,
        pin_group: d.pin_group.unwrap_or_default(),
        self_collision: d.self_collision,
        self_distance: d.self_distance,
        active_only: false,
    }
}

/// Which of the soft parameters a kind has: the panel shows only these.
pub fn soft_param_applies(kind: u32, name: &str) -> bool {
    match name {
        "kind" => true,
        "shape_stiffness" | "pressure" => kind == 2,
        _ => kind != 0,
    }
}

/// Makes the selected meshes cloth, soft bodies, or neither.
pub struct SoftSet;

impl Operator for SoftSet {
    type Params = SoftParams;
    fn id() -> &'static str {
        "physics.soft_set"
    }
    fn label() -> &'static str {
        "Cloth / Soft Body"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !selected_meshes(doc).is_empty()
    }
    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, given: &crate::PropertyMap) -> Option<Self::Params> {
        let has = active_physics(doc)?.soft.as_ref();
        let asked = match given.get("kind") {
            Some(PropertyValue::Enum(1)) => Some(SoftKind::Cloth),
            Some(PropertyValue::Enum(2)) => Some(SoftKind::Soft),
            _ => None,
        };
        Some(match asked {
            // What a line leaves out of another kind is that kind's own.
            Some(kind) if has.is_none_or(|s| s.kind != kind) => soft_params(Some(&SoftBody {
                pin_group: has.and_then(|s| s.pin_group.clone()),
                ..SoftBody::new(kind)
            })),
            _ => soft_params(has),
        })
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let kind = match params.kind {
            1 => Some(SoftKind::Cloth),
            2 => Some(SoftKind::Soft),
            _ => None,
        };
        let pin = Some(params.pin_group.trim().to_string()).filter(|g| !g.is_empty());
        let given = SoftBody {
            kind: kind.unwrap_or_default(),
            mass: params.mass.max(0.001),
            stiffness: params.stiffness.clamp(0.0, 1.0),
            bending: params.bending.clamp(0.0, 1.0),
            damping: params.damping.clamp(0.0, 1.0),
            shape_stiffness: params.shape_stiffness.clamp(0.0, 1.0),
            pressure: params.pressure.clamp(-1.0, 1.0),
            pin_group: pin.clone(),
            self_collision: params.self_collision,
            self_distance: params.self_distance.max(0.0),
        };
        let done = on_selected(doc, params.active_only, |p| {
            let was = p.soft.clone().unwrap_or_default();
            // Whether the kind is all that is asked for: the rest is what it
            // was, or what the panel shows of a thing that is neither.
            let as_in = |s: &SoftBody| {
                let rest = SoftBody {
                    kind: s.kind,
                    pin_group: s.pin_group.clone(),
                    ..given.clone()
                };
                rest == *s
            };
            let kind_alone = as_in(&was) || as_in(&SoftBody::default());
            p.soft = kind.map(|k| match p.soft.as_ref().map(|s| s.kind) {
                // Becoming another kind starts from that kind's own settings:
                // a cloth's floppiness carried into a soft body is a puddle.
                was if was != Some(k) && kind_alone => SoftBody {
                    pin_group: pin.clone(),
                    ..SoftBody::new(k)
                },
                _ => given.clone(),
            });
        });
        if done == OpResult::Cancelled && kind.is_none() {
            crate::report::say("say which it is: kind=\"cloth\" or \"soft_body\"");
        }
        Ok(done)
    }
}

// --- liquid -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct FluidParams {
    /// Nothing, the box the liquid is simulated in, or where it comes from
    /// or goes. Obstacles are objects with Collision.
    #[param(variants("none", "domain", "flow"))]
    pub role: u32,
    /// A domain: whether it simulates a liquid, or smoke and fire.
    #[param(variants("liquid", "gas"))]
    pub domain: u32,
    /// A domain: cells along its longest side. More is finer and slower.
    #[param(min = 4.0, max = 128.0)]
    pub resolution: u32,
    /// A domain: how lively the liquid is — high splashes, low is calm.
    #[param(min = 0.0, max = 1.0)]
    pub flip: f64,
    /// A liquid domain: how thick the liquid is — water at 0, honey or mud
    /// at 1.
    #[param(min = 0.0, max = 1.0)]
    pub viscosity: f64,
    /// A gas domain: how strongly heat lifts the smoke.
    #[param(soft_min = -10.0, soft_max = 10.0)]
    pub buoyancy: f64,
    /// A gas domain: how much the smoke curls.
    #[param(min = 0.0, soft_max = 2.0)]
    pub vorticity: f64,
    /// A gas domain: the fraction of the smoke that thins away each second.
    #[param(min = 0.0, soft_max = 1.0)]
    pub dissipation: f64,
    /// A gas domain: the smoke's colour.
    #[param(color)]
    pub smoke_color: [f64; 3],
    /// A gas domain: small eddies stirring the smoke, breaking a plume's
    /// sides into curls. Baked in.
    #[param(min = 0.0, soft_max = 3.0)]
    pub turbulence: f64,
    /// A gas domain: finer wisps than the cells, drawn into the smoke. Seen
    /// at once, with no new bake.
    #[param(min = 0.0, max = 1.0)]
    pub detail: f64,
    /// A flow: what it gives — liquid, smoke, fire, or fire that smokes.
    #[param(variants("liquid", "smoke", "fire", "smoke_and_fire"))]
    pub substance: u32,
    /// A flow: there at the start, keeps coming out, or a drain.
    #[param(variants("geometry", "inflow", "outflow"))]
    pub flow: u32,
    /// A smoke flow: how hot it is; hot smoke rises.
    #[param(min = 0.0, max = 2.0)]
    pub temperature: f64,
    /// A flow: the speed what it gives starts with, metres a second.
    #[param(soft_min = -20.0, soft_max = 20.0)]
    pub velocity: [f64; 3],
    /// The active object only: what the Physics tab sets.
    #[param(hidden)]
    pub active_only: bool,
}

impl Default for FluidParams {
    fn default() -> Self {
        fluid_params(None)
    }
}

pub fn fluid_params(f: Option<&Fluid>) -> FluidParams {
    let d = FluidDomain::default();
    let mut p = FluidParams {
        role: 0,
        domain: 0,
        resolution: d.resolution,
        flip: d.flip,
        viscosity: d.viscosity,
        buoyancy: d.buoyancy,
        vorticity: d.vorticity,
        dissipation: d.dissipation,
        smoke_color: d.smoke_color.to_array(),
        turbulence: d.turbulence,
        detail: d.detail,
        substance: 0,
        flow: 0,
        temperature: FluidFlow::default().temperature,
        velocity: [0.0; 3],
        active_only: false,
    };
    match f {
        None => {}
        Some(Fluid::Domain(d)) => {
            p.role = 1;
            p.domain = match d.kind {
                DomainKind::Liquid => 0,
                DomainKind::Gas => 1,
            };
            p.resolution = d.resolution;
            p.flip = d.flip;
            p.viscosity = d.viscosity;
            p.buoyancy = d.buoyancy;
            p.vorticity = d.vorticity;
            p.dissipation = d.dissipation;
            p.smoke_color = d.smoke_color.to_array();
            p.turbulence = d.turbulence;
            p.detail = d.detail;
        }
        Some(Fluid::Flow(f)) => {
            p.role = 2;
            p.substance = match f.substance {
                Substance::Liquid => 0,
                Substance::Smoke => 1,
                Substance::Fire => 2,
                Substance::SmokeAndFire => 3,
            };
            p.flow = match f.kind {
                FlowKind::Geometry => 0,
                FlowKind::Inflow => 1,
                FlowKind::Outflow => 2,
            };
            p.temperature = f.temperature;
            p.velocity = f.velocity.to_array();
        }
    }
    p
}

/// Which of the fluid parameters an object's settings have: the panel
/// shows only these.
pub fn fluid_param_applies(p: &FluidParams, name: &str) -> bool {
    let (domain, flow) = (p.role == 1, p.role == 2);
    let gas = p.domain == 1;
    let drain = p.flow == 2;
    match name {
        "role" => true,
        "domain" | "resolution" => domain,
        "flip" | "viscosity" => domain && !gas,
        "buoyancy" | "vorticity" | "dissipation" | "smoke_color" | "turbulence" | "detail" => {
            domain && gas
        }
        "substance" | "flow" => flow,
        "temperature" => flow && p.substance != 0 && !drain,
        "velocity" => flow && !drain,
        _ => false,
    }
}

fn finite_or(v: f64, or: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        or
    }
}

/// Makes the selected meshes a liquid's domain, a flow, or neither.
pub struct FluidSet;

impl Operator for FluidSet {
    type Params = FluidParams;
    fn id() -> &'static str {
        "physics.fluid_set"
    }
    fn label() -> &'static str {
        "Liquid"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !selected_meshes(doc).is_empty()
    }
    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, given: &crate::PropertyMap) -> Option<Self::Params> {
        let mut now = fluid_params(active_physics(doc)?.fluid.as_ref());
        // What only a domain has, or only a flow, says which it is.
        let as_role = |role: u32| FluidParams {
            role,
            ..Default::default()
        };
        if now.role == 0 {
            let says = |role: u32| {
                let gas = FluidParams {
                    domain: 1,
                    substance: 1,
                    ..as_role(role)
                };
                given.iter().any(|(name, _)| {
                    name != "role"
                        && (fluid_param_applies(&as_role(role), name)
                            || fluid_param_applies(&gas, name))
                })
            };
            now.role = [1, 2].into_iter().find(|r| says(*r)).unwrap_or(0);
        }
        Some(now)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let velocity = DVec3::from_array(params.velocity);
        let fluid = match params.role {
            1 => Some(Fluid::Domain(FluidDomain {
                kind: if params.domain == 1 {
                    DomainKind::Gas
                } else {
                    DomainKind::Liquid
                },
                resolution: params
                    .resolution
                    .clamp(4, kreate_scene::physics::fluid::MAX_RESOLUTION),
                flip: params.flip.clamp(0.0, 1.0),
                viscosity: finite_or(params.viscosity, 0.0).clamp(0.0, 1.0),
                buoyancy: finite_or(params.buoyancy, 2.0).clamp(-50.0, 50.0),
                vorticity: finite_or(params.vorticity, 0.3).clamp(0.0, 10.0),
                dissipation: finite_or(params.dissipation, 0.05).clamp(0.0, 10.0),
                smoke_color: DVec3::from_array(params.smoke_color).clamp(DVec3::ZERO, DVec3::ONE),
                turbulence: finite_or(params.turbulence, 0.5).clamp(0.0, 10.0),
                detail: finite_or(params.detail, 0.6).clamp(0.0, 1.0),
            })),
            2 => Some(Fluid::Flow(FluidFlow {
                kind: match params.flow {
                    1 => FlowKind::Inflow,
                    2 => FlowKind::Outflow,
                    _ => FlowKind::Geometry,
                },
                substance: match params.substance {
                    1 => Substance::Smoke,
                    2 => Substance::Fire,
                    3 => Substance::SmokeAndFire,
                    _ => Substance::Liquid,
                },
                temperature: finite_or(params.temperature, 1.0).clamp(0.0, 2.0),
                velocity: if velocity.is_finite() {
                    velocity
                } else {
                    DVec3::ZERO
                },
            })),
            _ => None,
        };
        let result = on_selected(doc, params.active_only, |p| p.fluid = fluid);
        if result == OpResult::Cancelled && fluid.is_none() {
            crate::report::say(
                "say what it is: role=\"domain\" is the box the simulation runs in, \
                 role=\"flow\" what gives the liquid or the smoke",
            );
        }
        // A liquid's domain is the water you see once it is baked, so one
        // with no material of its own is given water — Blender's Quick
        // Liquid does the same. A material the user chose is left alone.
        let liquid = matches!(fluid, Some(Fluid::Domain(d)) if d.kind == DomainKind::Liquid);
        if result == OpResult::Finished && liquid {
            let d = doc.document_mut();
            let bare: Vec<kreate_scene::document::MeshId> = d
                .selection
                .objects
                .iter()
                .filter(|id| !params.active_only || d.selection.active == Some(**id))
                .filter_map(|id| d.object(*id))
                .filter(|o| matches!(o.physics.fluid, Some(Fluid::Domain(_))))
                .filter_map(|o| o.mesh())
                .filter(|m| d.mesh_slots(*m).iter().all(|s| s.is_none()))
                .collect();
            if !bare.is_empty() {
                let water = d.add_material(kreate_scene::document::Material {
                    name: "Water".into(),
                    base_color: kreate_math::SceneRgb::new(0.8, 0.92, 1.0),
                    roughness: 0.03,
                    metallic: 0.0,
                    transmission: 1.0,
                    ior: 1.333,
                    ..Default::default()
                });
                for m in bare {
                    d.set_mesh_slots(m, vec![Some(water)]);
                }
            }
        }
        Ok(result)
    }
}

// --- particles ---------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ParticlesAddParams {
    /// Particles thrown from the surface, or hair grown on it.
    #[param(variants("emitter", "hair"))]
    pub kind: u32,
}

/// Adds a particle system to the active object.
pub struct ParticlesAdd;

impl Operator for ParticlesAdd {
    type Params = ParticlesAddParams;
    fn id() -> &'static str {
        "physics.particles_add"
    }
    fn label() -> &'static str {
        "Add Particle System"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_physics(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = doc.document().selection.active else {
            return Ok(OpResult::Cancelled);
        };
        let kind = if params.kind == 1 {
            ParticleKind::Hair
        } else {
            ParticleKind::Emitter
        };
        let d = doc.document_mut();
        let Some(o) = d.object_mut(id) else {
            return Ok(OpResult::Cancelled);
        };
        let base = if kind == ParticleKind::Hair {
            "Hair"
        } else {
            "Particles"
        };
        let mut name = base.to_string();
        let mut n = 1;
        while o.physics.particles.iter().any(|s| s.name == name) {
            name = format!("{base}.{n:03}");
            n += 1;
        }
        o.physics.particles.push(ParticleSettings::new(name, kind));
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ParticlesRemoveParams {
    pub index: u32,
}

/// Removes one of the active object's particle systems.
pub struct ParticlesRemove;

impl Operator for ParticlesRemove {
    type Params = ParticlesRemoveParams;
    fn id() -> &'static str {
        "physics.particles_remove"
    }
    fn label() -> &'static str {
        "Remove Particle System"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_physics(doc).is_some_and(|p| !p.particles.is_empty())
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = doc.document().selection.active else {
            return Ok(OpResult::Cancelled);
        };
        let i = params.index as usize;
        if doc
            .document()
            .object(id)
            .is_none_or(|o| i >= o.physics.particles.len())
        {
            return Ok(OpResult::Cancelled);
        }
        if let Some(o) = doc.document_mut().object_mut(id) {
            o.physics.particles.remove(i);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct ParticlesSetParams {
    /// Which system, counting from zero.
    #[param(hidden)]
    pub index: u32,
    pub name: String,
    #[param(variants("emitter", "hair"))]
    pub kind: u32,
    /// How many particles, or hair strands.
    #[param(min = 0, soft_max = 10000)]
    pub count: u32,
    /// A different scatter for each number.
    pub seed: u32,
    /// The first frame particles are born on.
    pub frame_start: i32,
    /// The last frame particles are born on.
    pub frame_end: i32,
    /// How many frames a particle lives.
    #[param(min = 0.0, soft_max = 500.0)]
    pub lifetime: f64,
    /// Speed out of the surface, metres a second.
    #[param(soft_min = -10.0, soft_max = 10.0)]
    pub normal_speed: f64,
    /// Speed in a random direction, metres a second.
    #[param(min = 0.0, soft_max = 10.0)]
    pub random_speed: f64,
    /// How much gravity pulls, as a fraction of the world's.
    #[param(soft_min = -1.0, soft_max = 2.0)]
    pub gravity: f64,
    /// The fraction of speed lost to the air each second.
    #[param(min = 0.0, max = 1.0)]
    pub drag: f64,
    /// A particle's size, or a hair's width, metres.
    #[param(min = 0.0, soft_max = 1.0, unit = "length")]
    pub size: f64,
    /// How much sizes vary: 0 all the same, 1 from nothing up to the size.
    #[param(min = 0.0, max = 1.0)]
    pub random_size: f64,
    /// How much each particle is turned: 0 all facing the same way, 1 any
    /// way at all.
    #[param(min = 0.0, max = 1.0)]
    pub random_rotation: f64,
    /// The object drawn at each particle, by name; empty draws a small
    /// diamond.
    pub instance: String,
    /// Each strand's length, metres.
    #[param(min = 0.0, soft_max = 2.0, unit = "length")]
    pub hair_length: f64,
    /// How many pieces a strand bends at.
    #[param(min = 1, max = 64)]
    pub hair_segments: u32,
    /// Moved by gravity and collisions when baked.
    pub hair_dynamic: bool,
    /// How hard a strand holds its shape: at 0 it hangs like a thread, at a
    /// quarter as long hair does, at a half it just about stands, and at 1 it
    /// is a bristle.
    #[param(min = 0.0, max = 1.0)]
    pub hair_stiffness: f64,
    /// How firmly the hair keeps the way it is combed near its roots, as if it
    /// were sprayed. The rest of it falls from there.
    #[param(min = 0.0, max = 1.0)]
    pub hair_hold: f64,
    /// How much room the hair takes among itself: at 0 it lies as flat as it
    /// falls, at 1 as thick as it stands.
    #[param(min = 0.0, max = 1.0)]
    pub hair_volume: f64,
    /// How much strands hold on to one another, and to the skin.
    #[param(min = 0.0, max = 1.0)]
    pub hair_friction: f64,
    /// How many frames the hair hangs before the first, so that the scene
    /// begins with it at rest. At 0 it begins as it grows.
    #[param(max = 1000, soft_max = 100)]
    pub hair_settle: u32,
    /// The way the hair is combed, in the object's own axes: (0, 1, 0) lays
    /// it halfway over towards +Y. Longer lays it flatter.
    #[param(soft_min = -3.0, soft_max = 3.0)]
    pub hair_comb: [f64; 3],
    /// How much it is combed away from the middle, to either side.
    #[param(soft_min = -2.0, soft_max = 2.0)]
    pub hair_part: f64,
    /// How many more strands are drawn for each one, filled in between them.
    /// They cost the bake nothing.
    #[param(max = 1000, soft_max = 50)]
    pub hair_children: u32,
    /// How level the ends are cut: at 0 every strand is as long, at 1 one that
    /// grows lower down, along the object's Z, is as much shorter.
    #[param(min = 0.0, max = 1.0)]
    pub hair_level: f64,
    /// How much shorter than the length a strand may be.
    #[param(min = 0.0, max = 1.0)]
    pub hair_random: f64,
    /// How much the strands that are filled in draw together into locks
    /// towards their tips.
    #[param(min = 0.0, max = 1.0)]
    pub hair_clump: f64,
    /// How wide the curls are, from their middle out. None at 0.
    #[param(min = 0.0, soft_max = 0.05, unit = "length")]
    pub hair_curl: f64,
    /// How many times a strand curls round from root to tip.
    #[param(min = 0.0, max = 16.0)]
    pub hair_curls: f64,
    /// How far strands stray from their way.
    #[param(min = 0.0, max = 1.0)]
    pub hair_frizz: f64,
    /// Which of the object's material slots the hair wears, counting from
    /// zero. In the skin's own, it takes the colour of the skin under it.
    pub hair_slot: u32,
    /// Whether the emitter itself is still drawn.
    pub show_emitter: bool,
}

impl Default for ParticlesSetParams {
    fn default() -> Self {
        let d = ParticleSettings::new("Particles", ParticleKind::Emitter);
        particle_params(&Document::new(), 0, &d)
    }
}

/// The parameters that leave system `index` as it is.
pub fn particle_params(doc: &Document, index: u32, s: &ParticleSettings) -> ParticlesSetParams {
    ParticlesSetParams {
        index,
        name: s.name.clone(),
        kind: if s.kind == ParticleKind::Hair { 1 } else { 0 },
        count: s.count,
        seed: s.seed,
        frame_start: s.frame_start,
        frame_end: s.frame_end,
        lifetime: s.lifetime,
        normal_speed: s.normal_speed,
        random_speed: s.random_speed,
        gravity: s.gravity,
        drag: s.drag,
        size: s.size,
        random_size: s.random_size,
        random_rotation: s.random_rotation,
        instance: s
            .instance
            .and_then(|u| doc.object_by_uid(u))
            .and_then(|id| doc.object(id))
            .map(|o| o.name.clone())
            .unwrap_or_default(),
        hair_length: s.hair_length,
        hair_segments: s.hair_segments,
        hair_dynamic: s.hair_dynamic,
        hair_stiffness: s.hair_stiffness,
        hair_hold: s.hair_hold,
        hair_volume: s.hair_volume,
        hair_friction: s.hair_friction,
        hair_settle: s.hair_settle,
        hair_comb: s.hair_comb,
        hair_part: s.hair_part,
        hair_children: s.hair_children,
        hair_level: s.hair_level,
        hair_random: s.hair_random,
        hair_clump: s.hair_clump,
        hair_curl: s.hair_curl,
        hair_curls: s.hair_curls,
        hair_frizz: s.hair_frizz,
        hair_slot: s.hair_slot,
        show_emitter: s.show_emitter,
    }
}

/// Which particle parameters a kind has.
pub fn particle_param_applies(kind: u32, name: &str) -> bool {
    let hair = kind == 1;
    match name {
        "frame_start" | "frame_end" | "lifetime" | "normal_speed" | "random_speed" | "instance"
        | "random_size" | "random_rotation" => !hair,
        _ if name.starts_with("hair_") => hair,
        _ => true,
    }
}

/// A hair system's settings under the key their heading is translated by, as
/// the Physics tab has them; those of the first stand without one.
pub const HAIR_GROUPS: [(&str, &[&str]); 3] = [
    (
        "",
        &[
            "name",
            "count",
            "hair_children",
            "hair_length",
            "hair_segments",
            "size",
            "seed",
            "hair_slot",
            "show_emitter",
        ],
    ),
    (
        "hair-style",
        &[
            "hair_comb",
            "hair_part",
            "hair_hold",
            "hair_level",
            "hair_random",
            "hair_clump",
            "hair_curl",
            "hair_curls",
            "hair_frizz",
        ],
    ),
    (
        "hair-movement",
        &[
            "hair_dynamic",
            "hair_stiffness",
            "hair_volume",
            "hair_friction",
            "gravity",
            "drag",
            "hair_settle",
        ],
    ),
];

/// Sets one of the active object's particle systems.
pub struct ParticlesSet;

impl Operator for ParticlesSet {
    type Params = ParticlesSetParams;
    fn id() -> &'static str {
        "physics.particles_set"
    }
    fn label() -> &'static str {
        "Particle Settings"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_physics(doc).is_some_and(|p| !p.particles.is_empty())
    }
    const KEEPS: bool = true;
    fn current(_ctx: &Context, doc: &Document, given: &crate::PropertyMap) -> Option<Self::Params> {
        let index = match given.get("index") {
            Some(kreate_reflect::PropertyValue::Int(i)) => *i as u32,
            _ => 0,
        };
        let s = active_physics(doc)?.particles.get(index as usize)?;
        Some(particle_params(doc, index, s))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = doc.document().selection.active else {
            return Ok(OpResult::Cancelled);
        };
        let i = params.index as usize;
        let instance = if params.instance.trim().is_empty() {
            None
        } else {
            let d = doc.document();
            let found = d
                .objects()
                .find(|(_, o)| o.name == params.instance.trim())
                .map(|(_, o)| o.uid);
            match found {
                Some(uid) => Some(uid),
                None => {
                    return Err(OpError::Failed(format!(
                        "no object is called \"{}\"",
                        params.instance.trim()
                    )))
                }
            }
        };
        let Some(before) = doc
            .document()
            .object(id)
            .and_then(|o| o.physics.particles.get(i).cloned())
        else {
            return Ok(OpResult::Cancelled);
        };
        let kind = if params.kind == 1 {
            ParticleKind::Hair
        } else {
            ParticleKind::Emitter
        };
        let after = ParticleSettings {
            name: Some(params.name.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or(before.name.clone()),
            kind,
            count: params.count.min(1_000_000),
            seed: params.seed,
            frame_start: params.frame_start,
            frame_end: params.frame_end.max(params.frame_start),
            lifetime: params.lifetime.max(0.0),
            normal_speed: params.normal_speed,
            random_speed: params.random_speed.max(0.0),
            gravity: params.gravity,
            drag: params.drag.clamp(0.0, 1.0),
            size: params.size.max(0.0),
            random_size: params.random_size.clamp(0.0, 1.0),
            random_rotation: params.random_rotation.clamp(0.0, 1.0),
            instance,
            hair_length: params.hair_length.max(0.0),
            hair_segments: params.hair_segments.clamp(1, 64),
            hair_dynamic: params.hair_dynamic,
            hair_stiffness: params.hair_stiffness.clamp(0.0, 1.0),
            hair_hold: params.hair_hold.clamp(0.0, 1.0),
            hair_volume: params.hair_volume.clamp(0.0, 1.0),
            hair_friction: params.hair_friction.clamp(0.0, 1.0),
            hair_settle: params.hair_settle.min(1000),
            hair_comb: params.hair_comb,
            hair_part: params.hair_part,
            hair_children: params.hair_children.min(1000),
            hair_level: params.hair_level.clamp(0.0, 1.0),
            hair_random: params.hair_random.clamp(0.0, 1.0),
            hair_clump: params.hair_clump.clamp(0.0, 1.0),
            hair_curl: params.hair_curl.max(0.0),
            hair_curls: params.hair_curls.max(0.0),
            hair_frizz: params.hair_frizz.clamp(0.0, 1.0),
            hair_slot: params.hair_slot,
            show_emitter: params.show_emitter,
        };
        if after == before {
            return Ok(OpResult::Cancelled);
        }
        if let Some(o) = doc.document_mut().object_mut(id) {
            o.physics.particles[i] = after;
        }
        Ok(OpResult::Finished)
    }
}

// --- the world and the bake ---------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct WorldParams {
    /// Metres per second squared.
    #[param(unit = "length")]
    pub gravity: [f64; 3],
    /// How fast the air goes, metres per second: (4, 0, 0) is a breeze towards
    /// +X. It takes along hair and particles, by how much of their speed the
    /// air is set to take.
    #[param(unit = "length")]
    pub wind: [f64; 3],
    /// How much the wind comes and goes.
    #[param(min = 0.0, max = 1.0)]
    pub gusts: f64,
    /// Steps per frame: more is steadier and slower.
    #[param(min = 1, max = 100)]
    pub substeps: u32,
    /// Solver passes per step: more is stiffer and slower.
    #[param(min = 1, max = 100)]
    pub iterations: u32,
    /// The first frame a bake covers.
    pub frame_start: i32,
    /// The last frame a bake covers.
    pub frame_end: i32,
}

impl Default for WorldParams {
    fn default() -> Self {
        world_params(&PhysicsWorld::default())
    }
}

pub fn world_params(w: &PhysicsWorld) -> WorldParams {
    WorldParams {
        gravity: w.gravity.to_array(),
        wind: w.wind.to_array(),
        gusts: w.gusts,
        substeps: w.substeps,
        iterations: w.iterations,
        frame_start: w.frame_start,
        frame_end: w.frame_end,
    }
}

/// The scene's gravity, steps and bake range.
pub struct WorldSet;

impl Operator for WorldSet {
    type Params = WorldParams;
    fn id() -> &'static str {
        "physics.world_set"
    }
    fn label() -> &'static str {
        "Physics World"
    }
    const KEEPS: bool = true;
    fn current(
        _ctx: &Context,
        doc: &Document,
        _given: &crate::PropertyMap,
    ) -> Option<Self::Params> {
        Some(world_params(&doc.physics))
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let w = PhysicsWorld {
            gravity: DVec3::from_array(params.gravity),
            wind: Some(DVec3::from_array(params.wind))
                .filter(|w| w.is_finite())
                .unwrap_or_default(),
            gusts: params.gusts.clamp(0.0, 1.0),
            substeps: params.substeps.clamp(1, 100),
            iterations: params.iterations.clamp(1, 100),
            frame_start: params.frame_start,
            frame_end: params.frame_end.max(params.frame_start),
        };
        if w == doc.document().physics {
            return Ok(OpResult::Cancelled);
        }
        doc.document_mut().physics = w;
        Ok(OpResult::Finished)
    }
}

/// Whether anything in the scene takes part in a simulation.
fn anything_physical(doc: &Document) -> bool {
    doc.objects().any(|(_, o)| !o.physics.is_empty())
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct BakeParams {
    /// A bake already made off the main thread, handed over by
    /// [`stage_bake`]. Zero, or one not staged, bakes here and now — which is
    /// what a script replaying this line does.
    #[param(hidden)]
    pub staged: u32,
    /// Which simulations: all, or one kind, the rest of the bake kept.
    #[param(variants("all", "rigid_body", "cloth_soft_body", "particles", "fluid"))]
    pub only: u32,
}

/// Bakes made elsewhere, waiting for the operator that puts them in.
static STAGED: std::sync::Mutex<Vec<Staged>> = std::sync::Mutex::new(Vec::new());

/// A bake waiting: its token, the result, and what it did.
type Staged = (u32, PhysicsCache, kreate_scene::physics::bake::BakeSummary);

/// Hands a bake made off the main thread to the next `physics.bake` that
/// names `token`, so it goes in as one undo step like any other.
pub fn stage_bake(
    token: u32,
    cache: PhysicsCache,
    summary: kreate_scene::physics::bake::BakeSummary,
) {
    let mut held = STAGED.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|(t, _, _)| *t != token);
    held.push((token, cache, summary));
}

/// Runs every simulation over the physics frame range and keeps the result.
pub struct Bake;

impl Operator for Bake {
    type Params = BakeParams;
    fn id() -> &'static str {
        "physics.bake"
    }
    fn label() -> &'static str {
        "Bake Physics"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        anything_physical(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let staged = {
            let mut held = STAGED.lock().unwrap_or_else(|e| e.into_inner());
            held.iter()
                .position(|(t, _, _)| *t == params.staged && params.staged != 0)
                .map(|i| held.remove(i))
        };
        let only = kreate_scene::physics::bake::BakeOnly::from_index(params.only);
        let (cache, summary) = match staged {
            Some((_, cache, summary)) => (cache, summary),
            None => kreate_scene::physics::bake::bake_only_with(doc.document(), only, |_, _| true)
                .expect("a bake that is never stopped finishes"),
        };
        if !only.made_any(&summary) {
            return Err(OpError::Failed(
                "nothing to bake: no active rigid body, robot, cloth, soft body, emitter, liquid domain or hair with Dynamic on"
                    .into(),
            ));
        }
        let d = doc.document_mut();
        // Rigid bodies the old bake moved go back first, when it is theirs
        // that is replaced.
        if matches!(
            only,
            kreate_scene::physics::bake::BakeOnly::All
                | kreate_scene::physics::bake::BakeOnly::Rigid
        ) {
            restore_rigid(d);
        }
        d.physics_cache = Arc::new(cache);
        let frame = d.playback.frame;
        d.animate(frame);
        Ok(OpResult::Finished)
    }
}

/// Puts every baked rigid body back where the bake found it.
fn restore_rigid(d: &mut Document) {
    let cache = d.physics_cache.clone();
    for track in &cache.rigid {
        if let (Some(id), Some(first)) = (d.object_by_uid(track.object), track.frames.first()) {
            if let Some(o) = d.object_mut(id) {
                o.transform = *first;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct FreeBakeParams {
    /// Which simulations' bake: all, or one kind, the rest kept.
    #[param(variants("all", "rigid_body", "cloth_soft_body", "particles", "fluid"))]
    pub only: u32,
}

/// Throws the bake away; rigid bodies go back to where they started.
pub struct FreeBake;

impl Operator for FreeBake {
    type Params = FreeBakeParams;
    fn id() -> &'static str {
        "physics.free_bake"
    }
    fn label() -> &'static str {
        "Free Bake"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.physics_cache.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        use kreate_scene::physics::bake::BakeOnly;
        if doc.document().physics_cache.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let only = BakeOnly::from_index(params.only);
        let d = doc.document_mut();
        if matches!(only, BakeOnly::All | BakeOnly::Rigid) {
            restore_rigid(d);
        }
        d.physics_cache = Arc::new(match only {
            BakeOnly::All => PhysicsCache::default(),
            kind => kind.freed(&d.physics_cache),
        });
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct BakeToKeysParams {}

/// Turns the baked rigid bodies and robots into keyframes — a key every frame
/// — and stops them being either, as Blender's Bake To Keyframes does: what
/// reads curves (glTF, the graph editor) then has the motion.
pub struct BakeToKeys;

impl Operator for BakeToKeys {
    type Params = BakeToKeysParams;
    fn id() -> &'static str {
        "physics.bake_to_keys"
    }
    fn label() -> &'static str {
        "Bake to Keyframes"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.physics_cache.rigid.is_empty()
    }
    fn execute(
        _params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let cache = doc.document().physics_cache.clone();
        if cache.rigid.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        for track in &cache.rigid {
            let Some(id) = d.object_by_uid(track.object) else {
                continue;
            };
            let action = super::anim::object_action(d, id);
            let Some(action) = action.and_then(|a| d.action_mut(a)) else {
                continue;
            };
            // The angles nearest those of the frame before, so a tumbling body
            // does not spin back round between two keys.
            let mut euler = DVec3::ZERO;
            for (k, t) in track.frames.iter().enumerate() {
                let frame = (cache.start + k as i32) as f64;
                euler = animation::nearest_euler(t.rotation, euler);
                for axis in 0..3u8 {
                    action.curve_mut("location", axis).insert(
                        frame,
                        t.translation[axis as usize],
                        Interpolation::Linear,
                    );
                    action.curve_mut("rotation_euler", axis).insert(
                        frame,
                        euler[axis as usize],
                        Interpolation::Linear,
                    );
                }
            }
            if let Some(o) = d.object_mut(id) {
                o.physics.rigid = None;
            }
            // A robot's joints have the keys now: neither the physics nor an
            // armature is to move them after.
            if let Some(root) = d.machine_root(id) {
                if d.object(root).is_some_and(|o| o.physics.robot.is_some()) {
                    if let Some(o) = d.object_mut(root) {
                        o.physics.robot = None;
                    }
                }
                if let Some(o) = d.robot_rig(root).and_then(|rig| d.object_mut(rig)) {
                    o.robot = None;
                }
            }
        }
        let mut rest = (*cache).clone();
        rest.rigid.clear();
        d.physics_cache = Arc::new(rest);
        let frame = d.playback.frame;
        d.animate(frame);
        Ok(OpResult::Finished)
    }
}
