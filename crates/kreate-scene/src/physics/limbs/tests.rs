use super::super::rigid::{Body, RigidWorld};
use super::*;

const G: DVec3 = DVec3::new(0.0, 0.0, -9.81);

/// A bar `long` along X from its joint, `heavy` kilograms, thin.
fn bar(parent: Option<usize>, at: Frame, long: f64, heavy: f64) -> Limb {
    let (thin, whole) = (0.02f64, heavy / 12.0);
    let across = whole * (long * long + thin * thin);
    Limb {
        mass: heavy,
        centre: DVec3::X * long * 0.5,
        inertia: DMat3::from_diagonal(DVec3::new(whole * 2.0 * thin * thin, across, across)),
        reach: long,
        ..Limb::new(parent, at)
    }
}

/// A turn whose axis is the world's Y: a bar along X on it swings up and down,
/// down for a turn above nought.
fn swings() -> Frame {
    // The joint's Z to the world's Y, its X left along X.
    Frame::new(
        DVec3::ZERO,
        DQuat::from_rotation_x(-std::f64::consts::FRAC_PI_2),
    )
}

fn run(w: &mut RigidWorld, aim: &[Stand], base: Frame, seconds: f64) {
    let dt = 1.0 / 24.0;
    for _ in 0..(seconds * 24.0).round() as usize {
        w.machines[0].aim(aim, base, dt);
        w.advance(dt, 10);
        w.machines[0].arrive();
    }
}

fn world(m: Machine) -> RigidWorld {
    let mut w = RigidWorld::new(G, 10);
    w.add_machine(m, Vec::new(), false);
    w
}

fn angle(a: f64) -> Stand {
    Stand {
        angle: a,
        ..Stand::default()
    }
}

/// A bar let go swings as a pendulum of its length: the time over and back is
/// 2π √(I / m g l).
#[test]
fn a_bar_on_a_hinge_swings_as_a_pendulum_does() {
    let mut limb = bar(None, swings(), 1.0, 2.0);
    limb.turn = Turn::About(Way::default());
    let down = std::f64::consts::FRAC_PI_2;
    let m = Machine::new(
        vec![limb],
        vec![angle(down - 0.05)],
        Frame::IDENTITY,
        Motors::default(),
    );
    let mut w = world(m);
    let dt = 1.0 / 480.0;
    let (mut crossed, mut before, mut t) = (Vec::new(), -0.05, 0.0);
    while crossed.len() < 5 && t < 20.0 {
        w.step(dt);
        t += dt;
        let now = w.machines[0].stand(0).angle - down;
        if before < 0.0 && now >= 0.0 {
            crossed.push(t - dt * now / (now - before));
        }
        before = now;
    }
    let period = (crossed[4] - crossed[0]) / 4.0;
    let should = std::f64::consts::TAU * (2.0f64 / 3.0 / 9.81).sqrt();
    assert!(
        (period - should).abs() < 0.002 * should,
        "{period} against {should}"
    );
}

/// Two bars end to end thrown about for ten seconds have at the end the energy
/// they began with: what one does to the other is all there.
#[test]
fn a_double_pendulum_keeps_its_energy() {
    let mut upper = bar(None, swings(), 0.7, 2.0);
    upper.turn = Turn::About(Way::default());
    let mut lower = bar(
        Some(0),
        Frame::new(DVec3::X * 0.7, DQuat::from_rotation_y(0.3)),
        0.5,
        1.0,
    );
    // The lower one is a ball in a socket: it swings out of the plane too.
    lower.turn = Turn::Every(Way::default());
    let m = Machine::new(
        vec![upper, lower],
        vec![angle(0.4), Stand::default()],
        Frame::IDENTITY,
        Motors::default(),
    );
    let mut w = world(m);
    let start = w.machines[0].energy(G);
    let (mut low, mut high) = (f64::MAX, f64::MIN);
    for _ in 0..20_000 {
        w.step(1.0 / 2000.0);
        let e = w.machines[0].energy(G);
        (low, high) = (low.min(e), high.max(e));
    }
    // What there is to lose: the whole of it hanging straight down.
    let whole = 9.81 * (2.0 * 0.35 + 0.7 + 0.25) * 1.5;
    assert!(
        high - start < 0.01 * whole && start - low < 0.01 * whole,
        "{low} … {high}, from {start}, of {whole}"
    );
}

