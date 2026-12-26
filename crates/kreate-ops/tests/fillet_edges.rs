//! A fillet is on the edge it was put on: the one that was pointed at, however
//! near its end that was, all of a round one, and the same one still when a
//! step before it is changed.

use std::f64::consts::PI;

use kreate_math::{DAffine3, DVec3};
use kreate_mesh::MeshData;
use kreate_ops::script::take_apart;
use kreate_ops::{Context, History, OpResult, OperatorRegistry};
use kreate_scene::document::ObjectId;
use kreate_scene::feature::{body_with_status, exact, Shape};
use kreate_scene::topo::EdgeRef;
use kreate_scene::Document;

struct Bench {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
}

impl Bench {
    /// With what these lines make: a body called `Part`.
    fn new(script: &str) -> Self {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        let mut made = Self {
            registry,
            history: History::new(),
            doc: Document::new(),
        };
        for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
            made.run(line);
        }
        made
    }

    /// A block 40 by 20 by 10 mm, its middle over the origin.
    fn block() -> Self {
        Self::new(
            r#"draft.new(plane="xy")
               draft.rectangle(a=(-20mm, -10mm, 0), b=(20mm, 10mm, 0))
               feature.extrude(name="Part", distance=10mm)"#,
        )
    }

    /// A drum 20 mm across and 20 mm high.
    fn drum() -> Self {
        Self::new(
            r#"draft.new(plane="xy")
               draft.circle(centre=(0, 0, 0), radius=10mm)
               feature.extrude(name="Part", distance=20mm)"#,
        )
    }

    #[track_caller]
    fn run(&mut self, line: &str) {
        let apart = take_apart(&self.registry, line).expect(line);
        let ctx = Context::default();
        let done = self
            .history
            .run_line(&self.registry, &mut self.doc, None, &ctx, &apart);
        let done = done.map(|done| done.0).map_err(|e| e.to_string());
        assert_eq!(done, Ok(OpResult::Finished), "{line}");
    }

    /// Its height, in millimetres, which is the length of its first step.
    #[track_caller]
    fn make_high(&mut self, high: f64) {
        let part = self.part();
        let first = &self.doc.object(part).expect("there").features[0].shape;
        let Shape::Extrude { distance, .. } = first else {
            panic!("not an extrusion")
        };
        // To what it is already is no step.
        if (distance - high * 1e-3).abs() > 1e-9 {
            self.run(&format!(
                r#"feature.set(body="Part", index=0, amount={high}mm)"#
            ));
        }
    }

    fn part(&self) -> ObjectId {
        let mut bodies = self.doc.objects().filter(|(_, o)| !o.features.is_empty());
        bodies.next().expect("a body").0
    }

    /// The body, and which of its steps made nothing of it.
    fn made(&self) -> (MeshData, Vec<Option<&'static str>>) {
        let id = self.part();
        let features = &self.doc.object(id).expect("there").features;
        body_with_status(&self.doc, features, self.doc.world_transform(id))
    }

    /// In cubic millimetres: as the solid it is, where the kernel makes one.
    #[track_caller]
    fn volume(&self) -> f64 {
        let (mesh, status) = self.made();
        assert!(status.iter().all(|s| s.is_none()), "{status:?}");
        if exact::enabled() {
            let solid = exact::placed_solid(&self.doc, self.part(), DAffine3::IDENTITY);
            return solid.expect("an exact body").volume() * 1e9;
        }
        kreate_mesh::measure::mass_properties(&mesh, |p| p).volume * 1e9
    }

    /// Which of the edges of a block along X are whole: at the foot in front
    /// and at the back, and at the top the same.
    #[track_caller]
    fn along_x(&self, high: f64) -> [bool; 4] {
        let (mesh, status) = self.made();
        assert!(status.iter().all(|s| s.is_none()), "{status:?}");
        [(-10.0, 0.0), (10.0, 0.0), (-10.0, high), (10.0, high)].map(|(y, z)| {
            [-20.0, 20.0].iter().all(|x| {
                let corner = DVec3::new(*x, y, z) * 1e-3;
                let mut points = mesh.positions().iter();
                points.any(|p| p.as_dvec3().distance(corner) < 1e-7)
            })
        })
    }

    /// The references of its last step, as Kreate up to 0.29 wrote them.
    fn as_before(&mut self, refs: Vec<EdgeRef>) {
        let part = self.part();
        let last = self
            .doc
            .object_mut(part)
            .expect("there")
            .features
            .last_mut();
        let Shape::Round { edge_refs, .. } = &mut last.expect("a step").shape else {
            panic!("not a fillet")
        };
        *edge_refs = refs;
    }
}

