//! Drawings made on a part's face, and what is made from them: they stay on
//! that face however often the scene is evaluated and whatever is changed
//! before them on the timeline.

use kreate_math::DVec3;
use kreate_ops::script::{objects_called, take_apart};
use kreate_ops::{Context, History, OpResult, OperatorRegistry};
use kreate_scene::document::ObjectId;
use kreate_scene::modifier::EvalCtx;
use kreate_scene::{Document, ModifierCache};

/// A document as a window has it: evaluated after every line.
struct Bench {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
    cache: ModifierCache,
}

impl Bench {
    fn new() -> Self {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        Self {
            registry,
            history: History::new(),
            doc: Document::new(),
            cache: ModifierCache::new(),
        }
    }

    fn run(&mut self, script: &str) {
        for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let apart = take_apart(&self.registry, line).expect(line);
            let named = objects_called(&self.doc, &apart.objects).expect(line);
            if !named.is_empty() {
                self.doc.selection.clear();
                self.doc.selection.add_all(named);
            }
            let ctx = Context::default();
            let done = self
                .history
                .run_line(&self.registry, &mut self.doc, None, &ctx, &apart);
            let done = done.unwrap_or_else(|e| panic!("{line}: {e}"));
            assert_eq!(done.0, OpResult::Finished, "{line}: {:?}", done.1);
            self.look();
        }
    }

    /// Evaluates the scene once more, and says how many drawings moved.
    fn look(&mut self) -> usize {
        let ctx = EvalCtx::still();
        let moved = self.cache.seat_drawings(&mut self.doc, &ctx);
        self.cache.evaluate_scene(&self.doc, &ctx);
        self.cache.sweep();
        moved
    }

    fn named(&self, name: &str) -> ObjectId {
        let mut all = self.doc.objects();
        all.find(|(_, o)| o.name == name).expect(name).0
    }

    /// How high the top of a part is, in millimetres.
    fn top(&mut self, name: &str) -> f64 {
        let id = self.named(name);
        let mesh = self.cache.evaluated(&self.doc, id, &EvalCtx::still());
        let place = self.doc.world_transform(id);
        let mesh = mesh.expect("a surface");
        let up = mesh
            .positions()
            .iter()
            .map(|p| place.transform_point3(p.as_dvec3()).z);
        (up.fold(f64::NEG_INFINITY, f64::max) * 1e6).round() / 1e3
    }

    /// Where a drawing stands, in millimetres.
    fn at(&self, name: &str) -> DVec3 {
        let at = self.doc.world_transform(self.named(name)).translation;
        (at * 1e6).round() / 1e3
    }

    fn orders(&self, body: &str) -> Vec<(&'static str, u64)> {
        let o = self.doc.object(self.named(body)).unwrap();
        o.features.iter().map(|f| (f.kind_tag(), f.order)).collect()
    }

    fn drawn_after(&self, drawing: &str) -> u64 {
        let o = self.doc.object(self.named(drawing)).unwrap();
        o.host_face.expect("on a face").feature_order
    }
}

const PLATE: &str = r#"
    draft.new(plane="xy", name="Outline")
    draft.rectangle(a=(0, 0, 0), b=(50mm, 25mm, 0), centred=True)
    feature.extrude(name="Plate", distance=10mm)
"#;

const BOSS: &str = r#"
    draft.new(plane="face", object="Plate", at=(5mm, 0, 10mm), name="Boss")
    draft.circle(centre=(0, 0, 0), radius=12mm)
    feature.extrude(distance=20mm, operation="join", target="Plate")
"#;

const BORE: &str = r#"
    draft.new(plane="face", object="Plate", at=(5mm, 0, 30mm), name="Bore")
    draft.circle(centre=(0, 0, 0), radius=6mm)
    feature.extrude(distance=-15mm, operation="cut", target="Plate")
"#;

