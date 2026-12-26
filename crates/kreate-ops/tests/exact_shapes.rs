//! A taper, a sweep and a loft are the shape they were asked to be, whichever
//! way they are made: by the exact kernel, where it is there, and as a mesh.
//! What is asked of either is the same, and known beforehand.

use std::f64::consts::PI;

use kreate_math::{DAffine3, DVec3};
use kreate_ops::script::{objects_called, take_apart};
use kreate_ops::{Context, History, OpResult, OperatorRegistry};
use kreate_scene::feature::shapes::loft_order;
use kreate_scene::feature::{body_with_status, exact, ExtrudeMore, Shape};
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

/// What these lines make of the first body there is.
#[track_caller]
fn made(script: &str) -> Made {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut history = History::new();
    let mut doc = Document::new();
    for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let apart = take_apart(&registry, line).expect(line);
        if !apart.objects.is_empty() {
            let objects = objects_called(&doc, &apart.objects).expect(line);
            doc.selection.active = objects.last().copied();
            doc.selection.objects = objects;
        }
        let done = history.run_line(&registry, &mut doc, None, &Context::default(), &apart);
        let done = done.map(|done| done.0).map_err(|e| e.to_string());
        assert_eq!(done, Ok(OpResult::Finished), "{line}");
    }
    let (part, body) = doc
        .objects()
        .find(|(_, o)| !o.features.is_empty())
        .expect("a body");
    let (mesh, status) = body_with_status(&doc, &body.features, doc.world_transform(part));
    assert!(status.iter().all(|s| s.is_none()), "{status:?}\n{script}");
    assert!(mesh.validate().is_empty(), "{script}");
    let points = || mesh.positions().iter().map(|p| p.as_dvec3() * 1e3);
    let solid = exact::placed_solid(&doc, part, DAffine3::IDENTITY);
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