#[test]
fn a_fillet_is_on_the_edge_that_was_pointed_at() {
    // 2 mm from its end, where the middle of the edge that goes down from
    // there is much nearer.
    for at in [
        "18mm, -10mm, 10mm",
        "0, -10mm, 10mm",
        "-19.9mm, -10mm, 10mm",
    ] {
        for how in ["radius=2mm", "radius=2mm, chamfer=true"] {
            let mut b = Bench::block();
            b.run(&format!(
                r#"feature.round(body="Part", {how}, edges=({at}))"#
            ));
            assert_eq!(b.along_x(10.0), [true, true, false, true], "{at} {how}");
        }
    }
    // Two of them at once, and one that goes down.
    let mut b = Bench::block();
    b.run(r#"feature.round(body="Part", radius=2mm, edges=(18mm, -10mm, 10mm, -18mm, 10mm, 0))"#);
    assert_eq!(b.along_x(10.0), [true, false, false, true]);
    let mut b = Bench::block();
    b.run(r#"feature.round(body="Part", radius=2mm, edges=(20mm, -10mm, 9mm))"#);
    assert_eq!(b.along_x(10.0), [false, true, false, true]);
}

#[test]
fn a_fillet_stays_on_its_edge_when_the_part_gets_higher() {
    let mut b = Bench::block();
    b.run(r#"feature.round(body="Part", radius=2mm, edges=(7mm, -10mm, 10mm))"#);
    for high in [15.0, 25.0, 60.0, 5.0, 10.0] {
        b.make_high(high);
        assert_eq!(b.along_x(high), [true, true, false, true], "{high}");
        let off = 40.0 * (4.0 - PI);
        let is = 800.0 * high - b.volume();
        assert!((is - off).abs() < off * 0.05, "{high}: {is}, not {off}");
    }
}

/// And when the sketch that the part came from is given other sizes, and the
/// edge goes aside with them.
#[test]
fn a_fillet_goes_with_its_edge_when_the_sketch_changes() {
    use kreate_scene::drawing::EntityKind;
    // Of the block, the edge at the top on the right and the one at the foot
    // at the back. The corner in front on the left stays where it is.
    let mut b = Bench::new(
        r#"draft.new(plane="xy")
           draft.rectangle(a=(-20mm, -10mm, 0), b=(20mm, 10mm, 0))
           draft.constrain(kind="fixed", refs="1.start")
           draft.dimension(kind="aligned", refs="1", value=40mm)
           draft.dimension(kind="aligned", refs="2", value=20mm)
           feature.extrude(name="Part", distance=10mm)
           feature.round(body="Part", radius=2mm, edges=(20mm, 5mm, 10mm, 10mm, 10mm, 0))"#,
    );
    let sketch = b.doc.objects().find(|(_, o)| o.drawing.is_some());
    let (sketch, drawing) = sketch.expect("a sketch");
    let entities = &drawing.drawing.as_ref().expect("one").entities;
    let sizes = entities
        .iter()
        .filter(|e| matches!(e.kind, EntityKind::Dimension(_)));
    let [wide, deep] = sizes.map(|e| e.id.0).collect::<Vec<_>>()[..] else {
        panic!("two sizes")
    };
    let mut was = [40.0, 20.0];
    for (x, y, z) in [
        (40.0, 20.0, 10.0),
        (100.0, 20.0, 10.0),
        (24.0, 60.0, 10.0),
        (30.0, 16.0, 45.0),
        (40.0, 20.0, 10.0),
    ] {
        for (id, now, was) in [(wide, x, was[0]), (deep, y, was[1])] {
            if now != was {
                b.doc.selection.active = Some(sketch);
                b.run(&format!("draft.dimension_set(id={id}, value={now}mm)"));
            }
        }
        was = [x, y];
        b.make_high(z);
        let (mesh, status) = b.made();
        assert!(status.iter().all(|s| s.is_none()), "{status:?}");
        let whole = |x: f64, y: f64, z: f64| {
            let corner = DVec3::new(x - 20.0, y - 10.0, z) * 1e-3;
            let mut points = mesh.positions().iter();
            points.any(|p| p.as_dvec3().distance(corner) < 1e-7)
        };
        let said = format!("{x} {y} {z}");
        let front = [whole(0.0, 0.0, 0.0), whole(x, 0.0, 0.0)];
        let above = [whole(0.0, 0.0, z), whole(x, 0.0, z)];
        assert_eq!((front, above), ([true, true], [true, false]), "{said}");
        let back = [whole(0.0, y, 0.0), whole(x, y, 0.0)];
        let above = [whole(0.0, y, z), whole(x, y, z)];
        assert_eq!((back, above), ([false, false], [true, false]), "{said}");
    }
}

/// With all that the edge runs on in smoothly.
#[test]
fn a_chain_is_rounded_from_a_point_near_its_corner() {
    let mut b = Bench::block();
    let down = ["20mm, -10mm", "20mm, 10mm", "-20mm, 10mm", "-20mm, -10mm"];
    let down = down.map(|at| format!("{at}, 5mm")).join(", ");
    b.run(&format!(
        r#"feature.round(body="Part", radius=4mm, edges=({down}))"#
    ));
    let was = b.volume();
    b.run(
        r#"feature.round(body="Part", radius=1mm, edges=(15.9mm, -10mm, 10mm), tangent_chain=true)"#,
    );
    // Round the outline: 32 and 12 mm twice, and a circle of 4 mm.
    let straight = 88.0 * (1.0 - PI / 4.0);
    let turned = 2.0 * PI * ((4.0 - 0.5) - PI / 4.0 * (3.0 + 4.0 / (3.0 * PI)));
    let off = straight + turned;
    let is = was - b.volume();
    assert!((is - off).abs() < off * 0.05, "{is}, not {off}");
}

/// What a fillet of 2 mm takes off the rim of the drum.
fn rim() -> f64 {
    2.0 * PI * (4.0 * 9.0 - PI * (8.0 + 8.0 / (3.0 * PI)))
}

/// The rim of a drum is one edge, whichever side of it was clicked: also
/// where the line is that its side closes along.
#[test]
fn a_round_edge_is_rounded_from_every_side() {
    let whole = 2000.0 * PI;
    let off = if exact::enabled() { 1e-6 } else { 0.08 };
    for turn in [0.0, 1.0, 10.0, 45.0, 90.0, 180.0, 271.0, 350.0f64] {
        let (sin, cos) = turn.to_radians().sin_cos();
        let mut b = Bench::drum();
        // A polygon is what the drum is without the kernel.
        let was = b.volume();
        assert!((was - whole).abs() < whole * 0.01, "{was}");
        b.run(&format!(
            r#"feature.round(body="Part", radius=2mm, edges=({}, {}, 0.02))"#,
            0.01 * cos,
            0.01 * sin
        ));
        for high in [20.0, 45.0] {
            b.make_high(high);
            let is = was * high / 20.0 - b.volume();
            assert!((is - rim()).abs() < rim() * off, "{turn}: {is}");
            // Its foot is as wide as it was, and its top is not.
            let (mesh, _) = b.made();
            let wide = |z: f64| {
                let at = mesh.positions().iter().map(|p| p.as_dvec3());
                let at = at.filter(|p| (p.z - z * 1e-3).abs() < 1e-7);
                at.map(|p| p.x.hypot(p.y) * 1e3).fold(0.0, f64::max)
            };
            assert!((wide(0.0) - 10.0).abs() < 1e-3, "{turn}: {}", wide(0.0));
            assert!((wide(high) - 8.0).abs() < 0.05, "{turn}: {}", wide(high));
        }
    }
}

/// In a document of Kreate up to 0.29 a fillet has a piece of the body's
/// triangles for its edge, and says no more of it.
#[test]
fn a_fillet_of_an_older_document_is_where_it_was() {
    let piece = |a: DVec3, b: DVec3| EdgeRef {
        feature_order: 1,
        start: a.to_array(),
        mid: ((a + b) * 0.5).to_array(),
        end: b.to_array(),
        length: a.distance(b),
        curve_kind: 255,
        stood: None,
    };
    let mut b = Bench::block();
    b.run(r#"feature.round(body="Part", radius=2mm, edges=(0, -10mm, 10mm))"#);
    let end = |x: f64| DVec3::new(x, -0.01, 0.01);
    b.as_before(vec![piece(end(-0.02), end(0.02))]);
    for high in [10.0, 12.0] {
        b.make_high(high);
        assert_eq!(b.along_x(high), [true, true, false, true], "{high}");
    }
    if !exact::enabled() {
        return;
    }
    // Of a rim it is a short straight one, and the drum was made of flat faces
    // for it on the near side.
    let on = |turn: f64| DVec3::new(turn.cos(), turn.sin(), 2.0) * 0.01;
    for turn in [0.0, 0.7, 1.5, 3.0, 5.0, 6.2] {
        let mut b = Bench::drum();
        b.run(r#"feature.round(body="Part", radius=2mm, edges=(0, 10mm, 20mm))"#);
        b.as_before(vec![piece(on(turn), on(turn + 0.08))]);
        let is = 2000.0 * PI - b.volume();
        assert!((is - rim()).abs() < rim() * 1e-6, "{turn}: {is}");
    }
}

/// A fillet whose edge is gone says so, and rounds no other.
#[test]
fn a_fillet_without_its_edge_rounds_nothing() {
    let mut b = Bench::new(
        r#"draft.new(plane="xy")
           draft.rectangle(a=(-20mm, -10mm, 0), b=(20mm, 10mm, 0))
           feature.extrude(name="Part", distance=10mm)
           draft.new(plane="face", object="Part", at=(0, 0, 10mm), name="Pocket")
           draft.rectangle(a=(-5mm, -5mm, 0), b=(5mm, 5mm, 0))
           feature.extrude(distance=-6mm, operation="cut", target="Part")
           feature.round(body="Part", radius=1mm, edges=(1mm, -5mm, 4mm))"#,
    );
    // In the pocket, round its floor: there it adds.
    let is = b.volume() - (8000.0 - 600.0);
    let more = 10.0 * (1.0 - PI / 4.0);
    assert!((is - more).abs() < more * 0.05, "{is}, not {more}");
    b.run(r#"feature.suppress(body="Part", index=1, suppressed=true)"#);
    let (mesh, status) = b.made();
    assert_eq!(status, [None, None, Some("feature-failed-edges")]);
    let v = kreate_mesh::measure::mass_properties(&mesh, |p| p).volume * 1e9;
    assert!((v - 8000.0).abs() < 1e-2, "{v}");
    b.run(r#"feature.suppress(body="Part", index=1, suppressed=false)"#);
    assert!((b.volume() - (7400.0 + is)).abs() < 1e-3);
}
