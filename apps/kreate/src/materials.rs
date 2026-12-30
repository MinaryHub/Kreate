//! Compiling the document's materials for the viewport.
//!
//! The joining §0 leaves to the application. `kreate-render` cannot see a
//! `ShaderGraph` any more than it can see a `Document`, so a material reaches
//! it as text, numbers and pixels — and this is where the document turns into
//! those.
//!
//! # Recompiled whenever the document moves, handed over almost never
//!
//! Compiling is string building and costs microseconds; a pipeline takes a
//! driver a good part of a second. So whenever the document moves everything
//! is compiled, and what is compared is the *code* and which pictures it
//! reads: if they are the same, only the numbers are written, which is sixteen
//! bytes a material. That is what a colour slider costs, and it works because
//! the compiler keeps constants out of the text on purpose. Where they are not
//! the same the renderer makes what is new and nothing else: see
//! [`Viewport::set_materials`] and [`crate::pictures`].
//!
//! # Index zero is the material an object has not got
//!
//! A fresh cube has no material and must still be shaded. So the list always
//! starts with a plain grey, and an object with nothing assigned points at it.
//! Not an error and not invisible — the same judgement the renderer used to
//! make with its default `Surface`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use kreate_render::pathtrace::{PtMaterial, PtMaterials, PtShape, PtSurface, PtTrials, Uses};
use kreate_render::viewport::{MaterialSource, Plain, Viewport};
use kreate_render::{Picture, TextureKind};
use kreate_scene::document::MaterialId;
use kreate_scene::shader::ShaderGraph;
use kreate_scene::Document;

/// The document's materials, compiled.
pub struct Materials {
    /// Parallel: what each material compiled to.
    pub compiled: Vec<kreate_shader::Compiled>,
    /// And the pictures it reads: see [`pictures_for`].
    pub pictures: Vec<Vec<Arc<Picture>>>,
    /// Where each of the document's materials landed in `compiled`.
    index: std::collections::HashMap<MaterialId, u32>,
    /// Parallel: whether anything is made of it. See [`Materials::worn`].
    worn: OnceLock<Vec<bool>>,
}

impl Materials {
    /// Compiles every material in the document, plus the default at zero.
    pub fn compile(doc: &Document) -> Self {
        // The default first, so its index is zero whatever else happens.
        let mut compiled = vec![compile_one(
            doc,
            &ShaderGraph::standard(
                "Default",
                kreate_math::SceneRgb::new(0.8, 0.8, 0.8),
                0.0,
                0.5,
            ),
        )];
        let mut index = std::collections::HashMap::new();
        for (id, material) in doc.materials() {
            index.insert(id, compiled.len() as u32);
            // The flat fields as the graph they are. A material will carry its
            // own graph when there is an editor to build one in; until then
            // this is the same model reached by a shorter route, and the route
            // lives beside the fields rather than here — one answer to "what is
            // a standard surface", which is what keeps a field added to the
            // material from having to be added twice.
            compiled.push(compile_material(doc, material));
        }
        // Each image asked for once, however many materials read it.
        let mut known = HashMap::new();
        let pictures = compiled
            .iter()
            .map(|c| {
                reads(c)
                    .map(|(id, space)| {
                        let picture = || crate::pictures::of(doc, id, space);
                        known.entry((id, space)).or_insert_with(picture).clone()
                    })
                    .collect()
            })
            .collect();
        Self {
            compiled,
            pictures,
            index,
            worn: OnceLock::new(),
        }
    }

    /// Which material an object is drawn with.
    ///
    /// Slot zero, which is every object that has not been given per-face
    /// materials — per-face slots need the draw split by slot, which is a
    /// change to how a mesh is uploaded rather than to what is handed over
    /// here.
    pub fn index_of(&self, doc: &Document, object: kreate_scene::ObjectId) -> u32 {
        doc.material_id_at(object, 0)
            .and_then(|id| self.index.get(&id).copied())
            .unwrap_or(0)
    }

    /// Which of the compiled materials something in the document is made of,
    /// shown or hidden.
    ///
    /// The others are nothing to the tracer. A document collects them — each
    /// material somebody tried on and thought better of stays in it — and
    /// their code would be built into its shader and carried along by every
    /// ray: glass that nothing is made of costs a room without any almost as
    /// much as glass in its windows does.
    fn worn(&self, doc: &Document) -> &[bool] {
        self.worn.get_or_init(|| {
            let mut worn = vec![false; self.compiled.len()];
            for (id, _) in doc.objects() {
                let slots = self.slots_of(doc, id);
                for index in slots.into_iter().chain([self.index_of(doc, id)]) {
                    worn[index as usize] = true;
                }
            }
            worn
        })
    }

