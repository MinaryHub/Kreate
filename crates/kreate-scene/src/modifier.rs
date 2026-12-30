//! The modifier stack: an object's geometry as a function of its datablock.
//!
//! Three modifiers, applied in order, and that is deliberate. The point of this
//! module is not the features — mirror, subdivision and array are each a few
//! hundred lines in `kreate-mesh` — it is to force the separation between the
//! mesh a user *edits* and the mesh that gets *drawn* to exist while the
//! codebase is still small enough to change. Without it every operator, every
//! renderer path and every picking query quietly assumes "the mesh on screen is
//! the mesh in the document", and by the time a modifier makes that false there
//! are hundreds of call sites saying so.
//!
//! # The cache does not live in the document
//!
//! It would be natural to hang the evaluated mesh off `Document`. It is wrong:
//! `Document` is cloned for every undo snapshot and *restored* from one, so a
//! cache inside it travels backwards in time along with the geometry. The cache
//! therefore lives here, is owned by the application, and takes the document as
//! an argument.
//!
//! # An evaluated scene is a function of the document *and the time*
//!
//! §2.4's decision, made here while there is nothing animated to break. The
//! evaluated mesh for an object is not a function of the document alone: as
//! soon as one modifier reads the clock — a wave, a build, anything driven — it
//! is a function of `(document, time)`, and the immutable snapshot the renderer
//! draws is that pair's result.
//!
//! Adding that later is not a field. It is every evaluation path, every cache,
//! and every operator context that had assumed the signature — which is why
//! §5's fourth risk is the only one it calls fatal, and why [`EvalCtx`] exists
//! before anything reads it.
//!
//! **The memory trap, decided with it.** Caching a result per frame is a copy
//! of the mesh per frame: scrubbing a hundred frames of a subdivided model is a
//! hundred subdivided models. So the cache holds *one* time. A stack that does
//! not read the clock keeps its entry across a time change — which is every
//! stack today, so scrubbing a scene with no animation in it costs nothing —
//! and anything wanting several frames at once asks for them explicitly, which
//! is what a bake is.
//!
//! # Keyed on the input handle and the stack, not on the object
//!
//! An entry is looked up by the identity of its input `Arc` plus the stack that
//! was applied to it. Two linked duplicates with the same stack therefore share
//! one evaluated mesh — one evaluation, one GPU upload — exactly as two linked
//! duplicates with *no* stack share the datablock itself. Keying on `ObjectId`
//! would evaluate the same thing once per object and turn a thousand instances
//! back into a thousand meshes.
//!
//! The stack is compared for equality rather than hashed. A parameter hash is
//! smaller, but a collision shows the user the wrong geometry for no visible
//! reason, and a stack is a handful of numbers — there is nothing to save.

use std::sync::Arc;

use kreate_math::SceneTime;
use kreate_mesh::modifiers::{
    array, bevel, decimate, displace, mirror, screw, shrinkwrap, simple_deform, solidify,
    subdivide, triangulate, weighted_normal, weld, ArrayParams, BevelParams, BooleanOp,
    DecimateParams, DisplaceParams, MirrorParams, ScrewParams, ShrinkwrapParams,
    SimpleDeformParams, SolidifyParams, SubdivideParams, WeightedNormalParams, WeldParams,
};
use kreate_mesh::MeshData;
use kreate_reflect::Uid;

use crate::document::{Document, ObjectId};
use crate::feature::Feature;
use crate::physics::hair::{look::Coat, Hang};
use crate::physics::ParticleKind;

/// Everything an evaluation depends on besides its input geometry.
///
/// The time, at first, and the whole reason the struct exists rather than a bare
/// parameter: the next thing to go in here — a dependency graph's view of the
/// scene, a random seed, a resolution the viewport wants and the renderer does
/// not — goes in without touching a caller. A `time: f64` argument threaded
/// through by hand would need every one of them changed again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EvalCtx {
    /// When the scene is.
    ///
    /// See [`SceneTime`] for why this is not an `f64`: a bare number is either a
    /// frame or a quantity of seconds, and a modifier reading it as one while a
    /// curve wrote the other is off by the frame rate.
    pub time: SceneTime,
    /// The object being sculpted, whose active shape key is what is worked on
    /// and is shown turned all the way up, whatever its value: see
    /// [`crate::stance`]. `None` for a picture, a file, or anything else that
    /// is to have the scene as it is.
    pub shaping: Option<ObjectId>,
    /// Whether the selected objects are shown without the hair that grows on
    /// them: their surface is what is being worked on, and it would hide it.
    pub bare: bool,
}

impl EvalCtx {
    /// The context for a still scene at the first frame.
    ///
    /// What a script, a test, an importer or an exporter has. Named rather than
    /// spelled `Default::default()` at fifty call sites, so that the day
    /// something else joins `time` it is obvious which of those fifty meant
    /// "the beginning" and which meant "I had nothing to pass".
    pub fn still() -> Self {
        Self::default()
    }

    pub fn at(time: SceneTime) -> Self {
        Self {
            time,
            shaping: None,
            bare: false,
        }
    }
}

/// One modifier and its parameters.
///
/// An enum rather than a boxed trait: the set is closed, small, and needs to be
/// serialisable, comparable and copyable. A trait object would need each of
/// those bolted back on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModifierKind {
    Mirror(MirrorParams),
    Subdivide(SubdivideParams),
    Array(ArrayParams),
    Solidify(SolidifyParams),
    Bevel(BevelParams),
    /// Combined with another object's mesh — the one thing in the stack that
    /// reads beyond its own input, so the cache keys it on that object too.
    Boolean(BooleanModifier),
    /// Copies set along another object's edges or sketch lines; read as a
    /// boolean reads its cutter.
    PathArray(PathArrayModifier),
    /// Every face cut into triangles.
    Triangulate,
    /// Vertices closer than a distance merged.
    Weld(WeldParams),
    /// Vertices pushed along their normals, roughened by noise.
    Displace(DisplaceParams),
    /// Twisted, bent, tapered or stretched along an axis.
    SimpleDeform(SimpleDeformParams),
    /// The mesh's edges swept round an axis, rising by a pitch.
    Screw(ScrewParams),
    /// Fewer triangles, the shape kept.
    Decimate(DecimateParams),
    /// Every vertex moved onto another object's surface; read as a boolean
    /// reads its cutter.
    Shrinkwrap(ShrinkwrapModifier),
    /// Area- and angle-weighted split normals written to `CUSTOM_NORMAL`.
    WeightedNormal(WeightedNormalParams),
    /// A wall opened for the doors and windows set in it: those that hang
    /// from the object. Found each time rather than listed, so one moved,
    /// resized, copied or deleted takes its hole with it.
    Openings,
    /// A modifier that moves the mesh according to the clock.
    ///
    /// Exists so that the cache's time-keyed path can be driven, and only in a
    /// test build. Nothing in the shipped set reads the clock yet, which leaves
    /// the two lines §2.4's memory decision lives in — record the time, and
    /// replace the previous instant's entry rather than joining it —
    /// unreachable. A test that could only inspect the *shape* of the cache key
    /// would report success while the thing that stops a mesh accumulating per
    /// frame went unexercised.
    ///
    /// It does what the first real one will: translates by an amount that
    /// depends on the time, so "did this re-evaluate" is answerable by looking
    /// at where the vertices are.
    #[cfg(test)]
    Drift(f32),
}

impl ModifierKind {
    /// The stable identifier, for keymaps, scripting and the file format.
    pub fn id(&self) -> &'static str {
        match self {
            ModifierKind::Mirror(_) => "mirror",
            ModifierKind::Subdivide(_) => "subdivide",
            ModifierKind::Array(_) => "array",
            ModifierKind::Solidify(_) => "solidify",
            ModifierKind::Bevel(_) => "bevel",
            ModifierKind::Boolean(_) => "boolean",
            ModifierKind::PathArray(_) => "path_array",
            ModifierKind::Triangulate => "triangulate",
            ModifierKind::Weld(_) => "weld",
            ModifierKind::Displace(_) => "displace",
            ModifierKind::SimpleDeform(_) => "simple_deform",
            ModifierKind::Screw(_) => "screw",
            ModifierKind::Decimate(_) => "decimate",
            ModifierKind::Shrinkwrap(_) => "shrinkwrap",
            ModifierKind::WeightedNormal(_) => "weighted_normal",
            ModifierKind::Openings => "openings",
            #[cfg(test)]
            ModifierKind::Drift(_) => "drift",
        }
    }

    /// The other object it reads: what a boolean cuts with, a path, a target.
    pub fn reads(&self) -> Option<Uid> {
        match self {
            ModifierKind::Boolean(b) => Some(b.operand),
            ModifierKind::PathArray(p) => Some(p.path),
            ModifierKind::Shrinkwrap(s) => Some(s.target),
            _ => None,
        }
    }

    /// The translation key for the user-visible name.
    ///
    /// Never the name itself: a bare string here is exactly what the CI gate
    /// forbids, and a modifier's name is on screen whenever its panel is.
    pub fn name_key(&self) -> &'static str {
        match self {
            ModifierKind::Mirror(_) => "modifier-mirror",
            ModifierKind::Subdivide(_) => "modifier-subdivide",
            ModifierKind::Array(_) => "modifier-array",
            ModifierKind::Solidify(_) => "modifier-solidify",
            ModifierKind::Bevel(_) => "modifier-bevel",
            ModifierKind::Boolean(_) => "modifier-boolean",
            ModifierKind::PathArray(_) => "modifier-path-array",
            ModifierKind::Triangulate => "modifier-triangulate",
            ModifierKind::Weld(_) => "modifier-weld",
            ModifierKind::Displace(_) => "modifier-displace",
            ModifierKind::SimpleDeform(_) => "modifier-simple-deform",
            ModifierKind::Screw(_) => "modifier-screw",
            ModifierKind::Decimate(_) => "modifier-decimate",
            ModifierKind::Shrinkwrap(_) => "modifier-shrinkwrap",
            ModifierKind::WeightedNormal(_) => "modifier-weighted-normal",
            ModifierKind::Openings => "modifier-openings",
            #[cfg(test)]
            ModifierKind::Drift(_) => "modifier-drift",
        }
    }

    /// Whether this modifier's result changes when the clock does.
    ///
    /// `false` for all three of them, and that is not a placeholder: a mirror,
    /// a subdivision and an array are functions of their input and their
    /// parameters and nothing else. Asking the question is what lets the cache
    /// keep their results across a time change, so scrubbing a scene with no
    /// animation in it re-evaluates nothing.
    ///
    /// The day a modifier reads the clock, this returns `true` for it and the
    /// cache does the right thing without being told again.
    pub fn depends_on_time(&self) -> bool {
        match self {
            ModifierKind::Mirror(_)
            | ModifierKind::Subdivide(_)
            | ModifierKind::Array(_)
            | ModifierKind::Solidify(_)
            | ModifierKind::Bevel(_)
            | ModifierKind::Boolean(_)
            | ModifierKind::PathArray(_)
            | ModifierKind::Triangulate
            | ModifierKind::Weld(_)
            | ModifierKind::Displace(_)
            | ModifierKind::SimpleDeform(_)
            | ModifierKind::Screw(_)
            | ModifierKind::Decimate(_)
            | ModifierKind::Shrinkwrap(_)
            | ModifierKind::WeightedNormal(_)
            | ModifierKind::Openings => false,
            #[cfg(test)]
            ModifierKind::Drift(_) => true,
        }
    }

    fn apply(&self, input: &MeshData, ctx: &EvalCtx, operands: &[Operand]) -> MeshData {
        // Taken and not read, by every modifier that ships so far. The
        // parameter is the point: it is the one place a time-dependent modifier
        // needs it, and threading it through afterwards is the change §5 calls
        // fatal.
        let _ = ctx;
        match self {
            ModifierKind::Mirror(p) => mirror(input, p),
            ModifierKind::Subdivide(p) => subdivide(input, p),
            ModifierKind::Array(p) => array(input, p),
            ModifierKind::Solidify(p) => solidify(input, p),
            ModifierKind::Bevel(p) => bevel(input, p),
            ModifierKind::Triangulate => triangulate(input),
            ModifierKind::Weld(p) => weld(input, p),
            ModifierKind::Displace(p) => displace(input, p),
            ModifierKind::SimpleDeform(p) => simple_deform(input, p),
            ModifierKind::Screw(p) => screw(input, p),
            ModifierKind::Decimate(p) => decimate(input, p),
            ModifierKind::WeightedNormal(p) => weighted_normal(input, p),
            ModifierKind::Openings => opened(input, operands),
            ModifierKind::Shrinkwrap(m) => match operands.iter().find(|o| o.uid == m.target) {
                Some(operand) => {
                    let mut target = (*operand.mesh).clone();
                    for p in target.positions_mut() {
                        *p = operand.to_local.transform_point3(p.as_dvec3()).as_vec3();
                    }
                    shrinkwrap(input, &target, &m.params)
                }
                None => input.clone(),
            },
            ModifierKind::Boolean(b) => match operands.iter().find(|o| o.uid == b.operand) {
                Some(operand) => {
                    let mut cutter = (*operand.mesh).clone();
                    for p in cutter.positions_mut() {
                        *p = operand.to_local.transform_point3(p.as_dvec3()).as_vec3();
                    }
                    boolean_or_input(input, &cutter, b.op)
                }
                // Nothing to combine with — no object picked yet, or it is
                // gone: the input as it was, not nothing.
                None => input.clone(),
            },
            ModifierKind::PathArray(m) => {
                let Some(operand) = operands.iter().find(|o| o.uid == m.path) else {
                    return input.clone();
                };
                let points: Vec<kreate_math::Vec3> = operand
                    .mesh
                    .positions()
                    .iter()
                    .map(|p| operand.to_local.transform_point3(p.as_dvec3()).as_vec3())
                    .collect();
                let mut edges: Vec<[u32; 2]> = operand.mesh.edges().to_vec();
                edges.extend(operand.lines.iter().copied());
                match kreate_mesh::modifiers::path_chain(&points, &edges) {
                    Some((path, closed)) => {
                        kreate_mesh::modifiers::path_array(input, &path, closed, &m.params)
                    }
                    None => input.clone(),
                }
            }
            #[cfg(test)]
            ModifierKind::Drift(per_second) => {
                let mut moved = input.clone();
                let offset = *per_second * ctx.time.seconds() as f32;
                for p in moved.positions_mut() {
                    p.x += offset;
                }
                moved
            }
        }
    }
}

/// Whether an object is a door or a window, by the line that made it.
pub fn is_opening(object: &crate::document::Object) -> bool {
    object
        .generator
        .as_deref()
        .is_some_and(|line| line.contains(".add_door(") || line.contains(".add_window("))
}