/// Let go in the air, a machine's middle falls as a stone does and its spin
/// stays its own, whatever its joints are doing.
#[test]
fn a_machine_in_the_air_falls_by_its_middle() {
    let mut body = bar(None, Frame::IDENTITY, 0.6, 3.0);
    body.slides = [DVec3::X, DVec3::Y, DVec3::Z]
        .map(|a| (a, Way::default()))
        .to_vec();
    body.turn = Turn::Every(Way::default());
    let mut arm = bar(
        Some(0),
        Frame::new(DVec3::X * 0.6, DQuat::IDENTITY),
        0.5,
        2.0,
    );
    arm.turn = Turn::About(Way::default());
    arm.motor = true;
    let m = Machine::new(
        vec![body, arm],
        vec![Stand::default(); 2],
        Frame::IDENTITY,
        Motors::default(),
    );
    let mut w = world(m);
    let middle = |w: &RigidWorld| {
        let m = &w.machines[0];
        (m.place(0).point(DVec3::X * 0.3) * 3.0 + m.place(1).point(DVec3::X * 0.25) * 2.0) / 5.0
    };
    let spin = |w: &RigidWorld| {
        let (m, at) = (&w.machines[0], middle(w));
        (0..2)
            .map(|l| {
                let c = m.place(l).point(m.limb(l).centre);
                let (v, s) = m.speed_at(l, c);
                let turn = DMat3::from_quat(m.place(l).rot);
                let own = turn * m.limb(l).inertia * turn.transpose() * s;
                own + (c - at).cross(v * m.limb(l).mass)
            })
            .sum::<DVec3>()
    };
    let start = middle(&w);
    run(
        &mut w,
        &[Stand::default(), angle(1.5)],
        Frame::IDENTITY,
        1.0,
    );
    let end = middle(&w);
    assert!((w.machines[0].stand(1).angle - 1.5).abs() < 0.02);
    // A step's worth of the falling is the method's own.
    assert!(
        (end - start - DVec3::Z * -4.905).length() < 0.03,
        "{start} {end}"
    );
    // The arm alone had six, flung round.
    assert!(spin(&w).length() < 0.02, "{}", spin(&w));
}

/// A motor strong enough holds a bar out level; one that is not pushes with
/// all it has and lets it down, no further than its limit.
#[test]
fn a_motor_pushes_no_more_than_it_can() {
    // Two kilograms half a metre out: 9.81 N·m.
    let held = |effort: f64| {
        let mut limb = bar(None, swings(), 1.0, 2.0);
        limb.turn = Turn::About(Way {
            effort: Some(effort),
            lower: Some(-1.0),
            upper: Some(1.2),
            ..Way::default()
        });
        limb.motor = true;
        let m = Machine::new(
            vec![limb],
            vec![Stand::default()],
            Frame::IDENTITY,
            Motors::default(),
        );
        let mut w = world(m);
        let mut most = 0.0f64;
        for _ in 0..240 {
            w.step(1.0 / 240.0);
            most = most.max(w.machines[0].motor_push(0, 1.0 / 240.0).abs());
        }
        for _ in 0..1200 {
            w.step(1.0 / 240.0);
        }
        let last = w.machines[0].motor_push(0, 1.0 / 240.0).abs();
        (w.machines[0].stand(0).angle, last, most)
    };
    let (strong, push, _) = held(12.0);
    assert!(strong.abs() < 0.01, "{strong}");
    assert!((push - 9.81).abs() < 0.01, "{push}");
    let (weak, _, most) = held(2.0);
    assert!(most < 2.0 + 1e-6, "{most}");
    assert!((weak - 1.2).abs() < 1e-3, "{weak}");
}

