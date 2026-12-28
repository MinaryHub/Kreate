use super::*;
use crate::physics::SoftKind;
use kreate_mesh::attribute::{AttrData, Domain};
use kreate_mesh::primitives::{cube, grid, plane, uv_sphere};

const G: DVec3 = DVec3::new(0.0, 0.0, -9.81);
const HERE: DAffine3 = DAffine3::IDENTITY;

/// `mesh` with those of its vertices that `held` says pinned.
fn pinned(mut mesh: MeshData, held: impl Fn(Vec3) -> bool) -> MeshData {
    let weights = mesh.positions().iter();
    let weights: Vec<f32> = weights.map(|p| f32::from(u8::from(held(*p)))).collect();
    mesh.attributes_mut().insert(
        &crate::skin::weight_layer("Pin"),
        Domain::Point,
        AttrData::F32(std::sync::Arc::new(weights)),
    );
    mesh
}

fn settings() -> SoftBody {
    SoftBody {
        pin_group: Some("Pin".into()),
        ..SoftBody::new(SoftKind::Cloth)
    }
}

fn lifted(z: f64) -> DAffine3 {
    DAffine3::from_translation(DVec3::new(0.0, 0.0, z))
}

/// So many frames, nothing but the cloth moving.
fn run(sim: &mut ClothSim, frames: usize, colliders: &mut [Collider]) {
    for _ in 0..frames {
        sim.from.clone_from(&sim.to);
        frame(&mut [(sim, None)], colliders, 1.0 / 24.0, (10, 3), G);
    }
}

fn lowest(sim: &ClothSim) -> f64 {
    sim.x.iter().map(|p| p.z).fold(f64::MAX, f64::min)
}

/// How much longer than at rest the threads are that are edges: the most
/// stretched, and all of them on average.
fn stretch(sim: &ClothSim) -> (f64, f64) {
    let threads = sim.weave.threads.iter().filter(|t| t.push > 0.0);
    let long = threads.map(|t| {
        let [a, b] = t.ends.map(|i| sim.x.at(i as usize));
        (a.distance(b) / t.length - 1.0).max(0.0)
    });
    let long: Vec<f64> = long.collect();
    let most = long.iter().copied().fold(0.0, f64::max);
    (most, long.iter().sum::<f64>() / long.len() as f64)
}

/// How many times it goes through itself: its edges, through its faces.
fn crossings(sim: &ClothSim) -> usize {
    let x: Vec<Vec3> = sim.x.iter().map(|p| p.as_vec3()).collect();
    let tris = &sim.weave.tris;
    let tree = kreate_math::Bvh::build(&x, tris);
    let side = |a: DVec3, b: DVec3, c: DVec3, d: DVec3| (b - a).cross(c - a).dot(d - a) > 0.0;
    let mut near = Vec::new();
    let mut count = 0;
    for t in tris {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let (p, q) = (x[a as usize], x[b as usize]);
            tree.overlaps(&kreate_math::Aabb::new(p.min(q), p.max(q)), &mut near);
            let (p, q) = (p.as_dvec3(), q.as_dvec3());
            for f in near.iter().map(|f| tris[*f as usize]) {
                if a > b || f.contains(&a) || f.contains(&b) {
                    continue;
                }
                let [u, v, w] = f.map(|i| sim.x.at(i as usize));
                let s = side(p, q, u, v);
                let through = s == side(p, q, v, w) && s == side(p, q, w, u);
                count += usize::from(through && side(u, v, w, p) != side(u, v, w, q));
            }
        }
    }
    count
}

#[test]
fn a_curtain_hangs_from_its_rail_as_long_as_it_is() {
    let mesh = pinned(grid(2.0, 40, 40), |p| p.y > 0.99);
    // Damped hard, so it has stopped swinging when it is looked at.
    let hard = SoftBody {
        damping: 0.9,
        ..settings()
    };
    let mut sim = ClothSim::new(&mesh, HERE, &hard);
    run(&mut sim, 144, &mut []);
    let low = lowest(&sim);
    assert!((-2.02..-1.95).contains(&low), "hangs its own length: {low}");
    let (most, mean) = stretch(&sim);
    assert!(most < 0.03 && mean < 0.005, "stretched {most} {mean}");
    for (p, r) in sim.positions().iter().zip(mesh.positions()) {
        if r.y > 0.99 {
            assert!(p.distance(r.as_dvec3()) < 1e-9, "a pinned vertex stays");
        }
    }
}

/// The finer a cloth the further it is from its pins in threads. It used to
/// stretch to many times its length.
#[test]
fn a_fine_cloth_hung_by_two_corners_does_not_stretch() {
    let mesh = pinned(grid(2.0, 60, 60), |p| p.y > 0.99 && p.x.abs() > 0.99);
    let mut sim = ClothSim::new(&mesh, HERE, &settings());
    for _ in 0..4 {
        run(&mut sim, 12, &mut []);
        let (most, mean) = stretch(&sim);
        assert!(most < 0.2 && mean < 0.01, "stretched {most} {mean}");
    }
}

