use super::*;
use kreate_scene::document::ObjectData;

/// A document that lines are run on, one after another.
struct Bench {
    registry: OperatorRegistry,
    doc: Document,
    history: History,
}

impl Bench {
    fn new() -> Self {
        let mut registry = OperatorRegistry::new();
        crate::register_builtin(&mut registry);
        Self {
            registry,
            doc: Document::new(),
            history: History::new(),
        }
    }

    fn line(&mut self, line: &str) -> Result<(OpResult, Vec<String>), String> {
        let apart = take_apart(&self.registry, line).map_err(|e| e.to_string())?;
        let named = objects_called(&self.doc, &apart.objects)?;
        if !named.is_empty() {
            self.doc.selection.clear();
            self.doc.selection.add_all(named);
        }
        let ctx = Context::default();
        self.history
            .run_line(&self.registry, &mut self.doc, None, &ctx, &apart)
            .map_err(|e| e.to_string())
    }

    /// Runs lines that all have to do something.
    fn run(&mut self, lines: &str) {
        for line in lines.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let done = self.line(line).unwrap_or_else(|e| panic!("{line}: {e}"));
            assert_eq!(done.0, OpResult::Finished, "{line}: {:?}", done.1);
        }
    }

    fn fails(&mut self, line: &str) -> String {
        match self.line(line) {
            Err(e) => e,
            Ok(done) => panic!("{line}: {done:?}"),
        }
    }

    fn named(&self, name: &str) -> ObjectId {
        let mut all = self.doc.objects();
        let found = all.find(|(_, o)| o.name == name);
        found
            .unwrap_or_else(|| panic!("no {name}: {:?}", self.names()))
            .0
    }

    fn names(&self) -> Vec<String> {
        self.doc.objects().map(|(_, o)| o.name.clone()).collect()
    }

    fn material_of(&self, name: &str) -> Option<String> {
        let id = self.doc.material_id_at(self.named(name), 0)?;
        self.doc.material(id).map(|m| m.name.clone())
    }

    fn at(&self, name: &str) -> kreate_math::DVec3 {
        self.doc.world_transform(self.named(name)).translation
    }
}

#[test]
fn one_line_makes_places_names_and_paints() {
    let mut b = Bench::new();
    b.run(
        r##"
        material.new(name="Red", color="#cc2211")
        object.add_primitive(shape="cube", name="Top", dimensions=(1.6, 0.8, 0.04), location=(0, 0, 0.7), material="Red")
        object.add_text(text="EXIT", name="Sign", location=(0, 0, 2.2), rotation=(90deg, 0, 0), material="Red", parent="Top")
        "##,
    );
    assert_eq!(b.material_of("Top").as_deref(), Some("Red"));
    assert_eq!(b.material_of("Sign").as_deref(), Some("Red"));
    assert_eq!(b.at("Sign").to_array(), [0.0, 0.0, 2.2]);
    let sign = b.doc.object(b.named("Sign")).unwrap();
    assert_eq!(sign.parent, Some(b.named("Top")));
    let top = b.doc.object(b.named("Top")).unwrap();
    assert_eq!(top.transform.scale.to_array(), [1.0; 3], "made that big");
    let (lo, hi) = b.doc.object_world_bounds(b.named("Top")).unwrap();
    assert!(((hi - lo) - kreate_math::DVec3::new(1.6, 0.8, 0.04)).length() < 1e-6);
    // What was made is what is selected, whatever was done on the way.
    assert_eq!(b.doc.selection.objects.to_vec(), [b.named("Sign")]);
}

