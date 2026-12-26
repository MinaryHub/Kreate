//! What came out of a CAD file goes into one again as it came: its holes as
//! cylinders and not as the triangles they were drawn with, where it was, and
//! called and coloured as it was.

mod step_sample;

use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read as _, Write as _};
use std::sync::Arc;

use glam::{dvec3, DQuat, DVec3};
use kreate_io::container;
use kreate_io::step_scene::{self, StepScene};
use kreate_mesh::attribute::{names, AttrData, Domain};
use kreate_mesh::{primitives, MeshData};
use kreate_scene::{Document, Material, MeshId, ObjectId};
use step_sample::{near, read, real, Cad, Unit};

const X: DVec3 = DVec3::X;
const Z: DVec3 = DVec3::Z;
const O: DVec3 = DVec3::ZERO;

/// Adds what is in a STEP file to a scene.
fn import(text: &str, doc: &mut Document) {
    let scene = read(text);
    assert_eq!(scene.source.notes, []);
    kreate_io::build::build_into(&scene, doc);
}

fn document(text: &str) -> Document {
    let mut doc = Document::new();
    import(text, &mut doc);
    doc
}

fn shown(doc: &Document) -> Vec<(ObjectId, Arc<MeshData>)> {
    doc.objects()
        .filter_map(|(id, object)| Some((id, doc.mesh_arc(object.mesh()?)?.clone())))
        .collect()
}

fn write(doc: &Document) -> Option<StepScene> {
    let made = step_scene::write(doc, &shown(doc), false, "scene", 1e-3)?;
    whole(&made.text);
    Some(made)
}

/// Every statement a file names is in it, and once.
#[track_caller]
fn whole(text: &str) {
    let number = |at: &str| -> u32 {
        let digits: String = at.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().expect("a number")
    };
    let data = text.split_once("DATA;\n").expect("statements").1;
    let mut there: HashSet<u32> = HashSet::new();
    for line in data.lines().filter_map(|line| line.strip_prefix('#')) {
        assert!(there.insert(number(line)), "twice: #{line}");
    }
    for named in data.split('#').skip(1) {
        assert!(there.contains(&number(named)), "nowhere: #{named}");
    }
}

fn count(text: &str, statement: &str) -> usize {
    text.matches(&format!("={statement}(")).count()
}

/// The one object there is by that name.
#[track_caller]
fn object(doc: &Document, name: &str) -> ObjectId {
    let mut named = doc.objects().filter(|(_, o)| o.name == name);
    let (id, _) = named.next().unwrap_or_else(|| panic!("no {name}"));
    assert!(named.next().is_none(), "two of {name}");
    id
}

fn mesh_of(doc: &Document, name: &str) -> MeshId {
    let object = doc.object(object(doc, name)).expect("there");
    object.mesh().expect("a mesh")
}

/// An object as one sees it.
#[derive(Debug)]
struct Seen {
    /// What it is called, after what everything it hangs from is.
    path: String,
    area: f64,
    /// The middle of its surface, in the world.
    middle: DVec3,
    /// How much of it has which colour.
    colours: BTreeMap<[u32; 3], f64>,
}

fn seen(doc: &Document) -> Vec<Seen> {
    let look = |(id, mesh): (ObjectId, Arc<MeshData>)| {
        let place = doc.world_transform(id);
        let at = |i: u32| place.transform_point3(mesh.positions()[i as usize].as_dvec3());
        let slots = mesh.attributes().get_i32(names::MATERIAL_INDEX);
        let (mut area, mut middle, mut colours) = (0.0, DVec3::ZERO, BTreeMap::new());
        for (i, face) in mesh.faces().enumerate() {
            let mut one = 0.0;
            for edge in face[1..].windows(2) {
                let [a, b, c] = [face[0], edge[0], edge[1]].map(at);
                let piece = (b - a).cross(c - a).length() / 2.0;
                one += piece;
                middle += (a + b + c) / 3.0 * piece;
            }
            area += one;
            let slot = slots.map_or(0, |slots| slots[i]);
            if let Some(material) = doc.material_at(id, slot as usize) {
                let c = material.base_color;
                let colour = [c.r, c.g, c.b].map(|v| (v * 1e4).round() as u32);
                *colours.entry(colour).or_default() += one;
            }
        }
        let mut path = Vec::new();
        let mut next = Some(id);
        while let Some(object) = next.and_then(|id| doc.object(id)) {
            path.insert(0, object.name.as_str());
            next = object.parent;
        }
        Seen {
            path: path.join("/"),
            area,
            middle: middle / area,
            colours,
        }
    };
    shown(doc).into_iter().map(look).collect()
}

