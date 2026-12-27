//! Cloth: a sheet that hangs, drapes and folds.
//!
//! # The method
//!
//! Position-based dynamics in small steps (Macklin et al., *Small Steps in
//! Physics Simulation*, 2019; *XPBD*, 2016). Every vertex goes where its speed
//! and what bends it take it, then each thread draws its two ends to its own
//! length, once, then nothing is left inside what it touches; and the speed
//! is how far each vertex went. A step is so short that once is enough: a
//! hundred short steps stretch far less than ten that are gone over ten
//! times. A thread moves its two ends in opposite ways by what they weigh, so
//! no push comes out of nowhere and nothing explodes, however stiff.
//!
//! Vertex block descent, which moves a vertex at a time to where all that
//! pulls on it is satisfied, was tried in its place. For the same time it
//! left a draped cloth stretched ten times as far, and with steps as short as
//! these it gained speed by itself.
//!
//! What makes it quick is that threads with no end in common can be drawn at
//! the same time. They are coloured so that no two of one colour meet, and a
//! colour is shared out across the cores: see [`team`]. A bake comes to the
//! same thing on any number of them.
//!
//! What hangs from a pin is also held to how much cloth there is to it, see
//! [`tether`], and any two vertices to how much there is between them, see
//! [`reach`]: a thread at a time, a fine cloth would take too long to find out
//! that it is being pulled.
//!
//! # What it is made of
//!
//! - **threads**, the mesh's edges: keep their length;
//! - **shear**, the diagonals of the faces: a weave gives a good deal there;
//! - **folds**, across each edge between two faces: the quadratic bending of
//!   Wardetzky et al., whose cost is a fixed table of numbers;
//! - **ribs**, for one too stiff for that: see [`ribs`];
//! - what it **touches**: see [`touch`]; and itself, see [`layers`].
//!
//! Pinned vertices are not simulated: they are where the object, as animated,
//! puts them.

pub mod away;
pub mod layers;
pub mod reach;
pub mod ribs;
pub mod team;
pub mod tether;
pub mod touch;

use std::ops::Range;

use rayon::prelude::*;

use kreate_math::{DAffine3, DVec3, Vec3};
use kreate_mesh::MeshData;

use super::collide::Collider;
use super::soft::group_weights;
use super::SoftBody;
use layers::Layers;
use reach::Sheet;
use ribs::Rib;
use team::{Plan, Points};
use tether::Tether;
use touch::Touch;

/// How many vertices or threads a core takes at a time.
const SHARE: usize = 128;

/// A cloth of fewer vertices than this is not worth sharing out.
const ALONE: usize = 400;

/// Threads are given no more colours than this: the few that are left over,
/// round a vertex with a great many, are drawn one after another.
const COLOURS: u32 = 24;

/// How many edges off the vertices are that each is tied to by a long
/// thread: some near by and some far.
const LONG: [usize; 2] = [4, 16];

/// The pull a stiffness is measured against, so that cloth is as stiff in a
/// scene with no gravity.
const EARTH: f64 = 9.81;

/// A thread of the weave.
#[derive(Clone, Copy, Debug)]
pub struct Thread {
    pub ends: [u32; 2],
    pub length: f64,
    /// Metres a newton: none for one that must not stretch.
    pub give: f64,
    /// How hard it pushes back when pushed together, against how hard it is
    /// held when pulled.
    pub push: f64,
}

/// A step a cloth takes.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    /// Seconds.
    pub dt: f64,
    /// How much of the frame it is, and how far through it at its end.
    pub part: f64,
    pub done: f64,
    /// In how many parts it is worked out. What the cloth touches is only
    /// looked for once.
    pub parts: u32,
    pub gravity: DVec3,
}

/// For each vertex a run of `T`: its row in a table.
#[derive(Clone, Debug)]
pub struct Rows<T> {
    pub start: Vec<u32>,
    pub items: Vec<T>,
}

impl<T: Copy> Rows<T> {
    /// From `(row, item)` in any order; a row keeps its items in the order
    /// they came.
    pub fn new(rows: usize, items: &[(u32, T)]) -> Self {
        let mut start = vec![0u32; rows + 1];
        for (r, _) in items {
            start[*r as usize + 1] += 1;
        }
        for i in 0..rows {
            start[i + 1] += start[i];
        }
        let mut at = start.clone();
        let mut out: Vec<Option<T>> = vec![None; items.len()];
        for (r, item) in items {
            let slot = &mut at[*r as usize];
            out[*slot as usize] = Some(*item);
            *slot += 1;
        }
        Self {
            start,
            items: out.into_iter().flatten().collect(),
        }
    }

