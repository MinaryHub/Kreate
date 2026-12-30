//! Onion skin: what is animated as it is at the frames round this one, thin
//! as glass, for an animator to set one pose by the last and the next.
//!
//! The scene is played on a copy and a thread of its own: a figure with its
//! hair and clothes takes longer to put in six poses than a hand on the mouse
//! waits for. Those there were are shown until the new ones come.

use std::sync::mpsc::{self, TryRecvError};
use std::sync::Arc;

use kreate_render::{Ghost, GhostVertex};
use kreate_scene::modifier::EvalCtx;
use kreate_scene::{Document, ModifierCache, ObjectId};

/// Before this frame, and after it: a warm one and a cold one, apart from
/// each other and from what is selected.
const BEFORE: [f32; 3] = [0.95, 0.45, 0.30];
const AFTER: [f32; 3] = [0.30, 0.72, 0.95];

/// The nearest is this strong at its edge, and the furthest this.
const STRENGTH: (f32, f32) = (0.85, 0.35);

/// With more triangles than this in all the further ones are left out.
const MOST: usize = 6_000_000;

/// Which frames are shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub on: bool,
    /// How many of them before this one, and after it.
    pub before: u32,
    pub after: u32,
    /// How many frames lie from each to the next.
    pub step: u32,
    /// The frames that are keyed, rather than every so many.
    pub on_keys: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: false,
            before: 2,
            after: 2,
            step: 4,
            on_keys: false,
        }
    }
}

impl Settings {
    /// The most that are shown to one side.
    pub const MOST: u32 = 8;

    /// The frames shown, the nearest first, each with how far off it is: −1
    /// for the first before this one, 2 for the second after it.
    pub fn frames(&self, doc: &Document, keys: &[f64]) -> Vec<(f64, i32)> {
        let now = doc.playback.frame;
        let (start, end) = (f64::from(doc.playback.start), f64::from(doc.playback.end));
        let (before, after) = (self.before.min(Self::MOST), self.after.min(Self::MOST));
        let mut out: Vec<(f64, i32)> = Vec::new();
        if self.on_keys {
            let earlier = keys.iter().rev().filter(|k| **k < now - 1e-6);
            let later = keys.iter().filter(|k| **k > now + 1e-6);
            out.extend(earlier.zip(1..=before).map(|(k, i)| (*k, -(i as i32))));
            out.extend(later.zip(1..=after).map(|(k, i)| (*k, i as i32)));
        } else {
            let step = f64::from(self.step.max(1));
            let mut put = |i: i32| out.push((now + f64::from(i) * step, i));
            (1..=before).for_each(|i| put(-(i as i32)));
            (1..=after).for_each(|i| put(i as i32));
            out.retain(|(frame, _)| (start..=end).contains(frame));
        }
        out.sort_by_key(|(_, i)| i.abs());
        out
    }
}

/// What is shown of the scene: the selected objects, and with an armature
/// what it moves. Empty with nothing in the scene that is animated.
pub fn subjects(doc: &Document) -> Vec<ObjectId> {
    let moves = |(_, o): (ObjectId, &kreate_scene::Object)| {
        o.action.is_some() || !o.nla.is_empty() || o.path.is_some()
    };
    if !doc.objects().any(moves) {
        return Vec::new();
    }
    let mut chosen = doc.selection.lookup();
    chosen.extend(doc.selection.active);
    let mut rigs: Vec<(ObjectId, kreate_reflect::Uid)> = Vec::new();
    for id in &chosen {
        if doc.armature_of(*id).is_some() {
            rigs.extend(doc.object(*id).map(|o| (*id, o.uid)));
        }
    }
    let hung = |id: ObjectId| {
        let up = std::iter::successors(doc.object(id)?.parent, |p| doc.object(*p)?.parent);
        up.take(64).find(|p| rigs.iter().any(|(rig, _)| rig == p))
    };
    doc.objects()
        .filter(|(id, o)| {
            o.mesh().is_some()
                && doc.is_shown(*id)
                && (chosen.contains(id)
                    || hung(*id).is_some()
                    || o.modifiers
                        .iter()
                        .filter_map(|m| m.kind.reads())
                        .any(|uid| rigs.iter().any(|(_, rig)| *rig == uid)))
        })
        .map(|(id, _)| id)
        .collect()
}

