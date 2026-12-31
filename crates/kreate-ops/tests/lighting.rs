//! Lamps by what they are for: off the shelf, round a subject, over a room,
//! where a highlight is wanted.

use kreate_math::DVec3;
use kreate_ops::operator::{Context, OpResult, OperatorRegistry};
use kreate_ops::script::{objects_called, take_apart};
use kreate_ops::History;
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::{AreaShape, Background, Document, Light, LightKind, ObjectId};

struct Bench {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
    ctx: Context,
}

impl Bench {
    /// With one cube, a metre wide, its middle at the origin.
    fn new() -> (Self, ObjectId) {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        let cube = doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
        let bench = Self {
            registry,
            history: History::new(),
            doc,
            ctx: Context::default(),
        };
        (bench, cube)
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

    fn refused(&mut self, line: &str) -> String {
        self.asked(line).0.expect_err(line)
    }

    fn called(&self, name: &str) -> ObjectId {
        let found = self.doc.objects().find(|(_, o)| o.name == name);
        found.unwrap_or_else(|| panic!("no {name}")).0
    }

    fn light_of(&self, name: &str) -> &Light {
        let ObjectData::Light(l) = self.doc.object(self.called(name)).unwrap().data else {
            panic!("{name} is no lamp");
        };
        self.doc.light(l).unwrap()
    }

    fn lamps(&self) -> Vec<ObjectId> {
        self.doc.lit_by().map(|(id, _, _)| id).collect()
    }

    /// Where a lamp is, and the way it shines.
    fn stands(&self, name: &str) -> (DVec3, DVec3) {
        let at = self.doc.world_transform(self.called(name));
        let way = (at.matrix3 * DVec3::NEG_Z).normalize();
        (at.translation, way)
    }
}

fn close(a: f64, b: f64, part: f64) -> bool {
    (a - b).abs() <= part * b.abs().max(1e-9)
}

#[test]
fn every_lamp_on_the_shelf_gives_what_its_box_says() {
    let (mut b, _) = Bench::new();
    for f in kreate_scene::fixtures::FIXTURES {
        b.run(&format!(
            "light.add_fixture(fixture=\"{}\", name=\"It\")",
            f.id
        ));
        let light = b.light_of("It").clone();
        assert!(light.effective_intensity() > 0.0, "{}", f.id);
        if let kreate_scene::fixtures::Power::Lumens(lumens) = f.power {
            let gives = light.lumens().expect(f.id);
            assert!(close(gives, lumens, 0.01), "{}: {gives} for {lumens}", f.id);
        }
        b.run("object.delete(object=\"It\")");
    }
    let said = b.refused("light.add_fixture(fixture=\"bulb_60\")");
    assert!(said.contains("bulb_60w"), "{said}");
}

#[test]
fn another_lamp_takes_the_place_of_one() {
    let (mut b, _) = Bench::new();
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"Desk\", location=(1, 2, 3))");
    b.run("light.use_fixture(fixture=\"led_panel_60\")");
    assert!(matches!(b.light_of("Desk").kind, LightKind::Area { .. }));
    assert_eq!(b.stands("Desk").0, DVec3::new(1.0, 2.0, 3.0));
}

#[test]
fn lumens_are_set_for_those_named_and_a_sun_has_its_in_lux() {
    let (mut b, _) = Bench::new();
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"A\")");
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"B\")");
    b.run("light.add_fixture(fixture=\"sun_noon\", name=\"Sun\")");
    b.run("light.set_power(lumens=1600, lights=\"A\")");
    assert!(close(b.light_of("A").lumens().unwrap(), 1600.0, 1e-6));
    assert!(b.light_of("B").lumens().unwrap() < 1000.0);
    b.run("light.set_power(lumens=50000, lights=\"Sun\")");
    let sun = b.light_of("Sun").effective_intensity();
    assert!(close(sun, 50_000.0, 1e-6), "{sun}");
    assert!(b
        .refused("light.set_power(lumens=1, lights=\"Cube\")")
        .contains("no lamp"));
}