/// Whether an object is a wall or a room, by the line that made it.
pub fn is_wall(object: &crate::document::Object) -> bool {
    object
        .generator
        .as_deref()
        .is_some_and(|line| line.contains(".add_wall(") || line.contains(".add_room("))
}

/// Whether an object is a floor slab, a room's own floor and ceiling too, by
/// the line that made it.
pub fn is_slab(object: &crate::document::Object) -> bool {
    object
        .generator
        .as_deref()
        .is_some_and(|line| line.contains(".add_slab("))
}

/// Whether an object is a stair, by the line that made it.
pub fn is_stairs(object: &crate::document::Object) -> bool {
    object
        .generator
        .as_deref()
        .is_some_and(|line| line.contains(".add_stairs("))
}

/// The room over a step that a head needs: the floor over a stair is open
/// from the step that has less.
const HEADROOM: f32 = 2.1;

/// The pieces of a floor that a stair coming up to it, or through it, needs
/// out of the way, in the stair's own space, and from where to where up; none
/// for one that stands on it or ends below it.
fn stairwell_of(
    slab: &MeshData,
    stairs: &MeshData,
    to_slab: &kreate_math::DAffine3,
) -> Vec<(Vec<kreate_math::Vec2>, f32, f32)> {
    let to_stairs = to_slab.inverse();
    // Level floors and stairs that stand up.
    if to_slab
        .transform_vector3(kreate_math::DVec3::Z)
        .normalize_or_zero()
        .z
        < 0.999
    {
        return Vec::new();
    }
    let b = slab.bounds();
    let up = |z: f32| {
        to_stairs
            .transform_point3(kreate_math::DVec3::Z * f64::from(z))
            .z as f32
    };
    let (low, high) = (up(b.min.z), up(b.max.z));
    let s = stairs.bounds();
    if s.min.z > low - 0.5 {
        return Vec::new();
    }
    let ground = kreate_mesh::arch::stairwell(stairs, low - 0.05);
    let arrives = !ground.is_empty();
    if !arrives {
        return Vec::new();
    }
    kreate_mesh::arch::stairwell(stairs, (low - HEADROOM).max(s.min.z + 0.02))
        .into_iter()
        .map(|p| (p, low - 0.02, high + 0.02))
        .collect()
}

/// How far apart two walls may stand and be one to go through: what is left
/// between two rooms put side by side.
const AGAINST: f64 = 0.05;
/// What is thicker than this the way a door goes is not a wall seen across,
/// but one met end on, or a block.
const THICKEST: f64 = 0.6;

/// From where to where along a door's own Y a wall stands against the wall
/// that door is in, `None` where none does. `lo` and `hi` are the door's
/// hole in its own space, `to_wall` takes that space to the wall's.
fn against(
    wall: &MeshData,
    (lo, hi): (kreate_math::Vec3, kreate_math::Vec3),
    to_wall: &kreate_math::DAffine3,
) -> Option<(f32, f32)> {
    use kreate_math::DVec3;
    let (lo, hi) = (lo.as_dvec3(), hi.as_dvec3());
    let to_door = to_wall.inverse();
    let points: Vec<DVec3> = wall
        .positions()
        .iter()
        .map(|p| to_door.transform_point3(p.as_dvec3()))
        .collect();
    let reach = (lo.y - AGAINST, hi.y + AGAINST);
    let mut found: Option<(f64, f64)> = None;
    // Looked for at a few places of the hole: a wall may end part of the way
    // along it, or stop short of its head.
    for across in [0.07, 0.31, 0.52, 0.73, 0.93] {
        for up in [0.11, 0.53, 0.91] {
            let (x, z) = (lo.x + (hi.x - lo.x) * across, lo.z + (hi.z - lo.z) * up);
            // Where the line through here goes into something, and out again.
            let mut met: Vec<(f64, i32)> = Vec::new();
            for face in wall.faces() {
                for k in 1..face.len().saturating_sub(1) {
                    let [a, b, c] = [face[0], face[k], face[k + 1]].map(|v| points[v as usize]);
                    let turn = |p: DVec3, q: DVec3| (p.x - x) * (q.z - z) - (p.z - z) * (q.x - x);
                    let (u, v, w) = (turn(b, c), turn(c, a), turn(a, b));
                    let inside = (u > 0.0 && v > 0.0 && w > 0.0) || (u < 0.0 && v < 0.0 && w < 0.0);
                    if inside {
                        let y = (a.y * u + b.y * v + c.y * w) / (u + v + w);
                        met.push((y, if u > 0.0 { 1 } else { -1 }));
                    }
                }
            }
            // In before out, so that what touches is one piece.
            met.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
            let (mut deep, mut from) = (0, 0.0);
            for (y, step) in met {
                if deep == 0 {
                    from = y;
                }
                deep += step;
                if deep == 0 && from <= reach.1 && y >= reach.0 && y - from <= THICKEST {
                    let (a, b) = found.unwrap_or((from, y));
                    found = Some((a.min(from), b.max(y)));
                }
            }
        }
    }
    found.map(|(a, b)| (a as f32, b as f32))
}

/// `input` with a hole for each door and window among `operands`.
fn opened(input: &MeshData, operands: &[Operand]) -> MeshData {
    let mut wall = input.clone();
    let foot = input
        .positions()
        .iter()
        .map(|p| p.z)
        .fold(f32::INFINITY, f32::min);
    for o in operands.iter().filter(|o| o.opening == Opening::Stairs) {
        for (mut outline, low, high) in stairwell_of(input, &o.mesh, &o.to_local) {
            // A hair past the treads: side by side they would share a plane
            // with the floor's edge, and two pieces with each other.
            let middle = outline.iter().copied().sum::<kreate_math::Vec2>() / outline.len() as f32;
            for p in &mut outline {
                *p += (*p - middle).signum() * 0.002;
            }
            let mut cutter = kreate_mesh::arch::Pieces::default();
            cutter.prism_z(&outline, low, high, 0);
            let mut cutter = cutter.finish();
            for p in cutter.positions_mut() {
                *p = o.to_local.transform_point3(p.as_dvec3()).as_vec3();
            }
            wall = boolean_or_input(&wall, &cutter, BooleanOp::Difference);
        }
    }
    let of_walls = |o: &&Operand| matches!(o.opening, Opening::Own | Opening::Against);
    for o in operands.iter().filter(of_walls) {
        let Some((mut lo, mut hi)) = kreate_mesh::arch::opening(&o.mesh) else {
            continue;
        };
        if o.opening == Opening::Against {
            // Just through this wall, wherever by the other one it stands.
            let Some((from, to)) = against(input, (lo, hi), &o.to_local) else {
                continue;
            };
            lo.y = from - 0.02;
            hi.y = to + 0.02;
        } else {
            // Through a wall somewhat thicker than the frame, and short of
            // the one across the room.
            let past = (hi.y - lo.y) * 0.5 + 0.02;
            lo.y -= past;
            hi.y += past;
        }
        // One that stands on the wall's foot goes through it: two faces in
        // one plane leave a boolean to guess.
        let sill = o.to_local.transform_point3(lo.as_dvec3()).z as f32;
        if (sill - foot).abs() < 0.002 {
            lo.z -= 0.005;
        }
        let mut cutter = kreate_mesh::arch::Pieces::default();
        cutter.cuboid(lo, hi, 0);
        let mut cutter = cutter.finish();
        for p in cutter.positions_mut() {
            *p = o.to_local.transform_point3(p.as_dvec3()).as_vec3();
        }
        wall = boolean_or_input(&wall, &cutter, BooleanOp::Difference);
    }
    wall
}

/// A boolean modifier's settings: the other object, by its identity so a
/// rename does not break it, and what to do with it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BooleanModifier {
    pub operand: Uid,
    pub op: BooleanOp,
}

/// A shrinkwrap's settings: the object whose surface is wrapped onto, by
/// its identity, and how.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShrinkwrapModifier {
    pub target: Uid,
    pub params: ShrinkwrapParams,
}

/// A path array's settings: the object whose edges — or sketch lines —
/// the copies follow, by its identity, and how they are set along it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PathArrayModifier {
    pub path: Uid,
    pub params: kreate_mesh::modifiers::PathArrayParams,
}

/// Another object's mesh, as a boolean reads it: its datablock, and the
/// transform from its space into the space of the object being evaluated.
/// With a sketch's lines, which are its own and not its mesh's edges, for a
/// path array.
#[derive(Clone, Debug)]
pub struct Operand {
    pub uid: Uid,
    pub mesh: Arc<MeshData>,
    pub to_local: kreate_math::DAffine3,
    pub lines: Arc<Vec<[u32; 2]>>,
    /// A door or a window that opens the object being evaluated.
    pub opening: Opening,
}

/// What an [`Operand`] is to a wall.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Opening {
    /// No door or window of it.
    #[default]
    None,
    /// Set in it.
    Own,
    /// Set in another wall that stands against it, as two rooms side by side
    /// have: to go through the one is to go through both.
    Against,
    /// A stair that comes up to a floor, or goes through it.
    Stairs,
}

impl PartialEq for Operand {
    fn eq(&self, other: &Self) -> bool {
        // A drawing's lines are made into a mesh each time they are asked
        // for, so by address they were never the same and the stack ran
        // again every frame: those, having no faces, are compared by what
        // they hold.
        let same_mesh = Arc::ptr_eq(&self.mesh, &other.mesh)
            || (self.mesh.num_faces() == 0
                && other.mesh.num_faces() == 0
                && self.mesh.positions() == other.mesh.positions());
        self.uid == other.uid
            && same_mesh
            && self.to_local == other.to_local
            && self.lines == other.lines
            && self.opening == other.opening
    }
}

/// A modifier in a stack: what it is, and whether it is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModifierInstance {
    pub kind: ModifierKind,
    /// Disabled modifiers stay in the stack. Toggling one off to see the cage
    /// underneath is the commonest thing a user does with the panel, and it must
    /// not lose the parameters.
    pub enabled: bool,
}

impl ModifierInstance {
    pub fn new(kind: ModifierKind) -> Self {
        Self {
            kind,
            enabled: true,
        }
    }
}