    #[inline]
    pub fn row(&self, i: usize) -> &[T] {
        &self.items[self.start[i] as usize..self.start[i + 1] as usize]
    }
}

/// An edge between two faces that is not flat at rest: how bent it is.
#[derive(Clone, Copy, Debug)]
pub struct Crease {
    /// The edge's ends, then the far corner of each face.
    pub ends: [u32; 4],
    /// How much each counts.
    pub weights: [f64; 4],
    /// How far off flat it is at rest, along the way it faces.
    pub bent: f64,
    pub stiffness: f64,
}

/// Everything about a cloth that a simulation does not change, its vertices
/// in an order that has those beside one another near.
#[derive(Clone, Debug)]
pub struct Weave {
    /// Which vertex of the mesh each is.
    pub order: Vec<u32>,
    pub pinned: Vec<bool>,
    /// Kilograms.
    pub mass: Vec<f64>,
    /// How easily each is moved: one over its mass, and not at all if it is
    /// pinned.
    pub light: Vec<f64>,
    /// The threads, a colour after another.
    pub threads: Vec<Thread>,
    /// The runs of them that can be drawn at once.
    pub colours: Vec<Range<usize>>,
    /// Those left over, which cannot.
    pub odd: Range<usize>,
    /// The pins each is held to.
    pub tethers: Rows<Tether>,
    /// Each vertex's row of the bending table, itself left out: another, and
    /// how much it counts.
    pub folds: Rows<(u32, f64)>,
    pub creases: Vec<Crease>,
    /// Each vertex's creases, and which of the four it is.
    pub creased: Rows<(u32, u32)>,
    /// The ribs, a colour after another, and as with the threads the runs of
    /// them and those left over.
    pub ribs: Vec<Rib>,
    pub ribs_at_once: Vec<Range<usize>>,
    pub ribs_left: Range<usize>,
    pub tris: Vec<[u32; 3]>,
    /// Each vertex's triangles.
    pub faces: Rows<u32>,
}

/// One cloth being simulated.
#[derive(Clone, Debug)]
pub struct ClothSim {
    weave: Weave,
    /// Positions in the world.
    x: Points,
    /// Where they were at the end of the last part of a step.
    was: Points,
    v: Points,
    /// Where they were when what they touch was looked for.
    seen: Vec<DVec3>,
    /// What the creases push each vertex with.
    crease_push: Vec<DVec3>,
    /// The way each vertex faces, if there are ribs.
    facing: Vec<DVec3>,
    touches: Vec<Touch>,
    layers: Option<Layers>,
    damping: f64,
    /// Which way the colours were last gone through.
    back: bool,
    /// Where the pinned vertices were last frame, and are this one.
    from: Vec<DVec3>,
    to: Vec<DVec3>,
    /// What took it on, if it is not worked out here.
    away: away::Away,
}

/// How far a stretch of a metre hanging from its own end is pulled out by
/// its own weight, for a stiffness from 0 to 1; zero is not at all.
fn give(stiffness: f64) -> f64 {
    if stiffness >= 1.0 {
        return 0.0;
    }
    let loose = 1.0 - stiffness.max(0.0);
    0.5 * loose * loose / stiffness.max(1e-3)
}

/// How far a strip of it sticks out from a table before it bends down, near
/// enough: the length the textile trade measures stiffness by. From silk's
/// centimetre or two up to a board's two metres.
fn overhang(bending: f64) -> f64 {
    2.0 * bending.clamp(0.0, 1.0).powf(1.5)
}

/// Pushed together, a cloth crumples sooner than it pushes back.
const PUSHED: f64 = 0.25;

/// What a weave gives along its diagonals: the same measure as [`give`].
const SHEAR: f64 = 0.05;

/// A mesh's vertices where `world` puts them.
fn placed(mesh: &MeshData, world: DAffine3) -> Vec<DVec3> {
    let points = mesh.positions().iter();
    points
        .map(|p| world.transform_point3(p.as_dvec3()))
        .collect()
}