/// `subjects` as they are at each of `frames`.
pub fn ghosts(doc: &Document, subjects: &[ObjectId], frames: &[(f64, i32)]) -> Vec<Ghost> {
    let furthest = frames.iter().map(|(_, i)| i.abs()).max().unwrap_or(1);
    // Objects, meshes and actions are shared with the original until written.
    let mut copy = doc.clone();
    let mut modifiers = ModifierCache::new();
    let mut triangles = 0;
    let mut out = Vec::new();
    for (frame, off) in frames {
        crate::evaluate::pose(&mut copy, *frame);
        crate::evaluate::settle(&mut copy);
        copy.playback.frame = *frame;
        let time = kreate_math::SceneTime::new(*frame, doc.playback.fps).unwrap_or_default();
        let ctx = EvalCtx::at(time);
        let far = (off.abs() - 1) as f32 / (furthest - 1).max(1) as f32;
        let [r, g, b] = if *off < 0 { BEFORE } else { AFTER };
        let mut ghost = Ghost {
            color: [r, g, b, STRENGTH.0 + (STRENGTH.1 - STRENGTH.0) * far],
            ..Ghost::default()
        };
        for (i, id) in subjects.iter().enumerate() {
            let Some(mesh) = modifiers.evaluated(&copy, *id, &ctx) else {
                continue;
            };
            let world = copy.world_transform(*id);
            if i == 0 {
                ghost.from = world.translation;
            }
            add(&mut ghost, &mesh, &world);
        }
        triangles += ghost.indices.len() / 3;
        if triangles > MOST {
            break;
        }
        out.push(ghost);
    }
    out
}

/// Puts a mesh into the ghost, smooth all over: it is seen as a shape.
fn add(ghost: &mut Ghost, mesh: &kreate_mesh::MeshData, world: &kreate_math::DAffine3) {
    use glam::Vec3;
    let first = ghost.vertices.len() as u32;
    let place = |p: &Vec3| (world.transform_point3(p.as_dvec3()) - ghost.from).as_vec3();
    let at: Vec<Vec3> = mesh.positions().iter().map(place).collect();
    let corners = mesh.triangulate().indices;
    let mut normals = vec![Vec3::ZERO; at.len()];
    for t in corners.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| i as usize);
        let n = (at[b] - at[a]).cross(at[c] - at[a]);
        for v in [a, b, c] {
            normals[v] += n;
        }
    }
    ghost
        .vertices
        .extend(at.iter().zip(&normals).map(|(p, n)| GhostVertex {
            position: p.to_array(),
            normal: n.try_normalize().unwrap_or(Vec3::Z).to_array(),
        }));
    ghost.indices.extend(corners.iter().map(|v| v + first));
}

/// What the ghosts are made of.
#[derive(Clone, Debug, PartialEq)]
struct Of {
    version: u64,
    subjects: Vec<ObjectId>,
    frames: Vec<(f64, i32)>,
}

struct Making {
    of: Of,
    news: mpsc::Receiver<Vec<Ghost>>,
}

/// The ghosts shown, and those on their way.
#[derive(Default)]
pub struct Shown {
    of: Option<Of>,
    ghosts: Option<Arc<Vec<Ghost>>>,
    making: Option<Making>,
}

impl Shown {
    /// Brings the ghosts up to date with `doc`. While it plays there are none:
    /// they would be a smear behind it. Returns whether there are more to come,
    /// for a caller to come back and ask.
    pub fn follow(
        &mut self,
        doc: &Document,
        settings: Settings,
        keys: &[f64],
        playing: bool,
    ) -> bool {
        let subjects = match settings.on && !playing {
            true => subjects(doc),
            false => Vec::new(),
        };
        let frames = settings.frames(doc, keys);
        if subjects.is_empty() || frames.is_empty() {
            *self = Self::default();
            return false;
        }
        let of = Of {
            version: doc.version(),
            subjects,
            frames,
        };
        if let Some(making) = &self.making {
            match making.news.try_recv() {
                Ok(ghosts) => {
                    self.of = Some(making.of.clone());
                    self.ghosts = Some(Arc::new(ghosts));
                    self.making = None;
                }
                Err(TryRecvError::Empty) => {}
                // It fell over: what it was made of is not tried again.
                Err(TryRecvError::Disconnected) => {
                    self.of = Some(making.of.clone());
                    self.ghosts = None;
                    self.making = None;
                }
            }
        }
        if self.making.is_none() && self.of.as_ref() != Some(&of) {
            // Those of other things are not shown for these.
            if self.of.as_ref().is_some_and(|o| o.subjects != of.subjects) {
                self.ghosts = None;
            }
            self.making = make(doc, of);
        }
        self.making.is_some()
    }

