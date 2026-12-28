//! Hair, tried: where it grows, how it hangs, and what it goes along with.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_3};
use std::sync::Arc;

use kreate_mesh::attribute::{AttrData, Domain};
use kreate_mesh::primitives::{plane, uv_sphere};

use super::look::Coat;
use super::*;
use crate::physics::ParticleKind;

const DT: f64 = 1.0 / 24.0;

fn fur(count: u32, length: f64) -> ParticleSettings {
    ParticleSettings {
        count,
        hair_length: length,
        hair_segments: 10,
        hair_dynamic: true,
        hair_children: 0,
        hair_stiffness: 0.1,
        size: 0.0005,
        ..ParticleSettings::new("Fur", ParticleKind::Hair)
    }
}

fn earth() -> Weather {
    Weather {
        gravity: DVec3::NEG_Z * 9.81,
        ..Weather::default()
    }
}

/// A mesh with a group painted `Fur` where `there` says.
fn painted(mut mesh: MeshData, there: impl Fn(Vec3) -> f32) -> MeshData {
    let w: Vec<f32> = mesh.positions().iter().map(|p| there(*p)).collect();
    let layer = crate::skin::weight_layer("Fur");
    mesh.attributes_mut()
        .insert(&layer, Domain::Point, AttrData::F32(Arc::new(w)));
    mesh
}

fn skin(mesh: &MeshData, world: DAffine3) -> Body {
    Body::skin(Collider::new(mesh, world, 0.0, 0.0, 0.0), 0)
}

/// The hair of `settings` on `mesh`, `frames` frames after it was let go,
/// and the points of each of its strands.
fn settled(
    mesh: &MeshData,
    settings: &ParticleSettings,
    frames: u32,
    sky: &Weather,
) -> Vec<Vec<DVec3>> {
    let world = DAffine3::IDENTITY;
    let mut sim = HairSim::new(mesh, mesh.positions(), settings, world);
    sim.grows_on(0);
    settle(&mut sim, 0, &[skin(mesh, world)], frames, DT, sky);
    strands(&sim)
}

fn strands(sim: &HairSim) -> Vec<Vec<DVec3>> {
    let per = sim.pieces + 1;
    sim.x.chunks(per).map(<[DVec3]>::to_vec).collect()
}

fn mean(of: impl Iterator<Item = f64>) -> f64 {
    let (sum, n) = of.fold((0.0, 0), |(s, n), x| (s + x, n + 1));
    sum / f64::from(n.max(1))
}

/// How high the tips are, one with another.
fn tips(strands: &[Vec<DVec3>]) -> f64 {
    mean(strands.iter().map(|s| s[s.len() - 1].z))
}

#[test]
fn the_same_settings_grow_the_same_hair() {
    let mesh = uv_sphere(0.1, 16, 12);
    let hair = |seed| {
        let s = ParticleSettings {
            seed,
            ..fur(200, 0.05)
        };
        hair_rest(&mesh, mesh.positions(), &s)
    };
    let (a, again, other) = (hair(1), hair(1), hair(2));
    assert_eq!(a.len(), 200 * 11);
    assert_eq!(a, again);
    assert_ne!(a, other);
    for strand in a.chunks(11) {
        let (root, tip) = (strand[0].position, strand[10].position);
        assert!(root.length() < 0.1005 && root.length() > 0.095, "{root}");
        assert!((tip - root).length() > 0.0499, "it stands straight");
        assert!(tip.length() > 0.14, "and outwards: {tip}");
    }
}

#[test]
fn as_much_hair_as_was_asked_for_grows_where_it_is_painted() {
    let mesh = painted(uv_sphere(0.1, 24, 16), |p| f32::from(p.z > 0.04));
    let hair = hair_rest(&mesh, mesh.positions(), &fur(500, 0.05));
    let roots: Vec<_> = hair.chunks(11).map(|s| s[0].position).collect();
    assert_eq!(roots.len(), 500);
    assert!(roots.iter().all(|r| r.z > 0.02), "none where it is not");
}

#[test]
fn hair_turns_with_the_skin_it_grows_on() {
    let mesh = uv_sphere(0.1, 16, 12);
    let settings = ParticleSettings {
        hair_comb: [0.0, 1.5, 0.0],
        ..fur(50, 0.05)
    };
    let stood = hair_rest(&mesh, mesh.positions(), &settings);
    let turn = DAffine3::from_rotation_y(FRAC_PI_3);
    let turned: Vec<Vec3> = mesh
        .positions()
        .iter()
        .map(|p| turn.transform_point3(p.as_dvec3()).as_vec3())
        .collect();
    for (a, b) in stood.iter().zip(hair_rest(&mesh, &turned, &settings)) {
        let a = turn.transform_point3(a.position.as_dvec3()).as_vec3();
        assert!(a.distance(b.position) < 1e-5, "{a} {}", b.position);
    }
}

