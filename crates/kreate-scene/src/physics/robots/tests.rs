use std::sync::Arc;

use super::super::bake::bake;
use super::super::{BodyKind, RigidBody};
use super::*;
use crate::animation::Interpolation;
use crate::document::{Object, ObjectData};
use crate::robot::Inertial;

fn add(doc: &mut Document, name: &str, size: DVec3, at: DVec3, on: Option<ObjectId>) -> ObjectId {
    let mut mesh = kreate_mesh::primitives::cube(1.0);
    for p in mesh.positions_mut() {
        *p = (p.as_dvec3() * size).as_vec3();
    }
    let mesh = doc.add_mesh(mesh);
    let id = doc.add_object(Object::new(name, ObjectData::Mesh(mesh)));
    doc.object_mut(id).unwrap().transform.translation = at;
    if let Some(on) = on {
        doc.set_parent(id, Some(on)).unwrap();
        let o = doc.object_mut(id).unwrap();
        o.parent_inverse = DAffine3::IDENTITY;
        o.transform.translation = at;
    }
    id
}

fn joint(doc: &mut Document, name: &str, on: ObjectId, rest: DTransform, j: Joint) -> ObjectId {
    let id = doc.add_object(Object::new(name, ObjectData::Empty));
    doc.set_parent(id, Some(on)).unwrap();
    let o = doc.object_mut(id).unwrap();
    o.parent_inverse = DAffine3::IDENTITY;
    o.transform = rest;
    o.robot = Some(RobotPart::Joint(Joint { rest, ..j }));
    id
}

fn at(p: DVec3, rot: DQuat) -> DTransform {
    DTransform {
        translation: p,
        rotation: rot,
        scale: DVec3::ONE,
    }
}

/// A joint whose Z lies along the world's Y.
fn across() -> DQuat {
    DQuat::from_rotation_x(-std::f64::consts::FRAC_PI_2)
}

/// A post with an arm a metre long on it, level, that swings up and down.
fn arm(doc: &mut Document) -> (ObjectId, ObjectId, ObjectId) {
    doc.physics.frame_start = 1;
    doc.physics.frame_end = 49;
    doc.design.density = 500.0;
    let post = add(doc, "Post", DVec3::new(0.2, 0.2, 1.0), DVec3::Z * 0.5, None);
    let shoulder = joint(
        doc,
        "Shoulder",
        post,
        at(DVec3::new(0.0, 0.0, 0.5), across()),
        Joint {
            kind: JointKind::Revolute,
            lower: -1.5,
            upper: 1.5,
            ..Joint::default()
        },
    );
    // Along the joint's X; its own Z is level too.
    let bar = add(
        doc,
        "Bar",
        DVec3::new(1.0, 0.1, 0.1),
        DVec3::X * 0.5,
        Some(shoulder),
    );
    doc.object_mut(post).unwrap().physics.robot = Some(RobotBody::default());
    (post, shoulder, bar)
}

fn angle(doc: &Document, id: ObjectId) -> f64 {
    let o = doc.object(id).unwrap();
    let Some(RobotPart::Joint(j)) = &o.robot else {
        panic!()
    };
    j.position_of(&o.transform)
}

fn play(doc: &mut Document, frame: f64) {
    doc.playback.frame = frame;
    doc.animate(frame);
}

fn baked(doc: &mut Document) {
    let (cache, summary) = bake(doc);
    assert_eq!(summary.rigid, 1);
    doc.physics_cache = Arc::new(cache);
}

/// With motors as strong as it takes, a robot does what its keys say, and is
/// where they had it when the bake is let go.
#[test]
fn a_robot_follows_its_keys() {
    let mut doc = Document::new();
    let (_, shoulder, bar) = arm(&mut doc);
    let action = doc.add_action(crate::animation::Action::new("Swing"));
    {
        let a = doc.action_mut(action).unwrap();
        // About the joint's own Z, its angles taken as the object keeps them.
        for (frame, by) in [(1.0, 0.0), (25.0, -0.8), (49.0, -0.8)] {
            let q = across() * DQuat::from_rotation_z(by);
            let (z, y, x) = q.to_euler(kreate_math::glam::EulerRot::ZYX);
            for (axis, v) in [x, y, z].into_iter().enumerate() {
                a.curve_mut("rotation_euler", axis as u8)
                    .insert(frame, v, Interpolation::Linear);
            }
        }
    }
    doc.object_mut(shoulder).unwrap().action = Some(action);
    play(&mut doc, 13.0);
    let keyed = angle(&doc, shoulder);
    assert!((-0.6..-0.2).contains(&keyed), "{keyed}");
    baked(&mut doc);
    play(&mut doc, 13.0);
    let there = angle(&doc, shoulder);
    assert!((there - keyed).abs() < 0.03, "{there} against {keyed}");
    play(&mut doc, 49.0);
    assert!((angle(&doc, shoulder) + 0.8).abs() < 0.002);
    let end = doc.world_transform(bar).translation;
    let should = DVec3::new(0.5 * 0.8f64.cos(), 0.0, 1.0 + 0.5 * 0.8f64.sin());
    assert!(end.distance(should) < 0.002, "{end}");
}

