//! The path tracer: §2.5's renderer on the rendered view's own lights, BRDF
//! and environment. See `shaders/pathtrace.wgsl`.
//!
//! The scene is handed over as triangles in world space and kept until it is
//! handed over again — a camera moving through it changes nothing here. Each
//! frame traces one sample per pixel into a running sum; the viewport divides
//! it out onto the linear picture and the display transform does the rest.
//!
//! # What it does
//!
//! - Materials are the compiled node graphs, the viewport's own code, with
//!   their images, normal maps and bumps.
//! - At each surface one source is aimed at — a lamp (chosen by how much it
//!   lights the point), a glowing triangle, or the environment's bright part
//!   — and the path goes on by sampling the BRDF; a glow or a sky that both
//!   could find is weighted between them by multiple importance sampling.
//! - Glass (transmission, index of refraction, total internal reflection),
//!   emission, cut-outs, a lens with an aperture, baked smoke and fire, a
//!   product shot's floor.
//! - Each pixel's samples are a scrambled Sobol sequence, not independent
//!   draws; a pixel whose mean is quiet stops taking more; a view moved a
//!   little carries the last picture's means over.
//!
//! # What it does not, yet
//!
//! Area lights are discs and spheres. The scene is rebuilt whole when it is
//! handed over again.
//!
//! # Placings
//!
//! A mesh handed over more than once — the same slices of positions and
//! indices, as linked copies of an object share — is stored once, in its own
//! space, and placed: the rays are carried into each placing rather than the
//! triangles out of it. Every other mesh is moved into the world and they go
//! together under one placing that moves nothing, so a scene of distinct
//! objects is walked as one tree as before. Where the device has ray tracing
//! (`wgpu`'s ray queries) the same placings are built into its acceleration
//! structure and the rays asked of it; elsewhere they walk the trees in the
//! shader.

use glam::{DAffine3, Mat4, Vec3};

fn source(materials: &str, count: u32, hardware: bool) -> String {
    format!(
        "{}{}\n{}\n{}\n{materials}\n{}",
        if hardware {
            "enable wgpu_ray_query;\n"
        } else {
            ""
        },
        crate::shading::shader_source(),
        include_str!("shaders/pathtrace.wgsl"),
        if hardware {
            include_str!("shaders/pathtrace_rq.wgsl")
        } else {
            include_str!("shaders/pathtrace_bvh.wgsl")
        },
        dispatch(count)
    )
}

/// Whether a device can trace with ray queries, and is let to:
/// `KREATE_RAY_QUERY=0` keeps the shader's own walk.
pub fn ray_queries_on(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
        && std::env::var("KREATE_RAY_QUERY").map_or(true, |v| v != "0")
}

/// `pt_material`: which compiled material a surface names, by number.
///
/// Generated because WGSL has no function pointers: one arm per material,
/// each calling the function the application compiled for it. With none,
/// the arms are not there and nothing names the material structs — which is
/// a tracer handed only flat surfaces.
fn dispatch(count: u32) -> String {
    let mut out = String::from(
        "fn pt_material(id: u32, uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, p: vec3<f32>, n: vec3<f32>, pdx: vec3<f32>, pdy: vec3<f32>, facing: f32) -> PtMaterialOut {
    var out: PtMaterialOut;
    out.surface = surface_default();
    out.normal = vec3<f32>(0.0, 0.0, 1.0);
    out.gradient = vec3<f32>(0.0);
    out.emission = vec3<f32>(0.0);
    out.alpha = 1.0;
    out.clip = 0.0;
    out.transmission = 0.0;
    out.ior = 1.5;
    out.occlusion = 1.0;
    out.bevel_radius = 0.0;
    out.shadow_catcher = 0.0;
    out.dispersion = 0.0;
    out.dispersion_abbe = 55.0;
",
    );
    if count > 0 {
        out.push_str(
            "    var g: MaterialGeometry;
    g.position = p;
    g.normal = n;
    g.position_dx = pdx;
    g.position_dy = pdy;
    g.facing = facing;
    switch id {
",
        );
        for i in 0..count {
            out.push_str(&format!(
                "        case {i}u: {{
            let m = material_sample_{i}(uv, uv_dx, uv_dy, g);
            out.surface = m.surface;
            out.normal = m.normal;
            out.gradient = m.gradient;
            out.emission = m.emission;
            out.alpha = m.alpha;
            out.clip = m.clip;
            out.transmission = m.transmission;
            out.ior = m.ior;
            out.occlusion = m.occlusion;
            out.bevel_radius = m.bevel_radius;
            out.shadow_catcher = m.shadow_catcher;
            out.dispersion = m.dispersion;
            out.dispersion_abbe = m.dispersion_abbe;
        }}
"
            ));
        }
        out.push_str("        default: {}\n    }\n");
    }
    out.push_str("    return out;\n}\n");
    out
}

/// The tracer's shader as a device receives it, for the portability tests.
pub fn shader_source() -> String {
    source("", 0, false)
}

/// The tracer's shader for a device with ray queries.
pub fn shader_source_hardware() -> String {
    source("", 0, true)
}

/// The tracer's shader with materials, as [`PathTracer::set_scene`] builds it
/// for a device without ray queries.
pub fn shader_source_with(materials: &PtMaterials<'_>) -> String {
    source(materials.code, materials.count, false)
}

/// The scene's compiled materials, as the tracer runs them.
///
/// Made by the application, which can see the compiler: `kreate-render`
/// cannot, for the reason it cannot see a document. `code` is the compiler's
/// declarations once and then each material as `material_sample_{i}`, its
/// constants read from `values` and its images from the layers `images`
/// gives them — see `kreate_shader::for_tracer`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PtMaterials<'a> {
    pub code: &'a str,
    pub count: u32,
    /// Every material's constants, one after another.
    pub values: &'a [[f32; 4]],
}

/// The resolve's shader, for the portability tests.
pub fn resolve_source() -> &'static str {
    include_str!("shaders/pathtrace_resolve.wgsl")
}

/// Number of `vec4<f32>` entries stored per pixel in `pt_aux`.
pub const PT_AUX_STRIDE: usize = 6;

/// How many samples a still view takes before it stops.
pub const SAMPLES: u32 = 512;

/// One mesh of the scene: its triangles in its own space, where it is, and
/// which of the flat surfaces it is made of.
pub struct PtMesh<'a> {
    pub positions: &'a [[f32; 3]],
    /// Texture coordinates, one per position.
    pub uvs: &'a [[f32; 2]],
    /// Unit normals, one per position.
    pub normals: &'a [Vec3],
    /// Vertex colours, one per position — a byte a channel, red lowest —
    /// which multiply the surface's base colour. Empty for white.
    pub colors: &'a [u32],
    pub indices: &'a [u32],
    pub transform: DAffine3,
    pub surface: u32,
    /// Where the mesh changes surface, for one whose faces wear different
    /// materials: from each run's first index into `indices` on, that
    /// surface. Empty for one surface throughout; before the first run is
    /// `surface`.
    pub runs: &'a [(u32, u32)],
}

/// A thin lens: depth of field, from a camera with an aperture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    /// The aperture's radius, in metres: half of focal length over f-number.
    pub radius: f32,
    /// How far away is in focus, in metres.
    pub focus: f32,
}

/// A standard surface: linear base colour, metallic, roughness, and the
/// images that multiply them — indices into the images handed over with it.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PtSurface {
    pub base_color: [f32; 3],
    pub metallic: f32,
    pub roughness: f32,
    pub base_color_image: Option<usize>,
    /// glTF's packing: roughness in green, metallic in blue.
    pub metallic_roughness_image: Option<usize>,
    /// Light the surface emits by itself, in nits.
    pub emission: [f32; 3],
    /// Glows from the side its normals face only, as an area light's panel
    /// does; both sides otherwise.
    pub one_sided: bool,
    /// How much passes through, zero to one, and how it bends.
    pub transmission: f32,
    pub ior: f32,
    /// Which of the compiled materials gives the surface its colour, metal,
    /// roughness and normal, if any: the flat values and images above are
    /// then not read. A light's panel has none.
    pub material: Option<u32>,
    /// A cut-out's threshold, read against `base_color_image`'s alpha where a
    /// ray meets the surface — so the cut is a hole for shadows too, which
    /// the material's code, run only at the hit kept, cannot make.
    pub alpha_clip: f32,
    /// True when the surface (or its compiled shader graph) may be partially
    /// translucent or procedurally transmissive, requiring non-opaque hardware
    /// ray-query candidate callbacks instead of the fixed-function opaque fast path.
    pub translucent: bool,
    /// True when this surface acts as a shadow catcher over the backdrop /
    /// transparent alpha for HDRI product compositing.
    pub shadow_catcher: bool,
    /// Spectral dispersion strength for refractive glass/gemstones (`0.0..=1.0`).
    pub dispersion: f32,
    /// Cauchy Abbe number `V_d` (`10.0..=100.0`; `<= 1.0` defaults to `55.0`).
    pub dispersion_abbe: f32,
}

/// An image a surface reads: four bytes a pixel, row by row; sRGB-encoded for
/// a colour, as stored for data.
#[derive(Clone, Copy, Debug)]
pub struct PtImage<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
    pub color: bool,
}

/// The most a tracer image layer is on a side, and the most bytes the
/// layers of one kind take in all: every image is one layer of a texture
/// array — what a compute pass can index by number — and so all are as big
/// as the largest. Five hundred and twelve, nearest texel, was what labels
/// and wood grain came out of a render at, softer than the viewport.
const IMAGE_MAX: u32 = 4096;
const IMAGE_BUDGET: u64 = 512 << 20;