impl Weave {
    /// The mesh `mesh` as cloth, sized by `world`.
    pub fn new(mesh: &MeshData, world: DAffine3, settings: &SoftBody) -> Self {
        let n = mesh.num_verts() as usize;
        let at = placed(mesh, world);
        let weights = settings
            .pin_group
            .as_deref()
            .and_then(|g| group_weights(mesh, g));
        let tri = mesh.triangulate();
        let (tris, _) = tri.indices.as_chunks::<3>();
        let area_of = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| at[i as usize]);
            (b - a).cross(c - a).length() * 0.5
        };
        let areas: Vec<f64> = tris.iter().map(area_of).collect();
        let area: f64 = areas.iter().sum();
        let whole = settings.mass.max(1e-6);
        // A vertex weighs what of the sheet is nearest it: a third of each
        // of its triangles. What belongs to none weighs next to nothing.
        let mut mass = vec![whole * 1e-3 / n.max(1) as f64; n];
        for (t, a) in tris.iter().zip(&areas) {
            for i in t {
                mass[*i as usize] += whole * a / area.max(1e-12) / 3.0;
            }
        }
        // Kilograms a square metre, and the pull of gravity on them.
        let weight = whole / area.max(1e-9) * EARTH;

        let threads = threads_of(mesh, &at, weight, settings.stiffness);
        let (bends, creases) = bends_of(tris, &at, &areas, weight, settings.bending);

        // Those beside one another are put near one another.
        let edges = mesh.edges();
        let beside = |to: &dyn Fn(u32) -> u32| {
            let both = |[a, b]: &[u32; 2]| [(to(*a), to(*b)), (to(*b), to(*a))];
            let all: Vec<(u32, u32)> = edges.iter().flat_map(both).collect();
            Rows::new(n, &all)
        };
        let order = outward(&beside(&|i| i));
        let mut place = vec![0u32; n];
        for (new, old) in order.iter().enumerate() {
            place[*old as usize] = new as u32;
        }
        let to = |i: u32| place[i as usize];
        let mass: Vec<f64> = order.iter().map(|i| mass[*i as usize]).collect();
        let at: Vec<DVec3> = order.iter().map(|i| at[*i as usize]).collect();
        let pinned: Vec<bool> = order
            .iter()
            .map(|i| weights.is_some_and(|w| w[*i as usize] > 0.5))
            .collect();
        let tris: Vec<[u32; 3]> = tris.iter().map(|t| t.map(to)).collect();
        let creases: Vec<Crease> = creases
            .into_iter()
            .map(|c| Crease {
                ends: c.ends.map(to),
                ..c
            })
            .collect();
        let mut creased = Vec::with_capacity(creases.len() * 4);
        for (e, c) in creases.iter().enumerate() {
            for (k, i) in c.ends.iter().enumerate() {
                creased.push((*i, (e as u32, k as u32)));
            }
        }
        let bends: Vec<(u32, (u32, f64))> = bends
            .into_iter()
            .map(|(i, (j, q))| (to(i), (to(j), q)))
            .collect();
        let light: Vec<f64> = mass
            .iter()
            .zip(&pinned)
            .map(|(m, p)| if *p { 0.0 } else { 1.0 / m })
            .collect();
        let threads = threads.into_iter().map(|t| Thread {
            ends: t.ends.map(to),
            ..t
        });
        let mut threads: Vec<Thread> = threads.collect();
        let faces = reach::faces_of(n, &tris);
        let near = beside(&to);
        let sheet = Sheet {
            x: &at,
            tris: &tris,
            near: &near,
            faces: &faces,
        };
        // Cloth that is meant to stretch may.
        let mut tethers = Rows::new(n, &[]);
        if give(settings.stiffness) < 0.01 {
            tethers = tether::tethers(&sheet, &pinned);
            for steps in LONG {
                let long = reach::long_threads(&sheet, steps).into_iter();
                threads.extend(long.map(|(ends, length)| Thread {
                    ends,
                    length,
                    give: 0.0,
                    push: 0.0,
                }));
            }
        }
        threads.retain(|t| !t.ends.iter().all(|i| pinned[*i as usize]));
        let (threads, colours, odd) = coloured(n, threads, |t| t.ends);
        let mut weave = Self {
            light,
            pinned,
            mass,
            tethers,
            folds: Rows::new(n, &bends),
            creased: Rows::new(n, &creased),
            tris: tris.clone(),
            threads,
            colours,
            odd,
            creases,
            ribs: Vec::new(),
            ribs_at_once: Vec::new(),
            ribs_left: 0..0,
            faces: faces.clone(),
            order,
        };
        let over = overhang(settings.bending);
        let facing: Vec<DVec3> = (0..n)
            .map(|i| ribs::facing(&weave, i, |j| at[j as usize]))
            .collect();
        let already = weave.bends_by(ribs::PART);
        let ribs = ribs::ribs(&sheet, &weave.mass, &facing, weight, over, already);
        (weave.ribs, weave.ribs_at_once, weave.ribs_left) = coloured(n, ribs, |r| r.ends);
        weave
    }

    /// How much of what the bending table asks for a part of a step so long
    /// can do: at half its vertices no more than this.
    fn bends_by(&self, h: f64) -> f64 {
        let part = |i: usize| {
            let total: f64 = self.folds.row(i).iter().map(|(_, q)| -q).sum();
            let own = self.mass[i] / (h * h);
            own / (own + 2.0 * total.max(0.0))
        };
        let mut all: Vec<f64> = (0..self.mass.len()).map(part).collect();
        all.sort_by(f64::total_cmp);
        all.get(all.len() / 2).copied().unwrap_or(1.0)
    }
}

