//! Every field of what a document is made of, through the file and back.
//!
//! Each value here is written out in full, with no `..`, and nothing in it is
//! the default. That is the point: a field added to the scene does not compile
//! here until it is given a value, and the value does not come back until the
//! container saves it. The assembly's mates were added without either, and
//! were lost on every save.

use kreate_io::container::{self, Manifest};
use kreate_math::{DAffine3, DQuat, DTransform, DVec3, SceneRgb};
use kreate_mesh::primitives;
use kreate_scene::document::{
    Collection, EngineeringProps, Linkage, Mate, Material, Object, ObjectData,
};
use kreate_scene::{armature, curve, design, driver, nla, robot, shape, topo};
use kreate_scene::{Camera, Document, Uid};
use std::io::Cursor;

fn round_trip(doc: &Document) -> Document {
    let bytes = container::write(doc, &Manifest::default(), &[]).expect("writes");
    container::read(Cursor::new(bytes)).expect("opens").document
}

fn turned() -> DTransform {
    DTransform {
        translation: DVec3::new(1.0, -2.0, 0.5),
        // The identity's neighbour in exact numbers: no rounding to forgive.
        rotation: DQuat::from_xyzw(0.0, 0.0, 1.0, 0.0),
        scale: DVec3::new(1.0, 2.0, 0.5),
    }
}