/// An assistant reads what was done in the words it was asked for in, not with
/// everything the operator does anyway or that was left as it was.
#[test]
fn a_step_is_told_as_briefly_as_it_was_said() {
    let mut b = Bench::new();
    let mut told = |line: &str| {
        b.run(line);
        let step = b.history.last().unwrap();
        let brief = step.to_script_brief(b.registry.get(&step.op_id), 40);
        brief.trim_start_matches("kreate.ops.").to_string()
    };
    for (said, told_as) in [
        (
            r#"object.add_primitive(shape="cube", dimensions=(0.2, 0.1, 0.06), location=(0, 3, 1.3599999999999999))"#,
            r#"object.add_primitive(dimensions=(0.2, 0.1, 0.06), location=(0.0, 3.0, 1.36))"#,
        ),
        (
            "physics.rigid_body_set(mass=2.5)",
            "physics.rigid_body_set(mass=2.5)",
        ),
        // Back to what it is anyway: said, all the same.
        (
            "physics.rigid_body_set(mass=1)",
            "physics.rigid_body_set(mass=1.0)",
        ),
        (
            "object.rename(name=\"Brick\")",
            "object.rename(name=\"Brick\")",
        ),
    ] {
        assert_eq!(told(said), told_as);
    }
    let points: Vec<String> = (0..60).map(|i| i.to_string()).collect();
    let line = format!("object.add_curve(points=[{}])", points.join(", "));
    assert_eq!(
        told(&line),
        "object.add_curve(points=\"[0.0, 1.0, 2.0, 3.0, 4.0, 5.0]… (60 numbers)\")"
    );
    // What it is done again by is whole.
    assert!(b.history.last().unwrap().to_script_call().contains("59.0]"));
}

#[test]
fn a_material_of_the_library_is_made_once() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="A", material="oak")
        object.add_primitive(shape="cube", name="B", material="Oak")
        "#,
    );
    assert_eq!(b.material_of("A").as_deref(), Some("Oak"));
    assert_eq!(b.material_of("B").as_deref(), Some("Oak"));
    assert_eq!(b.doc.material_count(), 1);
}