/// A motor too weak for the arm lets it down as far as it must; a loose joint
/// goes to its limit, and one that is held stays where the user put it.
#[test]
fn a_robot_is_as_strong_as_it_says() {
    let ends = |change: &dyn Fn(&mut Joint)| {
        let mut doc = Document::new();
        let (_, shoulder, _) = arm(&mut doc);
        let o = doc.object_mut(shoulder).unwrap();
        let Some(RobotPart::Joint(j)) = &mut o.robot else {
            panic!()
        };
        j.damping = 2.0;
        change(j);
        baked(&mut doc);
        play(&mut doc, 49.0);
        let first = angle(&doc, shoulder);
        // Again, from where playback left it: the same.
        let (again, _) = bake(&doc);
        assert_eq!(again, *doc.physics_cache);
        first
    };
    // Five kilograms half a metre out: 24.5 N·m.
    assert!(ends(&|_| {}).abs() < 1e-3);
    assert!(ends(&|j| j.effort = 30.0).abs() < 1e-3);
    // Down to where what is left of its weight's pull is what the motor has.
    let weak = ends(&|j| j.effort = 5.0);
    let should = (5.0f64 / (5.0 * 0.5 * 9.81)).acos();
    assert!((weak - should).abs() < 0.03, "{weak} against {should}");
    let loose = ends(&|j| j.loose = true);
    assert!((loose - 1.5).abs() < 0.01, "{loose}");
}

/// A free robot falls, lands on its feet and pushes what is in its way; its
/// parts stay together wherever it goes.
#[test]
fn a_free_robot_stands_on_the_floor() {
    let mut doc = Document::new();
    let (post, shoulder, bar) = arm(&mut doc);
    let floor = add(
        &mut doc,
        "Floor",
        DVec3::new(20.0, 20.0, 1.0),
        DVec3::Z * -0.5,
        None,
    );
    doc.object_mut(floor).unwrap().physics.rigid = Some(RigidBody {
        kind: BodyKind::Passive,
        shape: CollisionShape::Box,
        ..RigidBody::default()
    });
    // A foot wide enough to stand on with the arm out to one side.
    add(
        &mut doc,
        "Foot",
        DVec3::new(1.4, 0.8, 0.1),
        DVec3::Z * -0.45,
        Some(post),
    );
    let o = doc.object_mut(post).unwrap();
    o.transform.translation.z = 1.0;
    o.transform.scale = DVec3::splat(1.0);
    o.physics.robot = Some(RobotBody {
        free: true,
        ..RobotBody::default()
    });
    baked(&mut doc);
    play(&mut doc, 1.0);
    assert!((doc.world_transform(post).translation.z - 1.0).abs() < 1e-9);
    play(&mut doc, 49.0);
    let stands = doc.world_transform(post).translation;
    assert!((stands - DVec3::Z * 0.5).length() < 0.01, "{stands}");
    assert!(angle(&doc, shoulder).abs() < 0.01);
    let hand = doc.world_transform(bar).translation;
    assert!(
        hand.distance(DVec3::new(0.5, 0.0, 1.0)) < 0.02,
        "the bar is at {hand}"
    );
}

