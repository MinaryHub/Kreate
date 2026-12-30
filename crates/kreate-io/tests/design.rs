//! A design's settings through the file and back.

use kreate_io::container::{self, Manifest};
use kreate_scene::design::LengthUnit;
use kreate_scene::Document;
use std::io::Cursor;

fn round_trip(doc: &Document) -> Document {
    let bytes = container::write(doc, &Manifest::default(), &[]).expect("writes");
    container::read(Cursor::new(bytes)).expect("opens").document
}

/// As [`round_trip`], read as written: what the format keeps, before an
/// old sketch is brought up to a drawing.
fn round_trip_as_written(doc: &Document) -> Document {
    let bytes = container::write(doc, &Manifest::default(), &[]).expect("writes");
    container::read_as_written(Cursor::new(bytes))
        .expect("opens")
        .document
}

#[test]
fn the_length_unit_is_saved() {
    for unit in LengthUnit::ALL {
        let mut doc = Document::new();
        doc.design.length_unit = unit;
        assert_eq!(round_trip(&doc).design.length_unit, unit);
    }
}

#[test]
fn default_design_settings_write_nothing() {
    // The default costs no bytes, which is what keeps the golden files still.
    let bytes = container::write(&Document::new(), &Manifest::default(), &[]).expect("writes");
    assert!(!String::from_utf8_lossy(&bytes).contains("\"design\""));
}

#[test]
fn measurements_are_saved_where_they_were_taken() {
    use kreate_math::DVec3;
    use kreate_scene::design::Measurement;
    let mut doc = Document::new();
    doc.design.measurements = vec![
        Measurement {
            points: vec![DVec3::new(0.5, 1.0, -2.0), DVec3::new(0.0, 0.25, 3.0)],
        },
        Measurement {
            points: vec![DVec3::X, DVec3::ZERO, DVec3::new(0.0, 1.5, 0.0)],
        },
    ];
    assert_eq!(
        round_trip(&doc).design.measurements,
        doc.design.measurements
    );
}

#[test]
fn the_work_plane_is_saved_with_the_cursor() {
    let mut doc = Document::new();
    doc.cursor_rotation = kreate_math::DQuat::from_rotation_y(0.7);
    let back = round_trip(&doc);
    assert!(back.cursor_rotation.abs_diff_eq(doc.cursor_rotation, 1e-12));
    let bytes = container::write(&Document::new(), &Manifest::default(), &[]).expect("writes");
    assert!(!String::from_utf8_lossy(&bytes).contains("cursor_rotation"));
}

#[test]
fn the_density_is_saved() {
    let mut doc = Document::new();
    doc.design.density = 1240.0;
    assert_eq!(round_trip(&doc).design.density, 1240.0);
}

#[test]
fn the_section_view_is_saved() {
    use kreate_scene::design::Section;
    let mut doc = Document::new();
    let section = Section {
        axis: 3,
        offset: -0.25,
        flip: true,
        cap: false,
    };
    doc.design.section = Some(section);
    assert_eq!(round_trip(&doc).design.section, Some(section));
}

#[test]
fn sketch_constraints_are_saved_with_their_object() {
    use kreate_scene::document::{Object, ObjectData};
    use kreate_scene::sketch::Constraint;
    let mut doc = Document::new();
    let mesh = doc.add_mesh(kreate_mesh::primitives::plane(2.0));
    let id = doc.add_object(Object::new("Sketch", ObjectData::Mesh(mesh)));
    let constraints = vec![
        Constraint::Distance {
            a: 0,
            b: 1,
            value: 0.04,
        },
        Constraint::Horizontal { a: 1, b: 2 },
        Constraint::Fixed {
            a: 3,
            at: [0.5, -0.25],
        },
        Constraint::Angle {
            a: 0,
            b: 1,
            c: 2,
            d: 3,
            value: 0.7,
        },
        Constraint::Equal {
            a: 0,
            b: 1,
            c: 2,
            d: 3,
        },
    ];
    doc.object_mut(id).unwrap().sketch = constraints.clone();
    let back = round_trip(&doc);
    let (_, o) = back.objects().find(|(_, o)| o.name == "Sketch").unwrap();
    assert_eq!(o.sketch, constraints);
}