#[test]
fn hair_hangs_down_the_ball_it_grows_on_and_not_into_it() {
    let mesh = painted(uv_sphere(0.1, 32, 24), |p| f32::from(p.z > 0.02));
    let settings = ParticleSettings {
        hair_stiffness: 0.05,
        hair_volume: 0.0,
        ..fur(300, 0.25)
    };
    let hair = settled(&mesh, &settings, 100, &earth());
    assert!(tips(&hair) < -0.03, "it hangs: {}", tips(&hair));
    let deep = hair
        .iter()
        .flatten()
        .map(|p| p.length())
        .fold(f64::MAX, f64::min);
    // The ball's flat faces are a little nearer its middle than its corners.
    assert!(deep > 0.0985, "how near the middle: {deep}");
    for s in &hair {
        let long: f64 = s.windows(2).map(|w| w[0].distance(w[1])).sum();
        assert!((long - 0.25).abs() < 0.01, "as long as it was: {long}");
    }
}

#[test]
fn hair_with_volume_is_thicker_than_hair_without() {
    let mesh = painted(uv_sphere(0.1, 32, 24), |p| f32::from(p.z > 0.0));
    let thick = |hair_volume| {
        let settings = ParticleSettings {
            hair_volume,
            hair_stiffness: 0.05,
            ..fur(400, 0.12)
        };
        let hair = settled(&mesh, &settings, 60, &earth());
        let over = hair.iter().flatten().filter(|p| p.z > 0.0);
        mean(over.map(|p| p.length() - 0.1))
    };
    let (flat, full) = (thick(0.0), thick(1.0));
    assert!(flat < 0.001, "it lies on the ball: {flat}");
    assert!(full > 0.008, "it is thick: {full}");
}

#[test]
fn a_firm_hold_keeps_the_comb_and_stiff_hair_stands() {
    let mesh = plane(0.2);
    let tip = |s: ParticleSettings| tips(&settled(&mesh, &s, 60, &earth()));
    let soft = tip(fur(100, 0.1));
    let held = tip(ParticleSettings {
        hair_hold: 1.0,
        ..fur(100, 0.1)
    });
    let stiff = tip(ParticleSettings {
        hair_stiffness: 1.0,
        ..fur(100, 0.1)
    });
    assert!(held > soft + 0.01, "{held} against {soft}");
    assert!(stiff > 0.09, "{stiff}");
}

#[test]
fn a_comb_lays_hair_along_the_skin() {
    let mesh = uv_sphere(0.1, 32, 24);
    let settings = ParticleSettings {
        hair_comb: [0.0, 4.0, 0.0],
        ..fur(300, 0.1)
    };
    let hair = hair_rest(&mesh, mesh.positions(), &settings);
    let mut back = 0.0;
    for s in hair.chunks(11) {
        let far = |p: &Particle| p.position.length();
        let near = s.iter().map(far).fold(f32::MAX, f32::min);
        assert!(near > 0.095, "not into it: {near}");
        // On top of the ball there is a way along the comb.
        let root = s[0].position;
        if root.z > 0.06 && root.y < 0.0 {
            assert!(far(&s[10]) < 0.135, "not off it: {}", far(&s[10]));
            back += s[10].position.y - root.y;
        }
    }
    assert!(back > 0.0);
}

#[test]
fn a_parting_sends_hair_to_both_sides() {
    let mesh = painted(uv_sphere(0.1, 32, 24), |p| f32::from(p.z > 0.05));
    let settings = ParticleSettings {
        hair_part: 3.0,
        ..fur(300, 0.08)
    };
    let hair = hair_rest(&mesh, mesh.positions(), &settings);
    let (mut left, mut right) = (0, 0);
    for s in hair.chunks(11) {
        let (root, tip) = (s[0].position, s[10].position);
        if root.x > 0.015 {
            assert!(tip.x > root.x, "{root} to {tip}");
            right += 1;
        } else if root.x < -0.015 {
            assert!(tip.x < root.x, "{root} to {tip}");
            left += 1;
        }
    }
    assert!(left > 50 && right > 50, "{left} and {right}");
}