/// That two scenes look the same, but for so much of their size.
#[track_caller]
fn same(a: &Document, b: &Document, off: f64) {
    let (a, b) = (seen(a), seen(b));
    let paths = |s: &[Seen]| s.iter().map(|s| s.path.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&a), paths(&b));
    for (a, b) in a.iter().zip(&b) {
        let near = |x: f64, y: f64| (x - y).abs() <= a.area * off;
        let painted = |s: &Seen| s.colours.clone().into_iter();
        let alike = near(a.area, b.area)
            && a.middle.distance(b.middle) <= a.area.sqrt() * off
            && painted(a).map(|c| c.0).eq(painted(b).map(|c| c.0))
            && painted(a).zip(painted(b)).all(|(x, y)| near(x.1, y.1));
        assert!(alike, "{a:?}\nagainst\n{b:?}");
    }
}

/// An arm with a bar at either end and a pin between them, there twice, on a
/// foot that was made in inches: seven parts, of four shapes.
fn machine() -> String {
    let mut cad = Cad::default();
    let (bar, [_, low, _]) = cad.bar(10.0, 20.0);
    cad.colour(bar, [0.2, 0.4, 0.6]);
    cad.colour(low, [0.9, 0.1, 0.1]);
    let bar = cad.part("Bar", &[bar], Unit::Milli);
    let foot = cad.taper(1.0, 2.0, Unit::Inch);
    let foot = cad.part("Foot", &[foot], Unit::Inch);
    let pin = cad.pin(4.0, 30.0);
    cad.colour(pin, [0.7, 0.7, 0.2]);
    let pin = cad.part("Pin", &[pin], Unit::Milli);
    let turned = [X * 60.0, dvec3(0.0, -0.6, 0.8), dvec3(0.0, 0.8, 0.6)];
    let arm = cad.assembly(
        "Arm",
        &[
            (bar, [O, Z, X], "near"),
            (bar, turned, "far"),
            (pin, [dvec3(12.5, 0.0, 10.0), Z, X], "between"),
        ],
    );
    let up = Z * 50.8;
    let across = [
        up + DVec3::Y / 3.0,
        dvec3(0.28, 0.0, 0.96),
        dvec3(0.96, 0.0, -0.28),
    ];
    cad.assembly(
        "Machine",
        &[
            (arm, [up, Z, X], "lower"),
            (arm, across, "upper"),
            (foot, [O, Z, X], "foot"),
        ],
    );
    cad.file()
}

#[test]
fn an_assembly_goes_out_as_it_came_in() {
    let doc = document(&machine());
    let made = write(&doc).expect("exact parts");
    assert_eq!((made.exact, made.faceted), (7, 0));

    // Each part is said once, with the surfaces it had and in its own units.
    let text = &made.text;
    for (statement, times) in [
        ("CYLINDRICAL_SURFACE", 2),
        ("SPHERICAL_SURFACE", 1),
        ("CONICAL_SURFACE", 1),
        ("MANIFOLD_SOLID_BREP", 3),
        ("POLY_LOOP", 0),
        ("NEXT_ASSEMBLY_USAGE_OCCURRENCE", 6),
    ] {
        assert_eq!(count(text, statement), times, "{statement}");
    }
    for name in ["Bar", "Foot", "Pin", "Arm", "Machine"] {
        assert_eq!(text.matches(&format!("=PRODUCT('{name}'")).count(), 1);
    }
    assert_eq!(text.matches("_BASED_UNIT('INCH'").count(), 1);
    assert_eq!(text.matches("_BASED_UNIT('DEGREE'").count(), 1);
    // No two of them share the space that one is placed in the other by.
    assert_eq!(
        text.matches("(GEOMETRIC_REPRESENTATION_CONTEXT(3)").count(),
        5
    );

    let again = document(text);
    same(&doc, &again, 1e-6);
    // And so it is every time.
    let twice = write(&again).expect("exact parts");
    assert_eq!(&twice.text, text);
}

/// It does so after a day in a document of Kreate's too.
#[test]
fn a_saved_document_goes_out_as_it_came_in() {
    let doc = document(&machine());
    let bytes = container::write(&doc, &container::Manifest::default(), &[]).expect("saved");
    let opened = container::read(Cursor::new(bytes)).expect("opened");
    let made = write(&opened.document).expect("exact parts");
    assert_eq!((made.exact, made.faceted), (7, 0));
    assert_eq!(made.text, write(&doc).expect("exact parts").text);
}