#[test]
fn every_field_of_an_object_is_saved() {
    let mut doc = Document::new();
    let parent = doc.add_object(Object::new("Parent", ObjectData::Empty));
    let other = doc.object(parent).expect("added").uid;
    let mesh = doc.add_mesh(primitives::cube(1.0));
    let action = doc.add_action(kreate_scene::animation::Action::for_kind(
        "Act",
        kreate_scene::DatablockKind::Object,
    ));
    let material = doc.add_material(Material {
        name: "Paint".into(),
        ..Default::default()
    });
    let object = Object {
        name: "Every".into(),
        parent: Some(parent),
        parent_inverse: DAffine3::from_translation(DVec3::new(0.0, 3.0, 0.0)),
        parent_bone: Some("Hand".into()),
        transform: turned(),
        data: ObjectData::Mesh(mesh),
        visible: false,
        selectable: false,
        linkage: Linkage::Linked {
            library: "parts.kreate".into(),
            name: "Bolt".into(),
        },
        material_overrides: std::iter::once(Some(material)).collect(),
        uid: Uid::NONE,
        modifiers: vec![kreate_scene::modifier::ModifierInstance {
            kind: kreate_scene::modifier::ModifierKind::Subdivide(
                kreate_mesh::modifiers::SubdivideParams {
                    levels: 2,
                    smooth: false,
                },
            ),
            enabled: false,
        }],
        geometry_nodes: Some(kreate_scene::geonodes::GeoGraph::passthrough()),
        sketch: vec![kreate_scene::sketch::Constraint::Horizontal { a: 0, b: 1 }],
        sketch_lines: vec![[0, 1]],
        drawing: Some(Box::new(kreate_scene::drawing::Drawing::new())),
        features: vec![kreate_scene::feature::Feature {
            shape: kreate_scene::feature::Shape::Mirror { axis: 1 },
            sketch: other,
            seeds: vec![[0.25, 0.5]],
            operation: kreate_scene::feature::Operation::Cut,
            order: 4,
            suppressed: true,
            name: "Other side".into(),
        }],
        // Its own test: what it holds is a newer build's record.
        foreign_features: Vec::new(),
        action: Some(action),
        nla: vec![nla::NlaStrip {
            name: "Strip".into(),
            action,
            start: 2.0,
            action_start: 1.0,
            action_end: 9.0,
            scale: 2.0,
            repeat: 3.0,
            influence: 0.5,
            extend: nla::NlaExtend::Nothing,
            mute: true,
            blend: nla::NlaBlend::Add,
            blend_in: 1.5,
            blend_out: 2.5,
        }],
        drivers: vec![driver::Driver {
            property: "translation".into(),
            index: 1,
            expression: "a * 2".into(),
            variables: vec![driver::DriverVariable {
                name: "a".into(),
                target: other,
                property: "scale".into(),
                index: 2,
            }],
        }],
        pose: armature::Pose {
            bones: vec![armature::PoseBone {
                name: "Hand".into(),
                transform: turned(),
                selected: true,
            }],
            active: Some("Hand".into()),
            ik: vec![armature::IkConstraint {
                bone: "Hand".into(),
                target: "Goal".into(),
                chain: 3,
                enabled: false,
                pole: "Elbow".into(),
            }],
            constraints: vec![armature::BoneConstraint {
                bone: "Hand".into(),
                kind: armature::ConstraintKind::LimitRotation {
                    min: DVec3::splat(-0.5),
                    max: DVec3::splat(0.75),
                },
                target: "Goal".into(),
                target_object: Some(other),
                influence: 0.25,
                enabled: false,
            }],
        },
        skin: Some(other),
        preserve_volume: true,
        active_group: Some("Arm".into()),
        shape_keys: vec![shape::ShapeKey {
            name: "Smile".into(),
            value: 0.75,
        }],
        active_shape: Some("Smile".into()),
        editing_shape: Some("Smile".into()),
        physics: kreate_scene::physics::ObjectPhysics {
            rigid: Some(Default::default()),
            collision: Some(Default::default()),
            soft: Some(Default::default()),
            particles: vec![kreate_scene::physics::ParticleSettings::new(
                "Dust",
                kreate_scene::physics::ParticleKind::Hair,
            )],
            fluid: Some(kreate_scene::physics::Fluid::Domain(Default::default())),
        },
        robot: Some(robot::RobotPart::Joint(robot::Joint {
            kind: robot::JointKind::Prismatic,
            rest: DTransform {
                scale: DVec3::ONE,
                ..turned()
            },
            lower: -1.0,
            upper: 2.0,
            effort: 3.0,
            velocity: 4.0,
            mimic: Some(robot::Mimic {
                joint: "Finger".into(),
                multiplier: -1.0,
                offset: 0.5,
            }),
            lower2: -0.5,
            upper2: 0.5,
            contact: true,
            damping: 0.1,
            friction: 0.2,
        })),
        curve: Some(curve::Curve {
            splines: vec![curve::Spline {
                kind: curve::SplineKind::Poly,
                points: vec![curve::CurvePoint {
                    position: DVec3::X,
                    left: DVec3::ZERO,
                    right: DVec3::Y,
                    radius: 2.0,
                    tilt: 0.5,
                }],
                closed: true,
            }],
            resolution: 7,
            bevel_depth: 0.25,
            bevel_resolution: 9,
            extrude: 0.5,
            fill_caps: false,
            fill: true,
        }),
        path: Some(curve::FollowPath {
            curve: other,
            start: 5.0,
            frames: 50.0,
            offset: 0.25,
            follow: false,
            cyclic: true,
        }),
        mate: Some(Mate {
            target: other,
            from: DVec3::X,
            from_normal: DVec3::Y,
            to: DVec3::Z,
            to_normal: DVec3::NEG_X,
            offset: 0.125,
            angle: 0.5,
        }),
        generator: Some("object.add_door(width=0.9)".into()),
        host_face: Some(topo::FaceRef {
            feature_order: 2,
            normal: [0.0, 0.0, 1.0],
            center: [1.0, 2.0, 3.0],
            area: 4.0,
            surface_kind: 1,
        }),
        entity_uid: Some("ent:door".into()),
        engineering_kind: Some("cylinder".into()),
        engineering_props: EngineeringProps {
            stroke_mm: Some(100.0),
            power_kw: Some(1.5),
            material: Some("steel".into()),
            kynex_template: Some("tpl".into()),
            mass_kg: Some(12.0),
            mount_points: vec!["base".into()],
            extra: [("a".to_string(), "b".to_string())].into(),
        },
    };
    let id = doc.add_object(object);
    let before = doc.object(id).expect("added").clone();
    // As written: opening a file turns a sketch into a drawing.
    let bytes = container::write(&doc, &Manifest::default(), &[]).expect("writes");
    let back = container::read_as_written(Cursor::new(bytes))
        .expect("opens")
        .document;
    let after = back
        .objects()
        .find(|(_, o)| o.uid == before.uid)
        .expect("still there")
        .1;
    // The arena hands ids out in order and the file keeps the order, so the
    // two documents' ids agree and the whole of it can be compared.
    assert_eq!(after, &before);
}

