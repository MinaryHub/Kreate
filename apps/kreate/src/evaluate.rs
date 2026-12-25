//! The document's objects as a picture shows them: where they are at a
//! moment, their modifiers run, whole, and cut by the section view.
//!
//! For the window, which does it anew with each change, and for a finished
//! render ([`crate::stills`]), which does it on a copy of the document and a
//! thread of its own.

use std::collections::HashMap;
use std::sync::Arc;

use glam::DVec3;
use kreate_mesh::MeshData;
use kreate_scene::modifier::EvalCtx;
use kreate_scene::{Document, ModifierCache, ObjectId};

/// The meshes shown, each with its object.
pub type Evaluated = Vec<(ObjectId, Arc<MeshData>)>;

/// Puts what is animated, and what follows a curve, where it is at `frame`.
///
/// What follows a curve moves with the clock whether or not anything is keyed:
/// put where this frame has it, not left to the drivers' next run.
pub fn pose(doc: &mut Document, frame: f64) {
    doc.animate(frame);
    doc.follow_paths();
}

/// Has everything that depends on something else follow it: the drivers, a
/// rigged robot's joints, what the parameters hold, the active sketch's
/// constraints. Whether any of it moved.
pub fn settle(doc: &mut Document) -> bool {
    let mut moved = doc.drive() > 0;
    // A rigged robot's joints, where its bones now stand.
    moved |= doc.sync_robot_rigs() > 0;
    // What the parameters hold, where they have it, after whatever moved.
    moved |= doc.apply_parameters() > 0;
    moved | solve_active_sketch(doc)
}

/// After any edit, the active sketch's constraints hold again: a point
/// dragged by hand settles where they let it, as a CAD sketcher's does.
/// Like the drivers, not a step of its own — the edit's undo puts back a
/// sketch that was solved, and the solve is the same every time.
fn solve_active_sketch(doc: &mut Document) -> bool {
    let Some(object) = doc.selection.active.and_then(|id| doc.object(id)) else {
        return false;
    };
    let Some(mesh_id) = object.mesh().filter(|_| !object.sketch.is_empty()) else {
        return false;
    };
    let constraints = object.sketch.clone();
    let Some(mesh) = doc.mesh(mesh_id) else {
        return false;
    };
    let before: Vec<glam::DVec2> = mesh
        .positions()
        .iter()
        .map(|p| glam::DVec2::new(p.x as f64, p.y as f64))
        .collect();
    let mut points = before.clone();
    kreate_scene::sketch::solve(&mut points, &constraints);
    let still = |(a, b): (&glam::DVec2, &glam::DVec2)| a.distance(*b) < 1e-7;
    if points.iter().zip(&before).all(still) {
        return false;
    }
    let Some(mesh) = doc.mesh_mut(mesh_id) else {
        return false;
    };
    for (p, q) in mesh.positions_mut().iter_mut().zip(&points) {
        p.x = q.x as f32;
        p.y = q.y as f32;
    }
    true
}

/// Runs the modifiers of everything shown.
///
/// A drawing on a body's face goes where the face has gone, so `doc` may be
/// changed by it.
pub fn evaluate(doc: &mut Document, modifiers: &mut ModifierCache, ctx: &EvalCtx) -> Evaluated {
    modifiers.seat_drawings(doc, ctx);
    modifiers.evaluate_scene(doc, ctx)
}

/// Copies of meshes without what `H` hid in them, by what each was made from:
/// an unchanged mesh is not copied again.
#[derive(Clone, Default)]
pub struct Whole(Vec<(Arc<MeshData>, Arc<MeshData>)>);

impl Whole {
    /// Shows every mesh whole. What `H` hid is hidden in edit mode only: `but`
    /// the objects being edited.
    pub fn show(&mut self, evaluated: &mut Evaluated, but: &[ObjectId]) {
        let mut kept = Vec::new();
        for (id, mesh) in evaluated {
            if but.contains(id) || !kreate_mesh::selection::any_hidden(mesh) {
                continue;
            }
            let whole = self
                .0
                .iter()
                .find(|(input, _)| Arc::ptr_eq(input, mesh))
                .map(|(_, out)| out.clone())
                .unwrap_or_else(|| Arc::new(kreate_mesh::selection::without_hidden(mesh)));
            kept.push((mesh.clone(), whole.clone()));
            *mesh = whole;
        }
        self.0 = kept;
    }
}

/// A plane the scene is cut by, in the world: a point on it, the normal
/// pointing at the side taken away, and whether the cut is closed.
#[derive(Clone, Copy, Debug)]
pub struct Plane {
    pub point: DVec3,
    pub normal: DVec3,
    pub cap: bool,
}

impl Plane {
    /// The section view's, where the document has one.
    pub fn of(doc: &Document) -> Option<Self> {
        let section = doc.design.section?;
        let (point, normal) = section.plane(doc.cursor, doc.cursor_rotation);
        Some(Self {
            point,
            normal,
            cap: section.cap,
        })
    }
}

/// Meshes cut by the section view, by what each was cut from and the plane in
/// its space: an unchanged scene is not cut again every frame.
#[derive(Clone, Default)]
pub struct Cuts(Vec<(Arc<MeshData>, [f64; 7], Arc<MeshData>)>);