/// The top of the boss is not the face the boss was drawn on. Looked for on
/// the finished part, it was: the boss went up onto itself, and the part grew
/// by its height at every look.
#[test]
fn a_boss_does_not_climb_onto_itself() {
    let mut b = Bench::new();
    b.run(PLATE);
    b.run(BOSS);
    b.run(BORE);
    for _ in 0..3 {
        assert_eq!(b.look(), 0, "nothing was changed");
        assert_eq!(b.top("Plate"), 30.0);
    }
    assert_eq!(b.at("Boss"), DVec3::new(5.0, 0.0, 10.0));
    assert_eq!(b.at("Bore"), DVec3::new(5.0, 0.0, 30.0));
    // Each goes with its own face: the boss with the plate's, the bore with
    // the boss's.
    b.run(r#"feature.set(body="Plate", index=0, amount=16mm)"#);
    assert_eq!(b.top("Plate"), 36.0);
    b.run(r#"feature.set(body="Plate", index=1, amount=30mm)"#);
    assert_eq!(b.top("Plate"), 46.0);
    assert_eq!(b.at("Boss"), DVec3::new(5.0, 0.0, 16.0));
    assert_eq!(b.at("Bore"), DVec3::new(5.0, 0.0, 46.0));
    assert_eq!(b.look(), 0);
    // And with the part, moved and turned.
    b.run(r#"object.set_transform(object="Plate", location=(0, 0, 1), rotation=(0, 90deg, 0))"#);
    assert_eq!(b.look(), 0);
    let top = b.at("Bore");
    assert!(
        (top - DVec3::new(46.0, 0.0, 995.0)).length() < 1e-2,
        "{top}"
    );
}

/// A part saved while its drawings climbed comes right when it is looked at.
#[test]
fn a_part_that_had_grown_comes_right() {
    let mut b = Bench::new();
    b.run(PLATE);
    b.run(BOSS);
    let boss = b.named("Boss");
    let o = b.doc.object_mut(boss).unwrap();
    o.transform.translation.z += 0.06;
    o.host_face.as_mut().unwrap().center[2] += 0.06;
    assert_eq!(b.top("Plate"), 90.0);
    assert!(b.look() > 0);
    assert_eq!(b.top("Plate"), 30.0);
    assert_eq!(b.look(), 0);
}

/// A cut kept as a modifier, its cutter made from a drawing on the part's
/// face: the bottom of the hole is not that face either.
#[test]
fn a_cutter_is_not_followed_into_its_hole() {
    let mut b = Bench::new();
    b.run(PLATE);
    b.run(
        r#"
        draft.new(plane="face", object="Plate", at=(5mm, 0, 10mm), name="Pocket")
        draft.circle(centre=(0, 0, 0), radius=12mm)
        feature.extrude(name="Cutter", distance=-4mm)
        object.boolean(objects=["Cutter", "Plate"], operation="difference", apply=False)
        "#,
    );
    assert_eq!(b.look(), 0);
    assert_eq!(b.at("Pocket"), DVec3::new(5.0, 0.0, 10.0));
    b.run(r#"feature.set(body="Plate", index=0, amount=16mm)"#);
    assert_eq!(b.at("Pocket"), DVec3::new(5.0, 0.0, 16.0));
    assert_eq!((b.top("Cutter"), b.top("Plate")), (16.0, 16.0));
    assert_eq!(b.look(), 0);
}

/// Rolled back, a feature is made where the marker is: built there once the
/// timeline is rolled on, and what was drawn on the part later is on what it
/// was drawn on still.
#[test]
fn a_feature_made_at_the_marker_is_built_there() {
    let mut b = Bench::new();
    b.run(PLATE);
    b.run(BOSS);
    let first = b.orders("Plate")[0].1;
    b.run(BORE);
    assert_eq!(b.drawn_after("Boss"), first);
    assert_eq!(b.drawn_after("Bore"), first + 1);
    b.run(&format!("feature.rollback(order={first})"));
    // The bore's face is not made yet: it waits where it is.
    assert_eq!(b.at("Bore"), DVec3::new(5.0, 0.0, 30.0));
    assert_eq!(b.top("Plate"), 10.0);
    b.run(r#"feature.round(body="Plate", radius=1mm)"#);
    b.run(r#"feature.rollback(order=-1)"#);
    let after: Vec<(&str, u64)> = ["extrude", "fillet", "extrude", "extrude"]
        .into_iter()
        .zip(first..)
        .collect();
    assert_eq!(b.orders("Plate"), after);
    assert_eq!(b.drawn_after("Boss"), first);
    assert_eq!(b.drawn_after("Bore"), first + 2);
    assert_eq!(b.top("Plate"), 30.0);
    assert_eq!(b.look(), 0);
    // The bore moved before the boss it is drawn on: not on the boss.
    b.run(r#"feature.move(body="Plate", index=3, to=2)"#);
    assert_eq!(b.drawn_after("Bore"), first + 3);
    assert_eq!(b.at("Bore").z, 10.0);
    b.run(r#"feature.move(body="Plate", index=2, to=3)"#);
    assert_eq!(b.drawn_after("Bore"), first + 2);
    assert_eq!(b.at("Bore").z, 30.0);
    assert_eq!(b.top("Plate"), 30.0);
    assert_eq!(b.look(), 0);
}