#[test]
fn every_design_setting_is_saved() {
    let mut doc = Document::new();
    let uid = Uid::from_raw(5);
    doc.design = design::DesignSettings {
        length_unit: design::LengthUnit::ALL[1],
        measurements: vec![design::Measurement {
            points: vec![DVec3::X, DVec3::Y],
        }],
        density: 2700.0,
        section: Some(design::Section {
            axis: 1,
            offset: 0.5,
            flip: true,
            cap: true,
        }),
        parameters: vec![design::Parameter {
            name: "width".into(),
            expression: "40".into(),
            value: 40.0,
        }],
        bindings: vec![design::Binding {
            target: design::Bound::FeatureAmount {
                body: uid,
                order: 2,
            },
            expression: "width / 2".into(),
        }],
        rollback: Some(3),
        assembly_mates: vec![kreate_scene::assembly::AssemblyMate {
            body_a: uid,
            anchor_a: DVec3::X,
            axis_a: DVec3::Z,
            body_b: Uid::from_raw(6),
            anchor_b: DVec3::Y,
            axis_b: DVec3::Z,
            kind: kreate_scene::assembly::AssemblyMateKind::Distance { distance: 0.5 },
        }],
        grounded: vec![uid],
        exploded: kreate_scene::assembly::ExplodedState {
            factor: 0.5,
            offsets: [(uid, DVec3::Z)].into(),
        },
    };
    assert_eq!(round_trip(&doc).design, doc.design);
}

#[test]
fn every_material_setting_is_saved() {
    let mut doc = Document::new();
    let mut image = |name: &str| {
        doc.add_image(kreate_scene::Image::new(
            name,
            4,
            4,
            kreate_scene::PixelFormat::default(),
        ))
    };
    let (a, b, c, d, e) = (image("a"), image("b"), image("c"), image("d"), image("e"));
    let action = doc.add_action(kreate_scene::animation::Action::for_kind(
        "Blink",
        kreate_scene::DatablockKind::Material,
    ));
    let id = doc.add_material(Material {
        name: "Every".into(),
        base_color: SceneRgb::new(0.1, 0.2, 0.3),
        alpha: 0.5,
        metallic: 0.25,
        roughness: 0.75,
        base_color_image: Some(a),
        metallic_roughness_image: Some(b),
        normal_image: Some(c),
        normal_strength: 0.5,
        emission_image: Some(d),
        occlusion_image: Some(e),
        occlusion_strength: 0.5,
        emission: SceneRgb::new(1.0, 0.5, 0.25),
        emission_strength: 3.0,
        transmission: 0.5,
        ior: 1.25,
        thin: true,
        alpha_clip: Some(0.5),
        double_sided: true,
        layers: kreate_scene::shader::SurfaceLayers::from_slice(&[0.5; 24]),
        // Unnamed, as a material's own always is once saved: it goes by the
        // material's name.
        graph: Some(kreate_scene::shader::ShaderGraph::standard(
            "",
            SceneRgb::new(0.5, 0.25, 0.125),
            0.5,
            0.25,
        )),
        action: Some(action),
        density: Some(7850.0),
        physical: Some("steel".into()),
        linkage: Linkage::Local,
        uid: Uid::NONE,
    });
    let back = round_trip(&doc);
    let after = back.materials().next().expect("still there").1;
    assert_eq!(
        format!("{after:#?}"),
        format!("{:#?}", doc.material(id).expect("added"))
    );
}

#[test]
fn the_colour_of_a_light_turned_down_to_nothing_is_saved() {
    let mut doc = Document::new();
    doc.add_material(Material {
        name: "Lamp".into(),
        emission: SceneRgb::new(1.0, 0.25, 0.0),
        emission_strength: 0.0,
        ..Default::default()
    });
    let back = round_trip(&doc);
    let lamp = back.materials().next().expect("still there").1;
    assert_eq!(lamp.emission.to_array(), [1.0, 0.25, 0.0]);
    assert_eq!(lamp.emission_strength, 0.0);
}