#[test]
fn wind_takes_hair_along_and_gusts_come_and_go() {
    let mesh = plane(0.2);
    let settings = ParticleSettings {
        drag: 0.95,
        ..fur(50, 0.1)
    };
    let windy = |gusts| Weather {
        wind: DVec3::X * 4.0,
        gusts,
        ..earth()
    };
    let run = |sky: &Weather| {
        let world = DAffine3::IDENTITY;
        let mut sim = HairSim::new(&mesh, mesh.positions(), &settings, world);
        sim.grows_on(0);
        let mut bodies = [skin(&mesh, world)];
        let mut way = Vec::new();
        for f in 0..48 {
            sim.head_for(mesh.positions(), world);
            let time = f64::from(f) * DT;
            frame(&mut [&mut sim], &mut bodies, (time, DT), 4, sky);
            let strands = strands(&sim);
            way.push(mean(strands.iter().map(|s| s[10].x - s[0].x)));
        }
        way
    };
    let (still, even, gusty) = (run(&earth()), run(&windy(0.0)), run(&windy(1.0)));
    assert!(even[47] > still[47] + 0.03, "{} {}", even[47], still[47]);
    let sway = |way: &[f64]| {
        let (lo, hi) = way[24..]
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
        hi - lo
    };
    let (a, b) = (sway(&even), sway(&gusty));
    assert!(b > a + 0.002, "gusts move it: {a} and {b}");
}

