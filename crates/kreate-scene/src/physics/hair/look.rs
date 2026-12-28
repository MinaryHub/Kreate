//! Hair as it is drawn: many strands from few, and each a thin round thing.
//!
//! Between the strands that are worked out grow others, each going as the
//! ones nearest its root go. They are found their places once ([`Coat`]);
//! from one frame to the next only where the points are changes, which is
//! all that has to be worked out again and all a renderer has to be sent.

use std::sync::Arc;

use kreate_math::{Vec2, Vec3};
use kreate_mesh::attribute::{names, AttrData, Domain};
use kreate_mesh::MeshData;
use rayon::prelude::*;

use super::ground::{self, Ground, Root};
use super::{hung, standing, strand, Hang};
use crate::physics::{Particle, ParticleSettings, Rng};

/// A strand's cross-section: three sides, shaded as one that is round.
const SIDES: usize = 3;

/// How much of its width a strand has left at its tip.
const TIP: f32 = 0.2;

/// How many worked-out strands one that is filled in goes by.
const GUIDES: usize = 3;

/// The most hair that is drawn, in points: what a bad number asks for must
/// not fill the memory.
const MOST_POINTS: usize = if cfg!(test) { 1_000_000 } else { 40_000_000 };

/// One strand as it is drawn.
#[derive(Clone, Copy, Debug)]
struct Hair {
    root: Root,
    /// The worked-out strands it goes by, nearest first, and how much it
    /// goes by each. One that is worked out itself goes by itself.
    by: [(u32, f32); GUIDES],
    filled: bool,
    /// How much of the whole length it has.
    long: f32,
    /// Which one it is: what its curl and its ruffles are drawn from.
    id: u32,
}

/// A hair system ready to be drawn: where every strand grows and what it
/// goes by.
#[derive(Clone, Debug)]
pub struct Coat {
    ground: Ground,
    roots: Vec<Root>,
    hairs: Vec<Hair>,
    settings: ParticleSettings,
    /// How many pieces a worked-out strand has, and how many are drawn.
    pieces: usize,
    steps: usize,
    /// Its faces, its shading and its layers, without its places.
    shape: MeshData,
    /// What it hangs by and how, where it moves and is not baked: see
    /// [`hung`].
    hangs: Option<(Hang, Arc<[Vec3]>)>,
}

/// Whether the two hang alike, whatever they are made to look like.
fn hang_alike(a: &ParticleSettings, b: &ParticleSettings) -> bool {
    let bare = |s: &ParticleSettings| ParticleSettings {
        hair_curl: 0.0,
        hair_curls: 0.0,
        hair_frizz: 0.0,
        hair_level: 0.0,
        hair_random: 0.0,
        hair_slot: 0,
        show_emitter: true,
        ..s.clone()
    };
    bare(a) == bare(b)
}

