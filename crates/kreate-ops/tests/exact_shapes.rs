//! A taper, a sweep and a loft are the shape they were asked to be, whichever
//! way they are made: by the exact kernel, where it is there, and as a mesh.
//! What is asked of either is the same, and known beforehand.

use std::f64::consts::PI;

use kreate_math::{DAffine3, DVec3};
use kreate_ops::script::{objects_called, take_apart};
use kreate_ops::{Context, History, OpResult, OperatorRegistry};
use kreate_scene::feature::shapes::loft_order;
use kreate_scene::feature::{body_with_status, exact, ExtrudeMore, Shape, NOT_EXACT};
use kreate_scene::Document;

/// A block 40 by 20 by 10 mm called `Part`, its middle over the origin.
const BLOCK: &str = r#"draft.new(plane="xy", name="Block")
    draft.rectangle(a=(-20mm, -10mm, 0), b=(20mm, 10mm, 0))
    feature.extrude(name="Part", distance=10mm)"#;

/// The outline that block is made of.
const OUTLINE: &str = r#"draft.new(plane="xy")
    draft.rectangle(a=(-20mm, -10mm, 0), b=(20mm, 10mm, 0))"#;

/// What a script's body is, in millimetres.
#[derive(Debug)]
struct Made {
    volume: f64,
    lo: DVec3,
    hi: DVec3,
    /// Made by the kernel, all of it.
    exact: bool,
}

/// The scene these lines make, or what the first that fails says.
fn run(script: &str) -> Result<Document, String> {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut history = History::new();
    let mut doc = Document::new();
    for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let told = |why: String| format!("{line}: {why}");
        let apart = take_apart(&registry, line).map_err(|e| told(e.to_string()))?;
        if !apart.objects.is_empty() {
            let objects = objects_called(&doc, &apart.objects).expect(line);
            doc.selection.active = objects.last().copied();
            doc.selection.objects = objects;
        }
        let done = history.run_line(&registry, &mut doc, None, &Context::default(), &apart);
        match done.map_err(|e| told(e.to_string()))?.0 {
            OpResult::Finished => {}
            other => return Err(told(format!("{other:?}"))),
        }
    }
    Ok(doc)
}

#[track_caller]
fn scene(script: &str) -> Document {
    run(script).unwrap_or_else(|why| panic!("{why}"))
}

/// What these lines make of the first body there is.
#[track_caller]
fn made(script: &str) -> Made {
    let doc = scene(script);
    let (part, body) = doc
        .objects()
        .find(|(_, o)| !o.features.is_empty())
        .expect("a body");
    let (mesh, status) = body_with_status(&doc, &body.features, doc.world_transform(part));
    assert!(mesh.validate().is_empty(), "{script}");
    let points = || mesh.positions().iter().map(|p| p.as_dvec3() * 1e3);
    let solid = exact::placed_solid(&doc, part, DAffine3::IDENTITY);
    // It is all there; and where the kernel gave up on it, that is said.
    let said = status.iter().flatten().copied().collect::<Vec<_>>();
    let gave_up = exact::enabled() && solid.is_none();
    let wanted = if gave_up { vec![NOT_EXACT] } else { vec![] };
    assert_eq!(said, wanted, "{script}");
    Made {
        volume: 1e9
            * match &solid {
                Some(solid) => solid.volume(),
                None => kreate_mesh::measure::mass_properties(&mesh, |p| p).volume,
            },
        lo: points().reduce(DVec3::min).expect("something"),
        hi: points().reduce(DVec3::max).expect("something"),
        exact: solid.is_some(),
    }
}

/// These lines make a body of this much, between these corners: to a hundredth
/// of a percent and by the kernel where there is one, and as near as round
/// things in flat faces come where there is not.
#[track_caller]
fn is(script: &str, volume: f64, lo: [f64; 3], hi: [f64; 3]) {
    let made = made(script);
    assert_eq!(made.exact, exact::enabled(), "{script}");
    let slack = if made.exact { 1e-4 } else { 0.012 };
    let off = (made.volume - volume).abs() / volume;
    assert!(off < slack, "{volume} mm³ was wanted: {made:?}\n{script}");
    let near = |a: DVec3, b: [f64; 3]| (a - DVec3::from(b)).abs().max_element() < 0.06;
    let there = near(made.lo, lo) && near(made.hi, hi);
    assert!(there, "{lo:?} to {hi:?} was wanted: {made:?}\n{script}");
}