    pub fn ghosts(&self) -> Option<&Arc<Vec<Ghost>>> {
        self.ghosts.as_ref()
    }
}

fn make(doc: &Document, of: Of) -> Option<Making> {
    let (tell, news) = mpsc::channel();
    let (doc, what) = (doc.clone(), of.clone());
    std::thread::Builder::new()
        .name("onion skin".into())
        // As deep as a render's: modifiers nest.
        .stack_size(8 << 20)
        .spawn(move || {
            let _ = tell.send(ghosts(&doc, &what.subjects, &what.frames));
        })
        .ok()?;
    Some(Making { of, news })
}

/// The middle of what a ghost is, in the world.
#[cfg(test)]
fn middle(ghost: &Ghost) -> glam::DVec3 {
    let sum: glam::DVec3 = ghost
        .vertices
        .iter()
        .map(|v| glam::Vec3::from(v.position).as_dvec3())
        .sum();
    ghost.from + sum / ghost.vertices.len().max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::animation::{Action, Interpolation};

    /// A cube that goes one metre along X with every frame.
    fn moving() -> (Document, ObjectId) {
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        let data = kreate_scene::document::ObjectData::Mesh(mesh);
        let id = doc.add_object(kreate_scene::Object::new("Cube", data));
        let mut action = Action::new("Cube");
        let curve = action.curve_mut("location", 0);
        curve.insert(1.0, 1.0, Interpolation::Linear);
        curve.insert(101.0, 101.0, Interpolation::Linear);
        let action = doc.add_action(action);
        doc.object_mut(id).unwrap().action = Some(action);
        doc.selection.add(id);
        doc.selection.active = Some(id);
        doc.playback.frame = 10.0;
        doc.animate(10.0);
        (doc, id)
    }

    #[test]
    fn the_frames_round_this_one_are_shown() {
        let (doc, _) = moving();
        let mut s = Settings {
            on: true,
            before: 3,
            after: 1,
            step: 4,
            on_keys: false,
        };
        // Frame −2 is not in the scene.
        assert_eq!(
            s.frames(&doc, &[]),
            [(6.0, -1), (14.0, 1), (2.0, -2)].to_vec()
        );
        s.on_keys = true;
        assert_eq!(
            s.frames(&doc, &[1.0, 8.0, 10.0, 30.0, 40.0]),
            [(8.0, -1), (30.0, 1), (1.0, -2)].to_vec()
        );
    }

    #[test]
    fn a_ghost_is_where_the_thing_is_then() {
        let (doc, id) = moving();
        assert_eq!(subjects(&doc), [id]);
        let made = ghosts(&doc, &[id], &[(6.0, -1), (14.0, 1)]);
        for (ghost, x) in made.iter().zip([6.0, 14.0]) {
            assert!((middle(ghost) - glam::DVec3::X * x).length() < 1e-5);
            assert_eq!(ghost.indices.len(), 36);
        }
        // The scene is as it was.
        assert_eq!(doc.object(id).unwrap().transform.translation.x, 10.0);
    }

    #[test]
    fn they_are_made_aside_and_go_when_it_plays() {
        let (mut doc, _) = moving();
        let on = Settings {
            on: true,
            ..Settings::default()
        };
        let mut shown = Shown::default();
        assert!(shown.follow(&doc, on, &[], false));
        while shown.follow(&doc, on, &[], false) {
            std::thread::yield_now();
        }
        let first = shown.ghosts().unwrap().clone();
        assert_eq!(first.len(), 4);
        assert!(!shown.follow(&doc, on, &[], false));
        // Until the new ones are there, those there were.
        doc.playback.frame = 20.0;
        doc.animate(20.0);
        shown.follow(&doc, on, &[], false);
        assert!(shown.ghosts().is_some());
        while shown.follow(&doc, on, &[], false) {
            std::thread::yield_now();
        }
        assert!(!Arc::ptr_eq(shown.ghosts().unwrap(), &first));
        shown.follow(&doc, on, &[], true);
        assert!(shown.ghosts().is_none());
        // What does not move has none.
        doc.selection.clear();
        assert!(!shown.follow(&doc, on, &[], false));
    }
}
