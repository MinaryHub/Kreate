//! The document's scene, as the path tracer takes it.
//!
//! In one place for the window's own view, the views beside it and a finished
//! render ([`crate::stills`]): all of them trace the same scene, because all
//! of them are handed it here.

use std::collections::HashMap;
use std::sync::Arc;

use kreate_math::DAffine3;
use kreate_mesh::MeshData;
use kreate_render::pathtrace::{PtMesh, PtSurface};
use kreate_render::viewport::Viewport;
use kreate_render::RenderMeshCpu;
use kreate_scene::{Document, ObjectId};
use rayon::prelude::*;

use crate::lamps::Lamps;
use crate::materials::Materials;

/// What a traced scene is made of: the document's objects with their
/// modifiers run, their compiled materials, and the area lights' panels.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub doc: &'a Document,
    pub evaluated: &'a [(ObjectId, Arc<MeshData>)],
    pub materials: &'a Materials,
    pub lamps: &'a Lamps,
}

/// What a scene was, to tell whether it is the same one: first what the
/// tracer has to be handed again for — shapes, places, the materials' code
/// and pictures — then everything, the materials' numbers with it.
pub type Key = (u64, u64);

/// One mesh as triangles, read once however many objects show it.
struct Shape {
    /// What the tracer knows it by: see [`PtMesh::serial`].
    serial: u64,
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    normals: Vec<kreate_math::Vec3>,
    indices: Vec<u32>,
    colors: Vec<u32>,
    submeshes: Vec<kreate_render::mesh_gpu::Submesh>,
}

impl Shape {
    fn of(cpu: RenderMeshCpu) -> Self {
        Self {
            serial: kreate_render::pathtrace::serial(),
            positions: cpu.positions.iter().map(|p| p.0).collect(),
            normals: cpu
                .normals
                .par_iter()
                .with_min_len(4096)
                .map(|n| kreate_render::mesh_gpu::oct_decode(*n))
                .collect(),
            uvs: cpu.uvs,
            indices: cpu.indices,
            colors: cpu.colors,
            submeshes: cpu.submeshes,
        }
    }
}

/// The meshes a scene was last made of, as triangles.
///
/// Reading them is most of what handing a scene over costs, and the tracer
/// knows a shape again that it has been handed before: a thing that moved is
/// neither read nor sent a second time.
#[derive(Clone, Default)]
pub struct Shapes {
    /// By where the mesh lies in memory — and with the mesh, so that no other
    /// comes to lie there.
    kept: HashMap<usize, (Arc<MeshData>, Arc<Shape>)>,
}