/// What another program makes of the file.
#[test]
fn a_cad_program_reads_the_same_assembly() {
    if !kreate_occt::available() {
        return;
    }
    let made = write(&document(&machine())).expect("exact parts");
    let path = std::env::temp_dir().join(format!("kreate-machine-{}.step", std::process::id()));
    std::fs::write(&path, &made.text).expect("written");
    let parts = kreate_occt::read_step_xde(&path).expect("read");
    std::fs::remove_file(&path).ok();

    let named = |i: usize| parts[i].name.as_str();
    let mut seen: Vec<(&str, Option<&str>, i64)> = parts
        .iter()
        .map(|part| {
            let volume = part.shape.as_ref().map_or(0.0, |shape| {
                assert!(shape.is_valid(), "{}", part.name);
                shape.volume()
            });
            // In cubic millimetres.
            let volume = (volume * 1e9).round() as i64;
            (part.name.as_str(), part.parent.map(named), volume)
        })
        .collect();
    seen.sort_unstable();
    let round = |v: f64| (v * std::f64::consts::PI).round() as i64;
    let (bar, foot) = (round(2000.0), round(25.4f64.powi(3) * 2.0 * 1.75 / 3.0));
    let pin = round(16.0 * 30.0 + 2.0 / 3.0 * 64.0);
    let [first, second, machine] = ["Arm", "Arm.001", "Machine"].map(Some);
    let there = [
        ("Arm", machine, 0),
        ("Arm.001", machine, 0),
        ("Bar", first, bar),
        ("Bar", second, bar),
        ("Bar.001", first, bar),
        ("Bar.001", second, bar),
        ("Foot", machine, foot),
        ("Machine", None, 0),
        ("Pin", first, pin),
        ("Pin", second, pin),
    ];
    assert_eq!(seen, there);
    let coloured = parts.iter().filter(|part| part.color.is_some()).count();
    assert_eq!(coloured, 6, "all but the foot");
}

/// A mesh that has been worked on is what it looks like now, among others
/// that are what they were.
#[test]
fn what_was_changed_goes_as_it_looks() {
    let mut doc = document(&machine());
    let pin = mesh_of(&doc, "Pin");
    let mesh = doc.mesh_mut(pin).expect("there");
    mesh.positions_mut()[0] *= 1.25;
    let made = write(&doc).expect("exact parts");
    assert_eq!((made.exact, made.faceted), (5, 2));
    assert_eq!(count(&made.text, "SPHERICAL_SURFACE"), 0);
    assert_eq!(count(&made.text, "FACETED_BREP"), 1);
    assert_eq!(count(&made.text, "CYLINDRICAL_SURFACE"), 1);
    same(&doc, &document(&made.text), 1e-5);
}

#[test]
fn a_scene_of_meshes_is_not_its_business() {
    let mut doc = Document::new();
    assert!(write(&doc).is_none());
    doc.add_mesh_object("Cube", primitives::cube(1.0));
    assert!(write(&doc).is_none());
}

/// One part and nothing else is no assembly: it is where it is itself.
#[test]
fn a_part_by_itself_is_moved_there() {
    let mut cad = Cad::default();
    let foot = cad.taper(1.0, 2.0, Unit::Inch);
    cad.colour(foot, [0.7, 0.7, 0.2]);
    cad.part("Foot", &[foot], Unit::Inch);
    let mut doc = document(&cad.file());
    let id = object(&doc, "Foot");
    let transform = &mut doc.object_mut(id).expect("there").transform;
    transform.translation = dvec3(0.1, -0.2, 1.0 / 3.0);
    transform.rotation = DQuat::from_axis_angle(dvec3(0.36, 0.48, 0.8), 1.0);
    let made = write(&doc).expect("an exact part");
    assert_eq!((made.exact, made.faceted), (1, 0));
    assert_eq!(count(&made.text, "NEXT_ASSEMBLY_USAGE_OCCURRENCE"), 0);
    assert_eq!(count(&made.text, "PRODUCT"), 1);
    assert_eq!(count(&made.text, "CONICAL_SURFACE"), 1);
    let again = document(&made.text);
    // Its triangles are cut a little otherwise for that, its corners being
    // elsewhere on the axes.
    same(&doc, &again, 1e-3);
    let place = again.world_transform(object(&again, "Foot"));
    assert!(place.translation.length() < 1e-9);
}

