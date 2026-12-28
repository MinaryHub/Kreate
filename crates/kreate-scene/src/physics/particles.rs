//! Particles: points born on an emitter's surface, and the geometry they are
//! drawn as. Hair, which grows from one, is [`super::hair`].
//!
//! They scatter over the surface by area with a seeded sequence, so the same
//! settings make the same scatter every time: a bake repeats.
//!
//! Drawn as geometry laid onto the emitter's evaluated mesh, in its own
//! space: an instance object's mesh (or a small diamond) at every particle.

use kreate_math::{DAffine3, DVec3, Vec3};
use kreate_mesh::MeshData;

use super::collide::Collider;
use super::hair::Weather;
use super::{Particle, ParticleSettings, Rng};

/// An emitter's triangles, ready to be scattered over by area.
#[derive(Clone, Debug)]
pub struct Surface {
    tris: Vec<[Vec3; 3]>,
    /// Running total of the triangles' areas, for picking one by area.
    cumulative: Vec<f64>,
}

impl Surface {
    pub fn of(mesh: &MeshData) -> Self {
        let tri = mesh.triangulate();
        let (idx, _) = tri.indices.as_chunks::<3>();
        let p = mesh.positions();
        let mut tris = Vec::with_capacity(idx.len());
        let mut cumulative = Vec::with_capacity(idx.len());
        let mut total = 0.0;
        for t in idx {
            let [a, b, c] = t.map(|i| p[i as usize]);
            total += 0.5 * (b - a).cross(c - a).length() as f64;
            tris.push([a, b, c]);
            cumulative.push(total);
        }
        Self { tris, cumulative }
    }

    pub fn is_empty(&self) -> bool {
        self.cumulative.last().is_none_or(|t| *t <= 0.0)
    }

    /// A point on the surface, by area, and the normal there.
    pub fn sample(&self, rng: &mut Rng) -> (DVec3, DVec3) {
        let total = *self.cumulative.last().unwrap_or(&0.0);
        let pick = rng.unit() * total;
        let i = self
            .cumulative
            .partition_point(|c| *c < pick)
            .min(self.tris.len().saturating_sub(1));
        let Some([a, b, c]) = self.tris.get(i).copied() else {
            return (DVec3::ZERO, DVec3::Z);
        };
        let (mut u, mut v) = (rng.unit(), rng.unit());
        if u + v > 1.0 {
            (u, v) = (1.0 - u, 1.0 - v);
        }
        let (a, b, c) = (a.as_dvec3(), b.as_dvec3(), c.as_dvec3());
        let p = a + (b - a) * u + (c - a) * v;
        let n = (b - a).cross(c - a).normalize_or(DVec3::Z);
        (p, n)
    }
}

/// A particle while it is alive.
#[derive(Clone, Copy, Debug)]
struct Live {
    /// Its order of birth: see [`Particle::id`].
    id: u32,
    birth: f64,
    x: DVec3,
    v: DVec3,
}

/// One emitter's particles being simulated.
#[derive(Clone, Debug)]
pub struct ParticleSim {
    settings: ParticleSettings,
    surface: Surface,
    rng: Rng,
    /// Each particle's birth frame, in order.
    births: Vec<f64>,
    next: usize,
    live: Vec<Live>,
}

impl ParticleSim {
    pub fn new(mesh: &MeshData, settings: &ParticleSettings) -> Self {
        let count = settings.count as usize;
        let (start, end) = (
            settings.frame_start as f64,
            settings.frame_end.max(settings.frame_start) as f64,
        );
        let births = (0..count)
            .map(|i| start + (end - start) * i as f64 / count.max(1) as f64)
            .collect();
        Self {
            settings: settings.clone(),
            surface: Surface::of(mesh),
            rng: Rng::new(settings.seed as u64 + 1),
            births,
            next: 0,
            live: Vec::new(),
        }
    }

