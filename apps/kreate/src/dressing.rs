//! What the Materials window asks for, done: the part or the face under a
//! material that is dragged or painted with is lit and named, and letting go
//! or clicking puts it there, as an operator that can be undone.

use std::sync::Arc;

use kreate::shell::materials::{Ask, Stuff, Tab};
use kreate_mesh::attribute::names;
use kreate_mesh::patches::Patches;
use kreate_mesh::MeshData;
use kreate_scene::{material_library, MaterialId};

use super::*;

/// What is under the pointer: a place on the skin of a part.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Under {
    object: ObjectId,
    /// Of the mesh that is shown.
    face: u32,
    slot: u32,
    /// Both in the world.
    at: DVec3,
    facing: DVec3,
}

/// Where a material is put.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// On what is selected.
    Selected,
    /// On a part, by its row in the outliner.
    Part(ObjectId),
    /// Let go over a part: over one of those selected, on them all.
    Dropped(Under),
    /// On what was clicked and on nothing else.
    Clicked(Under),
}

/// What is kept from one move of the pointer to the next.
#[derive(Default)]
pub(super) struct Dressing {
    skin: Option<(Arc<MeshData>, Patches)>,
    /// What the outline in the view is of: a face, or its whole part.
    lit: Option<(Under, bool)>,
    /// What the clicks put on, as was last said.
    painting: Option<Stuff>,
}

/// Past so many faces, and so many edges, a part is lit as a box.
const MOST_FACES: u32 = 200_000;
const MOST_EDGES: usize = 4_000;

type Lines = Vec<[DVec3; 2]>;

/// The twelve edges of the box a part is in.
fn boxed(mesh: &MeshData, place: glam::DAffine3) -> Lines {
    let b = mesh.bounds();
    let ends = [b.min.as_dvec3(), b.max.as_dvec3()];
    let corner = |i: usize| {
        let c = DVec3::new(ends[i & 1].x, ends[i >> 1 & 1].y, ends[i >> 2 & 1].z);
        place.transform_point3(c)
    };
    let from = (0..8usize).flat_map(|i| [1, 2, 4].map(|way| (i, way)));
    from.filter(|(i, way)| i & way == 0)
        .map(|(i, way)| [corner(i), corner(i | way)])
        .collect()
}

impl App {
    /// Whether some objects are being worked on from inside.
    fn in_a_mode(&self) -> bool {
        self.op_ctx.mode.acts_on() != kreate_ops::mode::ActsOn::Objects
    }

    /// The part the pointer is on, if a material can be put there now.
    fn material_under(&mut self) -> Option<Under> {
        let ndc = self.cursor_ndc()?;
        let aspect = self.viewport_aspect();
        let hit = self
            .pick
            .raycast_ndc(&self.doc, &self.evaluated, &self.camera, ndc, aspect)?;
        self.doc.object(hit.object)?.mesh()?;
        // A mode that is on some objects is not on the others.
        if self.in_a_mode() && !self.doc.selection.contains(hit.object) {
            return None;
        }
        let (_, mesh) = self.evaluated.iter().find(|(id, _)| *id == hit.object)?;
        let slots = mesh.attributes().get_i32(names::MATERIAL_INDEX);
        let slot = slots.and_then(|s| s.get(hit.face as usize)).copied();
        let ring = mesh.face_verts(hit.face);
        let ring: Vec<_> = ring.iter().map(|v| mesh.positions()[*v as usize]).collect();
        let normal = kreate_mesh::tessellate::newell_normal(&ring).as_dvec3();
        let out = self.doc.world_transform(hit.object).matrix3.inverse();
        Some(Under {
            object: hit.object,
            face: hit.face,
            slot: slot.unwrap_or(0).max(0) as u32,
            at: hit.point,
            facing: (out.transpose() * normal).normalize_or_zero(),
        })
    }

