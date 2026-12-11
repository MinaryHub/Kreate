//! Compiling the document's materials for the viewport.
//!
//! The joining §0 leaves to the application. `kreate-render` cannot see a
//! `ShaderGraph` any more than it can see a `Document`, so a material reaches
//! it as text, numbers and pixels — and this is where the document turns into
//! those.
//!
//! # Recompiled every frame, re-uploaded almost never
//!
//! Compiling is string building and costs microseconds; uploading rebuilds a
//! texture atlas and a pipeline. So every frame compiles, and what is compared
//! is the *code*: if it is the same, only the numbers are written, which is
//! sixteen bytes a material. That is what keeps dragging a colour slider from
//! rebuilding a scene's worth of textures, and it works because the compiler
//! keeps constants out of the text on purpose.
//!
//! # Index zero is the material an object has not got
//!
//! A fresh cube has no material and must still be shaded. So the list always
//! starts with a plain grey, and an object with nothing assigned points at it.
//! Not an error and not invisible — the same judgement the renderer used to
//! make with its default `Surface`.

use kreate_scene::document::MaterialId;
use kreate_scene::shader::ShaderGraph;
use kreate_scene::Document;

/// The document's materials, compiled.
pub struct Materials {
    /// Parallel: what each material compiled to.
    pub compiled: Vec<kreate_shader::Compiled>,
    /// Where each of the document's materials landed in `compiled`.
    index: std::collections::HashMap<MaterialId, u32>,
    /// Every image the materials read, with how many times its pixels have
    /// been written: a stroke changes the second, and the atlas goes up
    /// again. See `Image::revision`.
    revisions: Vec<(kreate_scene::document::ImageId, u64)>,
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
        let revisions = compiled
            .iter()
            .flat_map(|c| c.images.iter())
            .map(|id| (*id, doc.image(*id).map_or(0, |i| i.revision())))
            .collect();
        Self {
            compiled,
            index,
            revisions,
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

    /// The materials as the path tracer runs them, by compiled index.
    ///
    /// **The viewport's code, not a second reading of the graph.** Each
    /// surface names its compiled material, and the tracer runs that
    /// material's own function — rewritten by the compiler to read the
    /// tracer's buffers — for its colour, metal, roughness and normal. What
    /// stays flat is what the tracer needs before it shades: the glow, which
    /// it aims at, and the glass, which it chooses by.
    ///
    /// Every material's images go over in its own order, each array counting
    /// its own, which is where the code was told its layers are.
    pub fn for_tracer(&self, doc: &Document) -> TracerMaterials {
        let mut surfaces = vec![
            kreate_render::pathtrace::PtSurface {
                base_color: [0.8, 0.8, 0.8],
                metallic: 0.0,
                roughness: 0.5,
                ..Default::default()
            };
            self.compiled.len()
        ];
        // In a fixed order, so the same document hands over the same list.
        let mut ids: Vec<_> = self.index.iter().collect();
        ids.sort_by_key(|(_, index)| **index);
        for (id, index) in ids {
            if let (Some(m), Some(slot)) = (doc.material(*id), surfaces.get_mut(*index as usize)) {
                *slot = kreate_render::pathtrace::PtSurface {
                    base_color: [m.base_color.r, m.base_color.g, m.base_color.b],
                    metallic: m.metallic,
                    roughness: m.roughness,
                    emission: graph_emission(m),
                    transmission: graph_glass(m).0,
                    ior: graph_glass(m).1,
                    // A material glows both ways, as the rasterised view
                    // draws it; only a light's panel is one-sided.
                    one_sided: false,
                    alpha_clip: m.alpha_clip.unwrap_or(0.0),
                    translucent: graph_translucent(m),
                    shadow_catcher: m.layers.shadow_catcher > 0.5,
                    dispersion: m.layers.dispersion,
                    dispersion_abbe: m.layers.dispersion_abbe,
                    ..Default::default()
                };
            }
        }
        let mut images: Vec<TextureImage> = Vec::new();
        let mut values: Vec<[f32; 4]> = Vec::new();
        let mut code = kreate_shader::tracer_declarations();
        let (mut colour, mut data) = (0u32, 0u32);
        for (index, compiled) in self.compiled.iter().enumerate() {
            code.push_str(&kreate_shader::for_tracer(
                compiled,
                index,
                values.len() as u32,
                colour,
                data,
            ));
            let mut constants = compiled.constants.clone();
            // A whole layer each: the unit square.
            for slot in &compiled.image_slots {
                if let Some(rect) = constants.get_mut(*slot) {
                    *rect = [0.0, 0.0, 1.0, 1.0];
                }
            }
            values.extend(constants);
            // A cut-out's picture, for the tracer to test each ray against:
            // the material's first colour image, which a flat material's
            // graph reaches first and is its base colour.
            if surfaces[index].alpha_clip > 0.0 {
                surfaces[index].base_color_image = compiled
                    .image_spaces
                    .iter()
                    .position(|s| *s == kreate_scene::ColorSpace::Srgb)
                    .map(|k| images.len() + k);
            }
            for image in pixels_for(doc, compiled) {
                match image.kind {
                    kreate_render::material::TextureKind::Color => colour += 1,
                    kreate_render::material::TextureKind::Data => data += 1,
                }
                images.push(image);
            }
            surfaces[index].material = Some(index as u32);
        }
        TracerMaterials {
            surfaces,
            images,
            code,
            count: self.compiled.len() as u32,
            values,
        }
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

    /// Whether these compiled to the same code as `other`.
    ///
    /// The whole list, because a material inserted in the middle moves every
    /// index after it — and an index that moved without the viewport being told
    /// is an object wearing somebody else's material.
    pub fn same_code_as(&self, other: &Materials) -> bool {
        self.revisions == other.revisions
            && self.compiled.len() == other.compiled.len()
            && self
                .compiled
                .iter()
                .zip(&other.compiled)
                .all(|(a, b)| a.wgsl == b.wgsl)
    }

    /// Fingerprint of everything [`Materials::for_tracer`] would hand the path
    /// tracer, computed without untiling any image pixels.
    pub fn tracer_key(&self, doc: &Document) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.compiled.len().hash(&mut h);
        self.revisions.hash(&mut h);
        let mut ids: Vec<_> = self.index.iter().collect();
        ids.sort_by_key(|(_, index)| **index);
        for (id, index) in ids {
            index.hash(&mut h);
            if let Some(m) = doc.material(*id) {
                for v in [
                    m.base_color.r,
                    m.base_color.g,
                    m.base_color.b,
                    m.metallic,
                    m.roughness,
                ] {
                    v.to_bits().hash(&mut h);
                }
                for v in graph_emission(m) {
                    v.to_bits().hash(&mut h);
                }
                let (tr, ior) = graph_glass(m);
                tr.to_bits().hash(&mut h);
                ior.to_bits().hash(&mut h);
                m.alpha_clip.unwrap_or(0.0).to_bits().hash(&mut h);
            }
        }
        for compiled in &self.compiled {
            compiled.wgsl.hash(&mut h);
            for v in compiled.constants.iter().flatten() {
                v.to_bits().hash(&mut h);
            }
            compiled.image_slots.hash(&mut h);
            compiled.image_spaces.hash(&mut h);
            for id in &compiled.images {
                match doc.image(*id) {
                    Some(img) => {
                        (
                            1u8,
                            img.width(),
                            img.height(),
                            img.color_space,
                            img.revision(),
                            img.tile(0, 0).map(|t| t.bytes().as_ptr() as usize),
                        )
                            .hash(&mut h);
                    }
                    None => 0u8.hash(&mut h),
                }
            }
        }
        h.finish()
    }

    /// Fingerprint of the structural parts of [`Materials::for_tracer`] — shader
    /// WGSL, image slots/revisions, alpha-clip image presence, and emitter glow —
    /// excluding scalar surface/node constants that [`Materials::for_tracer_values`]
    /// can rewrite in place.
    pub fn tracer_structure_key(&self, doc: &Document) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.compiled.len().hash(&mut h);
        let mut ids: Vec<_> = self.index.iter().collect();
        ids.sort_by_key(|(_, index)| **index);
        for (id, index) in ids {
            index.hash(&mut h);
            if let Some(m) = doc.material(*id) {
                for v in graph_emission(m) {
                    v.to_bits().hash(&mut h);
                }
                (m.alpha_clip.unwrap_or(0.0) > 0.0).hash(&mut h);
            }
        }
        for compiled in &self.compiled {
            compiled.wgsl.hash(&mut h);
            compiled.constants.len().hash(&mut h);
            compiled.image_slots.hash(&mut h);
            compiled.image_spaces.hash(&mut h);
            for id in &compiled.images {
                match doc.image(*id) {
                    Some(img) => {
                        (
                            1u8,
                            img.width(),
                            img.height(),
                            img.color_space,
                            img.revision(),
                            img.tile(0, 0).map(|t| t.bytes().as_ptr() as usize),
                        )
                            .hash(&mut h);
                    }
                    None => 0u8.hash(&mut h),
                }
            }
        }
        h.finish()
    }