/// The side every layer of `images` is made: the largest of them to the
/// power of two at or above it, no more than [`IMAGE_MAX`], and halved
/// until the layers with their mips fit [`IMAGE_BUDGET`].
fn layer_size(images: &[&PtImage<'_>]) -> u32 {
    let largest = images
        .iter()
        .map(|i| i.width.max(i.height))
        .max()
        .unwrap_or(1)
        .clamp(1, IMAGE_MAX);
    // Never under five hundred and twelve: a small image is made larger
    // texel by texel, so its texels stay sharp where it is magnified.
    let mut size = largest.next_power_of_two().clamp(512, IMAGE_MAX);
    let layers = images.len().max(1) as u64;
    // A full chain of mips is a third again.
    while size > 64 && layers * u64::from(size) * u64::from(size) * 4 * 4 / 3 > IMAGE_BUDGET {
        size /= 2;
    }
    size
}

/// How many mips a layer of `size` has: down to four texels.
fn mip_count(size: u32) -> u32 {
    (size.max(4).ilog2() - 1).max(1)
}

/// `image` resampled to `size` square, each texel the bilinear read of the
/// source at its middle — a mean of the four it falls between — so neither
/// growing nor shrinking it steps its edges. In the image's own encoding:
/// close enough for a colour's, which the mips below average the same way.
fn resample(image: &PtImage<'_>, size: u32) -> Vec<u8> {
    let (w, h) = (image.width.max(1), image.height.max(1));
    let texel = |x: u32, y: u32| -> [f32; 4] {
        let at = ((y.min(h - 1) * w + x.min(w - 1)) * 4) as usize;
        match image.pixels.get(at..at + 4) {
            Some(p) => [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32],
            None => [255.0; 4],
        }
    };
    let mut out = vec![255u8; (size * size * 4) as usize];
    // Made larger: texel by texel, as the image's own texels are — a
    // pattern of a few squares stays squares, not a blur between them.
    if w <= size && h <= size {
        for y in 0..size {
            let sy = (y * h / size).min(h - 1);
            for x in 0..size {
                let sx = (x * w / size).min(w - 1);
                let to = ((y * size + x) * 4) as usize;
                let p = texel(sx, sy);
                for k in 0..4 {
                    out[to + k] = p[k] as u8;
                }
            }
        }
        return out;
    }
    for y in 0..size {
        let fy = ((y as f32 + 0.5) * h as f32 / size as f32 - 0.5).max(0.0);
        let (y0, ty) = (fy.floor() as u32, fy.fract());
        for x in 0..size {
            let fx = ((x as f32 + 0.5) * w as f32 / size as f32 - 0.5).max(0.0);
            let (x0, tx) = (fx.floor() as u32, fx.fract());
            let (a, b, c, d) = (
                texel(x0, y0),
                texel(x0 + 1, y0),
                texel(x0, y0 + 1),
                texel(x0 + 1, y0 + 1),
            );
            let to = ((y * size + x) * 4) as usize;
            for k in 0..4 {
                let top = a[k] + (b[k] - a[k]) * tx;
                let bottom = c[k] + (d[k] - c[k]) * tx;
                out[to + k] = (top + (bottom - top) * ty).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// The mips of a square layer, each half the last, by the mean of four.
fn mips_of(level0: &[u8], size: u32) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let (mut prev, mut s) = (level0.to_vec(), size);
    for _ in 1..mip_count(size) {
        let half = (s / 2).max(1);
        let mut next = vec![0u8; (half * half * 4) as usize];
        for y in 0..half {
            for x in 0..half {
                for k in 0..4 {
                    let at = |xx: u32, yy: u32| prev[((yy * s + xx) * 4 + k) as usize] as u32;
                    let sum = at(2 * x, 2 * y)
                        + at(2 * x + 1, 2 * y)
                        + at(2 * x, 2 * y + 1)
                        + at(2 * x + 1, 2 * y + 1);
                    next[((y * half + x) * 4 + k) as usize] = ((sum + 2) / 4) as u8;
                }
            }
        }
        out.push(next.clone());
        prev = next;
        s = half;
    }
    out
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    lens: [f32; 4],
    size: [u32; 2],
    sample: u32,
    light_count: u32,
    max_bounces: u32,
    /// Glowing triangles the path tracer can aim at, and their summed
    /// weight (area times luminance). See `emitters_of`.
    emitter_count: u32,
    emitter_total: f32,
    /// See [`PathTracer::noise_threshold`].
    noise_threshold: f32,
    /// The environment's importance map: columns, rows, whether there is
    /// one, and nothing.
    env: [u32; 4],
    /// The last traced frame's clip from eye-relative world, and its eye:
    /// where this frame's first hits were on that frame's picture.
    prev_view_proj: [[f32; 4]; 4],
    prev_eye: [f32; 4],
    /// x: nonzero when this sample may carry the last frame's mean over.
    /// y: the most frames of it a pixel keeps.
    reproject: [u32; 4],
    /// x: the floor's height in the world. y: nonzero when there is one.
    /// z: how much of a mirror it is.
    ground: [f32; 4],
    /// Optional sub-region tile `[offset_x, offset_y, full_w, full_h]`.
    tile: [u32; 4],
}

/// How much of what stands on the floor it shows, looking straight down; a
/// grazing look sees more, as a polished floor does.
const FLOOR_REFLECTION: f32 = 0.08;

/// The most of the last frames a pixel carries over when the view moves:
/// its own samples outweigh them from this many on.
pub const HISTORY: u32 = 16;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuNode {
    min: [f32; 3],
    first: u32,
    max: [f32; 3],
    count: u32,
}

/// A placing of a mesh, as `PtInstance` in the shader reads it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuInstance {
    world: [[f32; 4]; 3],
    local: [[f32; 4]; 3],
    root: u32,
    first: u32,
    pad: [u32; 2],
}

/// An affine map's rows, three of four: what the shader and the
/// acceleration structure both take.
fn rows(m: DAffine3) -> [[f32; 4]; 3] {
    let (c, t) = (m.matrix3, m.translation);
    [
        [c.x_axis.x, c.y_axis.x, c.z_axis.x, t.x],
        [c.x_axis.y, c.y_axis.y, c.z_axis.y, t.y],
        [c.x_axis.z, c.y_axis.z, c.z_axis.z, t.z],
    ]
    .map(|r| r.map(|v| v as f32))
}

/// What makes two meshes one shape, placed twice: the same slices, the same
/// surfaces on them.
#[derive(PartialEq, Eq, Hash)]
struct Shape {
    positions: (usize, usize),
    normals: usize,
    uvs: usize,
    colors: usize,
    indices: (usize, usize),
    surface: u32,
    runs: Vec<(u32, u32)>,
}

impl Shape {
    fn of(mesh: &PtMesh<'_>) -> Self {
        Self {
            positions: (mesh.positions.as_ptr() as usize, mesh.positions.len()),
            normals: mesh.normals.as_ptr() as usize,
            uvs: mesh.uvs.as_ptr() as usize,
            colors: mesh.colors.as_ptr() as usize,
            indices: (mesh.indices.as_ptr() as usize, mesh.indices.len()),
            surface: mesh.surface,
            runs: mesh.runs.to_vec(),
        }
    }
}

/// A run of the scene's vertices and triangles stored together: the
/// meshes placed once, in the world, or one mesh placed many times, in its
/// own space.
#[derive(Clone, Copy, Default)]
struct Stored {
    first_vertex: u32,
    vertices: u32,
    first_triangle: u32,
    triangles: u32,
}

/// The scene laid out for the shader: what [`lay_out`] makes of the meshes.
#[derive(Default)]
struct Layout {
    local: Vec<[f32; 4]>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<u32>,
    positions: Vec<Vec3>,
    normals: Vec<[f32; 4]>,
    triangles: Vec<[u32; 4]>,
    stored: Vec<Stored>,
    /// Each placing: which stored run, and where it goes.
    placings: Vec<(usize, DAffine3)>,
}

/// Sorts the meshes into stored runs and placings. Every mesh whose transform
/// is invertible is stored once in its own local space (deduplicated across
/// instances) and placed via its transform so moving or rotating any object
/// reuses its cached BLAS without rebuilding geometry; only singular
/// transforms are baked into world space.
fn lay_out(meshes: &[PtMesh<'_>]) -> Layout {
    let invertible = |m: &PtMesh<'_>| {
        let d = m.transform.matrix3.determinant();
        d.is_finite() && d.abs() > 1e-18 && m.transform.translation.is_finite()
    };
    let mut out = Layout::default();
    let append = |out: &mut Layout, mesh: &PtMesh<'_>, to: DAffine3| {
        let base = out.positions.len() as u32;
        let normal_matrix = to.matrix3.inverse().transpose();
        out.uvs.extend(
            (0..mesh.positions.len()).map(|i| mesh.uvs.get(i).copied().unwrap_or([0.0; 2])),
        );
        out.colors.extend(
            (0..mesh.positions.len()).map(|i| mesh.colors.get(i).copied().unwrap_or(u32::MAX)),
        );
        for (p, n) in mesh.positions.iter().zip(mesh.normals) {
            out.local.push([p[0], p[1], p[2], 1.0]);
            out.local.push([n.x, n.y, n.z, 0.0]);
            let w = to.transform_point3(glam::DVec3::from_array(p.map(|c| c as f64)));
            out.positions.push(w.as_vec3());
            let wn = (normal_matrix * n.as_dvec3()).normalize_or_zero().as_vec3();
            out.normals.push([wn.x, wn.y, wn.z, 0.0]);
        }
        // Positions without normals: the rest of the run, at the origin,
        // so the indices still land.
        for _ in mesh.normals.len()..mesh.positions.len() {
            out.local.push([0.0, 0.0, 0.0, 1.0]);
            out.local.push([0.0; 4]);
            out.positions.push(Vec3::ZERO);
            out.normals.push([0.0; 4]);
        }
        let mut run = 0;
        let mut surface = mesh.surface;
        for (k, t) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            while let Some(&(start, next)) = mesh.runs.get(run) {
                if start as usize > k * 3 {
                    break;
                }
                surface = next;
                run += 1;
            }
            out.triangles
                .push([base + t[0], base + t[1], base + t[2], surface]);
        }
    };
    let begin = |out: &Layout| Stored {
        first_vertex: out.positions.len() as u32,
        first_triangle: out.triangles.len() as u32,
        ..Default::default()
    };
    let end = |out: &Layout, mut s: Stored| {
        s.vertices = out.positions.len() as u32 - s.first_vertex;
        s.triangles = out.triangles.len() as u32 - s.first_triangle;
        s
    };
    let world = begin(&out);
    for mesh in meshes.iter().filter(|m| !invertible(m)) {
        append(&mut out, mesh, mesh.transform);
    }
    let world = end(&out, world);
    if world.triangles > 0 {
        out.stored.push(world);
        out.placings.push((0, DAffine3::IDENTITY));
    }
    let mut stored_as: std::collections::HashMap<Shape, usize> = std::collections::HashMap::new();
    for mesh in meshes.iter().filter(|m| invertible(m)) {
        let shape = Shape::of(mesh);
        let index = match stored_as.get(&shape) {
            Some(&i) => i,
            None => {
                let s = begin(&out);
                append(&mut out, mesh, DAffine3::IDENTITY);
                let s = end(&out, s);
                out.stored.push(s);
                stored_as.insert(shape, out.stored.len() - 1);
                out.stored.len() - 1
            }
        };
        if out.stored[index].triangles > 0 {
            out.placings.push((index, mesh.transform));
        }
    }
    out
}

/// The world box of a box seen through a placing: its eight corners moved.
fn placed_box(b: kreate_math::Aabb, m: DAffine3) -> kreate_math::Aabb {
    let mut out = kreate_math::Aabb::EMPTY;
    for k in 0..8 {
        let corner = Vec3::new(
            if k & 1 == 0 { b.min.x } else { b.max.x },
            if k & 2 == 0 { b.min.y } else { b.max.y },
            if k & 4 == 0 { b.min.z } else { b.max.z },
        );
        out = out.extend(m.transform_point3(corner.as_dvec3()).as_vec3());
    }
    out
}

/// What the device's ray tracing holds of the scene: the top-level TLAS placing
/// cached bottom-level acceleration structures owned by `PathTracer::hw_blas_cache`.
struct HardwareScene {
    top: wgpu::Tlas,
}

struct Scene {
    uvs: wgpu::Buffer,
    colors: wgpu::Buffer,
    colour_images: wgpu::TextureView,
    data_images: wgpu::TextureView,
    positions: wgpu::Buffer,
    normals: wgpu::Buffer,
    triangles: wgpu::Buffer,
    nodes: wgpu::Buffer,
    order: wgpu::Buffer,
    surfaces: wgpu::Buffer,
    /// The glowing triangles: each one's index and its place in the
    /// cumulative distribution.
    emitters: wgpu::Buffer,
    /// Every material's constants.
    values: wgpu::Buffer,
    /// Each vertex in its object's space: position, then normal.
    local: wgpu::Buffer,
    /// The placings: see `GpuInstance`.
    instances: wgpu::Buffer,
    /// The device's acceleration structure, where it traces with one.
    hardware: Option<HardwareScene>,
    layer_of: Vec<i32>,
    surface_count: usize,
    value_count: usize,
    emitter_count: u32,
    emitter_total: f32,
    /// The lowest point of the scene: where its floor is, when it is below
    /// the ground.
    lowest: f32,
    /// Content hash of uploaded `colour_images` / `data_images` so object
    /// transforms and material edits reuse GPU texture arrays without resampling.
    images_key: u64,
}

fn pack_surface_data(surfaces: &[PtSurface], layer_of: &[i32]) -> Vec<[f32; 4]> {
    let layer = |i: Option<usize>| i.and_then(|i| layer_of.get(i).copied()).unwrap_or(-1) as f32;
    let mut surface_data: Vec<[f32; 4]> = surfaces
        .iter()
        .flat_map(|s| {
            [
                [
                    s.base_color[0],
                    s.base_color[1],
                    s.base_color[2],
                    s.metallic,
                ],
                [
                    s.roughness,
                    layer(s.base_color_image),
                    layer(s.metallic_roughness_image),
                    s.transmission,
                ],
                [s.emission[0], s.emission[1], s.emission[2], s.ior.max(1.0)],
                [
                    if s.one_sided { 1.0 } else { 0.0 },
                    // One past the material, so zero is none.
                    s.material.map_or(0.0, |m| m as f32 + 1.0),
                    s.alpha_clip.clamp(0.0, 1.0),
                    if s.shadow_catcher { 1.0 } else { 0.0 },
                ],
                [
                    s.dispersion.clamp(0.0, 1.0),
                    if s.dispersion_abbe > 1.0 {
                        s.dispersion_abbe.clamp(10.0, 100.0)
                    } else {
                        55.0
                    },
                    0.0,
                    0.0,
                ],
            ]
        })
        .collect();
    if surface_data.is_empty() {
        surface_data.extend([
            [0.8, 0.8, 0.8, 0.0],
            [0.5, -1.0, -1.0, 0.0],
            [0.0, 0.0, 0.0, 1.5],
            [0.0; 4],
            [0.0, 55.0, 0.0, 0.0],
        ]);
    }
    surface_data
}

/// The glowing triangles, for the path tracer to aim at: each one's index
/// (its bits, in the first float), the cumulative distribution of area times
/// luminance (the second) and the placing it is seen through (its bits, the
/// third); and that weight's total. A mesh placed twice glows twice.
///
/// Picked in proportion to how much light each gives — a big bright panel
/// more often than a small dim one — and a point on the one picked uniformly,
/// so the probability of a point is luminance over the total, whatever the
/// triangle's size. The shader relies on that.
fn emitters_of(layout: &Layout, surfaces: &[PtSurface]) -> (Vec<[f32; 4]>, f32) {
    let luminance = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let glowing: Vec<Vec<(u32, f32)>> = layout
        .stored
        .iter()
        .map(|run| {
            (run.first_triangle..run.first_triangle + run.triangles)
                .filter_map(|i| {
                    let t = layout.triangles[i as usize];
                    let lum = luminance(surfaces.get(t[3] as usize)?.emission);
                    (lum > 0.0).then_some((i, lum))
                })
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    let mut total = 0.0f32;
    for (inst, &(run, to)) in layout.placings.iter().enumerate() {
        for &(i, lum) in &glowing[run] {
            let t = layout.triangles[i as usize];
            let [a, b, c] = [t[0], t[1], t[2]].map(|v| {
                to.transform_point3(layout.positions[v as usize].as_dvec3())
                    .as_vec3()
            });
            let area = 0.5 * (b - a).cross(c - a).length();
            if area.is_nan() || area <= 0.0 {
                continue;
            }
            total += area * lum;
            out.push([f32::from_bits(i), total, f32::from_bits(inst as u32), 0.0]);
        }
    }
    if total > 0.0 {
        for e in &mut out {
            e[1] /= total;
        }
    }
    (out, total)
}

/// Returns `true` when every triangle in `run` belongs to a strictly opaque
/// surface (no glass transmission, no alpha cut-out, no translucency) so the
/// hardware RT core can resolve hits without invoking shader candidate callbacks.
fn run_is_opaque(layout: &Layout, run: Stored, surfaces: &[PtSurface]) -> bool {
    let first = run.first_triangle as usize;
    let end = (first + run.triangles as usize).min(layout.triangles.len());
    layout.triangles[first..end].iter().all(|t| {
        surfaces
            .get(t[3] as usize)
            .is_none_or(|s| s.transmission <= 0.0 && s.alpha_clip <= 0.0 && !s.translucent)
    })
}

/// Builds (or updates) the device's acceleration structure over the placings:
/// caches bottom-level acceleration structures by `(geometry_hash, opaque)` so
/// object transforms and material edits rebuild only the top-level TLAS, and
/// marks strictly opaque meshes with `OPAQUE` so rays resolve inside fixed-
/// function RT hardware without returning to `rayQueryProceed`.
fn build_hardware(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &Layout,
    run_keys: &[u64],
    surfaces: &[PtSurface],
    cache: &mut std::collections::HashMap<(u64, bool), wgpu::Blas>,
) -> HardwareScene {
    use wgpu::util::DeviceExt;
    let run_cache_keys: Vec<Option<(u64, bool)>> = layout
        .stored
        .iter()
        .zip(run_keys)
        .map(|(&run, &key)| {
            (run.triangles > 0).then(|| (key, run_is_opaque(layout, run, surfaces)))
        })
        .collect();

    // Determine which stored runs are cache misses and need a GPU BLAS build.
    let mut miss_runs: Vec<(usize, (u64, bool))> = Vec::new();
    let mut seen_misses = std::collections::HashSet::new();
    for (run_i, key) in run_cache_keys.iter().enumerate() {
        if let Some(k) = *key {
            if !cache.contains_key(&k) && seen_misses.insert(k) {
                miss_runs.push((run_i, k));
            }
        }
    }

    // Only allocate BLAS build input buffers and create BLAS objects for misses.
    let mut miss_sizes: Vec<((u64, bool), usize, wgpu::BlasTriangleGeometrySizeDescriptor)> =
        Vec::with_capacity(miss_runs.len());
    let mut miss_vertices: Vec<[f32; 3]> = Vec::new();
    let mut miss_indices: Vec<u32> = Vec::new();
    let mut miss_offsets: Vec<(u32, u32)> = Vec::with_capacity(miss_runs.len());
    for &(run_i, k @ (_, opaque)) in &miss_runs {
        let run = layout.stored[run_i];
        let v_base = miss_vertices.len() as u32;
        let i_base = miss_indices.len() as u32;
        let v0 = run.first_vertex as usize;
        let v1 = (v0 + run.vertices as usize).min(layout.positions.len());
        miss_vertices.extend(layout.positions[v0..v1].iter().map(|p| p.to_array()));
        let t0 = run.first_triangle as usize;
        let t1 = (t0 + run.triangles as usize).min(layout.triangles.len());
        for t in &layout.triangles[t0..t1] {
            miss_indices.extend([t[0], t[1], t[2]].map(|v| v - run.first_vertex));
        }
        let flags = if opaque {
            wgpu::AccelerationStructureGeometryFlags::OPAQUE
        } else {
            wgpu::AccelerationStructureGeometryFlags::empty()
        };
        let size = wgpu::BlasTriangleGeometrySizeDescriptor {
            vertex_format: wgpu::VertexFormat::Float32x3,
            vertex_count: run.vertices,
            index_format: Some(wgpu::IndexFormat::Uint32),
            index_count: Some(run.triangles * 3),
            flags,
        };
        let blas = device.create_blas(
            &wgpu::CreateBlasDescriptor {
                label: Some("path trace mesh"),
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::Build,
            },
            wgpu::BlasGeometrySizeDescriptors::Triangles {
                descriptors: vec![size.clone()],
            },
        );
        cache.insert(k, blas);
        miss_offsets.push((v_base, i_base));
        miss_sizes.push((k, miss_offsets.len() - 1, size));
    }

    // Evict BLASes that are no longer referenced by any active run.
    let active_keys: std::collections::HashSet<(u64, bool)> =
        run_cache_keys.iter().flatten().copied().collect();
    if cache.len() > active_keys.len() {
        cache.retain(|k, _| active_keys.contains(k));
    }

    let mut top = device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("path trace scene"),
        max_instances: layout.placings.len().max(1) as u32,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    });
    for (i, &(run, to)) in layout.placings.iter().enumerate() {
        if let (Some(slot), Some(key)) = (top.get_mut_single(i), run_cache_keys[run]) {
            if let Some(blas) = cache.get(&key) {
                *slot = Some(wgpu::TlasInstance::new(
                    blas,
                    rows(to).concat().try_into().unwrap_or([0.0; 12]),
                    i as u32,
                    0xff,
                ));
            }
        }
    }

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("path trace scene build"),
    });
    if !miss_sizes.is_empty() {
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("path trace build positions"),
            contents: bytemuck::cast_slice(&miss_vertices),
            usage: wgpu::BufferUsages::BLAS_INPUT,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("path trace build indices"),
            contents: bytemuck::cast_slice(&miss_indices),
            usage: wgpu::BufferUsages::BLAS_INPUT,
        });
        let builds: Vec<wgpu::BlasBuildEntry<'_>> = miss_sizes
            .iter()
            .filter_map(|(key, off_idx, size)| {
                let blas = cache.get(key)?;
                let (v_base, i_base) = miss_offsets[*off_idx];
                Some(wgpu::BlasBuildEntry {
                    blas,
                    geometry: wgpu::BlasGeometries::TriangleGeometries(vec![
                        wgpu::BlasTriangleGeometry {
                            size,
                            vertex_buffer: &vertices,
                            first_vertex: v_base,
                            vertex_stride: 12,
                            index_buffer: Some(&indices),
                            first_index: Some(i_base),
                            transform_buffer: None,
                            transform_buffer_offset: None,
                        },
                    ]),
                })
            })
            .collect();
        encoder.build_acceleration_structures(builds.iter(), [&top]);
    } else {
        encoder.build_acceleration_structures(std::iter::empty(), [&top]);
    }
    queue.submit([encoder.finish()]);
    HardwareScene { top }
}