/// The reflection of the lamp, seen from the eye, is where it was wanted: the
/// way from the eye, turned back by the surface, ends at the lamp.
#[test]
fn a_highlight_is_put_where_it_is_wanted() {
    let (mut b, _) = Bench::new();
    b.run("light.add_fixture(fixture=\"softbox_90\", name=\"Key\", location=(0, -4, 0))");
    b.run("light.aim(mode=\"reflection\", at=(0.5, 0, 0.2), normal=(1, 0, 0), eye=(4, -3, 1.2))");
    let (at, way) = b.stands("Key");
    let place = DVec3::new(0.5, 0.0, 0.2);
    let look = (place - DVec3::new(4.0, -3.0, 1.2)).normalize();
    let back = look - DVec3::X * 2.0 * look.dot(DVec3::X);
    assert!((at - place).normalize().dot(back) > 0.999_999, "{at}");
    assert!(way.dot(-back) > 0.999_999, "it shines at the place");
    // As far as it was.
    let far = DVec3::new(0.0, -4.0, 0.0).distance(place);
    assert!(close(at.distance(place), far, 1e-6));

    // Square on, from behind, and with a shadow somewhere.
    b.run(
        "light.aim(mode=\"light\", at=(0.5, 0, 0.2), normal=(1, 0, 0), eye=(4, 0, 0), distance=2)",
    );
    assert!(b.stands("Key").0.distance(DVec3::new(2.5, 0.0, 0.2)) < 1e-6);
    b.run("light.aim(mode=\"rim\", at=(0, 0, 0.5), normal=(0, 0, 1), eye=(0, -5, 1), distance=3)");
    let (at, _) = b.stands("Key");
    assert!(at.y > 1.0 && at.z > 0.5, "behind and over it: {at}");
    b.run("light.aim(mode=\"shadow\", at=(0, 0, 0.5), eye=(0, -5, 1), shadow=(1, 0, -0.5), distance=2)");
    let (at, way) = b.stands("Key");
    let to = DVec3::new(1.0, 0.0, -0.5) - DVec3::new(0.0, 0.0, 0.5);
    assert!(way.dot(to.normalize()) > 0.999_999 && at.x < 0.0);
}

/// Every setup lights its subject with about what was asked for from the main
/// lamp, whatever the subject's size, and looks at it.
#[test]
fn a_setup_gives_its_subject_the_lux_asked_for() {
    let kinds = [
        "three_point",
        "product",
        "rembrandt",
        "butterfly",
        "split",
        "high_key",
        "low_key",
        "car",
        "light_tent",
        "warm_and_cold",
    ];
    for kind in kinds {
        for size in [0.05, 1.0, 8.0] {
            let (mut b, cube) = Bench::new();
            b.doc.object_mut(cube).unwrap().transform.scale = DVec3::splat(size);
            let floor = b.doc.object_world_bounds(cube).unwrap().0.z;
            b.run(&format!("light.setup(kind=\"{kind}\", lux=800)"));
            let mut most = 0.0f64;
            for (id, light, at) in b.doc.lit_by() {
                let name = &b.doc.object(id).unwrap().name;
                let way = (at.matrix3 * DVec3::NEG_Z).normalize();
                let to = -at.translation;
                assert!(
                    way.dot(to.normalize()) > 0.999,
                    "{kind}: {name} looks aside"
                );
                let LightKind::Area { shape, .. } = light.kind else {
                    panic!("{kind}: {name} has no face");
                };
                let (w, h) = match shape {
                    AreaShape::Rect { width, height } => (width, height),
                    AreaShape::Ellipse { width, height } => (width, height),
                    AreaShape::Disc { radius } => (radius * 2.0, radius * 2.0),
                };
                let half =
                    (at.matrix3 * DVec3::X * w).z.abs() + (at.matrix3 * DVec3::Y * h).z.abs();
                let low = at.translation.z - half * 0.5;
                assert!(low > floor, "{kind}: {name} stands in the floor: {low}");
                let area = shape.area_m2();
                let lux = light.effective_intensity() * area
                    / (to.length_squared() + area / std::f64::consts::PI);
                most = most.max(lux);
            }
            assert!((799.0..=1100.0).contains(&most), "{kind} at {size}: {most}");
        }
    }
}