/// A ball with hair on, carried off and turned round.
fn carried(threads: usize) -> (Vec<DVec3>, f64) {
    let mesh = painted(uv_sphere(0.1, 24, 16), |p| f32::from(p.z > 0.0));
    let settings = ParticleSettings {
        hair_volume: 0.4,
        ..fur(150, 0.15)
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap();
    pool.install(|| {
        let at = |t: f64| {
            DAffine3::from_rotation_translation(DQuat::from_rotation_z(t * FRAC_PI_2), DVec3::X * t)
        };
        let mut sim = HairSim::new(&mesh, mesh.positions(), &settings, at(0.0));
        sim.grows_on(0);
        let mut bodies = [skin(&mesh, at(0.0))];
        settle(&mut sim, 0, &bodies, 20, DT, &earth());
        let mut off: f64 = 0.0;
        for f in 1..=12 {
            let world = at(f64::from(f) / 12.0);
            sim.head_for(mesh.positions(), world);
            bodies[0].follow(&Collider::new(&mesh, world, 0.0, 0.0, 0.0));
            frame(&mut [&mut sim], &mut bodies, (0.0, DT), 4, &earth());
            for (root, s) in sim.roots.iter().zip(sim.x.chunks(11)) {
                let there = sim.ground.place(root, mesh.positions());
                off = off.max(world.transform_point3(there).distance(s[0]));
            }
        }
        (sim.x.clone(), off)
    })
}

#[test]
fn roots_stay_where_they_grow_and_the_rest_trails_after() {
    let (x, off) = carried(4);
    assert!(off < 1e-5, "how far a root was off: {off}");
    let behind = mean(x.chunks(11).map(|s| s[0].x - s[10].x));
    assert!(behind > 0.003, "the tips come after: {behind}");
}

#[test]
fn any_number_of_cores_makes_the_same_of_it() {
    assert_eq!(carried(1).0, carried(7).0);
}

#[test]
fn hair_on_a_mirrored_thing_still_grows_out_of_it() {
    let mesh = uv_sphere(0.1, 16, 12);
    let world = DAffine3::from_scale(DVec3::new(-2.0, 2.0, 2.0));
    let sim = HairSim::new(&mesh, mesh.positions(), &fur(60, 0.05), world);
    for s in strands(&sim) {
        let (root, tip) = (s[0].length(), s[10].length());
        assert!((tip - root - 0.1).abs() < 0.01, "twice as long, outwards");
    }
}

#[test]
fn what_is_filled_in_goes_as_the_strands_round_it_go() {
    let mesh = painted(uv_sphere(0.1, 32, 24), |p| f32::from(p.z > 0.02));
    let settings = ParticleSettings {
        hair_children: 10,
        hair_segments: 8,
        ..fur(200, 0.1)
    };
    let hang = Hang::new(DAffine3::IDENTITY, &PhysicsWorld::default(), 24.0);
    let coat = Coat::new(&mesh, &settings, None, &hang, None);
    assert_eq!(coat.strands(), 200 * 11);
    let points = coat.points(mesh.positions(), None);
    let per = points.len() / coat.strands();
    let shown = coat.mesh(mesh.positions(), None);
    assert_eq!(shown.num_verts() as usize, points.len());
    for s in points.chunks(per) {
        assert!(s.iter().all(|p| p.is_finite()));
        let root = (s[0] + s[1] + s[2]) / 3.0;
        assert!((root.length() - 0.1).abs() < 0.003, "on the skin: {root}");
    }
    // Hair that hangs is lower at its tips, filled in or not.
    let fall = |s: &[Vec3]| f64::from(s[per - 1].z - s[0].z);
    let worked = mean(points.chunks(per).take(200).map(fall));
    let filled = mean(points.chunks(per).skip(200).map(fall));
    assert!((worked - filled).abs() < 0.015, "{worked} and {filled}");
}

#[test]
fn hair_beyond_all_measure_is_drawn_as_far_as_there_is_room() {
    let mesh = uv_sphere(0.1, 16, 12);
    let hang = Hang::new(DAffine3::IDENTITY, &PhysicsWorld::default(), 24.0);
    // So many curls take some hundred pieces a strand.
    for hair_children in [0, 1000] {
        let settings = ParticleSettings {
            hair_children,
            hair_dynamic: false,
            hair_curl: 0.01,
            hair_curls: 16.0,
            ..fur(20_000, 0.1)
        };
        let coat = Coat::new(&mesh, &settings, None, &hang, None);
        assert!((2000..4000).contains(&coat.strands()), "{}", coat.strands());
        let points = coat.points(mesh.positions(), None);
        assert!(points.len() <= 1_000_000 && points.iter().all(|p| p.is_finite()));
    }
}

#[test]
fn hair_that_is_not_baked_hangs_and_goes_along_with_its_skin() {
    let mesh = painted(uv_sphere(0.1, 24, 16), |p| f32::from(p.z > 0.0));
    let settings = fur(80, 0.15);
    let sky = PhysicsWorld::default();
    let hang = Hang::new(DAffine3::IDENTITY, &sky, 24.0);
    let coat = Coat::new(&mesh, &settings, None, &hang, None);
    let here = coat.points(mesh.positions(), None);
    let low = here.iter().map(|p| p.z).fold(f32::MAX, f32::min);
    assert!(low < -0.02, "it hangs: {low}");
    // Turned with the mesh, it goes along as it is.
    let turn = DAffine3::from_rotation_x(0.4);
    let to = |p: &Vec3| turn.transform_point3(p.as_dvec3()).as_vec3();
    let bent: Vec<Vec3> = mesh.positions().iter().map(to).collect();
    // The middles of the strands: which way round their sides are is not said.
    let middle = |s: &[Vec3]| (s[0] + s[1] + s[2]) / 3.0;
    for (a, b) in here.chunks(3).zip(coat.points(&bent, None).chunks(3)) {
        let (a, b) = (to(&middle(a)), middle(b));
        assert!(a.distance(b) < 1e-4, "{a} {b}");
    }
    // It hangs the same however it is turned about the way things fall, and
    // another way when it is laid on its side.
    let turned = |by| Hang::new(DAffine3::from_quat(by), &sky, 24.0);
    assert!(coat.hangs_by(&turned(DQuat::from_rotation_z(1.0))));
    assert!(!coat.hangs_by(&turned(DQuat::from_rotation_x(1.0))));
}

#[test]
fn hair_cut_level_ends_level() {
    let mesh = painted(uv_sphere(0.1, 32, 24), |p| f32::from(p.z > -0.05));
    let spread = |hair_level| {
        let settings = ParticleSettings {
            hair_level,
            hair_volume: 0.0,
            hair_stiffness: 0.05,
            hair_settle: 100,
            ..fur(300, 0.35)
        };
        let hang = Hang::new(DAffine3::IDENTITY, &PhysicsWorld::default(), 24.0);
        let coat = Coat::new(&mesh, &settings, None, &hang, None);
        let points = coat.points(mesh.positions(), None);
        let per = points.len() / coat.strands();
        let ends: Vec<f64> = points
            .chunks(per)
            .map(|s| f64::from(s[per - 1].z))
            .collect();
        let middle = mean(ends.iter().copied());
        mean(ends.iter().map(|z| (z - middle).abs()))
    };
    let (long, level) = (spread(0.0), spread(1.0));
    assert!(level < long * 0.6, "{level} against {long}");
}

#[test]
fn hair_baked_with_other_settings_is_drawn_as_it_was_baked() {
    let mesh = plane(0.2);
    let baked = hair_rest(&mesh, mesh.positions(), &fur(40, 0.1));
    let now = ParticleSettings {
        hair_segments: 5,
        ..fur(70, 0.1)
    };
    let hang = Hang::new(DAffine3::IDENTITY, &PhysicsWorld::default(), 24.0);
    let coat = Coat::new(&mesh, &now, Some(&baked), &hang, None);
    assert_eq!(coat.strands(), 40);
    assert!(coat.fits(Some(&baked)));
    let points = coat.points(mesh.positions(), Some(&baked));
    let high = points.iter().map(|p| p.z).fold(0.0, f32::max);
    assert!((high - 0.1).abs() < 0.005, "{high}");
}
