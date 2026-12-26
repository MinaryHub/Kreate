//! A part that came out of a CAD file is worked on as the solid it was there:
//! what is cut from it is cut from its true surfaces, and what is left of them
//! is as round as before.

use std::f64::consts::PI;

use kreate_math::{DAffine3, DQuat, DVec3};
use kreate_ops::script::{objects_called, take_apart};
use kreate_ops::{Context, History, OpResult, OperatorRegistry};
use kreate_scene::document::ObjectId;
use kreate_scene::feature::{exact, Feature, Operation, Shape};
use kreate_scene::modifier::shown_base;
use kreate_scene::Document;

/// A round bar, 20 mm across and as high. Its top is red, and comes first; the
/// rest of it is blue.
const BAR: &str = include_str!("../../kreate-io/tests/assets/bar.step");

struct Bench {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
    bar: ObjectId,
}

impl Bench {
    /// With the bar in the scene.
    fn new() -> Self {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        let read = kreate_io::step_read::parse_step(BAR, "bar");
        let mut doc = Document::new();
        kreate_io::build::build_into(&read.expect("a part"), &mut doc);
        let bar = doc
            .objects()
            .find(|(_, o)| o.name == "Bar")
            .expect("there")
            .0;
        Self {
            registry,
            history: History::new(),
            doc,
            bar,
        }
    }

    fn try_line(&mut self, line: &str) -> Result<OpResult, String> {
        let apart = take_apart(&self.registry, line).expect(line);
        let named = objects_called(&self.doc, &apart.objects).expect(line);
        if !named.is_empty() {
            self.doc.selection.clear();
            self.doc.selection.add_all(named);
        }
        let ctx = Context::default();
        self.history
            .run_line(&self.registry, &mut self.doc, None, &ctx, &apart)
            .map(|done| done.0)
            .map_err(|e| e.to_string())
    }

    #[track_caller]
    fn run(&mut self, script: &str) {
        for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
            assert_eq!(self.try_line(line), Ok(OpResult::Finished), "{line}");
        }
    }

    fn features(&self) -> Vec<&'static str> {
        let bar = self.doc.object(self.bar).expect("there");
        bar.features.iter().map(|f| f.kind_tag()).collect()
    }

    /// How large the bar is as the solid it is, in cubic millimetres.
    #[track_caller]
    fn volume(&self) -> f64 {
        let solid = exact::placed_solid(&self.doc, self.bar, DAffine3::IDENTITY);
        solid.expect("an exact body").volume() * 1e9
    }

    /// The same of the triangles it is shown with.
    fn shown(&self) -> f64 {
        let mesh = shown_base(&self.doc, self.bar).expect("a shape");
        kreate_mesh::measure::mass_properties(&mesh, |p| p).volume * 1e9
    }

    /// Whether an object is still what the file had.
    fn is_the_files(&self, id: ObjectId) -> bool {
        let object = self.doc.object(id).expect("there");
        let mesh = self.doc.mesh(object.mesh().expect("one")).expect("one");
        object.features.is_empty() && mesh.cad_source().is_some()
    }
}

#[track_caller]
fn near(value: f64, wanted: f64, off: f64) {
    assert!(
        (value - wanted).abs() < wanted * off,
        "{value}, not {wanted}"
    );
}

/// Its volume as the file has it.
const WHOLE: f64 = 2000.0 * PI;

#[test]
fn a_fillet_rolls_along_the_true_edge() {
    if !exact::enabled() {
        return;
    }
    // From wherever on its rim: also where the line is that its side closes
    // along.
    for at in [(0.0, 0.01), (0.01, 0.0), (-0.01, 0.0), (0.006, -0.008)] {
        let mut b = Bench::new();
        // Wherever the part is, and however it is turned.
        let place = &mut b.doc.object_mut(b.bar).expect("there").transform;
        place.translation = DVec3::new(0.3, -0.2, 0.1);
        place.rotation = DQuat::from_axis_angle(DVec3::new(0.36, 0.48, 0.8), 1.0);
        let rim = b.doc.world_transform(b.bar);
        let rim = rim.transform_point3(DVec3::new(at.0, at.1, 0.02));
        b.run(&format!(
            r#"feature.round(body="Bar", radius=2mm, edges=({}, {}, {}))"#,
            rim.x, rim.y, rim.z
        ));
        assert_eq!(b.features(), ["imported_brep", "fillet"]);
        // What is taken off is a corner of 2 by 2 but for a quarter of a
        // circle, all the way round.
        let corner = 4.0 - PI;
        let off = 2.0 * PI * (8.0 * corner + 8.0 / 6.0);
        near(b.volume(), WHOLE - off, 1e-9);
        near(b.shown(), WHOLE - off, 1e-2);
        // A body is all of one colour, and most of this one was blue.
        let blue = b.doc.material_at(b.bar, 0).expect("painted").base_color;
        assert!(blue.b > blue.r, "{blue:?}");

        // And it can be taken back.
        assert!(b.history.undo(&mut b.doc), "one to undo");
        assert!(b.is_the_files(b.bar));
        let red = b.doc.material_at(b.bar, 0).expect("painted").base_color;
        assert!(red.r > red.b, "{red:?}");
    }
}

