//! `.kbake`: a physics bake in a `.kreate` archive.
//!
//! So a baked scene opens baked: the rigid bodies' placements, the cloth and
//! soft bodies' vertices and the particles, frame by frame. Little-endian,
//! counted, and read defensively — a bake is a convenience, so one that is
//! damaged or from a newer build is skipped with the scene still opening,
//! and a bake makes it again.
//!
//! ```text
//! "KBAKE\0" u32 version  i32 start
//! u32 rigid   { u64 uid  u32 frames  frames × (3 f64 translation, 4 f64 rotation, 3 f64 scale) }
//! u32 soft    { u64 uid  u32 frames  u32 verts  frames × verts × 3 f32 }
//! u32 systems { u64 uid  u32 system  u32 frames  u32 points
//!               points = 0: frames × (u32 n  n × (6 f32  u32 id))
//!               else hair, so many points a strand:
//!               frames × (u32 n  f32 step
//!                         n × (3 f32 root  (points − 1) × 3 i16 on from the last, in steps)) }
//! u32 liquids { u64 uid  u32 frames  frames × (u32 verts  verts × 3 f32
//!                                              u32 faces  faces × (u32 n  n × u32)) }
//! u32 gases   { u64 uid  3 u32 cells  6 f32 box  u32 frames
//!               frames × (smoke, flame) }   each cells bytes, zeros run-length:
//!                                           0 then u16 how many
//! ```
//!
//! The liquids came in version 2 and the gases in 3; an older bake has none
//! and still reads. Particles' ids came in 4; an older bake's particles are
//! numbered by their place in the frame, which is wrong only for random
//! sizes and turns that bake predates. Hair packed small, and the `points`
//! that say so, came in 5: a bake without hair is still written as a 4.

use std::sync::Arc;

use kreate_math::{DQuat, DTransform, DVec3, Vec3};
use kreate_mesh::MeshData;
use kreate_scene::physics::{
    FluidTrack, GasFrame, GasTrack, Particle, ParticleTrack, PhysicsCache, RigidTrack, SoftTrack,
};
use kreate_scene::Uid;

const MAGIC: &[u8; 6] = b"KBAKE\0";
const VERSION: u32 = 5;

/// How many points each strand of a track has, if it is hair: strands one
/// after another, alike in every frame.
fn strand_points(t: &ParticleTrack) -> Option<usize> {
    let first = t.frames.first()?;
    let id = first.first()?.id;
    let points = first.iter().take_while(|p| p.id == id).count();
    let hair = |f: &[Particle]| {
        f.len() == first.len()
            && f.len().is_multiple_of(points)
            && (0..)
                .zip(f)
                .all(|(i, p)| p.id as usize == i / points && p.position.is_finite())
    };
    (points >= 2 && t.frames.iter().all(|f| hair(f))).then_some(points)
}

