use super::*;
use kreate_math::{DAffine3, DVec3};
use kreate_mesh::attribute::{AttrData, Domain};
use kreate_mesh::primitives::{grid, plane, uv_sphere};
use kreate_mesh::MeshData;
use kreate_render::{Gpu, GpuOptions};
use kreate_scene::physics::cloth::frame;
use kreate_scene::physics::{SoftBody, SoftKind};

const G: DVec3 = DVec3::new(0.0, 0.0, -9.81);

/// Whatever the machine has, a processor that plays the card included.
fn card() -> Option<Card> {
    let opts = GpuOptions::default();
    let gpu = pollster::block_on(Gpu::start(&opts, |_| Ok(None))).ok()?.0;
    let engine = ClothEngine::on(gpu).map(Arc::new);
    engine.is_some().then(|| Card {
        engine: OnceLock::from(engine),
        fewest: 0,
    })
}

/// `mesh` with those of its vertices that `held` says pinned.
fn pinned(mut mesh: MeshData, held: impl Fn(Vec3) -> bool) -> MeshData {
    let weights = mesh.positions().iter();
    let weights: Vec<f32> = weights.map(|p| f32::from(u8::from(held(*p)))).collect();
    mesh.attributes_mut().insert(
        &kreate_scene::skin::weight_layer("Pin"),
        Domain::Point,
        AttrData::F32(Arc::new(weights)),
    );
    mesh
}

/// How many times it goes through itself: its edges, through its faces.
fn crossings(cloth: &ClothSim) -> usize {
    let (at, _) = cloth.state();
    let x: Vec<Vec3> = at.iter().map(|p| p.as_vec3()).collect();
    let tris = &cloth.weave().tris;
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
                let [u, v, w] = f.map(|i| at[i as usize]);
                let s = side(p, q, u, v);
                let through = s == side(p, q, v, w) && s == side(p, q, w, u);
                count += usize::from(through && side(u, v, w, p) != side(u, v, w, q));
            }
        }
    }
    count
}

fn at(x: f64, y: f64, z: f64) -> DAffine3 {
    DAffine3::from_translation(DVec3::new(x, y, z))
}

fn settings() -> SoftBody {
    SoftBody {
        pin_group: Some("Pin".into()),
        ..SoftBody::new(SoftKind::Cloth)
    }
}

/// The same cloth here and on the card.
fn both(card: &Card, mesh: &MeshData, world: DAffine3, settings: &SoftBody) -> [ClothSim; 2] {
    let here = ClothSim::new(mesh, world, settings);
    let mut there = here.clone();
    there.hand_to(card);
    assert!(there.is_away(), "the card did not take it");
    [here, there]
}

/// How far apart the two are at the most, and on average.
fn apart([a, b]: &[ClothSim; 2]) -> (f64, f64) {
    let far = a.positions().into_iter().zip(b.positions());
    let far: Vec<f64> = far.map(|(a, b)| a.distance(b)).collect();
    let most = far.iter().copied().fold(0.0, f64::max);
    (most, far.iter().sum::<f64>() / far.len() as f64)
}

/// How much longer than at rest its edges are on average.
fn stretch(cloth: &ClothSim) -> f64 {
    let (x, _) = cloth.state();
    let threads = cloth.weave().threads.iter().filter(|t| t.push > 0.0);
    let long = threads.map(|t| {
        let [a, b] = t.ends.map(|i| x[i as usize]);
        (a.distance(b) / t.length - 1.0).max(0.0)
    });
    let long: Vec<f64> = long.collect();
    long.iter().sum::<f64>() / long.len() as f64
}

#[test]
fn a_cloth_hangs_from_the_card_as_it_does_from_here() {
    let Some(card) = card() else { return };
    let mesh = pinned(grid(2.0, 30, 30), |p| p.y > 0.99);
    let mut two = both(&card, &mesh, at(0.0, 0.0, 3.0), &settings());
    for k in 1..=24 {
        // The pins sweep to one side.
        let world = at(f64::from(k) * 0.02, 0.0, 3.0);
        for cloth in &mut two {
            cloth.begin(&mesh, world);
            frame(&mut [(cloth, None)], &mut [], 1.0 / 24.0, (10, 3), G);
        }
        if k == 1 {
            let (most, _) = apart(&two);
            assert!(most < 1e-3, "after a frame {most}");
        }
    }
    assert!(two[1].is_away(), "the card gave it back");
    let (most, mean) = apart(&two);
    assert!(mean < 0.01 && most < 0.05, "{mean} {most}");
    let [a, b] = two.each_ref().map(stretch);
    assert!((a - b).abs() < 5e-4, "{a} {b}");
}

#[test]
fn a_cloth_on_the_card_lies_on_what_is_under_it() {
    let Some(card) = card() else { return };
    let mesh = grid(2.0, 40, 40);
    let mut two = both(&card, &mesh, at(0.0, 0.0, 1.2), &settings());
    for cloth in &mut two {
        let ball = uv_sphere(0.5, 32, 16);
        let mut colliders = [
            Collider::new(&ball, at(0.0, 0.0, 0.5), 0.02, 0.5, 0.0),
            Collider::new(&plane(8.0), DAffine3::IDENTITY, 0.02, 0.5, 0.0),
        ];
        for k in 0..60 {
            cloth.begin(&mesh, at(0.0, 0.0, 1.2));
            // The ball stands, and then rolls off with the cloth on it.
            let by = f64::from((k - 40).max(0)) * 0.01;
            colliders[0].head_for(at(by, 0.0, 0.5));
            colliders[1].head_for(DAffine3::IDENTITY);
            frame(&mut [(cloth, None)], &mut colliders, 1.0 / 24.0, (10, 3), G);
            let ball = DVec3::new(by, 0.0, 0.5);
            for p in cloth.positions() {
                assert!(p.z > 0.0 && p.distance(ball) > 0.49, "frame {k}: {p}");
            }
        }
    }
    assert!(two[1].is_away(), "the card gave it back");
    let (most, mean) = apart(&two);
    assert!(mean < 0.03, "{mean} {most}");
    let [a, b] = two.each_ref().map(stretch);
    assert!((a - b).abs() < 2e-3, "{a} {b}");
}