/// A robot's arm sweeps a crate along the floor, and the crate goes no
/// further than it is swept.
#[test]
fn a_robot_pushes_what_is_in_its_way() {
    let mut doc = Document::new();
    let post = add(
        &mut doc,
        "Post",
        DVec3::new(0.2, 0.2, 0.4),
        DVec3::Z * 0.2,
        None,
    );
    (doc.physics.frame_start, doc.physics.frame_end) = (1, 49);
    let slide = joint(
        &mut doc,
        "Rail",
        post,
        at(
            DVec3::ZERO,
            DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2),
        ),
        Joint {
            kind: JointKind::Prismatic,
            upper: 2.0,
            ..Joint::default()
        },
    );
    add(
        &mut doc,
        "Pusher",
        DVec3::new(0.3, 0.3, 0.1),
        DVec3::Z * 0.3,
        Some(slide),
    );
    for (name, size, place, kind) in [
        ("Floor", 20.0, DVec3::Z * -0.5, BodyKind::Passive),
        ("Crate", 0.4, DVec3::new(0.7, 0.0, 0.2), BodyKind::Active),
    ] {
        let high = if name == "Floor" { 1.0 } else { size };
        let id = add(&mut doc, name, DVec3::new(size, size, high), place, None);
        doc.object_mut(id).unwrap().physics.rigid = Some(RigidBody {
            kind,
            shape: CollisionShape::Box,
            mass: 10.0,
            ..RigidBody::default()
        });
    }
    doc.object_mut(post).unwrap().physics.robot = Some(RobotBody::default());
    let action = doc.add_action(crate::animation::Action::new("Push"));
    let curve = doc.action_mut(action).unwrap().curve_mut("location", 0);
    curve.insert(1.0, 0.0, Interpolation::Linear);
    curve.insert(25.0, 1.0, Interpolation::Linear);
    doc.object_mut(slide).unwrap().action = Some(action);
    let (cache, summary) = bake(&doc);
    assert_eq!(summary.rigid, 2);
    doc.physics_cache = Arc::new(cache);
    play(&mut doc, 49.0);
    let crate_id = doc
        .objects()
        .find(|(_, o)| o.name == "Crate")
        .map(|(id, _)| id)
        .unwrap();
    let p = doc.world_transform(crate_id).translation;
    // The pusher's face is 0.35 past the rail's 1.0 and the crate's middle 0.2
    // past that; let go at a metre a second it slides v² / 2 μ g further.
    let should = 1.55 + 1.0 / (2.0 * 0.5 * 9.81);
    assert!((p.x - should).abs() < 0.02, "{p}");
    assert!((angle(&doc, slide) - 1.0).abs() < 0.01);
}

/// A robot's bones say where its joints are meant to be; the bake says where
/// they are.
#[test]
fn a_baked_robot_is_not_pulled_back_by_its_armature() {
    let mut doc = Document::new();
    let (post, shoulder, _) = arm(&mut doc);
    doc.object_mut(post).unwrap().robot = Some(RobotPart::Link { inertial: None });
    if let Some(RobotPart::Joint(j)) = &mut doc.object_mut(shoulder).unwrap().robot {
        j.loose = true;
        j.damping = 2.0;
    }
    doc.rig_robot(post).unwrap();
    doc.sync_robot_rigs();
    assert!(angle(&doc, shoulder).abs() < 1e-6);
    baked(&mut doc);
    play(&mut doc, 49.0);
    assert!((angle(&doc, shoulder) - 1.5).abs() < 0.01);
    // Let go, it is where its bones have it again.
    doc.physics_cache = Arc::default();
    doc.sync_robot_rigs();
    assert!(angle(&doc, shoulder).abs() < 1e-6);
}

/// What a link is said to weigh is what it weighs, and its meshes nothing on
/// top; its collision shapes are what it hits with.
#[test]
fn a_link_weighs_what_its_description_says() {
    let mut doc = Document::new();
    let (post, shoulder, bar) = arm(&mut doc);
    doc.object_mut(bar).unwrap().robot = Some(RobotPart::Link {
        inertial: Some(Inertial {
            origin: at(DVec3::X * 0.1, across()),
            mass: 3.0,
            inertia: [0.1, 0.0, 0.0, 0.2, 0.0, 0.3],
        }),
    });
    let (_, _) = (post, shoulder);
    let hit = add(&mut doc, "Hit", DVec3::splat(0.05), DVec3::X, Some(bar));
    doc.object_mut(hit).unwrap().robot = Some(RobotPart::Collision);
    let mut world = RigidWorld::new(DVec3::ZERO, 10);
    let mut eval = ModifierCache::new();
    let robots = gather(&doc, &mut eval, &EvalCtx::still(), &mut world);
    assert_eq!((robots.len(), world.machines.len()), (1, 1));
    let limb = world.machines[0].limb(1);
    assert!((limb.mass - 3.0).abs() < 1e-12, "{}", limb.mass);
    assert!(
        limb.centre.distance(DVec3::X * 0.6) < 1e-9,
        "{}",
        limb.centre
    );
    // Its Y and Z change places with the turn.
    let d = limb.inertia;
    assert!((d.x_axis.x - 0.1).abs() < 1e-4 && (d.y_axis.y - 0.3).abs() < 1e-4);
    // The post, and the small box on the bar's end; not the bar.
    assert_eq!(world.bodies.len(), 2);
    assert!(world.bodies[1].pos.distance(DVec3::new(1.5, 0.0, 1.0)) < 1e-6);
}