    /// The materials as the path tracer runs them, by compiled index.
    ///
    /// **The viewport's code, not a second reading of the graph.** Each
    /// surface names its compiled material, and the tracer runs that
    /// material's own function — rewritten by the compiler to read the
    /// tracer's buffers — for its colour, metal, roughness and normal. What
    /// stays flat is what the tracer needs before it shades: the glow, which
    /// it aims at, and the glass, which it chooses by.
    ///
    /// Its numbers and which pictures it reads are not in its code but among
    /// its constants, so materials that differ only in those are one function.
    ///
    /// Of one that nothing is made of ([`Materials::worn`]) there is only its
    /// place in the lists.
    pub fn for_tracer(&self, doc: &Document) -> TracerMaterials {
        let worn = self.worn(doc);
        let once = self.once(doc);
        let mut shapes: Vec<PtShape> = Vec::new();
        let mut materials = Vec::with_capacity(self.compiled.len());
        let mut numbers = 0u32;
        for (compiled, worn) in self.compiled.iter().zip(worn) {
            if !worn {
                materials.push(PtMaterial::default());
                continue;
            }
            let name = kreate_shader::tracer_name(compiled);
            let shape = shapes
                .iter()
                .position(|s| s.name == name)
                .unwrap_or_else(|| {
                    shapes.push(PtShape {
                        name,
                        code: kreate_shader::for_tracer(compiled),
                    });
                    shapes.len() - 1
                });
            materials.push(PtMaterial {
                shape: shape as u32,
                values: numbers,
            });
            numbers += compiled.constants.len() as u32;
        }
        TracerMaterials {
            surfaces: self.surfaces(doc, &once),
            values: self.values(doc, &once),
            pictures: once.pictures,
            declarations: kreate_shader::tracer_declarations(),
            shapes,
            materials,
        }
    }

    /// The pictures of the materials something is made of, each once.
    fn once(&self, doc: &Document) -> Once {
        let mut pictures: Vec<Arc<Picture>> = Vec::new();
        let mut known: HashMap<u64, usize> = HashMap::new();
        let which = self
            .pictures
            .iter()
            .zip(self.worn(doc))
            .map(|(own, worn)| {
                own.iter()
                    .filter(|_| *worn)
                    .map(|p| {
                        *known.entry(p.serial()).or_insert_with(|| {
                            pictures.push(p.clone());
                            pictures.len() - 1
                        })
                    })
                    .collect()
            })
            .collect();
        Once { pictures, which }
    }

    /// Each compiled material as a surface of the tracer's: what it needs
    /// before it shades — the glow, which it aims at, and the glass, which it
    /// chooses by — and which layers the material has, for a shader without
    /// those that none has.
    fn surfaces(&self, doc: &Document, once: &Once) -> Vec<PtSurface> {
        let mut surfaces = vec![
            PtSurface {
                base_color: [0.8, 0.8, 0.8],
                metallic: 0.0,
                roughness: 0.5,
                ..Default::default()
            };
            self.compiled.len()
        ];
        let worn = self.worn(doc);
        for (id, index) in &self.index {
            let index = *index as usize;
            let (Some(m), true) = (doc.material(*id), worn[index]) else {
                continue;
            };
            surfaces[index] = PtSurface {
                base_color: [m.base_color.r, m.base_color.g, m.base_color.b],
                metallic: m.metallic,
                emission: graph_emission(m),
                ior: graph_ior(m),
                thin: m.thin,
                // A material glows both ways, as the rasterised view
                // draws it; only a light's panel is one-sided.
                panel: None,
                translucent: graph_translucent(m),
                shadow_catcher: m.layers.shadow_catcher > 0.5,
                dispersion: m.layers.dispersion,
                dispersion_abbe: m.layers.dispersion_abbe,
                ..Default::default()
            };
        }
        let made = surfaces.iter_mut().zip(&self.compiled).enumerate();
        for (index, (surface, compiled)) in made.filter(|(index, _)| worn[*index]) {
            let has = compiled.layers();
            surface.material = Some(index as u32);
            surface.roughness = compiled.roughness();
            // As the viewport reads it, a wire's as well as the material's own.
            surface.transmission = compiled.transmission();
            surface.may_cut = compiled.may_cut();
            surface.uses = Uses::NONE
                .with(Uses::GLASS, compiled.transmissive())
                .with(Uses::COAT, has.coat)
                .with(Uses::SHEEN, has.sheen)
                .with(Uses::ANISOTROPY, has.anisotropy)
                .with(Uses::IRIDESCENCE, has.iridescence)
                .with(Uses::SUBSURFACE, has.subsurface)
                .with(Uses::BEVEL, has.bevel);
        }
        // A cut-out's picture, for the tracer to test each ray against.
        for (id, index) in &self.index {
            let index = *index as usize;
            let cut = doc.material(*id).filter(|_| worn[index]);
            let Some((clip, image)) = cut.and_then(cut_by_picture) else {
                continue;
            };
            let place = self.compiled[index]
                .images
                .iter()
                .zip(&self.pictures[index])
                .position(|(i, p)| *i == image && p.kind() == TextureKind::Color);
            if let Some(place) = place {
                surfaces[index].alpha_clip = clip;
                surfaces[index].base_color_image = Some(once.which[index][place]);
            }
        }
        surfaces
    }

    /// The constants of every material something is made of, one after
    /// another, and in them where the tracer finds each picture among those
    /// it is handed.
    fn values(&self, doc: &Document, once: &Once) -> Vec<[f32; 4]> {
        let places = kreate_render::pathtrace::places_of(&once.pictures);
        let mut values = Vec::new();
        let made = self.compiled.iter().zip(&once.which).zip(self.worn(doc));
        for ((compiled, which), _) in made.filter(|(_, worn)| **worn) {
            let first = values.len();
            values.extend(&compiled.constants);
            for (slot, picture) in compiled.image_slots.iter().zip(which) {
                if let Some(place) = values.get_mut(first + slot) {
                    *place = places[*picture];
                }
            }
        }
        values
    }