#[test]
fn a_setup_takes_the_place_of_the_one_before() {
    let (mut b, _) = Bench::new();
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"Mine\")");
    b.run("light.setup(kind=\"three_point\")");
    assert_eq!(b.lamps().len(), 4);
    b.run("light.setup(kind=\"product\")");
    assert_eq!(
        b.lamps().len(),
        5,
        "the first three are gone, and mine is not"
    );
    b.run("light.setup(kind=\"split\", replace=false)");
    assert_eq!(b.lamps().len(), 7);
}

/// The office of the textbooks: 6 by 4 metres at 500 lux.
#[test]
fn a_room_gets_the_lamps_its_light_takes() {
    let (mut b, cube) = Bench::new();
    b.doc.object_mut(cube).unwrap().transform.scale = DVec3::new(6.0, 4.0, 2.8);
    let said = b
        .run("light.fill_room(fixture=\"led_panel_60\", target=\"Cube\", lux=500)")
        .expect("it says how many");
    let lamps = b.lamps();
    let one = b.doc.lit_by().next().unwrap().1.lumens().unwrap();
    let gives = lamps.len() as f64 * one * 0.6 * 0.8 / 24.0;
    assert!((500.0..900.0).contains(&gives), "{gives} lx, {said}");
    assert!(
        said.starts_with(&format!("{} lamps", lamps.len())),
        "{said}"
    );
    for (_, _, at) in b.doc.lit_by() {
        let at = at.translation;
        assert!(at.x.abs() < 3.0 && at.y.abs() < 2.0, "{at} is outside");
        assert!(at.z < 1.4 && at.z > 1.3, "{at} is not under the ceiling");
    }
    // One bulb for all of them.
    assert_eq!(b.doc.lights().count(), 1);
    assert!(b
        .refused("light.fill_room(target=\"Cube\", fixture=\"sun_noon\")")
        .contains("sky"));
}

#[test]
fn a_lamp_is_told_whom_it_is_for() {
    let (mut b, cube) = Bench::new();
    let mesh = b.doc.object(cube).unwrap().mesh().unwrap();
    let wall = b
        .doc
        .add_object(Object::new("Wall", ObjectData::Mesh(mesh)));
    b.run("light.add_fixture(fixture=\"softbox_90\", name=\"Rim\")");
    let uid = |b: &Bench, id| b.doc.object(id).unwrap().uid;
    let (c, w) = (uid(&b, cube), uid(&b, wall));
    let links = |b: &Bench| b.doc.object(b.called("Rim")).unwrap().light_links.clone();

    b.run("light.link(lights=\"Rim\", objects=\"Cube\", what=\"light\", reach=\"only\")");
    assert!(links(&b).lit.takes([c].into_iter()) && !links(&b).lit.takes([w].into_iter()));
    assert!(links(&b).shadowed.is_all());
    b.run("light.link(lights=\"Rim\", objects=\"Wall\", what=\"light\", reach=\"add\")");
    assert!(links(&b).lit.takes([w].into_iter()));
    b.run("light.link(lights=\"Rim\", objects=\"Wall\", what=\"shadow\", reach=\"all_but\")");
    assert!(!links(&b).shadowed.takes([w].into_iter()));
    b.run("light.link(lights=\"Rim\", what=\"both\", reach=\"all\")");
    assert!(links(&b).is_all());
    assert!(b
        .refused("light.link(lights=\"Rim\", reach=\"only\")")
        .contains("which objects"));
}

#[test]
fn a_spot_throws_a_pattern_and_a_bulb_has_no_use_for_one() {
    let (mut b, _) = Bench::new();
    b.run("object.add_light(kind=\"spot\", name=\"Spot\")");
    for pattern in kreate_ops::ops::lighting::PATTERNS {
        b.run(&format!(
            "light.set_pattern(pattern=\"{pattern}\", object=\"Spot\")"
        ));
        let image = b.light_of("Spot").picture.expect(pattern);
        let image = b.doc.image(image).unwrap();
        let tile = image.tile(0, 0).expect(pattern).bytes();
        let reds: Vec<u8> = tile.chunks(4).map(|p| p[0]).collect();
        let (lo, hi) = (reds.iter().min().unwrap(), reds.iter().max().unwrap());
        assert!(hi - lo > 100, "{pattern} is all alike: {lo} to {hi}");
    }
    b.run("light.set_picture(uid=\"\", object=\"Spot\")");
    assert_eq!(b.light_of("Spot").picture, None);
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"Bulb\")");
    let (result, _) = b.asked("light.set_pattern(object=\"Bulb\")");
    assert_ne!(result, Ok(OpResult::Finished));
}

