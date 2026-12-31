//! Every field of what a document is made of, through the file and back.
//!
//! Each value here is written out in full, with no `..`, and nothing in it is
//! the default. That is the point: a field added to the scene does not compile
//! here until it is given a value, and the value does not come back until the
//! container saves it. The assembly's mates were added without either, and
//! were lost on every save.

use kreate_io::container::{self, Manifest};
use kreate_math::{DAffine3, DQuat, DTransform, DVec2, DVec3, SceneRgb};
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

/// A film to work from, with nothing left as it comes.
fn a_film() -> kreate_scene::reference::Reference {
    kreate_scene::reference::Reference {
        data: std::sync::Arc::new((0..=255).rev().collect()),
        ending: "mp4".into(),
        size: [640, 360],
        height: 1.75,
        opacity: 0.4,
        depth: kreate_scene::reference::Depth::Behind,
        in_camera: true,
        start: 12.5,
        skip: 0.25,
        speed: 0.5,
    }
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
        // Once round and a half: its rotation is that of a half.
        euler: DVec3::new(0.0, 0.0, 3.0 * std::f64::consts::PI),
        data: ObjectData::Mesh(mesh),
        visible: false,
        selectable: false,
        linkage: Linkage::Linked {
            library: "parts.kreate".into(),
            name: "Bolt".into(),
        },
        material_overrides: std::iter::once(Some(material)).collect(),
        light_links: kreate_scene::LightLinks {
            lit: kreate_scene::Reach {
                only: true,
                objects: vec![Uid::from_raw(3), Uid::from_raw(9)],
            },
            shadowed: kreate_scene::Reach {
                only: false,
                objects: vec![Uid::from_raw(4)],
            },
        },
        looks: kreate_scene::looks::Looks {
            slots: vec![None, Some(material)],
            faces: vec![kreate_scene::looks::FaceSlot {
                at: [0.25, 0.5, 1.0],
                normal: [0.0, 0.0, 1.0],
                area: 0.75,
                slot: 1,
            }],
        },
        uid: Uid::NONE,
        modifiers: vec![
            kreate_scene::modifier::ModifierInstance {
                kind: kreate_scene::modifier::ModifierKind::Subdivide(
                    kreate_mesh::modifiers::SubdivideParams {
                        levels: 2,
                        smooth: false,
                    },
                ),
                enabled: false,
            },
            kreate_scene::modifier::ModifierInstance::new(
                kreate_scene::modifier::ModifierKind::Openings,
            ),
        ],
        geometry_nodes: Some(kreate_scene::geonodes::GeoGraph::passthrough()),
        sketch: vec![kreate_scene::sketch::Constraint::Horizontal { a: 0, b: 1 }],
        sketch_lines: vec![[0, 1]],
        drawing: Some(Box::new(kreate_scene::drawing::Drawing::new())),
        features: vec![kreate_scene::feature::Feature {
            shape: kreate_scene::feature::Shape::Mirror {
                axis: 1,
                of: vec![2, 3],
            },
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
                euler: Some(DVec3::new(0.5, -7.5, 0.25)),
            }],
            active: Some("Hand".into()),
            ik: vec![armature::IkConstraint {
                bone: "Hand".into(),
                target: "Goal".into(),
                chain: 3,
                enabled: false,
                influence: 0.375,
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
            robot: Some(Default::default()),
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
            loose: true,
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
            front: curve::Front::NegX,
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
        reference: Some(Box::new(a_film())),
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
    assert_eq!(after.angles().z, 3.0 * std::f64::consts::PI);
}

/// A sheet with a view of each kind, and one of everything written on it.
fn every_kind_of_sheet(of: Uid) -> kreate_scene::sheet::Sheet {
    use kreate_scene::drawing::Tolerance;
    use kreate_scene::sheet::*;
    let tied = Anchor {
        at: DVec3::X,
        of: Some(of),
        local: DVec3::Y,
        share: DVec3::splat(0.25),
        hold: Hold::Centre,
    };
    let on = DVec2::new(12.0, -8.5);
    let mut s = Sheet {
        id: 4,
        name: "Assembly".into(),
        paper: Paper::A1,
        landscape: false,
        projection: Projection::First,
        scale: Some(0.02),
        block: TitleBlock {
            title: "Pump".into(),
            number: "P-1".into(),
            revision: "B".into(),
            material: "Steel".into(),
            author: "Someone".into(),
            date: "2026-12-29".into(),
            general: "ISO 2768-mK".into(),
        },
        objects: vec![of, Uid::from_raw(6)],
        list: false,
        ..Sheet::default()
    };
    s.add_view(Look::Cut {
        side: Side::Top,
        at: Some(1.2),
        letter: String::new(),
    });
    s.add_view(Look::Cut {
        side: Side::Right,
        at: None,
        letter: "A".into(),
    });
    let front = s.views[0].id;
    s.add_view(Look::Detail {
        of: front,
        centre: DVec2::new(0.25, 0.75),
        radius: 0.125,
        letter: "B".into(),
    });
    for kind in TableKind::ALL {
        s.add_view(Look::Table(kind));
    }
    let v = s.view_mut(front).expect("just made");
    v.at = Some(DVec2::new(100.0, 120.5));
    v.scale = Some(2.0);
    v.hidden = false;
    v.sizes = false;
    v.caption = "From the gate".into();
    for (k, tolerance) in [
        None,
        Some(Tolerance::Symmetric(1e-4)),
        Some(Tolerance::Fit("H7".into())),
        Some(Tolerance::Deviation {
            upper: 2e-4,
            lower: -1e-4,
        }),
        Some(Tolerance::Limits {
            upper: 0.0102,
            lower: 0.01,
        }),
    ]
    .into_iter()
    .enumerate()
    {
        s.add_item(
            front,
            on,
            Item::Size {
                kind: SizeKind::ALL[k],
                points: vec![tied.clone(), Anchor::free(DVec3::Z)],
                offset: on,
                text: "<> TYP".into(),
                tolerance,
            },
        );
    }
    for to in [None, Some(tied.clone())] {
        s.add_item(
            0,
            on,
            Item::Note {
                text: "Break sharp edges".into(),
                to: to.clone(),
            },
        );
        s.add_item(
            front,
            on,
            Item::Frame {
                what: Characteristic::Position,
                tolerance: 1e-4,
                round: true,
                condition: Condition::Most,
                datums: vec!["A".into(), "B".into()],
                to,
            },
        );
    }
    s.add_item(
        front,
        on,
        Item::Finish {
            ra: 3.2,
            how: Finishing::Machined,
            to: tied.clone(),
        },
    );
    s.add_item(
        front,
        on,
        Item::Datum {
            letter: "A".into(),
            to: tied,
        },
    );
    s
}

#[test]
fn every_design_setting_is_saved() {
    let mut doc = Document::new();
    let uid = Uid::from_raw(5);
    doc.design = design::DesignSettings {
        length_unit: design::LengthUnit::ALL[1],
        // Another than the one it is shown in: the same is not worth saying.
        parameter_unit: Some(design::LengthUnit::ALL[2]),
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
        bindings: vec![
            design::Binding {
                target: design::Bound::FeatureAmount {
                    body: uid,
                    order: 2,
                },
                expression: "width / 2".into(),
            },
            design::Binding {
                target: design::Bound::Element {
                    object: uid,
                    name: "length".into(),
                },
                expression: "width * 3".into(),
            },
        ],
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
        sheets: vec![every_kind_of_sheet(uid)],
        storeys: vec![design::Storey {
            name: "1F".into(),
            level: 0.3,
            height: 3.0,
        }],
        grid: vec![design::GridLine {
            name: "A".into(),
            axis: 1,
            at: 4.5,
        }],
        configurations: vec![design::Configuration {
            name: "Short".into(),
            values: vec![("width".into(), "30".into())],
            left_out: vec![(uid, 2)],
        }],
        configuration: Some(0),
    };
    assert_eq!(round_trip(&doc).design, doc.design);
}

#[test]
fn every_kind_of_feature_is_saved() {
    use kreate_scene::feature::{ExtrudeMore, Feature, Goal, Operation, OwnFlange, Shape};
    let face = kreate_scene::topo::FaceRef {
        feature_order: 1,
        normal: [0.0, 0.0, 1.0],
        center: [0.1, 0.2, 0.3],
        area: 0.5,
        surface_kind: 0,
    };
    let edge = kreate_scene::topo::EdgeRef {
        feature_order: 1,
        start: [0.0; 3],
        mid: [0.5, 0.0, 0.0],
        end: [1.0, 0.0, 0.0],
        length: 1.0,
        curve_kind: 0,
        stood: None,
    };
    let more = ExtrudeMore {
        second: 0.1,
        offset: 0.2,
        taper: 0.3,
        through: true,
        to: Some(Goal::Face(face)),
        old_lean: false,
    };
    let (a, b) = (Uid::from_raw(7), Uid::from_raw(8));
    let shapes = vec![
        Shape::Extrude {
            distance: 0.4,
            symmetric: true,
            more,
        },
        Shape::Extrude {
            distance: 0.4,
            symmetric: false,
            more: ExtrudeMore {
                to: Some(Goal::Plane(a)),
                ..Default::default()
            },
        },
        Shape::Revolve {
            axis: [1, 2],
            angle: 1.5,
        },
        Shape::Round {
            radius: 0.01,
            chamfer: false,
            distance2: 0.0,
            edges: vec![[0.5, 0.0, 0.0]],
            edge_refs: vec![edge],
            radius2: 0.03,
        },
        Shape::Round {
            radius: 0.01,
            chamfer: true,
            distance2: 0.02,
            edges: Vec::new(),
            edge_refs: Vec::new(),
            radius2: 0.0,
        },
        Shape::Shell {
            thickness: 0.002,
            open: 5,
            open_faces: vec![face],
        },
        Shape::Draft {
            angle: 0.1,
            pull: [0.0, 1.0, 0.0],
            neutral: [0.0, 0.0, 0.5],
        },
        Shape::Rib {
            thickness: 0.003,
            depth: 0.02,
            flip: true,
        },
        Shape::ImportedBrep {
            brep: b"DBRep_DrawableShape".to_vec(),
        },
        Shape::Pattern {
            count: 3,
            step: [0.1, 0.0, 0.0],
            count2: 2,
            step2: [0.0, 0.1, 0.0],
            of: vec![1, 2],
        },
        Shape::Circular {
            count: 6,
            axis: 1,
            angle: 3.0,
            around: Some(a),
            of: vec![4],
        },
        Shape::Mirror {
            axis: 2,
            of: vec![4, 5],
        },
        Shape::Split {
            by: Goal::Plane(b),
            other: true,
        },
        Shape::Split {
            by: Goal::Across { axis: 1, at: 0.02 },
            other: false,
        },
        Shape::Sweep {
            path: a,
            scale_end: 0.5,
            caps: true,
        },
        Shape::Loft {
            sections: vec![a, b],
        },
        Shape::SheetMetal {
            thickness: 0.002,
            radius: 0.003,
            k_factor: 0.4,
            angle: 1.2,
            height: 0.03,
            edges: vec![[0.1, 0.2]],
            flat: true,
            own: vec![OwnFlange {
                at: [0.3, 0.4],
                height: 0.05,
                angle: -1.0,
            }],
        },
        Shape::Hole {
            kind: 2,
            size: 3,
            diameter: 0.004,
            depth: 0.02,
            through: true,
        },
    ];
    let features: Vec<Feature> = (1..)
        .zip(shapes)
        .map(|(order, shape)| Feature {
            shape,
            sketch: a,
            seeds: vec![[0.25, 0.5]],
            operation: Operation::Join,
            order,
            suppressed: false,
            name: String::new(),
        })
        .collect();
    let mut doc = Document::new();
    let id = doc.add_object(Object::new("Body", ObjectData::Empty));
    doc.object_mut(id).unwrap().features = features.clone();
    let back = round_trip(&doc);
    let (_, body) = back.objects().next().expect("the body");
    assert_eq!(body.features, features);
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
        engineering: {
            use kreate_scene::engineering::{Engineering, Property};
            let mut own = Engineering::default();
            for (at, property) in Property::ALL.into_iter().enumerate() {
                own.set(property, Some(0.25 + at as f64 * 0.01));
            }
            own
        },
        grain: kreate_scene::document::Grain {
            scale: 2.0,
            turn: [10.0, 20.0, 30.0],
        },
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
fn every_setting_of_a_camera_a_light_and_a_sky_is_saved() {
    let mut doc = Document::new();
    let plain = Camera::default();
    let zoom = doc.add_action(kreate_scene::animation::Action::for_kind(
        "Zoom",
        kreate_scene::DatablockKind::Camera,
    ));
    let camera = doc.add_camera(Camera {
        name: "Every".into(),
        linkage: Linkage::Local,
        uid: Uid::NONE,
        projection: kreate_scene::Projection::Orthographic,
        focal_length_mm: 85.0,
        sensor_width_mm: 24.0,
        sensor_height_mm: 18.0,
        sensor_fit: kreate_scene::camera::SensorFit::Vertical,
        ortho_scale: 3.0,
        clip_near: 0.25,
        clip_far: 500.0,
        auto_exposure: !plain.auto_exposure,
        meter_picture: !plain.meter_picture,
        f_stop: Some(1.5),
        focus_distance: 2.5,
        shutter: 0.25,
        iso: 400.0,
        exposure_compensation: -1.5,
        white_balance: 3200.0,
        shift_x: 0.125,
        shift_y: -0.25,
        action: Some(zoom),
    });
    let action = doc.add_action(kreate_scene::animation::Action::for_kind(
        "Dim",
        kreate_scene::DatablockKind::Light,
    ));
    let plain = kreate_scene::Light::default();
    let slide = doc.add_image(kreate_scene::Image::new(
        "Slide",
        4,
        4,
        kreate_scene::PixelFormat::Rgba8,
    ));
    let light = doc.add_light(kreate_scene::Light {
        name: "Every".into(),
        linkage: Linkage::Local,
        uid: Uid::NONE,
        kind: kreate_scene::LightKind::Area {
            shape: kreate_scene::AreaShape::Ellipse {
                width: 1.5,
                height: 0.5,
            },
            spread: 1.25,
        },
        color: SceneRgb::new(0.5, 0.25, 0.125),
        intensity: 1234.0,
        exposure: -0.5,
        cast_shadow: !plain.cast_shadow,
        affect_diffuse: !plain.affect_diffuse,
        affect_specular: !plain.affect_specular,
        visible_to_camera: !plain.visible_to_camera,
        max_bounces: 3,
        action: Some(action),
        profile: Some(kreate_scene::light::LightProfile {
            name: "lamp.ies".into(),
            samples: vec![1.0, 0.5, 0.0],
        }),
        temperature: Some(3200.0),
        picture: Some(slide),
        group: "Key".into(),
    });
    let world = doc.add_world(kreate_scene::World {
        name: "Every".into(),
        linkage: Linkage::Local,
        uid: Uid::NONE,
        background: kreate_scene::Background::Sky(kreate_scene::Sky {
            elevation: 0.25,
            azimuth: 1.5,
            haze: 2.5,
            ozone: 0.5,
            altitude: 1200.0,
            clouds: 0.75,
            ground: SceneRgb::new(0.5, 0.25, 0.75),
        }),
        strength: 5000.0,
        rotation: 1.5,
        fog: Some(kreate_scene::Fog {
            visibility: 25.0,
            height: 1.5,
            base: -0.5,
            color: SceneRgb::new(0.5, 0.75, 0.25),
            ahead: -0.25,
        }),
    });
    doc.set_active_world(Some(world));
    let back = round_trip(&doc);
    let same = |after: String, before: String| assert_eq!(after, before);
    same(
        format!("{:#?}", back.cameras().next().expect("a camera").1),
        format!("{:#?}", doc.camera(camera).expect("added")),
    );
    same(
        format!("{:#?}", back.lights().next().expect("a light").1),
        format!("{:#?}", doc.light(light).expect("added")),
    );
    same(
        format!("{:#?}", back.worlds().next().expect("a sky").1),
        format!("{:#?}", doc.world(world).expect("added")),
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
fn every_part_of_a_skeleton_and_of_a_key_is_saved() {
    use kreate_scene::animation::{Action, Easing, Interpolation, Keyframe};
    let mut doc = Document::new();
    let mut a = armature::Armature::new("Rig");
    a.bones = vec![armature::Bone {
        name: "Hand".into(),
        parent: None,
        head: DVec3::new(0.0, 0.5, 1.0),
        tail: DVec3::new(0.0, 0.5, 2.0),
        roll: 0.25,
        connected: false,
        deform: false,
        select_head: true,
        select_tail: true,
        shape: armature::BoneShape::Arrows,
        shape_size: 1.75,
        group: "Arms".into(),
    }];
    a.in_front = true;
    a.display = armature::BoneDisplay::Stick;
    a.groups = vec![armature::BoneGroup {
        name: "Arms".into(),
        color: [0.25, 0.5, 0.75],
        visible: false,
    }];
    a.poses = vec![armature::LibraryPose {
        name: "Fist".into(),
        bones: vec![("Hand".into(), turned())],
    }];
    let a = doc.add_armature(a);
    let mut keyed = Action::new("Wave");
    let curve = keyed.curve_mut("location", 0);
    curve.keys = vec![Keyframe {
        frame: 3.0,
        value: 0.5,
        interpolation: Interpolation::Elastic,
        selected: true,
        slope: Some(0.25),
        slope_in: Some(-0.25),
        reach: Some(0.5),
        reach_in: Some(0.75),
        easing: Easing::InOut,
    }];
    let keyed = doc.add_action(keyed);
    let back = round_trip(&doc);
    assert_eq!(back.armatures().next().unwrap().1, doc.armature(a).unwrap());
    assert_eq!(back.actions().next().unwrap().1, doc.action(keyed).unwrap());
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
        preview: Some((20, 40)),
    };
    doc.sounds = vec![
        kreate_scene::sound::Sound {
            name: "Voice take 3".into(),
            data: std::sync::Arc::new((0..=255).collect()),
            ending: "mp3".into(),
            start: 12.5,
            skip: 0.25,
            length: Some(3.5),
            volume: 1.5,
            mute: true,
        },
        kreate_scene::sound::Sound {
            name: "../../Steps".into(),
            data: std::sync::Arc::new(vec![1, 2, 3]),
            ending: "../wav".into(),
            ..Default::default()
        },
    ];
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
    // What is worked from: a film and a picture, and the film a second time.
    let stood = a_film();
    let again = kreate_scene::reference::Reference {
        depth: kreate_scene::reference::Depth::InFront,
        ..stood.clone()
    };
    let picture = kreate_scene::reference::Reference {
        data: std::sync::Arc::new(vec![7, 8, 9]),
        ending: "../png".into(),
        size: [3, 5],
        ..Default::default()
    };
    for (name, reference) in [("Walk", stood), ("Again", again), ("Front", picture)] {
        let mut o = Object::new(name, ObjectData::Empty);
        o.reference = Some(Box::new(reference));
        doc.add_object(o);
    }
    let back = round_trip(&doc);
    let references = |doc: &Document| {
        let mut all: Vec<_> = doc
            .objects()
            .filter_map(|(_, o)| Some((o.name.clone(), o.reference.clone()?)))
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    assert_eq!(references(&back), references(&doc));
    assert_eq!(references(&back).len(), 3);
    // One file, kept once, in memory as in the .kreate.
    let shared = references(&back);
    assert!(std::sync::Arc::ptr_eq(&shared[0].1.data, &shared[2].1.data));
    assert_eq!(back.render, doc.render);
    assert_eq!(back.playback, doc.playback);
    assert_eq!(format!("{:?}", back.markers), format!("{:?}", doc.markers));
    assert_eq!(back.sounds, doc.sounds);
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