/// A motor that cannot hold its bar lets it down as fast as what it is short
/// of makes it go.
#[test]
fn a_motor_that_is_too_weak_gives_way_slowly() {
    let mut limb = bar(None, swings(), 1.0, 2.0);
    limb.turn = Turn::About(Way {
        effort: Some(5.0),
        ..Way::default()
    });
    limb.motor = true;
    let m = Machine::new(
        vec![limb],
        vec![Stand::default()],
        Frame::IDENTITY,
        Motors::default(),
    );
    let mut w = world(m);
    let steps = 200;
    for _ in 0..steps {
        w.step(1.0 / 2000.0);
    }
    // 9.81 N·m of weight, 5 of motor, 2/3 kg·m² to move, a tenth of a second.
    let should = 0.5 * (9.81 - 5.0) / (2.0 / 3.0) * 0.01;
    let fell = w.machines[0].stand(0).angle;
    assert!(
        (fell - should).abs() < 0.02 * should,
        "{fell} against {should}"
    );
}

/// A joint that follows another is where that one says, always.
#[test]
fn a_joint_that_follows_does_so_to_the_letter() {
    let mut lead = bar(None, swings(), 0.5, 1.0);
    lead.turn = Turn::About(Way::default());
    lead.motor = true;
    let mut after = bar(
        Some(0),
        Frame::new(DVec3::X * 0.5, DQuat::IDENTITY),
        0.4,
        1.0,
    );
    after.turn = Turn::About(Way::default());
    after.motor = true;
    after.follow = Some(Follow {
        limb: 0,
        multiplier: -2.0,
        offset: 0.1,
    });
    let m = Machine::new(
        vec![lead, after],
        vec![Stand::default(); 2],
        Frame::IDENTITY,
        Motors::default(),
    );
    let mut w = world(m);
    run(&mut w, &[angle(0.8), angle(0.0)], Frame::IDENTITY, 1.0);
    let m = &w.machines[0];
    assert!((m.stand(0).angle - 0.8).abs() < 0.02, "{:?}", m.stand(0));
    let should = -2.0 * m.stand(0).angle + 0.1;
    assert!((m.stand(1).angle - should).abs() < 1e-12);
}

/// A bar hanging loose from something that speeds up hangs back by as much as
/// the speeding up is of gravity.
#[test]
fn what_hangs_from_a_speeding_base_hangs_back() {
    let mut limb = bar(None, swings(), 0.3, 1.0);
    limb.turn = Turn::About(Way {
        damping: 0.4,
        ..Way::default()
    });
    let m = Machine::new(
        vec![limb],
        vec![angle(std::f64::consts::FRAC_PI_2)],
        Frame::IDENTITY,
        Motors::default(),
    );
    let mut w = world(m);
    let (dt, a) = (1.0 / 24.0, 3.0);
    let mut late = 0.0;
    for i in 1..=120 {
        let t = f64::from(i) * dt;
        let base = Frame::new(DVec3::X * 0.5 * a * t * t, DQuat::IDENTITY);
        w.machines[0].aim(&[Stand::default()], base, dt);
        w.advance(dt, 10);
        w.machines[0].arrive();
        assert!(w.machines[0].place(0).pos.distance(base.pos) < 1e-9);
        if i > 96 {
            late += (w.machines[0].stand(0).angle - std::f64::consts::FRAC_PI_2) / 24.0;
        }
    }
    let should = (a / 9.81).atan();
    assert!((late - should).abs() < 0.03, "{late} against {should}");
}

fn cube(at: DVec3, half: DVec3, mass: f64) -> Body {
    Body::cuboid(at, DQuat::IDENTITY, half, mass)
}

