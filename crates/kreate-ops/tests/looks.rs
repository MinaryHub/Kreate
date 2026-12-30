//! What a part is made of, and how it looks, are two things: Fusion's physical
//! materials and its appearances.

use kreate_mesh::attribute::names;
use kreate_ops::operator::{Context, OpResult, OperatorRegistry};
use kreate_ops::script::{objects_called, take_apart};
use kreate_ops::History;
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::{Document, MaterialId, MeshId, ObjectId};

struct Bench {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
    ctx: Context,
}

impl Bench {
    /// With one cube, a metre wide, of steel.
    fn new() -> (Self, MeshId, ObjectId) {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        let cube = doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
        doc.selection.add(cube);
        let mut bench = Self {
            registry,
            history: History::new(),
            doc,
            ctx: Context::default(),
        };
        bench.run("material.apply_physical(preset=\"steel\")");
        (bench, mesh, cube)
    }

    /// Runs one line, and gives what it came to and what it said.
    fn asked(&mut self, line: &str) -> (Result<OpResult, String>, Option<String>) {
        let _ = kreate_ops::report::take();
        let line = format!("kreate.ops.{line}");
        let apart = take_apart(&self.registry, &line).expect(&line);
        let named = objects_called(&self.doc, &apart.objects).expect(&line);
        if !named.is_empty() {
            self.doc.selection.clear();
            self.doc.selection.add_all(named);
        }
        let ran = self
            .history
            .run_line(&self.registry, &mut self.doc, None, &self.ctx, &apart);
        match ran {
            Ok((result, said)) => (Ok(result), said.last().cloned()),
            Err(e) => (Err(e.to_string()), None),
        }
    }

    fn run(&mut self, line: &str) -> Option<String> {
        let (result, said) = self.asked(line);
        assert_eq!(result, Ok(OpResult::Finished), "{line}");
        said
    }

    fn name(&self, id: Option<MaterialId>) -> String {
        let found = id.and_then(|id| self.doc.material(id));
        found.map_or("nothing".into(), |m| m.name.clone())
    }

    fn seen(&self, object: ObjectId, slot: usize) -> String {
        self.name(self.doc.material_id_at(object, slot))
    }

    fn made(&self, object: ObjectId, slot: usize) -> String {
        self.name(self.doc.made_of(object, slot))
    }

    /// The slots a mesh's faces are in, and how many are in each.
    fn faces(mesh: &kreate_mesh::MeshData) -> Vec<usize> {
        let mut out = vec![0; 1];
        let layer = mesh.attributes().get_i32(names::MATERIAL_INDEX);
        for f in 0..mesh.num_faces() as usize {
            let slot = layer.map_or(0, |l| l[f].max(0) as usize);
            if out.len() <= slot {
                out.resize(slot + 1, 0);
            }
            out[slot] += 1;
        }
        out
    }
}

#[test]
fn a_part_painted_red_weighs_what_it_did() {
    let (mut b, _, cube) = Bench::new();
    let weighs = b.doc.density_of(cube);
    b.run("material.apply_appearance(material=\"car_paint_red\")");
    assert_eq!(b.seen(cube, 0), "Car Paint Red");
    assert_eq!(b.made(cube, 0), "Steel");
    assert_eq!(b.doc.density_of(cube), weighs);
    // Made of something else, it weighs that, and is red still.
    let said = b.run("material.apply_physical(preset=\"oak\")");
    assert!(said.is_some_and(|s| s.contains("Car Paint Red")));
    assert_eq!(b.doc.density_of(cube), 750.0);
    assert_eq!(b.seen(cube, 0), "Car Paint Red");
    b.run("material.clear_appearance()");
    assert_eq!(b.seen(cube, 0), "Oak");
    let (again, _) = b.asked("material.clear_appearance()");
    assert_ne!(again, Ok(OpResult::Finished), "nothing is left to clear");
    // Chosen for the slot by name, it is what is seen.
    b.run("material.apply_appearance(material=\"car_paint_red\")");
    b.run("material.link(uid=\"Steel\")");
    assert_eq!(b.seen(cube, 0), "Steel");
}