/// How much a rectangle of `size` has, `long` further on, when each side has
/// gone out by `grow` for every millimetre of the way.
fn frustum(size: [f64; 2], long: f64, grow: f64) -> f64 {
    let [a, b] = size;
    a * b * long + grow * (a + b) * long.powi(2) + 4.0 / 3.0 * grow.powi(2) * long.powi(3)
}

#[test]
fn a_taper_is_as_drawn_where_it_starts_and_wider_where_it_ends() {
    let grow = 10f64.to_radians().tan();
    let wide = 10.0 * grow;
    let block = [40.0, 20.0];
    let with = |more: &str| format!("{OUTLINE}\nfeature.extrude({more})");
    is(
        &with("distance=10mm, taper=10deg"),
        frustum(block, 10.0, grow),
        [-20.0 - wide, -10.0 - wide, 0.0],
        [20.0 + wide, 10.0 + wide, 10.0],
    );
    // The other way, and narrower.
    is(
        &with("distance=-10mm, taper=10deg"),
        frustum(block, 10.0, grow),
        [-20.0 - wide, -10.0 - wide, -10.0],
        [20.0 + wide, 10.0 + wide, 0.0],
    );
    for (way, lo, hi) in [("10mm", 0.0, 10.0), ("-10mm", -10.0, 0.0)] {
        is(
            &with(&format!("distance={way}, taper=-10deg")),
            frustum(block, 10.0, -grow),
            [-20.0, -10.0, lo],
            [20.0, 10.0, hi],
        );
    }
    // From a second side's end, or from as far off as it starts.
    is(
        &with("distance=10mm, second=5mm, taper=10deg"),
        frustum(block, 15.0, grow),
        [-20.0 - 1.5 * wide, -10.0 - 1.5 * wide, -5.0],
        [20.0 + 1.5 * wide, 10.0 + 1.5 * wide, 10.0],
    );
    is(
        &with("distance=10mm, offset=3mm, taper=10deg"),
        frustum(block, 10.0, grow),
        [-20.0 - wide, -10.0 - wide, 3.0],
        [20.0 + wide, 10.0 + wide, 13.0],
    );
}