#[test]
fn every_scene_setting_is_saved() {
    let mut doc = Document::new();
    let camera = doc.add_camera(Camera::default());
    let camera = doc.add_object(Object::new("Camera", ObjectData::Camera(camera)));
    doc.render = kreate_scene::render::RenderSettings {
        width: 640,
        height: 480,
        samples: 17,
        format: kreate_scene::render::OutputFormat::Exr,
        output: "out/".into(),
        denoise: !kreate_scene::render::RenderSettings::default().denoise,
        motion_blur: !kreate_scene::render::RenderSettings::default().motion_blur,
        bounces: 5,
        video_quality: 0,
        transparent_background: !kreate_scene::render::RenderSettings::default()
            .transparent_background,
    };
    doc.playback = kreate_scene::animation::Playback {
        frame: 12.0,
        start: 3,
        end: 77,
        fps: 30.0,
    };
    doc.markers = vec![kreate_scene::animation::Marker {
        frame: 9,
        name: "Cut".into(),
        camera: Some(camera),
    }];
    doc.scene_camera = Some(camera);
    doc.add_collection(Collection {
        name: "Set".into(),
        objects: vec![camera],
        hide: true,
    });
    let back = round_trip(&doc);
    assert_eq!(back.render, doc.render);
    assert_eq!(back.playback, doc.playback);
    assert_eq!(format!("{:?}", back.markers), format!("{:?}", doc.markers));
    assert_eq!(back.scene_camera, doc.scene_camera);
    assert_eq!(
        format!("{:?}", back.collections().map(|c| c.1).collect::<Vec<_>>()),
        format!("{:?}", doc.collections().map(|c| c.1).collect::<Vec<_>>())
    );
}

/// `bytes` with its `scene.json` put through `change`: a newer build's file,
/// as far as this one can tell.
fn with_scene(bytes: &[u8], change: impl Fn(&mut serde_json::Value)) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut from = zip::ZipArchive::new(Cursor::new(bytes)).expect("a zip");
    let mut to = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..from.len() {
        let mut entry = from.by_index(i).expect("an entry");
        let name = entry.name().expect("named").into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).expect("reads");
        if name == "scene.json" {
            let mut scene = serde_json::from_slice(&data).expect("json");
            change(&mut scene);
            data = serde_json::to_vec(&scene).expect("json");
        }
        to.start_file(name, zip::write::SimpleFileOptions::default())
            .expect("starts");
        to.write_all(&data).expect("writes");
    }
    to.finish().expect("finishes").into_inner()
}

fn scene_of(bytes: &[u8]) -> serde_json::Value {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("a zip");
    serde_json::from_reader(zip.by_name("scene.json").expect("a scene")).expect("json")
}

#[test]
fn a_newer_builds_fields_come_back_out_where_they_were() {
    let mut doc = Document::new();
    doc.add_object(Object::new("Gone", ObjectData::Empty));
    doc.add_object(Object::new("Kept", ObjectData::Empty));
    doc.add_material(Material {
        name: "Paint".into(),
        ..Default::default()
    });
    let bytes = container::write(&doc, &Manifest::default(), &[]).expect("writes");
    let newer = with_scene(&bytes, |scene| {
        scene["weather"] = serde_json::json!({ "rain": 0.5 });
        scene["objects"][0]["mood"] = "sad".into();
        scene["objects"][1]["mood"] = "glad".into();
        scene["materials"][0]["smell"] = "paint".into();
    });

    let mut loaded = container::read(Cursor::new(newer)).expect("opens");
    // The first is deleted, so the second is where it was: the field goes by
    // who it belongs to and not by where it stood.
    let gone = loaded.document.objects().next().expect("there").0;
    loaded.document.remove_object(gone);
    let again =
        container::write(&loaded.document, &loaded.manifest, &loaded.unknown).expect("writes");
    let scene = scene_of(&again);
    assert_eq!(scene["weather"]["rain"], 0.5);
    assert_eq!(scene["objects"].as_array().map(Vec::len), Some(1));
    assert_eq!(scene["objects"][0]["name"], "Kept");
    assert_eq!(scene["objects"][0]["mood"], "glad");
    assert_eq!(scene["materials"][0]["smell"], "paint");
    // And in the records alone: no entry of its own.
    let zip = zip::ZipArchive::new(Cursor::new(again.as_slice())).expect("a zip");
    assert!(!zip
        .file_names()
        .any(|n| n.expect("a name").contains("carried")));
}