/// Recent booleans that gave up, by their two meshes' sizes: tried again
/// only when either changes shape, not each frame a cutter is dragged —
/// every try is seconds on the thread that draws. Bounded to 64 entries so
/// two or more failing booleans in one scene do not evict each other.
static GAVE_UP: std::sync::Mutex<Vec<[u32; 4]>> = std::sync::Mutex::new(Vec::new());
/// Whether a boolean gave up since the application last asked.
static GAVE_UP_NEWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a boolean has given up — too many faces — since the last call:
/// for the application to say so once.
pub fn take_boolean_gave_up() -> bool {
    GAVE_UP_NEWS.swap(false, std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// Set by a boolean that left its input as it was, fresh or remembered,
    /// during the one stack being evaluated: how the cache knows which
    /// object's picture is not what its stack says.
    static GAVE_UP_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A boolean, or its input unchanged when the meshes are too complex for one.
fn boolean_or_input(
    input: &MeshData,
    cutter: &MeshData,
    op: kreate_mesh::modifiers::BooleanOp,
) -> MeshData {
    let key = [
        input.num_faces(),
        input.num_verts(),
        cutter.num_faces(),
        cutter.num_verts(),
    ];
    if GAVE_UP.lock().ok().is_some_and(|g| g.contains(&key)) {
        GAVE_UP_HERE.with(|f| f.set(true));
        return input.clone();
    }
    match kreate_mesh::modifiers::boolean::try_boolean(input, cutter, op) {
        Ok(m) => m,
        Err(_) => {
            if let Ok(mut g) = GAVE_UP.lock() {
                if !g.contains(&key) {
                    if g.len() >= 64 {
                        g.remove(0);
                    }
                    g.push(key);
                }
            }
            GAVE_UP_NEWS.store(true, std::sync::atomic::Ordering::Relaxed);
            GAVE_UP_HERE.with(|f| f.set(true));
            input.clone()
        }
    }
}

/// Applies a stack to a mesh.
///
/// Linear and in order, which is not a simplification to be apologised for:
/// mirror-then-subdivide and subdivide-then-mirror are different results, and a
/// stack whose order did not matter would be hiding that from the user.
pub fn apply_stack(input: &MeshData, stack: &[ModifierInstance], ctx: &EvalCtx) -> MeshData {
    apply_stack_with(input, stack, ctx, &[])
}

/// The same, with the other objects a boolean in the stack reads.
pub fn apply_stack_with(
    input: &MeshData,
    stack: &[ModifierInstance],
    ctx: &EvalCtx,
    operands: &[Operand],
) -> MeshData {
    let mut current: Option<MeshData> = None;
    for modifier in stack.iter().filter(|m| m.enabled) {
        let next = modifier
            .kind
            .apply(current.as_ref().unwrap_or(input), ctx, operands);
        current = Some(next);
    }
    current.unwrap_or_else(|| input.clone())
}

/// The objects some shown object's enabled boolean cuts with.
///
/// The viewport draws these as wireframes, as Blender's Bool Tool sets them
/// to: a cutter drawn solid sits exactly over the hole it makes, so the one
/// thing a boolean does is the one thing that cannot be seen. Derived rather
/// than stored, so there is no display setting to save or to forget to undo —
/// switching the modifier off, or removing it, gives the cutter its surface
/// back.
pub fn boolean_cutters(doc: &Document) -> Vec<ObjectId> {
    let mut out: Vec<ObjectId> = Vec::new();
    for (id, object) in doc.objects() {
        if !doc.is_shown(id) {
            continue;
        }
        for m in object.modifiers.iter().filter(|m| m.enabled) {
            let ModifierKind::Boolean(b) = m.kind else {
                continue;
            };
            if let Some(cutter) = doc.object_by_uid(b.operand).filter(|c| *c != id) {
                if !out.contains(&cutter) {
                    out.push(cutter);
                }
            }
        }
    }
    out
}

/// The mesh `object`'s modifier at `index` would make of its datablock on its
/// own — what Apply bakes. Blender's rule: the one modifier, on the mesh as
/// stored, whatever sits below it in the stack. `None` for no such modifier.
pub fn apply_one(doc: &Document, object: ObjectId, index: usize) -> Option<MeshData> {
    let o = doc.object(object)?;
    let modifier = *o.modifiers.get(index)?;
    let input = doc.mesh(o.mesh()?)?;
    let one = [ModifierInstance {
        enabled: true,
        ..modifier
    }];
    let operands = operands_of(doc, object, &one, &mut |other| shown_base(doc, other));
    Some(apply_stack_with(input, &one, &EvalCtx::still(), &operands))
}

/// The mesh an object shows before its modifier stack: what its features
/// build, its curve as a mesh, or the mesh it holds. Built afresh — for an
/// operator that asks once; the cache has its own, kept.
///
/// What anything that reads *another* object's shape has to read: a body
/// made from sketches holds an empty mesh, and read by that it cut nothing,
/// joined as nothing and measured as nothing.
pub fn shown_base(doc: &Document, id: ObjectId) -> Option<Arc<MeshData>> {
    let o = doc.object(id)?;
    if let Some(curve) = &o.curve {
        return Some(Arc::new(curve.to_mesh()));
    }
    match crate::feature::body_of(doc, id) {
        Some(body) => Some(Arc::new(body)),
        None => doc.mesh_arc(o.mesh()?).cloned(),
    }
}

/// The other objects `id`'s booleans read, resolved now: each one's mesh and
/// where it is relative to `id`. An operand that is `id` itself, or not a mesh,
/// is left out, and its boolean passes its input through.
///
/// `base` gives an operand's shape before its own stack: a body's is what
/// its features build, not the empty mesh it holds.
fn operands_of(
    doc: &Document,
    id: ObjectId,
    stack: &[ModifierInstance],
    base: &mut dyn FnMut(ObjectId) -> Option<Arc<MeshData>>,
) -> Vec<Operand> {
    let mut out: Vec<Operand> = Vec::new();
    let to_local = doc.world_transform(id).inverse();
    for m in stack.iter().filter(|m| m.enabled) {
        let Some(uid) = m.kind.reads() else {
            continue;
        };
        if out.iter().any(|o| o.uid == uid) {
            continue;
        }
        let Some(other) = doc.object_by_uid(uid).filter(|o| *o != id) else {
            continue;
        };
        // A drawing as a path: its curves drawn as points and lines.
        if let Some(d) = doc.object(other).and_then(|o| o.drawing.as_deref()) {
            let (points, lines) = crate::feature::drawn_edges(d);
            let verts = points
                .iter()
                .map(|p| kreate_math::Vec3::new(p.x, p.y, 0.0))
                .collect();
            out.push(Operand {
                uid,
                mesh: Arc::new(MeshData::from_faces(verts, &[])),
                to_local: to_local * doc.world_transform(other),
                lines: Arc::new(lines),
                opening: Opening::None,
            });
            continue;
        }
        if doc.object(other).and_then(|o| o.mesh()).is_none() {
            continue;
        }
        let Some(mesh) = base(other) else {
            continue;
        };
        let lines = doc
            .object(other)
            .map(|o| o.sketch_lines.clone())
            .unwrap_or_default();
        out.push(Operand {
            uid,
            mesh,
            to_local: to_local * doc.world_transform(other),
            lines: Arc::new(lines),
            opening: Opening::None,
        });
    }
    if has_openings(stack) {
        for (other, opening) in openings_in(doc, id) {
            let Some((o, mesh)) = doc
                .object(other)
                .and_then(|o| Some((o, doc.mesh_arc(o.mesh()?)?)))
            else {
                continue;
            };
            out.push(Operand {
                uid: o.uid,
                mesh: mesh.clone(),
                to_local: to_local * doc.world_transform(other),
                lines: Arc::default(),
                opening,
            });
        }
    }
    out
}

/// The stairs that may come up to a floor slab: shown, under some of it.
fn stairs_under(doc: &Document, id: ObjectId) -> Vec<(ObjectId, Opening)> {
    let Some(slab) = doc.object(id).and_then(|o| doc.mesh_arc(o.mesh()?)) else {
        return Vec::new();
    };
    let to_local = doc.world_transform(id).inverse();
    doc.objects()
        .filter(|(other, o)| *other != id && is_stairs(o) && doc.is_shown(*other))
        .filter(|(other, o)| {
            let Some(stairs) = o.mesh().and_then(|m| doc.mesh_arc(m)) else {
                return false;
            };
            let place = to_local * doc.world_transform(*other);
            !stairwell_of(slab, stairs, &place).is_empty()
        })
        .map(|(other, _)| (other, Opening::Stairs))
        .collect()
}

/// The stairs a floor slab is opened for.
pub fn stairs_through(doc: &Document, id: ObjectId) -> Vec<ObjectId> {
    let opened = doc.object(id).is_some_and(|o| {
        is_slab(o)
            && !o
                .modifiers
                .iter()
                .any(|m| !m.enabled && matches!(m.kind, ModifierKind::Openings))
    });
    if !opened {
        return Vec::new();
    }
    stairs_under(doc, id)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

/// The doors and windows that open a wall: those set in it, and those set in
/// another wall near enough that they may go through this one too. Of a floor
/// slab, the stairs that come up to it.
fn openings_in(doc: &Document, id: ObjectId) -> Vec<(ObjectId, Opening)> {
    if doc.object(id).is_some_and(is_slab) {
        return stairs_under(doc, id);
    }
    let mut out = Vec::new();
    let Some(bounds) = doc
        .object(id)
        .and_then(|o| doc.mesh_arc(o.mesh()?))
        .map(|m| m.bounds())
    else {
        return out;
    };
    let mut to_local = None;
    for (other, o) in doc.objects() {
        let Some(parent) = o.parent.filter(|_| is_opening(o)) else {
            continue;
        };
        if parent == id {
            out.push((other, Opening::Own));
            continue;
        }
        let set_in = |o: &crate::document::Object| {
            let opens =
                |m: &ModifierInstance| m.enabled && matches!(m.kind, ModifierKind::Openings);
            o.modifiers.iter().any(opens)
        };
        // A hidden wall's doors go with it.
        if !doc.is_shown(other) || !doc.object(parent).is_some_and(set_in) {
            continue;
        }
        let Some(own) = o.mesh().and_then(|m| doc.mesh_arc(m)).map(|m| m.bounds()) else {
            continue;
        };
        let to_local = *to_local.get_or_insert_with(|| doc.world_transform(id).inverse());
        let place = to_local * doc.world_transform(other);
        let reach = kreate_math::Vec3::Y * AGAINST as f32;
        let mut near = kreate_math::Aabb::EMPTY;
        for i in 0..8 {
            let pick = |bit: usize, a: f32, b: f32| if i >> bit & 1 == 0 { a } else { b };
            let (lo, hi) = (own.min - reach, own.max + reach);
            let corner = kreate_math::DVec3::new(
                f64::from(pick(0, lo.x, hi.x)),
                f64::from(pick(1, lo.y, hi.y)),
                f64::from(pick(2, lo.z, hi.z)),
            );
            near = near.extend(place.transform_point3(corner).as_vec3());
        }
        if near.min.cmple(bounds.max).all() && bounds.min.cmple(near.max).all() {
            out.push((other, Opening::Against));
        }
    }
    out
}

/// The doors and windows of other walls that go through this one too.
pub fn openings_against(doc: &Document, id: ObjectId) -> Vec<ObjectId> {
    let Some(wall) = doc.object(id).and_then(|o| doc.mesh(o.mesh()?)) else {
        return Vec::new();
    };
    let to_local = doc.world_transform(id).inverse();
    openings_in(doc, id)
        .into_iter()
        .filter(|(_, opening)| *opening == Opening::Against)
        .map(|(other, _)| other)
        .filter(|other| {
            doc.object(*other)
                .and_then(|o| kreate_mesh::arch::opening(doc.mesh(o.mesh()?)?))
                .is_some_and(|hole| {
                    against(wall, hole, &(to_local * doc.world_transform(*other))).is_some()
                })
        })
        .collect()
}

/// The modifiers an object is evaluated with: its own, and for a wall that
/// another wall's door goes through, being opened for that too, which nobody
/// had to ask for; so for a floor slab a stair comes up to. One switched off
/// by hand stays off.
fn stack_of(doc: &Document, id: ObjectId) -> std::borrow::Cow<'_, [ModifierInstance]> {
    let Some(object) = doc.object(id) else {
        return Default::default();
    };
    let own = &object.modifiers;
    if !(is_wall(object) || is_slab(object))
        || own.iter().any(|m| matches!(m.kind, ModifierKind::Openings))
        || openings_in(doc, id).is_empty()
    {
        return own.as_slice().into();
    }
    let mut stack = vec![ModifierInstance::new(ModifierKind::Openings)];
    stack.extend(own.iter().cloned());
    stack.into()
}

/// Whether what `uid` shows comes of `drawing`: made from it, cut by what is,
/// or standing in what does. Not asked of `host`, the part the drawing is on.
fn comes_of(doc: &Document, uid: Uid, drawing: Uid, host: Uid) -> bool {
    let mut seen = vec![host, uid];
    let mut next = 1;
    while let Some(uid) = seen.get(next).copied() {
        next += 1;
        if uid == drawing {
            return true;
        }
        let Some(o) = doc.object_by_uid(uid).and_then(|id| doc.object(id)) else {
            continue;
        };
        let made = o.features.iter().flat_map(Feature::references);
        let read = o.modifiers.iter().filter_map(|m| m.kind.reads());
        let above = o.parent.and_then(|p| doc.object_uid(p));
        for uid in made.chain(read).chain(above) {
            if !seen.contains(&uid) {
                seen.push(uid);
            }
        }
    }
    false
}

fn has_openings(stack: &[ModifierInstance]) -> bool {
    stack
        .iter()
        .any(|m| m.enabled && matches!(m.kind, ModifierKind::Openings))
}

/// Whether any enabled modifier in a stack reads the clock.
///
/// What lets the cache keep a stack's result across a time change. False for
/// every stack that can be built today, which is why scrubbing a scene with no
/// animation in it re-evaluates nothing.
fn depends_on_time(stack: &[ModifierInstance]) -> bool {
    stack
        .iter()
        .filter(|m| m.enabled)
        .any(|m| m.kind.depends_on_time())
}

/// Whether a stack would change its input at all.
///
/// An empty stack — or one with everything switched off — must return the input
/// handle itself rather than a copy of it, so that an object with no modifiers
/// is indistinguishable from one before modifiers existed. That is what keeps
/// linked duplicates sharing a single GPU mesh.
fn is_identity(stack: &[ModifierInstance]) -> bool {
    !stack.iter().any(|m| m.enabled)
}

/// A mesh with its shape keys mixed in, and what it was mixed from.
#[derive(Clone, Debug)]
struct ShapeEntry {
    object: kreate_reflect::Uid,
    /// Held for its address: see [`Entry::_input`].
    _input: Arc<MeshData>,
    keys: Vec<crate::shape::ShapeKey>,
    output: Arc<MeshData>,
    used: u64,
}

/// A geometry graph's result, and the input and graph it was made from.
#[derive(Clone, Debug)]
struct GeoEntry {
    object: kreate_reflect::Uid,
    /// Held for its address: see [`Entry::_input`].
    _input: Arc<MeshData>,
    graph: crate::geonodes::GeoGraph,
    output: Arc<MeshData>,
    used: u64,
}

/// A body built from its features: what it depended on and what it is.
#[derive(Clone, Debug)]
struct BodyEntry {
    key: u64,
    output: Arc<MeshData>,
    used: u64,
    /// What became of each of its features: see
    /// [`crate::feature::FeatureStatus`].
    status: Vec<crate::feature::FeatureStatus>,
}

/// A body with its painted faces in their slots: see [`crate::looks`].
#[derive(Clone, Debug)]
struct LookEntry {
    /// Held for its address: see [`Entry::_input`].
    _input: Arc<MeshData>,
    faces: Vec<crate::document::FaceSlot>,
    output: Arc<MeshData>,
    used: u64,
}

/// A mesh with its simulation laid on: what it was made from and of.
#[derive(Clone, Debug)]
struct SimEntry {
    input: Arc<MeshData>,
    /// The bake it read, by address.
    cache: usize,
    /// The frame it is of, when the bake has anything for it; `None` for
    /// hair at rest, which is the same at every frame.
    frame: Option<i64>,
    physics: crate::physics::ObjectPhysics,
    /// The instance objects' meshes, and how each is turned and sized: a
    /// changed one is new particles. Held, so that a new mesh cannot be
    /// taken for an old one by landing at its address.
    instances: Vec<Option<(Arc<MeshData>, kreate_math::DTransform)>>,
    /// Which slots each system's faces are given: a material slot added to
    /// the emitter or an instance moves them.
    wears: Vec<Wears>,
    /// The emitter as nothing has bent it, for hair, and each hair system
    /// strewn over it.
    ground: Option<Arc<MeshData>>,
    coats: Vec<Option<Arc<Coat>>>,
    output: Arc<MeshData>,
    used: u64,
}

/// Which of the emitter's material slots the faces of a particle system have.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wears {
    /// All of them this one.
    One(usize),
    /// An instance's: its own, numbered from here.
    From(usize),
}

/// A skinned mesh, and the input and bone matrices it was made from.
#[derive(Clone, Debug)]
struct SkinEntry {
    object: kreate_reflect::Uid,
    input: Arc<MeshData>,
    matrices: Vec<kreate_math::DAffine3>,
    preserve_volume: bool,
    output: Arc<MeshData>,
    used: u64,
}

#[derive(Clone)]
struct Entry {
    /// What it was made from: held so that its address, the key this entry is
    /// found by, stays its own.
    _input: Arc<MeshData>,
    stack: Vec<ModifierInstance>,
    /// The other objects a boolean read, and where they were: a cutter that
    /// moves is a different result from the same stack.
    operands: Vec<Operand>,
    output: Arc<MeshData>,
    /// The time this entry was evaluated at, when its stack reads the clock.
    ///
    /// `None` for a stack that does not — which is every stack today — and that
    /// is the whole point of storing it this way rather than storing the time
    /// unconditionally. An entry with no time is valid at every time, so
    /// scrubbing a scene with no animation in it re-evaluates nothing; an entry
    /// *with* one is valid only at that instant, so scrubbing an animated scene
    /// does not accumulate a mesh per frame.
    at: Option<SceneTime>,
    /// The sweep generation this entry was last asked for.
    used: u64,
}

/// Where a drawing on a part's face was last put, and on what.
#[derive(Clone)]
struct SeatEntry {
    mesh: Arc<MeshData>,
    at: [f64; 6],
    used: u64,
}

/// Filters `operands` down to those referenced by enabled modifiers in `stack`.
fn operands_for(stack: &[ModifierInstance], operands: &[Operand]) -> Vec<Operand> {
    let mut out: Vec<Operand> = Vec::new();
    for m in stack.iter().filter(|m| m.enabled) {
        let Some(uid) = m.kind.reads() else {
            continue;
        };
        if out.iter().any(|o| o.uid == uid) {
            continue;
        }
        if let Some(op) = operands
            .iter()
            .find(|o| o.uid == uid && o.opening == Opening::None)
        {
            out.push(op.clone());
        }
    }
    if has_openings(stack) {
        let opens = |o: &&Operand| o.opening != Opening::None;
        out.extend(operands.iter().filter(opens).cloned());
    }
    out
}

/// Cached results, found by what they were made from: a mesh's address, or an
/// object's uid.
///
/// Every object of the scene is looked up at every evaluation, so one list read
/// through for each of them costs the square of the scene — in a building of
/// five thousand parts with a bevel each, longer than a frame. A mesh can be
/// keyed by its address for the reason it can be compared by it: the entry
/// holds the mesh, so nothing else can come to live there.
#[derive(Clone)]
struct Kept<E>(std::collections::HashMap<u64, Vec<E>>);

impl<E> Default for Kept<E> {
    fn default() -> Self {
        Self(Default::default())
    }
}

impl<E> Kept<E> {
    fn of(&self, key: u64) -> &[E] {
        self.0.get(&key).map(Vec::as_slice).unwrap_or_default()
    }

    fn of_mut(&mut self, key: u64) -> &mut [E] {
        self.0
            .get_mut(&key)
            .map(Vec::as_mut_slice)
            .unwrap_or_default()
    }

    fn push(&mut self, key: u64, entry: E) {
        self.0.entry(key).or_default().push(entry);
    }

    /// Keeps, of what was made from `key`, only what `keep` says.
    fn retain_of(&mut self, key: u64, keep: impl FnMut(&E) -> bool) {
        if let Some(list) = self.0.get_mut(&key) {
            list.retain(keep);
        }
    }

    fn retain(&mut self, mut keep: impl FnMut(&E) -> bool) {
        self.0.retain(|_, list| {
            list.retain(&mut keep);
            !list.is_empty()
        });
    }

    fn iter(&self) -> impl Iterator<Item = &E> {
        self.0.values().flatten()
    }

    fn len(&self) -> usize {
        self.0.values().map(Vec::len).sum()
    }
}

/// The key of what is made from `mesh`.
fn at(mesh: &Arc<MeshData>) -> u64 {
    Arc::as_ptr(mesh) as usize as u64
}

/// Evaluated meshes, kept between frames.
///
/// Owned by the application, not by the document — see the module docs. A copy
/// holds the same meshes, for a render that goes on beside the window.
#[derive(Clone, Default)]
pub struct ModifierCache {
    entries: Kept<Entry>,
    /// Intermediate prefix results (`stack[..k]` for `1 <= k < stack.len()`),
    /// kept so tweaking a tail modifier (e.g. Bevel width) reuses the evaluated
    /// upstream stack (e.g. Boolean + Subdivide) without recomputing it.
    prefixes: Kept<Entry>,
    /// Skinned meshes, one per object and input: see `ModifierCache::skinned`.
    skins: Kept<SkinEntry>,
    /// Shape-key mixes, one per object and input.
    shapes: Kept<ShapeEntry>,
    /// Geometry node results, one per object and input.
    geo: Kept<GeoEntry>,
    /// Simulation results laid on, one per object.
    sims: Kept<SimEntry>,
    /// Bodies built from their features, one per object.
    bodies: Kept<BodyEntry>,
    /// Bodies as they were when a drawing was made on them: see
    /// [`ModifierCache::seat_drawings`].
    earlier: Kept<BodyEntry>,
    /// Bodies with their painted faces in their slots.
    looks: Kept<LookEntry>,
    seats: Kept<SeatEntry>,
    /// Objects whose stack holds a boolean that gave up, as of their last
    /// evaluation: their picture is the input unchanged, and whoever asks
    /// after the scene is told so rather than left to see a cut that is
    /// not there.
    failed: Vec<ObjectId>,
    generation: u64,
    /// Counters, so "did it re-evaluate more than it had to" is answerable. It
    /// is invisible at a glance and shows up only as a stutter on a scene big
    /// enough that it is already too late to notice.
    hits: u64,
    misses: u64,
    prefix_hits: u64,
}

impl ModifierCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a boolean in the object's stack gave up at its last
    /// evaluation, so what is shown is the stack's input unchanged.
    pub fn boolean_failed(&self, id: ObjectId) -> bool {
        self.failed.contains(&id)
    }

    /// The evaluated mesh for one object, evaluating it if necessary.
    ///
    /// `None` when the object has no mesh, or references one that is not in the
    /// document.
    pub fn evaluated(
        &mut self,
        doc: &Document,
        id: ObjectId,
        ctx: &EvalCtx,
    ) -> Option<Arc<MeshData>> {
        let base = self.evaluated_base(doc, id, ctx)?;
        Some(self.simulated(doc, id, base, ctx))
    }

    /// The evaluated mesh before any simulation is laid on: what a bake
    /// starts from.
    pub fn evaluated_base(
        &mut self,
        doc: &Document,
        id: ObjectId,
        ctx: &EvalCtx,
    ) -> Option<Arc<MeshData>> {
        let object = doc.object(id)?;
        let stored = doc.mesh_arc(object.mesh()?)?;
        // A body is what its features make, not the mesh it holds; the stack
        // and the rest run on that as on any mesh.
        let built;
        let stored = if let Some(curve) = &object.curve {
            // A curve object is its curve, as a body is its features.
            built = self.curve_mesh(object.uid, curve);
            &built
        } else if object.features.is_empty() {
            stored
        } else {
            built = self.body(doc, id);
            &built
        };
        // Shape keys first, as Blender's are — under the armature and the
        // stack — and not while edit mode has a key traded into the mesh.
        let mut keys = std::borrow::Cow::Borrowed(&object.shape_keys);
        if ctx.shaping == Some(id) {
            for key in keys.to_mut() {
                if object.active_shape.as_ref() == Some(&key.name) {
                    key.value = 1.0;
                }
            }
        }
        let shaped = if object.editing_shape.is_none() && keys.iter().any(|k| k.value != 0.0) {
            self.shaped(object.uid, stored, &keys)
        } else {
            stored.clone()
        };
        let input = &shaped;
        // A mesh bound to an armature is skinned first, as Blender's Armature
        // modifier usually sits at the top of the stack, and the stack runs on
        // what the bones made of it.
        let skinned = match doc.skin_matrices(id) {
            Some((armature, matrices)) => {
                let bones = (armature, matrices);
                self.skinned(doc, object.uid, input, bones, object.preserve_volume)
            }
            None => input.clone(),
        };
        // An operand that is a body or a curve is read as what it shows,
        // from the same cache: the same handle from one frame to the next,
        // which is what the stack's own entry is found again by.
        let stack = stack_of(doc, id);
        let operands = operands_of(doc, id, &stack, &mut |other| {
            let o = doc.object(other)?;
            if let Some(curve) = &o.curve {
                Some(self.curve_mesh(o.uid, curve))
            } else if !o.features.is_empty() {
                Some(self.body(doc, other))
            } else {
                doc.mesh_arc(o.mesh()?).cloned()
            }
        });
        GAVE_UP_HERE.with(|f| f.set(false));
        let misses = self.misses;
        let stacked = self.evaluate_with(&skinned, &stack, ctx, &operands);
        // Only an evaluation that ran says anything; a hit keeps the answer.
        if self.misses != misses {
            self.failed.retain(|f| *f != id);
            if GAVE_UP_HERE.with(|f| f.get()) {
                self.failed.push(id);
            }
        }
        // Geometry nodes, after the stack, as Blender's modifier sits last.
        Some(match &object.geometry_nodes {
            Some(graph) => self.noded(object.uid, &stacked, graph),
            None => stacked,
        })
    }

    /// The evaluated rest-pose mesh: evaluates curves, CAD features, the
    /// modifier stack and geometry nodes **without** baking shape keys or
    /// armature skinning. Interchange exporters (`GLB`, `USD`) that write the
    /// skeleton and morph targets alongside the mesh must start from this so
    /// posed characters are not double-deformed.
    pub fn evaluated_rest(
        &mut self,
        doc: &Document,
        id: ObjectId,
        ctx: &EvalCtx,
    ) -> Option<Arc<MeshData>> {
        let object = doc.object(id)?;
        let stored = doc.mesh_arc(object.mesh()?)?;
        let base = if let Some(curve) = &object.curve {
            self.curve_mesh(object.uid, curve)
        } else if object.features.is_empty() {
            stored.clone()
        } else {
            self.body(doc, id)
        };
        self.stacked(doc, id, &base, &stack_of(doc, id), ctx)
    }

    /// `shown`, which is what [`ModifierCache::evaluated_base`] gives, as it is
    /// with nothing bending it: what hair is strewn over, so that it stays
    /// where it grew when the body it is on moves. `shown` itself where the
    /// two are not the same mesh in two poses.
    pub fn unbent(
        &mut self,
        doc: &Document,
        id: ObjectId,
        shown: &Arc<MeshData>,
        ctx: &EvalCtx,
    ) -> Arc<MeshData> {
        let same = |m: &MeshData| {
            m.same_topology(shown)
                || (m.num_verts() == shown.num_verts()
                    && m.num_faces() == shown.num_faces()
                    && m.corner_verts() == shown.corner_verts())
        };
        let stored = doc
            .object(id)
            .filter(|o| o.curve.is_none() && o.features.is_empty())
            .and_then(|o| doc.mesh_arc(o.mesh()?));
        if let Some(stored) = stored.filter(|m| same(m)) {
            return stored.clone();
        }
        self.evaluated_rest(doc, id, ctx)
            .filter(|m| same(m))
            .unwrap_or_else(|| shown.clone())
    }

    /// What `stack` and the object's geometry nodes make of `base`.
    fn stacked(
        &mut self,
        doc: &Document,
        id: ObjectId,
        base: &Arc<MeshData>,
        stack: &[ModifierInstance],
        ctx: &EvalCtx,
    ) -> Option<Arc<MeshData>> {
        let object = doc.object(id)?;
        let operands = operands_of(doc, id, stack, &mut |other| {
            let o = doc.object(other)?;
            if let Some(curve) = &o.curve {
                Some(self.curve_mesh(o.uid, curve))
            } else if !o.features.is_empty() {
                Some(self.body(doc, other))
            } else {
                doc.mesh_arc(o.mesh()?).cloned()
            }
        });
        let stacked = self.evaluate_with(base, stack, ctx, &operands);
        Some(match &object.geometry_nodes {
            Some(graph) => self.noded(object.uid, &stacked, graph),
            None => stacked,
        })
    }

    /// Puts every drawing made on a part's face back on that face, where the
    /// part has it now, and says how many went anywhere.
    ///
    /// The face is looked for on the part as it was when the drawing was made:
    /// with what its timeline had by then, and without what comes of the
    /// drawing itself. On the part as it is now, the nearest face to the
    /// drawing of a boss is the boss's own top: the drawing climbed onto it,
    /// the boss with the drawing, and so on at every evaluation.
    pub fn seat_drawings(&mut self, doc: &mut Document, ctx: &EvalCtx) -> usize {
        /// A drawing that moves takes along what is made from it, and the
        /// timeline has that after it. What reads another part by a modifier
        /// is on no timeline, and is right the next time round.
        const ROUNDS: usize = 3;
        let mut all = 0;
        for _ in 0..ROUNDS {
            let moved = self.seat_each(doc, ctx);
            all += moved;
            if moved == 0 {
                break;
            }
        }
        all
    }

    fn seat_each(&mut self, doc: &mut Document, ctx: &EvalCtx) -> usize {
        let mut drawings: Vec<(u64, ObjectId, ObjectId)> = Vec::new();
        for (id, o) in doc.objects() {
            let (Some(face), Some(host)) = (o.host_face, o.parent) else {
                continue;
            };
            let made = doc.object(host).into_iter().flat_map(|h| &h.features);
            let first = made
                .filter(|f| f.references().contains(&o.uid))
                .map(|f| f.order)
                .min();
            // Moved before what the drawing was made on, it is still not on
            // what is made from it.
            let until = first.map_or(face.feature_order, |f| {
                face.feature_order.min(f.saturating_sub(1))
            });
            drawings.push((until, id, host));
        }
        drawings.sort_by_key(|(until, ..)| *until);
        let mut moved = 0;
        for (until, id, host) in drawings {
            let Some(mesh) = self.then(doc, host, id, until, ctx) else {
                continue;
            };
            let Some(uid) = doc.object_uid(id).map(Uid::raw) else {
                continue;
            };
            let near =
                |a: &[f64; 6], b: &[f64; 6]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
            let now = crate::topo::seat_of(doc, id);
            let held =
                self.seats.of_mut(uid).iter_mut().find(|s| {
                    Arc::ptr_eq(&s.mesh, &mesh) && now.is_some_and(|now| near(&now, &s.at))
                });
            if let Some(held) = held {
                held.used = self.generation;
                continue;
            }
            // Of a mesh of no features nothing says how it was before.
            let any_part = doc.object(host).is_some_and(|o| o.features.is_empty());
            moved += usize::from(crate::topo::seat(doc, id, &mesh, any_part));
            let Some(at) = crate::topo::seat_of(doc, id) else {
                continue;
            };
            let used = self.generation;
            self.seats.retain_of(uid, |_| false);
            self.seats.push(uid, SeatEntry { mesh, at, used });
        }
        moved
    }

    /// `host` as it was when `drawing` was made on it: with the features its
    /// timeline had `until` then, and without what comes of the drawing.
    /// `None` with the timeline rolled back to before that.
    fn then(
        &mut self,
        doc: &Document,
        host: ObjectId,
        drawing: ObjectId,
        until: u64,
        ctx: &EvalCtx,
    ) -> Option<Arc<MeshData>> {
        let object = doc.object(host)?;
        let drawing = doc.object_uid(drawing)?;
        let of_it = |uid| comes_of(doc, uid, drawing, object.uid);
        let stack = object.modifiers.iter();
        let stack: Vec<ModifierInstance> = stack
            .filter(|m| !m.kind.reads().is_some_and(of_it))
            .copied()
            .collect();
        let features = object.features.iter().filter(|f| f.order <= until);
        let features: Vec<Feature> = features.cloned().collect();
        let whole = features.len() == object.features.len();
        let marker = doc.design.rollback;
        if features.iter().any(|f| marker.is_some_and(|r| f.order > r)) {
            return None;
        }
        if whole && stack.len() == object.modifiers.len() {
            return self.evaluated(doc, host, ctx);
        }
        let base = if let Some(curve) = &object.curve {
            self.curve_mesh(object.uid, curve)
        } else if object.features.is_empty() {
            doc.mesh_arc(object.mesh()?)?.clone()
        } else if features.is_empty() {
            return None;
        } else {
            self.body_of(doc, host, &features)
        };
        self.stacked(doc, host, &base, &stack, ctx)
    }

    /// A body with only these of its features, built or found again.
    fn body_of(&mut self, doc: &Document, id: ObjectId, features: &[Feature]) -> Arc<MeshData> {
        let built = self.bare_body_of(doc, id, features);
        self.looked(doc, id, built)
    }

    /// A body with its painted faces in their slots. Beside the body and not
    /// in it: a face painted has nothing built again.
    fn looked(&mut self, doc: &Document, id: ObjectId, built: Arc<MeshData>) -> Arc<MeshData> {
        let faces = doc.object(id).map_or(&[][..], |o| &o.looks.faces);
        if faces.is_empty() {
            return built;
        }
        let used = self.generation;
        let kept = self.looks.of_mut(at(&built)).iter_mut();
        if let Some(e) = kept.into_iter().find(|e| e.faces == faces) {
            e.used = used;
            return e.output.clone();
        }
        let mut output = MeshData::clone(&built);
        crate::looks::lay(&mut output, faces);
        let output = Arc::new(output);
        let entry = LookEntry {
            _input: built.clone(),
            faces: faces.to_vec(),
            output: output.clone(),
            used,
        };
        self.looks.push(at(&built), entry);
        output
    }

    fn bare_body_of(
        &mut self,
        doc: &Document,
        id: ObjectId,
        features: &[Feature],
    ) -> Arc<MeshData> {
        let object = doc.object(id).expect("asked for by id");
        let world = doc.world_transform(id);
        let key = crate::feature::key(doc, features, world);
        let uid = object.uid.raw();
        let used = self.generation;
        let kept = self.earlier.of_mut(uid).iter_mut().find(|e| e.key == key);
        if let Some(e) = kept {
            e.used = used;
            self.hits += 1;
            return e.output.clone();
        }
        // The whole body of a moment ago, when it has just got a feature more.
        let whole = self.bodies.of(uid).iter().find(|e| e.key == key).cloned();
        let entry = whole.unwrap_or_else(|| {
            self.misses += 1;
            let base_mesh = object.mesh().and_then(|m| doc.mesh(m));
            let (built, status) =
                crate::feature::body_with_status_base(doc, features, world, base_mesh);
            BodyEntry {
                key,
                output: Arc::new(built),
                used,
                status,
            }
        });
        let output = entry.output.clone();
        self.earlier.push(uid, BodyEntry { used, ..entry });
        output
    }

    /// `input` with the object's baked cloth vertices, particles and hair laid
    /// on, at the document's frame. See [`crate::physics`].
    fn simulated(
        &mut self,
        doc: &Document,
        id: ObjectId,
        input: Arc<MeshData>,
        ctx: &EvalCtx,
    ) -> Arc<MeshData> {
        let Some(object) = doc.object(id) else {
            return input;
        };
        let physics = &object.physics;
        // A baked liquid domain is its surface, not its box; a baked gas
        // domain is drawn as a volume, and its box not at all.
        if let Some(crate::physics::Fluid::Domain(_)) = physics.fluid {
            if let Some(surface) = doc.physics_cache.fluid_at(object.uid, doc.playback.frame) {
                return surface.clone();
            }
            if doc.physics_cache.gas_of(object.uid).is_some() {
                static NOTHING: std::sync::OnceLock<Arc<MeshData>> = std::sync::OnceLock::new();
                return NOTHING
                    .get_or_init(|| Arc::new(MeshData::from_faces(Vec::new(), &[])))
                    .clone();
            }
        }
        let bare = ctx.bare && doc.selection.contains(id);
        let grows = |s: &crate::physics::ParticleSettings| s.kind == ParticleKind::Hair && !bare;
        let shown = |s: &crate::physics::ParticleSettings| s.kind != ParticleKind::Hair || !bare;
        if physics.soft.is_none() && !physics.particles.iter().any(shown) {
            return input;
        }
        let cache = &doc.physics_cache;
        let uid = object.uid;
        let baked = cache.soft_of(uid).is_some() || cache.particles.iter().any(|t| t.object == uid);
        let frame = baked.then(|| doc.playback.frame.round() as i64);
        // A body or a curve is scattered as what it shows, as an operand is
        // read: a body made from sketches holds an empty mesh.
        let mut instance_of = |s: &crate::physics::ParticleSettings| {
            let other = doc.object_by_uid(s.instance?)?;
            let o = doc.object(other)?;
            let stored = doc.mesh_arc(o.mesh()?)?;
            let mesh = if let Some(curve) = &o.curve {
                self.curve_mesh(o.uid, curve)
            } else if !o.features.is_empty() {
                self.body(doc, other)
            } else {
                stored.clone()
            };
            Some((mesh, o.transform))
        };
        let instances: Vec<Option<(Arc<MeshData>, kreate_math::DTransform)>> =
            physics.particles.iter().map(&mut instance_of).collect();
        let same_instances = |held: &[Option<(Arc<MeshData>, kreate_math::DTransform)>]| {
            held.len() == instances.len()
                && held.iter().zip(&instances).all(|(a, b)| match (a, b) {
                    (Some((a, at)), Some((b, bt))) => Arc::ptr_eq(a, b) && at == bt,
                    (a, b) => a.is_none() && b.is_none(),
                })
        };
        let cache_key = Arc::as_ptr(cache) as usize;
        let bases = doc.particle_slot_bases(id);
        let slots = object.mesh().map_or(0, |m| doc.mesh_slots(m).len());
        let wears: Vec<Wears> = physics
            .particles
            .iter()
            .enumerate()
            .map(|(i, s)| match (s.kind, bases.get(i).copied().flatten()) {
                (ParticleKind::Hair, _) => {
                    Wears::One((s.hair_slot as usize).min(slots.saturating_sub(1)))
                }
                (_, Some(base)) if instances[i].is_some() => Wears::From(base),
                _ => Wears::One(0),
            })
            .collect();
        let hairy = physics.particles.iter().any(grows);
        let ground = hairy.then(|| self.unbent(doc, id, &input, ctx));
        let hang = Hang::new(doc.world_transform(id), &doc.physics, doc.playback.fps);
        if let Some(entry) = self.sims.of_mut(uid.raw()).iter_mut().find(|e| {
            Arc::ptr_eq(&e.input, &input)
                && e.cache == cache_key
                && e.frame == frame
                && e.physics == *physics
                && same_instances(&e.instances)
                && e.wears == wears
                && e.ground.is_some() == hairy
                && e.coats.iter().flatten().all(|c| c.hangs_by(&hang))
        }) {
            entry.used = self.generation;
            return entry.output.clone();
        }
        let now = doc.playback.frame;
        let mut mesh = (*input).clone();
        if let Some(v) = cache.soft_at(uid, now) {
            if v.len() == mesh.num_verts() as usize {
                mesh.positions_mut().copy_from_slice(v);
            }
        }
        let show_emitter = physics.particles.iter().all(|s| s.show_emitter);
        let particles_of = |i: usize| cache.particles_at(uid, i, now).map(|p| &p[..]);
        // Hair is strewn once, and again when its settings are others.
        let before = self.sims.of(uid.raw()).first();
        let coats: Vec<Option<Arc<Coat>>> = physics
            .particles
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let ground = ground.as_ref().filter(|_| grows(s))?;
                let baked = particles_of(i);
                let had = before.and_then(|e| {
                    let here = Arc::ptr_eq(e.ground.as_ref()?, ground);
                    let coat = e.coats.get(i)?.as_ref().filter(|_| here)?;
                    let as_was = e.physics.particles.get(i) == Some(s)
                        && e.frame.is_some() == frame.is_some()
                        && coat.fits(baked)
                        && coat.hangs_by(&hang);
                    Some((coat, as_was))
                });
                Some(match had {
                    Some((coat, true)) => coat.clone(),
                    _ => {
                        let had = had.map(|(coat, _)| &**coat);
                        Arc::new(Coat::new(ground, s, baked, &hang, had))
                    }
                })
            })
            .collect();
        let entry = |output: &Arc<MeshData>, used| SimEntry {
            input: input.clone(),
            cache: cache_key,
            frame,
            physics: physics.clone(),
            instances: instances.clone(),
            wears: wears.clone(),
            ground: ground.clone(),
            coats: coats.clone(),
            output: output.clone(),
            used,
        };
        // From one frame of moving hair to the next only its places change,
        // and nothing but those is made again: the renderer sees by that
        // that it needs nothing else sent.
        let moved = before.filter(|e| {
            let same = |(a, b): (&Option<Arc<Coat>>, &Option<Arc<Coat>>)| {
                matches!((a, b), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
            };
            e.physics == *physics
                && e.wears == wears
                && e.coats.len() == coats.len()
                && e.coats.iter().zip(&coats).all(same)
                && (Arc::ptr_eq(&e.input, &input) || e.input.only_positions_differ(&input))
        });
        if let Some(e) = moved {
            let mut at: Vec<kreate_math::Vec3> = Vec::new();
            if show_emitter {
                at.extend_from_slice(mesh.positions());
            }
            for (i, c) in coats.iter().enumerate() {
                if let Some(c) = c {
                    at.extend(c.points(mesh.positions(), particles_of(i)));
                }
            }
            if at.len() == e.output.num_verts() as usize {
                use kreate_mesh::attribute::{names, AttrData, Domain};
                let mut out = (*e.output).clone();
                let places = AttrData::F32x3(Arc::new(at));
                out.attributes_mut()
                    .insert(names::POSITION, Domain::Point, places);
                let output = Arc::new(out);
                let entry = entry(&output, self.generation);
                self.sims.retain_of(uid.raw(), |_| false);
                self.sims.push(uid.raw(), entry);
                return output;
            }
        }
        let mut parts: Vec<MeshData> = Vec::new();
        let mut part_wears: Vec<Wears> = Vec::new();
        for (i, (s, inst)) in physics.particles.iter().zip(&instances).enumerate() {
            if let Some(coat) = &coats[i] {
                if !coat.is_empty() {
                    parts.push(coat.mesh(mesh.positions(), particles_of(i)));
                    part_wears.push(wears[i]);
                }
                continue;
            }
            if s.kind == ParticleKind::Hair {
                continue;
            }
            // The instance as it stands — turned and sized — but not moved:
            // every particle is its own place.
            let shaped = inst.as_ref().map(|(m, t)| {
                let mut m = (**m).clone();
                for p in m.positions_mut() {
                    *p = (t.rotation * (p.as_dvec3() * t.scale)).as_vec3();
                }
                m
            });
            if let Some(p) = particles_of(i) {
                parts.push(crate::physics::particles::particle_mesh(
                    p,
                    s,
                    shaped.as_ref(),
                ));
                part_wears.push(wears[i]);
            }
        }
        let output = if parts.is_empty() {
            mesh
        } else {
            // What bends the emitter has bent it, and would be a nothing for
            // every point of the hair, a bone at a time.
            let bends = |name: &str| {
                name.starts_with(crate::skin::WEIGHT_PREFIX)
                    || kreate_mesh::attribute::names::is_shape(name)
            };
            let layers = mesh.attributes().iter().map(|l| l.name.to_string());
            for name in layers.filter(|n| bends(n)).collect::<Vec<_>>() {
                mesh.attributes_mut().remove(&name);
            }
            let mut list: Vec<kreate_mesh::edit::join::Part<'_>> = Vec::new();
            if show_emitter {
                list.push(kreate_mesh::edit::join::Part {
                    mesh: &mesh,
                    transform: kreate_math::DAffine3::IDENTITY,
                });
            }
            for m in &parts {
                list.push(kreate_mesh::edit::join::Part {
                    mesh: m,
                    transform: kreate_math::DAffine3::IDENTITY,
                });
            }
            let mut joined = kreate_mesh::edit::join::join(&list).0;
            // The join numbers each part's slots after the last part's; an
            // instance's faces are numbered where the document looks for
            // that instance's materials instead, hair wears the slot it was
            // told to, and diamonds the emitter's first.
            use kreate_mesh::attribute::{names, AttrData, Domain};
            let read = |m: &MeshData| -> Vec<i32> {
                m.attributes()
                    .get_i32(names::MATERIAL_INDEX)
                    .map(|v| v.to_vec())
                    .unwrap_or_else(|| vec![0; m.num_faces() as usize])
            };
            let mut slots: Vec<i32> = Vec::with_capacity(joined.num_faces() as usize);
            if show_emitter {
                slots.extend(read(&mesh));
            }
            for (m, wears) in parts.iter().zip(&part_wears) {
                match wears {
                    Wears::From(base) => slots.extend(read(m).iter().map(|s| s + *base as i32)),
                    Wears::One(slot) => {
                        slots.extend(std::iter::repeat_n(*slot as i32, m.num_faces() as usize));
                    }
                }
            }
            if slots.len() == joined.num_faces() as usize {
                joined.attributes_mut().insert(
                    names::MATERIAL_INDEX,
                    Domain::Face,
                    AttrData::I32(Arc::new(slots)),
                );
            }
            joined
        };
        let output = Arc::new(output);
        let entry = entry(&output, self.generation);
        self.sims.retain_of(uid.raw(), |_| false);
        self.sims.push(uid.raw(), entry);
        output
    }

    /// The graph's result for `input`, from the cache while both are the same.
    fn noded(
        &mut self,
        object: kreate_reflect::Uid,
        input: &Arc<MeshData>,
        graph: &crate::geonodes::GeoGraph,
    ) -> Arc<MeshData> {
        if let Some(entry) = self
            .geo
            .of_mut(at(input))
            .iter_mut()
            .find(|e| e.graph.same_evaluation(graph))
        {
            entry.used = self.generation;
            return entry.output.clone();
        }
        let output = graph
            .evaluate(input)
            .map(Arc::new)
            .unwrap_or_else(|| Arc::new(MeshData::empty()));
        self.geo.retain_of(at(input), |e| e.object != object);
        self.geo.push(
            at(input),
            GeoEntry {
                object,
                _input: input.clone(),
                graph: graph.clone(),
                output: output.clone(),
                used: self.generation,
            },
        );
        output
    }

    /// The mesh with its keys mixed in, from the cache while the input and the
    /// values are the same. An object's new mix replaces its old one, and no
    /// other object's: two that share a mesh each have an expression of their
    /// own, and throwing each other's out made both again every frame.
    fn shaped(
        &mut self,
        object: kreate_reflect::Uid,
        input: &Arc<MeshData>,
        keys: &[crate::shape::ShapeKey],
    ) -> Arc<MeshData> {
        if let Some(entry) = self
            .shapes
            .of_mut(at(input))
            .iter_mut()
            .find(|e| e.keys == keys)
        {
            entry.used = self.generation;
            return entry.output.clone();
        }
        let output = crate::shape::mix(input, keys)
            .map(Arc::new)
            .unwrap_or_else(|| input.clone());
        self.shapes.retain_of(at(input), |e| e.object != object);
        self.shapes.push(
            at(input),
            ShapeEntry {
                object,
                _input: input.clone(),
                keys: keys.to_vec(),
                output: output.clone(),
                used: self.generation,
            },
        );
        output
    }

    /// The skinned mesh, from the cache while the input and the bones' matrices
    /// are the same ones. One entry per object and input: a new pose replaces
    /// the old, for the memory reason a time-dependent stack gives, and leaves
    /// that of another object sharing the mesh alone, as `shaped` does.
    fn skinned(
        &mut self,
        doc: &Document,
        object: kreate_reflect::Uid,
        input: &Arc<MeshData>,
        (armature, matrices): (crate::document::ArmatureId, Vec<kreate_math::DAffine3>),
        preserve_volume: bool,
    ) -> Arc<MeshData> {
        if let Some(entry) = self
            .skins
            .of_mut(at(input))
            .iter_mut()
            .find(|e| e.matrices == matrices && e.preserve_volume == preserve_volume)
        {
            entry.used = self.generation;
            return entry.output.clone();
        }
        let output = doc
            .armature(armature)
            .and_then(|a| crate::skin::skin_with(input, a, &matrices, preserve_volume))
            .map(Arc::new)
            .unwrap_or_else(|| input.clone());
        self.skins.retain_of(at(input), |e| e.object != object);
        self.skins.push(
            at(input),
            SkinEntry {
                object,
                input: input.clone(),
                matrices,
                preserve_volume,
                output: output.clone(),
                used: self.generation,
            },
        );
        output
    }

    /// What `mesh` was skinned from and by, when it is exactly a skinned
    /// result — no modifier ran after the bones. For a renderer that skins on
    /// the GPU: it keeps the rest shape uploaded once and needs only the
    /// matrices to draw this.
    pub fn skin_source(
        &self,
        mesh: &Arc<MeshData>,
    ) -> Option<(&Arc<MeshData>, &[kreate_math::DAffine3], bool)> {
        self.skins
            .iter()
            .find(|e| Arc::ptr_eq(&e.output, mesh) && !Arc::ptr_eq(&e.input, &e.output))
            .map(|e| (&e.input, e.matrices.as_slice(), e.preserve_volume))
    }

    /// The evaluated result of applying `stack` to `input` at `ctx`'s time.
    pub fn evaluate(
        &mut self,
        input: &Arc<MeshData>,
        stack: &[ModifierInstance],
        ctx: &EvalCtx,
    ) -> Arc<MeshData> {
        self.evaluate_with(input, stack, ctx, &[])
    }

    /// The same, with the other objects its booleans read.
    pub fn evaluate_with(
        &mut self,
        input: &Arc<MeshData>,
        stack: &[ModifierInstance],
        ctx: &EvalCtx,
        operands: &[Operand],
    ) -> Arc<MeshData> {
        if is_identity(stack) {
            return input.clone();
        }
        // Only recorded for a stack that reads the clock. An entry with no time
        // is valid at every time, which is what stops a still scene
        // re-evaluating when the frame changes; see [`Entry::at`].
        let time = depends_on_time(stack).then_some(ctx.time);
        let key = at(input);
        let generation = self.generation;
        for p in self.prefixes.of_mut(key) {
            if p.stack.len() < stack.len()
                && p.stack.as_slice() == &stack[..p.stack.len()]
                && p.at == depends_on_time(&p.stack).then_some(ctx.time)
                && p.operands == operands_for(&p.stack, operands)
            {
                p.used = generation;
            }
        }
        // The whole invalidation mechanism, in one comparison. It is exact and
        // free, and it works only because the entry *holds* the input handle:
        // `Arc::make_mut` copies on write only while a handle is shared, so an
        // entry storing an id would watch the document mutate in place behind an
        // unchanged pointer and go on serving stale geometry.
        if let Some(entry) = self
            .entries
            .of_mut(key)
            .iter_mut()
            .find(|e| e.stack == stack && e.at == time && e.operands == operands)
        {
            entry.used = generation;
            self.hits += 1;
            return entry.output.clone();
        }

        // Longest cached prefix (`1 <= k < stack.len()`), checked across both
        // `prefixes` and `entries` (so appending a new modifier to an already
        // evaluated stack reuses the existing full-stack output immediately).
        let mut best_k = 0usize;
        let mut current = input.clone();
        for k in (1..stack.len()).rev() {
            let prefix = &stack[..k];
            if is_identity(prefix) {
                continue;
            }
            let pat = depends_on_time(prefix).then_some(ctx.time);
            let pops = operands_for(prefix, operands);
            if let Some(found) = self
                .prefixes
                .of_mut(key)
                .iter_mut()
                .chain(self.entries.of_mut(key))
                .find(|e| e.stack.as_slice() == prefix && e.at == pat && e.operands == pops)
            {
                found.used = generation;
                best_k = k;
                current = found.output.clone();
                self.prefix_hits += 1;
                break;
            }
        }

        for idx in best_k..stack.len() {
            let step = &stack[idx..idx + 1];
            if step[0].enabled {
                current = Arc::new(apply_stack_with(&current, step, ctx, operands));
            }
            let prefix_len = idx + 1;
            if prefix_len < stack.len() && !is_identity(&stack[..prefix_len]) {
                let prefix = &stack[..prefix_len];
                let pat = depends_on_time(prefix).then_some(ctx.time);
                let pops = operands_for(prefix, operands);
                self.prefixes
                    .retain_of(key, |e| e.stack.len() != prefix_len);
                self.prefixes.push(
                    key,
                    Entry {
                        _input: input.clone(),
                        stack: prefix.to_vec(),
                        operands: pops,
                        output: current.clone(),
                        at: pat,
                        used: generation,
                    },
                );
            }
        }

        let output = current;
        self.misses += 1;
        // A time-dependent entry replaces the one for the previous instant
        // rather than joining it. This is §2.4's memory decision: a result per
        // frame is a copy of the mesh per frame, so scrubbing a hundred frames
        // of a subdivided model would be a hundred subdivided models. Anything
        // that genuinely wants several frames at once — motion blur wants two,
        // a geometry cache wants all of them — asks explicitly, and that is what
        // a bake is.
        if time.is_some() {
            self.entries.retain_of(key, |e| e.stack != stack);
        }
        self.entries.push(
            key,
            Entry {
                _input: input.clone(),
                stack: stack.to_vec(),
                operands: operands.to_vec(),
                output: output.clone(),
                at: time,
                used: generation,
            },
        );
        output
    }

    /// Every visible mesh object's evaluated geometry, in document order.
    ///
    /// The renderer's and the picker's view of the scene: neither of them sees a
    /// `MeshId` any more, which is the separation this module exists to create.
    pub fn evaluate_scene(
        &mut self,
        doc: &Document,
        ctx: &EvalCtx,
    ) -> Vec<(ObjectId, Arc<MeshData>)> {
        self.evaluate_scene_with_cage(doc, None, ctx)
    }

    /// The same, with one object left unevaluated.
    ///
    /// Edit mode shows and edits the **cage**: the mesh as it is in the document,
    /// not the result of its modifier stack. That is not a simplification — it is
    /// what makes element selection mean anything. An element index taken from
    /// the id buffer is an index into whatever was drawn, so drawing a mirrored
    /// copy would have a click on the reflection name a face on the other side,
    /// and a click on a subdivided surface name a face that does not exist in the
    /// document at all.
    ///
    /// Everything else in the scene still shows its modifier result, so the
    /// object being edited stays in context.
    pub fn evaluate_scene_with_cage(
        &mut self,
        doc: &Document,
        cage: Option<ObjectId>,
        ctx: &EvalCtx,
    ) -> Vec<(ObjectId, Arc<MeshData>)> {
        let ids: Vec<ObjectId> = doc
            .objects()
            .filter(|(id, o)| doc.is_shown(*id) && o.mesh().is_some())
            .map(|(id, _)| id)
            .collect();
        ids.into_iter()
            .filter_map(|id| {
                if Some(id) == cage {
                    let mesh = doc.object(id)?.mesh()?;
                    return doc.mesh_arc(mesh).map(|m| (id, m.clone()));
                }
                self.evaluated(doc, id, ctx).map(|m| (id, m))
            })
            .collect()
    }

    /// A body's shape, built from its features or found again.
    fn body(&mut self, doc: &Document, id: ObjectId) -> Arc<MeshData> {
        let built = self.bare_body(doc, id);
        self.looked(doc, id, built)
    }

    fn bare_body(&mut self, doc: &Document, id: ObjectId) -> Arc<MeshData> {
        let object = doc.object(id).expect("asked for by id");
        let world = doc.world_transform(id);
        let key = crate::feature::key(doc, &object.features, world);
        let uid = object.uid;
        if let Some(e) = self
            .bodies
            .of_mut(uid.raw())
            .iter_mut()
            .find(|e| e.key == key)
        {
            e.used = self.generation;
            self.hits += 1;
            return e.output.clone();
        }
        self.misses += 1;
        let base_mesh = object.mesh().and_then(|m| doc.mesh(m));
        let (built, status) =
            crate::feature::body_with_status_base(doc, &object.features, world, base_mesh);
        let output = Arc::new(built);
        self.bodies.retain_of(uid.raw(), |_| false);
        self.bodies.push(
            uid.raw(),
            BodyEntry {
                key,
                output: output.clone(),
                used: self.generation,
                status,
            },
        );
        output
    }

    /// What became of each of a body's features when it was last built:
    /// why one made nothing, as a catalogue key. `None` for a body not
    /// built yet.
    pub fn body_status(
        &self,
        body: kreate_reflect::Uid,
    ) -> Option<&[crate::feature::FeatureStatus]> {
        self.bodies
            .of(body.raw())
            .first()
            .map(|e| e.status.as_slice())
    }

    /// A curve object's shape, built from its curve or found again. The
    /// body cache holds it: one entry an object, keyed on the curve.
    fn curve_mesh(
        &mut self,
        uid: kreate_reflect::Uid,
        curve: &crate::curve::Curve,
    ) -> Arc<MeshData> {
        let key = curve.key();
        if let Some(e) = self
            .bodies
            .of_mut(uid.raw())
            .iter_mut()
            .find(|e| e.key == key)
        {
            e.used = self.generation;
            self.hits += 1;
            return e.output.clone();
        }
        self.misses += 1;
        let output = Arc::new(curve.to_mesh());
        self.bodies.retain_of(uid.raw(), |_| false);
        self.bodies.push(
            uid.raw(),
            BodyEntry {
                key,
                output: output.clone(),
                used: self.generation,
                status: Vec::new(),
            },
        );
        output
    }

    /// Drops entries that were not asked for since the last sweep.
    ///
    /// Called once a frame, after evaluation. Without it the cache keeps one
    /// entry per parameter value the user has ever dragged through, which on a
    /// subdivision modifier is a copy of the mesh per frame of the drag.
    pub fn sweep(&mut self) {
        let generation = self.generation;
        self.entries.retain(|e| e.used == generation);
        self.prefixes.retain(|e| e.used == generation);
        self.skins.retain(|e| e.used == generation);
        self.shapes.retain(|e| e.used == generation);
        self.geo.retain(|e| e.used == generation);
        self.sims.retain(|e| e.used == generation);
        self.bodies.retain(|e| e.used == generation);
        self.earlier.retain(|e| e.used == generation);
        self.seats.retain(|e| e.used == generation);
        self.looks.retain(|e| e.used == generation);
        self.generation += 1;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.len() == 0
    }

    /// Cache hits and misses since the cache was created.
    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }

    /// Number of stack evaluations that reused a cached upstream modifier prefix.
    pub fn prefix_hits(&self) -> u64 {
        self.prefix_hits
    }

    /// Roughly how much the evaluated meshes occupy.
    ///
    /// Only the outputs: the inputs are the document's and are counted there.
    pub fn memory_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|e| e.output.memory_bytes())
            .sum::<usize>()
            + self
                .prefixes
                .iter()
                .map(|e| e.output.memory_bytes())
                .sum::<usize>()
            + self
                .skins
                .iter()
                .map(|e| e.output.memory_bytes())
                .sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Object, ObjectData};
    use kreate_mesh::primitives;

    fn doc_with_cube() -> (Document, ObjectId) {
        let mut doc = Document::new();
        let id = doc.add_mesh_object("Cube", primitives::cube(2.0));
        (doc, id)
    }

    fn mirror_x() -> ModifierInstance {
        ModifierInstance::new(ModifierKind::Mirror(MirrorParams::default()))
    }

    #[test]
    fn an_object_with_no_modifiers_evaluates_to_its_own_datablock() {
        // Not merely to an equal mesh: to the *same handle*. An object with no
        // modifiers has to be indistinguishable from one before modifiers
        // existed, or every linked duplicate becomes its own GPU upload.
        let (doc, id) = doc_with_cube();
        let mut cache = ModifierCache::new();
        let evaluated = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        let datablock = doc
            .mesh_arc(doc.object(id).unwrap().mesh().unwrap())
            .unwrap();
        assert!(Arc::ptr_eq(&evaluated, datablock));
        assert!(cache.is_empty(), "the identity stack needs no entry");
    }

    #[test]
    fn a_stack_changes_the_evaluated_mesh_and_leaves_the_datablock_alone() {
        // The separation, stated as a test: the document still holds the cage the
        // user edits, and the thing on screen is something else.
        let (mut doc, id) = doc_with_cube();
        doc.object_mut(id)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Subdivide(
                SubdivideParams {
                    levels: 1,
                    ..Default::default()
                },
            )));

        let mut cache = ModifierCache::new();
        let evaluated = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        assert_eq!(evaluated.num_faces(), 24);
        let mesh_id = doc.object(id).unwrap().mesh().unwrap();
        assert_eq!(doc.mesh(mesh_id).unwrap().num_faces(), 6, "the cage moved");
    }

    #[test]
    fn a_disabled_modifier_keeps_its_parameters_and_does_nothing() {
        let (mut doc, id) = doc_with_cube();
        let mut instance = mirror_x();
        instance.enabled = false;
        doc.object_mut(id).unwrap().modifiers.push(instance);

        let mut cache = ModifierCache::new();
        let evaluated = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        assert_eq!(evaluated.num_faces(), 6);
        assert_eq!(
            doc.object(id).unwrap().modifiers[0].kind,
            ModifierKind::Mirror(MirrorParams::default()),
            "toggling a modifier off must not lose what it was set to"
        );
    }

    #[test]
    fn the_order_of_the_stack_matters() {
        // Arraying a mirror and mirroring an array are different meshes: the
        // array's offset is a fraction of the bounding box, and mirroring first
        // doubles that box. A stack whose order did not matter would be hiding
        // that from the user.
        //
        // Compared by bounds rather than by face count, because the counts agree
        // — both orders make four copies of the input — which is exactly why a
        // count is not enough to tell these two apart.
        let cube = primitives::cube(2.0);
        let array = ModifierInstance::new(ModifierKind::Array(ArrayParams::default()));
        let mirror = ModifierInstance::new(ModifierKind::Mirror(MirrorParams::default()));
        let a = apply_stack(&cube, &[mirror, array], &EvalCtx::still());
        let b = apply_stack(&cube, &[array, mirror], &EvalCtx::still());

        assert_eq!(a.num_faces(), b.num_faces());
        assert_ne!(
            a.bounds().min.x,
            b.bounds().min.x,
            "the order made no difference: {:?} against {:?}",
            a.bounds(),
            b.bounds()
        );
    }

    #[test]
    fn an_unchanged_document_is_a_cache_hit() {
        let (mut doc, id) = doc_with_cube();
        doc.object_mut(id).unwrap().modifiers.push(mirror_x());

        let mut cache = ModifierCache::new();
        let first = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        let second = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.stats(), (1, 1));
    }

    #[test]
    fn editing_the_input_mesh_invalidates_the_entry() {
        let (mut doc, id) = doc_with_cube();
        doc.object_mut(id).unwrap().modifiers.push(mirror_x());
        let mut cache = ModifierCache::new();
        let before = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();

        let mesh_id = doc.object(id).unwrap().mesh().unwrap();
        doc.mesh_mut(mesh_id).unwrap().positions_mut()[0].y += 1.0;

        let after = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        assert!(!Arc::ptr_eq(&before, &after), "stale geometry survived");
        assert_eq!(cache.stats().1, 2, "the second call re-evaluated");
    }

    #[test]
    fn changing_a_parameter_invalidates_the_entry() {
        let (mut doc, id) = doc_with_cube();
        doc.object_mut(id)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Array(ArrayParams {
                count: 2,
                ..Default::default()
            })));
        let mut cache = ModifierCache::new();
        let before = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();

        doc.object_mut(id).unwrap().modifiers[0].kind = ModifierKind::Array(ArrayParams {
            count: 3,
            ..Default::default()
        });
        let after = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        assert_eq!(before.num_verts(), 16);
        assert_eq!(after.num_verts(), 24);
    }

    #[test]
    fn two_linked_duplicates_with_the_same_stack_share_one_evaluated_mesh() {
        // The reason for keying on the input handle rather than on the object:
        // per-object keying evaluates the same geometry once per instance and
        // turns a thousand linked duplicates back into a thousand meshes.
        let (mut doc, first) = doc_with_cube();
        doc.object_mut(first).unwrap().modifiers.push(mirror_x());
        let second = doc.duplicate_linked(first).unwrap();

        let mut cache = ModifierCache::new();
        let a = cache.evaluated(&doc, first, &EvalCtx::still()).unwrap();
        let b = cache.evaluated(&doc, second, &EvalCtx::still()).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(cache.len(), 1, "one entry for both instances");
    }

    #[test]
    fn two_linked_duplicates_with_different_stacks_do_not() {
        let (mut doc, first) = doc_with_cube();
        doc.object_mut(first).unwrap().modifiers.push(mirror_x());
        let second = doc.duplicate_linked(first).unwrap();
        doc.object_mut(second).unwrap().modifiers[0].kind = ModifierKind::Mirror(MirrorParams {
            x: false,
            y: true,
            ..Default::default()
        });

        let mut cache = ModifierCache::new();
        let a = cache.evaluated(&doc, first, &EvalCtx::still()).unwrap();
        let b = cache.evaluated(&doc, second, &EvalCtx::still()).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn the_sweep_drops_what_nobody_asked_for() {
        // Otherwise the cache keeps one entry per parameter value the user has
        // ever dragged through — on a subdivision modifier, a copy of the mesh
        // for every frame of the drag.
        let (mut doc, id) = doc_with_cube();
        let mut cache = ModifierCache::new();
        for count in 2..8u32 {
            doc.object_mut(id).unwrap().modifiers =
                vec![ModifierInstance::new(ModifierKind::Array(ArrayParams {
                    count,
                    ..Default::default()
                }))];
            cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        }
        assert_eq!(cache.len(), 6, "every parameter value left an entry");

        cache.sweep();
        cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        cache.sweep();
        assert_eq!(cache.len(), 1, "only the live one survives");
    }

    #[test]
    fn a_swept_entry_is_re_evaluated_rather_than_lost() {
        let (mut doc, id) = doc_with_cube();
        doc.object_mut(id).unwrap().modifiers.push(mirror_x());
        let mut cache = ModifierCache::new();
        let before = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        cache.sweep();
        cache.sweep();
        assert!(cache.is_empty());

        let after = cache.evaluated(&doc, id, &EvalCtx::still()).unwrap();
        assert_eq!(before.num_faces(), after.num_faces());
    }

    #[test]
    fn evaluating_the_scene_skips_hidden_objects() {
        let (mut doc, id) = doc_with_cube();
        let hidden = doc.duplicate_linked(id).unwrap();
        doc.object_mut(hidden).unwrap().visible = false;
        doc.add_object(Object::new("Empty", ObjectData::Empty));

        let mut cache = ModifierCache::new();
        let scene = cache.evaluate_scene(&doc, &EvalCtx::still());
        assert_eq!(scene.len(), 1);
        assert_eq!(scene[0].0, id);
    }

    #[test]
    fn the_edited_object_shows_its_cage_while_the_rest_show_their_result() {
        // What makes element selection mean anything: an element index from the
        // id buffer indexes whatever was drawn, so a click on a mirrored copy
        // would otherwise name a face on the other side of the model.
        let (mut doc, edited) = doc_with_cube();
        doc.object_mut(edited)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Subdivide(
                SubdivideParams {
                    levels: 1,
                    ..Default::default()
                },
            )));
        let other = doc.add_mesh_object("Other", primitives::cube(2.0));
        doc.object_mut(other)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Subdivide(
                SubdivideParams {
                    levels: 1,
                    ..Default::default()
                },
            )));

        let mut cache = ModifierCache::new();
        let scene = cache.evaluate_scene_with_cage(&doc, Some(edited), &EvalCtx::still());

        let of = |id: ObjectId| {
            scene
                .iter()
                .find(|(o, _)| *o == id)
                .map(|(_, m)| m.num_faces())
                .unwrap()
        };
        assert_eq!(of(edited), 6, "the edited object shows its cage");
        assert_eq!(of(other), 24, "everything else shows its result");
    }

    #[test]
    fn the_cage_is_the_datablock_handle_itself() {
        // Not a copy of it: the GPU cache and the picker key on handle identity,
        // and a fresh clone every frame would re-upload the mesh on every frame
        // of edit mode.
        let (mut doc, id) = doc_with_cube();
        doc.object_mut(id).unwrap().modifiers.push(mirror_x());
        let mut cache = ModifierCache::new();

        let scene = cache.evaluate_scene_with_cage(&doc, Some(id), &EvalCtx::still());
        let datablock = doc
            .mesh_arc(doc.object(id).unwrap().mesh().unwrap())
            .unwrap();
        assert!(Arc::ptr_eq(&scene[0].1, datablock));

        let again = cache.evaluate_scene_with_cage(&doc, Some(id), &EvalCtx::still());
        assert!(
            Arc::ptr_eq(&scene[0].1, &again[0].1),
            "a new handle every frame"
        );
    }

    #[test]
    fn an_object_with_no_mesh_evaluates_to_nothing() {
        let mut doc = Document::new();
        let id = doc.add_object(Object::new("Empty", ObjectData::Empty));
        let mut cache = ModifierCache::new();
        assert!(cache.evaluated(&doc, id, &EvalCtx::still()).is_none());
    }
}