/// A gripper closes on a box, lifts it and holds it by friction alone.
#[test]
fn a_gripper_lifts_a_box() {
    let at = |x: f64| Frame::new(DVec3::new(x, 0.0, 0.0), DQuat::IDENTITY);
    // A hand on a rail, and two fingers on it that close together.
    let mut hand = Limb::new(None, at(0.0));
    hand.mass = 2.0;
    hand.inertia = DMat3::from_diagonal(DVec3::splat(0.01));
    hand.slides = vec![(DVec3::Z, Way::default())];
    hand.motor = true;
    let finger = |x: f64, way: f64| {
        let mut f = Limb::new(Some(0), at(x));
        f.mass = 0.05;
        f.inertia = DMat3::from_diagonal(DVec3::splat(2e-5));
        f.slides = vec![(
            DVec3::X * way,
            Way {
                effort: Some(30.0),
                ..Way::default()
            },
        )];
        f.motor = true;
        f
    };
    let (left, mut right) = (finger(-0.08, 1.0), finger(0.08, -1.0));
    right.follow = Some(Follow {
        limb: 1,
        multiplier: 1.0,
        offset: 0.0,
    });
    let m = Machine::new(
        vec![hand, left, right],
        vec![Stand::default(); 3],
        Frame::new(DVec3::Z * 0.05, DQuat::IDENTITY),
        Motors::default(),
    );
    let half = DVec3::new(0.01, 0.02, 0.03);
    let shapes = [-0.08, 0.08]
        .iter()
        .enumerate()
        .map(|(i, x)| (i + 1, cube(DVec3::new(*x, 0.0, 0.05), half, 1.0)))
        .collect();
    let mut w = RigidWorld::new(G, 10);
    w.bodies
        .push(cube(DVec3::Z * -0.5, DVec3::new(1.0, 1.0, 0.5), 0.0).fixed());
    w.bodies
        .push(cube(DVec3::Z * 0.05, DVec3::splat(0.05), 1.0));
    w.add_machine(m, shapes, false);
    let base = Frame::new(DVec3::Z * 0.05, DQuat::IDENTITY);
    let stand = |up: f64, shut: f64| {
        let s = |x: f64| Stand {
            slides: [x, 0.0, 0.0],
            ..Stand::default()
        };
        [s(up), s(shut), s(shut)]
    };
    // Four centimetres past the box's side: it cannot get there, and pushes
    // with the thirty newtons it has, half on each side.
    run(&mut w, &stand(0.0, 0.06), base, 1.0);
    let shut = w.machines[0].stand(1).slides[0];
    assert!((shut - 0.02).abs() < 0.001, "{shut}");
    for i in 1..=24 {
        let up = 0.24 * (1.0 - (std::f64::consts::PI * f64::from(i) / 24.0).cos());
        run(&mut w, &stand(up, 0.06), base, 1.0 / 24.0);
    }
    run(&mut w, &stand(0.48, 0.06), base, 1.0);
    let before = w.bodies[1].pos;
    run(&mut w, &stand(0.48, 0.06), base, 5.0);
    let up = w.bodies[1].pos;
    // The motor gives by a millimetre for the box's weight; the box does not
    // slip.
    assert!(
        (up - DVec3::Z * 0.53).length() < 0.003,
        "the box is at {up}"
    );
    assert!(up.distance(before) < 1e-4, "from {before} to {up}");
    // Opened, it falls.
    run(&mut w, &stand(0.48, 0.0), base, 1.0);
    assert!(w.bodies[1].pos.z < 0.06, "{}", w.bodies[1].pos);
}

/// A cart on four driven wheels goes as far as its wheels have turned.
#[test]
fn a_cart_goes_as_far_as_its_wheels_turn() {
    let radius = 0.1;
    let mut cart = Limb::new(None, Frame::IDENTITY);
    cart.mass = 5.0;
    cart.inertia = DMat3::from_diagonal(DVec3::new(0.1, 0.2, 0.25));
    cart.slides = [DVec3::X, DVec3::Y, DVec3::Z]
        .map(|a| (a, Way::default()))
        .to_vec();
    cart.turn = Turn::Every(Way::default());
    let mut limbs = vec![cart];
    let mut shapes = Vec::new();
    let up = DVec3::Z * radius;
    for (x, y) in [(0.3, 0.2), (0.3, -0.2), (-0.3, 0.2), (-0.3, -0.2)] {
        let at = DVec3::new(x, y, 0.0);
        let mut wheel = Limb::new(Some(0), Frame::new(at, swings().rot));
        wheel.mass = 0.5;
        wheel.inertia = DMat3::from_diagonal(DVec3::new(1.4e-3, 1.4e-3, 2.5e-3));
        wheel.turn = Turn::About(Way::default());
        wheel.motor = true;
        shapes.push((limbs.len(), Body::ball(at + up, radius, 0.5)));
        limbs.push(wheel);
    }
    let base = Frame::new(up, DQuat::IDENTITY);
    let count = limbs.len();
    let m = Machine::new(
        limbs,
        vec![Stand::default(); count],
        base,
        Motors::default(),
    );
    let mut w = RigidWorld::new(G, 10);
    w.bodies
        .push(cube(DVec3::Z * -0.5, DVec3::new(20.0, 5.0, 0.5), 0.0).fixed());
    w.add_machine(m, shapes, false);
    let mut turned = 0.0;
    for _ in 0..72 {
        turned += 0.25;
        let mut aim = vec![angle(turned); count];
        aim[0] = Stand::default();
        run(&mut w, &aim, base, 1.0 / 24.0);
    }
    let at = w.machines[0].place(0);
    // 18 radians of a wheel 0.1 m in radius.
    assert!((at.pos.x - 1.8).abs() < 0.03, "{at:?}");
    assert!(
        at.pos.y.abs() < 0.01 && (at.pos.z - radius).abs() < 0.005,
        "{at:?}"
    );
}