/// The threads of a mesh, its edges, and the shear, its faces' diagonals.
fn threads_of(mesh: &MeshData, at: &[DVec3], weight: f64, stiffness: f64) -> Vec<Thread> {
    // How wide a strip of the sheet each edge stands for, times its length:
    // of a face with n sides, two parts in n.
    let mut strip: std::collections::HashMap<(u32, u32), f64> = Default::default();
    let mut shear: std::collections::BTreeMap<(u32, u32), f64> = Default::default();
    for f in 0..mesh.num_faces() {
        let c = mesh.face_verts(f);
        let k = c.len();
        if k < 3 {
            continue;
        }
        let p = |i: usize| at[c[i % k] as usize];
        let area = (1..k - 1)
            .map(|i| (p(i) - p(0)).cross(p(i + 1) - p(0)))
            .sum::<DVec3>()
            .length()
            * 0.5;
        for i in 0..k {
            let (a, b) = (c[i], c[(i + 1) % k]);
            *strip.entry((a.min(b), a.max(b))).or_default() += area * 2.0 / k as f64;
        }
        // Every corner to the next but one: both diagonals of a quad.
        if k > 3 {
            let around = if k == 4 { 2 } else { k };
            for i in 0..around {
                let (a, b) = (c[i], c[(i + 2) % k]);
                *shear.entry((a.min(b), a.max(b))).or_default() += area / around as f64;
            }
        }
    }
    let give = give(stiffness);
    let mut out: Vec<Thread> = Vec::new();
    for [a, b] in mesh.edges().iter() {
        let length = at[*a as usize].distance(at[*b as usize]);
        let strip = strip.get(&((*a).min(*b), (*a).max(*b))).copied();
        // One that is in no face is a string: as wide as it is long.
        let wide = strip.unwrap_or(length * length);
        out.push(Thread {
            ends: [*a, *b],
            length,
            give: give / weight * (length * length / wide.max(1e-18)),
            push: PUSHED,
        });
    }
    for ((a, b), area) in shear {
        let length = at[a as usize].distance(at[b as usize]);
        out.push(Thread {
            ends: [a, b],
            length,
            give: give.max(SHEAR) / weight * (length * length / (area * 2.0).max(1e-18)),
            push: PUSHED,
        });
    }
    out
}

/// The bending table's rows — a vertex, another, how much that one counts —
/// and the creases there are at rest.
type Bends = (Vec<(u32, (u32, f64))>, Vec<Crease>);

fn bends_of(tris: &[[u32; 3]], at: &[DVec3], areas: &[f64], weight: f64, bending: f64) -> Bends {
    let over = overhang(bending);
    // A strip bends down under its own weight by its rigidity, which is that
    // weight times the length cubed.
    let rigidity = weight * over * over * over;
    if rigidity <= 0.0 {
        return (Vec::new(), Vec::new());
    }
    let mut sides: std::collections::BTreeMap<(u32, u32), Vec<(u32, u32)>> = Default::default();
    for (f, t) in tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            sides
                .entry((a.min(b), a.max(b)))
                .or_default()
                .push((c, f as u32));
        }
    }
    // Of an angle, held off the needles that have none.
    let cot = |at: DVec3, to: DVec3, other: DVec3| {
        let (u, v) = (to - at, other - at);
        (u.dot(v) / u.cross(v).length().max(1e-12)).clamp(-20.0, 20.0)
    };
    let mut table: std::collections::BTreeMap<(u32, u32), f64> = Default::default();
    let mut creases = Vec::new();
    for ((a, b), far) in &sides {
        let [(c, f), (d, g)] = far[..] else { continue };
        if c == d {
            continue;
        }
        let ends = [*a, *b, c, d];
        let [x0, x1, x2, x3] = ends.map(|i| at[i as usize]);
        let area = areas[f as usize] + areas[g as usize];
        if area < 1e-14 {
            continue;
        }
        let c01 = cot(x0, x1, x2);
        let c02 = cot(x0, x1, x3);
        let c03 = cot(x1, x0, x2);
        let c04 = cot(x1, x0, x3);
        let weights = [c03 + c04, c01 + c02, -c01 - c03, -c02 - c04];
        let stiffness = 3.0 * rigidity / area;
        for i in 0..4 {
            for j in 0..4 {
                if i != j {
                    *table.entry((ends[i], ends[j])).or_default() +=
                        stiffness * weights[i] * weights[j];
                }
            }
        }
        let off = x0 * weights[0] + x1 * weights[1] + x2 * weights[2] + x3 * weights[3];
        let bent = off.dot(facing([x0, x1, x2, x3]));
        if bent.abs() > 1e-4 * x0.distance(x1) {
            creases.push(Crease {
                ends,
                weights,
                bent,
                stiffness,
            });
        }
    }
    let rows = table.into_iter().map(|((i, j), q)| (i, (j, q))).collect();
    (rows, creases)
}