impl Shapes {
    /// Has every one of `meshes`, and no other.
    fn follow<'m>(&mut self, meshes: impl Iterator<Item = &'m Arc<MeshData>>) {
        let shown: HashMap<usize, &Arc<MeshData>> =
            meshes.map(|m| (Arc::as_ptr(m) as usize, m)).collect();
        self.kept.retain(|at, _| shown.contains_key(at));
        let missing: Vec<_> = shown
            .into_iter()
            .filter(|(at, _)| !self.kept.contains_key(at))
            .collect();
        let read: Vec<_> = missing
            .into_par_iter()
            .map(|(at, mesh)| {
                let shape = Shape::of(RenderMeshCpu::extract(mesh));
                (at, (mesh.clone(), Arc::new(shape)))
            })
            .collect();
        self.kept.extend(read);
    }

    /// Has `mesh` as it was `read` for the view that is not traced, which
    /// saves reading it again. One it has already stays what it is.
    pub fn take(&mut self, mesh: &Arc<MeshData>, read: RenderMeshCpu) {
        self.kept
            .entry(Arc::as_ptr(mesh) as usize)
            .or_insert_with(|| (mesh.clone(), Arc::new(Shape::of(read))));
    }

    fn of(&self, mesh: &Arc<MeshData>) -> &Shape {
        &self.kept[&(Arc::as_ptr(mesh) as usize)].1
    }

    /// Forgets them all.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl<'a> Scene<'a> {
    /// What the tracer is to have while the view is lit but not traced, and
    /// `held` is what it has: no objects, which nobody would see and which
    /// would cost each edit as much again as the view itself does. Their
    /// materials it is told, for their shader to be there by the time the
    /// view is traced. But the objects too if it still has them from the last
    /// time, for as long as they are the same. With its key.
    pub fn while_not_traced(self, held: Option<Key>) -> (Self, Key) {
        let bare = Scene {
            evaluated: &[],
            ..self
        };
        let key = bare.key();
        match held {
            Some((structure, _)) if structure != key.0 => {
                let whole = self.key();
                match whole.0 == structure {
                    true => (self, whole),
                    false => (bare, key),
                }
            }
            _ => (bare, key),
        }
    }

    /// The objects a picture shows, and where: not the cutters, which have no
    /// surface in it, and an assembly's parts as far apart as they are drawn,
    /// as in the viewport's own passes.
    ///
    /// In the order the tracer is handed them, which is what a pixel's
    /// number for the thing it shows counts by
    /// ([`kreate_render::viewport::RenderPasses::mesh_ids`]).
    pub fn shown(&self) -> Vec<(ObjectId, &'a Arc<MeshData>, DAffine3)> {
        let cutters = kreate_scene::modifier::boolean_cutters(self.doc);
        let exploded = &self.doc.design.exploded;
        self.evaluated
            .iter()
            .filter(|(id, _)| !cutters.contains(id))
            .map(|(id, mesh)| (*id, mesh, exploded.world_transform(self.doc, *id)))
            .collect()
    }

    /// See [`Key`].
    pub fn key(&self) -> Key {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (id, mesh, transform) in self.shown() {
            (Arc::as_ptr(mesh) as usize).hash(&mut h);
            for v in transform.to_cols_array() {
                v.to_bits().hash(&mut h);
            }
            self.materials.index_of(self.doc, id).hash(&mut h);
            self.materials.slots_of(self.doc, id).hash(&mut h);
            self.lamps.class_of(id).hash(&mut h);
        }
        for p in &self.lamps.panels {
            for v in p.radiance {
                v.to_bits().hash(&mut h);
            }
            for v in p.positions.iter().flatten() {
                v.to_bits().hash(&mut h);
            }
            for v in p.transform.to_cols_array() {
                v.to_bits().hash(&mut h);
            }
            let l = &p.lamp;
            (l.spread.to_bits(), l.seen, l.light).hash(&mut h);
            (l.cast_shadow, l.affect_diffuse, l.affect_specular).hash(&mut h);
        }
        let mut structure = h.clone();
        self.materials
            .tracer_structure_key(self.doc)
            .hash(&mut structure);
        self.materials.tracer_key(self.doc).hash(&mut h);
        (structure.finish(), h.finish())
    }

    /// The materials' surfaces and, after them, each area light as the
    /// glowing panel it is, with a surface of its own.
    fn with_panels(&self, mut surfaces: Vec<PtSurface>) -> Vec<PtSurface> {
        surfaces.extend(self.lamps.panels.iter().map(|p| PtSurface {
            base_color: [0.0; 3],
            roughness: 1.0,
            emission: p.radiance,
            panel: Some(p.lamp),
            ..Default::default()
        }));
        surfaces
    }

    /// Hands over only the materials' numbers, for a scene whose structure is
    /// the one `viewports` already have. `false` when one of them could not
    /// take them in place, and wants the whole scene.
    pub fn refresh(&self, viewports: &mut [&mut Viewport], queue: &wgpu::Queue) -> bool {
        let (surfaces, values) = self.materials.for_tracer_values(self.doc);
        let surfaces = self.with_panels(surfaces);
        let mut taken = true;
        for v in viewports {
            taken &= v.update_path_trace_surfaces(queue, &surfaces, &values);
        }
        taken
    }

    /// Hands the whole scene to `viewports`, reading only the meshes that
    /// `shapes` has not kept from the last one.
    pub fn hand_to(
        &self,
        shapes: &mut Shapes,
        viewports: &mut [&mut Viewport],
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        let materials = self.materials.for_tracer(self.doc);
        let first_panel = materials.surfaces.len() as u32;
        let surfaces = self.with_panels(materials.surfaces.clone());
        let shown = self.shown();
        shapes.follow(shown.iter().map(|(_, mesh, _)| *mesh));
        // Linked copies hand the tracer the same shape, which it stores once
        // and places at each.
        let placed: Vec<_> = shown
            .iter()
            .map(|(id, mesh, transform)| {
                let shape = shapes.of(mesh);
                (
                    shape,
                    *transform,
                    self.materials.index_of(self.doc, *id),
                    self.materials.runs_of(self.doc, *id, &shape.submeshes),
                    self.lamps.class_of(*id),
                )
            })
            .collect();
        let mut meshes: Vec<PtMesh<'_>> = placed
            .iter()
            .map(|(shape, transform, surface, runs, class)| PtMesh {
                positions: &shape.positions,
                uvs: &shape.uvs,
                normals: &shape.normals,
                colors: &shape.colors,
                indices: &shape.indices,
                transform: *transform,
                surface: *surface,
                light_class: *class,
                runs,
                serial: shape.serial,
            })
            .collect();
        let panels = &self.lamps.panels;
        let panel_uvs: Vec<Vec<[f32; 2]>> = panels
            .iter()
            .map(|p| vec![[0.0; 2]; p.positions.len()])
            .collect();
        meshes.extend(
            panels
                .iter()
                .zip(&panel_uvs)
                .enumerate()
                .map(|(i, (p, uvs))| PtMesh {
                    positions: &p.positions,
                    uvs,
                    normals: &p.normals,
                    colors: &[],
                    indices: &p.indices,
                    transform: p.transform,
                    surface: first_panel + i as u32,
                    light_class: 0,
                    runs: &[],
                    // Four corners, made anew each time: read again sooner
                    // than kept.
                    serial: 0,
                }),
        );
        for v in viewports {
            v.set_path_trace_scene(
                device,
                queue,
                &meshes,
                &surfaces,
                &materials.pictures,
                &materials.materials(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view that is not traced has the tracer keep the objects it has while
    /// they are what they were, and gives it none otherwise.
    #[test]
    fn a_view_that_is_not_traced_hands_over_no_objects() {
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        let cube = doc.add_object(kreate_scene::Object::new(
            "Cube",
            kreate_scene::ObjectData::Mesh(mesh),
        ));
        let evaluated = [(cube, Arc::new(kreate_mesh::primitives::cube(1.0)))];
        let other = [(cube, Arc::new(kreate_mesh::primitives::cube(2.0)))];
        let materials = Materials::compile(&doc);
        let lamps = Lamps::default();
        let of = |evaluated| Scene {
            doc: &doc,
            evaluated,
            materials: &materials,
            lamps: &lamps,
        };
        let whole = of(&evaluated);
        let (bare, none) = whole.while_not_traced(None);
        assert!(bare.shown().is_empty());
        assert_eq!(bare.key(), none);
        assert_ne!(whole.key(), none);
        // Had, and the same: kept. Had, and another: gone.
        let (kept, key) = whole.while_not_traced(Some(whole.key()));
        assert_eq!(kept.shown().len(), 1);
        assert_eq!(key, whole.key());
        let (gone, key) = of(&other).while_not_traced(Some(whole.key()));
        assert!(gone.shown().is_empty());
        assert_eq!(key, none);
        // Nor is it handed over because it is there to be.
        assert_eq!(whole.while_not_traced(Some(none)).1, none);
    }

    /// Read once for the view, a mesh is not read again for the tracer.
    #[test]
    fn a_shape_read_for_the_view_is_the_tracers_too() {
        let cube = Arc::new(kreate_mesh::primitives::cube(1.0));
        let mut shapes = Shapes::default();
        shapes.take(&cube, RenderMeshCpu::extract(&cube));
        let first = shapes.of(&cube).serial;
        shapes.follow([&cube].into_iter());
        assert_eq!(shapes.of(&cube).serial, first);
        // Nor does the tracer take one it has for another.
        shapes.take(&cube, RenderMeshCpu::extract(&cube));
        assert_eq!(shapes.of(&cube).serial, first);
        let read = Shape::of(RenderMeshCpu::extract(&cube));
        let had = shapes.of(&cube);
        assert_eq!(read.positions, had.positions);
        assert_eq!(read.normals, had.normals);
        assert_eq!(read.indices, had.indices);
    }

    /// A mesh that stays is read once; one that goes is let go of.
    #[test]
    fn a_shape_is_read_once_and_kept_while_it_is_shown() {
        let cube = Arc::new(kreate_mesh::primitives::cube(1.0));
        let other = Arc::new(kreate_mesh::primitives::cube(2.0));
        let mut shapes = Shapes::default();
        shapes.follow([&cube, &other, &cube].into_iter());
        assert_eq!(shapes.kept.len(), 2);
        let first = shapes.of(&cube).serial;
        assert_ne!(first, shapes.of(&other).serial);
        shapes.follow([&cube].into_iter());
        assert_eq!(shapes.of(&cube).serial, first);
        assert_eq!(Arc::strong_count(&other), 1);
        // The same mesh under another handle is another shape: nothing says
        // that the two are alike.
        let copy = Arc::new((*cube).clone());
        shapes.follow([&copy].into_iter());
        assert_ne!(shapes.of(&copy).serial, first);
    }
}