impl Cuts {
    /// Cuts every mesh by `plane`, each in its own space, `but` those of the
    /// objects being edited. With no plane, forgets the cuts there were.
    pub fn cut(
        &mut self,
        doc: &Document,
        evaluated: &mut Evaluated,
        plane: Option<Plane>,
        but: &[ObjectId],
    ) {
        let Some(Plane { point, normal, cap }) = plane else {
            self.0.clear();
            return;
        };
        // The cuts made last time, found by mesh and plane: copies of one part
        // each have a cut of their own.
        let made: HashMap<(*const MeshData, [u64; 7]), &Arc<MeshData>> = self
            .0
            .iter()
            .map(|(input, key, out)| ((Arc::as_ptr(input), key.map(f64::to_bits)), out))
            .collect();
        let mut kept = Vec::new();
        for (id, mesh) in evaluated {
            if but.contains(id) {
                continue;
            }
            let world = doc.world_transform(*id);
            let point = world.inverse().transform_point3(point);
            let normal = (world.matrix3.transpose() * normal).normalize_or_zero();
            let key = [
                point.x,
                point.y,
                point.z,
                normal.x,
                normal.y,
                normal.z,
                f64::from(u8::from(cap)),
            ];
            let out = made
                .get(&(Arc::as_ptr(mesh), key.map(f64::to_bits)))
                .map(|out| (*out).clone())
                .unwrap_or_else(|| {
                    Arc::new(kreate_mesh::section::section(
                        mesh,
                        point.as_vec3(),
                        normal.as_vec3(),
                        cap,
                    ))
                });
            kept.push((mesh.clone(), key, out.clone()));
            *mesh = out;
        }
        self.0 = kept;
    }

    /// What each cut mesh was cut from, by the cut one's address.
    pub fn uncut(&self) -> HashMap<*const MeshData, &Arc<MeshData>> {
        self.0
            .iter()
            .map(|(input, _, out)| (Arc::as_ptr(out), input))
            .collect()
    }

    /// What `mesh` was cut from, if it is one of the cut ones.
    pub fn whole_of(&self, mesh: &Arc<MeshData>) -> Option<&Arc<MeshData>> {
        self.0
            .iter()
            .find(|(_, _, out)| Arc::ptr_eq(out, mesh))
            .map(|(input, _, _)| input)
    }
}

/// Everything kept from one evaluation of a scene to the next, for a picture
/// that nobody is editing.
#[derive(Clone, Default)]
pub struct Evaluator {
    pub modifiers: ModifierCache,
    pub whole: Whole,
    pub cuts: Cuts,
}

impl Evaluator {
    /// What a picture of `doc` as it stands shows, without the objects set
    /// `aside`.
    pub fn run(&mut self, doc: &mut Document, aside: &[ObjectId]) -> Evaluated {
        let time =
            kreate_math::SceneTime::new(doc.playback.frame, doc.playback.fps).unwrap_or_default();
        let mut evaluated = evaluate(doc, &mut self.modifiers, &EvalCtx::at(time));
        self.modifiers.sweep();
        self.whole.show(&mut evaluated, &[]);
        self.cuts.cut(doc, &mut evaluated, Plane::of(doc), &[]);
        evaluated.retain(|(id, _)| !aside.contains(id));
        evaluated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_cube() -> (Document, ObjectId) {
        let mut doc = Document::new();
        let id = doc.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        (doc, id)
    }

    /// What was hidden for an edit is in the picture, and one mesh is copied
    /// once.
    #[test]
    fn a_picture_shows_what_an_edit_hid() {
        let (mut doc, id) = with_cube();
        let mesh = doc.object(id).unwrap().mesh().unwrap();
        let hidden = (0..6).map(|face| face == 0).collect();
        doc.mesh_mut(mesh).unwrap().attributes_mut().insert(
            kreate_mesh::attribute::names::HIDE_FACE,
            kreate_mesh::Domain::Face,
            kreate_mesh::AttrData::Bool(Arc::new(hidden)),
        );
        let mut evaluator = Evaluator::default();
        let shown = evaluator.run(&mut doc, &[]);
        assert!(!kreate_mesh::selection::any_hidden(&shown[0].1));
        let again = evaluator.run(&mut doc, &[]);
        assert!(Arc::ptr_eq(&shown[0].1, &again[0].1));
        // The one being edited keeps what it hides.
        let mut edited = vec![(id, doc.mesh_arc(mesh).unwrap().clone())];
        Whole::default().show(&mut edited, &[id]);
        assert!(kreate_mesh::selection::any_hidden(&edited[0].1));
        // And what is set aside is not in it at all.
        assert!(evaluator.run(&mut doc, &[id]).is_empty());
    }

    /// The section view cuts a picture as it cuts the window's.
    #[test]
    fn a_picture_is_cut_by_the_section_view() {
        let (mut doc, _) = with_cube();
        doc.design.section = Some(kreate_scene::design::Section {
            axis: 2,
            offset: 0.25,
            flip: false,
            cap: true,
        });
        let mut evaluator = Evaluator::default();
        let shown = evaluator.run(&mut doc, &[]);
        let bounds = shown[0].1.bounds();
        assert!((bounds.max.z - 0.25).abs() < 1e-5, "{bounds:?}");
        assert!((bounds.min.z + 1.0).abs() < 1e-5, "{bounds:?}");
        let whole = evaluator.cuts.whole_of(&shown[0].1).unwrap();
        assert!((whole.bounds().max.z - 1.0).abs() < 1e-5);
        let again = evaluator.run(&mut doc, &[]);
        assert!(Arc::ptr_eq(&shown[0].1, &again[0].1));
        doc.design.section = None;
        let whole = evaluator.run(&mut doc, &[]);
        assert!((whole[0].1.bounds().max.z - 1.0).abs() < 1e-5);
    }
}