#[test]
fn one_face_is_painted_and_the_rest_is_not() {
    let (mut b, mesh, cube) = Bench::new();
    b.run("material.apply_appearance(material=\"brass\", faces=[0.1, 0.2, 0.5])");
    assert_eq!(Bench::faces(b.doc.mesh(mesh).unwrap()), [5, 1]);
    assert_eq!(
        (b.seen(cube, 0), b.seen(cube, 1)),
        ("Steel".into(), "Brass".into())
    );
    assert_eq!(b.made(cube, 1), "Steel", "it is steel under the brass");
    // Another face the same: no slot more.
    b.run("material.apply_appearance(material=\"brass\", faces=[0.5, 0, 0])");
    assert_eq!(Bench::faces(b.doc.mesh(mesh).unwrap()), [4, 2]);
    // One in another colour, and that off again: as the rest is.
    b.run("material.apply_appearance(material=\"gold\", faces=[0, 0, 0.5])");
    assert_eq!(Bench::faces(b.doc.mesh(mesh).unwrap()), [4, 1, 1]);
    b.run("material.clear_appearance(faces=[0, 0, 0.5])");
    assert_eq!(Bench::faces(b.doc.mesh(mesh).unwrap()), [5, 1]);
    assert_eq!(b.doc.mesh_slots(mesh).len(), 2, "its slot is gone with it");
    // What it is made of is one thing for all its faces.
    b.run("material.apply_physical(preset=\"aluminum\")");
    for slot in 0..2 {
        assert_eq!(b.made(cube, slot), "Aluminum", "slot {slot}");
    }
    b.history.undo(&mut b.doc);
    assert_eq!(b.made(cube, 1), "Steel");
}

/// Two chairs of one mesh: a face painted on one is not painted on the other,
/// which is painted its own colour.
#[test]
fn a_face_of_a_linked_copy_is_painted_on_that_copy() {
    let (mut b, mesh, cube) = Bench::new();
    let other = b
        .doc
        .add_object(Object::new("Other", ObjectData::Mesh(mesh)));
    b.run("material.apply_appearance(object=\"Other\", material=\"gold\")");
    b.run("material.apply_appearance(object=\"Cube\", material=\"brass\", faces=[0, 0, 0.5])");
    assert_eq!(b.seen(cube, 1), "Brass");
    assert_eq!(b.seen(other, 1), "Gold");
    assert_eq!(
        (b.seen(cube, 0), b.seen(other, 0)),
        ("Steel".into(), "Gold".into())
    );
}

#[test]
fn a_face_of_a_body_is_painted_and_found_again_when_the_body_changes() {
    let (mut b, _, _) = Bench::new();
    b.run("draft.new(plane=\"xy\")");
    b.run("draft.rectangle(a=(-0.1, -0.05, 0), b=(0.1, 0.05, 0))");
    b.run("feature.extrude(distance=0.05)");
    let mut all = b.doc.objects();
    let (body, _) = all.find(|(_, o)| !o.features.is_empty()).expect("a body");
    drop(all);
    b.doc.selection.clear();
    b.doc.selection.add(body);
    let shown = |b: &Bench| kreate_scene::feature::body_of(&b.doc, body).unwrap();
    let count = shown(&b).num_faces() as usize;
    let top = |b: &Bench| {
        let m = shown(b);
        let layer = m.attributes().get_i32(names::MATERIAL_INDEX);
        let patches = kreate_mesh::patches::Patches::of(&m);
        let up = (0..m.num_faces()).find(|f| patches.normal(*f).z > 0.9);
        layer.map_or(0, |l| l[up.expect("a top") as usize])
    };
    b.run("material.apply_physical(preset=\"steel\")");
    b.run("material.apply_appearance(material=\"brass\", faces=[0, 0, 0.05])");
    let slot = top(&b) as usize;
    assert!(slot > 0);
    assert_eq!(b.seen(body, slot), "Brass");
    assert_eq!(b.made(body, slot), "Steel");
    assert!(Bench::faces(&shown(&b))[0] < count);
    // Thicker: the top is higher, and brass.
    let name = b.doc.object(body).unwrap().name.clone();
    b.run(&format!(
        "feature.set(body=\"{name}\", index=0, amount=0.12)"
    ));
    assert_eq!(top(&b) as usize, slot);
    // As a mesh, too.
    b.run("material.clear_appearance(faces=[0, 0, 0.12])");
    assert_eq!(top(&b), 0);
    assert!(b.doc.object(body).unwrap().looks.faces.is_empty());
}