#[test]
fn a_wrong_name_is_told_before_anything_is_made() {
    let mut b = Bench::new();
    b.run(r#"object.add_primitive(shape="cube", name="Table")"#);
    let before = b.history.cursor();
    let e = b.fails(r#"object.add_primitive(shape="cube", parent="Tabel")"#);
    assert!(e.contains("`parent`") && e.contains("mean Table"), "{e}");
    let e = b.fails(r#"object.add_primitive(shape="cube", material="oakk")"#);
    assert!(e.contains("`material`") && e.contains("oak"), "{e}");
    let e = b.fails(r#"object.add_primitive(shape="cube", locaton=(0, 0, 1))"#);
    assert!(e.contains("location"), "{e}");
    assert_eq!(b.names(), ["Table"]);
    assert_eq!(b.history.cursor(), before);
}

#[test]
fn half_a_line_is_not_left_behind() {
    let mut b = Bench::new();
    b.run(r#"object.add_primitive(shape="cube", name="Table")"#);
    let before = b.history.cursor();
    // An empty has no surface: known only once it is there.
    let e = b.fails(r#"object.add_empty(name="Pivot", material="oak")"#);
    assert!(e.contains("no surface"), "{e}");
    assert_eq!(b.names(), ["Table"]);
    assert_eq!(b.history.cursor(), before);
    assert!(!b.history.can_redo(), "nobody is to redo half a line");
    assert_eq!(b.doc.selection.active, Some(b.named("Table")));
}

#[test]
fn a_modifier_is_added_as_it_is_meant() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="Cutter", location=(0.2, 0, 0))
        object.add_primitive(shape="cube", name="Block")
        object.modifier_add(kind="mirror")
        object.modifier_add(kind="array", count=4, relative=(1.5, 0, 0))
        object.modifier_add(kind="boolean", target="Cutter", object="Block")
        object.modifier_set_array(count=5)
        "#,
    );
    use kreate_scene::modifier::ModifierKind;
    let block = b.doc.object(b.named("Block")).unwrap();
    assert_eq!(block.modifiers.len(), 3);
    let ModifierKind::Array(array) = &block.modifiers[1].kind else {
        panic!("{:?}", block.modifiers[1]);
    };
    assert_eq!((array.count, array.relative.x), (5, 1.5));
    let ModifierKind::Boolean(boolean) = &block.modifiers[2].kind else {
        panic!("{:?}", block.modifiers[2]);
    };
    let cutter = b.doc.object_uid(b.named("Cutter")).unwrap();
    assert_eq!(boolean.operand, cutter);
    let e = b.fails(r#"object.modifier_add(kind="array", width=0.1)"#);
    assert!(e.contains("count"), "{e}");
}

#[test]
fn a_setter_says_why_it_did_nothing() {
    let mut b = Bench::new();
    b.run(r#"object.add_primitive(shape="cube", name="Block")"#);
    let (result, said) = b.line("object.modifier_set_bevel(width=0.01)").unwrap();
    assert_eq!(result, OpResult::Cancelled);
    assert!(said[0].contains("modifier_add"), "{said:?}");
    b.run(r#"object.modifier_add(kind="mirror")"#);
    let (_, said) = b
        .line("object.modifier_set_bevel(index=0, width=0.01)")
        .unwrap();
    assert!(said[0].contains("mirror"), "{said:?}");
}

#[test]
fn several_objects_are_named_in_a_list() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="A")
        object.add_primitive(shape="cube", name="B", location=(1, 0, 0))
        object.add_primitive(shape="cube", name="C", location=(2, 0, 0))
        object.select(name=["A", "B"])
        object.translate(translation=(0, 1, 0))
        object.translate(object=["B", "C"], translation=(0, 0, 1))
        "#,
    );
    assert_eq!(b.at("A").to_array(), [0.0, 1.0, 0.0]);
    assert_eq!(b.at("B").to_array(), [1.0, 1.0, 1.0]);
    assert_eq!(b.at("C").to_array(), [2.0, 0.0, 1.0]);
    assert_eq!(b.doc.selection.active, Some(b.named("C")), "the last one");
    let e = b.fails("object.delete(object=[])");
    assert!(e.contains("empty"), "{e}");
    assert_eq!(b.names().len(), 3);
}

#[test]
fn a_line_is_done_to_every_object_it_names() {
    let mut b = Bench::new();
    b.run(
        r##"
        object.add_primitive(shape="cube", name="Leg 1", material="oak")
        object.add_primitive(shape="cube", name="Leg 2", location=(1, 0, 0))
        object.add_primitive(shape="cube", name="Leg 3", location=(2, 0, 0))
        object.add_primitive(shape="cube", name="Top", location=(0, 0, 1))
        material.new(name="Red", color="#cc2211")
        "##,
    );
    let before = b.history.cursor();
    b.run(
        r#"
        material.link(objects="Leg*", uid="Red")
        object.set_dimensions(objects=["Leg 1", "Leg ?"], dimensions=(0.05, 0.05, 0.7))
        object.modifier_add(objects=["Leg 1", "Leg 3"], kind="bevel", width=0.004, segments=3)
        "#,
    );
    for leg in ["Leg 1", "Leg 2", "Leg 3"] {
        assert_eq!(b.material_of(leg).as_deref(), Some("Red"), "{leg}");
        let (lo, hi) = b.doc.object_world_bounds(b.named(leg)).unwrap();
        let size = hi - lo;
        assert!(
            (size - kreate_math::DVec3::new(0.05, 0.05, 0.7)).length() < 1e-6,
            "{leg}: {size}"
        );
    }
    assert_eq!(b.material_of("Top"), None);
    let bevels = |b: &Bench, name: &str| {
        let all = &b.doc.object(b.named(name)).unwrap().modifiers;
        all.iter()
            .map(|m| match &m.kind {
                kreate_scene::modifier::ModifierKind::Bevel(m) => (m.width, m.segments),
                other => panic!("{other:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(bevels(&b, "Leg 1"), [(0.004, 3)]);
    assert_eq!(bevels(&b, "Leg 2"), []);
    assert_eq!(bevels(&b, "Leg 3"), [(0.004, 3)]);
    assert_eq!(b.doc.selection.objects.len(), 2, "those it named");
    assert_eq!(b.doc.selection.active, Some(b.named("Leg 3")), "the last");

    // All of it can be undone, and done again: each step finds selected what
    // it was done to.
    let after = b.history.cursor();
    while b.history.cursor() > before {
        assert!(b.history.undo(&mut b.doc));
    }
    assert_eq!(b.material_of("Leg 1").as_deref(), Some("Oak"));
    assert_eq!(b.material_of("Leg 2"), None);
    let ctx = Context::default();
    while b.history.cursor() < after {
        assert!(b.history.redo(&b.registry, &mut b.doc, &ctx).unwrap());
    }
    for leg in ["Leg 1", "Leg 2", "Leg 3"] {
        assert_eq!(b.material_of(leg).as_deref(), Some("Red"), "{leg}");
    }
    assert_eq!(bevels(&b, "Leg 1"), [(0.004, 3)]);
    assert_eq!(bevels(&b, "Leg 3"), [(0.004, 3)]);
}

#[test]
fn what_is_said_of_some_of_them_says_of_which() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="A", material="oak")
        object.add_primitive(shape="cube", name="B")
        "#,
    );
    // One of them has it already.
    let (result, said) = b
        .line(r#"material.link(objects=["A", "B"], uid="Oak")"#)
        .unwrap();
    assert_eq!(result, OpResult::Finished);
    assert_eq!(said, ["A: slot 0 already holds that material"]);
    assert_eq!(b.material_of("B").as_deref(), Some("Oak"));
    // And now both: said once, and nothing is left in the history.
    let before = b.history.cursor();
    let (result, said) = b
        .line(r#"material.link(objects=["A", "B"], uid="Oak")"#)
        .unwrap();
    assert_eq!(result, OpResult::Cancelled);
    assert_eq!(said, ["slot 0 already holds that material"]);
    assert_eq!(b.history.cursor(), before);
}

#[test]
fn a_line_that_one_of_them_refuses_is_done_to_none() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="A")
        object.add_empty(name="Pivot")
        material.new(name="Red")
        "#,
    );
    let before = b.history.cursor();
    let e = b.fails(r#"material.link(objects=["A", "Pivot"], uid="Red")"#);
    assert!(e.starts_with("Pivot: "), "{e}");
    assert_eq!(b.material_of("A"), None);
    assert_eq!(b.history.cursor(), before);
    let e = b.fails(r#"material.link(objects="Legs*", uid="Red")"#);
    assert!(e.contains("no object's name fits \"Legs*\""), "{e}");
}

#[test]
fn a_material_made_for_objects_is_on_them() {
    let mut b = Bench::new();
    b.run(
        r##"
        object.add_primitive(shape="cube", name="Board", material="oak")
        object.add_primitive(shape="cube", name="Shelf")
        object.add_primitive(shape="cube", name="Knob")
        material.new(name="Paint", color="#336699", objects=["Board", "Shelf"])
        material.new(object="Knob", roughness=0.2)
        material.new(name="Spare")
        "##,
    );
    assert_eq!(b.material_of("Board").as_deref(), Some("Paint"));
    assert_eq!(b.material_of("Shelf").as_deref(), Some("Paint"));
    assert_eq!(b.material_of("Knob").as_deref(), Some("Material"));
    // One of the library's is as good as one that is there.
    b.run(r#"material.link(objects=["Knob", "Shelf"], uid="Brushed steel")"#);
    assert_eq!(b.material_of("Knob").as_deref(), Some("Brushed Steel"));
    assert_eq!(b.material_of("Shelf"), b.material_of("Knob"));
    // The library's two, the paint, the knob's first and the one on nothing.
    assert_eq!(b.doc.material_count(), 5);
    let e = b.fails(r#"material.new(name="Gold", object="Knob", slot=3)"#);
    assert!(e.contains("Knob") && e.contains("slot"), "{e}");
    assert_eq!(b.doc.material_count(), 5, "none is left behind");
}

#[test]
fn every_operator_that_is_done_one_at_a_time_is_there() {
    let b = Bench::new();
    // A Windows checkout may have put carriage returns into it.
    let source = include_str!("../apart.rs").replace('\r', "");
    let list = source.split("fn one_at_a_time").nth(1).unwrap();
    let list = list.split("\n}\n").next().unwrap();
    let ids: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
    assert!(ids.len() > 40, "{ids:?}");
    for id in ids {
        let there = match id.ends_with('_') {
            true => b.registry.iter().any(|i| i.id.starts_with(id)),
            false => b.registry.get(id).is_some(),
        };
        assert!(there, "{id}");
    }
}

#[test]
fn a_name_fits_a_pattern() {
    for (pattern, name, does) in [
        ("Leg*", "Leg.001", true),
        ("Leg*", "Leg", true),
        ("*eg*1", "Leg.001", true),
        ("Leg?", "Leg", false),
        ("Leg.00?", "Leg.002", true),
        ("Leg", "Leg.001", false),
        ("*", "", true),
    ] {
        assert_eq!(fits(pattern, name), does, "{pattern} {name}");
    }
}

#[test]
fn a_copy_comes_with_all_that_hangs_from_it() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="Seat", location=(0, 0, 0.45))
        object.add_primitive(shape="cube", name="Leg", location=(0.2, 0.2, 0.2), parent="Seat")
        object.duplicate(object="Seat", children=True, name="Seat 2", location=(2, 0, 0.45))
        "#,
    );
    assert_eq!(b.names().len(), 4);
    let copy = b.named("Seat 2");
    assert_eq!(b.doc.selection.objects.to_vec(), [copy]);
    let of_copy = b.doc.objects().find(|(_, o)| o.parent == Some(copy));
    let leg = of_copy.expect("a leg of its own").0;
    let at = b.doc.world_transform(leg).translation;
    assert!(
        (at - kreate_math::DVec3::new(2.2, 0.2, 0.2)).length() < 1e-9,
        "{at}"
    );
    assert_eq!(b.at("Leg").to_array(), [0.2, 0.2, 0.2]);
}

#[test]
fn a_camera_is_made_looking_at_its_subject() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="Box", location=(3, 1, 0.5))
        object.add_camera(name="Shot", location=(0, -6, 2), look_at="Box", fit=True)
        object.add_light(kind="spot", name="Key", location=(0, -3, 4), look_at=(3, 1, 0.5))
        "#,
    );
    for name in ["Shot", "Key"] {
        let world = b.doc.world_transform(b.named(name));
        let way = world
            .transform_vector3(kreate_math::DVec3::NEG_Z)
            .normalize();
        let to = kreate_math::DVec3::new(3.0, 1.0, 0.5) - world.translation;
        assert!(to.normalize().dot(way) > 1.0 - 1e-9, "{name}: {way}");
    }
    let shot = b.doc.object(b.named("Shot")).unwrap();
    assert!(matches!(shot.data, ObjectData::Camera(_)));
}

/// A picture of everything, or of these: from one side the camera stands
/// square before the middle of them, and further off the wider they stand.
#[test]
fn a_camera_takes_in_several_things_or_all() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="Chair.001", location=(-2, 0, 0))
        object.add_primitive(shape="cube", name="Chair.002", location=(2, 0, 0))
        object.add_primitive(shape="cube", name="Tower", location=(9, 0, 0))
        object.add_camera(name="All", location=(0, -4, 0), look_at="*", fit=True)
        object.add_camera(name="Chairs", location=(0, -4, 0), look_at=["Chair*"], fit=True)
        object.add_camera(name="Two", location=(0, -4, 0), look_at=["Chair.002", "Tower"])
        "#,
    );
    let looks = |name: &str| {
        let world = b.doc.world_transform(b.named(name));
        let way = world.transform_vector3(kreate_math::DVec3::NEG_Z);
        (world.translation, way.normalize())
    };
    for (name, middle) in [("All", 3.5), ("Chairs", 0.0), ("Two", 5.5)] {
        let (eye, way) = looks(name);
        let at = eye + way * (-eye.y / way.y);
        assert!(
            (at.x - middle).abs() < 1e-6 && at.z.abs() < 1e-6,
            "{name}: {at}"
        );
    }
    let off = |name: &str| (looks(name).0.x, looks(name).0.y);
    assert!(
        off("All").1 < off("Chairs").1,
        "{:?} {:?}",
        off("All"),
        off("Chairs")
    );
}

