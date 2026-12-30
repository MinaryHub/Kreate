//! Vertex groups and weight painting.
//!
//! A group is a point attribute on the active object's mesh, named as
//! [`kreate_scene::skin::weight_layer`] names it: a group per bone is what
//! makes a mesh follow an armature, and a group made here for a bone's name is
//! one the bone picks up.
//!
//! # A stroke is one operator
//!
//! Blender's brush, on the operator model: a stroke is the vertices it passed
//! over, the weight it painted towards and how strongly — replayed, it paints
//! the same vertices the same way. The application runs it as a modal, so the
//! weights change under the brush while it moves and the whole stroke is one
//! step to undo.

use kreate_mesh::attribute::{AttrData, Domain};
use kreate_ops_derive::OpParams;
use kreate_scene::skin::{weight_layer, WEIGHT_PREFIX};
use kreate_scene::{DocMut, Document, MeshId, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddGroup>();
    registry.register::<RemoveGroup>();
    registry.register::<SetActiveGroup>();
    registry.register::<Stroke>();
    registry.register::<Normalize>();
    registry.register::<SetWeights>();
    registry.register::<SmoothWeights>();
    registry.register::<MirrorWeights>();
    registry.register::<TextureStroke>();
    registry.register::<NewTexture>();
    registry.register::<VertexColorStroke>();
    registry.register::<FillVertexColor>();
}

// --- texture painting ------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct TextureStrokeParams {
    /// The image painted, by its identity.
    pub image: String,
    /// The dabs, four numbers each: where in the UV square, and the brush's
    /// radius there, in UV units — and how strongly, zero to one.
    pub dabs: Vec<f64>,
    /// The colour, as the image stores it: an sRGB image's own encoding, so
    /// the swatch picked is the colour that lands.
    pub color: [f64; 3],
    /// Channel mode: 0 = RGBA colour, 1 = Roughness (green), 2 = Metallic
    /// (blue), 3 = Erase (alpha to 0).
    #[param(variants("color", "roughness", "metallic", "erase"))]
    pub channel: u32,
    /// Scalar brush value (0..1) used when painting Roughness or Metallic.
    #[param(min = 0.0, max = 1.0)]
    pub value: f64,
    /// Mirror each brush dab horizontally across U = 0.5.
    pub mirror_u: bool,
    /// Mirror each brush dab vertically across V = 0.5.
    pub mirror_v: bool,
}

impl Default for TextureStrokeParams {
    fn default() -> Self {
        Self {
            image: String::new(),
            dabs: Vec::new(),
            color: [1.0, 1.0, 1.0],
            channel: 0,
            value: 0.5,
            mirror_u: false,
            mirror_v: false,
        }
    }
}

/// Incremental modal stroke cache for [`TextureStroke`].
///
/// During an interactive texture paint stroke, `history.update_modal` rolls back
/// the pre-stroke image tiles and replays `TextureStroke::execute` with the
/// growing `dabs` list. Without caching, a 100-dab stroke re-rasterizes all
/// 100 dabs on every pointer move (O(N^2)). This cache remembers the resulting
/// tiles after stamping a prefix of `dabs` (validated against the pre-stroke
/// tile fingerprints so undo/redo or unrelated strokes never reuse stale data),
/// reducing each modal update to stamping only the newly added dab(s).
struct PaintStrokeCache {
    image: String,
    width: u32,
    height: u32,
    color: [f64; 3],
    channel: u32,
    value: f64,
    mirror_u: bool,
    mirror_v: bool,
    dabs: Vec<[f64; 4]>,
    base_fingerprints: std::collections::HashMap<(u32, u32), Option<u64>>,
    result_tiles: std::collections::HashMap<(u32, u32), Vec<u8>>,
}

static PAINT_STROKE_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<PaintStrokeCache>>> =
    std::sync::OnceLock::new();

fn tile_fingerprint(image: &kreate_scene::Image, tx: u32, ty: u32) -> Option<u64> {
    let tile = image.tile(tx, ty)?;
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for chunk in tile.bytes().as_chunks::<8>().0 {
        let word = u64::from_le_bytes(*chunk);
        h ^= word;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(h)
}

fn expand_symmetrical_dabs(raw: &[f64], mirror_u: bool, mirror_v: bool) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    for d in raw
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|d| d.iter().all(|x| x.is_finite()) && d[2] > 0.0)
    {
        out.push(*d);
        if mirror_u {
            out.push([1.0 - d[0], d[1], d[2], d[3]]);
        }
        if mirror_v {
            out.push([d[0], 1.0 - d[1], d[2], d[3]]);
        }
        if mirror_u && mirror_v {
            out.push([1.0 - d[0], 1.0 - d[1], d[2], d[3]]);
        }
    }
    out
}

fn tiles_for_dabs(image: &kreate_scene::Image, dabs: &[[f64; 4]]) -> Vec<(u32, u32)> {
    let (w, h) = (image.width(), image.height());
    let mut tiles: Vec<(u32, u32)> = Vec::new();
    for d in dabs {
        let (cx, cy) = (
            d[0].rem_euclid(1.0) * w as f64,
            d[1].rem_euclid(1.0) * h as f64,
        );
        let r = d[2] * w.max(h) as f64;
        let x0 = (cx - r).floor().max(0.0) as u32;
        let y0 = (cy - r).floor().max(0.0) as u32;
        let x1 = ((cx + r).ceil() as u32).min(w);
        let y1 = ((cy + r).ceil() as u32).min(h);
        for t in image.tiles_covering(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)) {
            if !tiles.contains(&t) {
                tiles.push(t);
            }
        }
    }
    tiles
}