    /// The outline of what is under the pointer, in the world: the face, or
    /// what of the part has that slot.
    fn material_outline(&mut self, under: &Under, face_only: bool) -> Lines {
        let Some((_, mesh)) = self.evaluated.iter().find(|(id, _)| *id == under.object) else {
            return Vec::new();
        };
        let mesh = mesh.clone();
        let place = self.doc.world_transform(under.object);
        if mesh.num_faces() > MOST_FACES {
            return boxed(&mesh, place);
        }
        let known = self.dressing.skin.take();
        let known = known.filter(|(of, _)| Arc::ptr_eq(of, &mesh));
        let (mesh, patches) = known.unwrap_or_else(|| {
            let patches = Patches::of(&mesh);
            (mesh, patches)
        });
        let lines = match face_only {
            true => patches.outline(&mesh, &patches.at(&mesh, under.face)),
            false => {
                let several = self.doc.shown_slots(under.object).len() > 1;
                patches.creases(&mesh, several.then_some(under.slot as i32))
            }
        };
        let world = |v: u32| place.transform_point3(mesh.positions()[v as usize].as_dvec3());
        // A ball has no edge to light, and a sculpted head nothing but.
        let lines = match lines.len() {
            1..=MOST_EDGES => lines.iter().map(|edge| edge.map(world)).collect(),
            _ => boxed(&mesh, place),
        };
        self.dressing.skin = Some((mesh, patches));
        lines
    }

    /// Whether a click puts it on one face, and not on the part it is of.
    fn material_to_faces(&self) -> bool {
        self.ui.materials.to_faces && self.ui.materials.tab == Tab::Appearance
    }

    /// The parts that are selected.
    fn selected_parts(&self) -> Vec<ObjectId> {
        let selected = self.doc.selection.objects.iter().copied();
        let mesh = |id: &ObjectId| self.doc.object(*id).is_some_and(|o| o.mesh().is_some());
        selected.filter(mesh).collect()
    }

    /// What a material is called where the user reads.
    fn material_called(&self, stuff: Stuff) -> String {
        match stuff {
            Stuff::Library(id) => material_library::find(id)
                .map_or(String::new(), |m| self.ui.catalog.get(&m.name_key())),
            own => self
                .ui
                .materials
                .material(&self.doc, own)
                .map_or(String::new(), |m| m.name),
        }
    }

    /// Lights what a material that is dragged or painted with would go on,
    /// and says so beside the pointer.
    pub(super) fn update_dressing(&mut self) {
        let window = &self.ui.materials;
        let carried = window.dragged;
        let painting = window.chosen.filter(|_| window.painting);
        let busy = self.feature_pick.is_some() || self.fillet_tool.is_some() || self.mid_gesture();
        let stuff = carried.or(painting).filter(|_| !busy);
        let over = stuff.is_some() && self.press_belongs_to_viewport();
        let under = over.then(|| self.material_under()).flatten();
        let face_only = self.material_to_faces();
        let says = carried.zip(Some(under)).map(|(stuff, under)| {
            let name = self.material_called(stuff);
            let catalog = &self.ui.catalog;
            let Some(under) = under else {
                return catalog.get("materials-drop-nothing");
            };
            let part = self.doc.object(under.object);
            let part = part.map_or("", |o| o.name.as_str());
            let parts = self.selected_parts();
            let count = parts.len().to_string();
            let with = |key: &str, more: (&str, &str)| {
                catalog.get_args(key, &[("name", name.as_str()), more])
            };
            if face_only {
                with("materials-drop-on-face", ("part", part))
            } else if parts.len() > 1 && parts.contains(&under.object) {
                with("materials-drop-on-many", ("count", &count))
            } else {
                with("materials-drop-on", ("part", part))
            }
        });
        // The same face of the same part is lit the same.
        let lit = under.map(|u| (u, face_only));
        let still = match (&lit, &self.dressing.lit) {
            (Some((a, x)), Some((b, y))) => {
                a.object == b.object && a.face == b.face && a.slot == b.slot && x == y
            }
            (None, None) => true,
            _ => false,
        };
        if !still {
            self.ui.edges_hover = match under {
                Some(under) => self.material_outline(&under, face_only),
                None => Vec::new(),
            };
            self.redraw.set(RedrawReason::UI);
        }
        self.dressing.lit = lit;
        if self.ui.materials.says != says {
            self.ui.materials.says = says;
            self.redraw.set(RedrawReason::UI);
        }
    }