#[test]
fn a_part_goes_into_a_collection_that_is_made_for_it() {
    let mut b = Bench::new();
    b.run(
        r#"
        object.add_primitive(shape="cube", name="A", collection="Furniture")
        object.add_primitive(shape="cube", name="B", collection="Furniture")
        "#,
    );
    let there = b.doc.find_collection("Furniture").expect("made");
    for name in ["A", "B"] {
        assert_eq!(b.doc.collection_of(b.named(name)), Some(there), "{name}");
    }
}

#[test]
fn a_line_that_makes_nothing_has_nothing_said_of_it() {
    let mut b = Bench::new();
    b.run(r#"object.add_primitive(shape="cube", name="A")"#);
    let e = b.fails(r#"object.shade_smooth(smooth=True, name="B")"#);
    assert!(e.contains("object=\"Name\""), "{e}");
    let e = b.fails(r#"object.translate(translation=(0, 0, 1), material="oak")"#);
    assert!(e.contains("material"), "{e}");
}

#[test]
fn a_parameter_may_have_the_name_it_has_elsewhere() {
    let mut s = Bench::new();
    s.run("object.add_primitive(type=\"cube\", name=\"Box\", position=(1, 2, 3))");
    assert_eq!(s.at("Box"), kreate_math::DVec3::new(1.0, 2.0, 3.0));
    s.run("object.translate(object=\"Box\", offset=(0, 0, 1))");
    assert_eq!(s.at("Box").z, 4.0);
    s.run("object.modifier_add(object=\"Box\", type=\"bevel\", width=5mm)");
    let modifiers = &s.doc.object(s.named("Box")).unwrap().modifiers;
    assert_eq!(modifiers.len(), 1);
    // What it does not take under any name is still told, by the word it was
    // given as.
    let why = s.fails("object.translate(object=\"Box\", colour=(1, 0, 0))");
    assert!(why.contains("no parameter `colour`"), "{why}");
}

/// A person is who a line names, and the skeleton is theirs; put somewhere,
/// the two go once and together.
#[test]
fn a_person_is_named_and_not_their_skeleton() {
    let mut s = Bench::new();
    s.run(
        "kreate.ops.object.add_human(name=\"Ann\", skeleton=True, height=1.7, \
         scale=(2, 2, 2), location=(3, 0, 0))",
    );
    assert_eq!(s.names().len(), 2, "{:?}", s.names());
    let (ann, rig) = (s.named("Ann"), s.named("Ann Skeleton"));
    assert_eq!(s.doc.object(ann).unwrap().parent, Some(rig));
    assert_eq!(s.doc.selection.active, Some(ann));
    let stands = s.doc.world_transform(ann);
    assert!((stands.translation.x - 3.0).abs() < 1e-9, "{stands:?}");
    assert!((stands.matrix3.x_axis.x - 2.0).abs() < 1e-9, "{stands:?}");
}