#[test]
fn a_material_is_replaced_wherever_it_is_and_goes() {
    let (mut b, mesh, cube) = Bench::new();
    let other = b
        .doc
        .add_object(Object::new("Other", ObjectData::Mesh(mesh)));
    b.run("material.apply_appearance(object=\"Other\", material=\"brass\")");
    b.run("material.duplicate(material=\"Brass\", name=\"Old brass\")");
    b.run("material.set_properties(material=\"Old brass\", roughness=0.7)");
    let rough = |b: &Bench, name: &str| {
        let mut all = b.doc.materials();
        all.find(|(_, m)| m.name == name).map(|(_, m)| m.roughness)
    };
    assert_eq!(rough(&b, "Old brass"), Some(0.7));
    assert_ne!(rough(&b, "Brass"), Some(0.7), "the one it was copied from");
    let said = b.run("material.replace(material=\"Brass\", with=\"Old brass\")");
    assert_eq!(said.as_deref(), Some("in one place"));
    assert_eq!(b.seen(other, 0), "Old brass");
    assert_eq!(rough(&b, "Brass"), None);
    b.run("material.select_objects(material=\"Old brass\")");
    assert_eq!(b.doc.selection.objects, [other]);
    b.run("material.delete(material=\"Old brass\")");
    assert_eq!(
        (b.seen(other, 0), b.seen(cube, 0)),
        ("Steel".into(), "Steel".into())
    );
    let (said, _) = b.asked("material.delete(material=\"Stele\")");
    assert!(
        said.unwrap_err().contains("Steel"),
        "the nearest is offered"
    );
}

#[test]
fn a_figure_is_ones_own_only_where_it_is_not_the_librarys() {
    use kreate_scene::engineering::Property;
    let (mut b, _, cube) = Bench::new();
    b.run("material.set_physical(yield_strength=355)");
    let steel = b.doc.material_at(cube, 0).unwrap().clone();
    let own: Vec<_> = steel.engineering.iter().collect();
    assert_eq!(own, [(Property::YieldStrength, 355.0)]);
    assert_eq!(steel.density, Some(7850.0));
    let all = kreate_scene::material_library::engineering_of(&steel);
    assert_eq!(all.get(Property::Stiffness), Some(210.0));
    let (same, _) = b.asked("material.set_physical(yield_strength=355)");
    assert_eq!(same, Ok(OpResult::Cancelled));
}