/// Where a part says something of its place that is not understood, it is
/// left alone and put there by an assembly.
#[test]
fn a_part_that_cannot_be_moved_is_put_there() {
    let mut cad = Cad::default();
    let side = cad.round(O, 10.0, 20.0, false);
    let low = cad.flat(O, -Z, &[&side.below]);
    let high = cad.flat(Z * 20.0, Z, &[&side.above]);
    let odd = cad.add("ITEM_WITH_A_CARTESIAN_PLACE('')");
    let shell = cad.add(format!(
        "CLOSED_SHELL('',(#{},#{low},#{high}),#{odd})",
        side.faces[0]
    ));
    let bar = cad.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
    cad.part("Bar", &[bar], Unit::Milli);
    let mut doc = document(&cad.file());
    let id = object(&doc, "Bar");
    let transform = &mut doc.object_mut(id).expect("there").transform;
    transform.translation = X * 0.25;
    let made = write(&doc).expect("an exact part");
    assert_eq!((made.exact, made.faceted), (1, 0));
    assert_eq!(count(&made.text, "NEXT_ASSEMBLY_USAGE_OCCURRENCE"), 1);
    let again = seen(&document(&made.text));
    assert_eq!(again.len(), 1);
    assert!(again[0].middle.distance(seen(&doc)[0].middle) < 1e-9);
}

/// A part that is not as large as it was, or turned inside out, is said anew
/// by the CAD kernel, and as it looks where there is none.
#[test]
fn a_part_that_was_stretched_is_the_kernels() {
    for (scale, round) in [
        (DVec3::splat(2.0), true),
        (dvec3(-1.0, 1.0, 1.0), true),
        (dvec3(1.0, 1.0, 3.0), false),
    ] {
        let mut cad = Cad::default();
        let (bar, _) = cad.bar(10.0, 20.0);
        cad.part("Bar", &[bar], Unit::Milli);
        let mut doc = document(&cad.file());
        let id = object(&doc, "Bar");
        let transform = &mut doc.object_mut(id).expect("there").transform;
        transform.scale = scale;
        transform.translation = X;
        let made = write(&doc);
        assert_eq!(made.is_some(), kreate_occt::available());
        let Some(made) = made else { continue };
        assert_eq!((made.exact, made.faceted), (1, 0));
        assert_eq!(count(&made.text, "POLY_LOOP"), 0);
        assert_eq!(count(&made.text, "CYLINDRICAL_SURFACE") == 1, round);
        same(&doc, &document(&made.text), 0.01);
    }
}

/// What is not selected is not in the file, and neither is what the rest
/// only hangs from.
#[test]
fn what_is_selected_goes_alone() {
    let doc = document(&machine());
    let arm = doc.object(object(&doc, "Pin")).expect("there").parent;
    let foot = object(&doc, "Foot");
    let all = shown(&doc);
    let pick = |wanted: &dyn Fn(ObjectId) -> bool| -> Vec<_> {
        all.iter().filter(|(id, _)| wanted(*id)).cloned().collect()
    };
    let paths = |picked: &[(ObjectId, Arc<MeshData>)], selected: bool| -> Vec<String> {
        let made = step_scene::write(&doc, picked, selected, "scene", 1e-3).expect("exact");
        whole(&made.text);
        let seen = seen(&document(&made.text));
        seen.into_iter().map(|s| s.path).collect()
    };
    let one = pick(&|id| id == foot);
    assert_eq!(paths(&one, true), ["Foot"]);
    assert_eq!(paths(&one, false), ["Machine/Foot"]);
    let arm = pick(&|id| doc.object(id).expect("there").parent == arm);
    assert_eq!(paths(&arm, true), ["Arm/Bar", "Arm/Bar.001", "Arm/Pin"]);
}

/// Two shapes that are called the same are not one, nor is one that is there
/// twice two.
#[test]
fn every_shape_has_a_name_of_its_own() {
    let bar = |r: f64| {
        let mut cad = Cad::default();
        let (bar, _) = cad.bar(r, 20.0);
        cad.part("Bar", &[bar], Unit::Milli);
        cad.file()
    };
    let mut doc = document(&bar(10.0));
    import(&bar(5.0), &mut doc);
    let first = object(&doc, "Bar");
    let twin = doc.duplicate_linked(first).expect("a second one");
    doc.object_mut(twin).expect("there").transform.translation = X;
    let made = write(&doc).expect("exact parts");
    assert_eq!((made.exact, made.faceted), (3, 0));
    assert_eq!(count(&made.text, "CYLINDRICAL_SURFACE"), 2);
    let products: Vec<&str> = made
        .text
        .split("=PRODUCT('")
        .skip(1)
        .map(|rest| rest.split('\'').next().expect("a name"))
        .collect();
    assert_eq!(products, ["Bar", "Bar.001", "scene"]);
    let paths: Vec<String> = seen(&document(&made.text))
        .into_iter()
        .map(|s| s.path)
        .collect();
    assert_eq!(paths.len(), 3);
    assert!(paths.iter().all(|p| p.starts_with("scene/Bar")));
}