/// Maximum path-tracing samples batched into one command encoder submission.
pub const MAX_BATCH: u32 = 8;

pub struct PathTracer {
    /// The environment's importance map (see `environment::ImportanceMap`),
    /// or one zero when there is none; and its columns and rows.
    env_map: wgpu::Buffer,
    env_size: Option<(u32, u32)>,
    trace: wgpu::ComputePipeline,
    trace_layout: wgpu::PipelineLayout,
    /// The materials' code the trace pipeline was built with: a scene with
    /// other code rebuilds it, one with the same keeps it.
    trace_code: (String, u32),
    resolve: wgpu::RenderPipeline,
    scene_layout: wgpu::BindGroupLayout,
    resolve_layout: wgpu::BindGroupLayout,
    image_sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    /// Staging buffer holding up to `MAX_BATCH` sequential `Params` blocks
    /// copied into `params` before each compute dispatch when batching.
    batch_params: wgpu::Buffer,
    batch_count: u32,
    resolve_params: wgpu::Buffer,
    scene: Option<Scene>,
    sum: wgpu::Buffer,
    sum_pixels: u32,
    /// Incremented whenever `sum`/`aux` are reallocated so cached denoiser
    /// bind groups know when to rebind.
    fb_generation: u64,
    /// Per pixel: where its first hit is and whether it has one, that hit's
    /// normal, and the mean carried over from the frames before with how
    /// many frames it stands for. See [`HISTORY`].
    aux: wgpu::Buffer,
    /// The last frame's sum and then its `aux`, copied when the view moves.
    prev: wgpu::Buffer,
    /// The view the sum was traced through: clip from eye-relative world,
    /// and the eye.
    previous: Option<(Mat4, glam::DVec3)>,
    /// Whether the sum is of the scene as it stands — false once the scene,
    /// its lights or its size change, when nothing may be carried over.
    history_ok: bool,
    /// This sample carries the last frame's mean over.
    reproject_now: bool,
    scene_bind: Option<wgpu::BindGroup>,
    resolve_bind: Option<wgpu::BindGroup>,
    size: (u32, u32),
    sample: u32,
    /// Adaptive sampling: a pixel stops taking samples once the standard
    /// error of its mean is under this fraction of the mean. Zero traces
    /// every pixel every sample.
    pub noise_threshold: f32,
    /// How many times a path bounces before it stops.
    pub max_bounces: u32,
    /// A floor under the scene that catches its shadows and, faintly, its
    /// reflections, and is otherwise the backdrop: a product shot's. At the
    /// ground, or under the scene when it reaches below.
    pub ground: bool,
    /// Film Transparent: leave background rays at alpha = 0.
    pub transparent_background: bool,
    /// Optional sub-region tile `[offset_x, offset_y, full_w, full_h]`.
    pub tile: Option<[u32; 4]>,
    /// A baked gas the paths travel through: group 1.
    volume: PtVolumeGpu,
    /// The rays are asked of the device's ray tracing, not walked in the
    /// shader.
    hardware: bool,
    /// Per-mesh bottom-level BVH cache keyed by geometry content hash so
    /// moving/rotating objects or tweaking materials reuses unchanged BLASes.
    blas_cache: std::collections::HashMap<u64, kreate_math::Bvh>,
    /// Cached hardware ray-tracing BLASes keyed by `(geometry_hash, opaque)`.
    hw_blas_cache: std::collections::HashMap<(u64, bool), wgpu::Blas>,
}