// --- time as an input -------------------------------------------------------

#[cfg(test)]
mod time_tests {
    use super::*;
    use crate::document::{Object, ObjectData};
    use kreate_mesh::primitives;

    fn at(frame: f64) -> EvalCtx {
        EvalCtx::at(SceneTime::new(frame, 24.0).expect("a valid time"))
    }

    fn cube_with_a_stack() -> (Arc<MeshData>, Vec<ModifierInstance>) {
        let cube = Arc::new(primitives::cube(1.0));
        let stack = vec![ModifierInstance::new(ModifierKind::Subdivide(
            SubdivideParams::default(),
        ))];
        (cube, stack)
    }

    /// A stack that reads the clock: see [`ModifierKind::Drift`].
    fn drifting() -> (Arc<MeshData>, Vec<ModifierInstance>) {
        let cube = Arc::new(primitives::cube(1.0));
        let stack = vec![ModifierInstance::new(ModifierKind::Drift(1.0))];
        (cube, stack)
    }

    /// Where a mesh's first vertex is, for telling one frame from another.
    fn first_x(mesh: &MeshData) -> f32 {
        mesh.positions()[0].x
    }

    #[test]
    fn nothing_that_exists_yet_reads_the_clock() {
        // Stated so that the tests below are read correctly: the *reason*
        // scrubbing is free today is that no modifier is time-dependent, and
        // the day one is, this test is what says so.
        for kind in [
            ModifierKind::Mirror(MirrorParams::default()),
            ModifierKind::Subdivide(SubdivideParams::default()),
            ModifierKind::Array(ArrayParams::default()),
        ] {
            assert!(
                !kind.depends_on_time(),
                "{} claims to depend on time; the cache tests below assume \
                 otherwise",
                kind.id()
            );
        }
        let (_, stack) = cube_with_a_stack();
        assert!(!depends_on_time(&stack));
        // And the test-only one does, or every test below is vacuous.
        let (_, drifting) = drifting();
        assert!(depends_on_time(&drifting));
    }