/// A mesh with others hanging from it is a group with itself in it.
#[test]
fn a_part_can_hold_others() {
    let mut doc = document(&machine());
    let (foot, pin) = (object(&doc, "Foot"), object(&doc, "Pin"));
    doc.set_parent(pin, Some(foot)).expect("no circle");
    let made = write(&doc).expect("exact parts");
    assert_eq!((made.exact, made.faceted), (7, 0));
    let (was, is) = (seen(&doc), seen(&document(&made.text)));
    assert_eq!(was.len(), is.len());
    for a in &was {
        let there = is
            .iter()
            .any(|b| (a.area - b.area).abs() < a.area * 1e-6 && a.middle.distance(b.middle) < 1e-9);
        assert!(there, "{a:?}");
    }
}

/// One face of a part painted here is one face of another colour there.
#[test]
fn what_was_painted_here_is_painted_there() {
    let mut cad = Cad::default();
    let (bar, _) = cad.bar(10.0, 20.0);
    cad.part("Bar", &[bar], Unit::Milli);
    let mut doc = document(&cad.file());
    let mesh = mesh_of(&doc, "Bar");
    let slots = [(0.25, "Side"), (0.75, "End")].map(|(red, name)| {
        let mut material = Material {
            name: name.to_string(),
            ..Material::default()
        };
        material.base_color.r = red;
        Some(doc.add_material(material))
    });
    doc.set_mesh_slots(mesh, slots.to_vec());
    let data = doc.mesh_mut(mesh).expect("there");
    let faces = data.cad_source().expect("from a file").solid.faces.clone();
    assert_eq!(faces.len(), 3);
    let last = data.num_faces() as usize - faces[2] as usize;
    let paint = (0..data.num_faces() as usize).map(|f| i32::from(f >= last));
    let paint = AttrData::I32(Arc::new(paint.collect()));
    data.attributes_mut()
        .insert(names::MATERIAL_INDEX, Domain::Face, paint);
    let made = write(&doc).expect("an exact part");
    assert_eq!((made.exact, made.faceted), (1, 0));
    assert_eq!(count(&made.text, "COLOUR_RGB"), 2);
    assert_eq!(count(&made.text, "STYLED_ITEM"), 2);
    same(&doc, &document(&made.text), 1e-6);
}

/// What was kept of the file is no use when it is damaged. The mesh is still
/// there.
#[test]
fn a_damaged_file_leaves_the_mesh() {
    let doc = document(&machine());
    let kept = |doc: &Document| {
        let mesh = doc.mesh(mesh_of(doc, "Foot")).expect("there");
        mesh.cad_source().expect("from a file").clone()
    };
    let mut text = String::new();
    let file = kept(&doc).solid.file;
    flate2::read::DeflateDecoder::new(&file[..])
        .read_to_string(&mut text)
        .expect("a text");
    let pack = |text: &str| {
        let mut out = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        out.write_all(text.as_bytes()).expect("written");
        out.finish().expect("packed")
    };
    let without = text.replacen("\n#7=", "\n/* gone */ #999999=", 1);
    assert_ne!(without, text);
    for damaged in [
        b"nothing of the kind".to_vec(),
        pack("hello"),
        pack(&without),
    ] {
        let mut doc = doc.clone();
        let mut source = kept(&doc);
        source.solid.file = damaged.into();
        let mesh = mesh_of(&doc, "Foot");
        let mesh = doc.mesh_mut(mesh).expect("there");
        mesh.keep_cad_source(Some(source));
        let made = write(&doc).expect("the others");
        assert_eq!((made.exact, made.faceted), (6, 1));
        same(&doc, &document(&made.text), 1e-5);
    }
}

/// A part a thousand times as large as another, in a file in metres.
#[test]
fn a_part_in_metres_is_as_exact_as_any() {
    let mut cad = Cad::default();
    let (bar, _) = cad.bar(1.0 / 3.0, 20.0);
    cad.part("Bar", &[bar], Unit::Milli);
    let text = cad.file().replace(".MILLI.", "$");
    let mut doc = document(&text);
    let id = object(&doc, "Bar");
    doc.object_mut(id).expect("there").transform.translation = X * (1.0 / 3.0);
    let made = write(&doc).expect("an exact part");
    assert!(made.text.contains("SI_UNIT($,.METRE.)"));
    // Its radius to the last figure, and its place to a tenth of a picometre.
    assert!(made.text.contains(&real(1.0 / 3.0)));
    assert!(made.text.contains("0.6666666666667"), "{}", made.text);
    let look = &seen(&document(&made.text))[0];
    near(look.middle.x, 1.0 / 3.0, 1e-6);
}