    /// Whether the pointer's moves are of any interest to the window.
    pub(super) fn dressing_follows(&self) -> bool {
        let window = &self.ui.materials;
        window.painting || window.dragged.is_some() || self.dressing.lit.is_some()
    }

    /// Does what the window asked for since the last frame, and says when
    /// clicks begin to put a material on.
    pub(super) fn follow_materials(&mut self) {
        for ask in std::mem::take(&mut self.ui.materials.asked) {
            self.answer_materials(ask);
        }
        let window = &self.ui.materials;
        let painting = window.chosen.filter(|_| window.painting);
        if painting != self.dressing.painting {
            self.dressing.painting = painting;
            let said = painting.map(|stuff| {
                let name = self.material_called(stuff);
                let args = [("name", name.as_str())];
                self.ui.catalog.get_args("materials-painting", &args)
            });
            self.status(&said.unwrap_or_default());
        }
        if self.dressing_follows() {
            self.update_dressing();
        }
    }

    pub(super) fn stop_painting_materials(&mut self) {
        self.ui.materials.painting = false;
        self.follow_materials();
    }

    /// A click in the view while painting.
    pub(super) fn paint_material_click(&mut self) {
        let Some(stuff) = self.ui.materials.chosen else {
            return;
        };
        if let Some(under) = self.material_under() {
            self.put_material(stuff, Place::Clicked(under));
            // What it is on now is another slot, or another mesh.
            self.unlight_materials();
        }
    }

    fn unlight_materials(&mut self) {
        self.dressing.lit = None;
        self.ui.edges_hover.clear();
        self.ui.materials.says = None;
    }

    /// The material that was dragged onto a row of the outliner.
    pub(super) fn material_onto(&mut self, object: ObjectId) {
        if let Some(stuff) = self.ui.materials.chosen {
            self.put_material(stuff, Place::Part(object));
        }
    }

    fn answer_materials(&mut self, ask: Ask) {
        match ask {
            // Nothing says which faces, except in edit mode: they are clicked.
            Ask::Apply(stuff) if self.material_to_faces() && !self.op_ctx.mode.edits_elements() => {
                self.ui.materials.chosen = Some(stuff);
                self.ui.materials.painting = true;
            }
            Ask::Apply(stuff) => self.put_material(stuff, Place::Selected),
            Ask::Drop(stuff) => {
                if let Some(under) = self.material_under() {
                    self.put_material(stuff, Place::Dropped(under));
                }
                self.unlight_materials();
            }
            Ask::Replace { old, with } => {
                let Some(old) = self.doc.material_uid(old) else {
                    return;
                };
                if let Some((with, name)) = self.material_text(with, true) {
                    let mut p = PropertyMap::new();
                    p.set("material", PropertyValue::Text(old.raw().to_string()));
                    p.set("with", PropertyValue::Text(with));
                    p.set("name", PropertyValue::Text(name));
                    self.run_op("material.replace", p);
                }
            }
            Ask::Copy(Stuff::Mine(id)) => {
                let shelf = self.ui.materials.shelf.as_ref();
                let brought = shelf.and_then(|s| self.doc.bring_material(&s.doc, id));
                if let Some(id) = brought {
                    self.ui.materials.chosen = Some(Stuff::Own(id));
                    self.redraw.set(RedrawReason::SCENE_CHANGED);
                }
            }
            Ask::Copy(stuff) => {
                let Some((material, _)) = self.material_text(stuff, true) else {
                    return;
                };
                let there: std::collections::HashSet<MaterialId> =
                    self.doc.materials().map(|(id, _)| id).collect();
                let mut p = PropertyMap::new();
                p.set("material", PropertyValue::Text(material));
                if let Stuff::Library(_) = stuff {
                    let name = self.material_called(stuff);
                    p.set("name", PropertyValue::Text(name));
                }
                self.run_op("material.duplicate", p);
                let mut now = self.doc.materials().map(|(id, _)| id);
                if let Some(new) = now.find(|id| !there.contains(id)) {
                    self.ui.materials.chosen = Some(Stuff::Own(new));
                }
            }
            Ask::Keep(id) => {
                let name = self.material_called(Stuff::Own(id));
                let Some(shelf) = &mut self.ui.materials.shelf else {
                    return;
                };
                let kept = shelf.keep(&self.doc, id);
                self.say_shelf(kept, Some(&name));
            }
            Ask::Forget(id) => {
                let gone = self.ui.materials.shelf.as_mut().map(|s| s.forget(id));
                self.say_shelf(gone.unwrap_or(Ok(())), None);
            }
            Ask::Star(id, on) => {
                let kept = self.ui.materials.shelf.as_mut().map(|s| s.star(id, on));
                self.say_shelf(kept.unwrap_or(Ok(())), None);
            }
        }
    }