    #[test]
    fn a_still_scene_does_not_re_evaluate_when_the_frame_changes() {
        // The half of §2.4's memory decision that costs nothing and saves
        // everything: a stack that does not read the clock is valid at every
        // time, so scrubbing a model with no animation in it is free.
        //
        // Without this, moving the playhead one frame would re-subdivide every
        // object in the scene — and it would look like the timeline being slow
        // rather than like a cache key being too coarse.
        let (cube, stack) = cube_with_a_stack();
        let mut cache = ModifierCache::new();

        let first = cache.evaluate(&cube, &stack, &at(1.0));
        let (hits, misses) = cache.stats();
        assert_eq!((hits, misses), (0, 1));

        for frame in 2..=100 {
            let again = cache.evaluate(&cube, &stack, &at(frame as f64));
            assert!(
                Arc::ptr_eq(&again, &first),
                "frame {frame} got a different mesh"
            );
        }
        let (hits, misses) = cache.stats();
        assert_eq!(misses, 1, "the scene was re-evaluated {misses} times");
        assert_eq!(hits, 99);
        assert_eq!(cache.len(), 1, "one entry, not one per frame");
    }

    #[test]
    fn the_time_is_part_of_the_key_when_the_stack_reads_it() {
        // The other half: a stack that reads the clock gets a different answer
        // at a different instant, and the cache does not hand back the previous
        // frame's.
        let (cube, stack) = drifting();
        let mut cache = ModifierCache::new();

        let one = cache.evaluate(&cube, &stack, &at(24.0));
        let two = cache.evaluate(&cube, &stack, &at(48.0));
        assert!(
            (first_x(&two) - first_x(&one) - 1.0).abs() < 1e-5,
            "a second later should be one unit along: {} then {}",
            first_x(&one),
            first_x(&two)
        );

        // And asking for the first instant again is a fresh evaluation rather
        // than a hit, because its entry was replaced. Which is the trade: the
        // cache holds one frame, and scrubbing back costs what scrubbing
        // forward did.
        let (_, misses_before) = cache.stats();
        let again = cache.evaluate(&cube, &stack, &at(24.0));
        let (_, misses_after) = cache.stats();
        assert_eq!(misses_after, misses_before + 1);
        assert!((first_x(&again) - first_x(&one)).abs() < 1e-6);
    }