/// A body from before 0.30 keeps its lean when its extrude is changed, until
/// its taper is taken away.
#[test]
fn an_old_taper_is_old_until_it_is_taken_away() {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut history = History::new();
    let mut doc = Document::new();
    let mut run = |doc: &mut Document, script: &str| {
        for line in script.lines().map(str::trim) {
            let apart = take_apart(&registry, line).expect(line);
            let done = history.run_line(&registry, doc, None, &Context::default(), &apart);
            assert_eq!(done.expect(line).0, OpResult::Finished, "{line}");
        }
    };
    let more = |doc: &mut Document, old: Option<bool>| -> ExtrudeMore {
        let found = doc.objects().find(|(_, o)| !o.features.is_empty());
        let body = found.expect("a body").0;
        let steps = &mut doc.object_mut(body).expect("a body").features;
        let Shape::Extrude { more, .. } = &mut steps[0].shape else {
            panic!("{steps:?}")
        };
        more.old_lean = old.unwrap_or(more.old_lean);
        *more
    };
    run(&mut doc, OUTLINE);
    let line = r#"feature.extrude(name="Part", distance=10mm, taper=10deg)"#;
    run(&mut doc, line);
    assert!(!more(&mut doc, None).old_lean);
    more(&mut doc, Some(true));
    for (taper, degrees, old) in [
        ("", 10.0, true),
        (", taper=5deg", 5.0, true),
        (", taper=0deg", 0.0, false),
        (", taper=5deg", 5.0, false),
    ] {
        let line = format!(r#"feature.set(body="Part", index=0, amount=20mm{taper})"#);
        run(&mut doc, &line);
        let is = more(&mut doc, None);
        assert!((is.taper.to_degrees() - degrees).abs() < 1e-9, "{is:?}");
        assert_eq!(is.old_lean, old, "{line}");
    }
}

#[test]
fn a_taper_goes_with_the_material_of_a_tube_and_of_a_cut() {
    // A tube's hole closes in as its outside goes out.
    let grow = 5f64.to_radians().tan();
    let disc = |r: f64, grow: f64| {
        let end = r + 10.0 * grow;
        PI * 10.0 / 3.0 * (r * r + r * end + end * end)
    };
    let out = 10.0 + 10.0 * grow;
    is(
        r#"draft.new(plane="xy")
           draft.circle(centre=(0, 0, 0), radius=10mm)
           draft.circle(centre=(0, 0, 0), radius=6mm)
           feature.extrude(distance=10mm, taper=5deg)"#,
        disc(10.0, grow) - disc(6.0, -grow),
        [-out, -out, 0.0],
        [out, out, 10.0],
    );
    // A pocket is the shape it would be as a boss.
    is(
        &format!(
            "{BLOCK}\n{}",
            r#"draft.new(plane="xy")
               draft.rectangle(a=(-10mm, -5mm, 0), b=(10mm, 5mm, 0))
               feature.extrude(distance=6mm, taper=10deg, operation="cut", target="Part")"#
        ),
        8000.0 - frustum([20.0, 10.0], 6.0, 10f64.to_radians().tan()),
        [-20.0, -10.0, 0.0],
        [20.0, 10.0, 10.0],
    );
}

/// These shapes of a drawing carried along a path of these points.
fn sweep(shapes: &str, points: &str, closed: bool) -> String {
    let closed = if closed { "True" } else { "False" };
    format!(
        r#"draft.new(plane="xy", name="Profile")
           {shapes}
           object.add_curve(shape="path", name="Path", points=[{points}], closed={closed})
           feature.sweep(objects=["Profile", "Path"])"#
    )
}

const ROD: &str = "draft.circle(centre=(0, 0, 0), radius=2mm)";
const BAR: &str = "draft.rectangle(a=(-2mm, -1mm, 0), b=(2mm, 1mm, 0))";
const TUBE: &str = "draft.circle(centre=(0, 0, 0), radius=3mm)
    draft.circle(centre=(0, 0, 0), radius=2mm)";

#[test]
fn a_sweep_is_as_thick_all_along_its_path() {
    // Whichever way the path goes, and wherever it is.
    is(
        &sweep(ROD, "(0, 0, 0), (20mm, 0, 0)", false),
        PI * 4.0 * 20.0,
        [0.0, -2.0, -2.0],
        [20.0, 2.0, 2.0],
    );
    is(
        &sweep(BAR, "(30mm, 5mm, 7mm), (30mm, 5mm, 27mm)", false),
        8.0 * 20.0,
        [28.0, 4.0, 7.0],
        [32.0, 6.0, 27.0],
    );
    // Round a corner, where the two legs meet in the plane between them.
    let round = "(0, 0, 0), (0, 0, 20mm), (15mm, 0, 20mm)";
    is(
        &sweep(ROD, round, false),
        PI * 4.0 * 35.0,
        [-2.0, -2.0, 0.0],
        [15.0, 2.0, 22.0],
    );
    is(
        &sweep(TUBE, round, false),
        PI * 5.0 * 35.0,
        [-3.0, -3.0, 0.0],
        [15.0, 3.0, 23.0],
    );
    // All the way about.
    let frame = "(0, 0, 0), (30mm, 0, 0), (30mm, 20mm, 0), (0, 20mm, 0)";
    is(
        &sweep(ROD, frame, true),
        PI * 4.0 * 100.0,
        [-2.0, -2.0, -2.0],
        [32.0, 22.0, 2.0],
    );
}

#[test]
fn a_sweep_stands_its_drawing_up() {
    // Drawn along the path, its X goes up, and its Y to the right of that,
    // looking along the path.
    let flag = "draft.rectangle(a=(0, 0, 0), b=(4mm, 1mm, 0))";
    let is = |points, volume, lo, hi| is(&sweep(flag, points, false), volume, lo, hi);
    let east = "(0, 0, 0), (20mm, 0, 0)";
    is(east, 80.0, [0.0, -1.0, 0.0], [20.0, 0.0, 4.0]);
    let north = "(0, 0, 0), (0, 20mm, 0)";
    is(north, 80.0, [0.0, 0.0, 0.0], [1.0, 20.0, 4.0]);
    // It lies outside of a turn to the left, and is longer there.
    let left = "(0, 0, 0), (20mm, 0, 0), (20mm, 20mm, 0)";
    is(left, 164.0, [0.0, -1.0, 0.0], [21.0, 20.0, 4.0]);
}

#[test]
fn a_profile_that_is_drawn_on_the_path_stays_as_it_is_drawn() {
    let on = |plane: &str, shape: &str, points: &str, closed: bool| {
        let text = sweep(shape, points, closed);
        text.replacen("plane=\"xy\"", &format!("plane=\"{plane}\""), 1)
    };
    let flag = "draft.rectangle(a=(0, 0, 0), b=(4mm, 1mm, 0))";
    is(
        &on("xy", flag, "(0, 0, 0), (0, 0, -20mm)", false),
        80.0,
        [0.0, 0.0, -20.0],
        [4.0, 1.0, 0.0],
    );
    // 4 mm wide and 2 high, whichever end of the line was drawn first.
    let there = "draft.rectangle(a=(28mm, 4mm, 0), b=(32mm, 6mm, 0))";
    for points in [
        "(30mm, 0, 5mm), (30mm, 20mm, 5mm)",
        "(30mm, 20mm, 5mm), (30mm, 0, 5mm)",
    ] {
        let drawn = on("xz", there, points, false);
        is(&drawn, 160.0, [28.0, 0.0, 4.0], [32.0, 20.0, 6.0]);
    }
    // Drawn about the middle of its sheet it goes on the path, and is as
    // wide and as high there.
    let path = "(30mm, 8mm, 5mm), (30mm, 28mm, 5mm)";
    is(
        &on(
            "xz",
            "draft.rectangle(a=(-2mm, -1mm, 0), b=(2mm, 1mm, 0))",
            path,
            false,
        ),
        160.0,
        [28.0, 8.0, 4.0],
        [32.0, 28.0, 6.0],
    );
    // A moulding about a frame, 4 mm wide and 1 high, drawn at its last
    // corner.
    is(
        &on(
            "yz",
            "draft.rectangle(a=(20mm, 0, 0), b=(24mm, 1mm, 0))",
            "(0, 0, 0), (30mm, 0, 0), (30mm, 20mm, 0), (0, 20mm, 0)",
            true,
        ),
        38.0 * 28.0 - 30.0 * 20.0,
        [-4.0, -4.0, 0.0],
        [34.0, 24.0, 1.0],
    );
}

#[test]
fn a_sweep_cuts() {
    is(
        &format!(
            "{BLOCK}\n{}",
            r#"draft.new(plane="xy", name="Profile")
               draft.circle(centre=(0, 0, 0), radius=2mm)
               object.add_curve(shape="path", name="Path", points=[(-30mm, 0, 5mm), (0, 0, 5mm), (0, 30mm, 5mm)])
               feature.sweep(objects=["Profile", "Path"], operation="cut", target="Part")"#
        ),
        8000.0 - PI * 4.0 * 30.0,
        [-20.0, -10.0, 0.0],
        [20.0, 10.0, 10.0],
    );
}

/// Drawings called `S0`, `S1` … of these shapes, each this high up.
fn sections(of: &[(f64, &str)]) -> String {
    let mut lines = String::new();
    for (i, (high, shapes)) in of.iter().enumerate() {
        lines += &format!("draft.new(plane=\"xy\", name=\"S{i}\")\n{shapes}\n");
        if *high != 0.0 {
            lines += &format!("object.set_transform(object=\"S{i}\", location=(0, 0, {high}mm))\n");
        }
    }
    lines
}

/// How much a cone cut off at both ends has, from one radius to the other.
fn cone(from: f64, to: f64, high: f64) -> f64 {
    PI * high / 3.0 * (from * from + from * to + to * to)
}

const RING_10_6: &str = "draft.circle(centre=(0, 0, 0), radius=10mm)
    draft.circle(centre=(0, 0, 0), radius=6mm)";
const RING_8_4: &str = "draft.circle(centre=(0, 0, 0), radius=8mm)
    draft.circle(centre=(0, 0, 0), radius=4mm)";
const DISC_10: &str = "draft.circle(centre=(0, 0, 0), radius=10mm)";
const DISC_5: &str = "draft.circle(centre=(0, 0, 0), radius=5mm)";

#[test]
fn a_loft_runs_through_the_holes_of_its_sections() {
    is(
        &format!(
            "{}\nfeature.loft(objects=[\"S0\", \"S1\"])",
            sections(&[(0.0, RING_10_6), (20.0, RING_8_4)])
        ),
        cone(10.0, 8.0, 20.0) - cone(6.0, 4.0, 20.0),
        [-10.0, -10.0, 0.0],
        [10.0, 10.0, 20.0],
    );
    // A hole that is not in both has nothing to run to.
    is(
        &format!(
            "{}\nfeature.loft(objects=[\"S0\", \"S1\"])",
            sections(&[(0.0, RING_10_6), (20.0, DISC_5)])
        ),
        cone(10.0, 5.0, 20.0),
        [-10.0, -10.0, 0.0],
        [10.0, 10.0, 20.0],
    );
}

#[test]
fn a_loft_goes_through_its_sections_as_they_lie() {
    let three = sections(&[(0.0, DISC_10), (20.0, DISC_5), (40.0, DISC_10)]);
    let of = |order: &str| made(&format!("{three}\nfeature.loft(objects=[{order}])"));
    let along = of(r#""S0", "S1", "S2""#);
    assert_eq!(along.exact, exact::enabled());
    // Straight from each to the next, or smooth through all of them, which
    // has less in it: narrow at the middle and not only there.
    let straight = 2.0 * cone(10.0, 5.0, 20.0);
    assert!(
        along.volume < straight * 1.01 && along.volume > straight * 0.7,
        "{along:?}"
    );
    for order in [r#""S0", "S2", "S1""#, r#""S1", "S0", "S2""#] {
        let picked = of(order);
        let off = (picked.volume - along.volume).abs() / along.volume;
        assert!(off < 1e-3, "{order}: {picked:?}, not {along:?}");
        assert!(
            picked.lo.distance(along.lo) < 0.06,
            "{picked:?}, not {along:?}"
        );
        assert!(
            picked.hi.distance(along.hi) < 0.06,
            "{picked:?}, not {along:?}"
        );
    }
}

#[test]
fn a_loft_keeps_the_order_it_is_given_unless_that_turns_back() {
    let order = |at: &[[f64; 3]]| {
        let middles: Vec<DVec3> = at.iter().copied().map(DVec3::from).collect();
        loft_order(&middles)
    };
    // Up one leg and down the other, which is nearer than the next one is.
    let hairpin = [
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 10.0],
        [0.0, 0.0, 20.0],
        [8.0, 0.0, 20.0],
        [8.0, 0.0, 10.0],
        [8.0, 0.0, 0.0],
    ];
    assert_eq!(order(&hairpin), [0, 1, 2, 3, 4, 5]);
    // To the top and back down to the middle.
    let to_and_fro = [[0.0, 0.0, 0.0], [0.0, 0.0, 25.0], [0.0, 0.0, 10.0]];
    assert_eq!(order(&to_and_fro), [1, 2, 0]);
}

/// A block with every edge rounded is hollowed as exactly as it was made,
/// whether the wall is thinner than the roundings or thicker, and still is
/// when its size is changed afterwards.
#[test]
fn a_rounded_block_is_hollowed() {
    let rounded = |size: [f64; 3], r: f64| {
        let [x, y, z] = size.map(|s| s - 2.0 * r);
        x * y * z
            + 2.0 * r * (x * y + y * z + z * x)
            + PI * r * r * (x + y + z)
            + 4.0 / 3.0 * PI * r.powi(3)
    };
    for (r, wall) in [(3.0f64, 2.0), (1.0, 2.0), (2.0, 2.0), (3.0, 0.5)] {
        let script = format!(
            "{BLOCK}\nfeature.round(body=\"Part\", radius={r}mm)\nfeature.shell(body=\"Part\", thickness={wall}mm, open=\"+z\")"
        );
        let made = made(&script);
        assert_eq!(made.exact, exact::enabled(), "{script}");
        if !made.exact {
            continue;
        }
        let size = [40.0, 20.0, 10.0];
        let edge = r.max(wall);
        let room = rounded(size.map(|s| s - 2.0 * wall), (r - wall).max(0.0));
        let way = (size[0] - 2.0 * edge) * (size[1] - 2.0 * edge) * wall;
        let wanted = rounded(size, r) - room - way;
        let off = (made.volume - wanted).abs() / wanted;
        assert!(off < 1e-4, "{wanted} mm³ was wanted: {made:?}\n{script}");
    }
}

/// A rounding there is no place for leaves a body of flat faces: that it does
/// is said, by the feature it is because of.
#[test]
fn a_rounding_too_large_for_the_kernel_is_said() {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut history = History::new();
    let mut doc = Document::new();
    let script = format!("{BLOCK}\nfeature.round(body=\"Part\", radius=9mm)");
    for line in script.lines().map(str::trim) {
        let apart = take_apart(&registry, line).expect(line);
        let done = history.run_line(&registry, &mut doc, None, &Context::default(), &apart);
        assert!(done.is_ok(), "{line}");
    }
    let (part, body) = doc
        .objects()
        .find(|(_, o)| !o.features.is_empty())
        .expect("a body");
    let (mesh, status) = body_with_status(&doc, &body.features, doc.world_transform(part));
    assert!(mesh.num_faces() > 0);
    let wanted = exact::enabled().then_some(NOT_EXACT);
    assert_eq!(status, [None, wanted]);
    assert!(exact::placed_solid(&doc, part, DAffine3::IDENTITY).is_none());
}

// --- features that go up to something, repeat others, and cut a body in two ----

/// A block 40 by 20 mm with a leaning top, 30 mm high at X = 0 and 10 mm at
/// X = 40.
const WEDGE: &str = r#"draft.new(plane="xz", name="Side")
    draft.line(points=(0, 0, 40mm, 0, 40mm, 10mm, 0, 30mm), closed=True)
    feature.extrude(name="Part", distance=20mm, symmetric=True)"#;

#[test]
fn an_extrude_goes_up_to_a_face_and_follows_it() {
    let post = r#"draft.new(plane="xy")
        draft.rectangle(a=(30mm, -5mm, 0), b=(40mm, 5mm, 0))
        feature.extrude(operation="join", target="Part", to_face=(0, 0, 10mm))"#;
    is(
        &format!("{BLOCK}\n{post}"),
        9000.0,
        [-20.0, -10.0, 0.0],
        [40.0, 10.0, 10.0],
    );
    is(
        &format!("{BLOCK}\n{post}\nfeature.set(body=\"Part\", index=0, amount=16mm)"),
        9000.0 * 1.6,
        [-20.0, -10.0, 0.0],
        [40.0, 10.0, 16.0],
    );
    // And given a length of its own again.
    is(
        &format!(
            "{BLOCK}\n{post}\nfeature.set(body=\"Part\", index=1, amount=4mm, to_distance=True)"
        ),
        8400.0,
        [-20.0, -10.0, 0.0],
        [40.0, 10.0, 10.0],
    );
}

#[test]
fn an_extrude_goes_up_to_a_leaning_plane() {
    // Beside the wedge, up to where its top would go on: 25 mm high on one
    // side and 20 on the other.
    let post = r#"draft.new(plane="xy")
        draft.rectangle(a=(10mm, 10mm, 0), b=(20mm, 20mm, 0))
        feature.extrude(operation="join", target="Part", to_face=(20mm, 0, 20mm))"#;
    is(
        &format!("{WEDGE}\n{post}"),
        18250.0,
        [0.0, -10.0, 0.0],
        [40.0, 20.0, 30.0],
    );
    // A cut, from above: what is left of the wedge is below it.
    let slot = r#"datum.plane(origin=(0, 0, 5mm), normal=(0, 0, 1), offset=0)
        datum.plane(origin=(0, 0, 40mm), normal=(0, 0, 1), offset=0)
        draft.new(plane="object", object="Plane.001")
        draft.rectangle(a=(10mm, -5mm, 0), b=(20mm, 5mm, 0))
        feature.extrude(operation="cut", target="Part", to_plane="Plane")"#;
    is(
        &format!("{WEDGE}\n{slot}"),
        16000.0 - 100.0 * 17.5,
        [0.0, -10.0, 0.0],
        [40.0, 10.0, 30.0],
    );
}

/// A plate 100 by 60 by 10 mm with a hole of 16 mm in one corner.
const HOLED: &str = r#"draft.new(plane="xy")
    draft.rectangle(a=(-50mm, -30mm, 0), b=(50mm, 30mm, 0))
    feature.extrude(name="Part", distance=10mm)
    draft.new(plane="xy")
    draft.circle(center=(-30mm, -15mm, 0), radius=8mm)
    feature.extrude(operation="cut", target="Part", distance=10mm)"#;

#[test]
fn a_second_pattern_repeats_the_first_ones_copies() {
    let left = |holes: f64| 60000.0 - holes * PI * 640.0;
    let ends = ([-50.0, -30.0, 0.0], [50.0, 30.0, 10.0]);
    let row = r#"feature.pattern(body="Part", count=2, step=(60mm, 0, 0))"#;
    let up = r#"feature.pattern(body="Part", count=2, step=(0, 30mm, 0))"#;
    is(&format!("{HOLED}\n{row}"), left(2.0), ends.0, ends.1);
    is(&format!("{HOLED}\n{row}\n{up}"), left(4.0), ends.0, ends.1);
    let mirror = r#"feature.mirror(body="Part", axis="y")"#;
    is(
        &format!("{HOLED}\n{row}\n{mirror}"),
        left(4.0),
        ends.0,
        ends.1,
    );
    // The hole alone: three of them.
    let hole = r#"feature.pattern(body="Part", count=2, step=(0, 30mm, 0), features=[1])"#;
    is(
        &format!("{HOLED}\n{row}\n{hole}"),
        left(3.0),
        ends.0,
        ends.1,
    );
}

#[test]
fn a_pattern_repeats_the_features_that_are_chosen() {
    // A square hole after the round one; the round one is what is repeated,
    // and then both.
    let square = r#"draft.new(plane="xy")
        draft.rectangle(a=(-5mm, 0, 0), b=(5mm, 10mm, 0))
        feature.extrude(operation="cut", target="Part", distance=10mm)"#;
    let round = PI * 640.0;
    let ends = ([-50.0, -30.0, 0.0], [50.0, 30.0, 10.0]);
    for (features, left) in [
        ("[1]", 59000.0 - 2.0 * round),
        ("[1, 2]", 58000.0 - 2.0 * round),
    ] {
        let of = format!(
            r#"feature.pattern(body="Part", count=2, step=(30mm, 0, 0), features={features})"#
        );
        is(&format!("{HOLED}\n{square}\n{of}"), left, ends.0, ends.1);
    }
}

#[test]
fn a_shell_opens_at_the_faces_that_are_clicked() {
    // The leaning top.
    is(
        &format!("{WEDGE}\nfeature.shell(body=\"Part\", thickness=2mm, faces=(20mm, 0, 20mm))"),
        16000.0 - 648.0 * 16.0,
        [0.0, -10.0, 0.0],
        [40.0, 10.0, 30.0],
    );
    // The ring on top of a tube, whose middle is in its hole.
    let tube = r#"draft.new(plane="xy")
        draft.circle(center=(0, 0, 0), radius=20mm)
        draft.circle(center=(0, 0, 0), radius=8mm)
        feature.extrude(name="Part", distance=20mm, seeds=(14mm, 0))"#;
    is(
        &format!("{tube}\nfeature.shell(body=\"Part\", thickness=2mm, faces=(14mm, 0, 20mm))"),
        PI * (336.0 * 20.0 - 224.0 * 18.0),
        [-20.0, -20.0, 0.0],
        [20.0, 20.0, 20.0],
    );
    // Two sides at once: a square pipe.
    is(
        &format!(
            "{BLOCK}\nfeature.shell(body=\"Part\", thickness=2mm, faces=(20mm, 0, 5mm, -20mm, 0, 5mm))"
        ),
        40.0 * (200.0 - 96.0),
        [-20.0, -10.0, 0.0],
        [20.0, 10.0, 10.0],
    );
}

#[test]
fn a_fillet_goes_from_one_radius_to_another() {
    let of = |more: &str| {
        made(&format!(
            "{BLOCK}\nfeature.round(body=\"Part\", edges=(20mm, -10mm, 5mm), {more})"
        ))
    };
    let taken = |made: &Made| 8000.0 - made.volume;
    let [small, large] = [of("radius=2mm"), of("radius=6mm")].map(|m| taken(&m));
    let between = of("radius=2mm, radius2=6mm");
    // Straight from one to the other: the mean of the squares.
    let wanted = (1.0 - PI / 4.0) * 10.0 * (4.0 + 12.0 + 36.0) / 3.0;
    let is = taken(&between);
    assert!(is > small && is < large, "{small} < {is} < {large}");
    assert!((is - wanted).abs() < wanted * 0.08, "{is}, not {wanted}");
    assert_eq!(between.exact, exact::enabled());
    // The wide end is the upper one, and the other way round when it is asked
    // for the other way round.
    let along = |made: &Made| (made.lo, made.hi);
    let back = of("radius=6mm, radius2=2mm");
    assert!((taken(&back) - is).abs() < wanted * 0.02, "{back:?}");
    assert_eq!(along(&back), along(&between));
}

#[test]
fn a_split_leaves_two_bodies_or_one() {
    let sides = |script: &str| -> Vec<(f64, bool)> {
        let doc = scene(script);
        let bodies = doc.objects().filter(|(_, o)| !o.features.is_empty());
        bodies
            .map(|(id, o)| {
                let (mesh, _) = body_with_status(&doc, &o.features, doc.world_transform(id));
                assert!(mesh.validate().is_empty(), "{script}");
                let solid = exact::placed_solid(&doc, id, DAffine3::IDENTITY);
                let volume = match &solid {
                    Some(solid) => solid.volume(),
                    None => kreate_mesh::measure::mass_properties(&mesh, |p| p).volume,
                };
                (1e9 * volume, solid.is_some())
            })
            .collect()
    };
    let near = |got: &[(f64, bool)], want: &[f64]| {
        let there = got.len() == want.len()
            && got
                .iter()
                .zip(want)
                .all(|(g, w)| (g.0 - w).abs() < 1.0 && g.1 == exact::enabled());
        assert!(there, "{got:?}, not {want:?}");
    };
    let split = |more: &str| sides(&format!("{BLOCK}\nfeature.split(body=\"Part\", {more})"));
    near(&split(r#"axis="x", offset=5mm"#), &[5000.0, 3000.0]);
    near(&split(r#"axis="x", offset=5mm, keep="back""#), &[5000.0]);
    near(&split(r#"axis="x", offset=5mm, keep="front""#), &[3000.0]);
    // Along a leaning plane, corner to corner.
    let plane = r#"datum.plane(origin=(0, 0, 5mm), normal=(10, 0, 40), offset=0)"#;
    let leaning = format!("{BLOCK}\n{plane}\nfeature.split(body=\"Part\", plane=\"Plane\")");
    near(&sides(&leaning), &[4000.0, 4000.0]);
    // Along where one of its own faces goes on: the step of a stair.
    let stair = r#"draft.new(plane="xy")
        draft.rectangle(a=(0, -10mm, 0), b=(20mm, 10mm, 0))
        feature.extrude(operation="join", target="Part", distance=25mm)
        feature.split(body="Part", face=(-10mm, 0, 10mm), keep="front")"#;
    near(&sides(&format!("{BLOCK}\n{stair}")), &[6000.0]);
    // One that misses it is refused.
    let refused = run(&format!(
        "{BLOCK}\nfeature.split(body=\"Part\", offset=30mm)"
    ));
    assert!(refused.unwrap_err().contains("does not go through"));
}

#[test]
fn a_flange_has_a_height_and_an_angle_of_its_own() {
    // A plate 40 by 20 by 2 mm, a bend of 3 mm inside, a flange 10 mm high on
    // the edge at X = 20.
    let plate = |more: &str| {
        format!(
            r#"{OUTLINE}
            feature.sheet_metal(name="Part", thickness=2mm, bend_radius=3mm, flange=10mm, edges=(20mm, 0))
            {more}"#
        )
    };
    let bend = |turn: f64| turn / 2.0 * (25.0 - 9.0) * 20.0;
    let square = PI / 2.0;
    let one = 1600.0 + bend(square) + 10.0 * 2.0 * 20.0;
    is(&plate(""), one, [-20.0, -10.0, 0.0], [25.0, 10.0, 15.0]);
    // One down on the other side, and the first turned less and made longer.
    let down = r#"feature.flange(body="Part", edges=(-20mm, 0, 0), height=6mm, angle=-90deg)"#;
    is(
        &plate(down),
        one + bend(square) + 6.0 * 2.0 * 20.0,
        [-25.0, -10.0, -9.0],
        [25.0, 10.0, 15.0],
    );
    let (sin, cos) = (30f64.to_radians().sin(), 30f64.to_radians().cos());
    let less = r#"feature.flange(body="Part", edges=(20mm, 0, 0), height=16mm, angle=30deg)"#;
    is(
        &plate(less),
        1600.0 + bend(square / 3.0) + 16.0 * 2.0 * 20.0,
        [-20.0, -10.0, 0.0],
        [
            20.0 + 5.0 * sin + 16.0 * cos,
            10.0,
            5.0 - 3.0 * cos + 16.0 * sin,
        ],
    );
    // And taken away again: the plate alone.
    is(
        &plate(r#"feature.flange(body="Part", edges=(20mm, 0, 0), height=0)"#),
        1600.0,
        [-20.0, -10.0, 0.0],
        [20.0, 10.0, 2.0],
    );
}

/// A copy of a body has its drawings with it: it goes where it is put, and
/// what is changed in one is not changed in the other.
#[test]
fn a_copied_body_moves_and_changes_by_itself() {
    let script = format!(
        r#"{HOLED}
        object.duplicate(object="Part", name="Copy", location=(200mm, 0, 0))
        feature.set(body="Copy", index=0, amount=20mm)"#
    );
    let doc = scene(&script);
    let body = |name: &str| {
        let (id, o) = doc.objects().find(|(_, o)| o.name == name).expect(name);
        let place = doc.world_transform(id);
        let (mesh, _) = body_with_status(&doc, &o.features, place);
        let points = mesh
            .positions()
            .iter()
            .map(|p| place.transform_point3(p.as_dvec3()) * 1e3);
        let points: Vec<DVec3> = points.collect();
        let lo = points
            .iter()
            .copied()
            .reduce(DVec3::min)
            .expect("something");
        let hi = points
            .iter()
            .copied()
            .reduce(DVec3::max)
            .expect("something");
        (lo.round(), hi.round())
    };
    let (lo, hi) = (DVec3::new(-50.0, -30.0, 0.0), DVec3::new(50.0, 30.0, 10.0));
    assert_eq!(body("Part"), (lo, hi));
    let far = DVec3::X * 200.0;
    assert_eq!(body("Copy"), (lo + far, hi + far + DVec3::Z * 10.0));
}
