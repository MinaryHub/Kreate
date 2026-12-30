//! High-poly to low-poly texture baking operator (`mesh.bake_textures`).
//!
//! Bakes Normal, Ambient Occlusion, Base Color, Metallic-Roughness (ORM),
//! Height, or Curvature maps from selected high-poly source objects onto the
//! active low-poly object's UV layout. When only one object is selected, bakes
//! from the object onto itself (useful for AO and Curvature).

use kreate_mesh::bake::{bake_textures, BakeConfig, BakeImage, BakeKind, BakeMaterial, BakeSource};
use kreate_ops_derive::OpParams;
use kreate_scene::image::ColorSpace;
use kreate_scene::modifier::{EvalCtx, ModifierCache};
use kreate_scene::{DocMut, Document, Material, MaterialMap, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<BakeTextures>();
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct BakeTexturesParams {
    /// Map to bake.
    #[param(variants(
        "normal",
        "ao",
        "base_color",
        "metallic_roughness",
        "height",
        "curvature"
    ))]
    pub kind: u32,
    /// Output resolution (width and height in pixels).
    #[param(min = 64, max = 4096, unit = "count")]
    pub size: u32,
    /// Outward cage offset along the low-poly normal before firing inward rays.
    #[param(min = 0.0001, soft_max = 1.0, unit = "length")]
    pub cage_extrusion: f64,
    /// Maximum ray search distance from the extruded cage.
    #[param(min = 0.001, soft_max = 10.0, unit = "length")]
    pub max_ray_distance: f64,
    /// UV island padding margin in pixels.
    #[param(min = 0, max = 64, unit = "count")]
    pub margin: u32,
    /// Hemisphere samples per texel for Ambient Occlusion.
    #[param(min = 1, max = 128, unit = "count")]
    pub ao_samples: u32,
    /// Occlusion ray reach for Ambient Occlusion.
    #[param(min = 0.01, soft_max = 10.0, unit = "length")]
    pub ao_distance: f64,
    /// Invert green channel for DirectX normal maps (off = OpenGL/glTF +Y).
    pub flip_normal_y: bool,
    /// Assign the baked image to the active object's matching material slot.
    pub assign: bool,
    /// Optional image name; empty uses `<Object>_<Map>`.
    pub name: String,
}

impl Default for BakeTexturesParams {
    fn default() -> Self {
        Self {
            kind: 0,
            size: 1024,
            cage_extrusion: 0.05,
            max_ray_distance: 0.5,
            margin: 16,
            ao_samples: 16,
            ao_distance: 1.0,
            flip_normal_y: false,
            assign: true,
            name: String::new(),
        }
    }
}

/// Bakes high-poly detail (or self-AO/curvature) onto the active mesh's UVs.
pub struct BakeTextures;

impl Operator for BakeTextures {
    type Params = BakeTexturesParams;