#[test]
fn a_mix_is_put_on_the_lamps_by_one_step() {
    let (mut b, _) = Bench::new();
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"Key\")");
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"Left\")");
    b.run("light.set_group(group=\"Ceiling\")");
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"Right\")");
    b.run("light.set_group(group=\"Ceiling\")");
    b.run("light.add_fixture(fixture=\"bulb_60w\", name=\"Off\")");
    b.run("world.set_properties(strength=2)");
    let was = b.light_of("Key").lumens().unwrap();
    b.run("light.mix(levels=\"Key = 1.5 #ff0000; Ceiling = 0.5; Off = 0; World = 3\")");
    let key = b.light_of("Key");
    assert!(close(key.lumens().unwrap(), was * 1.5, 1e-6));
    assert!(key.color.r > 0.9 && key.color.g < 1e-6);
    for name in ["Left", "Right"] {
        assert!(close(b.light_of(name).lumens().unwrap(), was * 0.5, 1e-6));
    }
    assert!(!b.doc.object(b.called("Off")).unwrap().visible);
    let strength = |b: &Bench| b.doc.world(b.doc.active_world().unwrap()).unwrap().strength;
    assert!(close(strength(&b), 6.0, 1e-9));
    // One step back is all of it.
    b.history.undo(&mut b.doc);
    assert!(close(b.light_of("Key").lumens().unwrap(), was, 1e-6));
    assert!(close(strength(&b), 2.0, 1e-9));

    // Nothing is changed by one that is wrong in part.
    b.refused("light.mix(levels=\"Key = 2; Nobody = 1\")");
    assert!(close(b.light_of("Key").lumens().unwrap(), was, 1e-6));
    b.refused("light.mix(levels=\"Key\")");
    b.refused("light.mix(levels=\"Cube = 2\")");
}

#[test]
fn a_sky_brings_its_sun_and_keeps_it_with_it() {
    let (mut b, _) = Bench::new();
    b.run("world.set_sky(elevation=60deg, azimuth=180deg)");
    let world = |b: &Bench| b.doc.world(b.doc.active_world().unwrap()).unwrap().clone();
    assert!(matches!(world(&b).background, Background::Sky(_)));
    let (_, light, at) = b.doc.lit_by().next().expect("a sun");
    assert!(matches!(light.kind, LightKind::Sun { .. }));
    let noon = light.effective_intensity();
    let toward = at.matrix3 * DVec3::Z;
    assert!(toward.y < -0.4 && toward.z > 0.8, "in the south: {toward}");
    // What is not named stays: only the sun goes down, and with it its light.
    b.run("world.set_sky(elevation=3deg)");
    assert!((world(&b).sky().unwrap().azimuth - std::f64::consts::PI).abs() < 1e-9);
    assert_eq!(b.lamps().len(), 1);
    let evening = b.doc.lit_by().next().unwrap().1.effective_intensity();
    assert!(evening < noon * 0.5, "{evening} of {noon}");
}

#[test]
fn fog_comes_and_goes() {
    let (mut b, _) = Bench::new();
    b.run("world.set_fog(on=true, visibility=40, height=3)");
    let fog = |b: &Bench| b.doc.world(b.doc.active_world().unwrap()).unwrap().fog;
    assert_eq!(fog(&b).unwrap().visibility, 40.0);
    b.run("world.set_fog(height=5)");
    assert_eq!(fog(&b).unwrap().visibility, 40.0, "what is not named stays");
    b.run("world.set_fog(on=false)");
    assert_eq!(fog(&b), None);
}