    #[test]
    fn scrubbing_an_animated_scene_does_not_accumulate_a_mesh_per_frame() {
        // §2.4's memory decision, and the reason it is a decision rather than
        // an oversight: a cache keyed on time with nothing dropping the old
        // entries holds a copy of the mesh per frame, so scrubbing a hundred
        // frames of a subdivided model is a hundred subdivided models.
        let (cube, stack) = drifting();
        let mut cache = ModifierCache::new();

        for frame in 1..=100 {
            cache.evaluate(&cube, &stack, &at(frame as f64));
            assert_eq!(
                cache.len(),
                1,
                "after frame {frame} the cache holds {} entries",
                cache.len()
            );
        }
        let (hits, misses) = cache.stats();
        assert_eq!(misses, 100, "every frame is a fresh evaluation");
        assert_eq!(hits, 0);
    }

    #[test]
    fn two_frames_of_the_same_instant_still_hit() {
        // The cache is not useless for an animated scene — it holds *one*
        // instant, and a frame is drawn more than once. `evaluate_scene` is
        // called twice a frame on purpose (the auto-depth pivot needs the
        // scene before the frame is encoded), so a time-keyed entry that
        // missed on the second call would double every animated frame's cost.
        let (cube, stack) = drifting();
        let mut cache = ModifierCache::new();
        let first = cache.evaluate(&cube, &stack, &at(12.0));
        let second = cache.evaluate(&cube, &stack, &at(12.0));
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.stats(), (1, 1));
    }

    #[test]
    fn a_still_stack_and_an_animated_one_coexist() {
        // Two objects, one animated. Moving the clock must re-evaluate the
        // animated one and leave the other's entry alone — a cache that cleared
        // itself on a time change would be correct and would re-subdivide the
        // static half of the scene every frame.
        let (cube, still) = cube_with_a_stack();
        let (_, animated) = drifting();
        let mut cache = ModifierCache::new();

        let held = cache.evaluate(&cube, &still, &at(1.0));
        cache.evaluate(&cube, &animated, &at(1.0));
        assert_eq!(cache.len(), 2);

        cache.evaluate(&cube, &animated, &at(2.0));
        let again = cache.evaluate(&cube, &still, &at(2.0));
        assert!(
            Arc::ptr_eq(&again, &held),
            "the still stack was re-evaluated when the clock moved"
        );
        assert_eq!(cache.len(), 2, "one entry each, still");
    }

    #[test]
    fn a_disabled_modifier_cannot_make_a_stack_read_the_clock() {
        // It is not applied, so it cannot contribute — the same rule
        // `is_identity` follows. A stack whose only time-dependent modifier is
        // switched off would otherwise be re-evaluated every frame for nothing.
        let (cube, stack) = drifting();
        let mut off = stack.clone();
        off[0].enabled = false;
        assert!(!depends_on_time(&off));
        assert!(is_identity(&off));

        let mut cache = ModifierCache::new();
        let one = cache.evaluate(&cube, &off, &at(1.0));
        let two = cache.evaluate(&cube, &off, &at(500.0));
        assert!(Arc::ptr_eq(&one, &two));
        assert!(
            Arc::ptr_eq(&one, &cube),
            "a switched-off stack is the input"
        );
    }

    #[test]
    fn the_rate_is_part_of_the_instant() {
        // Frame 24 at 24 fps and frame 24 at 48 fps are different times, and a
        // modifier reading seconds gets different answers. A key comparing only
        // the frame number would serve one for the other, and the symptom would
        // be an animation that stops responding to a rate change.
        let (cube, stack) = drifting();
        let mut cache = ModifierCache::new();
        let slow = cache.evaluate(
            &cube,
            &stack,
            &EvalCtx::at(SceneTime::new(24.0, 24.0).expect("valid")),
        );
        let slow_x = first_x(&slow);
        let fast = cache.evaluate(
            &cube,
            &stack,
            &EvalCtx::at(SceneTime::new(24.0, 48.0).expect("valid")),
        );
        assert!(
            (first_x(&fast) - slow_x).abs() > 0.4,
            "the same frame at another rate gave the same answer: {slow_x} and {}",
            first_x(&fast)
        );
    }

    #[test]
    fn the_context_is_a_struct_so_that_the_next_field_costs_nobody_anything() {
        // Why `EvalCtx` and not `time: SceneTime` as a parameter. §5's fourth
        // risk is about the *signature*: the day evaluation also needs a
        // dependency graph's view, or a seed, or a resolution the viewport
        // wants and the renderer does not, it goes in here and no caller
        // changes.
        let ctx = EvalCtx::still();
        assert_eq!(ctx.time, SceneTime::default());
        assert_eq!(EvalCtx::at(SceneTime::default()), ctx);

        let moved = EvalCtx::at(SceneTime::new(48.0, 24.0).expect("valid"));
        assert_ne!(moved, ctx);
        assert!((moved.time.seconds() - 2.0).abs() < 1e-12);
    }

    #[test]
    fn evaluating_a_scene_passes_the_time_through() {
        // End to end, so the parameter is not merely present but arriving.
        let mut doc = Document::new();
        let mesh = doc.add_mesh(primitives::cube(1.0));
        let id = doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
        doc.object_mut(id)
            .expect("object")
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Subdivide(
                SubdivideParams::default(),
            )));

        let mut cache = ModifierCache::new();
        let early = cache.evaluate_scene(&doc, &at(1.0));
        let late = cache.evaluate_scene(&doc, &at(240.0));
        assert_eq!(early.len(), 1);
        assert_eq!(late.len(), 1);
        // The same mesh, because nothing in the stack reads the clock.
        assert!(Arc::ptr_eq(&early[0].1, &late[0].1));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn a_boolean_follows_its_cutter_and_is_cached_while_it_stays() {
        use kreate_mesh::modifiers::BooleanOp;
        let mut doc = Document::new();
        let target = doc.add_mesh_object("Target", kreate_mesh::primitives::cube(2.0));
        let cutter = doc.add_mesh_object("Cutter", kreate_mesh::primitives::cube(1.0));
        doc.object_mut(cutter).unwrap().transform.translation =
            kreate_math::DVec3::new(1.0, 0.0, 0.0);
        let operand = doc.object_uid(cutter).unwrap();
        doc.object_mut(target)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Boolean(
                BooleanModifier {
                    operand,
                    op: BooleanOp::Difference,
                },
            )));
        let mut cache = ModifierCache::new();
        let ctx = EvalCtx::still();
        let a = cache.evaluated(&doc, target, &ctx).unwrap();
        assert!(a.num_faces() > 6, "nothing was cut");
        let b = cache.evaluated(&doc, target, &ctx).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "an unchanged cutter evaluated again");
        // The cutter moves away: a whole cube again.
        doc.object_mut(cutter).unwrap().transform.translation =
            kreate_math::DVec3::new(9.0, 0.0, 0.0);
        let c = cache.evaluated(&doc, target, &ctx).unwrap();
        assert!(!Arc::ptr_eq(&a, &c), "the moved cutter was not noticed");
        assert!((c.bounds().max.x - 1.0).abs() < 1e-5);
        // No cutter picked: the input as it was.
        doc.object_mut(target).unwrap().modifiers[0].kind =
            ModifierKind::Boolean(BooleanModifier {
                operand: kreate_reflect::Uid::NONE,
                op: BooleanOp::Difference,
            });
        assert_eq!(cache.evaluated(&doc, target, &ctx).unwrap().num_faces(), 6);
    }

    /// A boolean that gave up leaves its object showing the input, and the
    /// cache says so of that object — and stops saying so once it is cut.
    #[test]
    fn an_object_whose_boolean_gave_up_is_known() {
        use kreate_mesh::modifiers::BooleanOp;
        let mut doc = Document::new();
        let target = doc.add_mesh_object("Target", kreate_mesh::primitives::cube(2.0));
        let cutter = doc.add_mesh_object("Cutter", kreate_mesh::primitives::cube(1.0));
        let operand = doc.object_uid(cutter).unwrap();
        doc.object_mut(target)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Boolean(
                BooleanModifier {
                    operand,
                    op: BooleanOp::Difference,
                },
            )));
        // As a boolean too big to finish would have left it: this pair of
        // sizes remembered alongside earlier failures.
        *GAVE_UP.lock().unwrap() = vec![[100, 200, 100, 200], [6, 8, 6, 8]];
        let mut cache = ModifierCache::new();
        let ctx = EvalCtx::still();
        let out = cache.evaluated(&doc, target, &ctx).unwrap();
        assert_eq!(out.num_faces(), 6, "shown uncut");
        assert!(cache.boolean_failed(target));
        // Still known on a cache hit.
        cache.evaluated(&doc, target, &ctx);
        assert!(cache.boolean_failed(target));
        // Forgotten and cut once it can be.
        GAVE_UP.lock().unwrap().clear();
        doc.object_mut(cutter).unwrap().transform.translation =
            kreate_math::DVec3::new(1.0, 0.0, 0.0);
        let out = cache.evaluated(&doc, target, &ctx).unwrap();
        assert!(out.num_faces() > 6);
        assert!(!cache.boolean_failed(target));
    }

    #[test]
    fn a_path_array_follows_a_sketchs_lines_and_moves_with_them() {
        use kreate_mesh::modifiers::PathArrayParams;
        let mut doc = Document::new();
        let post = doc.add_mesh_object("Post", kreate_mesh::primitives::cube(0.2));
        // A sketch's path: points and its own lines, no faces — a 4 m line
        // along X, two metres up the scene.
        let mesh = doc.add_mesh(MeshData::from_faces(
            vec![
                kreate_math::Vec3::ZERO,
                kreate_math::Vec3::new(0.0, 0.0, 0.0),
                kreate_math::Vec3::new(4.0, 0.0, 0.0),
            ],
            &[],
        ));
        let mut path =
            crate::document::Object::new("Fence", crate::document::ObjectData::Mesh(mesh));
        path.sketch_lines = vec![[1, 2]];
        path.transform.translation = kreate_math::DVec3::new(0.0, 0.0, 2.0);
        let path = doc.add_object(path);
        let uid = doc.object_uid(path).unwrap();
        doc.object_mut(post)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::PathArray(
                PathArrayModifier {
                    path: uid,
                    params: PathArrayParams {
                        count: 5,
                        offset: kreate_math::Vec3::new(0.0, 0.5, 0.0),
                        ..Default::default()
                    },
                },
            )));
        let mut cache = ModifierCache::new();
        let ctx = EvalCtx::still();
        let a = cache.evaluated(&doc, post, &ctx).unwrap();
        assert_eq!(a.num_faces(), 30, "five posts");
        let b = a.bounds();
        // Along the line's 4 m, half a metre to its side, at its height.
        assert!(
            (b.min.x + 0.1).abs() < 1e-5 && (b.max.x - 4.1).abs() < 1e-5,
            "{b:?}"
        );
        assert!((b.min.y - 0.4).abs() < 1e-5, "{b:?}");
        assert!((b.min.z - 1.9).abs() < 1e-5, "{b:?}");
        // The sketch lengthened: the posts spread with it.
        let m = doc.object(path).unwrap().mesh().unwrap();
        doc.mesh_mut(m).unwrap().positions_mut()[2].x = 8.0;
        let c = cache.evaluated(&doc, post, &ctx).unwrap();
        assert!((c.bounds().max.x - 8.1).abs() < 1e-5);
        // No path: the post as it was.
        doc.object_mut(post).unwrap().modifiers[0].kind =
            ModifierKind::PathArray(PathArrayModifier::default());
        assert_eq!(cache.evaluated(&doc, post, &ctx).unwrap().num_faces(), 6);
    }

    #[test]
    fn a_cutter_is_named_while_an_enabled_boolean_uses_it() {
        use kreate_mesh::modifiers::BooleanOp;
        let mut doc = Document::new();
        let target = doc.add_mesh_object("Target", kreate_mesh::primitives::cube(2.0));
        let cutter = doc.add_mesh_object("Cutter", kreate_mesh::primitives::cube(1.0));
        assert!(boolean_cutters(&doc).is_empty());
        let operand = doc.object_uid(cutter).unwrap();
        doc.object_mut(target)
            .unwrap()
            .modifiers
            .push(ModifierInstance::new(ModifierKind::Boolean(
                BooleanModifier {
                    operand,
                    op: BooleanOp::Difference,
                },
            )));
        assert_eq!(boolean_cutters(&doc), vec![cutter]);
        // Off: the cutter is an ordinary object again.
        doc.object_mut(target).unwrap().modifiers[0].enabled = false;
        assert!(boolean_cutters(&doc).is_empty());
        // On, but on a hidden target: nothing is being cut on screen.
        doc.object_mut(target).unwrap().modifiers[0].enabled = true;
        doc.object_mut(target).unwrap().visible = false;
        assert!(boolean_cutters(&doc).is_empty());
    }

    #[test]
    fn linked_duplicates_each_keep_their_own_expression_and_pose() {
        let mut doc = Document::new();
        let mut mesh = kreate_mesh::primitives::cube(2.0);
        crate::shape::add_layer(&mut mesh, "Up", &[]);
        crate::shape::trade_in(&mut mesh, "Up");
        mesh.positions_mut().iter_mut().for_each(|p| p.z += 1.0);
        crate::shape::trade_out(&mut mesh, "Up");
        let a = doc.add_mesh_object("A", mesh);
        let shared = doc.object(a).unwrap().mesh().unwrap();
        let b = doc.add_object(Object::new("B", ObjectData::Mesh(shared)));
        for (id, value) in [(a, 0.25), (b, 0.75)] {
            let o = doc.object_mut(id).unwrap();
            o.shape_keys = vec![crate::shape::ShapeKey {
                name: "Up".into(),
                value,
            }];
            o.geometry_nodes = Some(crate::geonodes::GeoGraph::passthrough());
        }
        doc.object_mut(b)
            .unwrap()
            .geometry_nodes
            .as_mut()
            .unwrap()
            .nodes[0]
            .name = "In".into();
        let mut cache = ModifierCache::new();
        let ctx = EvalCtx::still();
        let first = cache.evaluate_scene(&doc, &ctx);
        cache.sweep();
        let again = cache.evaluate_scene(&doc, &ctx);
        assert!((first[0].1.bounds().max.z - 1.25).abs() < 1e-6);
        assert!((first[1].1.bounds().max.z - 1.75).abs() < 1e-6);
        for (before, after) in first.iter().zip(&again) {
            assert!(Arc::ptr_eq(&before.1, &after.1), "made again");
        }
        // One turned up is one more mix, not one kept for every value.
        for value in [0.1, 0.2, 0.3] {
            doc.object_mut(a).unwrap().shape_keys[0].value = value;
            cache.evaluated(&doc, a, &ctx).unwrap();
        }
        assert_eq!(cache.shapes.len(), 2);
    }

    #[test]
    fn a_body_scattered_by_particles_is_what_its_features_make() {
        use crate::physics::{Particle, ParticleKind, ParticleSettings, ParticleTrack};
        let mut doc = Document::new();
        // A curve object holds what its last build left, a body made from
        // sketches nothing at all: neither is what it shows.
        let line = [kreate_math::DVec3::ZERO, kreate_math::DVec3::X];
        let mut rope = crate::curve::Curve::poly(&line, false);
        (rope.bevel_depth, rope.bevel_resolution) = (0.1, 4);
        let shown = rope.to_mesh().num_faces();
        let leaf = doc.add_mesh_object("Rope", MeshData::empty());
        doc.object_mut(leaf).unwrap().curve = Some(rope);
        let emitter = doc.add_mesh_object("Emitter", kreate_mesh::primitives::plane(1.0));
        let mut spray = ParticleSettings::new("Spray", ParticleKind::Emitter);
        spray.instance = doc.object_uid(leaf);
        doc.object_mut(emitter).unwrap().physics.particles = vec![spray];
        let one = Particle {
            position: kreate_math::Vec3::ZERO,
            heading: kreate_math::Vec3::Z,
            id: 0,
        };
        doc.physics_cache = Arc::new(crate::physics::PhysicsCache {
            start: 0,
            particles: vec![ParticleTrack {
                object: doc.object_uid(emitter).unwrap(),
                system: 0,
                frames: vec![vec![one].into()],
            }],
            ..Default::default()
        });
        let mut cache = ModifierCache::new();
        let ctx = EvalCtx::still();
        let made = cache.evaluated(&doc, emitter, &ctx).unwrap();
        assert_eq!(made.num_faces(), 1 + shown);
        let again = cache.evaluated(&doc, emitter, &ctx).unwrap();
        assert!(
            Arc::ptr_eq(&made, &again),
            "the same rope, the same scatter"
        );
        doc.object_mut(leaf)
            .unwrap()
            .curve
            .as_mut()
            .unwrap()
            .bevel_resolution = 6;
        let thicker = cache.evaluated(&doc, emitter, &ctx).unwrap();
        assert!(thicker.num_faces() > made.num_faces(), "it follows an edit");
    }

    #[test]
    fn dragging_last_modifier_reuses_cached_prefix_without_rebuilding_base_stack() {
        let mut doc = Document::new();
        let id = doc.add_mesh_object("Part", kreate_mesh::primitives::cube(2.0));
        doc.object_mut(id).unwrap().modifiers = vec![
            ModifierInstance::new(ModifierKind::Subdivide(SubdivideParams {
                levels: 2,
                ..Default::default()
            })),
            ModifierInstance::new(ModifierKind::Array(ArrayParams {
                count: 2,
                ..Default::default()
            })),
        ];

        let mut cache = ModifierCache::new();
        let ctx = EvalCtx::still();
        let first = cache.evaluated(&doc, id, &ctx).unwrap();
        assert_eq!(cache.prefix_hits(), 0);
        cache.sweep();

        // Tweaking the tail Array modifier across multiple values reuses the
        // subdivided prefix on every step and matches a fresh cache's output.
        for count in [3u32, 4, 5] {
            doc.object_mut(id).unwrap().modifiers[1].kind = ModifierKind::Array(ArrayParams {
                count,
                ..Default::default()
            });
            let incremental = cache.evaluated(&doc, id, &ctx).unwrap();
            cache.sweep();

            let mut fresh = ModifierCache::new();
            let reference = fresh.evaluated(&doc, id, &ctx).unwrap();
            assert_eq!(incremental.num_verts(), reference.num_verts());
            assert_eq!(incremental.num_faces(), reference.num_faces());
        }
        assert_eq!(cache.prefix_hits(), 3);
        assert!(cache.evaluated(&doc, id, &ctx).unwrap().num_faces() > first.num_faces());
    }
}