    /// Evaluates only scalar [`PtSurface`] descriptors and compiled material
    /// constant vectors for the path tracer, without untiling any image pixels
    /// or generating WGSL.
    pub fn for_tracer_values(
        &self,
        doc: &Document,
    ) -> (Vec<kreate_render::pathtrace::PtSurface>, Vec<[f32; 4]>) {
        let mut surfaces = vec![
            kreate_render::pathtrace::PtSurface {
                base_color: [0.8, 0.8, 0.8],
                metallic: 0.0,
                roughness: 0.5,
                ..Default::default()
            };
            self.compiled.len()
        ];
        let mut ids: Vec<_> = self.index.iter().collect();
        ids.sort_by_key(|(_, index)| **index);
        for (id, index) in ids {
            if let (Some(m), Some(slot)) = (doc.material(*id), surfaces.get_mut(*index as usize)) {
                *slot = kreate_render::pathtrace::PtSurface {
                    base_color: [m.base_color.r, m.base_color.g, m.base_color.b],
                    metallic: m.metallic,
                    roughness: m.roughness,
                    emission: graph_emission(m),
                    transmission: graph_glass(m).0,
                    ior: graph_glass(m).1,
                    one_sided: false,
                    alpha_clip: m.alpha_clip.unwrap_or(0.0),
                    translucent: graph_translucent(m),
                    shadow_catcher: m.layers.shadow_catcher > 0.5,
                    dispersion: m.layers.dispersion,
                    dispersion_abbe: m.layers.dispersion_abbe,
                    ..Default::default()
                };
            }
        }
        let mut image_count = 0usize;
        let mut values: Vec<[f32; 4]> = Vec::new();
        for (index, compiled) in self.compiled.iter().enumerate() {
            let mut constants = compiled.constants.clone();
            for slot in &compiled.image_slots {
                if let Some(rect) = constants.get_mut(*slot) {
                    *rect = [0.0, 0.0, 1.0, 1.0];
                }
            }
            values.extend(constants);
            if surfaces[index].alpha_clip > 0.0 {
                surfaces[index].base_color_image = compiled
                    .image_spaces
                    .iter()
                    .position(|s| *s == kreate_scene::ColorSpace::Srgb)
                    .map(|k| image_count + k);
            }
            image_count += compiled.images.len();
            surfaces[index].material = Some(index as u32);
        }
        (surfaces, values)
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

/// What [`Materials::for_tracer`] hands the path tracer.
pub struct TracerMaterials {
    /// One per compiled material, each naming its own code.
    pub surfaces: Vec<kreate_render::pathtrace::PtSurface>,
    /// Every material's images, in order.
    pub images: Vec<TextureImage>,
    /// The materials' functions, `material_sample_0` onwards.
    pub code: String,
    pub count: u32,
    /// Every material's constants, one after another.
    pub values: Vec<[f32; 4]>,
}

impl TracerMaterials {
    /// As the tracer takes them.
    pub fn materials(&self) -> kreate_render::pathtrace::PtMaterials<'_> {
        kreate_render::pathtrace::PtMaterials {
            code: &self.code,
            count: self.count,
            values: &self.values,
        }
    }
}

/// The pixels one compiled material's images resolve to, parallel to
/// [`kreate_shader::Compiled::images`].
///
/// §0's seam: the compiler hands back image *identities*, which belong to the
/// document, and `kreate-render` is given what they resolve to. This is the
/// joining, and it is the whole of what the application does here.
///
/// **Parallel, even when an image is missing.** A material naming an image the
/// document no longer has gets one white texel in its place. Dropping it would
/// shift every later image down a layer, and the material after the gap would
/// be sampling its neighbour's texture.
///
/// **Colours encoded, not decoded.** The colour atlas is an sRGB format and the
/// sampler applies the transfer function, so what goes over is the file's own
/// bytes — see `kreate_render::material::SourceImage::pixels` for why decoding
/// here would cost the darks. Data goes over as the numbers it is.
pub fn pixels_for(doc: &Document, compiled: &kreate_shader::Compiled) -> Vec<TextureImage> {
    compiled
        .images
        .iter()
        .zip(&compiled.image_spaces)
        .map(|(id, space)| {
            let kind = kind_of(*space);
            match doc.image(*id) {
                Some(image) => TextureImage {
                    width: image.width(),
                    height: image.height(),
                    kind,
                    pixels: encoded_rgba(image, *space),
                },
                None => TextureImage {
                    width: 1,
                    height: 1,
                    kind,
                    pixels: vec![255; 4],
                },
            }
        })
        .collect()
}

/// Which atlas an image in this space belongs in.
pub fn kind_of(space: kreate_scene::ColorSpace) -> kreate_render::material::TextureKind {
    match space {
        kreate_scene::ColorSpace::Srgb => kreate_render::material::TextureKind::Color,
        kreate_scene::ColorSpace::Raw => kreate_render::material::TextureKind::Data,
    }
}

/// One image's bytes, untiled into a row-major `Rgba8` block.
pub struct TextureImage {
    pub width: u32,
    pub height: u32,
    pub kind: kreate_render::material::TextureKind,
    pub pixels: Vec<u8>,
}

impl TextureImage {
    /// Borrowed as the renderer takes it.
    pub fn source(&self) -> kreate_render::material::SourceImage<'_> {
        kreate_render::material::SourceImage {
            width: self.width,
            height: self.height,
            kind: self.kind,
            pixels: &self.pixels,
        }
    }
}