#[test]
fn a_hole_drawn_on_a_part_goes_through_it() {
    if !exact::enabled() {
        return;
    }
    let mut b = Bench::new();
    // Nothing says into what: it is into what it is drawn on.
    b.run(
        r#"draft.new(plane="face", object="Bar", at=(1mm, 0, 20mm), name="Holes")
           draft.point(at=(0, 0, 0))
           feature.hole(diameter=5mm)"#,
    );
    assert_eq!(b.features(), ["imported_brep", "hole"]);
    let drilled = WHOLE - PI * 2.5 * 2.5 * 20.0;
    near(b.volume(), drilled, 1e-9);
    // The next goes on that, by the name of the part or without one.
    b.run(r#"feature.shell(body="Bar", thickness=2mm, open="none")"#);
    assert_eq!(b.features(), ["imported_brep", "hole", "shell"]);
    let inside = PI * (64.0 - 4.5 * 4.5) * 16.0;
    near(b.volume(), drilled - inside, 1e-9);
}

/// Parts of the same shape hold the same mesh. What is done to one of them is
/// not done to the others.
#[test]
fn one_of_several_is_worked_on_alone() {
    if !exact::enabled() {
        return;
    }
    let mut b = Bench::new();
    let other = b.doc.duplicate_linked(b.bar).expect("a second one");
    b.run(r#"feature.round(body="Bar", radius=1mm)"#);
    assert_eq!(b.features(), ["imported_brep", "fillet"]);
    assert!(b.is_the_files(other));
    let rounded = b.shown();
    b.run(r#"feature.to_mesh(body="Bar")"#);
    assert!(b.features().is_empty());
    assert_eq!(b.shown(), rounded);
    assert!(b.is_the_files(other));
    let blue = b.doc.material_at(b.bar, 0).expect("painted").base_color;
    assert!(blue.b > blue.r, "{blue:?}");
}

/// Where the kernel is not there, or cannot do what is asked, the body goes on
/// from the triangles that are kept of the part, and is not gone.
#[test]
fn a_part_the_kernel_makes_nothing_of_is_its_triangles() {
    let mut b = Bench::new();
    b.doc.object_mut(b.bar).expect("there").features = vec![Feature {
        shape: Shape::ImportedBrep {
            brep: b"nothing it can read".to_vec(),
        },
        sketch: kreate_scene::Uid::NONE,
        seeds: Vec::new(),
        operation: Operation::Join,
        order: 1,
        suppressed: false,
        name: "Bar".into(),
    }];
    near(b.shown(), WHOLE, 1e-2);
    b.run(
        r#"draft.new(plane="face", object="Bar", at=(1mm, 0, 20mm), name="Holes")
           draft.point(at=(0, 0, 0))
           feature.hole(diameter=5mm)"#,
    );
    let drilled = WHOLE - PI * 2.5 * 2.5 * 20.0;
    near(b.shown(), drilled, 1e-2);
    b.run(r#"feature.to_mesh(body="Bar")"#);
    near(b.shown(), drilled, 1e-2);
}

/// The solid is what the mesh was cut from, and says nothing of a mesh that
/// has been changed since: that one is worked on as the mesh it is.
#[test]
fn a_part_that_was_changed_is_a_mesh() {
    for change in [true, false] {
        let mut b = Bench::new();
        if change {
            let mesh = b.doc.object(b.bar).expect("there").mesh().expect("one");
            let points = b.doc.mesh_mut(mesh).expect("one").positions_mut();
            points.iter_mut().for_each(|p| p.z *= 1.5);
        } else if exact::enabled() {
            // Without the kernel nothing can be done with a solid either.
            continue;
        }
        let why = b.try_line(r#"feature.round(body="Bar", radius=2mm)"#);
        let why = why.expect_err("no solid to round");
        assert!(why.contains("edit mode"), "{why}");
        assert!(b.features().is_empty());

        let was = b.shown();
        let top = if change { 30 } else { 20 };
        b.run(&format!(
            r#"draft.new(plane="face", object="Bar", at=(0, 0, {top}mm), name="Pocket")
               draft.circle(centre=(0, 0, 0), radius=5mm)
               feature.extrude(distance=-10mm, operation="cut", target="Bar")"#,
        ));
        assert!(b.features().is_empty());
        assert!(!b.is_the_files(b.bar), "it has a pocket now");
        near(was - b.shown(), PI * 250.0, 2e-2);
    }
}