/// The way an edge between two faces faces: between their normals. `x` is
/// its ends, then the far corner of each.
pub fn facing(x: [DVec3; 4]) -> DVec3 {
    let e = x[1] - x[0];
    let n = e.cross(x[2] - x[0]).normalize_or_zero();
    let m = (x[3] - x[0]).cross(e).normalize_or_zero();
    (n + m).normalize_or_zero()
}

/// Every vertex, those beside one another near one another in the order: out
/// from one, and from another where that does not reach.
fn outward(near: &Rows<u32>) -> Vec<u32> {
    let n = near.start.len() - 1;
    let mut seen = vec![false; n];
    let mut order: Vec<u32> = Vec::with_capacity(n);
    for from in 0..n {
        if seen[from] {
            continue;
        }
        seen[from] = true;
        let mut at = order.len();
        order.push(from as u32);
        while at < order.len() {
            for j in near.row(order[at] as usize) {
                if !std::mem::replace(&mut seen[*j as usize], true) {
                    order.push(*j);
                }
            }
            at += 1;
        }
    }
    order
}

/// Colours `things`, each with so many `ends`, so that none meets one of its
/// own colour, and gives them in the colours' order, then those that were
/// left over.
fn coloured<T: Copy, const N: usize>(
    n: usize,
    things: Vec<T>,
    ends: impl Fn(&T) -> [u32; N],
) -> (Vec<T>, Vec<Range<usize>>, Range<usize>) {
    let mut taken = vec![0u32; n];
    let mut by: Vec<Vec<T>> = vec![Vec::new(); COLOURS as usize + 1];
    for t in things {
        let used = ends(&t).iter().fold(0, |u, i| u | taken[*i as usize]);
        let c = used.trailing_ones().min(COLOURS);
        if c < COLOURS {
            ends(&t).iter().for_each(|i| taken[*i as usize] |= 1 << c);
        }
        by[c as usize].push(t);
    }
    let mut out = Vec::new();
    let mut runs: Vec<Range<usize>> = Vec::new();
    for mut c in by {
        // By where they are, as the vertices are.
        c.sort_by_key(|t| ends(t).into_iter().min());
        let from = out.len();
        out.append(&mut c);
        runs.push(from..out.len());
    }
    let odd = runs.pop().unwrap_or(0..0);
    runs.retain(|r| !r.is_empty());
    (out, runs, odd)
}

impl ClothSim {
    /// The mesh `mesh` (in its own space) placed by `world`, as `settings`
    /// says.
    pub fn new(mesh: &MeshData, world: DAffine3, settings: &SoftBody) -> Self {
        let weave = Weave::new(mesh, world, settings);
        let n = weave.order.len();
        let at = placed(mesh, world);
        let x: Vec<DVec3> = weave.order.iter().map(|i| at[*i as usize]).collect();
        let layers = (settings.self_collision && settings.self_distance > 0.0)
            .then(|| Layers::new(&weave, &x, settings.self_distance));
        Self {
            was: Points::new(&x),
            x: Points::new(&x),
            v: Points::new(&vec![DVec3::ZERO; n]),
            crease_push: vec![DVec3::ZERO; n],
            facing: vec![DVec3::ZERO; if weave.ribs.is_empty() { 0 } else { n }],
            touches: vec![Touch::default(); n],
            layers,
            damping: settings.damping.clamp(0.0, 1.0),
            back: false,
            from: x.clone(),
            to: x.clone(),
            seen: x,
            weave,
            away: away::Away::default(),
        }
    }

    /// Asks `engine` to take it on.
    pub fn hand_to(&mut self, engine: &dyn away::Engine) {
        self.away.0 = engine.take(self);
    }

    /// Whether it is worked out elsewhere.
    pub fn is_away(&self) -> bool {
        self.away.0.is_some()
    }

    /// What of it a simulation does not change.
    pub fn weave(&self) -> &Weave {
        &self.weave
    }

    /// Where its vertices are and how fast they go, in the weave's order.
    pub fn state(&self) -> away::State {
        (self.x.iter().collect(), self.v.iter().collect())
    }