#[test]
fn a_swinging_cloth_gains_no_energy() {
    let mesh = pinned(grid(2.0, 24, 24), |p| p.y > 0.99 && p.x.abs() > 0.99);
    let free = SoftBody {
        damping: 0.0,
        ..settings()
    };
    let mut sim = ClothSim::new(&mesh, HERE, &free);
    let mut before = 0.0;
    for f in 0..60 {
        run(&mut sim, 1, &mut []);
        let each = (0..sim.x.len()).map(|i| {
            let (x, v) = (sim.x.at(i), sim.v.at(i));
            sim.weave.mass[i] * (v.length_squared() * 0.5 - G.dot(x))
        });
        let now: f64 = each.sum();
        assert!(now < before + 0.05, "frame {f}: {before} to {now}");
        before = now;
    }
}

#[test]
fn a_cloth_falls_onto_a_box_and_drapes_over_it() {
    let mut sim = ClothSim::new(&grid(2.0, 16, 16), lifted(1.5), &settings());
    let mut lid = [Collider::new(&cube(1.0), HERE, 0.02, 0.5, 0.0)];
    run(&mut sim, 48, &mut lid);
    let middle = sim.x.iter().filter(|p| p.x.abs().max(p.y.abs()) < 0.2);
    let middle = middle.map(|p| p.z).fold(f64::MAX, f64::min);
    assert!((0.51..0.55).contains(&middle), "on the lid: {middle}");
    assert!(lowest(&sim) < 0.0, "the edges fall past it");
}

/// It used to tremble for ever.
#[test]
fn a_cloth_on_a_ball_comes_to_rest() {
    let mut sim = ClothSim::new(&grid(2.0, 30, 30), lifted(0.6), &settings());
    let ball = uv_sphere(0.5, 48, 24);
    let mut ball = [Collider::new(&ball, HERE, 0.02, 0.6, 0.0)];
    run(&mut sim, 150, &mut ball);
    let was = sim.positions();
    run(&mut sim, 24, &mut ball);
    let now = sim.positions();
    let far = was.iter().zip(&now).map(|(a, b)| a.distance(*b));
    let mean = far.sum::<f64>() / was.len() as f64;
    assert!(mean < 0.04, "{mean} m in a second");
    let near = now.iter().map(|p| p.length()).fold(f64::MAX, f64::min);
    assert!(near > 0.505, "and none of it is in the ball: {near}");
}

/// Where the folds of a cloth meet they hardly go through one another.
///
/// How it folds hangs on the last digit of where it was, which is another on
/// each kind of processor: one that is even to the last digit folds evenly and
/// comes out clean, and one that is a hundredth of a millimetre off does not.
/// So several that are off are dropped, and looked at together.
#[test]
fn a_cloth_does_not_go_through_itself() {
    let ball = uv_sphere(0.5, 48, 24);
    let crossed = |own: bool, which: usize| {
        let settings = SoftBody {
            self_collision: own,
            ..settings()
        };
        let mut mesh = grid(2.0, 40, 40);
        for (i, p) in mesh.positions_mut().iter_mut().enumerate() {
            let off = [1, 2, 3].map(|axis| (i * 7919 * axis + which * 104_729) % 1000);
            *p += kreate_math::Vec3::from(off.map(|off| (off as f32 / 500.0 - 1.0) * 1e-5));
        }
        let mut sim = ClothSim::new(&mesh, lifted(0.6), &settings);
        let mut ball = [Collider::new(&ball, HERE, 0.02, 0.6, 0.0)];
        run(&mut sim, 60, &mut ball);
        crossings(&sim)
    };
    let without = crossed(false, 0);
    let with: Vec<usize> = (0..4).map(|which| crossed(true, which)).collect();
    assert!(without > 100, "it would: {without}");
    let left = with.iter().sum::<usize>() / with.len();
    assert!(left * 10 < without, "{with:?} of {without} are left");
}

#[test]
fn the_layers_of_a_folded_strip_are_kept_apart() {
    // A long strip dropped across a thin bar: both halves hang, and pile up
    // on the floor below it.
    let gap = 0.03;
    let settings = SoftBody {
        self_collision: true,
        self_distance: gap,
        ..settings()
    };
    let mut sim = ClothSim::new(&grid(2.0, 20, 4), lifted(0.3), &settings);
    let mut on = [
        Collider::new(&cube(0.1), HERE, 0.01, 0.8, 0.0),
        Collider::new(&plane(6.0), lifted(-0.4), 0.01, 0.8, 0.0),
    ];
    run(&mut sim, 60, &mut on);
    assert_eq!(crossings(&sim), 0);
    let mut nearest = f64::MAX;
    for (i, p) in sim.x.iter().enumerate() {
        nearest = sim
            .x
            .iter()
            .skip(i + 1)
            .map(|q| p.distance(q))
            .fold(nearest, f64::min);
    }
    assert!(nearest > gap * 0.5, "{nearest}");
}