    /// One compiled material per mesh slot, in slot order.
    ///
    /// **The mapping the renderer's per-slot draws need.** A face names a
    /// slot, a slot names a material, and the viewport speaks in compiled
    /// indices — this is that chain resolved once per object per frame, which
    /// is where it is cheap: it changes when the document does, not when the
    /// camera moves.
    ///
    /// Through `material_id_at`, so the object's override of a slot wins over
    /// the mesh's own the same way it does everywhere else. A slot with
    /// nothing in it resolves to the default grey at zero rather than to
    /// nothing: an unassigned face is not an error, and a hole in the model
    /// reads as broken geometry when what is missing is an assignment.
    pub fn slots_of(&self, doc: &Document, object: kreate_scene::ObjectId) -> Vec<u32> {
        let Some(&kreate_scene::document::ObjectData::Mesh(_)) =
            doc.object(object).map(|o| &o.data)
        else {
            return Vec::new();
        };
        // The particle instances' slots too, past the object's own.
        (0..doc.drawn_slot_count(object))
            .map(|slot| {
                doc.material_id_at(object, slot)
                    .and_then(|id| self.index.get(&id).copied())
                    .unwrap_or(0)
            })
            .collect()
    }

    /// Where an object's mesh changes material, as the path tracer takes it:
    /// each run of triangles sharing a slot, from its first index on, with
    /// the compiled material that slot resolves to — the same resolution
    /// [`Materials::slots_of`] gives the viewport's draws.
    pub fn runs_of(
        &self,
        doc: &Document,
        object: kreate_scene::ObjectId,
        submeshes: &[kreate_render::mesh_gpu::Submesh],
    ) -> Vec<(u32, u32)> {
        let slots = self.slots_of(doc, object);
        let whole = self.index_of(doc, object);
        submeshes
            .iter()
            .map(|run| {
                (
                    run.start,
                    slots.get(run.slot as usize).copied().unwrap_or(whole),
                )
            })
            .collect()
    }

    /// Whether these compiled to the same code as `other` and read the same
    /// pictures.
    ///
    /// The whole list, because a material inserted in the middle moves every
    /// index after it — and an index that moved without the viewport being told
    /// is an object wearing somebody else's material.
    pub fn same_code_as(&self, other: &Materials) -> bool {
        self.compiled.len() == other.compiled.len()
            && self
                .compiled
                .iter()
                .zip(&other.compiled)
                .all(|(a, b)| a.wgsl == b.wgsl)
            && self.pictures == other.pictures
    }

    /// Hands the materials to `viewports` as their rasterised passes draw
    /// them: code, numbers and pictures, and what stands in for each until its
    /// own code is there ([`Viewport::build_aside`]).
    pub fn hand_to(
        &self,
        viewports: &mut [&mut Viewport],
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        let plain: Vec<_> = self
            .compiled
            .iter()
            .zip(&self.pictures)
            .map(|(c, pictures)| stand_in(c, pictures))
            .collect();
        let sources: Vec<MaterialSource<'_>> = self
            .compiled
            .iter()
            .zip(&self.pictures)
            .zip(&plain)
            .map(|((c, pictures), plain)| MaterialSource {
                wgsl: &c.wgsl,
                constants: &c.constants,
                pictures,
                meanwhile: Some(Plain {
                    wgsl: &plain.wgsl,
                    constants: &plain.constants,
                }),
            })
            .collect();
        for v in viewports {
            self.tell_kinds(v);
            v.set_materials(device, queue, &sources);
        }
    }

    /// Hands over only the numbers, to `viewports` that have the same code
    /// already: see [`Materials::same_code_as`].
    pub fn refresh(&self, viewports: &mut [&mut Viewport], queue: &wgpu::Queue) {
        for v in viewports {
            self.tell_kinds(v);
            for (i, c) in self.compiled.iter().enumerate() {
                v.set_material_constants(queue, i, &c.constants);
            }
        }
    }

    /// Tells a viewport what decides how each material is drawn: how much
    /// light it lets through, and whether parts of it may be left out.
    fn tell_kinds(&self, viewport: &mut Viewport) {
        let through: Vec<f32> = self.compiled.iter().map(|c| c.transmission()).collect();
        let cut: Vec<bool> = self.compiled.iter().map(|c| c.may_cut()).collect();
        viewport.set_transmissive(&through);
        viewport.set_cut_outs(&cut);
    }