    /// From frame `frame - 1` to `frame`, `dt` seconds, the emitter placed by
    /// `world`.
    pub fn advance(
        &mut self,
        frame: f64,
        dt: f64,
        substeps: u32,
        sky: &Weather,
        world: DAffine3,
        colliders: &[&Collider],
    ) {
        if !self.surface.is_empty() {
            let turn = world.matrix3;
            while self.next < self.births.len() && self.births[self.next] <= frame {
                let (p, n) = self.surface.sample(&mut self.rng);
                let n = (turn * n).normalize_or(DVec3::Z);
                let v = n * self.settings.normal_speed
                    + self.rng.direction() * self.settings.random_speed;
                self.live.push(Live {
                    id: self.next as u32,
                    birth: self.births[self.next],
                    x: world.transform_point3(p),
                    v,
                });
                self.next += 1;
            }
        }
        let lifetime = self.settings.lifetime.max(0.0);
        self.live.retain(|p| frame - p.birth <= lifetime);
        let n = substeps.max(1);
        let h = dt / n as f64;
        let pull = sky.gravity * self.settings.gravity;
        let keep = (1.0 - self.settings.drag.clamp(0.0, 1.0)).powf(h);
        for k in 0..n {
            let time = (frame - 1.0) * dt + h * k as f64;
            for p in self.live.iter_mut() {
                // What the air takes of its speed is of how fast it goes
                // through the air.
                let air = sky.air(p.x, time);
                p.v = air + (p.v + pull * h - air) * keep;
                let to = p.x + p.v * h;
                let mut at = to;
                for c in colliders {
                    if let Some(hit) = c.resolve(p.x.as_vec3(), at.as_vec3()) {
                        at = hit.point.as_dvec3();
                        let normal = hit.normal.as_dvec3();
                        let vn = p.v.dot(normal);
                        if vn < 0.0 {
                            let along = p.v - normal * vn;
                            p.v = along * (1.0 - c.friction as f64)
                                - normal * (vn * c.bounciness as f64);
                        }
                    }
                }
                p.x = at;
            }
        }
    }

    /// The particles alive, in the emitter's own space.
    pub fn snapshot(&self, world: DAffine3) -> Vec<Particle> {
        let back = world.inverse();
        self.live
            .iter()
            .map(|p| Particle {
                position: back.transform_point3(p.x).as_vec3(),
                heading: (back.matrix3 * p.v).normalize_or_zero().as_vec3(),
                id: p.id,
            })
            .collect()
    }
}

/// A small diamond: what a particle is without an instance object.
fn diamond(r: f32) -> (Vec<Vec3>, Vec<Vec<u32>>) {
    let p = vec![
        Vec3::X * r,
        -Vec3::X * r,
        Vec3::Y * r,
        -Vec3::Y * r,
        Vec3::Z * r,
        -Vec3::Z * r,
    ];
    let f = vec![
        vec![0, 2, 4],
        vec![2, 1, 4],
        vec![1, 3, 4],
        vec![3, 0, 4],
        vec![2, 0, 5],
        vec![1, 2, 5],
        vec![3, 1, 5],
        vec![0, 3, 5],
    ];
    (p, f)
}

/// One particle's own size and turn: `settings.size` varied by
/// `random_size`, turned by `random_rotation`.
///
/// Drawn from the system's seed and the particle's [`Particle::id`] alone, so
/// a particle is the same size and faces the same way at every frame, and a
/// bake made again draws the same.
pub fn variation(settings: &ParticleSettings, id: u32) -> (f64, kreate_math::glam::DQuat) {
    let mut rng = Rng::new((((settings.seed as u64) << 32) | id as u64) ^ 0x5EED_0F5A_1E00);
    let shrink = settings.random_size.clamp(0.0, 1.0) * rng.unit();
    let axis = rng.direction();
    let angle = settings.random_rotation.clamp(0.0, 1.0) * rng.unit() * std::f64::consts::TAU;
    (
        settings.size * (1.0 - shrink),
        kreate_math::glam::DQuat::from_axis_angle(axis, angle),
    )
}