fn stamp_dabs_on_image(
    img: &mut kreate_scene::Image,
    dabs: &[[f64; 4]],
    target: [f32; 3],
    scalar: f32,
    channel_mode: u32,
) {
    let (w, h) = (img.width(), img.height());
    let tile = kreate_scene::image::TILE;
    for d in dabs {
        let (cx, cy) = (
            d[0].rem_euclid(1.0) * w as f64,
            d[1].rem_euclid(1.0) * h as f64,
        );
        let r = (d[2] * w.max(h) as f64).max(0.5);
        let strength = d[3].clamp(0.0, 1.0);
        let x0 = (cx - r).floor().max(0.0) as u32;
        let y0 = (cy - r).floor().max(0.0) as u32;
        let x1 = ((cx + r).ceil() as u32).min(w);
        let y1 = ((cy + r).ceil() as u32).min(h);
        for y in y0..y1 {
            for x in x0..x1 {
                let dist =
                    ((x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)).sqrt() / r;
                if dist >= 1.0 {
                    continue;
                }
                // Blender's smooth falloff.
                let t = 1.0 - dist;
                let a = (strength * t * t * (3.0 - 2.0 * t)) as f32;
                let Some(px) = img.tile_mut(x / tile, y / tile) else {
                    continue;
                };
                let at = (((y % tile) * tile + (x % tile)) * 4) as usize;
                let bytes = &mut px.bytes_mut()[at..at + 4];
                match channel_mode {
                    // Roughness (glTF green channel)
                    1 => {
                        let old = bytes[1] as f32;
                        bytes[1] = (old + (scalar - old) * a).round().clamp(0.0, 255.0) as u8;
                        bytes[3] = 255;
                    }
                    // Metallic (glTF blue channel)
                    2 => {
                        let old = bytes[2] as f32;
                        bytes[2] = (old + (scalar - old) * a).round().clamp(0.0, 255.0) as u8;
                        bytes[3] = 255;
                    }
                    // Erase (reduce alpha toward 0)
                    3 => {
                        let old = bytes[3] as f32;
                        bytes[3] = (old * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                    }
                    // RGBA colour
                    _ => {
                        for c in 0..3 {
                            let old = bytes[c] as f32;
                            bytes[c] =
                                (old + (target[c] - old) * a).round().clamp(0.0, 255.0) as u8;
                        }
                        let old = bytes[3] as f32;
                        bytes[3] = (old + (255.0 - old) * a).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
}

/// A brush stroke on an image, through the UVs: Blender's Texture Paint.
///
/// The stroke is its dabs in UV space — replayed, it paints the same pixels
/// the same way — and undo keeps only the tiles it touched (§3-11). The
/// application runs it as a modal, so the image changes under the brush and
/// the whole stroke is one step to undo.
pub struct TextureStroke;

impl Operator for TextureStroke {
    type Params = TextureStrokeParams;
    fn id() -> &'static str {
        "paint.texture_stroke"
    }
    fn label() -> &'static str {
        "Texture Paint Stroke"
    }
    fn poll(_ctx: &Context, _doc: &Document) -> bool {
        true
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = image_by_uid(doc.document(), &params.image) else {
            return Err(OpError::Failed("no such image".into()));
        };
        let image = doc.document().image(id).expect("found");
        if image.format != kreate_scene::PixelFormat::Rgba8 {
            return Err(OpError::Failed(
                "only eight-bit colour images can be painted".into(),
            ));
        }
        let (w, h) = (image.width(), image.height());
        let dabs = expand_symmetrical_dabs(&params.dabs, params.mirror_u, params.mirror_v);
        if dabs.is_empty() || w == 0 || h == 0 {
            return Ok(OpResult::Cancelled);
        }
        let tiles = tiles_for_dabs(image, &dabs);
        if tiles.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let target = params.color.map(|c| (c.clamp(0.0, 1.0) * 255.0) as f32);
        let scalar = (params.value.clamp(0.0, 1.0) * 255.0) as f32;
        let channel_mode = params.channel;

        let cache_mutex = PAINT_STROKE_CACHE.get_or_init(|| std::sync::Mutex::new(None));
        let mut cache_guard = cache_mutex.lock().unwrap_or_else(|e| e.into_inner());

        let cache_hit = cache_guard.as_ref().is_some_and(|c| {
            c.image == params.image
                && c.width == w
                && c.height == h
                && c.color == params.color
                && c.channel == params.channel
                && c.value == params.value
                && c.mirror_u == params.mirror_u
                && c.mirror_v == params.mirror_v
                && dabs.len() >= c.dabs.len()
                && dabs[..c.dabs.len()] == c.dabs[..]
                && c.base_fingerprints
                    .iter()
                    .all(|(&(tx, ty), &fp)| tile_fingerprint(image, tx, ty) == fp)
        });

        if cache_hit {
            let cache = cache_guard.as_mut().expect("checked cache_hit");
            let new_dabs = &dabs[cache.dabs.len()..];
            let new_tiles = tiles_for_dabs(image, new_dabs);
            for &(tx, ty) in &new_tiles {
                cache
                    .base_fingerprints
                    .entry((tx, ty))
                    .or_insert_with(|| tile_fingerprint(image, tx, ty));
            }
            let cached_tiles = &cache.result_tiles;
            doc.edit_image(id, &tiles, |img| {
                img.source = kreate_scene::image::Source::Painted;
                for (&(tx, ty), bytes) in cached_tiles {
                    if let Some(tile) = img.tile_mut(tx, ty) {
                        tile.bytes_mut().copy_from_slice(bytes);
                    }
                }
                if !new_dabs.is_empty() {
                    stamp_dabs_on_image(img, new_dabs, target, scalar, channel_mode);
                }
            });
            if !new_dabs.is_empty() {
                if let Some(updated) = doc.document().image(id) {
                    for &(tx, ty) in &new_tiles {
                        if let Some(tile) = updated.tile(tx, ty) {
                            cache.result_tiles.insert((tx, ty), tile.bytes().to_vec());
                        }
                    }
                }
                cache.dabs = dabs;
            }
        } else {
            let mut base_fingerprints = std::collections::HashMap::with_capacity(tiles.len());
            for &(tx, ty) in &tiles {
                base_fingerprints.insert((tx, ty), tile_fingerprint(image, tx, ty));
            }
            doc.edit_image(id, &tiles, |img| {
                img.source = kreate_scene::image::Source::Painted;
                stamp_dabs_on_image(img, &dabs, target, scalar, channel_mode);
            });
            let mut result_tiles = std::collections::HashMap::with_capacity(tiles.len());
            if let Some(updated) = doc.document().image(id) {
                for &(tx, ty) in &tiles {
                    if let Some(tile) = updated.tile(tx, ty) {
                        result_tiles.insert((tx, ty), tile.bytes().to_vec());
                    }
                }
            }
            *cache_guard = Some(PaintStrokeCache {
                image: params.image.clone(),
                width: w,
                height: h,
                color: params.color,
                channel: params.channel,
                value: params.value,
                mirror_u: params.mirror_u,
                mirror_v: params.mirror_v,
                dabs,
                base_fingerprints,
                result_tiles,
            });
        }
        Ok(OpResult::Finished)
    }
}

/// An image by the identity a parameter names it with.
fn image_by_uid(doc: &Document, uid: &str) -> Option<kreate_scene::document::ImageId> {
    let raw: u64 = uid.trim().parse().ok()?;
    doc.images()
        .find(|(id, _)| doc.image_uid(*id).is_some_and(|u| u.raw() == raw))
        .map(|(id, _)| id)
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct NewTextureParams {
    #[param(min = 16, max = 8192, unit = "count")]
    pub width: u32,
    #[param(min = 16, max = 8192, unit = "count")]
    pub height: u32,
    /// What it starts as, in its own sRGB encoding (or ORM default for PBR map).
    pub color: [f64; 3],
    /// Material slot index on the active mesh (0 = first slot).
    #[param(min = 0, max = 64, unit = "count")]
    pub slot: u32,
    /// Which texture slot to create: 0 = Base Color, 1 = Metallic-Roughness,
    /// 2 = Emission.
    #[param(variants("base_color", "metallic_roughness", "emission"))]
    pub map: u32,
}

impl Default for NewTextureParams {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 1024,
            color: [1.0, 1.0, 1.0],
            slot: 0,
            map: 0,
        }
    }
}

/// A new image to paint on, assigned to the active object's material slot:
/// Base Color, Metallic-Roughness, or Emission.
pub struct NewTexture;

impl Operator for NewTexture {
    type Params = NewTextureParams;
    fn id() -> &'static str {
        "paint.new_texture"
    }
    fn label() -> &'static str {
        "New Paint Texture"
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
        let d = doc.document_mut();
        let Some(object) = d.selection.active else {
            return Ok(OpResult::Cancelled);
        };
        let Some(mesh) = d.object(object).and_then(|o| o.mesh()) else {
            return Ok(OpResult::Cancelled);
        };
        let map_kind = match params.map {
            1 => kreate_scene::MaterialMap::MetallicRoughness,
            2 => kreate_scene::MaterialMap::Emission,
            _ => kreate_scene::MaterialMap::BaseColor,
        };
        let suffix = match map_kind {
            kreate_scene::MaterialMap::MetallicRoughness => "ORM",
            kreate_scene::MaterialMap::Emission => "Emission",
            _ => "Paint",
        };
        let name = format!(
            "{} {suffix}",
            d.object(object).map(|o| o.name.clone()).unwrap_or_default()
        );
        let (w, h) = (params.width.clamp(16, 8192), params.height.clamp(16, 8192));
        let mut image =
            kreate_scene::Image::new(name.clone(), w, h, kreate_scene::PixelFormat::Rgba8);
        image.color_space = map_kind.color_space();
        image.source = kreate_scene::image::Source::Painted;
        let fill: [u8; 3] = match map_kind {
            // Default ORM: AO=1.0 (R=255), Roughness=0.5 (G=128), Metallic=0.0 (B=0).
            kreate_scene::MaterialMap::MetallicRoughness => [255, 128, 0],
            kreate_scene::MaterialMap::Emission => [0, 0, 0],
            _ => params
                .color
                .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8),
        };
        let (across, down) = image.tile_counts();
        for ty in 0..down {
            for tx in 0..across {
                if let Some(t) = image.tile_mut(tx, ty) {
                    for px in t.bytes_mut().as_chunks_mut::<4>().0 {
                        *px = [fill[0], fill[1], fill[2], 255];
                    }
                }
            }
        }
        let image = d.add_image(image);
        let slot = params.slot as usize;
        // The one that is seen there is the one that is painted on.
        let material = match d.material_id_at(object, slot) {
            Some(m) => m,
            None => {
                let m = d.add_material(kreate_scene::Material {
                    name: format!("{name} Material"),
                    ..Default::default()
                });
                let mut slots = d.mesh_slots(mesh).to_vec();
                if slots.len() <= slot {
                    slots.resize(slot + 1, None);
                }
                slots[slot] = Some(m);
                d.set_mesh_slots(mesh, slots);
                m
            }
        };
        if let Some(m) = d.material_mut(material) {
            *m.map_mut(map_kind) = Some(image);
            match map_kind {
                kreate_scene::MaterialMap::BaseColor => {
                    // White, so the texture shows as painted rather than tinted.
                    m.base_color = kreate_math::SceneRgb::new(1.0, 1.0, 1.0);
                }
                kreate_scene::MaterialMap::MetallicRoughness => {
                    m.roughness = 1.0;
                    m.metallic = 1.0;
                }
                kreate_scene::MaterialMap::Emission => {
                    if m.emission_strength <= 0.0 {
                        m.emission_strength = 1.0;
                    }
                    m.emission = kreate_math::SceneRgb::new(1.0, 1.0, 1.0);
                }
                _ => {}
            }
        }
        Ok(OpResult::Finished)
    }
}