    /// Fingerprint of everything [`Materials::for_tracer`] would hand the path
    /// tracer.
    pub fn tracer_key(&self, doc: &Document) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.worn(doc).hash(&mut h);
        for s in self.surfaces(doc, &self.once(doc)) {
            for v in s.base_color.iter().chain(&s.emission) {
                v.to_bits().hash(&mut h);
            }
            for v in [
                s.metallic,
                s.roughness,
                s.transmission,
                s.ior,
                s.alpha_clip,
                s.dispersion,
                s.dispersion_abbe,
            ] {
                v.to_bits().hash(&mut h);
            }
            (s.translucent, s.shadow_catcher, s.base_color_image, s.uses).hash(&mut h);
            (s.thin, s.may_cut).hash(&mut h);
        }
        for (compiled, pictures) in self.made_of(doc) {
            compiled.wgsl.hash(&mut h);
            for v in compiled.constants.iter().flatten() {
                v.to_bits().hash(&mut h);
            }
            compiled.image_slots.hash(&mut h);
            for picture in pictures {
                picture.serial().hash(&mut h);
            }
        }
        h.finish()
    }

    /// Fingerprint of the structural parts of [`Materials::for_tracer`] — shader
    /// WGSL, image slots and pictures, alpha-clip image presence, and emitter glow —
    /// excluding scalar surface/node constants that [`Materials::for_tracer_values`]
    /// can rewrite in place.
    pub fn tracer_structure_key(&self, doc: &Document) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let worn = self.worn(doc);
        worn.hash(&mut h);
        let mut ids: Vec<_> = self.index.iter().collect();
        ids.retain(|(_, index)| worn[**index as usize]);
        ids.sort_by_key(|(_, index)| **index);
        for (id, index) in ids {
            index.hash(&mut h);
            if let Some(m) = doc.material(*id) {
                for v in graph_emission(m) {
                    v.to_bits().hash(&mut h);
                }
                cut_by_picture(m).is_some().hash(&mut h);
            }
        }
        for (compiled, pictures) in self.made_of(doc) {
            compiled.wgsl.hash(&mut h);
            compiled.constants.len().hash(&mut h);
            compiled.image_slots.hash(&mut h);
            for picture in pictures {
                picture.serial().hash(&mut h);
            }
        }
        h.finish()
    }

    /// The materials something is made of, with their pictures.
    fn made_of(
        &self,
        doc: &Document,
    ) -> impl Iterator<Item = (&kreate_shader::Compiled, &Vec<Arc<Picture>>)> {
        let all = self.compiled.iter().zip(&self.pictures);
        let made = all.zip(self.worn(doc)).filter(|(_, worn)| **worn);
        made.map(|(one, _)| one)
    }

    /// Only the numbers [`Materials::for_tracer`] hands over: the surfaces and
    /// the materials' constants, without writing any WGSL.
    pub fn for_tracer_values(&self, doc: &Document) -> (Vec<PtSurface>, Vec<[f32; 4]>) {
        let once = self.once(doc);
        (self.surfaces(doc, &once), self.values(doc, &once))
    }

    /// Material display names indexed by compiled path-tracer surface slot
    /// (`surface_index`), used to build the `CryptoMaterial00` EXR manifest.
    pub fn names_by_index(&self, doc: &Document) -> Vec<String> {
        let mut out = vec![String::new(); self.compiled.len()];
        for (id, &idx) in &self.index {
            if let (Some(m), Some(slot)) = (doc.material(*id), out.get_mut(idx as usize)) {
                *slot = m.name.clone();
            }
        }
        out
    }
}

/// The pictures of a set of materials, each once, and which of them each
/// material's own are, in its order.
struct Once {
    pictures: Vec<Arc<Picture>>,
    which: Vec<Vec<usize>>,
}

/// What [`Materials::for_tracer`] hands the path tracer.
pub struct TracerMaterials {
    /// One per compiled material, each naming its own code.
    pub surfaces: Vec<PtSurface>,
    /// Every picture a material reads, once.
    pub pictures: Vec<Arc<Picture>>,
    pub declarations: String,
    /// The kinds of material things are made of, each once.
    pub shapes: Vec<PtShape>,
    /// Each compiled material: its kind, and where its own numbers begin.
    pub materials: Vec<PtMaterial>,
    /// Every material's constants, one after another.
    pub values: Vec<[f32; 4]>,
}

impl TracerMaterials {
    /// As the tracer takes them, and with them the library's, of which one
    /// or another may be put on next.
    pub fn materials(&self) -> PtMaterials<'_> {
        PtMaterials {
            declarations: &self.declarations,
            shapes: &self.shapes,
            materials: &self.materials,
            values: &self.values,
            trials: Some(library()),
        }
    }
}

/// The kinds of material the library's are, each once: some twenty of them,
/// for a hundred and more materials.
fn library() -> PtTrials<'static> {
    static KINDS: OnceLock<(Vec<PtShape>, Uses)> = OnceLock::new();
    let (shapes, uses) = KINDS.get_or_init(|| {
        let mut doc = Document::new();
        let all = kreate_scene::material_library::LIBRARY.iter();
        let slots = all.map(|m| Some(doc.add_material(m.material(m.id))));
        let slots = slots.collect();
        wear(&mut doc, slots);
        let made = Materials::compile(&doc).for_tracer(&doc);
        (made.shapes, Uses::of(&made.surfaces))
    });
    PtTrials {
        shapes,
        uses: *uses,
    }
}

/// Adds something to `doc` that is made of all of these.
fn wear(doc: &mut Document, slots: Vec<Option<MaterialId>>) {
    use kreate_scene::document::{Object, ObjectData};
    let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    doc.set_mesh_slots(mesh, slots);
    doc.add_object(Object::new("Dressed", ObjectData::Mesh(mesh)));
}

/// The images a compiled material reads, and how.
fn reads(
    compiled: &kreate_shader::Compiled,
) -> impl Iterator<Item = (kreate_scene::document::ImageId, kreate_scene::ColorSpace)> + '_ {
    let spaces = compiled.image_spaces.iter().copied();
    compiled.images.iter().copied().zip(spaces)
}

