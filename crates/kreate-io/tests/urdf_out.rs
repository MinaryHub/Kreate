//! An assembly written as a robot description moves as it does in Kreate, and
//! says what a simulator has to know.

use std::path::Path;

use kreate_io::ir::ImportScene;
use kreate_io::urdf::{parse_urdf, write_urdf, WrittenRobot, NO_BOUND};
use kreate_math::{DAffine3, DQuat, DTransform, DVec3};
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::physics::RobotBody;
use kreate_scene::robot::{Joint, JointKind, Mimic, RobotPart};
use kreate_scene::{Document, ObjectId};

fn part(
    doc: &mut Document,
    name: &str,
    size: DVec3,
    on: Option<ObjectId>,
    at: DTransform,
) -> ObjectId {
    let mut mesh = kreate_mesh::primitives::cube(1.0);
    for p in mesh.positions_mut() {
        *p = (p.as_dvec3() * size).as_vec3();
    }
    let mesh = doc.add_mesh(mesh);
    put(doc, Object::new(name, ObjectData::Mesh(mesh)), on, at)
}

fn put(doc: &mut Document, object: Object, on: Option<ObjectId>, at: DTransform) -> ObjectId {
    let id = doc.add_object(object);
    if let Some(on) = on {
        doc.set_parent(id, Some(on)).unwrap();
    }
    let o = doc.object_mut(id).unwrap();
    o.parent_inverse = DAffine3::IDENTITY;
    o.transform = at;
    id
}

fn joint(doc: &mut Document, name: &str, on: ObjectId, at: DTransform, j: Joint) -> ObjectId {
    let mut o = Object::new(name, ObjectData::Empty);
    o.robot = Some(RobotPart::Joint(Joint { rest: at, ..j }));
    put(doc, o, Some(on), at)
}

fn at(x: f64, y: f64, z: f64, turn: DQuat) -> DTransform {
    DTransform {
        translation: DVec3::new(x, y, z),
        rotation: turn,
        scale: DVec3::ONE,
    }
}