// --- vertex colour painting ------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct VertexColorStrokeParams {
    /// Vertex indices touched by the brush stroke.
    pub vertices: Vec<u32>,
    /// Per-vertex blend factor (0..1) corresponding to `vertices`.
    pub amounts: Vec<f64>,
    /// Linear RGBA target colour to blend toward.
    pub color: [f64; 3],
    #[param(min = 0.0, max = 1.0)]
    pub alpha: f64,
}

impl Default for VertexColorStrokeParams {
    fn default() -> Self {
        Self {
            vertices: Vec::new(),
            amounts: Vec::new(),
            color: [1.0, 1.0, 1.0],
            alpha: 1.0,
        }
    }
}

/// Paints per-vertex `COLOR` (`COLOR_0`) directly onto the active mesh,
/// creating the layer initialized to white if absent.
pub struct VertexColorStroke;

impl Operator for VertexColorStroke {
    type Params = VertexColorStrokeParams;
    fn id() -> &'static str {
        "paint.vertex_color_stroke"
    }
    fn label() -> &'static str {
        "Vertex Color Stroke"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_mesh(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((_, mesh_id)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        if params.vertices.is_empty() || params.vertices.len() != params.amounts.len() {
            return Ok(OpResult::Cancelled);
        }
        let target = glam::Vec4::new(
            params.color[0].clamp(0.0, 1.0) as f32,
            params.color[1].clamp(0.0, 1.0) as f32,
            params.color[2].clamp(0.0, 1.0) as f32,
            params.alpha.clamp(0.0, 1.0) as f32,
        );
        let d = doc.document_mut();
        let Some(mesh) = d.mesh_mut(mesh_id) else {
            return Ok(OpResult::Cancelled);
        };
        let n = mesh.num_verts() as usize;
        // Ensure a point-domain F32x4 COLOR layer exists.
        let mut colors: Vec<glam::Vec4> =
            match mesh.attributes().get(kreate_mesh::attribute::names::COLOR) {
                Some(l) if l.domain == Domain::Point => match &l.data {
                    AttrData::F32x4(v) if v.len() == n => v.to_vec(),
                    AttrData::F32x3(v) if v.len() == n => v.iter().map(|c| c.extend(1.0)).collect(),
                    _ => vec![glam::Vec4::ONE; n],
                },
                _ => vec![glam::Vec4::ONE; n],
            };
        let mut changed = false;
        for (&v, &a) in params.vertices.iter().zip(&params.amounts) {
            let vi = v as usize;
            if vi >= n {
                continue;
            }
            let t = (a.clamp(0.0, 1.0)) as f32;
            if t <= 0.0 {
                continue;
            }
            let next = colors[vi].lerp(target, t);
            if next != colors[vi] {
                colors[vi] = next;
                changed = true;
            }
        }
        if !changed {
            return Ok(OpResult::Cancelled);
        }
        mesh.attributes_mut().insert(
            kreate_mesh::attribute::names::COLOR,
            Domain::Point,
            AttrData::F32x4(std::sync::Arc::new(colors)),
        );
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct FillVertexColorParams {
    #[param(color)]
    pub color: [f64; 3],
    #[param(min = 0.0, max = 1.0)]
    pub alpha: f64,
}

impl Default for FillVertexColorParams {
    fn default() -> Self {
        Self {
            color: [1.0, 1.0, 1.0],
            alpha: 1.0,
        }
    }
}

/// Fills every vertex of the active mesh's `COLOR` attribute with a solid color.
pub struct FillVertexColor;

impl Operator for FillVertexColor {
    type Params = FillVertexColorParams;
    fn id() -> &'static str {
        "paint.fill_vertex_color"
    }
    fn label() -> &'static str {
        "Fill Vertex Color"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_mesh(doc).is_some()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((_, mesh_id)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let fill = glam::Vec4::new(
            params.color[0].clamp(0.0, 1.0) as f32,
            params.color[1].clamp(0.0, 1.0) as f32,
            params.color[2].clamp(0.0, 1.0) as f32,
            params.alpha.clamp(0.0, 1.0) as f32,
        );
        let d = doc.document_mut();
        let Some(mesh) = d.mesh_mut(mesh_id) else {
            return Ok(OpResult::Cancelled);
        };
        let n = mesh.num_verts() as usize;
        mesh.attributes_mut().insert(
            kreate_mesh::attribute::names::COLOR,
            Domain::Point,
            AttrData::F32x4(std::sync::Arc::new(vec![fill; n])),
        );
        Ok(OpResult::Finished)
    }
}

/// The active object and its mesh, if it has one.
fn active_mesh(doc: &Document) -> Option<(ObjectId, MeshId)> {
    let id = doc.selection.active?;
    Some((id, doc.object(id)?.mesh()?))
}

/// The vertex groups of a mesh, by name without the prefix, in name order.
pub fn groups(doc: &Document, mesh: MeshId) -> Vec<String> {
    doc.mesh(mesh)
        .map(|m| {
            m.attributes()
                .iter()
                .filter(|l| l.domain == Domain::Point)
                .filter_map(|l| l.name.strip_prefix(WEIGHT_PREFIX).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The weights of one group of `mesh`, one per vertex; zeros when the mesh has
/// no such group.
pub fn weights(doc: &Document, mesh: MeshId, group: &str) -> Vec<f32> {
    let Some(m) = doc.mesh(mesh) else {
        return Vec::new();
    };
    let n = m.num_verts() as usize;
    match m.attributes().get(&weight_layer(group)).map(|l| &l.data) {
        Some(AttrData::F32(w)) if w.len() == n => w.to_vec(),
        _ => vec![0.0; n],
    }
}

fn has_mesh(_ctx: &Context, doc: &Document) -> bool {
    active_mesh(doc).is_some()
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddGroupParams {
    /// The group's name; empty for "Group", numbered if taken.
    pub name: String,
}

/// Adds an empty vertex group to the active mesh and makes it the active one.
pub struct AddGroup;

impl Operator for AddGroup {
    type Params = AddGroupParams;
    fn id() -> &'static str {
        "object.vertex_group_add"
    }
    fn label() -> &'static str {
        "Add Vertex Group"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((object, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let taken = groups(doc.document(), mesh);
        let base = if params.name.trim().is_empty() {
            "Group".to_string()
        } else {
            params.name.trim().to_string()
        };
        let name = if taken.contains(&base) {
            (1..)
                .map(|i| format!("{base}.{i:03}"))
                .find(|n| !taken.contains(n))
                .expect("names run out after integers")
        } else {
            base
        };
        let d = doc.document_mut();
        let Some(m) = d.mesh_mut(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        let n = m.num_verts() as usize;
        m.attributes_mut().insert(
            &weight_layer(&name),
            Domain::Point,
            AttrData::F32(std::sync::Arc::new(vec![0.0; n])),
        );
        if let Some(o) = d.object_mut(object) {
            o.active_group = Some(name);
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct GroupParams {
    pub name: String,
}

/// Removes a vertex group, and with it that group's pull on the vertices.
pub struct RemoveGroup;

impl Operator for RemoveGroup {
    type Params = GroupParams;
    fn id() -> &'static str {
        "object.vertex_group_remove"
    }
    fn label() -> &'static str {
        "Remove Vertex Group"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((object, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        if !groups(doc.document(), mesh).contains(&params.name) {
            return Ok(OpResult::Cancelled);
        }
        let d = doc.document_mut();
        if let Some(m) = d.mesh_mut(mesh) {
            m.attributes_mut().remove(&weight_layer(&params.name));
        }
        let left = groups(d, mesh);
        if let Some(o) = d.object_mut(object) {
            if o.active_group.as_deref() == Some(params.name.as_str()) {
                o.active_group = left.first().cloned();
            }
        }
        Ok(OpResult::Finished)
    }
}

/// Makes a vertex group the one painted and shown.
pub struct SetActiveGroup;

impl Operator for SetActiveGroup {
    type Params = GroupParams;
    fn id() -> &'static str {
        "object.vertex_group_set_active"
    }
    fn label() -> &'static str {
        "Set Active Vertex Group"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((object, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        if !groups(doc.document(), mesh).contains(&params.name)
            || doc
                .document()
                .object(object)
                .and_then(|o| o.active_group.as_deref())
                == Some(params.name.as_str())
        {
            return Ok(OpResult::Cancelled);
        }
        let Some(o) = doc.document_mut().object_mut(object) else {
            return Ok(OpResult::Cancelled);
        };
        o.active_group = Some(params.name.clone());
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct StrokeParams {
    /// The group painted.
    pub group: String,
    /// The vertices the brush passed over.
    pub vertices: Vec<u32>,
    /// What they are painted towards.
    #[param(min = 0.0, max = 1.0)]
    pub weight: f64,
    /// How far towards it: one sets it, a half goes halfway.
    #[param(min = 0.0, max = 1.0)]
    pub strength: f64,
    /// How much of the strength each vertex gets, parallel to `vertices` —
    /// the brush's falloff, less towards its edge. Empty for all of it.
    #[param(hidden)]
    pub amounts: Vec<f64>,
}

impl Default for StrokeParams {
    fn default() -> Self {
        Self {
            group: String::new(),
            vertices: Vec::new(),
            weight: 1.0,
            strength: 1.0,
            amounts: Vec::new(),
        }
    }
}

/// Paints the weight of one group on some vertices: one brush stroke.
///
/// Each vertex moves towards the weight once however often the brush crossed
/// it, which is what makes the stroke a function of its parameters. A group
/// not there yet is made, so painting a bone's name that has no group is how
/// the group starts.
pub struct Stroke;

impl Operator for Stroke {
    type Params = StrokeParams;
    fn id() -> &'static str {
        "paint.weight_stroke"
    }
    fn label() -> &'static str {
        "Weight Paint"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((_, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        if params.group.is_empty() || !params.weight.is_finite() || !params.strength.is_finite() {
            return Ok(OpResult::Cancelled);
        }
        let mut w = weights(doc.document(), mesh, &params.group);
        let (target, k) = (
            params.weight.clamp(0.0, 1.0) as f32,
            params.strength.clamp(0.0, 1.0) as f32,
        );
        // Each vertex once, with the most the brush gave it.
        let mut once: Vec<(u32, f32)> = params
            .vertices
            .iter()
            .enumerate()
            .map(|(i, v)| {
                (
                    *v,
                    params
                        .amounts
                        .get(i)
                        .map(|a| a.clamp(0.0, 1.0) as f32)
                        .unwrap_or(1.0),
                )
            })
            .collect();
        once.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        once.dedup_by_key(|(v, _)| *v);
        for (v, amount) in once {
            if let Some(x) = w.get_mut(v as usize) {
                *x += (target - *x) * k * amount;
            }
        }
        let Some(m) = doc.document_mut().mesh_mut(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        m.attributes_mut().insert(
            &weight_layer(&params.group),
            Domain::Point,
            AttrData::F32(std::sync::Arc::new(w)),
        );
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct NormalizeParams {}

/// Scales every vertex's weights so they sum to one — Blender's Normalize All.
/// A vertex no group weighs on is left at nothing.
pub struct Normalize;

impl Operator for Normalize {
    type Params = NormalizeParams;
    fn id() -> &'static str {
        "paint.weights_normalize"
    }
    fn label() -> &'static str {
        "Normalize All"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        _params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((_, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let names = groups(doc.document(), mesh);
        if names.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let mut all: Vec<Vec<f32>> = names
            .iter()
            .map(|g| weights(doc.document(), mesh, g))
            .collect();
        let n = all[0].len();
        let mut changed = false;
        for v in 0..n {
            let total: f32 = all.iter().map(|w| w[v]).sum();
            if total > 0.0 && (total - 1.0).abs() > 1e-6 {
                for w in &mut all {
                    w[v] /= total;
                }
                changed = true;
            }
        }
        if !changed {
            return Ok(OpResult::Cancelled);
        }
        let Some(m) = doc.document_mut().mesh_mut(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        for (name, w) in names.iter().zip(all) {
            m.attributes_mut().insert(
                &weight_layer(name),
                Domain::Point,
                AttrData::F32(std::sync::Arc::new(w)),
            );
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetWeightsParams {
    /// The group — a bone's name, for a mesh an armature moves. Made if the
    /// mesh has none by that name.
    pub group: String,
    /// Which vertices, by index. Empty: those inside `from`..`to` when a box
    /// is given, else the selected ones.
    pub vertices: Vec<u32>,
    /// A box in the world, low corner and high: every vertex inside, as the
    /// mesh stands at rest. Unused while the two corners are the same.
    #[param(unit = "length")]
    pub from: [f64; 3],
    #[param(unit = "length")]
    pub to: [f64; 3],
    #[param(min = 0.0, max = 1.0)]
    pub weight: f64,
    /// Put it there, add it, or take it away.
    #[param(variants("replace", "add", "subtract"))]
    pub mode: u32,
    /// These vertices follow this group alone: their weight in every other
    /// group is taken away — a hand's vertices off the forearm.
    pub exclusive: bool,
}

impl Default for SetWeightsParams {
    fn default() -> Self {
        Self {
            group: String::new(),
            vertices: Vec::new(),
            from: [0.0; 3],
            to: [0.0; 3],
            weight: 1.0,
            mode: 0,
            exclusive: false,
        }
    }
}

/// Sets how much chosen vertices follow a group, exactly: by their numbers,
/// by a box around them, or as selected. What a brush cannot say — "these
/// two hundred vertices belong to the left hand" — said in one step.
pub struct SetWeights;

impl Operator for SetWeights {
    type Params = SetWeightsParams;
    fn id() -> &'static str {
        "object.vertex_weights_set"
    }
    fn label() -> &'static str {
        "Set Vertex Weights"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let group = params.group.trim();
        if group.is_empty() {
            return Err(OpError::Failed("name the group, or the bone".into()));
        }
        let Some((object, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(m) = doc.document().mesh(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        let n = m.num_verts() as usize;
        let chosen: Vec<usize> = if !params.vertices.is_empty() {
            params
                .vertices
                .iter()
                .map(|v| *v as usize)
                .filter(|v| *v < n)
                .collect()
        } else if params.from != params.to {
            let lo = glam::DVec3::from_array(params.from).min(glam::DVec3::from_array(params.to));
            let hi = glam::DVec3::from_array(params.from).max(glam::DVec3::from_array(params.to));
            let world = doc.document().world_transform(object);
            m.positions()
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    let p = world.transform_point3(p.as_dvec3());
                    p.cmpge(lo).all() && p.cmple(hi).all()
                })
                .map(|(i, _)| i)
                .collect()
        } else {
            crate::ops::mesh::selection_vertices(m)
                .into_iter()
                .map(|v| v as usize)
                .collect()
        };
        if chosen.is_empty() {
            let boxed = params.vertices.is_empty() && params.from != params.to;
            return Err(OpError::Failed(match boxed {
                true => {
                    let world = doc.document().world_transform(object);
                    let all = m.positions().iter();
                    let all = all.map(|p| world.transform_point3(p.as_dvec3()));
                    let (lo, hi) = all.fold((glam::DVec3::MAX, glam::DVec3::MIN), |(lo, hi), p| {
                        (lo.min(p), hi.max(p))
                    });
                    let said = |v: glam::DVec3| {
                        let [x, y, z] = v.to_array().map(|c| (c * 1000.0).round() / 1000.0 + 0.0);
                        format!("({x}, {y}, {z})")
                    };
                    let (lo, hi) = (said(lo), said(hi));
                    format!(
                        "no vertex lies in that box: the mesh is from {lo} to {hi}, in the world"
                    )
                }
                false => "no vertices chosen: give vertices, or a box with from and to".into(),
            }));
        }
        let weight = params.weight.clamp(0.0, 1.0) as f32;
        let mut mine = weights(doc.document(), mesh, group);
        for &v in &chosen {
            mine[v] = match params.mode {
                1 => (mine[v] + weight).min(1.0),
                2 => (mine[v] - weight).max(0.0),
                _ => weight,
            };
        }
        let others: Vec<(String, Vec<f32>)> = if params.exclusive {
            groups(doc.document(), mesh)
                .into_iter()
                .filter(|g| g != group)
                .map(|g| {
                    let mut w = weights(doc.document(), mesh, &g);
                    for &v in &chosen {
                        w[v] = 0.0;
                    }
                    (g, w)
                })
                .collect()
        } else {
            Vec::new()
        };
        let d = doc.document_mut();
        let Some(m) = d.mesh_mut(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        m.attributes_mut().insert(
            &weight_layer(group),
            Domain::Point,
            AttrData::F32(std::sync::Arc::new(mine)),
        );
        for (g, w) in others {
            m.attributes_mut().insert(
                &weight_layer(&g),
                Domain::Point,
                AttrData::F32(std::sync::Arc::new(w)),
            );
        }
        if let Some(o) = d.object_mut(object) {
            o.active_group = Some(group.to_string());
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SmoothWeightsParams {
    /// One group; empty for every group.
    pub group: String,
    /// How many passes.
    #[param(min = 1, max = 100, unit = "count")]
    pub iterations: u32,
    /// How far each pass moves a weight toward its neighbours' mean.
    #[param(min = 0.0, max = 1.0)]
    pub factor: f64,
}

impl Default for SmoothWeightsParams {
    fn default() -> Self {
        Self {
            group: String::new(),
            iterations: 3,
            factor: 0.5,
        }
    }
}

/// Blurs weights along the edges — Blender's Smooth Vertex Weights — so a
/// joint bends as a sleeve does, not as a hinge.
pub struct SmoothWeights;

impl Operator for SmoothWeights {
    type Params = SmoothWeightsParams;
    fn id() -> &'static str {
        "object.vertex_weights_smooth"
    }
    fn label() -> &'static str {
        "Smooth Vertex Weights"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some((_, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let names: Vec<String> = if params.group.trim().is_empty() {
            groups(doc.document(), mesh)
        } else {
            vec![params.group.trim().to_string()]
        };
        let Some(m) = doc.document().mesh(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        if names.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let n = m.num_verts() as usize;
        let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); n];
        for e in m.edges() {
            let (a, b) = (e[0] as usize, e[1] as usize);
            if a < n && b < n {
                neighbours[a].push(b);
                neighbours[b].push(a);
            }
        }
        let factor = params.factor.clamp(0.0, 1.0) as f32;
        let smoothed: Vec<(String, Vec<f32>)> = names
            .into_iter()
            .map(|g| {
                let mut w = weights(doc.document(), mesh, &g);
                for _ in 0..params.iterations.clamp(1, 100) {
                    let before = w.clone();
                    for (v, near) in neighbours.iter().enumerate() {
                        if near.is_empty() {
                            continue;
                        }
                        let mean = near.iter().map(|u| before[*u]).sum::<f32>() / near.len() as f32;
                        w[v] = before[v] + (mean - before[v]) * factor;
                    }
                }
                (g, w)
            })
            .collect();
        let Some(m) = doc.document_mut().mesh_mut(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        for (g, w) in smoothed {
            m.attributes_mut().insert(
                &weight_layer(&g),
                Domain::Point,
                AttrData::F32(std::sync::Arc::new(w)),
            );
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MirrorWeightsParams {
    /// Which half is copied, in the mesh's own X.
    #[param(variants("positive_x", "negative_x"))]
    pub from: u32,
}

/// Copies one half's weights onto the other: each vertex across X takes its
/// mirror's weights, a sided group's going to the other side's name
/// (`Arm.L` → `Arm.R`, made if missing). The middle is left alone, and a
/// vertex with no mirror within a ten-thousandth of the mesh's size too.
pub struct MirrorWeights;

impl Operator for MirrorWeights {
    type Params = MirrorWeightsParams;
    fn id() -> &'static str {
        "object.vertex_weights_mirror"
    }
    fn label() -> &'static str {
        "Mirror Vertex Weights"
    }
    fn poll(ctx: &Context, doc: &Document) -> bool {
        has_mesh(ctx, doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        use kreate_scene::armature::mirrored_name;
        let Some((_, mesh)) = active_mesh(doc.document()) else {
            return Ok(OpResult::Cancelled);
        };
        let names = groups(doc.document(), mesh);
        if names.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let Some(m) = doc.document().mesh(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        let points: Vec<glam::Vec3> = m.positions().to_vec();
        let (lo, hi) = points.iter().fold(
            (glam::Vec3::splat(f32::MAX), glam::Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        );
        let tolerance = ((hi - lo).length() * 1e-4).max(1e-6);
        // Points by grid cell, to find a mirror without looking at all.
        let cell = |p: glam::Vec3| (p / tolerance).floor().as_ivec3();
        let mut grid: std::collections::HashMap<glam::IVec3, Vec<usize>> =
            std::collections::HashMap::new();
        for (i, p) in points.iter().enumerate() {
            grid.entry(cell(*p)).or_default().push(i);
        }
        let sign = if params.from == 1 { -1.0 } else { 1.0 };
        let mirror_of = |target: glam::Vec3| -> Option<usize> {
            let want = glam::Vec3::new(-target.x, target.y, target.z);
            let c = cell(want);
            let mut best: Option<(f32, usize)> = None;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        let Some(near) = grid.get(&(c + glam::IVec3::new(dx, dy, dz))) else {
                            continue;
                        };
                        for &i in near {
                            let d = points[i].distance(want);
                            if d <= tolerance && best.is_none_or(|(b, _)| d < b) {
                                best = Some((d, i));
                            }
                        }
                    }
                }
            }
            best.map(|(_, i)| i)
        };
        let old: Vec<(String, Vec<f32>)> = names
            .iter()
            .map(|g| (g.clone(), weights(doc.document(), mesh, g)))
            .collect();
        let mut new: std::collections::BTreeMap<String, Vec<f32>> = old.iter().cloned().collect();
        let mut copied = 0;
        for (t, p) in points.iter().enumerate() {
            if p.x * sign >= -tolerance {
                continue;
            }
            let Some(s) = mirror_of(*p) else { continue };
            copied += 1;
            // The target's own weights go: it takes its mirror's whole.
            for w in new.values_mut() {
                w[t] = 0.0;
            }
            for (g, w) in &old {
                let to = mirrored_name(g).unwrap_or_else(|| g.clone());
                new.entry(to).or_insert_with(|| vec![0.0; points.len()])[t] = w[s];
            }
        }
        if copied == 0 {
            return Err(OpError::Failed(
                "no vertex on that side has a mirror: is the mesh symmetric in its own X?".into(),
            ));
        }
        let Some(m) = doc.document_mut().mesh_mut(mesh) else {
            return Ok(OpResult::Cancelled);
        };
        for (g, w) in new {
            m.attributes_mut().insert(
                &weight_layer(&g),
                Domain::Point,
                AttrData::F32(std::sync::Arc::new(w)),
            );
        }
        Ok(OpResult::Finished)
    }
}

/// A copy of `mesh` for the screen, with `group`'s weights where the
/// renderer's weight ramp reads them: the first surface coordinate of every
/// corner. The document's mesh is not touched — its real UVs are its own.
pub fn weight_display(mesh: &kreate_mesh::MeshData, group: Option<&str>) -> kreate_mesh::MeshData {
    let n = mesh.num_verts() as usize;
    let w = match group
        .and_then(|g| mesh.attributes().get(&weight_layer(g)))
        .map(|l| &l.data)
    {
        Some(AttrData::F32(w)) if w.len() == n => Some(w.as_slice()),
        _ => None,
    };
    let uv: Vec<glam::Vec2> = mesh
        .corner_verts()
        .iter()
        .map(|v| glam::Vec2::new(w.map_or(0.0, |s| s[*v as usize]), 0.0))
        .collect();
    let mut out = mesh.clone();
    out.attributes_mut().insert(
        kreate_mesh::attribute::names::UV,
        Domain::Corner,
        AttrData::F32x2(std::sync::Arc::new(uv)),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_doc() -> (kreate_scene::Document, ObjectId, MeshId) {
        // A column of points up Z, one per unit, joined by edges.
        let mut d = kreate_scene::Document::new();
        let id = d.add_mesh_object("Arm", kreate_mesh::primitives::grid(1.0, 1, 4));
        d.selection.clear();
        d.selection.add(id);
        d.selection.active = Some(id);
        let mesh = d.object(id).and_then(|o| o.mesh()).expect("a mesh");
        (d, id, mesh)
    }

    fn run<O: Operator>(d: &mut kreate_scene::Document, params: &O::Params) -> OpResult {
        let mut edit = DocMut::new(d);
        O::execute(params, &mut edit, &Context::default()).expect("ran")
    }

    #[test]
    fn weights_are_set_by_number_by_box_and_alone() {
        let (mut d, id, mesh) = strip_doc();
        let n = d.mesh(mesh).expect("mesh").num_verts() as usize;
        run::<SetWeights>(
            &mut d,
            &SetWeightsParams {
                group: "Upper".into(),
                vertices: (0..n as u32).collect(),
                ..Default::default()
            },
        );
        assert!(weights(&d, mesh, "Upper").iter().all(|w| *w == 1.0));
        // The far half by a box, to a second bone, alone.
        let ys: Vec<f32> = d
            .mesh(mesh)
            .expect("mesh")
            .positions()
            .iter()
            .map(|p| p.y)
            .collect();
        let top = ys.iter().copied().fold(f32::MIN, f32::max) as f64;
        run::<SetWeights>(
            &mut d,
            &SetWeightsParams {
                group: "Lower".into(),
                from: [-10.0, 0.01, -10.0],
                to: [10.0, top + 1.0, 10.0],
                exclusive: true,
                ..Default::default()
            },
        );
        let (upper, lower) = (weights(&d, mesh, "Upper"), weights(&d, mesh, "Lower"));
        for (v, y) in ys.iter().enumerate() {
            if *y > 0.01 {
                assert_eq!((upper[v], lower[v]), (0.0, 1.0), "vertex {v} at {y}");
            } else {
                assert_eq!((upper[v], lower[v]), (1.0, 0.0), "vertex {v} at {y}");
            }
        }
        // A box is the scene's, wherever the mesh stands in it.
        if let Some(o) = d.object_mut(id) {
            o.transform.translation.y = 20.0;
        }
        let boxed = SetWeightsParams {
            group: "Tip".into(),
            from: [-10.0, 20.01, -10.0],
            to: [10.0, 30.0, 10.0],
            ..Default::default()
        };
        run::<SetWeights>(&mut d, &boxed);
        for (v, y) in ys.iter().enumerate() {
            let tip = if *y > 0.01 { 1.0 } else { 0.0 };
            assert_eq!(weights(&d, mesh, "Tip")[v], tip, "vertex {v} at {y}");
        }
        let missed = SetWeightsParams {
            from: [-10.0, 0.0, -10.0],
            to: [10.0, 1.0, 10.0],
            ..boxed
        };
        let mut edit = DocMut::new(&mut d);
        let said = SetWeights::execute(&missed, &mut edit, &Context::default());
        let said = said.expect_err("nothing there").to_string();
        assert!(said.contains("the mesh is from"), "{said}");
        // Subtracting half.
        run::<SetWeights>(
            &mut d,
            &SetWeightsParams {
                group: "Lower".into(),
                vertices: vec![n as u32 - 1],
                weight: 0.5,
                mode: 2,
                ..Default::default()
            },
        );
        assert_eq!(weights(&d, mesh, "Lower")[n - 1], 0.5);
    }

    #[test]
    fn smoothing_softens_a_hard_edge_between_bones() {
        let (mut d, _, mesh) = strip_doc();
        let ys: Vec<f32> = d
            .mesh(mesh)
            .expect("mesh")
            .positions()
            .iter()
            .map(|p| p.y)
            .collect();
        run::<SetWeights>(
            &mut d,
            &SetWeightsParams {
                group: "Lower".into(),
                from: [-10.0, 0.01, -10.0],
                to: [10.0, 10.0, 10.0],
                ..Default::default()
            },
        );
        let hard = weights(&d, mesh, "Lower");
        run::<SmoothWeights>(&mut d, &SmoothWeightsParams::default());
        let soft = weights(&d, mesh, "Lower");
        // Next to the step, a vertex that had none now has some.
        let (v, _) = ys
            .iter()
            .enumerate()
            .filter(|(_, y)| **y <= 0.01)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .expect("one below");
        assert_eq!(hard[v], 0.0);
        assert!(soft[v] > 0.05 && soft[v] < 0.95, "{}", soft[v]);
    }

    #[test]
    fn one_half_s_weights_go_to_the_other_under_the_other_name() {
        // A grid across X, its +X half on Arm.L and the middle on Spine.
        let (mut d, _, mesh) = strip_doc();
        let xs: Vec<f32> = d
            .mesh(mesh)
            .expect("mesh")
            .positions()
            .iter()
            .map(|p| p.x)
            .collect();
        let left: Vec<u32> = (0..xs.len() as u32)
            .filter(|v| xs[*v as usize] > 0.01)
            .collect();
        run::<SetWeights>(
            &mut d,
            &SetWeightsParams {
                group: "Arm.L".into(),
                vertices: left.clone(),
                ..Default::default()
            },
        );
        run::<MirrorWeights>(&mut d, &MirrorWeightsParams::default());
        let right = weights(&d, mesh, "Arm.R");
        let left_after = weights(&d, mesh, "Arm.L");
        for (v, x) in xs.iter().enumerate() {
            if *x < -0.01 {
                assert_eq!((right[v], left_after[v]), (1.0, 0.0), "vertex {v} at {x}");
            } else if *x > 0.01 {
                assert_eq!((right[v], left_after[v]), (0.0, 1.0), "vertex {v} at {x}");
            }
        }
    }

    #[test]
    fn texture_stroke_incremental_cache_and_uv_symmetry() {
        let (mut d_inc, _, _) = strip_doc();
        run::<NewTexture>(
            &mut d_inc,
            &NewTextureParams {
                width: 128,
                height: 128,
                color: [0.0, 0.0, 0.0],
                ..Default::default()
            },
        );
        let (img_id, _) = d_inc.images().next().expect("image created");
        let uid = d_inc.image_uid(img_id).expect("uid").raw().to_string();

        // Clone pre-stroke document so we can simulate modal rollback + replay.
        let base_doc = d_inc.clone();
        let all_dabs = vec![
            0.25, 0.25, 0.08, 0.7, // dab 1
            0.30, 0.28, 0.08, 0.6, // dab 2
            0.35, 0.31, 0.08, 0.8, // dab 3
        ];

        // Incremental modal replay (prefix 1 -> rollback -> prefix 2 -> rollback -> prefix 3)
        let mut cur = base_doc.clone();
        for count in 1..=3 {
            cur = base_doc.clone();
            run::<TextureStroke>(
                &mut cur,
                &TextureStrokeParams {
                    image: uid.clone(),
                    dabs: all_dabs[..count * 4].to_vec(),
                    color: [1.0, 0.2, 0.1],
                    channel: 0,
                    value: 0.5,
                    mirror_u: true,
                    mirror_v: true,
                },
            );
        }

        // Clear cache and run all dabs fresh in one shot; pixels must match bit-for-bit.
        if let Some(m) = PAINT_STROKE_CACHE.get() {
            *m.lock().unwrap() = None;
        }
        let mut fresh = base_doc.clone();
        run::<TextureStroke>(
            &mut fresh,
            &TextureStrokeParams {
                image: uid,
                dabs: all_dabs,
                color: [1.0, 0.2, 0.1],
                channel: 0,
                value: 0.5,
                mirror_u: true,
                mirror_v: true,
            },
        );

        let img_inc = cur.image(img_id).expect("inc image");
        let img_fresh = fresh.image(img_id).expect("fresh image");
        let (across, down) = img_inc.tile_counts();
        for ty in 0..down {
            for tx in 0..across {
                let a = img_inc.tile(tx, ty).map(|t| t.bytes());
                let b = img_fresh.tile(tx, ty).map(|t| t.bytes());
                assert_eq!(
                    a, b,
                    "tile ({tx}, {ty}) differed between incremental and fresh"
                );
            }
        }
        // With mirror_u and mirror_v enabled, a dab at (0.25, 0.25) paints all 4 quadrants.
        let tile_sz = kreate_scene::image::TILE;
        let sample_red = |x: u32, y: u32| -> u8 {
            let t = img_inc.tile(x / tile_sz, y / tile_sz).expect("tile");
            let idx = (((y % tile_sz) * tile_sz + (x % tile_sz)) * 4) as usize;
            t.bytes()[idx]
        };
        let painted_quadrants = [
            sample_red(32, 32) > 50,
            sample_red(96, 32) > 50,
            sample_red(32, 96) > 50,
            sample_red(96, 96) > 50,
        ];
        assert_eq!(
            painted_quadrants,
            [true, true, true, true],
            "expected all 4 UV quadrants painted with U+V mirror: {painted_quadrants:?}"
        );
    }
}