/// The pictures one compiled material's images resolve to, parallel to
/// [`kreate_shader::Compiled::images`].
///
/// §0's seam: the compiler hands back image *identities*, which belong to the
/// document, and `kreate-render` is given what they resolve to. This is the
/// joining, and it is the whole of what the application does here.
///
/// **Parallel, even when an image is missing**: a material naming an image the
/// document no longer has gets a white one in its place. Dropping it would
/// shift every later image down one, and the material after the gap would
/// be sampling its neighbour's texture.
pub fn pictures_for(doc: &Document, compiled: &kreate_shader::Compiled) -> Vec<Arc<Picture>> {
    reads(compiled)
        .map(|(id, space)| crate::pictures::of(doc, id, space))
        .collect()
}

/// A plain surface that looks about as `compiled` does, which is drawn while
/// a driver still works on that one's code: of its colour, or that its first
/// picture of colours has from afar, and as rough as it is.
pub fn stand_in(
    compiled: &kreate_shader::Compiled,
    pictures: &[Arc<Picture>],
) -> kreate_shader::Compiled {
    let colours = pictures.iter().find(|p| p.kind() == TextureKind::Color);
    let [r, g, b] = colours.map_or(compiled.base_color(), |p| {
        let [r, g, b, _] = p.mean();
        [r, g, b].map(|v| kreate_math::srgb_to_linear(f32::from(v) / 255.0))
    });
    // How much of a metal it is may be for a picture of numbers to say, which
    // is not looked at: a wood is not to flash as a mirror meanwhile.
    let numbers = pictures.iter().any(|p| p.kind() == TextureKind::Data);
    let metallic = if numbers { 0.0 } else { compiled.metallic() };
    kreate_shader::compile(&ShaderGraph::standard(
        "Meanwhile",
        kreate_math::SceneRgb::new(r, g, b),
        metallic,
        compiled.roughness(),
    ))
    .expect("a standard surface always compiles")
}

/// One material, compiled as [`Materials::compile`] compiles each: what the
/// material tab's preview draws, as the viewport would.
pub fn compile_material(
    doc: &Document,
    material: &kreate_scene::document::Material,
) -> kreate_shader::Compiled {
    let mut one = compile_one(doc, &material.shading_graph());
    if material.thin {
        one.make_thin();
    }
    one
}