    /// Where the pinned ones are when the frame begins, and when it ends.
    pub fn pins(&self) -> (&[DVec3], &[DVec3]) {
        (&self.from, &self.to)
    }

    /// What of its speed it loses in a second.
    pub fn damping(&self) -> f64 {
        self.damping
    }

    /// What keeps it off itself, if it is to be.
    pub fn layers(&self) -> Option<&Layers> {
        self.layers.as_ref()
    }

    /// Goes through a frame elsewhere, if it was taken on. False when it is
    /// still to be done.
    fn frame_away(&mut self, frame: &away::Frame) -> bool {
        let Some(mut taken) = self.away.0.take() else {
            return false;
        };
        let Some((x, v)) = taken.frame(self, frame) else {
            return false;
        };
        for (i, (x, v)) in x.into_iter().zip(v).enumerate() {
            self.x.put(i, x);
            self.was.put(i, x);
            self.v.put(i, v);
        }
        self.away.0 = Some(taken);
        true
    }

    /// Its vertices in the world, as the mesh has them.
    pub fn positions(&self) -> Vec<DVec3> {
        let mut out = vec![DVec3::ZERO; self.x.len()];
        for (p, i) in self.x.iter().zip(&self.weave.order) {
            out[*i as usize] = p;
        }
        out
    }

    /// The vertices in the object's own space, for `world` the object's
    /// placement now.
    pub fn local(&self, world: DAffine3) -> Vec<Vec3> {
        let back = world.inverse();
        self.positions()
            .iter()
            .map(|p| back.transform_point3(*p).as_vec3())
            .collect()
    }

    /// A frame begins, at the end of which the object is at `world` and has
    /// the shape `mesh`: the pinned vertices go there a step at a time.
    pub fn begin(&mut self, mesh: &MeshData, world: DAffine3) {
        std::mem::swap(&mut self.from, &mut self.to);
        let shape = mesh.positions();
        if shape.len() != self.to.len() {
            self.to.clone_from(&self.from);
            return;
        }
        for (to, i) in self.to.iter_mut().zip(&self.weave.order) {
            *to = world.transform_point3(shape[*i as usize].as_dvec3());
        }
    }

    /// Finds what it may touch in the coming step, while the colliders are
    /// still where they were.
    pub fn look(&mut self, step: &Step, colliders: &[&Collider]) {
        let (x, v, pinned) = (&self.x, &self.v, &self.weave.pinned);
        let Step { dt, gravity, .. } = *step;
        self.touches
            .par_iter_mut()
            .with_min_len(SHARE)
            .enumerate()
            .for_each_init(Vec::new, |room, (i, t)| {
                *t = if pinned[i] || colliders.is_empty() {
                    Touch::default()
                } else {
                    let by = (v.at(i) + gravity * dt) * dt;
                    Touch::look(x.at(i), by, step.done, colliders, room)
                };
            });
    }

    /// Takes a step, the colliders now where they will be at its end.
    pub fn step(&mut self, step: &Step, colliders: &[&Collider]) {
        for (i, seen) in self.seen.iter_mut().enumerate() {
            *seen = self.x.at(i);
        }
        let Step { dt, gravity, .. } = *step;
        if !colliders.is_empty() {
            self.touches
                .par_iter_mut()
                .with_min_len(SHARE)
                .for_each(|t| t.place(colliders, dt));
        }
        if let Some(layers) = &mut self.layers {
            let v = &self.v;
            let goal: Vec<DVec3> = self
                .seen
                .iter()
                .enumerate()
                .map(|(i, x)| *x + (v.at(i) + gravity * dt) * dt)
                .collect();
            layers.find(&self.weave, &self.seen, &goal);
        }
        self.crease();
        let (weave, seen) = (&self.weave, &self.seen);
        self.facing
            .par_iter_mut()
            .with_min_len(SHARE)
            .enumerate()
            .for_each(|(i, way)| *way = ribs::facing(weave, i, |j| seen[j as usize]));

        let n = self.x.len();
        let parts = step.parts.max(1);
        let (plan, stages) = self.plan(parts);
        self.back ^= parts % 2 == 1;
        let h = dt / f64::from(parts);
        let work = Work {
            h,
            per: 1.0 / (h * h),
            of: 1.0 / f64::from(parts),
            keep: (1.0 - self.damping).powf(h),
            gravity,
            step: *step,
        };
        let this = &*self;
        let cores = if n < ALONE {
            1
        } else {
            rayon::current_num_threads()
        };
        plan.run(cores, |stage, run| {
            let done = (stage / stages.len() + 1) as f64 * work.of;
            match stages[stage % stages.len()] {
                Stage::Go => run.for_each(|i| this.go(i, &work, done)),
                Stage::Unbend => run.for_each(|e| this.unbend(e, work.per)),
                Stage::Draw => run.for_each(|e| this.draw(e, work.per)),
                Stage::Part => run.for_each(|i| {
                    if let Some(layers) = &this.layers {
                        layers.part(i, &this.x, &this.was, &this.weave.light);
                    }
                }),
                Stage::Stay => run.for_each(|i| this.stay(i, &work, done)),
            }
        });
        self.keep_out(dt, colliders);
        if let Some(layers) = &mut self.layers {
            layers.settle(&self.x, &self.seen);
        }
    }