    /// What came of writing My Materials: `kept` is what is in them now.
    fn say_shelf(&mut self, done: Result<(), String>, kept: Option<&str>) {
        let catalog = &self.ui.catalog;
        let said = match (&done, kept) {
            (Err(why), _) => catalog.get_args("materials-keep-failed", &[("why", why.as_str())]),
            (Ok(()), Some(name)) => catalog.get_args("materials-kept", &[("name", name)]),
            (Ok(()), None) => return,
        };
        self.status(&said);
    }

    /// How an operator is told of a material, and what one that comes out of
    /// the library is to be called. `look` is for the operators that take any
    /// of the library, and not only what a part can be made of.
    fn material_text(&mut self, stuff: Stuff, look: bool) -> Option<(String, String)> {
        match stuff {
            Stuff::Library(id) => {
                let name = self.material_called(stuff);
                let id = match look {
                    true => format!("library:{id}"),
                    false => id.to_string(),
                };
                Some((id, name))
            }
            Stuff::Own(id) => {
                let uid = self.doc.material_uid(id)?;
                Some((uid.raw().to_string(), String::new()))
            }
            Stuff::Mine(id) => {
                let shelf = self.ui.materials.shelf.as_ref()?;
                let id = self.doc.bring_material(&shelf.doc, id)?;
                let uid = self.doc.material_uid(id)?;
                Some((uid.raw().to_string(), String::new()))
            }
        }
    }