fn read(written: &WrittenRobot) -> Document {
    let load = |p: &Path| -> Result<ImportScene, String> {
        let name = p.display().to_string().replace('\\', "/");
        let (_, bytes) = written
            .files
            .iter()
            .find(|(n, _)| name.ends_with(n.as_str()))
            .ok_or("no such file")?;
        kreate_io::stl::parse_stl(
            bytes,
            &kreate_io::stl::StlOptions {
                unit_scale: 1.0,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())
    };
    // The meshes are looked for on the disk before they are asked for.
    let dir = std::env::temp_dir().join(format!(
        "kreate-urdf-out-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    for (path, bytes) in &written.files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    let scene = parse_urdf(&written.urdf, &dir, &load).expect("reads back");
    let _ = std::fs::remove_dir_all(&dir);
    for note in &scene.source.notes {
        let lost = matches!(note, kreate_io::LossyNote::Unsupported { .. });
        assert!(!lost, "{note:?}");
    }
    let mut doc = Document::new();
    kreate_io::build_into(&scene, &mut doc);
    doc
}

fn named(doc: &Document, name: &str) -> ObjectId {
    doc.objects()
        .find(|(_, o)| o.name == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn joint_of(doc: &Document, name: &str) -> Joint {
    match &doc.object(named(doc, name)).unwrap().robot {
        Some(RobotPart::Joint(j)) => j.clone(),
        other => panic!("{name}: {other:?}"),
    }
}

fn pose(doc: &mut Document, name: &str, positions: &[f64]) {
    let to = joint_of(doc, name).place_all(positions);
    let id = named(doc, name);
    doc.object_mut(id).unwrap().transform = to;
}

/// Every seen corner of the whole document, in the world.
fn corners(doc: &Document) -> Vec<DVec3> {
    let mut out: Vec<DVec3> = doc
        .objects()
        .filter(|(_, o)| o.visible)
        .filter_map(|(id, o)| Some((id, doc.mesh(o.mesh()?)?)))
        .flat_map(|(id, m)| {
            let w = doc.world_transform(id);
            let of = m.positions().iter();
            of.map(move |p| w.transform_point3(p.as_dvec3()))
                .collect::<Vec<_>>()
        })
        .collect();
    let key = |p: &DVec3| (p.to_array()).map(|v| (v * 1e3).round() as i64);
    out.sort_by_key(key);
    out.dedup_by(|a, b| a.distance(*b) < 1e-4);
    out
}

fn same(a: &Document, b: &Document, what: &str) {
    let (a, b) = (corners(a), corners(b));
    assert_eq!(a.len(), b.len(), "{what}");
    for p in &a {
        let near = b.iter().map(|q| p.distance(*q)).fold(f64::MAX, f64::min);
        assert!(near < 1e-4, "{what}: {p} is {near} from anything");
    }
}

/// A plate standing askew, with one joint of `j`'s kind on it, off to one side
/// of the part it carries.
fn machine(j: Joint) -> Document {
    let mut doc = Document::new();
    let plate = part(
        &mut doc,
        "Plate",
        DVec3::new(1.0, 0.8, 0.1),
        None,
        DTransform::default(),
    );
    let turned = DQuat::from_rotation_x(0.7) * DQuat::from_rotation_y(-0.4);
    let knee = joint(&mut doc, "Knee", plate, at(0.3, 0.1, 0.2, turned), j);
    let set = DQuat::from_rotation_z(0.5) * DQuat::from_rotation_x(1.1);
    part(
        &mut doc,
        "Shin",
        DVec3::new(0.1, 0.2, 0.6),
        Some(knee),
        at(0.05, 0.4, -0.1, set),
    );
    doc
}

#[test]
fn every_kind_of_joint_goes_out_moving_as_it_does() {
    // Its positions here, and the joints it is there with theirs.
    type Theirs = &'static [(&'static str, usize)];
    let kinds: [(JointKind, &[f64], Theirs); 6] = [
        (JointKind::Revolute, &[0.6], &[("Knee", 0)]),
        (JointKind::Continuous, &[2.5], &[("Knee", 0)]),
        (JointKind::Prismatic, &[0.3], &[("Knee", 0)]),
        (
            JointKind::Cylindrical,
            &[0.9, 0.25],
            &[("Knee", 0), ("Knee_slide", 1)],
        ),
        (
            JointKind::PinSlot,
            &[-1.2, 0.15],
            &[("Knee", 0), ("Knee_slide", 1)],
        ),
        (
            JointKind::Ball,
            &[0.4, -0.7, 0.5],
            &[("Knee", 0), ("Knee_x", 1), ("Knee_y", 2)],
        ),
    ];
    for (kind, positions, theirs) in kinds {
        let mut here = machine(Joint {
            kind,
            lower: -1.5,
            upper: 1.5,
            lower2: -0.2,
            upper2: 0.4,
            effort: 12.0,
            damping: 0.5,
            ..Joint::default()
        });
        // Whatever pose it is in, it is written at rest.
        pose(&mut here, "Knee", positions);
        let written = write_urdf(&here, "leg");
        let mut there = read(&written);
        pose(&mut here, "Knee", &[]);
        same(&here, &there, kind.tag());
        pose(&mut here, "Knee", positions);
        for (name, index) in theirs {
            pose(&mut there, name, &[positions[*index]]);
            let j = joint_of(&there, name);
            assert_eq!((j.effort, j.velocity, j.damping), (12.0, 0.0, 0.5));
        }
        same(&here, &there, kind.tag());
        if theirs.len() > 1 {
            let slide = joint_of(&there, theirs[1].0);
            assert_eq!((slide.lower as f32, slide.upper as f32), (-0.2, 0.4));
        }
        // What moves, weighs something.
        let links = written.urdf.matches("<link ").count();
        assert_eq!(written.urdf.matches("<inertial>").count(), links);
        assert_eq!(links, theirs.len() + 1, "{}", written.urdf);
    }
}

/// A motor nobody gave an effort is as strong as it takes, not one that does
/// nothing; a joint said to have none has none.
#[test]
fn a_motor_not_said_to_be_weak_is_not_written_as_dead() {
    let write = |j: Joint| write_urdf(&machine(j), "leg").urdf;
    let held = Joint {
        kind: JointKind::Revolute,
        lower: -1.0,
        upper: 1.0,
        ..Joint::default()
    };
    let open = Joint {
        kind: JointKind::Prismatic,
        ..Joint::default()
    };
    let text = write(held.clone());
    let all = format!("lower=\"-1\" upper=\"1\" effort=\"{NO_BOUND}\" velocity=\"{NO_BOUND}\"");
    assert!(text.contains(&all), "{text}");
    let text = write(open.clone());
    let all = format!("lower=\"-{NO_BOUND}\" upper=\"{NO_BOUND}\"");
    assert!(text.contains(&all), "{text}");
    for j in [held.clone(), open] {
        let back = joint_of(&read(&write_urdf(&machine(j.clone()), "leg")), "Knee");
        assert_eq!((back.effort, back.velocity), (0.0, 0.0));
        assert_eq!(
            (back.kind, back.lower, back.upper),
            (j.kind, j.lower, j.upper)
        );
    }
    let text = write(Joint {
        loose: true,
        ..held
    });
    assert!(text.contains("effort=\"0\""), "{text}");
    // One held by nothing turns all the way round.
    let text = write(Joint {
        kind: JointKind::Revolute,
        ..Joint::default()
    });
    assert!(text.contains("type=\"continuous\""), "{text}");
}

/// Joints on joints, a fixed one with a part of its own, a follower, things
/// that are no part of it, and a robot simulated here.
#[test]
fn an_assembly_is_a_robot() {
    let mut doc = machine(Joint {
        kind: JointKind::Revolute,
        lower: -1.0,
        upper: 1.0,
        ..Joint::default()
    });
    let (plate, knee) = (named(&doc, "Plate"), named(&doc, "Knee"));
    // Straight on the knee, nothing between: the knee carries two things now.
    let toe = joint(
        &mut doc,
        "Toe",
        knee,
        at(0.0, 0.0, 0.5, DQuat::IDENTITY),
        Joint {
            kind: JointKind::Prismatic,
            upper: 0.1,
            mimic: Some(Mimic {
                joint: "Knee".into(),
                multiplier: 0.1,
                offset: 0.0,
            }),
            ..Joint::default()
        },
    );
    part(
        &mut doc,
        "Tip",
        DVec3::splat(0.1),
        Some(toe),
        DTransform::default(),
    );
    let bolt = joint(
        &mut doc,
        "Bolt",
        plate,
        at(-0.4, 0.0, 0.1, DQuat::IDENTITY),
        Joint::default(),
    );
    part(
        &mut doc,
        "Cap",
        DVec3::splat(0.1),
        Some(bolt),
        DTransform::default(),
    );
    let floor = at(0.0, 0.0, -3.0, DQuat::IDENTITY);
    part(&mut doc, "Floor", DVec3::new(9.0, 9.0, 0.1), None, floor);

    let written = write_urdf(&doc, "rig");
    let text = &written.urdf;
    for link in ["Plate", "Shin", "Tip", "Cap"] {
        assert!(text.contains(&format!("<link name=\"{link}\">")), "{text}");
    }
    assert!(!text.contains("Floor") && !text.contains("base_link"));
    assert!(text.contains("<joint name=\"Bolt\" type=\"fixed\">"));
    assert!(text.contains("<mimic joint=\"Knee\" multiplier=\"0.1\""));
    let said = format!("{:?}", written.notes);
    assert!(
        said.contains("1 object(s) that hang from no joint"),
        "{said}"
    );
    assert!(!text.contains("<collision>"));

    // Simulated here, it is as solid there; each mesh written once.
    doc.object_mut(plate).unwrap().physics.robot = Some(RobotBody::default());
    let solid = write_urdf(&doc, "rig");
    assert_eq!(solid.urdf.matches("<collision>").count(), 4);
    assert_eq!(solid.files.len(), 4);
}