#[test]
fn a_bake_is_the_same_on_any_number_of_cores() {
    let settings = SoftBody {
        self_collision: true,
        ..settings()
    };
    let ball = uv_sphere(0.5, 24, 12);
    let on = |cores: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(cores).build();
        pool.unwrap().install(|| {
            let mut sim = ClothSim::new(&grid(2.0, 24, 24), lifted(0.55), &settings);
            let mut ball = [Collider::new(&ball, HERE, 0.02, 0.5, 0.0)];
            run(&mut sim, 24, &mut ball);
            sim.positions()
        })
    };
    let one = on(1);
    assert!(on(3) == one && on(8) == one);
}

/// A strip that is held at one end bends down as far as its stiffness says,
/// however fine it is.
#[test]
fn a_stiff_strip_sticks_out_further_than_a_floppy_one() {
    let droop = |bending: f64, along: u32| {
        let mut mesh = grid(1.0, along, 4);
        for p in mesh.positions_mut() {
            p.y *= 0.2;
        }
        let mesh = pinned(mesh, |p| p.x < -0.29);
        let settings = SoftBody {
            bending,
            damping: 0.95,
            ..settings()
        };
        let mut sim = ClothSim::new(&mesh, HERE, &settings);
        run(&mut sim, 96, &mut []);
        -lowest(&sim)
    };
    let (silk, felt, board) = (droop(0.02, 20), droop(0.4, 20), droop(1.0, 20));
    assert!(silk > 0.78, "hangs straight down: {silk}");
    assert!((0.2..0.6).contains(&felt), "bends: {felt}");
    assert!(board < 0.03, "sticks out: {board}");
    let finer = droop(0.4, 40);
    assert!((finer / felt - 1.0).abs() < 0.2, "{felt}, finer {finer}");
}

#[test]
fn a_stretchy_cloth_stretches_by_as_much_as_it_gives() {
    let mesh = pinned(grid(1.0, 12, 12), |p| p.y > 0.49);
    let soft = SoftBody {
        stiffness: 0.5,
        damping: 0.95,
        ..settings()
    };
    let mut sim = ClothSim::new(&mesh, HERE, &soft);
    run(&mut sim, 144, &mut []);
    let long = -lowest(&sim);
    // Pulled out by its own weight, which is less the further down.
    let should = 1.0 + give(0.5) * 0.5;
    assert!((long / should - 1.0).abs() < 0.06, "{long} for {should}");
}

#[test]
fn what_a_cloth_lies_on_carries_it_along() {
    let slid = |friction: f64| {
        let mut sim = ClothSim::new(&grid(0.6, 8, 8), lifted(0.021), &settings());
        let mut tray = [Collider::new(&plane(4.0), HERE, 0.02, friction, 0.0)];
        run(&mut sim, 12, &mut tray);
        for f in 1..=24 {
            let by = DVec3::new(f64::from(f) * 0.02, 0.0, 0.0);
            tray[0].head_for(DAffine3::from_translation(by));
            run(&mut sim, 1, &mut tray);
        }
        sim.x.iter().map(|p| p.x).sum::<f64>() / sim.x.len() as f64
    };
    let (ice, glue) = (slid(0.0), slid(1.0));
    assert!(ice.abs() < 0.02, "slides under it: {ice}");
    assert!((glue - 0.48).abs() < 0.03, "takes it along: {glue}");
}

/// A ball that comes up at the cloth faster than its thickness a step.
#[test]
fn a_fast_collider_does_not_go_through_a_cloth() {
    let mesh = pinned(grid(2.0, 24, 24), |p| p.x.abs().max(p.y.abs()) > 0.99);
    let stretchy = SoftBody {
        stiffness: 0.3,
        ..settings()
    };
    let mut sim = ClothSim::new(&mesh, HERE, &stretchy);
    let ball = uv_sphere(0.3, 32, 16);
    let mut ball = [Collider::new(&ball, lifted(-1.0), 0.02, 0.3, 0.0)];
    for f in 1..=6 {
        ball[0].head_for(lifted(-1.0 + f64::from(f) * 0.2));
        run(&mut sim, 1, &mut ball);
    }
    let over = sim.x.iter().filter(|p| p.x.hypot(p.y) < 0.1);
    let low = over.map(|p| p.z).fold(f64::MAX, f64::min);
    assert!(low > 0.48, "lifted by its top at 0.5: {low}");
}

/// A skirt's waist goes with the body it is on, not with its object alone.
#[test]
fn pinned_vertices_go_where_the_shape_puts_them() {
    let mesh = pinned(grid(1.0, 10, 10), |p| p.y > 0.49);
    let mut sim = ClothSim::new(&mesh, HERE, &settings());
    let mut bent = mesh.clone();
    for p in bent.positions_mut() {
        p.z += 0.3 * p.x;
    }
    sim.begin(&bent, lifted(0.1));
    frame(&mut [(&mut sim, None)], &mut [], 1.0 / 24.0, (10, 3), G);
    for (p, to) in sim.positions().iter().zip(bent.positions()) {
        if to.y > 0.49 {
            let to = to.as_dvec3() + DVec3::Z * 0.1;
            assert!(p.distance(to) < 1e-9, "{p} for {to}");
        }
    }
}
