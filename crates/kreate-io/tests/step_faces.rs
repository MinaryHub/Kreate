//! Faces as CAD programs write them, read as what they are.
//!
//! Each of these came out of a real file and came in as something else: with
//! its holes filled, inside out, wound round once too often, or not at all.

mod step_sample;

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use glam::{dvec3, DVec3};
use step_sample::{as_the_kernel, followed, list, look, near, one, read, real, solid, Cad, Unit};

const X: DVec3 = DVec3::X;
const Z: DVec3 = DVec3::Z;
const O: DVec3 = DVec3::ZERO;

/// How long a line is.
fn length(line: impl Fn(f64) -> DVec3) -> f64 {
    let n = 2000;
    let at = |i: i32| line(f64::from(i) / f64::from(n));
    (0..n).map(|i| at(i).distance(at(i + 1))).sum()
}

// ---------------------------------------------------------------------------
// Flat faces.

/// NX and CATIA call each bound of a face a bound and no more, and begin with
/// whichever they like.
#[test]
fn a_hole_can_be_named_before_the_outside() {
    let mut cad = Cad::default();
    let (lo, hi) = (dvec3(-20.0, -15.0, 0.0), dvec3(20.0, 15.0, 5.0));
    let sides = cad.sides(lo, hi);
    let hole = cad.round(O, 8.0, 5.0, true);
    let mut faces = [sides.faces, hole.faces].concat();
    faces.push(cad.flat(lo, -Z, &[&hole.below, &sides.below]));
    faces.push(cad.flat(hi, Z, &[&hole.above, &sides.above]));
    let plate = cad.solid("Plate", &faces);
    let text = one(cad, &[plate]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    near(look.volume, (40.0 * 30.0 - PI * 64.0) * 5.0, 0.002);
}

/// An arc that is shorter than anything one sees is still not all of its
/// circle.
#[test]
fn a_very_short_arc_does_not_go_all_the_way_round() {
    let mut cad = Cad::default();
    let middle = dvec3(100.0, 10.0, 0.0);
    let turn = 2e-5f64;
    let [a, b, c, d] = [
        O,
        dvec3(100.0, 0.0, 0.0),
        middle + dvec3(turn.sin(), -turn.cos(), 0.0) * 10.0,
        dvec3(100.0, 100.0, 0.0),
    ]
    .map(|at| cad.corner(at));
    let edges = [
        cad.line(a, b),
        cad.arc(middle, Z, b, c),
        cad.line(c, d),
        cad.line(d, a),
    ];
    let face = cad.flat(O, Z, &[&edges]);
    let sheet = cad.sheet(&[face]);
    let text = one(cad, &[sheet]);
    let look = followed(&text);
    as_the_kernel(&text, &look);
    near(look.area, 5000.0, 1e-4);
}

#[test]
fn a_parabola_and_a_hyperbola_are_followed() {
    // From (20, -20) to (20, 20) about the origin, five from its focus.
    let mut cad = Cad::default();
    let [a, b] = [-20.0, 20.0].map(|y| cad.corner(dvec3(20.0, y, 0.0)));
    let axes = cad.axes(O, Z, X);
    let curve = cad.add(format!("PARABOLA('',#{axes},5.)"));
    let edges = [-cad.edge(curve, a, b), cad.line(a, b)];
    let face = cad.flat(O, Z, &[&edges]);
    let sheet = cad.sheet(&[face]);
    let text = one(cad, &[sheet]);
    let look = followed(&text);
    as_the_kernel(&text, &look);
    near(look.area, 2.0 / 3.0 * 40.0 * 20.0, 0.002);

    // Twice as far out as it comes to its middle.
    let mut cad = Cad::default();
    let high = 5.0 * 3f64.sqrt();
    let [a, b] = [-high, high].map(|y| cad.corner(dvec3(20.0, y, 0.0)));
    let axes = cad.axes(O, Z, X);
    let curve = cad.add(format!("HYPERBOLA('',#{axes},10.,5.)"));
    let edges = [-cad.edge(curve, a, b), cad.line(a, b)];
    let face = cad.flat(O, Z, &[&edges]);
    let sheet = cad.sheet(&[face]);
    let text = one(cad, &[sheet]);
    let look = followed(&text);
    as_the_kernel(&text, &look);
    near(look.area, 20.0 * high - 50.0 * 2f64.acosh(), 0.002);
}

// ---------------------------------------------------------------------------
// Pipes.

/// The windows of a pipe stand wherever the shortest way is from the one end
/// to the other, and are none the less windows for that.
#[test]
fn a_pipe_is_cut_open_beside_its_windows() {
    let mut cad = Cad::default();
    let pipe = cad.round(O, 10.0, 40.0, false);
    let round = |turn: f64, z: f64| dvec3(turn.cos() * 10.0, turn.sin() * 10.0, z);
    let half = 40f64.to_radians();
    let mut loops = vec![vec![-pipe.below[0]], vec![-pipe.above[0]]];
    for turn in [0.0, 1.0, 2.0, 3.0].map(|quarter| quarter * FRAC_PI_2) {
        let [a, b, c, d] = [(-half, 10.0), (half, 10.0), (half, 30.0), (-half, 30.0)]
            .map(|(by, z)| cad.corner(round(turn + by, z)));
        let low = cad.arc(Z * 10.0, Z, a, b);
        let high = cad.arc(Z * 30.0, Z, d, c);
        let [up, down] = [cad.line(a, d), cad.line(b, c)];
        loops.push(vec![up, high, -down, -low]);
    }
    let axes = cad.axes(O, Z, X);
    let surface = cad.add(format!("CYLINDRICAL_SURFACE('',#{axes},10.)"));
    let loops: Vec<&[i64]> = loops.iter().map(Vec::as_slice).collect();
    let face = cad.face(surface, true, &loops);
    let sheet = cad.sheet(&[face]);
    let text = one(cad, &[sheet]);
    let look = followed(&text);
    as_the_kernel(&text, &look);
    let window = 2.0 * half * 10.0;
    near(look.area, TAU * 400.0 - 4.0 * window * 20.0, 0.005);
    // What is open is the two ends and the windows.
    let around = 2.0 * TAU * 10.0 + 4.0 * 2.0 * (window + 20.0);
    near(look.open, around, 0.005);
}

/// A bound can run into the face and back the same way, wherever it is said
/// to begin: there is nothing there that ends the face. (The CAD kernel is
/// lost where it begins in the middle of the face.)
#[test]
fn an_edge_run_there_and_back_bounds_nothing() {
    for begin in 0..3 {
        let mut cad = Cad::default();
        let [on, within, top] = [0.0, 12.0, 20.0].map(|z| cad.corner(dvec3(10.0, 0.0, z)));
        let round = cad.arc(O, Z, on, on);
        let high = cad.arc(Z * 20.0, Z, top, top);
        let spur = cad.line(on, within);
        let mut edges = [round, spur, -spur];
        edges.rotate_left(begin);
        let axes = cad.axes(O, Z, X);
        let surface = cad.add(format!("CYLINDRICAL_SURFACE('',#{axes},10.)"));
        let faces = [
            cad.face(surface, true, &[&edges, &[-high]]),
            cad.flat(O, -Z, &[&[-round]]),
            cad.flat(Z * 20.0, Z, &[&[high]]),
        ];
        let bar = cad.solid("Bar", &faces);
        let text = one(cad, &[bar]);
        let look = solid(&text);
        if begin < 2 {
            as_the_kernel(&text, &look);
        }
        near(look.volume, PI * 100.0 * 20.0, 0.01);
    }
}

/// A bar's corners all lie on its seam, and so say nothing of how thick it is.
#[test]
fn a_part_is_as_large_as_its_circles_are() {
    let mut cad = Cad::default();
    let (disc, _) = cad.bar(100.0, 0.5);
    let text = one(cad, &[disc]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    near(look.volume, PI * 1e4 * 0.5, 0.01);
    assert!(
        look.triangles < 400,
        "as fine as for a part of half a millimetre: {}",
        look.triangles
    );
}

/// How finely a part is cut goes by its size, and a wire on a large one is
/// thinner than that.
#[test]
fn a_wire_on_a_large_part_is_round() {
    let mut cad = Cad::default();
    let block = cad.block(dvec3(-500.0, -500.0, -20.0), dvec3(500.0, 500.0, -10.0));
    // Half a ring, from one side of the x axis to the other.
    let axes = cad.axes(O, Z, X);
    let ring = cad.add(format!("TOROIDAL_SURFACE('',#{axes},100.,0.2)"));
    let [a, b] = [1.0, -1.0].map(|side| cad.corner(X * 100.2 * side));
    let from = cad.arc(X * 100.0, DVec3::Y, a, a);
    let to = cad.arc(X * -100.0, -DVec3::Y, b, b);
    let wire = [
        cad.face(ring, true, &[&[from], &[-to]]),
        cad.flat(X * 100.0, -DVec3::Y, &[&[-from]]),
        cad.flat(X * -100.0, -DVec3::Y, &[&[to]]),
    ];
    let wire = cad.solid("Wire", &wire);
    let text = one(cad, &[block, wire]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    let exact = PI * 100.0 * PI * 0.04;
    near(look.volume - 1e7, exact, 0.1);
}

// ---------------------------------------------------------------------------
// Rings.

/// Two loops round a ring have a face on either side of them, and which one
/// it is they say by the way they run.
#[test]
fn a_ring_is_on_the_side_its_loops_say() {
    for outer in [true, false] {
        let mut cad = Cad::default();
        // The band between the loops round its top and its bottom, and the
        // pipe through those.
        let pipe = cad.round(Z * -5.0, 20.0, 10.0, outer);
        let [below, above] = [pipe.below[0].abs(), pipe.above[0].abs()];
        let axes = cad.axes(O, Z, X);
        let ring = cad.add(format!("TOROIDAL_SURFACE('',#{axes},20.,5.)"));
        let sign = if outer { 1 } else { -1 };
        let band = cad.face(ring, true, &[&[below * sign], &[-above * sign]]);
        let tyre = cad.solid("Tyre", &[pipe.faces[0], band]);
        let text = one(cad, &[tyre]);
        let look = solid(&text);
        as_the_kernel(&text, &look);
        // As far round as the middle of the half disc goes.
        let half = PI * 25.0 / 2.0;
        let out = 4.0 * 5.0 / (3.0 * PI);
        let far = if outer { 20.0 + out } else { 20.0 - out };
        near(look.volume, TAU * far * half, 0.01);
    }
}

#[test]
fn all_of_a_ring_and_all_of_a_ball() {
    let mut cad = Cad::default();
    let axes = cad.axes(O, Z, X);
    let ring = cad.add(format!("TOROIDAL_SURFACE('',#{axes},20.,5.)"));
    let face = cad.all_of(ring, X * 25.0);
    let ring = cad.solid("Ring", &[face]);
    let text = one(cad, &[ring]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    near(look.volume, TAU * 20.0 * PI * 25.0, 0.01);

    let mut cad = Cad::default();
    let axes = cad.axes(O, Z, X);
    let ball = cad.add(format!("SPHERICAL_SURFACE('',#{axes},10.)"));
    let face = cad.all_of(ball, Z * -10.0);
    let ball = cad.solid("Ball", &[face]);
    let text = one(cad, &[ball]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    near(look.volume, 4.0 / 3.0 * PI * 1000.0, 0.01);
}

// ---------------------------------------------------------------------------
// Balls.

/// A ball with a flat on it: nearly all of it is outside the one loop there
/// is, wherever its axis is, and with the seam that some programs write or
/// without. (The CAD kernel is lost where the loop goes through the pole.)
#[test]
fn a_ball_is_on_the_side_its_loop_says() {
    let through = dvec3(0.6, 0.0, 0.8);
    for (axis, seam) in [(Z, false), (Z, true), (X, false), (through, false)] {
        let mut cad = Cad::default();
        let rim = cad.corner(through * 10.0);
        let round = cad.arc(Z * 8.0, Z, rim, rim);
        let axes = cad.axes(O, axis, DVec3::Y);
        let ball = cad.add(format!("SPHERICAL_SURFACE('',#{axes},10.)"));
        let side = if seam {
            let pole = cad.corner(Z * -10.0);
            let down = cad.arc(O, DVec3::Y, rim, pole);
            cad.face(ball, true, &[&[-round, down, -down]])
        } else {
            cad.face(ball, true, &[&[-round]])
        };
        let flat = cad.flat(Z * 8.0, Z, &[&[round]]);
        let knob = cad.solid("Knob", &[side, flat]);
        let text = one(cad, &[knob]);
        let look = solid(&text);
        if axis != through {
            as_the_kernel(&text, &look);
        }
        let cap = PI * 4.0 * (30.0 - 2.0) / 3.0;
        near(look.volume, 4.0 / 3.0 * PI * 1000.0 - cap, 0.01);
        near(look.area, 40.0 * PI * 10.0 - 40.0 * PI + 36.0 * PI, 0.01);
    }
}

/// All of a ball but for a narrow slit: there is hardly a place left to look
/// at it from where it is not.
#[test]
fn a_ball_with_a_slit_is_whole_but_for_that() {
    let mut cad = Cad::default();
    let wide = 0.2;
    let [long, short] = [8.0f64, wide];
    let high = (100.0 - long * long - short * short).sqrt();
    let [a, b, c, d] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| cad.corner(dvec3(x * long, y * short, high)));
    let y = DVec3::Y;
    let edges = [
        // Each round the middle of the circle it is on: anticlockwise about
        // the way that puts the top of the ball between its ends.
        cad.arc(y * -short, y, a, b),
        cad.arc(X * long, -X, b, c),
        cad.arc(y * short, -y, c, d),
        cad.arc(X * -long, X, d, a),
    ];
    let axes = cad.axes(O, Z, X);
    let ball = cad.add(format!("SPHERICAL_SURFACE('',#{axes},10.)"));
    let backwards: Vec<i64> = edges.iter().rev().map(|edge| -edge).collect();
    let face = cad.face(ball, true, &[&backwards]);
    let sheet = cad.sheet(&[face]);
    let text = one(cad, &[sheet]);
    let look = followed(&text);
    as_the_kernel(&text, &look);
    // A strip as wide as that, over the top.
    let over = 2.0 * (0.8f64).asin() * 10.0;
    near(look.area, 400.0 * PI - over * 2.0 * wide, 0.01);
    near(look.open, 2.0 * over + 4.0 * wide, 0.02);
}

// ---------------------------------------------------------------------------
// Surfaces made from a curve.

/// A line that goes past the axis at an angle, turned round it, is a waist.
#[test]
fn a_line_beside_the_axis_turns_into_a_waist() {
    let mut cad = Cad::default();
    let line = cad.straight(dvec3(10.0, 0.0, 0.0), dvec3(0.0, 1.0, 1.0).normalize());
    let (at, z) = (cad.point(O), cad.direction(Z));
    let axis = cad.add(format!("AXIS1_PLACEMENT('',#{at},#{z})"));
    let waist = cad.add(format!("SURFACE_OF_REVOLUTION('',#{line},#{axis})"));
    let r = 200f64.sqrt();
    let [low, high] = [-10.0, 10.0].map(|z| {
        let on = cad.corner(dvec3(r, 0.0, z));
        cad.arc(Z * z, Z, on, on)
    });
    let faces = [
        cad.face(waist, true, &[&[low], &[-high]]),
        cad.flat(Z * -10.0, -Z, &[&[-low]]),
        cad.flat(Z * 10.0, Z, &[&[high]]),
    ];
    let reel = cad.solid("Reel", &faces);
    let text = one(cad, &[reel]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    near(look.volume, PI * (2000.0 + 2000.0 / 3.0), 0.01);
}

/// A circle that is drawn out at a slant is as wide as it is all the way up.
#[test]
fn a_circle_can_be_drawn_out_at_a_slant() {
    let mut cad = Cad::default();
    let up = dvec3(60.0, 0.0, 20.0);
    let low = cad.corner(X * 10.0);
    let high = cad.corner(low.at + up);
    let below = cad.arc(O, Z, low, low);
    let above = cad.arc(up, Z, high, high);
    let seam = cad.line(low, high);
    let axes = cad.axes(O, Z, X);
    let circle = cad.add(format!("CIRCLE('',#{axes},10.)"));
    let way = cad.direction(up.normalize());
    let way = cad.add(format!("VECTOR('',#{way},{})", real(up.length())));
    let slant = cad.add(format!("SURFACE_OF_LINEAR_EXTRUSION('',#{circle},#{way})"));
    let faces = [
        cad.face(slant, true, &[&[below, seam, -above, -seam]]),
        cad.flat(O, -Z, &[&[-below]]),
        cad.flat(up, Z, &[&[above]]),
    ];
    let leaning = cad.solid("Leaning", &faces);
    let text = one(cad, &[leaning]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    near(look.volume, PI * 100.0 * 20.0, 0.01);
}

// ---------------------------------------------------------------------------
// Splines.

/// The sides of a narrow strip are as near to one another as the ends of a
/// line that comes round, and it is a strip all the same.
#[test]
fn a_narrow_strip_does_not_come_round() {
    let mut cad = Cad::default();
    let wide = 0.02;
    let points = [O, dvec3(50.0, 0.0, 40.0), dvec3(100.0, 0.0, 0.0)];
    let rows: Vec<Vec<DVec3>> = points
        .iter()
        .map(|p| vec![*p, *p + DVec3::Y * wide])
        .collect();
    let face = cad.patch([2, 1], &rows);
    let sheet = cad.sheet(&[face]);
    let text = one(cad, &[sheet]);
    let look = followed(&text);
    as_the_kernel(&text, &look);
    let [a, b, c] = points;
    let long = length(|t| a.lerp(b, t).lerp(b.lerp(c, t), t));
    near(look.area, long * wide, 0.01);
    near(look.open, 2.0 * long + 2.0 * wide, 0.01);
}

/// The turns of a thread lie close to one another, and a point of one is not
/// to be looked for on the next.
#[test]
fn a_thread_keeps_to_its_turns() {
    let mut cad = Cad::default();
    let (turns, each) = (9, 12);
    let rows: Vec<Vec<DVec3>> = (0..=turns * each)
        .map(|i| {
            let turns = i as f64 / each as f64;
            let way = dvec3((TAU * turns).cos(), (TAU * turns).sin(), 0.0);
            let up = Z * turns * 1.5;
            vec![way * 10.0 + up, way * 9.0 + up + Z * 0.6]
        })
        .collect();
    let surface = cad.splines([3, 1], &rows);
    let [outer, inner] = [0, 1].map(|side| {
        let line: Vec<DVec3> = rows.iter().map(|row| row[side]).collect();
        cad.spline(3, &line)
    });
    // It begins and ends in the middle of a turn. At its whole numbers the
    // spline is a sixth of a point, four of the next and one of the third.
    let (from, to) = (16, 92);
    let [a, b, c, d] = [(from, 0), (to, 0), (to, 1), (from, 1)].map(|(at, side)| {
        let [p, q, r] = [0, 1, 2].map(|i| rows[at + i][side]);
        cad.corner((p + q * 4.0 + r) / 6.0)
    });
    let edges = [
        cad.edge(outer, a, b),
        cad.line(b, c),
        -cad.edge(inner, d, c),
        -cad.line(a, d),
    ];
    let face = cad.face(surface, true, &[&edges]);
    let sheet = cad.sheet(&[face]);
    let text = one(cad, &[sheet]);
    let look = followed(&text);
    as_the_kernel(&text, &look);
    // It runs a little inside the corners it is drawn by.
    let within = (2.0 + (TAU / each as f64).cos()) / 3.0;
    let wide = within.hypot(0.6);
    let long = TAU * 9.5 * within * (to - from) as f64 / each as f64;
    near(look.area, long * wide, 0.01);
}

/// NX writes a spline that comes round with the first of its points once more
/// after the last, and with knots that go on past where it ends. What it cuts
/// out of such a surface has no seam.
#[test]
fn a_spline_that_comes_round_can_go_on_past_its_end() {
    let mut cad = Cad::default();
    let n = 8;
    let at = |i: usize, z: f64| {
        let turn = TAU * i as f64 / n as f64;
        dvec3(turn.cos() * 10.0, turn.sin() * 10.0, z)
    };
    let once = vec!["1"; n + 7].join(",");
    let knots: Vec<String> = (0..n + 7).map(|i| real(i as f64 - 3.0)).collect();
    let knots = knots.join(",");
    let [low, high] = [0.0, 20.0].map(|z| -> Vec<i64> {
        let ring: Vec<i64> = (0..n).map(|i| cad.point(at(i, z))).collect();
        (0..n + 3).map(|i| ring[i % n]).collect()
    });
    let rows: Vec<String> = (0..n + 3).map(|i| list(&[low[i], high[i]])).collect();
    let surface = cad.add(format!(
        "B_SPLINE_SURFACE_WITH_KNOTS('',3,1,({}),.UNSPECIFIED.,.T.,.F.,.F.,({once}),(2,2),({knots}),(0.,1.),.UNSPECIFIED.)",
        rows.join(",")
    ));
    // Where it begins: a sixth of the first point, four of the second and one
    // of the third.
    let start = |z| (at(0, z) + at(1, z) * 4.0 + at(2, z)) / 6.0;
    let [below, above] = [(&low, 0.0), (&high, 20.0)].map(|(ring, z)| {
        let on = cad.corner(start(z));
        let curve = cad.add(format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',3,{},.UNSPECIFIED.,.T.,.F.,({once}),({knots}),.UNSPECIFIED.)",
            list(ring)
        ));
        cad.edge(curve, on, on)
    });
    let faces = [
        cad.face(surface, true, &[&[below], &[-above]]),
        cad.flat(O, -Z, &[&[-below]]),
        cad.flat(Z * 20.0, Z, &[&[above]]),
    ];
    let rod = cad.solid("Rod", &faces);
    let text = one(cad, &[rod]);
    let look = solid(&text);
    as_the_kernel(&text, &look);
    // Between what it is at a knot and half way to the next.
    let r = 0.90185 * 10.0;
    near(look.volume, PI * r * r * 20.0, 0.01);
}

// ---------------------------------------------------------------------------
// Parts.

/// CATIA and Creo name a solid once more, to hang on it what they measured of
/// it. It is one part still.
#[test]
fn a_solid_that_was_measured_is_there_once() {
    let mut cad = Cad::default();
    let (bar, _) = cad.bar(10.0, 20.0);
    let part = cad.part("Bar", &[bar], Unit::Milli);
    let context = cad.context(Unit::Milli);
    let aspect = cad.add(format!("SHAPE_ASPECT('','',#{},.F.)", part.shape));
    let property = cad.add(format!(
        "PROPERTY_DEFINITION('geometric validation property','volume',#{aspect})"
    ));
    let again = cad.add(format!(
        "ADVANCED_BREP_SHAPE_REPRESENTATION('',(#{bar}),#{context})"
    ));
    cad.add(format!(
        "SHAPE_DEFINITION_REPRESENTATION(#{property},#{again})"
    ));
    let scene = read(&cad.file());
    assert_eq!(scene.source.notes, []);
    let names: Vec<&str> = scene.nodes.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["Bar"]);
    assert_eq!(scene.meshes.len(), 1);
}

/// Each part is measured in what it says itself, its angles too, and so is
/// where it stands.
#[test]
fn parts_in_inches_stand_among_parts_in_millimetres() {
    let mut cad = Cad::default();
    let (bar, _) = cad.bar(10.0, 20.0);
    let milli = cad.part("Milli", &[bar], Unit::Milli);
    let taper = cad.taper(1.0, 2.0, Unit::Inch);
    let inch = cad.part("Inch", &[taper], Unit::Inch);
    let up = [Z * 100.0, Z, X];
    cad.assembly("Both", &[(milli, [O, Z, X], "a"), (inch, up, "b")]);
    let scene = read(&cad.file());
    assert_eq!(scene.source.notes, []);
    let unit = f64::from(scene.source.unit_scale);
    let mut seen = Vec::new();
    for node in &scene.nodes[1..] {
        let kreate_io::ir::ImportNodeData::Mesh(mesh) = node.data else {
            panic!("a part with no mesh");
        };
        let look = look(&scene.meshes[mesh]);
        let up = f64::from(node.transform.translation.z) * unit;
        seen.push((node.name.as_str(), look.volume * unit.powi(3), up));
    }
    assert_eq!([seen[0].0, seen[1].0], ["Milli", "Inch"]);
    near(seen[0].1, PI * 1e-4 * 0.02, 0.01);
    near(seen[1].1, PI * 0.0254f64.powi(3) * 2.0 * 1.75 / 3.0, 0.01);
    assert_eq!(seen[0].2, 0.0);
    near(seen[1].2, 0.1, 1e-6);
}

/// What cannot be followed is said, and what is around it is there.
#[test]
fn a_face_without_one_of_its_bounds_is_said() {
    let mut cad = Cad::default();
    let (lo, hi) = (O, dvec3(40.0, 30.0, 5.0));
    let sides = cad.sides(lo, hi);
    let top = cad.flat(hi, Z, &[&sides.above, &[9_999_999]]);
    let faces = [sides.faces, vec![top]].concat();
    let sheet = cad.sheet(&faces);
    let scene = read(&one(cad, &[sheet]));
    let said = format!("{:?}", scene.source.notes);
    assert!(said.contains("1 STEP faces"), "{said}");
    near(look(&scene.meshes[0]).area, 140.0 * 5.0 + 1200.0, 1e-3);
}