/// Walks the tiling back out into the rows a texture upload wants.
///
/// The same walk an export does, so it lives beside the image loader: one
/// answer to "what are this image's bytes". A tile that is not resident reads
/// as transparent black — a partly loaded image is a real state (§3.6) and half
/// a texture beats a failure.
pub fn encoded_rgba(image: &kreate_scene::Image, space: kreate_scene::ColorSpace) -> Vec<u8> {
    kreate_io::image_import::rgba8_of(image, space)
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
    // a colour, which is also what the white stand-in `pixels_for` sends is.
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
    use kreate_scene::{Image, PixelFormat};

    /// An image whose every texel says where it is, so a walk that loses the
    /// tiling shows up as a value in the wrong place rather than as a wash.
    fn numbered(width: u32, height: u32) -> Image {
        let mut image = Image::new("N", width, height, PixelFormat::Rgba8);
        let (across, down) = image.tile_counts();
        let tile = kreate_scene::image::TILE;
        for ty in 0..down {
            for tx in 0..across {
                let Some(held) = image.tile_mut(tx, ty) else {
                    continue;
                };
                let bytes = held.bytes_mut();
                for row in 0..tile {
                    for column in 0..tile {
                        let (x, y) = (tx * tile + column, ty * tile + row);
                        let at = (row * tile + column) as usize * 4;
                        bytes[at] = (x % 256) as u8;
                        bytes[at + 1] = (y % 256) as u8;
                        bytes[at + 2] = 7;
                        bytes[at + 3] = 255;
                    }
                }
            }
        }
        image
    }

    fn doc_with_texture(image: Image) -> (Document, kreate_scene::MaterialId) {
        let mut doc = Document::new();
        let id = doc.add_image(image);
        let material = doc.add_material(Material {
            name: "Textured".into(),
            base_color_image: Some(id),
            ..Default::default()
        });
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        doc.set_mesh_slots(mesh, vec![Some(material)]);
        doc.add_object(kreate_scene::document::Object::new(
            "Cube",
            kreate_scene::document::ObjectData::Mesh(mesh),
        ));
        (doc, material)
    }

    #[test]
    fn the_tiling_comes_back_out_as_rows() {
        // A size that is not a multiple of the tile, so the walk has to stop at
        // the image's edge on both axes rather than at the tile's. §7.9 found
        // exactly this: the right edge had a test and the bottom did not.
        let (doc, _) = doc_with_texture(numbered(200, 150));
        let materials = Materials::compile(&doc);
        let sets = pixels_for(&doc, &materials.compiled[1]);
        assert_eq!(sets.len(), 1, "the texture did not reach the upload");
        let image = &sets[0];
        assert_eq!((image.width, image.height), (200, 150));
        assert_eq!(image.pixels.len(), 200 * 150 * 4);
        for (x, y) in [(0u32, 0u32), (199, 0), (0, 149), (199, 149), (130, 130)] {
            let at = (y as usize * 200 + x as usize) * 4;
            assert_eq!(
                &image.pixels[at..at + 4],
                &[(x % 256) as u8, (y % 256) as u8, 7, 255],
                "the texel at {x},{y} came from somewhere else"
            );
        }
    }

    #[test]
    fn eight_bit_pixels_go_over_as_they_were_written() {
        // **Encoded, not decoded.** The atlas is an sRGB format, so a byte of
        // 128 has to arrive as 128 and be turned into light by the sampler.
        // Decoding here would send 55 and the picture would be dark — and every
        // test that compares two halves of a frame would still pass.
        let mut image = Image::new("Grey", 4, 4, PixelFormat::Rgba8);
        image.tile_mut(0, 0).expect("one tile").bytes_mut()[..4]
            .copy_from_slice(&[128, 64, 32, 255]);
        let (doc, _) = doc_with_texture(image);
        let materials = Materials::compile(&doc);
        let sets = pixels_for(&doc, &materials.compiled[1]);
        assert_eq!(&sets[0].pixels[..4], &[128, 64, 32, 255]);
    }

    #[test]
    fn a_material_with_no_texture_asks_for_no_pixels() {
        let mut doc = Document::new();
        doc.add_material(Material::default());
        let materials = Materials::compile(&doc);
        assert!(pixels_for(&doc, &materials.compiled[1]).is_empty());
        // And the default at zero never had one either.
        assert!(pixels_for(&doc, &materials.compiled[0]).is_empty());
    }

    #[test]
    fn a_single_channel_image_arrives_opaque() {
        // A mask replicated across three channels. A zero alpha would make it
        // vanish, which is the failure that looks like the texture not loading.
        let mut image = Image::new("Mask", 4, 4, PixelFormat::R8);
        image.tile_mut(0, 0).expect("one tile").bytes_mut()[0] = 90;
        let (doc, _) = doc_with_texture(image);
        let materials = Materials::compile(&doc);
        let sets = pixels_for(&doc, &materials.compiled[1]);
        assert_eq!(&sets[0].pixels[..4], &[90, 90, 90, 255]);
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

/// How much a material lets through and how it bends, from where the
/// rasterised view takes them: its graph's surface, or its own fields.
fn graph_glass(m: &kreate_scene::Material) -> (f32, f32) {
    m.graph
        .as_ref()
        .and_then(|g| g.output().map(|o| &g.nodes[o].kind))
        .and_then(|k| match k {
            kreate_scene::shader::NodeKind::Surface {
                transmission, ior, ..
            } => Some((*transmission, *ior)),
            _ => None,
        })
        .unwrap_or((m.transmission, m.ior))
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