    /// Puts a material where it was let go, clicked or asked for.
    fn put_material(&mut self, stuff: Stuff, place: Place) {
        let physical = self.ui.materials.tab == Tab::Physical;
        let entry = match stuff {
            Stuff::Library(id) => material_library::find(id),
            _ => None,
        };
        if physical && entry.is_some_and(|e| !e.category.is_stuff()) {
            let said = self.ui.catalog.get("materials-only-a-look");
            self.status(&said);
            return;
        }
        let target = match place {
            Place::Selected => None,
            Place::Part(object) => Some(object),
            Place::Dropped(under) | Place::Clicked(under) => Some(under.object),
        };
        let mut together = place == Place::Selected;
        if let Some(object) = target {
            let selected = self.doc.selection.contains(object);
            let working = self.in_a_mode();
            if working && !selected {
                return;
            }
            together = selected && !matches!(place, Place::Clicked(_));
            // A mode's objects stay in it, whichever of them it goes on.
            if !together && !working {
                self.doc.selection.clear();
            }
            self.doc.selection.add(object);
        }
        let several = together && self.selected_parts().len() > 1;
        let face = match place {
            Place::Dropped(under) | Place::Clicked(under) if self.material_to_faces() => {
                Some(under)
            }
            _ => None,
        };
        // Which slot: as the window says for a selection, or the one that was
        // pointed at, where there is more than one.
        let slot = match place {
            Place::Selected => self.ui.materials.slot,
            Place::Part(_) => None,
            Place::Dropped(under) | Place::Clicked(under) => {
                let has = |id: &ObjectId| self.doc.shown_slots(*id).len() > under.slot as usize;
                let parts = match several {
                    true => self.selected_parts(),
                    false => vec![under.object],
                };
                let many = self.doc.shown_slots(under.object).len() > 1;
                Some(under.slot).filter(|_| many && parts.iter().all(has))
            }
        };
        let Some((material, name)) = self.material_text(stuff, !physical) else {
            return;
        };
        let mut p = PropertyMap::new();
        if physical {
            p.set("preset", PropertyValue::Text(material));
            // The one there is, if it still is what the library shows.
            let as_made = |(_, m): (MaterialId, &kreate_scene::Material)| {
                m.physical.as_deref() == entry.map(|e| e.id) && material_library::is_as_made(m)
            };
            if entry.is_some() && !self.doc.materials().any(as_made) {
                let name = kreate_ops::ops::object::free_material_name(&self.doc, &name, None);
                p.set("name", PropertyValue::Text(name));
            }
            p.set("slot", PropertyValue::Int(slot.map_or(0, i64::from)));
            self.run_op("material.apply_physical", p);
            return;
        }
        p.set("material", PropertyValue::Text(material));
        p.set("name", PropertyValue::Text(name));
        match face {
            Some(under) => {
                p.set("faces", PropertyValue::Floats(under.at.to_array().to_vec()));
                let facing = under.facing.to_array().to_vec();
                p.set("facing", PropertyValue::Floats(facing));
            }
            None => {
                // In edit mode all of a part is its selected faces, which is
                // not what was pointed at.
                let edits = self.op_ctx.mode.edits_elements();
                let whole = match (edits, target) {
                    (true, Some(_)) => 0,
                    _ => -1,
                };
                p.set("slot", PropertyValue::Int(slot.map_or(whole, i64::from)));
            }
        }
        self.run_op("material.apply_appearance", p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two boxes seen from above, the left one of two materials, the pointer
    /// in the middle of neither.
    fn shop() -> (App, ObjectId, ObjectId) {
        let mut app = crate::tests::app();
        let place = |app: &mut App, name: &str, x: f64| {
            let cube = kreate_mesh::primitives::cube(0.5);
            let id = app.doc.add_mesh_object(name, cube);
            if let Some(o) = app.doc.object_mut(id) {
                o.transform.translation = DVec3::new(x, 0.0, 0.0);
            }
            id
        };
        let left = place(&mut app, "Left", -1.0);
        let right = place(&mut app, "Right", 1.0);
        app.viewport_px = Some((0.0, 0.0, 1000.0, 500.0));
        app.camera = kreate_render::Camera {
            pivot: DVec3::ZERO,
            distance: 5.0,
            rotation: glam::DQuat::IDENTITY,
            ..Default::default()
        };
        app.ui.materials.open = true;
        app.ui.materials.shelf = Some(Default::default());
        app.evaluate_scene();
        (app, left, right)
    }

    /// Puts the pointer over the middle of an object's top.
    fn point_at(app: &mut App, object: ObjectId) {
        let at = app.doc.world_transform(object).translation + DVec3::Z * 0.25;
        let aspect = app.viewport_aspect();
        let from_eye = (at - app.camera.eye()).as_vec3();
        let clip = app.camera.view_projection(aspect).project_point3(from_eye);
        let (x, y) = (clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5);
        app.input.cursor = Some((f64::from(x) * 1000.0, f64::from(y) * 500.0));
        assert_eq!(app.material_under().map(|u| u.object), Some(object));
    }

    fn ask(app: &mut App, ask: Ask) {
        app.ui.materials.asked.push(ask);
        app.follow_materials();
        app.evaluate_scene();
    }

    fn shown(app: &App, object: ObjectId, slot: usize) -> String {
        let id = app.doc.material_id_at(object, slot);
        let m = id.and_then(|id| app.doc.material(id));
        m.map_or(String::new(), |m| m.name.clone())
    }

    fn made(app: &App, object: ObjectId) -> String {
        let id = app.doc.made_of(object, 0);
        let m = id.and_then(|id| app.doc.material(id));
        m.map_or(String::new(), |m| m.name.clone())
    }

    #[test]
    fn a_material_let_go_over_a_part_goes_on_it() {
        let (mut app, left, right) = shop();
        app.doc.selection.add(right);
        point_at(&mut app, left);
        // While it is over it, it is said where it would go, and lit.
        app.ui.materials.dragged = Some(Stuff::Library("steel"));
        app.follow_materials();
        assert_eq!(app.ui.materials.says.as_deref(), Some("Steel on Left"));
        assert_eq!(app.ui.edges_hover.len(), 12);
        let steps = app.history.entries().len();
        app.ui.materials.dragged = None;
        ask(&mut app, Ask::Drop(Stuff::Library("steel")));
        assert!(app.ui.edges_hover.is_empty());
        assert_eq!(app.ui.materials.says, None);
        assert_eq!(made(&app, left), "Steel");
        assert_eq!(made(&app, right), "", "only that one");
        assert_eq!(app.doc.selection.objects, [left]);
        assert_eq!(app.history.entries().len(), steps + 1);
        assert_eq!(app.doc.density_of(left), 7850.0);

        // And a look over it: it weighs what it did.
        app.ui.materials.tab = Tab::Appearance;
        ask(&mut app, Ask::Drop(Stuff::Library("car_paint_red")));
        assert_eq!(made(&app, left), "Steel");
        assert_eq!(shown(&app, left, 0), "Car Paint, Red");
        assert_eq!(app.doc.density_of(left), 7850.0);

        // Over nothing, nothing.
        let steps = app.history.entries().len();
        app.input.cursor = Some((5.0, 5.0));
        app.ui.materials.dragged = Some(Stuff::Library("oak"));
        app.follow_materials();
        let says = app.ui.catalog.get("materials-drop-nothing");
        assert_eq!(app.ui.materials.says, Some(says));
        ask(&mut app, Ask::Drop(Stuff::Library("oak")));
        assert_eq!(app.history.entries().len(), steps);
    }

    /// Fusion's way with several: what is selected gets it with the one it is
    /// let go over.
    #[test]
    fn over_one_of_the_selected_it_goes_on_them_all() {
        let (mut app, left, right) = shop();
        app.doc.selection.add(left);
        app.doc.selection.add(right);
        point_at(&mut app, left);
        app.ui.materials.dragged = Some(Stuff::Library("oak"));
        app.follow_materials();
        assert_eq!(app.ui.materials.says.as_deref(), Some("Oak on 2 parts"));
        app.ui.materials.dragged = None;
        ask(&mut app, Ask::Drop(Stuff::Library("oak")));
        assert_eq!([made(&app, left), made(&app, right)], ["Oak", "Oak"]);
        assert_eq!(app.doc.materials().count(), 1, "and it is one material");
        assert_eq!(app.doc.selection.objects.len(), 2);
    }

    #[test]
    fn painting_puts_it_on_the_faces_that_are_clicked() {
        let (mut app, left, right) = shop();
        app.doc.selection.add(left);
        app.doc.selection.add(right);
        app.ui.materials.tab = Tab::Appearance;
        app.ui.materials.to_faces = true;
        // Apply does not know which: the clicks say.
        ask(&mut app, Ask::Apply(Stuff::Library("gold")));
        assert!(app.ui.materials.painting);
        let said = app.ui.status.clone().unwrap_or_default();
        assert!(said.contains("Gold"), "{said}");
        point_at(&mut app, right);
        app.follow_materials();
        assert_eq!(app.ui.edges_hover.len(), 4, "the face alone");
        app.paint_material_click();
        app.evaluate_scene();
        assert_eq!(shown(&app, right, 1), "Gold");
        let slots = |app: &App, id: ObjectId| {
            let (_, mesh) = app.evaluated.iter().find(|(o, _)| *o == id).unwrap();
            let slots = mesh.attributes().get_i32(names::MATERIAL_INDEX);
            slots.map_or(0, |s| s.iter().filter(|s| **s == 1).count())
        };
        assert_eq!([slots(&app, left), slots(&app, right)], [0, 1]);
        // The same face again is painted already, and is no step.
        let steps = app.history.entries().len();
        app.paint_material_click();
        assert_eq!(app.history.entries().len(), steps);
        // The slot that is pointed at is the one a whole part's look goes on.
        app.ui.materials.to_faces = false;
        app.ui.materials.chosen = Some(Stuff::Library("oak"));
        app.paint_material_click();
        assert_eq!(shown(&app, right, 1), "Oak");
        assert_eq!(shown(&app, right, 0), "");
        app.stop_painting_materials();
        assert!(app.ui.edges_hover.is_empty() && !app.dressing_follows());
    }

    #[test]
    fn a_material_is_replaced_copied_and_kept_for_the_next_design() {
        let (mut app, left, right) = shop();
        app.doc.selection.add(left);
        app.doc.selection.add(right);
        ask(&mut app, Ask::Apply(Stuff::Library("oak")));
        let oak = app.doc.made_of(left, 0).unwrap();
        let with = Stuff::Library("walnut");
        ask(&mut app, Ask::Replace { old: oak, with });
        assert_eq!([made(&app, left), made(&app, right)], ["Walnut", "Walnut"]);
        assert_eq!(app.doc.materials().count(), 1);

        ask(&mut app, Ask::Copy(Stuff::Library("walnut")));
        let Some(Stuff::Own(copy)) = app.ui.materials.chosen else {
            panic!("the copy is chosen");
        };
        assert_ne!(app.doc.made_of(left, 0), Some(copy));
        if let Some(m) = app.doc.material_mut(copy) {
            m.name = "My Walnut".into();
        }
        ask(&mut app, Ask::Keep(copy));
        let said = app.ui.status.clone().unwrap_or_default();
        assert!(said.contains("My Walnut"), "{said}");

        // In another design it is still there, and what was of the first is not.
        app.adopt(Document::new());
        assert_eq!(app.ui.materials.chosen, None);
        let id = app
            .doc
            .add_mesh_object("New", kreate_mesh::primitives::cube(1.0));
        app.doc.selection.add(id);
        let shelf = app.ui.materials.shelf.as_ref().unwrap();
        let mine = shelf.doc.materials().next().unwrap().0;
        ask(&mut app, Ask::Apply(Stuff::Mine(mine)));
        assert_eq!(made(&app, id), "My Walnut");
        ask(&mut app, Ask::Apply(Stuff::Mine(mine)));
        assert_eq!(app.doc.materials().count(), 1, "brought in once");
        ask(&mut app, Ask::Forget(mine));
        let shelf = app.ui.materials.shelf.as_ref().unwrap();
        assert_eq!(shelf.doc.materials().count(), 0);
        ask(&mut app, Ask::Star("oak", true));
        let shelf = app.ui.materials.shelf.as_ref().unwrap();
        assert!(shelf.stars.contains("oak"));
    }

    /// A row of the outliner is a place to let one go, too.
    #[test]
    fn a_row_of_the_outliner_takes_it() {
        let (mut app, _, right) = shop();
        app.ui.materials.chosen = Some(Stuff::Library("copper"));
        let object = shell::object_key(right);
        app.ui.queue.push(Command::MaterialOnto { object });
        app.drain_ui_commands();
        assert_eq!(made(&app, right), "Copper");
    }

    /// What is only a look is not stuff a part can be made of.
    #[test]
    fn a_light_is_not_what_a_part_is_made_of() {
        let (mut app, left, _) = shop();
        app.doc.selection.add(left);
        ask(&mut app, Ask::Apply(Stuff::Library("led_white")));
        assert_eq!(made(&app, left), "");
        let said = app.ui.catalog.get("materials-only-a-look");
        assert_eq!(app.ui.status.as_deref(), Some(said.as_str()));
    }

    /// A ball has no edges and is lit as a box; so is one of a million faces.
    #[test]
    fn a_part_without_edges_is_lit_as_a_box() {
        let (mut app, _, _) = shop();
        let ball = kreate_mesh::primitives::uv_sphere(0.3, 24, 12);
        let ball = app.doc.add_mesh_object("Ball", ball);
        app.evaluate_scene();
        point_at(&mut app, ball);
        app.ui.materials.dragged = Some(Stuff::Library("steel"));
        app.follow_materials();
        let lit = &app.ui.edges_hover;
        assert_eq!(lit.len(), 12);
        let long: f64 = lit.iter().map(|[a, b]| a.distance(*b)).sum();
        assert!((long - 12.0 * 0.6).abs() < 0.05, "{long}");
    }
}