/// A cloth dropped on a small ball and the floor, where it comes to lie on
/// itself.
fn heap(cloth: &mut ClothSim, mesh: &MeshData, frames: usize) {
    let ball = uv_sphere(0.3, 24, 12);
    let mut colliders = [
        Collider::new(&ball, at(0.0, 0.0, 0.5), 0.02, 0.5, 0.0),
        Collider::new(&plane(8.0), DAffine3::IDENTITY, 0.02, 0.5, 0.0),
    ];
    for _ in 0..frames {
        cloth.begin(mesh, at(0.0, 0.0, 0.9));
        colliders[0].head_for(at(0.0, 0.0, 0.5));
        colliders[1].head_for(DAffine3::IDENTITY);
        frame(&mut [(cloth, None)], &mut colliders, 1.0 / 24.0, (10, 3), G);
    }
}

#[test]
fn a_cloth_on_the_card_does_not_go_through_itself() {
    let Some(card) = card() else { return };
    let mesh = grid(1.6, 50, 50);
    let layered = SoftBody {
        self_collision: true,
        self_distance: 0.02,
        ..settings()
    };
    let through = [&layered, &settings()].map(|settings| {
        let [_, mut cloth] = both(&card, &mesh, at(0.0, 0.0, 0.9), settings);
        heap(&mut cloth, &mesh, 40);
        assert!(cloth.is_away(), "the card gave it back");
        assert!(stretch(&cloth) < 0.01, "{}", stretch(&cloth));
        crossings(&cloth)
    });
    let [with, without] = through;
    assert!(without > 200 && with * 8 < without, "{with} {without}");
}

#[test]
fn a_bake_on_the_card_comes_to_the_same_twice() {
    let Some(card) = card() else { return };
    let mesh = grid(1.6, 40, 40);
    let settings = SoftBody {
        self_collision: true,
        self_distance: 0.02,
        ..settings()
    };
    let one = ClothSim::new(&mesh, at(0.0, 0.0, 0.9), &settings);
    let [a, b] = [(); 2].map(|()| {
        let mut cloth = one.clone();
        cloth.hand_to(&card);
        heap(&mut cloth, &mesh, 25);
        cloth.positions()
    });
    assert_eq!(a, b);
}

#[test]
fn a_cloth_goes_on_here_when_the_card_cannot() {
    let Some(card) = card() else { return };
    let mesh = grid(1.0, 10, 10);
    let [_, mut cloth] = both(&card, &mesh, at(0.0, 0.0, 5.0), &settings());
    let fall = |cloth: &mut ClothSim, steps| {
        cloth.begin(&mesh, at(0.0, 0.0, 5.0));
        frame(&mut [(cloth, None)], &mut [], 1.0 / 24.0, steps, G);
        cloth.positions()[0].z
    };
    let first = fall(&mut cloth, (10, 3));
    assert!(cloth.is_away());
    // So fine that a vertex would fall by less than `f32` counts.
    let second = fall(&mut cloth, (100, 25));
    assert!(!cloth.is_away());
    let by = 5.0 - first;
    assert!(
        by > 0.005 && (first - second) > by * 2.0,
        "{first} {second}"
    );
}

#[test]
fn what_is_stiff_or_has_a_shape_is_so_on_the_card() {
    let Some(card) = card() else { return };
    // A strip of leather held at one end, and half a pipe of it on its back.
    let strip = pinned(grid(1.0, 40, 40), |p| p.x < -0.4);
    let mut pipe = grid(1.0, 40, 40);
    for p in pipe.positions_mut() {
        let turn = std::f32::consts::PI * p.x;
        (p.x, p.z) = (turn.sin() * 0.3, -turn.cos() * 0.3);
    }
    for (mesh, height) in [(strip, 2.0), (pipe, 0.33)] {
        let settings = SoftBody {
            bending: 0.6,
            ..settings()
        };
        let mut two = both(&card, &mesh, at(0.0, 0.0, height), &settings);
        let weave = two[0].weave();
        assert!(!weave.ribs.is_empty() || !weave.creases.is_empty());
        for cloth in &mut two {
            let mut floor = [Collider::new(
                &plane(8.0),
                DAffine3::IDENTITY,
                0.02,
                0.5,
                0.0,
            )];
            for _ in 0..30 {
                cloth.begin(&mesh, at(0.0, 0.0, height));
                floor[0].head_for(DAffine3::IDENTITY);
                frame(&mut [(cloth, None)], &mut floor, 1.0 / 24.0, (10, 3), G);
            }
        }
        assert!(two[1].is_away(), "the card gave it back");
        let (most, mean) = apart(&two);
        assert!(mean < 0.01, "{mean} {most}");
    }
}