    /// The stages of a step in `parts`, and what each of a part's is.
    fn plan(&self, parts: u32) -> (Plan, Vec<Stage>) {
        let n = self.x.len();
        let mut plan = Plan::default();
        let mut stages = Vec::new();
        for part in 0..parts {
            stages.clear();
            plan.stage(0..n);
            stages.push(Stage::Go);
            for run in &self.weave.ribs_at_once {
                plan.stage(run.clone());
                stages.push(Stage::Unbend);
            }
            if !self.weave.ribs_left.is_empty() {
                plan.in_order(self.weave.ribs_left.clone());
                stages.push(Stage::Unbend);
            }
            // There one time and back the next, so as to favour none.
            let colours = &self.weave.colours;
            let back = self.back ^ (part % 2 == 1);
            for k in 0..colours.len() {
                let c = if back { colours.len() - 1 - k } else { k };
                plan.stage(colours[c].clone());
                stages.push(Stage::Draw);
            }
            plan.in_order(self.weave.odd.clone());
            stages.push(Stage::Draw);
            if self.layers.is_some() {
                plan.stage(0..n);
                stages.push(Stage::Part);
            }
            plan.stage(0..n);
            stages.push(Stage::Stay);
        }
        (plan, stages)
    }

    /// Vertex `i` goes where its speed, and what bends it, take it.
    fn go(&self, i: usize, work: &Work, done: f64) {
        let x = self.was.at(i);
        if self.weave.pinned[i] {
            let through = work.step.done - work.step.part * (1.0 - done);
            self.x.put(i, self.from[i].lerp(self.to[i], through));
            return;
        }
        let v = self.v.at(i) * work.keep + work.gravity * work.h;
        // Each of its row pulls it to where the sheet is flat. All of them
        // are moved at once, from where they were, and so by no more than
        // half as far as would be best for one alone.
        let (mut sum, mut total) = (self.crease_push[i], 0.0);
        for &(j, q) in self.weave.folds.row(i) {
            sum -= (self.was.at(j as usize) - x) * q;
            total -= q;
        }
        let bend = sum / (self.weave.mass[i] * work.per + 2.0 * total.max(0.0));
        self.x.put(i, x + v * work.h + bend);
    }

    /// Rib `e` puts the vertex between its ends back to where it is between
    /// them at rest.
    #[inline]
    fn unbend(&self, e: usize, per: f64) {
        let r = &self.weave.ribs[e];
        let [a, i, b] = r.ends.map(|i| i as usize);
        let light = |i: usize| self.weave.light[i];
        let (xa, xi, xb) = (self.x.at(a), self.x.at(i), self.x.at(b));
        let (wa, wb) = (1.0 - r.along, r.along);
        let up = self.facing[i];
        let off = (xi - xa * wa - xb * wb).dot(up) - r.bent;
        let heavy = light(i) + light(a) * wa * wa + light(b) * wb * wb;
        let push = up * (off / (heavy + r.give * per).max(1e-300));
        self.x.put(a, xa + push * (wa * light(a)));
        self.x.put(i, xi - push * light(i));
        self.x.put(b, xb + push * (wb * light(b)));
    }

    /// Thread `e` draws its ends to its own length.
    #[inline]
    fn draw(&self, e: usize, per: f64) {
        let t = &self.weave.threads[e];
        let [a, b] = t.ends.map(|i| i as usize);
        let (la, lb) = (self.weave.light[a], self.weave.light[b]);
        let (xa, xb) = (self.x.at(a), self.x.at(b));
        let d = xb - xa;
        let long = d.length();
        if long < 1e-12 {
            return;
        }
        let mut off = long - t.length;
        if off < 0.0 {
            if t.push <= 0.0 {
                return;
            }
            off *= t.push;
        }
        let pull = d * (off / (long * (la + lb + t.give * per)));
        self.x.put(a, xa + pull * la);
        self.x.put(b, xb - pull * lb);
    }