/// A table's legs want the grain up and its top along: the legs get an oak of
/// their own, and once.
#[test]
fn the_grain_is_turned_on_the_selected_parts_alone() {
    let (mut b, _, top) = Bench::new();
    b.run("material.apply_physical(preset=\"oak\")");
    let mut legs = Vec::new();
    for n in 0..2 {
        let mesh = b.doc.add_mesh(kreate_mesh::primitives::cube(0.1));
        let leg = Object::new(format!("Leg {n}"), ObjectData::Mesh(mesh));
        legs.push(b.doc.add_object(leg));
        b.run(&format!(
            "material.apply_physical(object=\"Leg {n}\", preset=\"oak\")"
        ));
    }
    let oaks = |b: &Bench| {
        b.doc
            .materials()
            .filter(|(_, m)| m.name.starts_with("Oak"))
            .count()
    };
    assert_eq!(oaks(&b), 1);
    for n in 0..2 {
        b.run(&format!(
            "material.set_grain(object=\"Leg {n}\", axis=\"z\")"
        ));
    }
    assert_eq!(oaks(&b), 2, "one for both legs");
    let axis = |b: &Bench, id| b.doc.material_at(id, 0).unwrap().grain.axis();
    assert_eq!(axis(&b, top), Some(0));
    assert_eq!([axis(&b, legs[0]), axis(&b, legs[1])], [Some(2); 2]);
    // What a line leaves out stays.
    b.run("material.set_grain(object=\"Leg 0\", scale=2)");
    let leg = b.doc.material_at(legs[0], 0).unwrap();
    assert_eq!((leg.grain.axis(), leg.grain.scale), (Some(2), 2.0));
    let (plain, _) = b.asked("material.apply_physical(object=\"Cube\", preset=\"chrome\")");
    assert_eq!(plain, Ok(OpResult::Finished));
    let (none, _) = b.asked("material.set_grain(object=\"Cube\", axis=\"y\")");
    assert!(none.unwrap_err().contains("no grain"));
}

/// A slot taken away takes what each object says of it along.
#[test]
fn a_slot_goes_with_its_look() {
    let (mut b, _, cube) = Bench::new();
    b.run("material.add_slot()");
    b.run("material.link(slot=1, uid=\"brass\")");
    b.run("material.apply_appearance(material=\"gold\", slot=1)");
    assert_eq!(b.seen(cube, 1), "Gold");
    b.run("material.remove_slot(slot=0)");
    assert_eq!(
        (b.seen(cube, 0), b.made(cube, 0)),
        ("Gold".into(), "Brass".into())
    );
}

#[test]
fn joined_parts_keep_their_looks_and_their_stuff() {
    let (mut b, _, cube) = Bench::new();
    let mesh = b.doc.add_mesh(kreate_mesh::primitives::cube(0.1));
    b.doc
        .add_object(Object::new("Other", ObjectData::Mesh(mesh)));
    b.run("material.apply_physical(object=\"Other\", preset=\"steel\")");
    b.run("material.apply_appearance(object=\"Other\", material=\"gold\")");
    b.run("object.join(objects=[\"Other\", \"Cube\"])");
    assert_eq!(
        (b.seen(cube, 0), b.seen(cube, 1)),
        ("Steel".into(), "Gold".into())
    );
    assert_eq!(b.made(cube, 1), "Steel");
}

/// What the Materials window does with one that is there already, or with one
/// of the library's: by name, and not by the slot of whatever is selected.
#[test]
fn a_material_is_put_on_renamed_and_turned_by_its_name() {
    let (mut b, _, cube) = Bench::new();
    b.run("material.duplicate(material=\"library:oak\", name=\"Bench Top\")");
    b.run("material.apply_physical(preset=\"Bench Top\")");
    assert_eq!(b.made(cube, 0), "Bench Top");
    b.run("material.rename(material=\"Bench Top\", name=\"Desk Top\")");
    b.doc.selection.clear();
    b.run("material.set_grain(material=\"Desk Top\", axis=\"y\")");
    let desk = b.doc.material_at(cube, 0).unwrap();
    assert_eq!(
        (desk.name.as_str(), desk.grain.axis()),
        ("Desk Top", Some(1))
    );
    let (none, _) = b.asked("material.rename(material=\"Desk Tip\", name=\"x\")");
    assert!(none.unwrap_err().contains("Desk Top"));
    b.doc.selection.add(cube);
    b.run("material.apply_appearance(material=\"library:brass\", name=\"Messing\")");
    assert_eq!(
        (b.seen(cube, 0), b.made(cube, 0)),
        ("Messing".into(), "Desk Top".into())
    );
}