    fn id() -> &'static str {
        "mesh.bake_textures"
    }

    fn label() -> &'static str {
        "Bake Textures"
    }

    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection
            .active
            .and_then(|id| doc.object(id))
            .is_some_and(|o| o.mesh().is_some())
    }

    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(target_id) = doc.document().selection.active else {
            return Ok(OpResult::Cancelled);
        };
        let mut cache = ModifierCache::new();
        let eval_ctx = EvalCtx::still();
        let Some(target_mesh) = cache.evaluated(doc.document(), target_id, &eval_ctx) else {
            return Err(OpError::Failed("active object has no mesh".into()));
        };
        if target_mesh
            .attributes()
            .get_f32x2(kreate_mesh::attribute::names::UV)
            .is_none()
        {
            return Err(OpError::Failed(
                "active target mesh has no UV coordinates — unwrap it first".into(),
            ));
        }

        // Other selected meshes act as high-poly sources; if only the target is
        // selected, self-bake (e.g. AO or curvature).
        let mut source_ids: Vec<ObjectId> = doc
            .document()
            .selection
            .objects
            .iter()
            .copied()
            .filter(|&id| {
                id != target_id
                    && doc
                        .document()
                        .object(id)
                        .is_some_and(|o| o.mesh().is_some())
            })
            .collect();
        if source_ids.is_empty() {
            source_ids.push(target_id);
        }

        // Evaluate source meshes and extract any RGBA8 texture bytes needed for
        // BaseColor / MetallicRoughness transfer.
        type BakedTex = (u32, u32, Vec<u8>);
        type SlotData = ([f32; 3], f32, f32, Option<BakedTex>, Option<BakedTex>);
        struct OwnedSource {
            mesh: std::sync::Arc<kreate_mesh::MeshData>,
            world: glam::DAffine3,
            slot_colors: Vec<SlotData>,
        }

        let kind = BakeKind::from_index(params.kind);
        // What of a surface is asked for, by its inputs, and whose comes from
        // nodes that are more than a picture and a number.
        let inputs: &[usize] = match kind {
            BakeKind::BaseColor => &[0],
            BakeKind::MetallicRoughness => &[1, 2],
            _ => &[],
        };
        let mut by_nodes: Vec<String> = Vec::new();
        let mut owned_sources = Vec::with_capacity(source_ids.len());
        for sid in source_ids {
            let Some(mesh) = cache.evaluated(doc.document(), sid, &eval_ctx) else {
                continue;
            };
            let world = doc.document().world_transform(sid);
            let slot_count = doc
                .document()
                .object(sid)
                .and_then(|o| o.mesh())
                .map(|m| doc.document().mesh_slots(m).len())
                .unwrap_or(0)
                .max(1);
            let mut slot_colors = Vec::with_capacity(slot_count);
            for slot in 0..slot_count {
                if let Some(mat) = doc.document().material_at(sid, slot) {
                    // As its nodes have it, where it has some.
                    let kreate_scene::document::Flat {
                        material: mat,
                        beyond,
                    } = mat.flat();
                    if inputs.iter().any(|i| beyond.contains(i)) && !by_nodes.contains(&mat.name) {
                        by_nodes.push(mat.name.clone());
                    }
                    let bc_img = mat.base_color_image.and_then(|id| {
                        let img = doc.document().image(id)?;
                        Some((
                            img.width(),
                            img.height(),
                            kreate_io::image_import::rgba8_of(img, ColorSpace::Srgb),
                        ))
                    });
                    let mr_img = mat.metallic_roughness_image.and_then(|id| {
                        let img = doc.document().image(id)?;
                        Some((
                            img.width(),
                            img.height(),
                            kreate_io::image_import::rgba8_of(img, ColorSpace::Raw),
                        ))
                    });
                    slot_colors.push((
                        [mat.base_color.r, mat.base_color.g, mat.base_color.b],
                        mat.metallic,
                        mat.roughness,
                        bc_img,
                        mr_img,
                    ));
                } else {
                    slot_colors.push(([0.8, 0.8, 0.8], 0.0, 0.5, None, None));
                }
            }
            owned_sources.push(OwnedSource {
                mesh,
                world,
                slot_colors,
            });
        }

        let sources: Vec<BakeSource<'_>> = owned_sources
            .iter()
            .map(|s| BakeSource {
                mesh: &s.mesh,
                world: s.world,
                materials: s
                    .slot_colors
                    .iter()
                    .map(|(bc, m, r, bc_img, mr_img)| BakeMaterial {
                        base_color: *bc,
                        metallic: *m,
                        roughness: *r,
                        base_color_image: bc_img.as_ref().map(|(w, h, px)| BakeImage {
                            width: *w,
                            height: *h,
                            rgba8: px.as_slice(),
                        }),
                        metallic_roughness_image: mr_img.as_ref().map(|(w, h, px)| BakeImage {
                            width: *w,
                            height: *h,
                            rgba8: px.as_slice(),
                        }),
                    })
                    .collect(),
            })
            .collect();

        let size = params.size.clamp(64, 4096);
        let config = BakeConfig {
            width: size,
            height: size,
            kind,
            cage_extrusion: params.cage_extrusion.max(1e-4) as f32,
            max_ray_distance: params.max_ray_distance.max(1e-3) as f32,
            margin: params.margin.min(64),
            ao_samples: params.ao_samples.clamp(1, 128),
            ao_distance: params.ao_distance.max(1e-3) as f32,
            flip_normal_y: params.flip_normal_y,
            ..BakeConfig::default()
        };

        let target_world = doc.document().world_transform(target_id);
        let baked = bake_textures(&target_mesh, target_world, &sources, &config)
            .ok_or_else(|| OpError::Failed("baking produced no output".into()))?;

        let target_name = doc
            .document()
            .object(target_id)
            .map(|o| o.name.clone())
            .unwrap_or_else(|| "Mesh".into());
        let image_name = if params.name.trim().is_empty() {
            format!("{target_name}_{}", kind.suffix())
        } else {
            params.name.trim().to_string()
        };

        // Only a colour is along sRGB's curve: a direction or a roughness read
        // as one leans the surface over and dulls it.
        let space = match kind.is_srgb() {
            true => ColorSpace::Srgb,
            false => ColorSpace::Raw,
        };
        let (width, height) = (baked.width, baked.height);
        let image = kreate_io::image_import::image_from_rgba8(
            &image_name,
            width,
            height,
            &baked.rgba8,
            space,
        )
        .map_err(|e| OpError::Failed(e.to_string()))?;
        if !by_nodes.is_empty() {
            crate::report::say(format!(
                "a bake reads plain colours, numbers and pictures, not patterns made by nodes: \
                 {} went in with the plain ones",
                by_nodes.join(", ")
            ));
        }
        let d = doc.document_mut();
        let img_id = d.add_image(image);

        if params.assign {
            if let Some(map_slot) = match kind {
                BakeKind::TangentNormal => Some(MaterialMap::Normal),
                BakeKind::AmbientOcclusion => Some(MaterialMap::Occlusion),
                BakeKind::BaseColor => Some(MaterialMap::BaseColor),
                BakeKind::MetallicRoughness => Some(MaterialMap::MetallicRoughness),
                BakeKind::Height | BakeKind::Curvature => None,
            } {
                if let Some(mesh_id) = d.object(target_id).and_then(|o| o.mesh()) {
                    // The one it shows, as that is the one the picture is of.
                    let mat_id = match d.material_id_at(target_id, 0) {
                        Some(id) => id,
                        None => {
                            let m = d.add_material(Material {
                                name: format!("{target_name} Material"),
                                ..Material::default()
                            });
                            d.set_mesh_slot(mesh_id, 0, Some(m));
                            m
                        }
                    };
                    super::object::picture_on(d, mat_id, map_slot, Some(img_id), None, true);
                }
            }
        }

        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_mesh::primitives;

    #[test]
    fn bake_textures_operator_creates_and_assigns_normal_map() {
        let mut doc = Document::new();
        let high = doc.add_mesh_object("High", primitives::uv_sphere(1.05, 20, 14));
        let low = doc.add_mesh_object("Low", primitives::cube(2.0));
        doc.selection.clear();
        doc.selection.add(high);
        doc.selection.add(low);
        doc.selection.active = Some(low);

        let mut edit = DocMut::new(&mut doc);
        let params = BakeTexturesParams {
            kind: 0, // normal
            size: 64,
            cage_extrusion: 0.4,
            max_ray_distance: 2.0,
            margin: 4,
            assign: true,
            ..Default::default()
        };
        BakeTextures::execute(&params, &mut edit, &Context::default()).expect("bakes");
        let mat = doc.material_at(low, 0).expect("material created");
        let img_id = mat.normal_image.expect("normal map assigned");
        let img = doc.image(img_id).expect("image stored");
        assert_eq!((img.width(), img.height()), (64, 64));
        assert_eq!(img.name, "Low_Normal");
        assert_eq!(img.color_space, ColorSpace::Raw);
    }

    /// What a bake writes goes on the material as it was measured: a normal
    /// map was read along sRGB's curve, which leant every flat surface over
    /// by forty degrees, and the colour was tinted by the one below it.
    #[test]
    fn a_baked_map_shows_as_it_was_measured() {
        use kreate_math::SceneRgb;
        for nodes in [false, true] {
            let mut doc = Document::new();
            let high = doc.add_mesh_object("High", primitives::cube(1.0));
            let low = doc.add_mesh_object("Low", primitives::cube(1.0));
            let mut dress = |object: ObjectId, colour, roughness| {
                let mut made = Material {
                    base_color: colour,
                    roughness,
                    ..Material::default()
                };
                if nodes {
                    made.graph = Some(kreate_scene::shader::ShaderGraph::for_material(&made));
                }
                let made = doc.add_material(made);
                let mesh = doc.object(object).and_then(|o| o.mesh()).expect("a mesh");
                doc.set_mesh_slots(mesh, vec![Some(made)]);
                made
            };
            let (red, grey) = (SceneRgb::new(0.5, 0.0, 0.0), SceneRgb::new(0.2, 0.2, 0.2));
            let _ = dress(high, red, 0.25);
            let worn = dress(low, grey, 0.9);
            doc.selection.clear();
            doc.selection.add(high);
            doc.selection.add(low);
            doc.selection.active = Some(low);
            for (kind, map) in [
                (0, MaterialMap::Normal),
                (2, MaterialMap::BaseColor),
                (3, MaterialMap::MetallicRoughness),
            ] {
                let params = BakeTexturesParams {
                    kind,
                    size: 64,
                    ..Default::default()
                };
                let mut edit = DocMut::new(&mut doc);
                BakeTextures::execute(&params, &mut edit, &Context::default()).expect("bakes");
                let m = doc.material(worn).expect("the material").flat();
                assert_eq!(m.beyond, Vec::<usize>::new());
                let image = doc.image(m.material.map(map).expect("it is on"));
                let image = image.expect("the image");
                assert_eq!(image.color_space, map.color_space(), "{map:?}");
                // The middle of a face: flat, red, a quarter rough.
                let pixels = kreate_io::image_import::rgba8_of(image, image.color_space);
                let has = |wanted: [u8; 3]| {
                    let near = |p: &&[u8]| (0..3).all(|c| p[c].abs_diff(wanted[c]) <= 1);
                    pixels.chunks(4).filter(near).count() > 200
                };
                let wanted = match map {
                    MaterialMap::Normal => [128, 128, 255],
                    MaterialMap::BaseColor => [188, 0, 0],
                    _ => [255, 64, 0],
                };
                assert!(has(wanted), "{map:?} has {wanted:?}, nodes: {nodes}");
            }
            let m = doc.material(worn).expect("the material").flat().material;
            assert_eq!(m.base_color, SceneRgb::new(1.0, 1.0, 1.0));
            assert_eq!((m.roughness, m.metallic), (1.0, 1.0));
        }
    }
}