    /// Vertex `i` stays where it may be, and how fast it went is taken.
    fn stay(&self, i: usize, work: &Work, done: f64) {
        let was = self.was.at(i);
        let mut to = self.x.at(i);
        if !self.weave.pinned[i] {
            if let Some(layers) = &self.layers {
                to += layers.moved(i);
            }
            // No further from a pin than there is cloth to it.
            for t in self.weave.tethers.row(i) {
                let off = to - self.x.at(t.pin as usize);
                let far = off.length();
                if far > t.length {
                    to -= off * (1.0 - t.length / far);
                }
            }
            to = self.touches[i].hold(to, was, work.of, done);
            self.x.put(i, to);
        }
        self.v.put(i, (to - was) / work.h);
        self.was.put(i, to);
    }

    /// What the creases that are there at rest push with.
    fn crease(&mut self) {
        if self.weave.creases.is_empty() {
            return;
        }
        let (weave, x) = (&self.weave, &self.x);
        self.crease_push
            .par_iter_mut()
            .with_min_len(SHARE)
            .enumerate()
            .for_each(|(i, push)| {
                *push = weave
                    .creased
                    .row(i)
                    .iter()
                    .map(|(e, k)| {
                        let c = &weave.creases[*e as usize];
                        let n = facing(c.ends.map(|j| x.at(j as usize)));
                        n * (c.stiffness * c.weights[*k as usize] * c.bent)
                    })
                    .sum();
            });
    }

    /// Nothing that ended up on the wrong side of a collider stays there.
    fn keep_out(&mut self, dt: f64, colliders: &[&Collider]) {
        if colliders.is_empty() {
            return;
        }
        let this = &*self;
        (0..this.x.len())
            .into_par_iter()
            .with_min_len(SHARE)
            .for_each_init(Vec::new, |room, i| {
                if this.weave.pinned[i] {
                    return;
                }
                let x = this.x.at(i);
                let to = this.touches[i].keep_out(this.seen[i], x, colliders, room);
                if to != x {
                    this.x.put(i, to);
                    this.was.put(i, to);
                    this.v.put(i, this.v.at(i) + (to - x) / dt);
                }
            });
    }
}

/// Takes `cloths` through a frame of `dt` seconds in so many `steps`, each of
/// so many `parts`, while the colliders go to where they are headed. A cloth
/// that is itself one of the colliders is given which: it does not touch that.
pub fn frame(
    cloths: &mut [(&mut ClothSim, Option<usize>)],
    colliders: &mut [Collider],
    dt: f64,
    (steps, parts): (u32, u32),
    gravity: DVec3,
) {
    let steps = steps.max(1);
    let but = |colliders: &[Collider], own: Option<usize>, run: &mut dyn FnMut(&[&Collider])| {
        let others = colliders.iter().enumerate();
        let others = others.filter(|(k, _)| Some(*k) != own).map(|(_, c)| c);
        run(&others.collect::<Vec<_>>());
    };
    let mut here: Vec<(&mut ClothSim, Option<usize>)> = Vec::new();
    for (cloth, own) in cloths.iter_mut() {
        let mut done = false;
        but(colliders, *own, &mut |others| {
            done = cloth.frame_away(&away::Frame {
                seconds: dt,
                steps,
                parts,
                gravity,
                colliders: others,
            });
        });
        if !done {
            here.push((cloth, *own));
        }
    }
    if here.is_empty() {
        colliders.iter_mut().for_each(|c| c.go(1.0));
        return;
    }
    for k in 1..=steps {
        let step = Step {
            dt: dt / f64::from(steps),
            part: 1.0 / f64::from(steps),
            done: f64::from(k) / f64::from(steps),
            parts,
            gravity,
        };
        for (cloth, own) in here.iter_mut() {
            but(colliders, *own, &mut |others| cloth.look(&step, others));
        }
        for c in colliders.iter_mut() {
            c.go(step.done);
        }
        for (cloth, own) in here.iter_mut() {
            but(colliders, *own, &mut |others| cloth.step(&step, others));
        }
    }
}

/// What a part of a step is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Every vertex goes where it is going.
    Go,
    /// A colour of ribs unbends.
    Unbend,
    /// A colour of threads draws its ends.
    Draw,
    /// What is too near itself is parted.
    Part,
    /// Every vertex stays where it may be.
    Stay,
}

/// A step's numbers.
#[derive(Clone, Copy, Debug)]
struct Work {
    /// The seconds of a part, and one over their square.
    h: f64,
    per: f64,
    /// How much of the step a part is.
    of: f64,
    /// What of its speed a vertex keeps.
    keep: f64,
    gravity: DVec3,
    step: Step,
}

#[cfg(test)]
mod tests;