/// A copy of `instance` — or a diamond — at every particle, each sized and
/// turned by its [`variation`].
///
/// A copy carries what the instance carries — its UVs, its normals, and the
/// slot numbers of its faces as the instance numbers them — so a textured
/// instance arrives textured. The emitter turns those slot numbers into its
/// own (see `Document::particle_slot_bases`).
pub fn particle_mesh(
    particles: &[Particle],
    settings: &ParticleSettings,
    instance: Option<&MeshData>,
) -> MeshData {
    if let Some(m) = instance {
        return instance_copies(particles, settings, m);
    }
    let (shape, faces) = diamond(1.0);
    let mut positions = Vec::with_capacity(particles.len() * shape.len());
    let mut all = Vec::with_capacity(particles.len() * faces.len());
    for p in particles {
        let base = positions.len() as u32;
        let (size, turn) = variation(settings, p.id);
        let turn = turn.as_quat();
        positions.extend(shape.iter().map(|s| p.position + turn * (*s * size as f32)));
        all.extend(
            faces
                .iter()
                .map(|f| f.iter().map(|i| i + base).collect::<Vec<u32>>()),
        );
    }
    MeshData::from_faces(positions, &all)
}

/// `m`, sized, at every particle, with its layers.
fn instance_copies(particles: &[Particle], settings: &ParticleSettings, m: &MeshData) -> MeshData {
    use kreate_mesh::attribute::{names, AttrData, Domain};
    use kreate_mesh::edit::join::{join, Part};
    if particles.is_empty() || m.num_faces() == 0 {
        return MeshData::from_faces(Vec::new(), &[]);
    }
    let parts: Vec<Part<'_>> = particles
        .iter()
        .map(|p| {
            let (size, turn) = variation(settings, p.id);
            Part {
                mesh: m,
                transform: DAffine3::from_scale_rotation_translation(
                    DVec3::splat(size),
                    turn,
                    p.position.as_dvec3(),
                ),
            }
        })
        .collect();
    let mut out = join(&parts).0;
    // The join numbers each copy's slots after the last copy's, as it would
    // for different meshes; these are one mesh's slots, again and again.
    let own: Vec<i32> = m
        .attributes()
        .get_i32(names::MATERIAL_INDEX)
        .map(|v| v.to_vec())
        .unwrap_or_else(|| vec![0; m.num_faces() as usize]);
    let all: Vec<i32> = (0..out.num_faces() as usize)
        .map(|f| own[f % own.len()])
        .collect();
    out.attributes_mut().insert(
        names::MATERIAL_INDEX,
        Domain::Face,
        AttrData::I32(std::sync::Arc::new(all)),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::super::ParticleKind;
    use super::*;

    const G: Weather = Weather {
        gravity: DVec3::new(0.0, 0.0, -9.81),
        wind: DVec3::ZERO,
        gusts: 0.0,
    };

    fn sized(size: f64) -> ParticleSettings {
        ParticleSettings {
            size,
            ..ParticleSettings::new("P", ParticleKind::Emitter)
        }
    }

    /// The edge lengths of each cube copy, and the direction of its first edge.
    fn copies(m: &MeshData, verts: usize) -> Vec<(f32, Vec3)> {
        m.positions()
            .chunks(verts)
            .map(|c| {
                let edge = c[1] - c[0];
                (edge.length(), edge.normalize())
            })
            .collect()
    }

    #[test]
    fn particles_vary_in_size_and_turn_and_each_keeps_its_own() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let verts = cube.num_verts() as usize;
        let edge = (cube.positions()[1] - cube.positions()[0]).length();
        let ps: Vec<Particle> = (0..40)
            .map(|i| Particle {
                position: Vec3::X * i as f32 * 4.0,
                heading: Vec3::Z,
                id: i,
            })
            .collect();
        let plain = copies(&particle_mesh(&ps, &sized(0.5), Some(&cube)), verts);
        for (len, dir) in &plain {
            assert!((len - edge * 0.5).abs() < 1e-5, "no variation asked: {len}");
            assert!(dir.dot(plain[0].1) > 0.9999, "nor any turn");
        }
        let mut s = sized(0.5);
        (s.random_size, s.random_rotation) = (0.8, 1.0);
        let varied = copies(&particle_mesh(&ps, &s, Some(&cube)), verts);
        let lens: Vec<f32> = varied.iter().map(|c| c.0).collect();
        let (lo, hi) = lens
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), l| (a.min(*l), b.max(*l)));
        assert!(hi <= edge * 0.5 + 1e-5, "never larger than the size: {hi}");
        assert!(lo >= edge * 0.5 * 0.2 - 1e-5, "never under 1 − 0.8: {lo}");
        assert!(hi - lo > edge * 0.5 * 0.4, "and they do differ: {lo}..{hi}");
        let turned = varied.iter().filter(|c| c.1.dot(plain[0].1) < 0.9).count();
        assert!(turned > 20, "most face elsewhere: {turned} of 40");
        // A particle's own, wherever it is in the list: the dead leave the
        // front, and a survivor must not take on the look of another.
        let later = copies(&particle_mesh(&ps[7..], &s, Some(&cube)), verts);
        for (k, c) in later.iter().enumerate() {
            let was = varied[k + 7];
            assert!((c.0 - was.0).abs() < 1e-5 && c.1.dot(was.1) > 0.9999);
        }
        // And another seed, another scatter.
        s.seed = 1;
        let other = copies(&particle_mesh(&ps, &s, Some(&cube)), verts);
        assert!(other
            .iter()
            .zip(&varied)
            .any(|(a, b)| (a.0 - b.0).abs() > 1e-3));
    }

    #[test]
    fn particles_are_born_over_the_range_and_die_at_their_lifetime() {
        let plane = kreate_mesh::primitives::plane(2.0);
        let mut s = ParticleSettings::new("P", ParticleKind::Emitter);
        (s.count, s.frame_start, s.frame_end, s.lifetime) = (100, 1, 10, 5.0);
        let mut sim = ParticleSim::new(&plane, &s);
        sim.advance(1.0, 1.0 / 24.0, 4, &G, DAffine3::IDENTITY, &[]);
        assert!(
            !sim.live.is_empty() && sim.live.len() <= 11,
            "a tenth at the first frame: {}",
            sim.live.len()
        );
        for f in 2..=10 {
            sim.advance(f as f64, 1.0 / 24.0, 4, &G, DAffine3::IDENTITY, &[]);
        }
        // Born up to frame 10, each living 5 frames: those of frames 5–10.
        assert!(
            sim.live.len() < 70 && sim.live.len() > 40,
            "{}",
            sim.live.len()
        );
        assert_eq!(sim.next, 100, "all born");
        for f in 11..=20 {
            sim.advance(f as f64, 1.0 / 24.0, 4, &G, DAffine3::IDENTITY, &[]);
        }
        assert!(sim.live.is_empty());
    }

    #[test]
    fn particles_shot_up_fall_back_and_bounce_off_a_floor() {
        let emitter = kreate_mesh::primitives::plane(0.2);
        let mut s = ParticleSettings::new("P", ParticleKind::Emitter);
        (s.count, s.frame_start, s.frame_end, s.lifetime) = (20, 1, 1, 500.0);
        (s.normal_speed, s.random_speed) = (3.0, 0.0);
        let lift = DAffine3::from_translation(DVec3::new(0.0, 0.0, 1.0));
        let floor = Collider::new(
            &kreate_mesh::primitives::plane(20.0),
            DAffine3::IDENTITY,
            0.01,
            0.0,
            0.5,
        );
        let mut sim = ParticleSim::new(&emitter, &s);
        let mut highest: f64 = 0.0;
        for f in 1..=96 {
            sim.advance(f as f64, 1.0 / 24.0, 4, &G, lift, &[&floor]);
            highest = highest.max(sim.live[0].x.z);
            for p in &sim.live {
                assert!(p.x.z > -1e-3, "never below the floor: {}", p.x.z);
            }
        }
        assert!(highest > 1.3, "went up: {highest}");
        assert!(sim.live.iter().all(|p| p.x.z < 0.5), "came down");
    }

    #[test]
    fn the_wind_takes_along_what_the_air_slows() {
        let emitter = kreate_mesh::primitives::plane(0.2);
        let windy = Weather {
            wind: DVec3::X * 4.0,
            ..G
        };
        let gone = |drag: f64| {
            let mut s = ParticleSettings::new("P", ParticleKind::Emitter);
            (s.count, s.frame_end, s.drag, s.gravity) = (10, 1, drag, 0.0);
            let mut sim = ParticleSim::new(&emitter, &s);
            for f in 1..=48 {
                sim.advance(f as f64, 1.0 / 24.0, 4, &windy, DAffine3::IDENTITY, &[]);
            }
            sim.live.iter().map(|p| p.x.x).sum::<f64>() / 10.0
        };
        assert!(gone(0.0).abs() < 0.5, "nothing slows it: {}", gone(0.0));
        assert!(gone(0.9) > 4.0, "carried: {}", gone(0.9));
    }

    #[test]
    fn a_particle_is_drawn_as_its_instance() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let ps = [
            Particle {
                position: Vec3::ZERO,
                heading: Vec3::Z,
                id: 0,
            },
            Particle {
                position: Vec3::X * 5.0,
                heading: Vec3::Z,
                id: 1,
            },
        ];
        let m = particle_mesh(&ps, &sized(0.5), Some(&cube));
        assert_eq!(m.num_verts(), 16);
        assert_eq!(m.num_faces(), 12);
        let far = m.positions()[8..]
            .iter()
            .map(|p| p.x)
            .fold(f32::MIN, f32::max);
        assert!((far - 5.5).abs() < 1e-5, "half-size cube at x = 5: {far}");
        assert_eq!(
            particle_mesh(&ps, &sized(0.1), None).num_faces(),
            16,
            "diamonds"
        );
    }

    #[test]
    fn an_instance_copy_keeps_its_uvs_and_its_own_slot_numbers() {
        use kreate_mesh::attribute::{names, AttrData, Domain};
        let mut cube = kreate_mesh::primitives::cube(2.0);
        let faces = cube.num_faces() as usize;
        let slots: Vec<i32> = (0..faces as i32).map(|f| f % 2).collect();
        cube.attributes_mut().insert(
            names::MATERIAL_INDEX,
            Domain::Face,
            AttrData::I32(std::sync::Arc::new(slots.clone())),
        );
        let uv = cube
            .attributes()
            .get(names::UV)
            .expect("a cube has UVs")
            .clone();
        let ps: Vec<Particle> = (0..3)
            .map(|i| Particle {
                position: Vec3::X * i as f32 * 4.0,
                heading: Vec3::Z,
                id: i,
            })
            .collect();
        let m = particle_mesh(&ps, &sized(0.5), Some(&cube));
        let got = m
            .attributes()
            .get(names::UV)
            .expect("the copies lost their UVs");
        assert_eq!(got.domain, uv.domain);
        let (AttrData::F32x2(a), AttrData::F32x2(b)) = (&uv.data, &got.data) else {
            panic!("UVs are two floats");
        };
        assert_eq!(b.len(), a.len() * 3);
        for (k, v) in b.iter().enumerate() {
            assert_eq!(
                *v,
                a[k % a.len()],
                "copy {} corner {}",
                k / a.len(),
                k % a.len()
            );
        }
        let got = m.attributes().get_i32(names::MATERIAL_INDEX).unwrap();
        assert_eq!(got.len(), faces * 3);
        for (f, s) in got.iter().enumerate() {
            assert_eq!(*s, slots[f % faces], "the instance's numbering, every copy");
        }
    }
}