/// A sketch's own lines, its circle and tangent, and a body's features —
/// an extrude cut and a revolve joined, naming the sketch by identity — come
/// back as they went, and the body is built from them again.
#[test]
fn sketch_lines_and_a_bodys_features_are_saved() {
    use kreate_scene::document::{Object, ObjectData};
    use kreate_scene::feature::{Feature, Operation, Shape};
    use kreate_scene::sketch::Constraint;
    let mut doc = Document::new();
    let square = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mesh = doc.add_mesh(kreate_mesh::MeshData::from_faces(
        square
            .iter()
            .map(|p| kreate_math::Vec3::new(p[0], p[1], 0.0))
            .collect(),
        &[],
    ));
    let mut sketch = Object::new("Sketch", ObjectData::Mesh(mesh));
    sketch.sketch_lines = vec![[0, 1], [1, 2], [2, 3], [3, 0]];
    sketch.sketch = vec![
        Constraint::Coincident { a: 0, b: 1 },
        Constraint::Circle {
            centre: 0,
            ring: vec![1, 2, 3],
        },
        Constraint::Tangent {
            a: 0,
            b: 1,
            centre: 2,
            on: 3,
        },
    ];
    let id = doc.add_object(sketch);
    let uid = doc.object_uid(id).unwrap();
    let body_mesh = doc.add_mesh(kreate_mesh::MeshData::empty());
    let mut body = Object::new("Body", ObjectData::Mesh(body_mesh));
    body.features = vec![
        Feature {
            shape: Shape::Extrude {
                distance: 0.25,
                symmetric: true,
                more: kreate_scene::feature::ExtrudeMore {
                    second: 0.0,
                    offset: 0.002,
                    taper: 0.05,
                    through: true,
                    ..Default::default()
                },
            },
            sketch: uid,
            seeds: vec![[0.5, 0.5]],
            operation: Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        },
        Feature {
            shape: Shape::Revolve {
                axis: [0, 3],
                angle: 1.5,
            },
            sketch: uid,
            seeds: vec![[0.25, 0.75]],
            operation: Operation::Cut,
            order: 2,
            suppressed: false,
            name: String::new(),
        },
    ];
    let original = body.features.clone();
    doc.add_object(body);
    let back = round_trip_as_written(&doc);
    let (_, s) = back.objects().find(|(_, o)| o.name == "Sketch").unwrap();
    assert_eq!(s.sketch_lines, vec![[0, 1], [1, 2], [2, 3], [3, 0]]);
    assert_eq!(s.sketch.len(), 3);
    let (b, o) = back.objects().find(|(_, o)| o.name == "Body").unwrap();
    assert_eq!(o.features, original);
    // And it still names the sketch: the body is built.
    let mut cache = kreate_scene::modifier::ModifierCache::new();
    let built = cache
        .evaluated(&back, b, &kreate_scene::modifier::EvalCtx::still())
        .unwrap();
    assert!(built.num_faces() > 0);
}

/// A body with a taper leans as it did in the version it was made in, up to
/// 0.29: there the kernel took a positive one to narrow it, going up from its
/// lowest end. This is a document that 0.29.2 wrote.
#[test]
fn a_taper_of_an_older_document_leans_as_it_did() {
    use kreate_scene::feature::{body, exact, Feature, Shape};
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/assets/golden-0.29.2-tapers.kreate"
    );
    let bytes = std::fs::read(path).expect("the committed file");
    let doc = container::read(Cursor::new(bytes)).expect("opens").document;
    // How far along X a body reaches at its foot and at its top, in
    // millimetres: from the middle of an outline that is 40 long.
    let reach = |doc: &Document, features: &[Feature]| {
        let mesh = body(doc, features, kreate_math::DAffine3::IDENTITY);
        let bounds = mesh.bounds();
        [bounds.min.z, bounds.max.z].map(|z| {
            let there = mesh.positions().iter().filter(|p| (p.z - z).abs() < 1e-6);
            f64::from(there.map(|p| p.x).fold(0.0, f32::max)) * 1e3
        })
    };
    let is = |what: &str, made: [f64; 2], want: [f64; 2]| {
        let off = (made[0] - want[0]).abs().max((made[1] - want[1]).abs());
        assert!(off < 1e-3, "{what}: {made:?} is not {want:?}");
    };
    // What they are called, their tapers, how high they are, and which goes
    // down from its sketch.
    let bodies = [
        ("Forward", 10.0, 10.0, false),
        ("Two sides", -5.0, 15.0, false),
        ("Half each way", 10.0, 10.0, false),
        ("Back", 10.0, 10.0, true),
        ("Straight", 0.0, 10.0, false),
    ];
    let back = round_trip(&doc);
    for (name, taper, high, down) in bodies {
        let called = |doc: &Document| -> Vec<Feature> {
            let (_, body) = doc.objects().find(|(_, o)| o.name == name).expect(name);
            body.features.clone()
        };
        let mut features = called(&doc);
        assert_eq!(called(&back), features, "{name}, saved and opened again");
        let grow = high * f64::to_radians(taper).tan();
        // Without the kernel a taper was what it is now.
        let now = if down {
            [20.0 + grow, 20.0]
        } else {
            [20.0, 20.0 + grow]
        };
        let then = if exact::enabled() {
            [20.0, 20.0 - grow]
        } else {
            now
        };
        is(name, reach(&doc, &features), then);

        // The same made now: it widens as it goes, here and when the document
        // is opened again.
        let Shape::Extrude { more, .. } = &mut features[0].shape else {
            panic!("{name}")
        };
        assert!((more.taper.to_degrees() - taper).abs() < 1e-9, "{more:?}");
        assert_eq!(more.old_lean, taper != 0.0, "{name}");
        more.old_lean = false;
        is(name, reach(&doc, &features), now);
        let mut doc = doc.clone();
        let id = doc.objects().find(|(_, o)| o.name == name).expect(name).0;
        doc.object_mut(id).expect(name).features = features.clone();
        assert_eq!(called(&round_trip(&doc)), features, "{name}, made now");
    }
}