impl Coat {
    /// The hair `settings` grows on `mesh`, the emitter as nothing has bent
    /// it. `baked` is a frame of what the simulation made of it, if it was
    /// simulated: it may have been with other settings. If it was not, and it
    /// is to move, it hangs by `hang`; `before` is what stood here before, on
    /// the same emitter, and may hang alike.
    pub fn new(
        mesh: &MeshData,
        settings: &ParticleSettings,
        baked: Option<&[Particle]>,
        hang: &Hang,
        before: Option<&Coat>,
    ) -> Self {
        let ground = Ground::new(mesh, settings);
        let moves = settings.hair_dynamic && settings.hair_settle > 0;
        let hangs = (baked.is_none() && moves).then(|| {
            let kept = before
                .filter(|b| hang_alike(&b.settings, settings))
                .and_then(|b| b.hangs.clone())
                .filter(|(by, _)| by.alike(hang));
            kept.unwrap_or_else(|| (*hang, hung(mesh, &ground, settings, hang).into()))
        });
        let uv = ground::uvs(mesh);
        let mut pieces = ground::pieces(settings);
        let seed = u64::from(settings.seed) + 1;
        let mut roots = ground.roots(settings.count, seed, false);
        // Hair that was baked with other settings is drawn as it was baked,
        // and nothing is known of what it grows on.
        let mut known = true;
        if let Some(baked) = baked {
            let first = baked.first().map_or(0, |p| p.id);
            let per = baked.iter().take_while(|p| p.id == first).count();
            let strands = baked.len().checked_div(per).unwrap_or(0);
            if per < 2 {
                roots.clear();
            } else if per != pieces + 1 || strands != roots.len() {
                known = false;
                pieces = per - 1;
                roots = vec![Root::default(); strands];
            }
        }
        let bent = baked.is_some()
            || hangs.is_some()
            || settings.hair_comb != [0.0; 3]
            || settings.hair_part != 0.0;
        let steps = steps(settings, pieces, bent);
        let room = MOST_POINTS / ((steps + 1) * SIDES);
        let mut hairs: Vec<Hair> = (0..roots.len().min(room) as u32)
            .map(|i| Hair {
                root: roots[i as usize],
                by: [(i, 1.0), (i, 0.0), (i, 0.0)],
                filled: false,
                long: length(&ground, known.then(|| &roots[i as usize]), settings, i),
                id: i,
            })
            .collect();
        if known && settings.hair_children > 0 && !roots.is_empty() {
            let many = roots.len().saturating_mul(settings.hair_children as usize);
            let many = many.min(room - hairs.len());
            let more = ground.roots(many as u32, seed ^ 0x5EED_C0A7, true);
            hairs.extend(filled_in(&ground, &roots, &more, settings));
        }
        let of_root = |h: &Hair| match uv {
            Some(uv) if known => ground.uv(&h.root, uv),
            _ => Vec2::ZERO,
        };
        let shape = shape(&hairs, steps, uv.is_some().then_some(&of_root));
        Self {
            ground,
            roots,
            hairs,
            settings: settings.clone(),
            pieces,
            steps,
            shape,
            hangs,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.hairs.is_empty()
    }

    /// How many strands are drawn.
    pub fn strands(&self) -> usize {
        self.hairs.len()
    }

    /// Whether `baked`, a frame of a simulation, is one this was made for.
    pub fn fits(&self, baked: Option<&[Particle]>) -> bool {
        baked.is_none_or(|b| b.len() == self.roots.len() * (self.pieces + 1))
    }

    /// Whether it hangs as it would by `hang`, if it hangs by anything.
    pub fn hangs_by(&self, hang: &Hang) -> bool {
        self.hangs.as_ref().is_none_or(|(by, _)| by.alike(hang))
    }

    /// The worked-out strands where they are not baked, on the emitter bent
    /// to `shown`.
    fn still(&self, shown: &[Vec3]) -> Vec<Particle> {
        let Some((_, hung)) = &self.hangs else {
            return standing(&self.ground, &self.roots, shown, &self.settings);
        };
        let each = |(id, root): (usize, &Root)| {
            let turn = self.ground.frame(root, shown).as_quat();
            let at = self.ground.place(root, shown).as_vec3();
            let per = self.pieces + 1;
            let to = |p: &Vec3| Particle {
                position: at + turn * *p,
                heading: Vec3::Z,
                id: id as u32,
            };
            let strand = &hung[id * per..(id + 1) * per];
            strand.iter().map(to).collect::<Vec<_>>()
        };
        let strands: Vec<_> = self.roots.par_iter().enumerate().map(each).collect();
        strands.into_iter().flatten().collect()
    }

    /// Every point of every strand, on the emitter bent to `shown`, going as
    /// `baked` has them, hanging, or standing as they are combed.
    pub fn points(&self, shown: &[Vec3], baked: Option<&[Particle]>) -> Vec<Vec3> {
        let stood;
        let guides = match baked {
            Some(p) => p,
            None => {
                stood = self.still(shown);
                &stood
            }
        };
        let per = self.pieces + 1;
        let each = (self.steps + 1) * SIDES;
        let mut out = vec![Vec3::ZERO; self.hairs.len() * each];
        if guides.len() < self.roots.len() * per {
            return out;
        }
        out.par_chunks_mut(each).zip(&self.hairs).for_each_init(
            Lines::default,
            |lines, (out, hair)| {
                self.course(hair, guides, shown, lines);
                self.ruffle(hair, lines);
                self.round(lines, out);
            },
        );
        out
    }

    /// The hair as a mesh, on the emitter bent to `shown`.
    pub fn mesh(&self, shown: &[Vec3], baked: Option<&[Particle]>) -> MeshData {
        let mut out = self.shape.clone();
        out.positions_mut()
            .copy_from_slice(&self.points(shown, baked));
        out
    }

    /// Where a strand goes: as those it goes by, from its own root.
    fn course(&self, hair: &Hair, guides: &[Particle], shown: &[Vec3], lines: &mut Lines) {
        let per = self.pieces + 1;
        let of = |g: u32| &guides[g as usize * per..(g as usize + 1) * per];
        let main = of(hair.by[0].0);
        lines.held.clear();
        if !hair.filled {
            lines.held.extend(main.iter().map(|p| p.position));
        } else {
            let root = self.ground.place(&hair.root, shown).as_vec3();
            // One that has gone another way than the nearest is no longer
            // gone by: between hair that falls to the left of a parting and
            // hair that falls to the right of it there is none.
            let way = |g: u32| of(g)[per - 1].position - of(g)[0].position;
            let far = way(hair.by[0].0);
            let long = far.length().max(1e-6);
            let mut by = hair.by;
            for (g, w) in &mut by[1..] {
                let off = way(*g).distance(far) / long;
                *w *= 1.0 - smooth((off - 0.35) / 0.5);
            }
            let all: f32 = by.iter().map(|(_, w)| w).sum();
            let clump = self.settings.hair_clump.clamp(0.0, 1.0) as f32;
            for k in 0..per {
                let mut at = root;
                for (g, w) in &by {
                    if *w > 0.0 {
                        let g = of(*g);
                        at += (g[k].position - g[0].position) * (w / all);
                    }
                }
                let far = k as f32 / self.pieces as f32;
                let pull = clump * smooth(far * 1.4);
                lines.held.push(at.lerp(main[k].position, pull));
            }
        }
        // Through its points in a curve, and only as far as it is long.
        lines.at.clear();
        let held = &lines.held;
        let point = |i: isize| -> Vec3 {
            let last = held.len() as isize - 1;
            if i < 0 {
                held[0] * 2.0 - held[1]
            } else if i > last {
                held[last as usize] * 2.0 - held[last as usize - 1]
            } else {
                held[i as usize]
            }
        };
        for k in 0..=self.steps {
            let t = k as f32 / self.steps as f32 * hair.long * self.pieces as f32;
            let i = (t as usize).min(self.pieces - 1);
            let f = t - i as f32;
            let i = i as isize;
            let [a, b, c, d] = [point(i - 1), point(i), point(i + 1), point(i + 2)];
            let (f2, f3) = (f * f, f * f * f);
            lines.at.push(
                (b * 2.0
                    + (c - a) * f
                    + (a * 2.0 - b * 5.0 + c * 4.0 - d) * f2
                    + (b * 3.0 - a - c * 3.0 + d) * f3)
                    * 0.5,
            );
        }
    }

    /// Its curl, and what it strays by.
    fn ruffle(&self, hair: &Hair, lines: &mut Lines) {
        let s = &self.settings;
        let curl = s.hair_curl.max(0.0) as f32;
        let turns = s.hair_curls.max(0.0) as f32;
        let frizz = s.hair_frizz.clamp(0.0, 1.0) as f32;
        let curled = curl > 0.0 && turns > 0.0;
        if !curled && frizz <= 0.0 {
            return;
        }
        // Strands that go by the same one curl together, more so the closer
        // they are held.
        let mut lock = chance(s, hair.by[0].0, 0xC0A1);
        let mut own = chance(s, hair.id, 0xF122);
        let clump = s.hair_clump.clamp(0.0, 1.0) as f32;
        let side = if lock.unit() < 0.5 { -1.0 } else { 1.0 };
        let turn = std::f32::consts::TAU;
        let phase = lock.unit() as f32 * turn;
        let stray = (own.unit() as f32 - 0.5) * turn * (1.0 - clump) * 0.35;
        let wide = curl * (0.8 + 0.4 * lock.unit() as f32);
        let mut wave = || {
            let k = own.direction().as_vec3();
            (k, 1.0 + 2.5 * own.unit() as f32, own.unit() as f32 * turn)
        };
        let waves = [wave(), wave(), wave()];
        let long = s.hair_length.max(0.0) as f32;
        frames(lines);
        for (k, (at, (_, a, b))) in lines.at.iter_mut().zip(&lines.frames).enumerate() {
            let t = k as f32 / self.steps as f32 * hair.long;
            let mut by = Vec3::ZERO;
            if curled {
                let angle = phase + stray + side * turn * turns * t;
                by += (*a * angle.cos() + *b * angle.sin()) * (wide * smooth(t / 0.25));
            }
            if frizz > 0.0 {
                let sway = waves
                    .iter()
                    .map(|(way, often, on)| *way * ((often * t * turn + on).sin() - on.sin()));
                by += sway.sum::<Vec3>() * (frizz * long * 0.045 * t.sqrt());
            }
            *at += by;
        }
    }

    /// Its skin: a ring round every point.
    fn round(&self, lines: &mut Lines, out: &mut [Vec3]) {
        frames(lines);
        let wide = self.settings.size.max(0.0) as f32 * 0.5;
        let rings = out.as_chunks_mut::<SIDES>().0;
        for (k, (ring, (at, (_, a, b)))) in rings
            .iter_mut()
            .zip(lines.at.iter().zip(&lines.frames))
            .enumerate()
        {
            let t = k as f32 / self.steps as f32;
            let r = wide * (1.0 - (1.0 - TIP) * t);
            for (p, (x, y)) in ring.iter_mut().zip(CORNERS) {
                *p = *at + (*a * x + *b * y) * r;
            }
        }
    }
}

/// The corners of a cross-section, round the way it goes.
const CORNERS: [(f32, f32); SIDES] = [(1.0, 0.0), (-0.5, 0.866_025_4), (-0.5, -0.866_025_4)];

/// A strand while it is being drawn.
#[derive(Default)]
struct Lines {
    held: Vec<Vec3>,
    at: Vec<Vec3>,
    /// The way it goes at each point, and two ways across that.
    frames: Vec<(Vec3, Vec3, Vec3)>,
}

/// The ways along and across the line at each of its points, turned no more
/// from one to the next than the line itself turns.
fn frames(lines: &mut Lines) {
    let at = &lines.at;
    lines.frames.clear();
    let mut across = Vec3::ZERO;
    let mut before = Vec3::Z;
    for k in 0..at.len() {
        let next = at[(k + 1).min(at.len() - 1)];
        let way = (next - at[k.saturating_sub(1)]).normalize_or(before);
        across = if k == 0 {
            // Alike for strands that leave the skin alike.
            let up = if way.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
            up.cross(way)
        } else {
            across - way * across.dot(way)
        };
        across = across
            .try_normalize()
            .unwrap_or_else(|| way.any_orthonormal_vector());
        lines.frames.push((way, across, way.cross(across)));
        before = way;
    }
}

/// 0 up to 0, 1 from 1 on, and smoothly between.
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A strand's own random sequence, one for each thing it is asked for.
fn chance(settings: &ParticleSettings, id: u32, what: u64) -> Rng {
    let seed = (u64::from(settings.seed) << 32) | u64::from(id);
    Rng::new(seed ^ (what << 40) ^ 0x4A1_55ED)
}

/// How much of the whole length a strand has that grows at `root`, where that
/// is known.
fn length(ground: &Ground, root: Option<&Root>, settings: &ParticleSettings, id: u32) -> f32 {
    let by = settings.hair_random.clamp(0.0, 1.0);
    let short = by * chance(settings, id, 0x1E6).unit();
    let level = settings.hair_level.clamp(0.0, 1.0);
    let root = root.filter(|_| level > 0.0 && settings.hair_length > 0.0);
    let lower = root.map_or(0.0, |root| {
        let down = ground.top() - ground.place(root, ground.points()).z;
        (level * down / settings.hair_length).max(0.0)
    });
    // What is cut level is not cut to the skin.
    ((1.0 - short) * (1.0 - lower).max(0.12)).max(0.02) as f32
}

/// How many pieces a strand is drawn in: enough for its curls.
fn steps(settings: &ParticleSettings, pieces: usize, bent: bool) -> usize {
    let mut n = if bent {
        (pieces + pieces / 4).max(8)
    } else {
        pieces
    };
    if settings.hair_curl > 0.0 && settings.hair_curls > 0.0 {
        n = n.max((settings.hair_curls.min(16.0) * 7.0).ceil() as usize);
    }
    if settings.hair_frizz > 0.0 {
        n = n.max(14);
    }
    n
}

/// Strands at `more`, each to go by the few of `roots` that are nearest and
/// grow out of the same side of things.
fn filled_in(
    ground: &Ground,
    roots: &[Root],
    more: &[Root],
    settings: &ParticleSettings,
) -> Vec<Hair> {
    let points = ground.points();
    let put = |r: &Root| {
        (
            ground.place(r, points).as_vec3(),
            strand::way(ground.frame(r, points)).as_vec3(),
        )
    };
    let guides: Vec<(Vec3, Vec3)> = roots.par_iter().map(put).collect();
    // By which box they are in, boxes with a few in each.
    let low = guides
        .iter()
        .fold(Vec3::splat(f32::MAX), |a, (p, _)| a.min(*p));
    let wide = (ground.area() / roots.len() as f64).sqrt() as f32 * 1.5;
    let wide = wide.max(1e-6);
    let cell = |p: Vec3| ((p - low) / wide).to_array().map(|v| v.floor() as i64);
    let mut boxes: std::collections::HashMap<[i64; 3], Vec<u32>> = Default::default();
    for (i, (p, _)) in guides.iter().enumerate() {
        boxes.entry(cell(*p)).or_default().push(i as u32);
    }
    let first = roots.len() as u32;
    let each = |(k, root): (usize, &Root)| {
        let (p, n) = put(root);
        let mut best = [(f32::MAX, 0u32); GUIDES];
        let mut try_one = |i: u32| {
            let (q, m) = guides[i as usize];
            // Through a thin thing, an ear, hair on the other side is near.
            let d = q.distance_squared(p) * if n.dot(m) > 0.2 { 1.0 } else { 100.0 };
            if d < best[GUIDES - 1].0 {
                best[GUIDES - 1] = (d, i);
                best.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
        };
        let c = cell(p);
        let mut found = 0;
        for ring in 0..4i64 {
            for x in -ring..=ring {
                for y in -ring..=ring {
                    for z in -ring..=ring {
                        if x.abs().max(y.abs()).max(z.abs()) != ring {
                            continue;
                        }
                        if let Some(list) = boxes.get(&[c[0] + x, c[1] + y, c[2] + z]) {
                            found += list.len();
                            list.iter().copied().for_each(&mut try_one);
                        }
                    }
                }
            }
            // One ring more than it was first found in: a corner of the
            // next box may be nearer than the far end of this.
            if found >= GUIDES && ring > 0 {
                break;
            }
        }
        if found == 0 {
            (0..guides.len() as u32).for_each(&mut try_one);
        }
        let near = best[0].0.max(1e-12);
        let weight = |d: f32| {
            if d == f32::MAX {
                0.0
            } else {
                near / d.max(1e-12)
            }
        };
        let id = first + k as u32;
        Hair {
            root: *root,
            by: best.map(|(d, i)| (i, weight(d))),
            filled: true,
            long: length(ground, Some(root), settings, id),
            id,
        }
    };
    more.par_iter().enumerate().map(each).collect()
}

/// The faces of so many strands, with their layers.
fn shape(hairs: &[Hair], steps: usize, uv: Option<&dyn Fn(&Hair) -> Vec2>) -> MeshData {
    let around = SIDES as u32;
    let mut corners: Vec<u32> = Vec::with_capacity(steps * SIDES * 4);
    for k in 0..steps as u32 {
        let ring = k * around;
        for s in 0..around {
            let next = (s + 1) % around;
            corners.extend([
                ring + s,
                ring + next,
                ring + around + next,
                ring + around + s,
            ]);
        }
    }
    let offsets: Vec<u32> = (0..=(steps * SIDES) as u32).map(|f| f * 4).collect();
    let points = vec![Vec3::ZERO; (steps + 1) * SIDES];
    let one = MeshData::from_flat_faces(points, offsets, corners);
    let mut mesh = one.repeated(hairs.len());
    let quads = mesh.num_faces() as usize;
    let layers = mesh.attributes_mut();
    // Round, however few sides it is drawn with.
    for name in [names::SHADE_SMOOTH, names::SHADE_SOFT] {
        let all = AttrData::Bool(Arc::new(vec![true; quads]));
        layers.insert(name, Domain::Face, all);
    }
    if let Some(uv) = uv {
        let mut out = Vec::with_capacity(quads * 4);
        for h in hairs {
            out.extend(std::iter::repeat_n(uv(h), steps * SIDES * 4));
        }
        layers.insert(names::UV, Domain::Corner, AttrData::F32x2(Arc::new(out)));
    }
    mesh
}
