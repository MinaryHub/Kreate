//! Sculpting what is seen: a body in its pose, a face with a shape key on it.
//! What the brush is said to touch is where the surface shows, and what
//! changes is what is stored — or the key, and never the basis with it.

use std::sync::Arc;

use kreate_math::{DQuat, DVec3, Vec3};
use kreate_mesh::attribute::{AttrData, Domain};
use kreate_ops::operator::Context;
use kreate_ops::{History, Mode, OpError, OperatorRegistry, PropertyMap, PropertyValue as V};
use kreate_scene::armature::{Armature, Bone};
use kreate_scene::document::{Object, ObjectData, ObjectId};
use kreate_scene::modifier::{EvalCtx, ModifierCache};
use kreate_scene::Document;

struct Bench {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
    ctx: Context,
    id: ObjectId,
}

impl Bench {
    fn new(doc: Document, id: ObjectId) -> Self {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        let mut b = Self {
            registry,
            history: History::new(),
            doc,
            ctx: Context::default(),
            id,
        };
        b.doc.selection.add(id);
        b.doc.selection.active = Some(id);
        b
    }

    fn run(&mut self, op: &str, params: &[(&'static str, V)]) -> Result<(), OpError> {
        let mut p = PropertyMap::new();
        for (k, v) in params {
            p.set(k, v.clone());
        }
        self.history
            .dispatch(&self.registry, &mut self.doc, &self.ctx, op, &p)
            .map(|_| ())
    }

    fn stored(&self) -> Vec<Vec3> {
        let mesh = self.doc.object(self.id).and_then(|o| o.mesh()).unwrap();
        self.doc.mesh(mesh).unwrap().positions().to_vec()
    }

    fn seen(&self) -> Vec<Vec3> {
        ModifierCache::new()
            .evaluated(&self.doc, self.id, &EvalCtx::still())
            .unwrap()
            .positions()
            .to_vec()
    }
}

/// A sheet four wide in X and Y, its right half following one bone and its
/// left the other, and the right bone turned up: the sheet's right half stands
/// along +Z, its left lies along −X as it was made.
fn folded(volume: bool) -> Bench {
    let mut doc = Document::new();
    let mut mesh = kreate_mesh::primitives::grid(4.0, 32, 32);
    for (bone, side) in [("Right", 1.0f32), ("Left", -1.0)] {
        let weights: Vec<f32> = mesh
            .positions()
            .iter()
            .map(|p| ((p.x * side + 0.25) / 0.5).clamp(0.0, 1.0))
            .collect();
        mesh.attributes_mut().insert(
            &kreate_scene::skin::weight_layer(bone),
            Domain::Point,
            AttrData::F32(Arc::new(weights)),
        );
    }
    let mesh = doc.add_mesh(mesh);
    let mut sheet = Object::new("Sheet", ObjectData::Mesh(mesh));
    // Not where it was made, so that a space mistaken for another shows.
    sheet.transform.translation = DVec3::new(3.0, 1.0, 0.0);
    let id = doc.add_object(sheet);

    let mut a = Armature::new("Arms");
    a.bones[0].name = "Right".into();
    a.bones[0].head = DVec3::ZERO;
    a.bones[0].tail = DVec3::X * 2.0;
    a.add_bone(Bone {
        name: "Left".into(),
        head: DVec3::ZERO,
        tail: DVec3::X * -2.0,
        ..Default::default()
    });
    let turned = DQuat::from_rotation_y(-std::f64::consts::FRAC_PI_2);
    let rest = DQuat::from_mat3(&a.bones[0].rest().matrix3);
    let arms = doc.add_armature(a);
    let mut rig = Object::new("Rig", ObjectData::Armature(arms));
    rig.transform.translation = DVec3::new(3.0, 1.0, 0.0);
    rig.pose.entry("Right").transform.rotation = rest.inverse() * turned * rest;
    let rig = doc.add_object(rig);
    let uid = doc.object_uid(rig);
    let o = doc.object_mut(id).unwrap();
    o.skin = uid;
    o.preserve_volume = volume;
    Bench::new(doc, id)
}

/// Which vertices moved, and how far each.
fn moved(before: &[Vec3], after: &[Vec3]) -> Vec<(usize, Vec3)> {
    let all = before.iter().zip(after).enumerate();
    all.map(|(i, (a, b))| (i, *b - *a))
        .filter(|(_, d)| d.length() > 1e-6)
        .collect()
}

#[test]
fn a_brush_on_a_body_in_a_pose_works_where_it_touches() {
    for volume in [false, true] {
        let mut b = folded(volume);
        let (rest, was) = (b.stored(), b.seen());
        let raised = was.iter().map(|p| p.z).fold(f32::MIN, f32::max);
        assert!(
            (raised - 2.0).abs() < 1e-4,
            "the right half stands: {raised}"
        );
        // On the standing half, a metre up: at rest nothing is anywhere near.
        b.run(
            "sculpt.stroke",
            &[
                ("dabs", V::Floats(vec![0.0, 0.0, 1.0, 0.4])),
                ("strength", V::Float(1.0)),
            ],
        )
        .unwrap();
        let now = b.seen();
        let changed = moved(&was, &now);
        assert!(changed.len() > 10, "nothing was under the brush");
        for (i, d) in &changed {
            let at = was[*i];
            assert!(at.distance(Vec3::Z) < 0.4, "changed far off, at {at}");
            // Square to the standing sheet, which is along X.
            assert!(
                d.x.abs() > 0.0 && d.y.abs() < 1e-5 && d.z.abs() < 1e-5,
                "{d}"
            );
        }
        // Stored, it is the same bump on the sheet lying flat.
        for (i, d) in moved(&rest, &b.stored()) {
            assert!(rest[i].distance(Vec3::X) < 0.4, "{}", rest[i]);
            assert!(
                d.z.abs() > 0.0 && d.x.abs() < 1e-5 && d.y.abs() < 1e-5,
                "{d}"
            );
        }
        // And taken back in one step, to the last bit.
        assert!(b.history.undo(&mut b.doc));
        assert_eq!(b.stored(), rest);
    }
}

#[test]
fn symmetry_on_a_body_in_a_pose_finds_the_other_hand_where_it_is() {
    for (brush, grab) in [(0u32, [0.0; 3]), (2, [-0.2, 0.1, 0.05])] {
        let mut b = folded(false);
        let (rest, was) = (b.stored(), b.seen());
        b.run(
            "sculpt.stroke",
            &[
                ("brush", V::Enum(brush)),
                ("dabs", V::Floats(vec![0.0, 0.5, 1.0, 0.4])),
                ("grab", V::Vec3(grab)),
                ("strength", V::Float(1.0)),
                ("mirror_x", V::Bool(true)),
            ],
        )
        .unwrap();
        let changed = moved(&was, &b.seen());
        let other = Vec3::new(-1.0, 0.5, 0.0);
        let (here, there): (Vec<_>, Vec<_>) = changed
            .iter()
            .partition(|(i, _)| was[*i].distance(Vec3::new(0.0, 0.5, 1.0)) < 0.4);
        assert!(here.len() > 10 && here.len() == there.len());
        assert!(there.iter().all(|(i, _)| was[*i].distance(other) < 0.4));
        // At rest the two sides are each other's image.
        let stored = b.stored();
        for (i, p) in stored.iter().enumerate() {
            let twin = Vec3::new(-rest[i].x, rest[i].y, rest[i].z);
            let j = rest.iter().position(|q| q.distance(twin) < 1e-5).unwrap();
            let image = Vec3::new(-p.x, p.y, p.z);
            assert!(
                stored[j].distance(image) < 1e-5,
                "{} and {image}",
                stored[j]
            );
        }
    }
}

#[test]
fn a_region_said_in_the_world_is_found_on_a_body_in_a_pose() {
    let mut b = folded(false);
    let (rest, was) = (b.stored(), b.seen());
    // The object stands at (3, 1, 0).
    b.run(
        "sculpt.deform_region",
        &[
            ("action", V::Enum(2)),
            ("center", V::Vec3([3.0, 1.0, 1.0])),
            ("radius", V::Float(0.4)),
            ("offset", V::Vec3([0.1, 0.0, 0.0])),
            ("mirror_x", V::Bool(true)),
        ],
    )
    .unwrap();
    let now = b.seen();
    let at = |p: Vec3| was.iter().position(|q| q.distance(p) < 1e-4).unwrap();
    let up = at(Vec3::Z);
    assert!((now[up] - was[up] - Vec3::X * 0.1).length() < 1e-4);
    // Toward +X off the standing half is down off the lying one's top — the
    // sheet's own underside on both.
    let flat = at(-Vec3::X);
    assert!(
        (now[flat] - was[flat] + Vec3::Z * 0.1).length() < 1e-4,
        "{}",
        now[flat] - was[flat]
    );
    assert_eq!(moved(&rest, &b.stored()).len(), moved(&was, &now).len());

    // A crease the same way, and a miss says where the surface is seen.
    b.run(
        "sculpt.crease_path",
        &[
            ("points", V::Floats(vec![3.0, 0.7, 1.5, 3.0, 1.3, 1.5])),
            ("radius", V::Float(0.2)),
            ("depth", V::Float(0.05)),
        ],
    )
    .unwrap();
    assert!(!moved(&now, &b.seen()).is_empty());
    let said = b.run(
        "sculpt.deform_region",
        &[
            ("center", V::Vec3([5.0, 1.0, 0.0])),
            ("radius", V::Float(0.1)),
        ],
    );
    let said = said.unwrap_err().to_string();
    assert!(said.contains("nothing of the mesh lies within"), "{said}");
}

/// A ball with a key, active, as adding one leaves it.
fn ball_with_a_key() -> Bench {
    let mut doc = Document::new();
    let id = doc.add_mesh_object("Face", kreate_mesh::primitives::uv_sphere(1.0, 32, 16));
    let mut b = Bench::new(doc, id);
    b.run("object.shape_key_add", &[("name", V::Text("Smile".into()))])
        .unwrap();
    b
}

fn turned_up(b: &mut Bench, value: f64) -> Vec<Vec3> {
    b.run(
        "object.shape_key_set",
        &[
            ("name", V::Text("Smile".into())),
            ("value", V::Float(value)),
        ],
    )
    .unwrap();
    b.seen()
}

#[test]
fn what_is_shaped_with_a_key_active_goes_into_the_key() {
    let lines: [(&str, Vec<(&'static str, V)>); 3] = [
        (
            "sculpt.stroke",
            vec![
                ("dabs", V::Floats(vec![1.0, 0.0, 0.0, 0.4])),
                ("strength", V::Float(1.0)),
            ],
        ),
        (
            "sculpt.deform_region",
            vec![
                ("center", V::Vec3([1.0, 0.0, 0.0])),
                ("radius", V::Float(0.4)),
                ("amount", V::Float(0.05)),
            ],
        ),
        (
            "sculpt.crease_path",
            vec![
                ("points", V::Floats(vec![1.0, -0.2, 0.0, 1.0, 0.2, 0.0])),
                ("radius", V::Float(0.3)),
                ("depth", V::Float(0.05)),
            ],
        ),
    ];
    for (op, params) in lines {
        // With the mesh as it is stored, and with the key traded into it, as
        // edit mode has it.
        for traded in [false, true] {
            let mut b = ball_with_a_key();
            let basis = b.stored();
            if traded {
                b.run("object.shape_key_edit", &[("enter", V::Bool(true))])
                    .unwrap();
            }
            b.run(op, &params).unwrap();
            if traded {
                b.run("object.shape_key_edit", &[("enter", V::Bool(false))])
                    .unwrap();
            }
            assert_eq!(b.stored(), basis, "{op} changed the basis");
            assert_eq!(turned_up(&mut b, 0.0), basis);
            let full = moved(&basis, &turned_up(&mut b, 1.0));
            assert!(!full.is_empty(), "{op} did nothing to the key");
            let half = moved(&basis, &turned_up(&mut b, 0.5));
            for ((i, a), (j, h)) in full.iter().zip(&half) {
                assert!(i == j && (*a * 0.5 - *h).length() < 1e-6);
            }
        }
    }
    // The basis made active is what is shaped then, and the key goes with it.
    let mut b = ball_with_a_key();
    b.run("object.shape_key_set_active", &[]).unwrap();
    let basis = b.stored();
    b.run(
        "sculpt.stroke",
        &[("dabs", V::Floats(vec![1.0, 0.0, 0.0, 0.4]))],
    )
    .unwrap();
    assert!(!moved(&basis, &b.stored()).is_empty());
}

#[test]
fn keys_are_chosen_and_added_while_sculpting() {
    let mut b = ball_with_a_key();
    let basis = b.stored();
    b.ctx.mode = Mode::from_tag("sculpt").unwrap();
    // What is seen while it is sculpted: the active key all the way on.
    let shaped = |b: &Bench| match kreate_scene::stance::Stance::of(&b.doc, b.id) {
        Some(stance) => stance.mesh().positions().to_vec(),
        None => b.stored(),
    };
    let active = |b: &Bench| b.doc.object(b.id).unwrap().active_shape.clone();
    let dab = |b: &mut Bench, x: f64| {
        b.run(
            "sculpt.stroke",
            &[
                ("dabs", V::Floats(vec![x, 0.0, 0.0, 0.4])),
                ("strength", V::Float(1.0)),
            ],
        )
        .unwrap();
    };
    dab(&mut b, 1.0);
    let smile = shaped(&b);
    assert_ne!(smile, basis);
    // Another key, which begins at the basis and is what is seen at once.
    b.run("object.shape_key_add", &[("name", V::Text("Frown".into()))])
        .unwrap();
    assert_eq!(active(&b).as_deref(), Some("Frown"));
    assert_eq!(shaped(&b), basis);
    dab(&mut b, -1.0);
    let frown = shaped(&b);
    // Back to the first, as it was left; to the basis; and out.
    b.run(
        "object.shape_key_set_active",
        &[("name", V::Text("Smile".into()))],
    )
    .unwrap();
    assert_eq!(shaped(&b), smile);
    b.run("object.shape_key_set_active", &[]).unwrap();
    assert_eq!((active(&b), shaped(&b)), (None, basis.clone()));
    b.run(
        "object.shape_key_set_active",
        &[("name", V::Text("Frown".into()))],
    )
    .unwrap();
    assert_eq!(shaped(&b), frown);
    b.run(
        "object.shape_key_remove",
        &[("name", V::Text("Frown".into()))],
    )
    .unwrap();
    assert_eq!(active(&b).as_deref(), Some("Smile"));
    assert_eq!(shaped(&b), smile);
    // The mesh itself was the basis all the while: what is saved is right.
    assert_eq!(b.stored(), basis);
    assert!(b.doc.object(b.id).unwrap().editing_shape.is_none());
}

#[test]
fn a_surface_is_not_cut_anew_under_a_key() {
    let mut b = ball_with_a_key();
    let dabs = ("dabs", V::Floats(vec![1.0, 0.0, 0.0, 0.4]));
    for sculpting in [false, true] {
        if sculpting {
            b.run("object.shape_key_edit", &[("enter", V::Bool(true))])
                .unwrap();
        }
        let before = b.stored();
        for (op, params) in [
            (
                "sculpt.stroke",
                vec![dabs.clone(), ("dyntopo", V::Bool(true))],
            ),
            ("sculpt.voxel_remesh", vec![("voxel_size", V::Float(0.1))]),
            ("sculpt.quad_remesh", vec![("faces", V::Int(400))]),
        ] {
            let said = b.run(op, &params).unwrap_err().to_string();
            assert!(said.contains("Smile"), "{op}: {said}");
            assert_eq!(b.stored(), before);
        }
    }
    // A key whose layer went some other way is let go of, not held for good.
    let mesh = b.doc.object(b.id).and_then(|o| o.mesh()).unwrap();
    b.doc
        .mesh_mut(mesh)
        .unwrap()
        .attributes_mut()
        .remove("shape:Smile");
    b.run("object.shape_key_edit", &[("enter", V::Bool(false))])
        .unwrap();
    assert!(b.doc.object(b.id).unwrap().editing_shape.is_none());
}

#[test]
fn a_body_cut_finer_in_its_pose_stays_as_it_is_seen() {
    let mut b = folded(false);
    let was = b.seen();
    b.run(
        "sculpt.stroke",
        &[
            ("dabs", V::Floats(vec![0.0, 0.0, 1.0, 0.4])),
            ("dyntopo", V::Bool(true)),
            ("detail", V::Float(0.1)),
        ],
    )
    .unwrap();
    let now = b.seen();
    assert!(now.len() > was.len() + 100, "{} vertices", now.len());
    let top = now.iter().map(|p| p.z).fold(f32::MIN, f32::max);
    assert!((top - 2.0).abs() < 1e-4, "it fell out of its pose: {top}");
}