/// One gas's parameters, as `PtVolume` in the shader reads them.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct PtVolumeItem {
    lo: [f32; 4],
    hi: [f32; 4],
    color: [f32; 4],
    detail: [f32; 4],
    cells: [u32; 4],
}

/// The most gases the path tracer travels through at once.
pub const MAX_VOLUMES: usize = 4;

/// `PtVolumes` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct PtVolumeParams {
    info: [u32; 4],
    atlas: [f32; 4],
    items: [PtVolumeItem; MAX_VOLUMES],
}

/// The cells a flame can glow in and each one's running share of the glow,
/// for aiming at it: `[index as bits, share]`. A cell counts when any cell
/// beside it burns — the grid is read smoothly, so the glow reaches a cell
/// past the last that burns, and a cell never chosen where there is glow
/// would be light never found.
#[cfg(test)]
fn flame_cells(flame: &[u8], cells: [u32; 3]) -> Vec<[f32; 2]> {
    running_shares(flame_weights(flame, cells, 0))
}

/// Weighted cells as `[index as bits, running share]`, the last share one.
fn running_shares(weights: Vec<(u32, f64)>) -> Vec<[f32; 2]> {
    let total: f64 = weights.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let mut running = 0.0;
    weights
        .into_iter()
        .map(|(i, w)| {
            running += w;
            [f32::from_bits(i), (running / total) as f32]
        })
        .collect()
}

/// Each cell a flame can glow in, tagged with which gas in its top three
/// bits, and how brightly: see `flame_cells`.
fn flame_weights(flame: &[u8], cells: [u32; 3], gas: u32) -> Vec<(u32, f64)> {
    let [nx, ny, nz] = cells.map(|c| c as usize);
    let at = |i: usize, j: usize, k: usize| flame[(k * ny + j) * nx + i];
    let mut out = Vec::new();
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let mut most = 0u8;
                for c in 0..27 {
                    let (a, b, d) = (c % 3, (c / 3) % 3, c / 9);
                    let (x, y, z) = (i + a, j + b, k + d);
                    if x >= 1 && y >= 1 && z >= 1 && x <= nx && y <= ny && z <= nz {
                        most = most.max(at(x - 1, y - 1, z - 1));
                    }
                }
                if most > 0 {
                    let f = most as f64 / 255.0;
                    // As bright as it glows: the ramp brightens with the flame.
                    out.push((((k * ny + j) * nx + i) as u32 | (gas << 29), f * f));
                }
            }
        }
    }
    out
}

struct PtVolumeGpu {
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// Every gas's grid, stacked along Z.
    grid: wgpu::Texture,
    /// The stack's size, and each gas's cells in it.
    atlas: [u32; 3],
    cells: Vec<[u32; 3]>,
    /// What each gas's bytes were: one that is the same is not uploaded
    /// again.
    held: Vec<Option<std::sync::Arc<[u8]>>>,
    bind: wgpu::BindGroup,
    last: PtVolumeParams,
    /// `flame_cells`, and how many.
    flame: wgpu::Buffer,
    flame_count: u32,
}

impl PtVolumeGpu {
    fn new(device: &wgpu::Device) -> Self {
        let c = wgpu::ShaderStages::COMPUTE;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path trace volume"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: c,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: c,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: c,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: c,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("path trace volume params"),
            size: std::mem::size_of::<PtVolumeParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("path trace volume"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // An empty grid of one cell until there is a gas: the group is
        // always bound, and `lo.w` of zero says there is nothing in it.
        let atlas = [1, 1, 1];
        let grid = Self::grid(device, atlas);
        let flame = Self::flame_buffer(device, &[]);
        let bind = Self::bind(device, &layout, &params, &grid, &sampler, &flame);
        Self {
            layout,
            params,
            sampler,
            grid,
            atlas,
            cells: Vec::new(),
            held: Vec::new(),
            bind,
            last: PtVolumeParams::default(),
            flame,
            flame_count: 0,
        }
    }

    fn flame_buffer(device: &wgpu::Device, cells: &[[f32; 2]]) -> wgpu::Buffer {
        let one = [[0.0f32; 2]];
        let cells = if cells.is_empty() { &one[..] } else { cells };
        wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("path trace flame cells"),
                contents: bytemuck::cast_slice(cells),
                usage: wgpu::BufferUsages::STORAGE,
            },
        )
    }

    fn grid(device: &wgpu::Device, cells: [u32; 3]) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path trace volume grid"),
            size: wgpu::Extent3d {
                width: cells[0],
                height: cells[1],
                depth_or_array_layers: cells[2],
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    fn bind(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        params: &wgpu::Buffer,
        grid: &wgpu::Texture,
        sampler: &wgpu::Sampler,
        flame: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let view = grid.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path trace volume"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: flame.as_entire_binding(),
                },
            ],
        })
    }
}

impl PathTracer {
    /// `shading` is the layout of the shading library's group: the tracer
    /// reads the lights and the environment through it.
    pub fn new(device: &wgpu::Device, shading: &wgpu::BindGroupLayout) -> Self {
        Self::new_tracing(device, shading, ray_queries_on(device))
    }