/// A path array — the path by its identity, every setting off its default —
/// comes back as it went, and still lays its copies along the path.
#[test]
fn a_path_array_is_saved_with_its_path_and_settings() {
    use kreate_mesh::modifiers::PathArrayParams;
    use kreate_scene::document::{Object, ObjectData};
    use kreate_scene::modifier::{ModifierInstance, ModifierKind, PathArrayModifier};
    let mut doc = Document::new();
    let line = doc.add_mesh(kreate_mesh::MeshData::from_faces(
        vec![
            kreate_math::Vec3::ZERO,
            kreate_math::Vec3::new(3.0, 0.0, 0.0),
        ],
        &[],
    ));
    let mut path = Object::new("Path", ObjectData::Mesh(line));
    path.sketch_lines = vec![[0, 1]];
    let path = doc.add_object(path);
    let uid = doc.object_uid(path).unwrap();
    let post = doc.add_mesh_object("Post", kreate_mesh::primitives::cube(0.1));
    let modifier = PathArrayModifier {
        path: uid,
        params: PathArrayParams {
            count: 4,
            spacing: 0.75,
            start: 0.25,
            offset: kreate_math::Vec3::new(0.0, 0.5, 0.125),
            align: false,
        },
    };
    doc.object_mut(post)
        .unwrap()
        .modifiers
        .push(ModifierInstance::new(ModifierKind::PathArray(modifier)));
    let back = round_trip(&doc);
    let (p, o) = back.objects().find(|(_, o)| o.name == "Post").unwrap();
    assert_eq!(o.modifiers[0].kind, ModifierKind::PathArray(modifier));
    let mut cache = kreate_scene::modifier::ModifierCache::new();
    let built = cache
        .evaluated(&back, p, &kreate_scene::modifier::EvalCtx::still())
        .unwrap();
    assert_eq!(built.num_faces(), 24, "four posts");
}

/// The edges of a fillet come back as they were taken, and one that a file of
/// Kreate up to 0.29 has comes back as it was there.
#[test]
fn a_fillets_edges_are_saved() {
    use kreate_scene::document::{Object, ObjectData};
    use kreate_scene::feature::{Feature, Operation, Shape};
    use kreate_scene::topo::{EdgeRef, Sides, Stood};
    let edge = EdgeRef {
        feature_order: 3,
        start: [0.1, 0.2, 0.3],
        mid: [0.1, 0.25, 0.3],
        end: [0.1, 0.3, 0.3],
        length: 0.1,
        curve_kind: 1,
        stood: None,
    };
    let stood = |inside| {
        let out = [[0.0, 0.6, 0.8], [-1.0, 0.0, 0.0]];
        let sides = Sides { out, inside };
        let place = [0.0, 0.5, 0.75];
        Some(Stood { sides, place })
    };
    let refs = [None, stood(false), stood(true)].map(|stood| EdgeRef { stood, ..edge });
    let mut doc = Document::new();
    let mesh = doc.add_mesh(kreate_mesh::MeshData::empty());
    let mut body = Object::new("Body", ObjectData::Mesh(mesh));
    body.features = vec![Feature {
        shape: Shape::Round {
            radius: 0.002,
            chamfer: false,
            distance2: 0.0,
            edges: vec![[0.1, 0.22, 0.3]; 3],
            edge_refs: refs.to_vec(),
            radius2: 0.0,
        },
        sketch: kreate_scene::Uid::NONE,
        seeds: Vec::new(),
        operation: Operation::Join,
        order: 4,
        suppressed: false,
        name: String::new(),
    }];
    let original = body.features.clone();
    doc.add_object(body);
    let back = round_trip(&doc);
    let (_, o) = back.objects().find(|(_, o)| o.name == "Body").unwrap();
    assert_eq!(o.features, original);
}