fn compile_one(doc: &Document, graph: &ShaderGraph) -> kreate_shader::Compiled {
    // A graph built from flat fields cannot fail to compile. One somebody
    // edited can — the operators keep its surface, but a file can say
    // anything — and a material that fails draws as the plain grey rather
    // than taking the frame down with an `expect`. Grey and not invisible:
    // a hole in the model reads as broken geometry, and what is broken is a
    // material.
    //
    // Each image's space is the datablock's own declaration, made when it was
    // loaded into the slot that wanted it. An image the document has lost is
    // a colour, and white: see `pictures::of`.
    kreate_shader::compile_with(graph, |id| {
        doc.image(id)
            .map(|image| image.color_space)
            .unwrap_or(kreate_scene::ColorSpace::Srgb)
    })
    .unwrap_or_else(|_| {
        kreate_shader::compile(&ShaderGraph::standard(
            "Default",
            kreate_math::SceneRgb::new(0.8, 0.8, 0.8),
            0.0,
            0.5,
        ))
        .expect("a standard surface always compiles")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::document::{Material, Object, ObjectData};

    fn doc_with_materials(n: usize) -> Document {
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        let mut slots = Vec::new();
        for i in 0..n {
            slots.push(Some(doc.add_material(Material {
                name: format!("M{i}"),
                base_color: kreate_math::SceneRgb::new(i as f32 / 10.0, 0.5, 0.5),
                ..Default::default()
            })));
        }
        doc.set_mesh_slots(mesh, slots);
        doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
        doc
    }

    /// Whichever of the library's materials somebody puts on, a shader for
    /// them all has what the tracer needs for it.
    #[test]
    fn the_librarys_kinds_are_those_of_each_of_its_materials() {
        let all = library();
        for one in kreate_scene::material_library::LIBRARY {
            let mut doc = Document::new();
            let table = doc.add_material(one.material("Table"));
            wear(&mut doc, vec![Some(table)]);
            let made = Materials::compile(&doc).for_tracer(&doc);
            for shape in &made.shapes {
                assert!(all.shapes.contains(shape), "{}", one.id);
            }
            assert!(all.uses.contains(Uses::of(&made.surfaces)), "{}", one.id);
        }
        // Far fewer than there are materials, which is what makes one shader
        // for them all worth the building.
        assert!(all.shapes.len() < 24, "{} kinds", all.shapes.len());
        assert!(!all.uses.contains(Uses::SMOKE), "nor more than they need");
    }

    #[test]
    fn an_object_with_no_material_takes_the_one_at_zero() {
        // A fresh cube has no material and must still be shaded. The index it
        // gets has to be a real one, or the draw is skipped and the object
        // vanishes.
        let mut doc = Document::new();
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        let cube = doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
        let materials = Materials::compile(&doc);
        assert_eq!(materials.index_of(&doc, cube), 0);
        assert_eq!(materials.compiled.len(), 1, "only the default");
    }

    #[test]
    fn every_material_gets_its_own_numbers_and_they_share_one_shader() {
        // The property the pipeline cache is built on, checked where the
        // document meets it: ten materials, ten sets of constants, one piece of
        // code. If the code differed, a scene of tinted plastics would compile
        // a shader apiece.
        let doc = doc_with_materials(10);
        let materials = Materials::compile(&doc);
        assert_eq!(materials.compiled.len(), 11, "ten and the default");
        let first = &materials.compiled[0].wgsl;
        assert!(materials.compiled.iter().all(|c| &c.wgsl == first));
        // And the numbers really do differ, or the claim above is about
        // nothing.
        assert_ne!(
            materials.compiled[1].constants,
            materials.compiled[2].constants
        );
    }

    #[test]
    fn an_objects_material_is_the_one_in_its_first_slot() {
        let doc = doc_with_materials(3);
        let (object, _) = doc.objects().next().expect("the cube");
        let materials = Materials::compile(&doc);
        let index = materials.index_of(&doc, object);
        assert_ne!(index, 0, "the cube took the default");
        // And it carries that material's colour rather than another's.
        let (_, first) = doc.materials().next().expect("a material");
        let constants = &materials.compiled[index as usize].constants[0];
        assert_eq!(constants[0], first.base_color.r);
    }

    #[test]
    fn changing_a_colour_does_not_change_the_code() {
        // What decides between writing sixteen bytes and rebuilding a scene's
        // textures. If this ever stops holding, dragging a colour slider
        // rebuilds every material's atlas once a frame.
        let mut doc = doc_with_materials(3);
        let before = Materials::compile(&doc);
        let (id, _) = doc.materials().next().expect("a material");
        doc.material_mut(id).expect("it is there").base_color =
            kreate_math::SceneRgb::new(1.0, 0.0, 0.0);
        let after = Materials::compile(&doc);
        assert!(before.same_code_as(&after));
        assert_ne!(before.compiled[1].constants, after.compiled[1].constants);
    }

    #[test]
    fn adding_a_material_does_change_the_list() {
        // The other half: a material added in the middle moves every index
        // after it, and an index that moved without the viewport being told is
        // an object wearing somebody else's material.
        let doc = doc_with_materials(3);
        let before = Materials::compile(&doc);
        let doc = doc_with_materials(4);
        let after = Materials::compile(&doc);
        assert!(!before.same_code_as(&after));
    }
}

#[cfg(test)]
mod texture_tests {
    use super::*;
    use kreate_scene::document::Material;
    use kreate_scene::{ColorSpace, Image, PixelFormat};

    fn image(name: &str, value: u8, space: ColorSpace) -> Image {
        let mut image = Image::new(name, 200, 150, PixelFormat::Rgba8);
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            image
                .tile_mut(x, y)
                .expect("a tile")
                .bytes_mut()
                .fill(value);
        }
        image.color_space = space;
        image
    }

    /// Three materials: two that share a colour picture, one of them with a
    /// picture of numbers besides, and one with a colour picture of its own.
    fn dressed() -> Document {
        let mut doc = Document::new();
        let shared = doc.add_image(image("Shared", 200, ColorSpace::Srgb));
        let packed = doc.add_image(image("Packed", 90, ColorSpace::Raw));
        let own = doc.add_image(image("Own", 30, ColorSpace::Srgb));
        let slots =
            [(shared, None), (shared, Some(packed)), (own, None)].map(|(colour, numbers)| {
                Some(doc.add_material(Material {
                    base_color_image: Some(colour),
                    metallic_roughness_image: numbers,
                    metallic: 1.0,
                    roughness: 0.3,
                    ..Default::default()
                }))
            });
        wear(&mut doc, slots.to_vec());
        doc
    }

    /// A material that was tried on and taken off again stays in the
    /// document, and is nothing to the tracer until something is made of it:
    /// no code, no pictures, and no glass for every ray to allow for.
    #[test]
    fn a_material_nothing_is_made_of_is_none_to_the_tracer() {
        let mut doc = dressed();
        let before = Materials::compile(&doc);
        let (code, key) = (before.for_tracer(&doc), before.tracer_structure_key(&doc));
        let seen = doc.add_image(image("Seen", 120, ColorSpace::Srgb));
        let glass = doc.add_material(Material {
            base_color_image: Some(seen),
            transmission: 1.0,
            roughness: 0.0,
            graph: kreate_scene::material_library::find("glass_frosted")
                .and_then(|m| m.material("Glass").graph),
            ..Default::default()
        });
        let there = Materials::compile(&doc);
        let handed = there.for_tracer(&doc);
        assert_eq!(handed.surfaces.len(), code.surfaces.len() + 1);
        assert_eq!(handed.shapes, code.shapes);
        assert_eq!(handed.values, code.values);
        assert_eq!(handed.pictures.len(), code.pictures.len());
        assert_eq!(Uses::of(&handed.surfaces), Uses::of(&code.surfaces));
        // Whatever is done to it, the picture goes on.
        let key_there = there.tracer_key(&doc);
        doc.material_mut(glass).expect("it is there").roughness = 0.4;
        doc.material_mut(glass).expect("it is there").graph = None;
        assert_eq!(Materials::compile(&doc).tracer_key(&doc), key_there);

        wear(&mut doc, vec![Some(glass)]);
        let worn = Materials::compile(&doc);
        assert_ne!(worn.tracer_structure_key(&doc), key);
        let handed = worn.for_tracer(&doc);
        assert!(Uses::of(&handed.surfaces).contains(Uses::GLASS));
        assert_eq!(handed.pictures.len(), code.pictures.len() + 1);
        assert_eq!(worn.for_tracer_values(&doc).1, handed.values);
    }

    #[test]
    fn materials_that_share_an_image_share_its_picture() {
        let doc = dressed();
        let materials = Materials::compile(&doc);
        assert!(materials.pictures[0].is_empty(), "the default has none");
        let serials: Vec<Vec<u64>> = materials
            .pictures
            .iter()
            .map(|own| own.iter().map(|p| p.serial()).collect())
            .collect();
        assert_eq!(serials[1].len(), 1);
        assert_eq!(serials[2].len(), 2);
        assert!(serials[2].contains(&serials[1][0]), "{serials:?}");
        assert!(!serials[2].contains(&serials[3][0]), "{serials:?}");
        // Compiled again they are the same ones, and nothing goes over.
        let again = Materials::compile(&doc);
        assert!(again.same_code_as(&materials));
        assert_eq!(again.tracer_key(&doc), materials.tracer_key(&doc));
    }

    /// The tracer is handed each picture once, and finds in every material's
    /// constants which of them its own are.
    #[test]
    fn the_tracer_is_handed_each_picture_once() {
        let doc = dressed();
        let materials = Materials::compile(&doc);
        let handed = materials.for_tracer(&doc);
        assert_eq!(handed.pictures.len(), 3);
        for (index, compiled) in materials.compiled.iter().enumerate() {
            let first = handed.materials[index].values as usize;
            for (k, slot) in compiled.image_slots.iter().enumerate() {
                let number = handed.values[first + slot][0] as usize;
                assert_eq!(
                    handed.pictures[number].serial(),
                    materials.pictures[index][k].serial(),
                    "picture {k} of material {index}"
                );
            }
        }
        assert_eq!(materials.for_tracer_values(&doc).1, handed.values);
    }

    /// A stroke changes what is handed over, and an undone one changes it
    /// back; a repaint after that is told from the first, though the image has
    /// then been written to as often.
    #[test]
    fn a_painted_image_is_handed_over_again() {
        let mut doc = dressed();
        let first = Materials::compile(&doc);
        let id = first.compiled[1].images[0];
        let paint = |doc: &mut Document, value: u8| {
            let image = doc.image_mut(id).expect("it is there");
            image.tile_mut(1, 1).expect("a tile").bytes_mut()[0] = value;
        };
        let before = doc.clone();
        paint(&mut doc, 1);
        let painted = Materials::compile(&doc);
        assert!(!painted.same_code_as(&first));
        assert_ne!(painted.tracer_key(&doc), first.tracer_key(&before));
        assert_ne!(
            painted.tracer_structure_key(&doc),
            first.tracer_structure_key(&before)
        );
        let mut doc = before.clone();
        assert!(Materials::compile(&doc).same_code_as(&first));
        paint(&mut doc, 2);
        let other = Materials::compile(&doc);
        assert!(!other.same_code_as(&painted) && !other.same_code_as(&first));
    }

    /// A leaf cut out of its card by a picture is so to the tracer's rays too,
    /// its shadow's among them, whether the material is its fields or a graph
    /// that says the same; a graph that cuts by more than that is left to its
    /// own code.
    #[test]
    fn a_cut_out_is_one_to_the_tracers_rays() {
        use kreate_scene::shader::{NodeKind, Projection, ShaderGraph};
        let mut doc = dressed();
        let ids: Vec<_> = doc.materials().map(|(id, _)| id).collect();
        // The second, which reads a picture of numbers besides.
        let leaf = ids[1];
        let index = |m: &Materials| m.index[&leaf] as usize;
        let asked = |doc: &Document| {
            let materials = Materials::compile(doc);
            let handed = materials.for_tracer(doc);
            let surface = handed.surfaces[index(&materials)];
            let picture = surface
                .base_color_image
                .map(|k| handed.pictures[k].serial());
            (
                surface.alpha_clip,
                picture,
                surface.may_cut,
                materials.tracer_structure_key(doc),
            )
        };
        // Held all along, as one that is shown is: a picture nobody holds is
        // made anew for whoever asks next, with a number of its own.
        let colour = doc.material(leaf).and_then(|m| m.base_color_image);
        let colour = crate::pictures::of(&doc, colour.unwrap(), ColorSpace::Srgb);
        let whole = asked(&doc);
        assert_eq!((whole.0, whole.1, whole.2), (0.0, None, false));

        let m = doc.material_mut(leaf).expect("it is there");
        m.alpha_clip = Some(0.5);
        m.alpha = 0.8;
        let flat = asked(&doc);
        assert_eq!(flat.0, 0.5 / 0.8, "the picture's own part of it");
        assert_eq!((flat.1, flat.2), (Some(colour.serial()), true));
        assert_ne!(flat.3, whole.3, "shapes that light may pass");

        let m = doc.material_mut(leaf).expect("it is there");
        m.graph = Some(ShaderGraph::for_material(m));
        // As a graph has it, whatever the fields still say.
        m.alpha_clip = None;
        let graph = asked(&doc);
        assert_eq!((graph.0, graph.1, graph.2), (flat.0, flat.1, true));

        let m = doc.material_mut(leaf).expect("it is there");
        for node in &mut m.graph.as_mut().expect("it has one").nodes {
            if let NodeKind::Image { projection, .. } = &mut node.kind {
                *projection = Projection::Box;
            }
        }
        let by_its_own = asked(&doc);
        assert_eq!((by_its_own.0, by_its_own.1), (0.0, None));
        assert!(by_its_own.2, "its code still cuts");
    }

    /// What is drawn until a material's own code is there has its colour from
    /// afar, and is no mirror where a picture would say that it is none.
    #[test]
    fn a_stand_in_is_of_the_materials_colour() {
        let doc = dressed();
        let materials = Materials::compile(&doc);
        let of = |i: usize| stand_in(&materials.compiled[i], &materials.pictures[i]);
        let light = kreate_math::srgb_to_linear(200.0 / 255.0);
        for i in [1, 2] {
            for channel in of(i).base_color() {
                assert!((channel - light).abs() < 0.01, "{channel} for {light}");
            }
            assert_eq!(of(i).roughness(), 0.3);
            assert!(of(i).images.is_empty());
        }
        assert_eq!((of(1).metallic(), of(2).metallic()), (1.0, 0.0));
        // One without a picture is its own colour, and all are one shader.
        assert_eq!(of(0).base_color(), [0.8; 3]);
        assert_eq!(of(0).wgsl, of(2).wgsl);
    }

    /// An image the document has lost is still one to the code that reads it.
    #[test]
    fn a_lost_image_leaves_its_place() {
        let doc = dressed();
        let materials = Materials::compile(&doc);
        let pictures = pictures_for(&Document::new(), &materials.compiled[2]);
        assert_eq!(pictures.len(), 2);
        assert!(pictures.iter().all(|p| p.pixels() == [255; 4]));
    }
}

/// The light a material emits: its graph's surface when it has one, which is
/// what the rasterised view draws, and its own fields otherwise.
fn graph_emission(m: &kreate_scene::Material) -> [f32; 3] {
    let e = m
        .graph
        .as_ref()
        .and_then(|g| g.output().map(|o| &g.nodes[o].kind))
        .and_then(|k| match k {
            kreate_scene::shader::NodeKind::Surface { emission, .. } => Some(*emission),
            _ => None,
        })
        .unwrap_or_else(|| m.emitted());
    [e.r, e.g, e.b]
}

/// How a material bends what it lets through, from where the rasterised view
/// takes it: its graph's surface, or its own field.
fn graph_ior(m: &kreate_scene::Material) -> f32 {
    m.graph
        .as_ref()
        .and_then(|g| g.output().map(|o| &g.nodes[o].kind))
        .and_then(|k| match k {
            kreate_scene::shader::NodeKind::Surface { ior, .. } => Some(*ior),
            _ => None,
        })
        .unwrap_or(m.ior)
}

/// The picture whose alpha alone cuts a material out, and the alpha under
/// which there is nothing: what the tracer can ask of a ray that goes by, a
/// shadow's too, without running the material's code. None where nothing is
/// cut, or by more than a picture laid on by the mesh's own UVs.
fn cut_by_picture(m: &kreate_scene::Material) -> Option<(f32, kreate_scene::document::ImageId)> {
    use kreate_scene::shader::{NodeKind, Projection};
    let (alpha, clip, image) = match &m.graph {
        None => (m.alpha, m.alpha_clip?, m.base_color_image?),
        Some(g) => {
            let output = g.output()?;
            let NodeKind::Surface { alpha, clip, .. } = g.nodes[output].kind else {
                return None;
            };
            let from = g.incoming(output, 5)?;
            let NodeKind::Image {
                image: Some(image),
                projection: Projection::Flat,
                ..
            } = g.nodes[from.from_node].kind
            else {
                return None;
            };
            if from.from_socket != 1 || g.incoming(from.from_node, 0).is_some() {
                return None;
            }
            (alpha, clip, image)
        }
    };
    // The surface's alpha is the picture's times the material's own.
    (clip > 0.0 && alpha >= clip).then_some((clip / alpha, image))
}

/// Whether the material (or its compiled shader graph) may transmit or pass
/// rays through due to alpha < 1 or wired Alpha (socket 5) / Transmission
/// (socket 9) inputs.
fn graph_translucent(m: &kreate_scene::Material) -> bool {
    if m.alpha < 0.999 || m.transmission > 0.0 || m.alpha_clip.is_some() {
        return true;
    }
    let Some(g) = m.graph.as_ref() else {
        return false;
    };
    let Some(out_id) = g.output() else {
        return false;
    };
    if let kreate_scene::shader::NodeKind::Surface {
        alpha,
        clip,
        transmission,
        ..
    } = g.nodes[out_id].kind
    {
        if alpha < 0.999 || clip > 0.0 || transmission > 0.0 {
            return true;
        }
    }
    g.links
        .iter()
        .any(|l| l.to_node == out_id && (l.to_socket == 5 || l.to_socket == 9))
}