    /// As [`PathTracer::new`], told whether to trace with the device's ray
    /// queries — which it must have — or the shader's own walk.
    pub fn new_tracing(
        device: &wgpu::Device,
        shading: &wgpu::BindGroupLayout,
        hardware: bool,
    ) -> Self {
        let hardware = hardware
            && device
                .features()
                .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY);
        let storage = |binding: u32, read_only: bool, visibility: wgpu::ShaderStages| {
            wgpu::BindGroupLayoutEntry {
                binding,
                visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }
        };
        let uniform = |binding: u32, visibility: wgpu::ShaderStages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let c = wgpu::ShaderStages::COMPUTE;
        let volume = PtVolumeGpu::new(device);
        let scene_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path trace scene"),
            entries: &[
                uniform(0, c),
                storage(1, true, c),
                storage(2, true, c),
                storage(3, true, c),
                storage(4, true, c),
                storage(5, true, c),
                storage(6, true, c),
                storage(7, false, c),
                storage(8, true, c),
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: c,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: c,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: c,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                storage(12, true, c),
                storage(13, true, c),
                storage(14, true, c),
                storage(15, true, c),
                storage(16, true, c),
                storage(17, false, c),
                storage(18, true, c),
                storage(19, true, c),
            ]
            .into_iter()
            .chain(hardware.then_some(wgpu::BindGroupLayoutEntry {
                binding: 20,
                visibility: c,
                ty: wgpu::BindingType::AccelerationStructure {
                    vertex_return: false,
                },
                count: None,
            }))
            .collect::<Vec<_>>(),
        });
        let trace_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("path trace"),
            bind_group_layouts: &[Some(&scene_layout), Some(&volume.layout), Some(shading)],
            immediate_size: 0,
        });
        let trace = Self::trace_pipeline(device, &trace_layout, &source("", 0, hardware));

        let f = wgpu::ShaderStages::FRAGMENT;
        let resolve_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path trace resolve"),
            entries: &[storage(0, true, f), uniform(1, f), storage(2, true, f)],
        });
        let resolve_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("path trace resolve"),
            source: wgpu::ShaderSource::Wgsl(resolve_source().into()),
        });
        let resolve_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("path trace resolve"),
                bind_group_layouts: &[Some(&resolve_layout)],
                immediate_size: 0,
            });
        let resolve = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("path trace resolve"),
            layout: Some(&resolve_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &resolve_module,
                entry_point: Some("resolve_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &resolve_module,
                entry_point: Some("resolve_fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::display::HDR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let params = buffer(
            "path trace params",
            std::mem::size_of::<Params>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let batch_params = buffer(
            "path trace batch params",
            std::mem::size_of::<Params>() as u64 * MAX_BATCH as u64,
            wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        );
        let resolve_params = buffer(
            "path trace resolve params",
            16,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let per_pixel = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        let sum = buffer("path trace sum", 32, per_pixel);
        let aux = buffer("path trace aux", (PT_AUX_STRIDE * 16) as u64, per_pixel);
        let prev = buffer(
            "path trace previous",
            ((2 + PT_AUX_STRIDE) * 16) as u64,
            per_pixel,
        );
        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("path trace images"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            // Between mips too: a texture far off or seen edge on is its
            // mean, not a shimmer of whichever texels a ray lands on.
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let env_map = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("path trace environment map"),
                contents: &[0u8; 16],
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        Self {
            env_map,
            env_size: None,
            image_sampler,
            trace,
            trace_layout,
            trace_code: (String::new(), 0),
            resolve,
            scene_layout,
            resolve_layout,
            params,
            batch_params,
            batch_count: 1,
            resolve_params,
            scene: None,
            sum,
            sum_pixels: 1,
            fb_generation: 0,
            aux,
            prev,
            previous: None,
            history_ok: false,
            reproject_now: false,
            scene_bind: None,
            resolve_bind: None,
            size: (0, 0),
            sample: 0,
            ground: false,
            transparent_background: false,
            tile: None,
            noise_threshold: 0.01,
            max_bounces: 4,
            volume,
            hardware,
            blas_cache: std::collections::HashMap::new(),
            hw_blas_cache: std::collections::HashMap::new(),
        }
    }

    /// Whether the rays are asked of the device's ray tracing.
    pub fn traces_in_hardware(&self) -> bool {
        self.hardware
    }

    /// The gases the paths travel through — the first `MAX_VOLUMES` — or
    /// none. A grid is uploaded when it is a new one; whether anything
    /// changed is the answer, for the caller to start the sum again.
    pub fn set_volumes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volumes: &[crate::volume::VolumeData<'_>],
    ) -> bool {
        let v = &mut self.volume;
        let volumes: Vec<&crate::volume::VolumeData<'_>> = volumes
            .iter()
            .filter(|d| {
                let count = d.cells.iter().map(|c| *c as usize).product::<usize>();
                !d.cells.contains(&0) && d.smoke.len() == count && d.flame.len() == count
            })
            .take(MAX_VOLUMES)
            .collect();
        let cells: Vec<[u32; 3]> = volumes.iter().map(|d| d.cells).collect();
        let mut changed = false;
        // A new stack when the gases' sizes change: as wide and deep as the
        // widest, as tall as all of them.
        if cells != v.cells {
            v.atlas = [
                cells.iter().map(|c| c[0]).max().unwrap_or(1).max(1),
                cells.iter().map(|c| c[1]).max().unwrap_or(1).max(1),
                cells.iter().map(|c| c[2]).sum::<u32>().max(1),
            ];
            v.grid = PtVolumeGpu::grid(device, v.atlas);
            v.cells = cells;
            v.held = vec![None; volumes.len()];
            changed = true;
        }
        let mut layer = 0;
        let mut regrid = changed;
        let mut first_layer = Vec::with_capacity(volumes.len());
        for (i, data) in volumes.iter().enumerate() {
            first_layer.push(layer);
            if !crate::volume::is_held(&v.held[i], data.smoke) {
                let (nx, ny, nz) = (
                    data.cells[0] as usize,
                    data.cells[1] as usize,
                    data.cells[2] as usize,
                );
                let (bx, by, bz) = (nx.div_ceil(4), ny.div_ceil(4), nz.div_ceil(4));
                let mut block_max = vec![0u8; bx * by * bz];
                for z in 0..nz {
                    for y in 0..ny {
                        for x in 0..nx {
                            let s = data.smoke[(z * ny + y) * nx + x];
                            let bi = ((z / 4) * by + (y / 4)) * bx + (x / 4);
                            if s > block_max[bi] {
                                block_max[bi] = s;
                            }
                        }
                    }
                }
                // 1-supervoxel 3D dilation so trilinear filtering and detail
                // wisps never exceed the local majorant across block borders.
                let mut dilated = vec![0u8; bx * by * bz];
                for z in 0..bz {
                    for y in 0..by {
                        for x in 0..bx {
                            let mut m = 0u8;
                            for dz in z.saturating_sub(1)..=(z + 1).min(bz - 1) {
                                for dy in y.saturating_sub(1)..=(y + 1).min(by - 1) {
                                    for dx in x.saturating_sub(1)..=(x + 1).min(bx - 1) {
                                        m = m.max(block_max[(dz * by + dy) * bx + dx]);
                                    }
                                }
                            }
                            dilated[(z * by + y) * bx + x] = m;
                        }
                    }
                }
                let mut bytes = Vec::with_capacity(data.smoke.len() * 8);
                for z in 0..nz {
                    for y in 0..ny {
                        for x in 0..nx {
                            let idx = (z * ny + y) * nx + x;
                            let bi = ((z / 4) * by + (y / 4)) * bx + (x / 4);
                            let r = f32::from(data.smoke[idx]) / 255.0;
                            let g = f32::from(data.flame[idx]) / 255.0;
                            let b = f32::from(dilated[bi]) / 255.0;
                            for val in [r, g, b, 1.0f32] {
                                bytes.extend_from_slice(&half::f16::from_f32(val).to_le_bytes());
                            }
                        }
                    }
                }
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &v.grid,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(data.cells[0] * 8),
                        rows_per_image: Some(data.cells[1]),
                    },
                    wgpu::Extent3d {
                        width: data.cells[0],
                        height: data.cells[1],
                        depth_or_array_layers: data.cells[2],
                    },
                );
                v.held[i] = Some(data.smoke.clone());
                regrid = true;
            }
            layer += data.cells[2];
        }
        if regrid {
            let weights = volumes
                .iter()
                .enumerate()
                .flat_map(|(i, d)| flame_weights(d.flame, d.cells, i as u32))
                .collect();
            let shares = running_shares(weights);
            v.flame_count = shares.len() as u32;
            v.flame = PtVolumeGpu::flame_buffer(device, &shares);
            v.bind = PtVolumeGpu::bind(device, &v.layout, &v.params, &v.grid, &v.sampler, &v.flame);
            changed = true;
        }
        // As thick as the raster view draws it, so the two agree.
        let thick = crate::volume::THICKNESS;
        let mut params = PtVolumeParams {
            info: [volumes.len() as u32, v.flame_count, 0, 0],
            atlas: [v.atlas[0] as f32, v.atlas[1] as f32, v.atlas[2] as f32, 0.0],
            ..Default::default()
        };
        for (i, data) in volumes.iter().enumerate() {
            let size = data.max - data.min;
            let cell = (size.x / data.cells[0] as f64)
                .min(size.y / data.cells[1] as f64)
                .min(size.z / data.cells[2] as f64);
            let detail = data.detail.clamp(0.0, 1.0);
            params.items[i] = PtVolumeItem {
                lo: [data.min.x as f32, data.min.y as f32, data.min.z as f32, 1.0],
                hi: [
                    data.max.x as f32,
                    data.max.y as f32,
                    data.max.z as f32,
                    thick,
                ],
                color: [
                    data.smoke_color[0],
                    data.smoke_color[1],
                    data.smoke_color[2],
                    crate::volume::GLOW,
                ],
                detail: [
                    detail,
                    (1.0 / (cell * 2.0)) as f32,
                    data.time,
                    thick * (1.0 + detail),
                ],
                cells: [data.cells[0], data.cells[1], data.cells[2], first_layer[i]],
            };
        }
        if params != v.last {
            queue.write_buffer(&v.params, 0, bytemuck::bytes_of(&params));
            v.last = params;
            changed = true;
        }
        changed
    }

    fn trace_pipeline(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        source: &str,
    ) -> wgpu::ComputePipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("path trace"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("path trace"),
            layout: Some(layout),
            module: &module,
            entry_point: Some("pt_main"),
            compilation_options: Default::default(),
            cache: None,
        })
    }

    /// Whether a scene has been handed over.
    pub fn has_scene(&self) -> bool {
        self.scene.is_some()
    }

    /// Hands over the scene: its meshes, placed, and the surfaces they name.
    /// Builds the BVH, which is the part that costs; done when the scene
    /// changes, not when the camera does.
    ///
    /// Each image goes to a layer of the array its kind goes in, in the order
    /// given, each array counting its own: what `materials` was told.
    #[allow(clippy::too_many_arguments)]
    pub fn set_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: &[PtMesh<'_>],
        surfaces: &[PtSurface],
        images: &[PtImage<'_>],
        materials: &PtMaterials<'_>,
    ) {
        if (materials.code, materials.count) != (self.trace_code.0.as_str(), self.trace_code.1) {
            self.trace = Self::trace_pipeline(
                device,
                &self.trace_layout,
                &source(materials.code, materials.count, self.hardware),
            );
            self.trace_code = (materials.code.to_string(), materials.count);
        }
        let layout = lay_out(meshes);
        let indices: Vec<[u32; 3]> = layout
            .triangles
            .iter()
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        // Position-independent geometry content hash per stored run so adding,
        // removing, or moving other meshes never invalidates unchanged BLASes.
        use rayon::prelude::*;
        let run_keys: Vec<u64> = layout
            .stored
            .iter()
            .map(|run| {
                let mut h: u64 = 0xcbf29ce484222325;
                let mix = |h: &mut u64, v: u64| {
                    *h ^= v;
                    *h = h.wrapping_mul(0x100000001b3);
                };
                mix(&mut h, run.vertices as u64);
                mix(&mut h, run.triangles as u64);
                let v0 = run.first_vertex as usize;
                let v1 = (v0 + run.vertices as usize).min(layout.positions.len());
                for p in &layout.positions[v0..v1] {
                    mix(&mut h, p.x.to_bits() as u64);
                    mix(&mut h, p.y.to_bits() as u64);
                    mix(&mut h, p.z.to_bits() as u64);
                }
                let t0 = run.first_triangle as usize;
                let t1 = (t0 + run.triangles as usize).min(indices.len());
                for tri in &indices[t0..t1] {
                    let a = (tri[0] - run.first_vertex) as u64;
                    let b = (tri[1] - run.first_vertex) as u64;
                    let c = (tri[2] - run.first_vertex) as u64;
                    mix(&mut h, a | (b << 21) | (c << 42));
                }
                h
            })
            .collect();

        // Hardware ray queries trace `wgpu::Tlas` directly and never read
        // `pt_nodes`/`pt_order`, so skip all CPU BVH2 builds when hardware RT
        // is enabled.
        let (layout, nodes, order, roots) = if self.hardware {
            let placings: Vec<(usize, DAffine3)> = layout
                .placings
                .iter()
                .copied()
                .filter(|&(run, _)| layout.stored[run].triangles > 0)
                .collect();
            let dummy_node = GpuNode {
                min: [f32::MAX; 3],
                first: 0,
                max: [f32::MAX; 3],
                count: 0,
            };
            let roots = vec![0u32; layout.stored.len()];
            (
                Layout { placings, ..layout },
                vec![dummy_node],
                vec![0u32],
                roots,
            )
        } else {
            let mut misses: Vec<(usize, u64)> = Vec::new();
            let mut seen_misses = std::collections::HashSet::new();
            for (i, &k) in run_keys.iter().enumerate() {
                if !self.blas_cache.contains_key(&k) && seen_misses.insert(k) {
                    misses.push((i, k));
                }
            }
            if !misses.is_empty() {
                let built: Vec<(u64, kreate_math::Bvh)> = misses
                    .par_iter()
                    .map(|&(run_i, key)| {
                        let run = layout.stored[run_i];
                        let v0 = run.first_vertex as usize;
                        let v1 = (v0 + run.vertices as usize).min(layout.positions.len());
                        let t0 = run.first_triangle as usize;
                        let t1 = (t0 + run.triangles as usize).min(indices.len());
                        let local_tris: Vec<[u32; 3]> = indices[t0..t1]
                            .iter()
                            .map(|t| {
                                [
                                    t[0] - run.first_vertex,
                                    t[1] - run.first_vertex,
                                    t[2] - run.first_vertex,
                                ]
                            })
                            .collect();
                        let bvh = kreate_math::Bvh::build(&layout.positions[v0..v1], &local_tris);
                        (key, bvh)
                    })
                    .collect();
                for (k, bvh) in built {
                    self.blas_cache.insert(k, bvh);
                }
            }
            // Evict stale BLAS entries from removed/edited meshes so memory stays bounded.
            if self.blas_cache.len() > run_keys.len() {
                let active: std::collections::HashSet<u64> = run_keys.iter().copied().collect();
                self.blas_cache.retain(|k, _| active.contains(k));
            }
            let trees: Vec<&kreate_math::Bvh> = run_keys
                .iter()
                .map(|k| self.blas_cache.get(k).expect("cached above"))
                .collect();
            // The placings a ray can meet: the ones whose run has a tree.
            let placings: Vec<(usize, DAffine3)> = layout
                .placings
                .iter()
                .copied()
                .filter(|&(run, _)| !trees[run].is_empty())
                .collect();
            let layout = Layout { placings, ..layout };
            let top = kreate_math::Bvh::build_boxes(
                &layout
                    .placings
                    .iter()
                    .map(|&(run, to)| placed_box(trees[run].bounds(), to))
                    .collect::<Vec<_>>(),
            );
            let node = |(b, first, count): (kreate_math::Aabb, u32, u32)| GpuNode {
                min: b.min.to_array(),
                first,
                max: b.max.to_array(),
                count,
            };
            // The placings' tree first, its root the walk's start; then each
            // run's, its links moved to where it lands.
            let mut nodes: Vec<GpuNode> = top.flat_nodes().into_iter().map(node).collect();
            let mut order = top.order().to_vec();
            // An empty scene still binds: one node that nothing enters.
            if nodes.is_empty() {
                // Far off, not inside out: the box test takes its corners in
                // either order, and `[1, -1]` was the unit cube at the origin.
                nodes.push(GpuNode {
                    min: [f32::MAX; 3],
                    first: 0,
                    max: [f32::MAX; 3],
                    count: 0,
                });
            }
            let mut roots = Vec::with_capacity(trees.len());
            for (run, tree) in layout.stored.iter().zip(&trees) {
                let (node_base, order_base) = (nodes.len() as u32, order.len() as u32);
                roots.push(node_base);
                nodes.extend(tree.flat_nodes().into_iter().map(|n| {
                    let mut n = node(n);
                    n.first += if n.count > 0 { order_base } else { node_base };
                    n
                }));
                order.extend(tree.order().iter().map(|i| i + run.first_triangle));
            }
            if order.is_empty() {
                order.push(0);
            }
            (layout, nodes, order, roots)
        };
        let mut instances: Vec<GpuInstance> = layout
            .placings
            .iter()
            .map(|&(run, to)| GpuInstance {
                world: rows(to),
                local: rows(to.inverse()),
                root: roots[run],
                first: layout.stored[run].first_triangle,
                pad: [0; 2],
            })
            .collect();
        if instances.is_empty() {
            instances.push(GpuInstance {
                world: rows(DAffine3::IDENTITY),
                local: rows(DAffine3::IDENTITY),
                root: 0,
                first: 0,
                pad: [0; 2],
            });
        }
        // Fingerprint the scene's images so transforming objects or editing
        // material constants reuses the already-uploaded GPU texture arrays
        // without CPU resampling or mipmap rebuilds.
        let images_key = {
            let mut h: u64 = 0xcbf29ce484222325;
            let mix = |h: &mut u64, v: u64| {
                *h ^= v;
                *h = h.wrapping_mul(0x100000001b3);
            };
            mix(&mut h, images.len() as u64);
            for img in images {
                mix(&mut h, img.width as u64);
                mix(&mut h, img.height as u64);
                mix(&mut h, u64::from(img.color));
                mix(&mut h, img.pixels.len() as u64);
                // Sample up to 64 evenly spaced 4-byte texels so in-place
                // texture painting invalidates the cache immediately.
                let n = img.pixels.len();
                let step = (n / 256).max(4);
                let mut i = 0usize;
                while i + 4 <= n {
                    let word = u32::from_le_bytes([
                        img.pixels[i],
                        img.pixels[i + 1],
                        img.pixels[i + 2],
                        img.pixels[i + 3],
                    ]);
                    mix(&mut h, word as u64);
                    i += step;
                }
            }
            h
        };
        let prev_scene = self.scene.take();
        let (colour_images, data_images, layer_of) = match prev_scene {
            Some(prev) if prev.images_key == images_key => {
                (prev.colour_images, prev.data_images, prev.layer_of)
            }
            _ => {
                let mut colour_layers: Vec<Vec<u8>> = Vec::new();
                let mut data_layers: Vec<Vec<u8>> = Vec::new();
                let mut layer_of: Vec<i32> = Vec::with_capacity(images.len());
                let colour_size =
                    layer_size(&images.iter().filter(|i| i.color).collect::<Vec<_>>());
                let data_size = layer_size(&images.iter().filter(|i| !i.color).collect::<Vec<_>>());
                for image in images {
                    let pixels = resample(image, if image.color { colour_size } else { data_size });
                    if image.color {
                        layer_of.push(colour_layers.len() as i32);
                        colour_layers.push(pixels);
                    } else {
                        layer_of.push(data_layers.len() as i32);
                        data_layers.push(pixels);
                    }
                }
                let array = |label, format, layers: &[Vec<u8>], size: u32| {
                    let count = layers.len().max(1) as u32;
                    let size = if layers.is_empty() { 4 } else { size };
                    let mips = mip_count(size);
                    let texture = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: size,
                            height: size,
                            depth_or_array_layers: count,
                        },
                        mip_level_count: mips,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    for (i, pixels) in layers.iter().enumerate() {
                        let chain = std::iter::once(pixels.clone()).chain(mips_of(pixels, size));
                        for (level, texels) in chain.enumerate() {
                            let side = (size >> level).max(1);
                            queue.write_texture(
                                wgpu::TexelCopyTextureInfo {
                                    texture: &texture,
                                    mip_level: level as u32,
                                    origin: wgpu::Origin3d {
                                        x: 0,
                                        y: 0,
                                        z: i as u32,
                                    },
                                    aspect: wgpu::TextureAspect::All,
                                },
                                &texels,
                                wgpu::TexelCopyBufferLayout {
                                    offset: 0,
                                    bytes_per_row: Some(side * 4),
                                    rows_per_image: Some(side),
                                },
                                wgpu::Extent3d {
                                    width: side,
                                    height: side,
                                    depth_or_array_layers: 1,
                                },
                            );
                        }
                    }
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2Array),
                        ..Default::default()
                    })
                };
                let colour_images = array(
                    "path trace colour images",
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    &colour_layers,
                    colour_size,
                );
                let data_images = array(
                    "path trace data images",
                    wgpu::TextureFormat::Rgba8Unorm,
                    &data_layers,
                    data_size,
                );
                (colour_images, data_images, layer_of)
            }
        };
        let surface_data = pack_surface_data(surfaces, &layer_of);
        let (emitter_data, emitter_total) = emitters_of(&layout, surfaces);
        let emitter_count = emitter_data.len() as u32;
        // The lowest point, for where the floor goes when the scene reaches
        // below the ground.
        let lowest = layout
            .placings
            .iter()
            .flat_map(|&(run, to)| {
                let run = layout.stored[run];
                let row = to.matrix3.row(2);
                layout.positions
                    [run.first_vertex as usize..(run.first_vertex + run.vertices) as usize]
                    .iter()
                    .map(move |p| (row.dot(p.as_dvec3()) + to.translation.z) as f32)
            })
            .fold(f32::INFINITY, f32::min);
        let hardware = self.hardware.then(|| {
            build_hardware(
                device,
                queue,
                &layout,
                &run_keys,
                surfaces,
                &mut self.hw_blas_cache,
            )
        });
        let Layout {
            local,
            uvs,
            colors,
            positions,
            normals,
            triangles,
            ..
        } = layout;
        let positions: Vec<[f32; 4]> = positions.iter().map(|p| [p.x, p.y, p.z, 1.0]).collect();
        let upload_with = |label, bytes: &[u8], extra: wgpu::BufferUsages| {
            let bytes = if bytes.is_empty() {
                &[0u8; 16][..]
            } else {
                bytes
            };
            wgpu::util::DeviceExt::create_buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytes,
                    usage: wgpu::BufferUsages::STORAGE | extra,
                },
            )
        };
        let upload = |label, bytes: &[u8]| upload_with(label, bytes, wgpu::BufferUsages::empty());
        self.scene = Some(Scene {
            uvs: upload("path trace uvs", bytemuck::cast_slice(&uvs)),
            colors: upload(
                "path trace colours",
                bytemuck::cast_slice(if colors.is_empty() {
                    &[u32::MAX][..]
                } else {
                    &colors
                }),
            ),
            colour_images,
            data_images,
            positions: upload("path trace positions", bytemuck::cast_slice(&positions)),
            normals: upload("path trace normals", bytemuck::cast_slice(&normals)),
            triangles: upload("path trace triangles", bytemuck::cast_slice(&triangles)),
            nodes: upload("path trace nodes", bytemuck::cast_slice(&nodes)),
            order: upload("path trace order", bytemuck::cast_slice(&order)),
            surfaces: upload_with(
                "path trace surfaces",
                bytemuck::cast_slice(&surface_data),
                wgpu::BufferUsages::COPY_DST,
            ),
            emitters: upload("path trace emitters", bytemuck::cast_slice(&emitter_data)),
            values: upload_with(
                "path trace material values",
                bytemuck::cast_slice(materials.values),
                wgpu::BufferUsages::COPY_DST,
            ),
            local: upload("path trace local", bytemuck::cast_slice(&local)),
            instances: upload("path trace placings", bytemuck::cast_slice(&instances)),
            hardware,
            layer_of,
            surface_count: surfaces.len(),
            value_count: materials.values.len(),
            emitter_count,
            emitter_total,
            lowest: if lowest.is_finite() { lowest } else { 0.0 },
            images_key,
        });
        self.scene_bind = None;
        self.sample = 0;
        self.history_ok = false;
    }

    /// Rewrites surface parameters and compiled material scalar constants in
    /// place without rebuilding BVH/BLAS geometry or resampling textures.
    #[must_use]
    pub fn update_surfaces(
        &mut self,
        queue: &wgpu::Queue,
        surfaces: &[PtSurface],
        values: &[[f32; 4]],
    ) -> bool {
        let Some(scene) = &self.scene else {
            return false;
        };
        if surfaces.len() != scene.surface_count || values.len() != scene.value_count {
            return false;
        }
        let surface_data = pack_surface_data(surfaces, &scene.layer_of);
        queue.write_buffer(&scene.surfaces, 0, bytemuck::cast_slice(&surface_data));
        if !values.is_empty() {
            queue.write_buffer(&scene.values, 0, bytemuck::cast_slice(values));
        }
        self.sample = 0;
        self.history_ok = false;
        true
    }

    /// Nothing from before carries over to the next view: the scene's
    /// lights or materials changed, and the picture with them.
    pub fn forget_history(&mut self) {
        self.history_ok = false;
    }

    /// Shrinks the per-pixel accumulation buffers (`sum`, `aux`, `prev` — 160 B/px)
    /// back to single-pixel placeholders when path tracing is turned off.
    pub fn release_framebuffers(&mut self, device: &wgpu::Device) {
        if self.sum_pixels <= 1 {
            return;
        }
        let per_pixel = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        let buffer = |label, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: per_pixel,
                mapped_at_creation: false,
            })
        };
        self.sum = buffer("path trace sum", 32);
        self.aux = buffer("path trace aux", (PT_AUX_STRIDE * 16) as u64);
        self.prev = buffer("path trace previous", ((2 + PT_AUX_STRIDE) * 16) as u64);
        self.sum_pixels = 1;
        self.fb_generation = self.fb_generation.wrapping_add(1);
        self.size = (0, 0);
        self.scene_bind = None;
        self.resolve_bind = None;
        self.previous = None;
        self.sample = 0;
        self.history_ok = false;
    }

    /// Releases both the uploaded path-tracing scene (BVH, geometry, textures)
    /// and the per-pixel accumulation buffers.
    pub fn clear_scene(&mut self, device: &wgpu::Device) {
        self.scene = None;
        self.scene_bind = None;
        self.sample = 0;
        self.history_ok = false;
        self.blas_cache.clear();
        self.hw_blas_cache.clear();
        self.release_framebuffers(device);
    }

    /// The environment's importance map, or none for a flat world.
    pub fn set_environment(
        &mut self,
        device: &wgpu::Device,
        map: Option<&crate::environment::ImportanceMap>,
    ) {
        let data: &[f32] = map.map_or(&[0.0; 4][..], |m| &m.cdf);
        self.env_map = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("path trace environment map"),
                contents: bytemuck::cast_slice(data),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        self.env_size = map.map(|m| (m.columns, m.rows));
        self.scene_bind = None;
        self.sample = 0;
        self.history_ok = false;
    }

    /// The per-pixel sums, for the denoiser to read the surface colour and
    /// the noise from; see `pt_sum` in the shader.
    pub fn sums(&self) -> &wgpu::Buffer {
        &self.sum
    }

    /// The per-pixel auxiliary first-hit guides (position, averaged shading
    /// normal, carried mean); see `pt_aux` in the shader.
    pub fn aux(&self) -> &wgpu::Buffer {
        &self.aux
    }

    /// Monotonic counter incremented whenever `sum`/`aux` are reallocated.
    pub fn fb_generation(&self) -> u64 {
        self.fb_generation
    }

    /// Samples in the sum so far.
    pub fn samples(&self) -> u32 {
        self.sample
    }

    /// This frame's view. `projection` and `view` are the rasteriser's,
    /// unjittered; `eye` is where the camera is in world space. `batch`
    /// controls how many consecutive samples starting at `sample` are traced
    /// in one submission (`1..=MAX_BATCH`).
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        projection: Mat4,
        view: Mat4,
        eye: glam::DVec3,
        region: (u32, u32),
        light_count: u32,
        sample: u32,
        batch: u32,
        lens: Option<Lens>,
    ) {
        let pixels = region.0.max(1) * region.1.max(1);
        if pixels > self.sum_pixels || self.size != region {
            if pixels > self.sum_pixels {
                let per_pixel = wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST;
                let buffer = |label, vec4s: u64| {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(label),
                        size: pixels as u64 * vec4s * 16,
                        usage: per_pixel,
                        mapped_at_creation: false,
                    })
                };
                // Two vec4s a pixel for `pt_sum`, `PT_AUX_STRIDE` (6) for `pt_aux`,
                // and both again (`2 + PT_AUX_STRIDE`) for the last frame's `pt_prev`.
                self.sum = buffer("path trace sum", 2);
                self.aux = buffer("path trace aux", PT_AUX_STRIDE as u64);
                self.prev = buffer("path trace previous", (2 + PT_AUX_STRIDE) as u64);
                self.sum_pixels = pixels;
                self.fb_generation = self.fb_generation.wrapping_add(1);
            }
            self.size = region;
            self.scene_bind = None;
            self.resolve_bind = None;
            self.sample = 0;
            self.history_ok = false;
        }
        if let (None, Some(scene)) = (&self.scene_bind, &self.scene) {
            let mut entries: Vec<wgpu::BindGroupEntry> = [
                &self.params,
                &scene.positions,
                &scene.normals,
                &scene.triangles,
                &scene.nodes,
                &scene.order,
                &scene.surfaces,
                &self.sum,
                &scene.uvs,
            ]
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
            entries.push(wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&scene.colour_images),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(&scene.data_images),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::Sampler(&self.image_sampler),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 12,
                resource: scene.emitters.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 13,
                resource: self.env_map.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 14,
                resource: scene.values.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 15,
                resource: scene.local.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 16,
                resource: scene.colors.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 17,
                resource: self.aux.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 18,
                resource: self.prev.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 19,
                resource: scene.instances.as_entire_binding(),
            });
            if let Some(hardware) = &scene.hardware {
                entries.push(wgpu::BindGroupEntry {
                    binding: 20,
                    resource: hardware.top.as_binding(),
                });
            }
            self.scene_bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("path trace scene"),
                layout: &self.scene_layout,
                entries: &entries,
            }));
        }
        if self.resolve_bind.is_none() {
            self.resolve_bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("path trace resolve"),
                layout: &self.resolve_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.sum.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.resolve_params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.aux.as_entire_binding(),
                    },
                ],
            }));
        }
        let batch = batch.clamp(1, MAX_BATCH);
        self.batch_count = batch;
        self.sample = sample + batch - 1;
        // A first sample of a moved view, the scene as it was: each pixel
        // finds its first hit on the last frame's picture and carries that
        // pixel's mean over, while its own samples are few.
        let here = (projection * view, eye);
        let before = self
            .previous
            .filter(|_| self.history_ok && self.tile.is_none());
        self.reproject_now = sample <= 1 && before.is_some();
        self.previous = Some(here);
        self.history_ok = self.tile.is_none();
        let (prev_view_proj, prev_eye) = before.unwrap_or(here);
        let moved = (prev_eye - eye).as_vec3();
        // The view's rows are the camera's axes in the world.
        let world = view.inverse();
        let (right, up) = (world.x_axis, world.y_axis);
        let lens = lens.filter(|l| l.radius > 0.0 && l.focus > 0.0);
        let base = Params {
            inv_view_proj: (projection * view).inverse().to_cols_array_2d(),
            eye: [eye.x as f32, eye.y as f32, eye.z as f32, 0.0],
            right: [right.x, right.y, right.z, 0.0],
            up: [up.x, up.y, up.z, 0.0],
            lens: lens.map_or([0.0; 4], |l| [l.radius, l.focus, 0.0, 0.0]),
            size: [region.0, region.1],
            sample,
            light_count,
            max_bounces: self.max_bounces.clamp(1, 64),
            emitter_count: self.scene.as_ref().map_or(0, |s| s.emitter_count),
            emitter_total: self.scene.as_ref().map_or(0.0, |s| s.emitter_total),
            noise_threshold: self.noise_threshold.max(0.0),
            env: match self.env_size {
                Some((c, r)) => [c, r, 1, 0],
                None => [0, 0, 0, 0],
            },
            prev_view_proj: prev_view_proj.to_cols_array_2d(),
            // Where the last eye is from this one: the shader's hits are
            // this eye's plus an offset, kept small for f32.
            prev_eye: [moved.x, moved.y, moved.z, 0.0],
            reproject: [
                u32::from(self.reproject_now),
                HISTORY,
                u32::from(self.transparent_background),
                0,
            ],
            ground: [
                self.scene.as_ref().map_or(0.0, |s| s.lowest.min(0.0)),
                f32::from(u8::from(self.ground && self.scene.is_some())),
                FLOOR_REFLECTION,
                0.0,
            ],
            tile: self.tile.unwrap_or([0, 0, region.0, region.1]),
        };
        if batch == 1 {
            queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&base));
        } else {
            let mut batch_data = Vec::with_capacity(batch as usize);
            for i in 0..batch {
                let mut p = base;
                p.sample = sample + i;
                if i > 0 {
                    p.reproject[0] = 0;
                }
                batch_data.push(p);
            }
            queue.write_buffer(&self.batch_params, 0, bytemuck::cast_slice(&batch_data));
        }
        queue.write_buffer(
            &self.resolve_params,
            0,
            bytemuck::cast_slice(&[
                region.0,
                region.1,
                u32::from(self.transparent_background),
                0,
            ]),
        );
    }

    /// What the samples have gathered, read back for a finished render's
    /// denoiser: each pixel's mean light, its first surface's colour and
    /// normal — and the sums as they are, for [`PathTracer::replace_mean`].
    pub fn read_gathered(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Gathered, String> {
        let (w, h) = self.size;
        let pixels = w as usize * h as usize;
        if pixels == 0 || self.scene_bind.is_none() {
            return Err("nothing has been traced".into());
        }
        let sums: Vec<[f32; 4]> =
            bytemuck::cast_slice(&read_buffer(device, queue, &self.sum, pixels as u64 * 32)?)
                .to_vec();
        let aux: Vec<[f32; 4]> = bytemuck::cast_slice(&read_buffer(
            device,
            queue,
            &self.aux,
            pixels as u64 * (PT_AUX_STRIDE as u64 * 16),
        )?)
        .to_vec();
        let mut color = Vec::with_capacity(pixels);
        let mut albedo = Vec::with_capacity(pixels);
        let mut normal = Vec::with_capacity(pixels);
        let mut diffuse = Vec::with_capacity(pixels);
        let mut specular = Vec::with_capacity(pixels);
        let mut emission = Vec::with_capacity(pixels);
        let mut material_ids = Vec::with_capacity(pixels);
        for p in 0..pixels {
            let (s, stats) = (sums[p * 2], sums[p * 2 + 1]);
            let base = p * PT_AUX_STRIDE;
            let at = aux[base + 1];
            if self.transparent_background {
                // Match `pathtrace_resolve.wgsl`: divide radiance by primary-hit
                // coverage so OIDN sees straight RGB without dark edge halos.
                let hit_sum = at[3];
                color.push(if hit_sum > 1e-4 {
                    [0, 1, 2].map(|i| s[i] / hit_sum)
                } else {
                    [0.0; 3]
                });
            } else {
                // The resolve pass's own arithmetic: the carried mean counts for
                // the frames it stands for, less this pixel's own.
                let c = aux[base + 2];
                let k = (c[3] - s[3]).max(0.0);
                let d = (s[3] + k).max(1.0);
                color.push([0, 1, 2].map(|i| (s[i] + c[i] * k) / d));
            }
            let n = s[3].max(1.0);
            albedo.push(if s[3] > 0.0 {
                [0, 1, 2].map(|i| stats[i] / n)
            } else {
                [1.0; 3]
            });
            let n_len = (at[0] * at[0] + at[1] * at[1] + at[2] * at[2]).sqrt();
            normal.push(if n_len > 1e-6 {
                [at[0] / n_len, at[1] / n_len, at[2] / n_len]
            } else {
                [0.0; 3]
            });
            let aov_div = if self.transparent_background {
                at[3]
            } else {
                n
            };
            let norm3 = |v: [f32; 4]| {
                if aov_div > 1e-4 {
                    [v[0] / aov_div, v[1] / aov_div, v[2] / aov_div]
                } else {
                    [0.0; 3]
                }
            };
            diffuse.push(norm3(aux[base + 3]));
            specular.push(norm3(aux[base + 4]));
            emission.push(norm3(aux[base + 5]));
            material_ids.push(aux[base + 3][3].max(0.0).round() as u32);
        }
        Ok(Gathered {
            width: w,
            height: h,
            color,
            albedo,
            normal,
            diffuse,
            specular,
            emission,
            material_ids,
            sums,
            aux,
        })
    }

    /// Puts `mean` in place of what was gathered, so that the next resolve
    /// ([`PathTracer::resolve`]) shows it: the sums are rewritten so that
    /// divided out, carried mean and all, they come to `mean`. The counts
    /// are kept, so nothing downstream sees a picture with no samples.
    pub fn replace_mean(&self, queue: &wgpu::Queue, gathered: &Gathered, mean: &[[f32; 3]]) {
        if gathered.width != self.size.0
            || gathered.height != self.size.1
            || mean.len() != gathered.color.len()
        {
            return;
        }
        let mut sums = gathered.sums.clone();
        for (p, m) in mean.iter().enumerate() {
            let base = p * PT_AUX_STRIDE;
            if self.transparent_background {
                let hit_sum = gathered.aux[base + 1][3];
                for i in 0..3 {
                    sums[p * 2][i] = if hit_sum > 1e-4 { m[i] * hit_sum } else { 0.0 };
                }
            } else {
                let s = sums[p * 2];
                let c = gathered.aux[base + 2];
                let k = (c[3] - s[3]).max(0.0);
                let d = (s[3] + k).max(1.0);
                for i in 0..3 {
                    sums[p * 2][i] = m[i] * d - c[i] * k;
                }
            }
        }
        queue.write_buffer(&self.sum, 0, bytemuck::cast_slice(&sums));
    }

    /// The mean onto `picture` again, with no sample traced: after
    /// [`PathTracer::replace_mean`].
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder, picture: &wgpu::TextureView) {
        let Some(resolve_bind) = &self.resolve_bind else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("path trace resolve again"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: picture,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, self.size.0 as f32, self.size.1 as f32, 0.0, 1.0);
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, resolve_bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Traces `batch_count` samples per pixel into the sum, then resolves the
    /// running mean once onto `picture`.
    pub fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shading: &wgpu::BindGroup,
        picture: &wgpu::TextureView,
    ) {
        let (Some(scene_bind), Some(resolve_bind)) = (&self.scene_bind, &self.resolve_bind) else {
            return;
        };
        if self.reproject_now {
            // The last frame's, before this sample writes over them.
            let pixels = self.size.0 as u64 * self.size.1 as u64;
            encoder.copy_buffer_to_buffer(&self.sum, 0, &self.prev, 0, pixels * 32);
            encoder.copy_buffer_to_buffer(
                &self.aux,
                0,
                &self.prev,
                pixels * 32,
                pixels * (PT_AUX_STRIDE as u64 * 16),
            );
        }
        let params_size = std::mem::size_of::<Params>() as u64;
        let groups_x = self.size.0.div_ceil(8);
        let groups_y = self.size.1.div_ceil(8);
        for i in 0..self.batch_count.max(1) {
            if self.batch_count > 1 {
                encoder.copy_buffer_to_buffer(
                    &self.batch_params,
                    i as u64 * params_size,
                    &self.params,
                    0,
                    params_size,
                );
            }
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("path trace"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.trace);
            pass.set_bind_group(0, scene_bind, &[]);
            pass.set_bind_group(1, &self.volume.bind, &[]);
            pass.set_bind_group(2, shading, &[]);
            pass.dispatch_workgroups(groups_x, groups_y, 1);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("path trace resolve"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: picture,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, self.size.0 as f32, self.size.1 as f32, 0.0, 1.0);
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, resolve_bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// What the path tracer has gathered, read back: see
/// [`PathTracer::read_gathered`].
pub struct Gathered {
    pub width: u32,
    pub height: u32,
    /// Each pixel's mean light, scene-linear and before the exposure.
    pub color: Vec<[f32; 3]>,
    /// Each pixel's first surface's colour; white where nothing was met.
    pub albedo: Vec<[f32; 3]>,
    /// Each pixel's first surface's normal, in the world; zero where nothing.
    pub normal: Vec<[f32; 3]>,
    /// Direct + indirect diffuse AOV, scene-linear before exposure.
    pub diffuse: Vec<[f32; 3]>,
    /// Direct + indirect specular / glossy AOV, scene-linear before exposure.
    pub specular: Vec<[f32; 3]>,
    /// Self-emission + sky/background AOV, scene-linear before exposure.
    pub emission: Vec<[f32; 3]>,
    /// Primary surface index + 1 (`0` where background).
    pub material_ids: Vec<u32>,
    sums: Vec<[f32; 4]>,
    pub(crate) aux: Vec<[f32; 4]>,
}

/// The first `bytes` of a storage buffer, on the CPU.
fn read_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &wgpu::Buffer,
    bytes: u64,
) -> Result<Vec<u8>, String> {
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("path trace readback"),
        size: bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("path trace readback"),
    });
    encoder.copy_buffer_to_buffer(source, 0, &staging, 0, bytes);
    queue.submit([encoder.finish()]);
    staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| format!("the GPU did not finish: {e:?}"))?;
    let out = staging.slice(..).get_mapped_range().to_vec();
    staging.unmap();
    Ok(out)
}