/// A feature a newer build made — a kind this one has never heard of, with
/// fields of its own — is kept and written back in its place on the
/// timeline: a file opened and saved here does not lose it, though the body
/// here is built from the rest.
#[test]
fn a_newer_builds_feature_is_kept_and_written_back() {
    use kreate_scene::document::{Object, ObjectData};
    use kreate_scene::feature::{Feature, Operation, Shape};
    let mut doc = Document::new();
    let body_mesh = doc.add_mesh(kreate_mesh::MeshData::empty());
    let mut body = Object::new("Body", ObjectData::Mesh(body_mesh));
    let known = |order| Feature {
        shape: Shape::Extrude {
            distance: 0.1,
            symmetric: false,
            more: Default::default(),
        },
        sketch: kreate_scene::Uid::from_raw(7),
        seeds: vec![[0.0, 0.0]],
        operation: Operation::Join,
        order,
        suppressed: false,
        name: String::new(),
    };
    body.features = vec![known(1), known(3)];
    body.foreign_features = vec![
        r#"{"kind":"coil","sketch":9,"seeds":[],"operation":"join","order":2,"twist":0.25}"#.into(),
    ];
    let original = body.features.clone();
    doc.add_object(body);
    let back = round_trip_as_written(&doc);
    let (_, o) = back.objects().find(|(_, o)| o.name == "Body").unwrap();
    assert_eq!(o.features, original);
    assert_eq!(o.foreign_features.len(), 1);
    let kept: serde_json::Value = serde_json::from_str(&o.foreign_features[0]).unwrap();
    assert_eq!(kept["kind"], "coil");
    assert_eq!(kept["twist"], 0.25, "its own fields come back too");
    // Written between the two it was made between.
    let bytes = container::write(&back, &Manifest::default(), &[]).expect("writes");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut scene = String::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        if entry.name().is_ok_and(|n| n.ends_with(".json")) {
            use std::io::Read;
            entry.read_to_string(&mut scene).unwrap();
        }
    }
    let scene: String = scene.split_whitespace().collect();
    let at = |s: &str| scene.find(s).unwrap_or_else(|| panic!("{s} not written"));
    assert!(at("\"coil\"") > at("\"order\":1") && at("\"coil\"") < at("\"order\":3"));
}

#[test]
fn an_assembly_is_saved_with_its_mates_its_grounded_parts_and_its_exploded_view() {
    use kreate_math::DVec3;
    use kreate_scene::assembly::{AssemblyMate, AssemblyMateKind as Kind, ExplodedState};
    use kreate_scene::Uid;
    let mut doc = Document::new();
    doc.design.assembly_mates = [
        Kind::Planar {
            offset: 0.002,
            flip: true,
        },
        Kind::Planar {
            offset: 0.0,
            flip: false,
        },
        Kind::Concentric {
            axial_offset: Some(-0.01),
        },
        Kind::Concentric { axial_offset: None },
        Kind::Distance { distance: 0.25 },
        Kind::Parallel,
        Kind::Perpendicular,
        Kind::Angle { radians: 0.6 },
    ]
    .into_iter()
    .map(|kind| AssemblyMate {
        body_a: Uid::from_raw(3),
        anchor_a: DVec3::new(0.1, 0.2, 0.3),
        axis_a: DVec3::Z,
        body_b: Uid::from_raw(7),
        anchor_b: DVec3::new(-0.1, 0.0, 0.5),
        axis_b: DVec3::X,
        kind,
    })
    .collect();
    doc.design.grounded = vec![Uid::from_raw(7)];
    doc.design.exploded = ExplodedState {
        factor: 0.5,
        offsets: [
            (Uid::from_raw(3), DVec3::new(0.0, 0.0, 0.1)),
            (Uid::from_raw(7), DVec3::new(0.0, -0.1, 0.0)),
        ]
        .into(),
    };
    assert_eq!(round_trip(&doc).design, doc.design);
}

#[test]
fn a_mate_that_is_not_finite_costs_itself_and_not_the_save() {
    use kreate_math::DVec3;
    use kreate_scene::assembly::{AssemblyMate, AssemblyMateKind};
    use kreate_scene::Uid;
    let mate = |x: f64| AssemblyMate {
        body_a: Uid::from_raw(1),
        anchor_a: DVec3::new(x, 0.0, 0.0),
        axis_a: DVec3::Z,
        body_b: Uid::from_raw(2),
        anchor_b: DVec3::ZERO,
        axis_b: DVec3::Z,
        kind: AssemblyMateKind::Parallel,
    };
    let mut doc = Document::new();
    doc.design.assembly_mates = vec![mate(f64::NAN), mate(1.0)];
    assert_eq!(round_trip(&doc).design.assembly_mates, vec![mate(1.0)]);
}