/// A frame of hair, each point as how far it is from the one before: a
/// quarter of the room, and no further off than a hair is thick.
fn write_strands(out: &mut Vec<u8>, frame: &[Particle], points: usize) {
    let most = frame
        .chunks_exact(points)
        .flat_map(|s| s.windows(2))
        .map(|w| (w[1].position - w[0].position).abs().max_element())
        .fold(0.0f32, f32::max);
    // A little over, for what the last point was rounded by.
    let step = (most / 32_000.0).max(1e-9);
    out.extend_from_slice(&((frame.len() / points) as u32).to_le_bytes());
    out.extend_from_slice(&step.to_le_bytes());
    for strand in frame.chunks_exact(points) {
        let mut at = strand[0].position;
        for v in at.to_array() {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for p in &strand[1..] {
            // From where the reader will have the last one, so that rounding
            // does not add up.
            let on = ((p.position - at) / step).round();
            let on = on.to_array().map(|v| v as i16);
            for v in on {
                out.extend_from_slice(&v.to_le_bytes());
            }
            at += Vec3::from_array(on.map(f32::from)) * step;
        }
    }
}

fn read_strands(r: &mut Reader<'_>, points: usize) -> Option<Vec<Particle>> {
    // A strand of one point goes nowhere, and is not written.
    if points < 2 {
        return None;
    }
    let strands = r.count((points - 1).checked_mul(6)?.checked_add(12)?)?;
    let step = r.f32()?;
    let mut out: Vec<Particle> = Vec::with_capacity(strands * points);
    for id in 0..strands as u32 {
        let mut at = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
        let first = out.len();
        for k in 0..points {
            if k > 0 {
                let on = [r.i16()?, r.i16()?, r.i16()?];
                at += Vec3::from_array(on.map(f32::from)) * step;
            }
            out.push(Particle {
                position: at,
                heading: Vec3::Z,
                id,
            });
        }
        let strand = &mut out[first..];
        for k in 0..points {
            let (a, b) = if k + 1 < points {
                (k, k + 1)
            } else {
                (k - 1, k)
            };
            let way = strand[b].position - strand[a].position;
            strand[k].heading = way.normalize_or_zero();
        }
    }
    Some(out)
}

pub fn write(cache: &PhysicsCache) -> Vec<u8> {
    let hair: Vec<Option<usize>> = cache.particles.iter().map(strand_points).collect();
    let version = if hair.iter().any(Option::is_some) {
        VERSION
    } else {
        4
    };
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&cache.start.to_le_bytes());
    let u32_ = |out: &mut Vec<u8>, v: usize| out.extend_from_slice(&(v as u32).to_le_bytes());
    u32_(&mut out, cache.rigid.len());
    for t in &cache.rigid {
        out.extend_from_slice(&t.object.raw().to_le_bytes());
        u32_(&mut out, t.frames.len());
        for f in &t.frames {
            let r = f.rotation;
            for v in [
                f.translation.x,
                f.translation.y,
                f.translation.z,
                r.x,
                r.y,
                r.z,
                r.w,
                f.scale.x,
                f.scale.y,
                f.scale.z,
            ] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    u32_(&mut out, cache.soft.len());
    for t in &cache.soft {
        out.extend_from_slice(&t.object.raw().to_le_bytes());
        u32_(&mut out, t.frames.len());
        u32_(&mut out, t.frames.first().map_or(0, |f| f.len()));
        for f in &t.frames {
            for p in f.iter() {
                for v in p.to_array() {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    u32_(&mut out, cache.particles.len());
    for (t, hair) in cache.particles.iter().zip(hair) {
        out.extend_from_slice(&t.object.raw().to_le_bytes());
        u32_(&mut out, t.system);
        u32_(&mut out, t.frames.len());
        if version >= 5 {
            u32_(&mut out, hair.unwrap_or(0));
        }
        for f in &t.frames {
            if let Some(points) = hair {
                write_strands(&mut out, f, points);
                continue;
            }
            u32_(&mut out, f.len());
            for p in f.iter() {
                for v in [p.position.to_array(), p.heading.to_array()].concat() {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.extend_from_slice(&p.id.to_le_bytes());
            }
        }
    }
    u32_(&mut out, cache.fluid.len());
    for t in &cache.fluid {
        out.extend_from_slice(&t.object.raw().to_le_bytes());
        u32_(&mut out, t.frames.len());
        for m in &t.frames {
            u32_(&mut out, m.num_verts() as usize);
            for p in m.positions() {
                for v in p.to_array() {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            u32_(&mut out, m.num_faces() as usize);
            for f in 0..m.num_faces() {
                let ring = m.face_verts(f);
                u32_(&mut out, ring.len());
                for v in ring {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    u32_(&mut out, cache.gas.len());
    for t in &cache.gas {
        out.extend_from_slice(&t.object.raw().to_le_bytes());
        for c in t.cells {
            u32_(&mut out, c);
        }
        for v in [t.bounds.min.to_array(), t.bounds.max.to_array()].concat() {
            out.extend_from_slice(&v.to_le_bytes());
        }
        u32_(&mut out, t.frames.len());
        for f in &t.frames {
            pack(&mut out, &f.smoke);
            pack(&mut out, &f.flame);
        }
    }
    out
}

/// Bytes with each run of zeros as a zero and how many, up to 65535: a
/// gas is mostly clear air.
fn pack(out: &mut Vec<u8>, bytes: &[u8]) {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != 0 {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let mut run = 0usize;
        while i < bytes.len() && bytes[i] == 0 && run < u16::MAX as usize {
            run += 1;
            i += 1;
        }
        out.push(0);
        out.extend_from_slice(&(run as u16).to_le_bytes());
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    /// What `unpack` may still produce, all told. Three bytes of a run
    /// unpack to 65 535 zeros, so a bake of a megabyte could otherwise ask
    /// for twenty gigabytes of grid.
    unpack_left: usize,
}

/// The most a bake's grids may unpack to, together: a 256³ grid's two
/// channels over a few hundred frames.
const MAX_UNPACKED: usize = 4 << 30;

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i16(&mut self) -> Option<i16> {
        Some(i16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    /// `count` bytes packed by [`pack`].
    fn unpack(&mut self, count: usize) -> Option<Vec<u8>> {
        self.unpack_left = self.unpack_left.checked_sub(count)?;
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            let b = self.take(1)?[0];
            if b != 0 {
                out.push(b);
                continue;
            }
            let run = u16::from_le_bytes(self.take(2)?.try_into().ok()?) as usize;
            if run == 0 || out.len() + run > count {
                return None;
            }
            out.resize(out.len() + run, 0);
        }
        Some(out)
    }

    /// A count, refused if what it counts could not fit in what is left.
    fn count(&mut self, each: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n.checked_mul(each.max(1))? <= self.bytes.len() - self.at).then_some(n)
    }
}

/// The bake in `bytes`, or `None` when it is not one this build can read.
pub fn read(bytes: &[u8]) -> Option<PhysicsCache> {
    let mut r = Reader {
        bytes,
        at: 0,
        unpack_left: MAX_UNPACKED,
    };
    if r.take(6)? != MAGIC {
        return None;
    }
    let version = r.u32()?;
    if !(1..=VERSION).contains(&version) {
        return None;
    }
    let start = r.i32()?;
    let mut cache = PhysicsCache {
        start,
        ..Default::default()
    };
    for _ in 0..r.count(12)? {
        let object = Uid::from_raw(r.u64()?);
        let n = r.count(80)?;
        let mut frames = Vec::with_capacity(n);
        for _ in 0..n {
            let t = DVec3::new(r.f64()?, r.f64()?, r.f64()?);
            let q = DQuat::from_xyzw(r.f64()?, r.f64()?, r.f64()?, r.f64()?);
            let s = DVec3::new(r.f64()?, r.f64()?, r.f64()?);
            frames.push(DTransform {
                translation: t,
                rotation: q,
                scale: s,
            });
        }
        cache.rigid.push(RigidTrack { object, frames });
    }
    for _ in 0..r.count(16)? {
        let object = Uid::from_raw(r.u64()?);
        let n = r.u32()? as usize;
        let verts = r.u32()? as usize;
        // `verts.max(1)`: a track of empty frames costs nothing on disk, so
        // without it any `n` passes and sizes the allocation below.
        if n.checked_mul(verts.max(1))?.checked_mul(12)? > bytes.len() - r.at {
            return None;
        }
        let mut frames = Vec::with_capacity(n);
        for _ in 0..n {
            let mut f = Vec::with_capacity(verts);
            for _ in 0..verts {
                f.push(Vec3::new(r.f32()?, r.f32()?, r.f32()?));
            }
            frames.push(Arc::<[Vec3]>::from(f));
        }
        cache.soft.push(SoftTrack { object, frames });
    }
    for _ in 0..r.count(16)? {
        let object = Uid::from_raw(r.u64()?);
        let system = r.u32()? as usize;
        let n = r.count(4)?;
        let points = if version >= 5 { r.u32()? as usize } else { 0 };
        let mut frames = Vec::with_capacity(n);
        for _ in 0..n {
            if points > 0 {
                frames.push(read_strands(&mut r, points)?.into());
                continue;
            }
            let count = r.count(if version >= 4 { 28 } else { 24 })?;
            let mut f = Vec::with_capacity(count);
            for k in 0..count {
                let position = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
                let heading = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
                let id = if version >= 4 { r.u32()? } else { k as u32 };
                f.push(Particle {
                    position,
                    heading,
                    id,
                });
            }
            frames.push(Arc::<[Particle]>::from(f));
        }
        cache.particles.push(ParticleTrack {
            object,
            system,
            frames,
        });
    }
    if version >= 2 {
        for _ in 0..r.count(12)? {
            let object = Uid::from_raw(r.u64()?);
            let n = r.count(8)?;
            let mut frames = Vec::with_capacity(n);
            for _ in 0..n {
                let verts = r.count(12)?;
                let mut positions = Vec::with_capacity(verts);
                for _ in 0..verts {
                    positions.push(Vec3::new(r.f32()?, r.f32()?, r.f32()?));
                }
                let faces = r.count(4)?;
                let mut rings = Vec::with_capacity(faces);
                for _ in 0..faces {
                    let len = r.count(4)?;
                    let mut ring = Vec::with_capacity(len);
                    for _ in 0..len {
                        let v = r.u32()?;
                        if v as usize >= verts {
                            return None;
                        }
                        ring.push(v);
                    }
                    if len < 3 {
                        return None;
                    }
                    rings.push(ring);
                }
                frames.push(Arc::new(MeshData::from_faces(positions, &rings)));
            }
            cache.fluid.push(FluidTrack { object, frames });
        }
    }
    if version >= 3 {
        for _ in 0..r.count(44)? {
            let object = Uid::from_raw(r.u64()?);
            let cells = [r.u32()? as usize, r.u32()? as usize, r.u32()? as usize];
            let count = cells
                .iter()
                .try_fold(1usize, |a, c| a.checked_mul(*c))
                .filter(|n| *n <= 1 << 24)?;
            let min = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
            let max = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
            let n = r.count(2)?;
            let mut frames = Vec::with_capacity(n);
            for _ in 0..n {
                let smoke = r.unpack(count)?;
                let flame = r.unpack(count)?;
                frames.push(GasFrame {
                    smoke: smoke.into(),
                    flame: flame.into(),
                });
            }
            cache.gas.push(GasTrack {
                object,
                cells,
                bounds: kreate_math::Aabb { min, max },
                frames,
            });
        }
    }
    Some(cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PhysicsCache {
        PhysicsCache {
            start: 7,
            rigid: vec![RigidTrack {
                object: Uid::from_raw(3),
                frames: vec![
                    DTransform::IDENTITY,
                    DTransform {
                        translation: DVec3::new(1.0, -2.0, 3.5),
                        rotation: DQuat::from_rotation_z(0.4),
                        scale: DVec3::splat(2.0),
                    },
                ],
            }],
            soft: vec![SoftTrack {
                object: Uid::from_raw(9),
                frames: vec![
                    Arc::from(vec![Vec3::X, Vec3::Y]),
                    Arc::from(vec![Vec3::Z, Vec3::ONE]),
                ],
            }],
            particles: vec![ParticleTrack {
                object: Uid::from_raw(9),
                system: 1,
                frames: vec![
                    Arc::from(Vec::<Particle>::new()),
                    Arc::from(vec![Particle {
                        position: Vec3::ONE,
                        heading: Vec3::Z,
                        id: 7,
                    }]),
                ],
            }],
            fluid: vec![FluidTrack {
                object: Uid::from_raw(4),
                frames: vec![
                    Arc::new(MeshData::from_faces(Vec::new(), &[])),
                    Arc::new(kreate_mesh::primitives::cube(1.0)),
                ],
            }],
            gas: vec![GasTrack {
                object: Uid::from_raw(5),
                cells: [3, 2, 2],
                bounds: kreate_math::Aabb {
                    min: Vec3::new(-1.0, 0.0, 0.5),
                    max: Vec3::new(2.0, 2.0, 2.5),
                },
                frames: vec![GasFrame {
                    smoke: vec![0, 0, 7, 255, 0, 0, 0, 0, 0, 1, 0, 0].into(),
                    flame: vec![0; 12].into(),
                }],
            }],
        }
    }

    #[test]
    fn a_bake_comes_back_as_it_went() {
        let cache = sample();
        let back = read(&write(&cache)).expect("read");
        assert_eq!(back.start, 7);
        assert_eq!(back.rigid, cache.rigid);
        assert_eq!(back.soft[0].object, cache.soft[0].object);
        assert_eq!(&*back.soft[0].frames[1], &*cache.soft[0].frames[1]);
        assert_eq!(back.particles[0].system, 1);
        assert_eq!(
            &*back.particles[0].frames[1],
            &*cache.particles[0].frames[1]
        );
        let (a, b) = (&back.fluid[0].frames[1], &cache.fluid[0].frames[1]);
        assert_eq!(back.fluid[0].object, Uid::from_raw(4));
        assert_eq!(back.fluid[0].frames[0].num_verts(), 0);
        assert_eq!(a.positions(), b.positions());
        assert_eq!(
            (0..a.num_faces())
                .map(|f| a.face_verts(f).to_vec())
                .collect::<Vec<_>>(),
            (0..b.num_faces())
                .map(|f| b.face_verts(f).to_vec())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn hair_comes_back_small_and_where_it_was() {
        let strand = |s: u32, frame: u32| {
            (0..20u32).map(move |k| {
                let far = k as f32 * 0.02;
                let at = |k: f32| {
                    let turn = k * 0.3 + s as f32 + frame as f32 * 0.1;
                    Vec3::new(s as f32 + turn.sin() * 0.01, turn.cos() * 0.01, 1.5 - far)
                };
                Particle {
                    position: at(k as f32),
                    heading: Vec3::Z,
                    id: s,
                }
            })
        };
        let frame = |f: u32| (0..50).flat_map(|s| strand(s, f)).collect::<Vec<_>>();
        let mut cache = sample();
        cache.particles.push(ParticleTrack {
            object: Uid::from_raw(11),
            system: 0,
            frames: (0..30).map(|f| frame(f).into()).collect(),
        });
        let bytes = write(&cache);
        let spare = write(&sample()).len();
        assert!(bytes.len() - spare < 30 * 50 * 20 * 7 + 1000);
        let back = read(&bytes).expect("read");
        // What is not hair is as it was.
        assert_eq!(
            &*back.particles[0].frames[1],
            &*cache.particles[0].frames[1]
        );
        for (a, b) in back.particles[1]
            .frames
            .iter()
            .zip(&cache.particles[1].frames)
        {
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b.iter()) {
                assert_eq!(a.id, b.id);
                assert!(a.position.distance(b.position) < 2e-6, "{a:?} {b:?}");
                assert!(a.heading.z < -0.8, "{a:?}");
            }
        }
        // Damaged, it is no bake, and nothing worse.
        for cut in (0..bytes.len()).step_by(997) {
            let _ = read(&bytes[..cut]);
        }
        let mut wild = bytes.clone();
        for at in (10..bytes.len()).step_by(613) {
            wild[at] ^= 0xFF;
            let _ = read(&wild);
        }
    }

    #[test]
    fn strands_of_no_length_are_no_bake() {
        // One strand, a step, and where it begins.
        let mut bytes = 1u32.to_le_bytes().to_vec();
        bytes.extend([0u8; 16 + 6]);
        let of = |points| {
            let mut r = Reader {
                bytes: &bytes,
                at: 0,
                unpack_left: MAX_UNPACKED,
            };
            read_strands(&mut r, points).map(|s| s.len())
        };
        assert_eq!([0, 1, 2, 3].map(of), [None, None, Some(2), None]);
    }

    #[test]
    fn a_gas_comes_back_byte_for_byte() {
        let back = read(&write(&sample())).expect("read");
        let (a, b) = (&back.gas[0], &sample().gas[0]);
        assert_eq!((a.object, a.cells, a.bounds), (b.object, b.cells, b.bounds));
        assert_eq!(&*a.frames[0].smoke, &*b.frames[0].smoke);
        assert_eq!(&*a.frames[0].flame, &*b.frames[0].flame);
        // A long clear stretch packs small.
        let mut out = Vec::new();
        pack(&mut out, &[0u8; 100_000]);
        assert_eq!(out.len(), 6);
    }

    #[test]
    fn a_bake_from_before_liquids_still_reads() {
        let mut bytes = write(&PhysicsCache {
            fluid: Vec::new(),
            gas: Vec::new(),
            ..sample()
        });
        // Version 1 ended where the liquids' count begins.
        bytes.truncate(bytes.len() - 8);
        bytes[6..10].copy_from_slice(&1u32.to_le_bytes());
        let back = read(&bytes).expect("a version 1 bake");
        assert_eq!(back.rigid, sample().rigid);
        assert!(back.fluid.is_empty());
    }

    #[test]
    fn a_damaged_bake_is_refused_not_trusted() {
        let bytes = write(&sample());
        for cut in [0, 5, 20, bytes.len() / 2, bytes.len() - 1] {
            assert!(read(&bytes[..cut]).is_none(), "cut at {cut}");
        }
        let mut wrong = bytes.clone();
        wrong[6] = 99;
        assert!(read(&wrong).is_none(), "another version");
        // A count far bigger than the file is not allocated for.
        let mut huge = bytes;
        huge[14..18].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&huge).is_none());
    }
}