#[cfg(test)]
mod flame_tests {
    use super::flame_cells;

    #[test]
    fn a_flame_is_aimed_at_by_its_cells_and_their_neighbours_by_how_bright() {
        // One cell burning in the middle of a 4×4×4 grid, one dimly in a
        // corner.
        let mut flame = vec![0u8; 64];
        let index = |i: usize, j: usize, k: usize| (k * 4 + j) * 4 + i;
        flame[index(1, 1, 1)] = 255;
        flame[index(3, 3, 3)] = 51;
        let cells = flame_cells(&flame, [4, 4, 4]);
        let chosen: Vec<u32> = cells.iter().map(|c| c[0].to_bits()).collect();
        // The bright cell's 27 and the dim one's 8, with no cell twice.
        assert!(chosen.contains(&(index(1, 1, 1) as u32)));
        assert!(
            chosen.contains(&(index(2, 2, 2) as u32)),
            "a neighbour it glows into"
        );
        assert!(chosen.contains(&(index(3, 3, 3) as u32)));
        assert!(
            !chosen.contains(&(index(0, 0, 3) as u32)),
            "too far from either"
        );
        // Running shares, ending at all of it.
        assert!(cells.windows(2).all(|w| w[1][1] >= w[0][1]));
        assert!((cells.last().unwrap()[1] - 1.0).abs() < 1e-6);
        // The bright neighbourhood takes nearly all of it.
        let share = |i: usize| {
            let at = cells
                .iter()
                .position(|c| c[0].to_bits() == i as u32)
                .unwrap();
            cells[at][1] - if at > 0 { cells[at - 1][1] } else { 0.0 }
        };
        assert!(share(index(1, 1, 1)) > share(index(3, 3, 3)) * 20.0);
        assert!(flame_cells(&[0u8; 8], [2, 2, 2]).is_empty());
    }
}