/// A limit stops a joint however hard its motor pulls.
#[test]
fn a_limit_is_not_passed() {
    let mut limb = bar(None, swings(), 0.5, 1.0);
    limb.turn = Turn::About(Way {
        lower: Some(-0.5),
        upper: Some(0.5),
        ..Way::default()
    });
    limb.motor = true;
    let m = Machine::new(
        vec![limb],
        vec![Stand::default()],
        Frame::IDENTITY,
        Motors::default(),
    );
    let mut w = world(m);
    let mut most = 0.0f64;
    for i in 0..48 {
        let to = if i < 24 { 2.0 } else { -2.0 };
        run(&mut w, &[angle(to)], Frame::IDENTITY, 1.0 / 24.0);
        most = most.max(w.machines[0].stand(0).angle.abs());
    }
    assert!((most - 0.5).abs() < 1e-6, "{most}");
}

/// Let go from rest, an arm on a shaft askew with a thin rod on a ball at its
/// end starts off as it is worked out to by hand, body by body, with no joints
/// solved for: the rod about its own length as well.
#[test]
fn a_shaft_and_a_ball_start_as_they_are_worked_out_to() {
    let boxed = |parent, at: Frame, centre: DVec3, mass: f64, size: DVec3| {
        let mut l = Limb::new(parent, at);
        let s = size * size;
        l.mass = mass;
        l.centre = at_centre(at, centre);
        let own = DVec3::new(s.y + s.z, s.x + s.z, s.x + s.y) * (mass / 12.0);
        let back = kreate_math::DMat3::from_quat(at.rot.inverse());
        l.inertia = back * kreate_math::DMat3::from_diagonal(own) * back.transpose();
        l
    };
    fn at_centre(at: Frame, centre: DVec3) -> DVec3 {
        at.inverse().point(centre)
    }
    let axis = DVec3::new(0.2, 1.0, 0.1).normalize();
    let shaft = Frame::new(
        DVec3::new(0.1, 0.0, 1.0),
        DQuat::from_rotation_arc(DVec3::Z, axis),
    );
    let ball = Frame::new(DVec3::new(0.6, 0.02, 1.01), DQuat::IDENTITY);
    let size = DVec3::new(0.5, 0.06, 0.1);
    let mut arm = boxed(None, shaft, DVec3::new(0.35, 0.0, 1.0), 3.0, size);
    arm.turn = Turn::About(Way::default());
    arm.slides = vec![(DVec3::Z, Way::default())];
    let size = DVec3::new(0.4, 0.05, 0.05);
    let mut rod = boxed(Some(0), ball, DVec3::new(0.8, 0.05, 1.03), 1.0, size);
    rod.at = shaft.inverse().then(&ball);
    rod.turn = Turn::Every(Way::default());
    let stands = vec![Stand::default(); 2];
    let m = Machine::new(vec![arm, rod], stands, Frame::IDENTITY, Motors::default());
    let mut w = world(m);
    let dt = 1e-6;
    w.step(dt);
    let gained: Vec<f64> = w.machines[0].speeds.iter().map(|v| v / dt).collect();
    // The turn and the slide of the shaft; the rod about X, Y and Z.
    let should = [28.2200, -0.8827, 37.6779, -37.3319, -1.3540];
    for (a, b) in gained.iter().zip(should) {
        assert!((a - b).abs() < 2e-3, "{gained:?}");
    }
}