#[cfg(test)]
mod placing_tests {
    use super::*;

    fn mesh<'a>(
        positions: &'a [[f32; 3]],
        normals: &'a [Vec3],
        indices: &'a [u32],
        transform: DAffine3,
    ) -> PtMesh<'a> {
        PtMesh {
            positions,
            uvs: &[],
            normals,
            colors: &[],
            indices,
            transform,
            surface: 0,
            runs: &[],
        }
    }

    /// The same slices handed over twice are one stored run, placed twice;
    /// a copy of them is a mesh of its own, also kept in local space for BLAS
    /// caching and placed via its transform; and a glowing triangle placed at
    /// twice the size glows four times as much.
    #[test]
    fn a_mesh_handed_over_twice_is_stored_once_and_placed_twice() {
        let positions = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let copy = positions;
        let normals = [Vec3::Z; 3];
        let indices = [0u32, 1, 2];
        let away = DAffine3::from_translation(glam::DVec3::new(5.0, 0.0, -2.0));
        let bigger = DAffine3::from_scale(glam::DVec3::splat(2.0));
        let meshes = [
            mesh(&positions, &normals, &indices, away),
            mesh(&positions, &normals, &indices, bigger),
            mesh(&copy, &normals, &indices, away),
        ];
        let layout = lay_out(&meshes);
        assert_eq!(layout.stored.len(), 2, "the copy's run and the shared one");
        assert_eq!(layout.triangles.len(), 2, "each triangle stored once");
        assert_eq!(layout.placings.len(), 3);
        // Both stored shapes are kept in local space so BLAS caching reuses geometry.
        assert_eq!(layout.positions[0], Vec3::ZERO);
        assert_eq!(layout.positions[3], Vec3::ZERO);
        // The shared mesh is deduplicated; the copy gets its own stored run.
        assert_eq!(layout.placings[0].0, layout.placings[1].0);
        assert_ne!(layout.placings[2].0, layout.placings[0].0);
        assert_eq!(layout.placings[0].1, away);
        assert_eq!(layout.placings[1].1, bigger);
        assert_eq!(layout.placings[2].1, away);
        let glow = PtSurface {
            emission: [1.0; 3],
            ..Default::default()
        };
        let (emitters, total) = emitters_of(&layout, &[glow]);
        assert_eq!(emitters.len(), 3);
        assert!((total - 0.5 * (1.0 + 1.0 + 4.0)).abs() < 1e-5, "{total}");
    }

    /// A placing that flattens its mesh cannot be undone, so the rays could
    /// not be carried into it: such a mesh goes into the world instead.
    #[test]
    fn a_flattened_copy_is_moved_into_the_world() {
        let positions = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let normals = [Vec3::Z; 3];
        let indices = [0u32, 1, 2];
        let flat = DAffine3::from_scale(glam::DVec3::new(1.0, 1.0, 0.0));
        let meshes = [
            mesh(&positions, &normals, &indices, flat),
            mesh(&positions, &normals, &indices, flat),
        ];
        let layout = lay_out(&meshes);
        assert_eq!(layout.stored.len(), 1);
        assert_eq!(layout.placings, vec![(0, DAffine3::IDENTITY)]);
        assert_eq!(layout.triangles.len(), 2);
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;

    /// Images keep their detail to two thousand texels a side, within the
    /// budget; a smooth ramp resampled stays smooth; the mips average.
    #[test]
    fn tracer_images_keep_their_detail_and_their_mean() {
        let pixels = vec![200u8; 1000 * 600 * 4];
        let big = PtImage {
            width: 1000,
            height: 600,
            pixels: &pixels,
            color: true,
        };
        assert_eq!(layer_size(&[&big]), 1024);
        // Three hundred of them do not fit at that size.
        let many: Vec<&PtImage<'_>> = std::iter::repeat_n(&big, 300).collect();
        assert!(layer_size(&many) < 1024);
        // A ramp from black to white across thirty-two texels, made sixteen:
        // shrunk smoothly.
        let ramp: Vec<u8> = (0..32u32)
            .flat_map(|x| {
                let v = (x * 255 / 31) as u8;
                [v, v, v, 255]
            })
            .collect();
        let image = PtImage {
            width: 32,
            height: 1,
            pixels: &ramp,
            color: false,
        };
        let out = resample(&image, 16);
        let row: Vec<u8> = (0..16).map(|x| out[x * 4]).collect();
        assert!(row.windows(2).all(|w| w[1] >= w[0]), "{row:?}");
        assert!(row.windows(2).all(|w| w[1] - w[0] <= 20), "{row:?}");
        let mips = mips_of(&out, 16);
        assert_eq!(mips.len() as u32, mip_count(16) - 1);
        // The smallest mip's row means the ramp's mean: grey.
        let last = mips.last().unwrap();
        let side = (16u32 >> mips.len()) as usize;
        let mean = (0..side).map(|x| u32::from(last[x * 4])).sum::<u32>() / side as u32;
        assert!((mean as i32 - 128).abs() < 12, "{mean}");
    }
}
