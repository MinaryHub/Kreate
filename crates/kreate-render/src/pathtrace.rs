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
//! - At each surface every kind of light is aimed at once — the environment's
//!   bright part, a glowing triangle, a flame, a sun, and a lamp chosen by how
//!   much of its light would go on toward the eye — and the path goes on by
//!   sampling the BRDF; a light that both could find is weighted between them
//!   by multiple importance sampling.
//! - Glass (transmission, index of refraction, total internal reflection),
//!   emission, cut-outs, a lens with an aperture, baked smoke and fire, a
//!   product shot's floor.
//! - A point, a spot or a sun light with a size is a disc turned to what it
//!   lights. An area light is its panel ([`PtPanel`]): a face that shines the
//!   way it faces, that the camera and mirrors see, and that is in the way of
//!   nothing.
//! - Each pixel's samples are a scrambled Sobol sequence, not independent
//!   draws; a pixel whose mean is quiet stops taking more; a view moved a
//!   little carries the last picture's means over.
//!
//! # Placings
//!
//! A mesh is stored once, in its own space, however many objects show it, and
//! placed: the rays are carried into each placing rather than the triangles
//! out of it. See `layout`. Where the device has ray tracing (`wgpu`'s ray
//! queries) the placings are built into its acceleration structure and the
//! rays asked of it; elsewhere they walk trees in the shader. See `trees`.
//!
//! # Pictures
//!
//! The materials' pictures are the viewport's own, on the device once, where
//! its shaders can take any of many textures by number; elsewhere a copy of
//! each is a layer of one texture. See `images`.

use std::sync::Arc;

use glam::{DAffine3, Mat4, Vec3};

mod clean;
mod clock;
mod images;
mod layout;
mod meter;
mod programs;
mod shapes;
mod trees;

pub use clean::source as pack_source;
pub use images::{places_of, BY_NUMBER as PICTURES_BY_NUMBER};
pub use meter::source as meter_source;
pub use programs::{keep as keep_shaders, Uses};
use programs::{Outcome, Program, Recipe};

use crate::pictures::Picture;

/// What the tracer makes use of where a device has it, and does without where
/// it has not. Each is another shader.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Means {
    /// The rays are asked of the device's ray tracing, not walked in the
    /// shader.
    pub ray_queries: bool,
    /// The pictures are read where they are, each by its number, not copied
    /// into the layers of one texture.
    pub pictures_by_number: bool,
}

impl Means {
    /// What there is on this device: `KREATE_RAY_QUERY=0` and
    /// `KREATE_BINDLESS=0` leave one or the other alone.
    pub fn of(device: &wgpu::Device) -> Self {
        Self {
            ray_queries: ray_queries_on(device),
            pictures_by_number: images::by_number_on(device),
        }
    }
}

/// Has the driver make its ray tracing ready, on a thread of its own: it does
/// that when it is first asked for anything of the kind, and takes half a
/// second, which would be the first frame's to wait.
pub fn wake(device: &wgpu::Device) {
    if !Means::of(device).ray_queries {
        return;
    }
    let device = device.clone();
    let first = move || {
        drop(device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: Some("path trace first"),
            max_instances: 1,
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        }));
    };
    let started = std::thread::Builder::new()
        .name("ray tracing".into())
        .spawn(first);
    if let Err(e) = started {
        tracing::debug!("no thread to wake the ray tracing on: {e}");
    }
}

fn source(recipe: &Recipe) -> String {
    let hardware = recipe.means.ray_queries;
    format!(
        "{}{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        if hardware {
            "enable wgpu_ray_query;\n"
        } else {
            ""
        },
        crate::shading::shader_source(),
        recipe.uses.constants(),
        include_str!("shaders/pathtrace.wgsl"),
        if hardware {
            include_str!("shaders/pathtrace_rq.wgsl")
        } else {
            include_str!("shaders/pathtrace_bvh.wgsl")
        },
        if recipe.means.pictures_by_number {
            include_str!("shaders/pathtrace_numbered.wgsl")
        } else {
            include_str!("shaders/pathtrace_layers.wgsl")
        },
        recipe.declarations,
        recipe
            .shapes
            .iter()
            .map(|s| s.code.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        dispatch(&recipe.shapes)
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

/// `pt_material`: which kind of material a surface names, by number.
///
/// Generated because WGSL has no function pointers: one arm per kind,
/// each calling the function the application compiled for it. With none,
/// the arms are not there and nothing names the material structs — which is
/// a tracer handed only flat surfaces.
fn dispatch(shapes: &[PtShape]) -> String {
    let mut out = String::from(
        "fn pt_material(id: u32, uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, p: vec3<f32>, n: vec3<f32>, pdx: vec3<f32>, pdy: vec3<f32>, facing: f32, level: bool) -> PtMaterialOut {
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
    if !shapes.is_empty() {
        out.push_str(
            "    var g: MaterialGeometry;
    g.position = p;
    g.normal = n;
    g.position_dx = pdx;
    g.position_dy = pdy;
    g.facing = facing;
    g.level = level;
    switch id {
",
        );
        for (i, shape) in shapes.iter().enumerate() {
            let name = &shape.name;
            out.push_str(&format!(
                "        case {i}u: {{
            let m = material_sample_{name}(uv, uv_dx, uv_dy, g);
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
    shader_source_with(&PtMaterials::default())
}

/// The tracer's shader for a device that has these.
pub fn shader_source_on(means: Means) -> String {
    source(&Recipe::new(&PtMaterials::default(), Uses::ALL, means))
}

/// The tracer's shader with materials, as [`PathTracer::set_scene`] builds it
/// for a device that has none of [`Means`].
pub fn shader_source_with(materials: &PtMaterials<'_>) -> String {
    source(&Recipe::new(materials, Uses::ALL, Means::default()))
}

/// The tracer's shader with nothing in it a scene may do without.
pub fn shader_source_plain() -> String {
    let none = PtMaterials::default();
    source(&Recipe::new(&none, Uses::NONE, Means::default()))
}

/// A kind of material the tracer can run: its function, WGSL declaring
/// `material_sample_{name}`. See `kreate_shader::for_tracer`.
///
/// A scene's paints are mostly one kind with different numbers, and the
/// numbers are not in the code: where a material's own begin is in its
/// [`PtMaterial`]. Two kinds of the same name are the same kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PtShape {
    pub name: String,
    pub code: String,
}

/// One of a scene's materials: which of the kinds it is, and where its own
/// numbers begin among everybody's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PtMaterial {
    /// Into [`PtMaterials::shapes`].
    pub shape: u32,
    /// Into [`PtMaterials::values`].
    pub values: u32,
}

/// The scene's compiled materials, as the tracer runs them.
///
/// Made by the application, which can see the compiler: `kreate-render`
/// cannot, for the reason it cannot see a document.
#[derive(Clone, Copy, Debug, Default)]
pub struct PtMaterials<'a> {
    /// What every kind trades in, declared once ahead of them all.
    pub declarations: &'a str,
    pub shapes: &'a [PtShape],
    pub materials: &'a [PtMaterial],
    /// Every material's constants, one after another. Where one of them is a
    /// picture's, it says which: see [`places_of`].
    pub values: &'a [[f32; 4]],
    /// What somebody may put on next, where that is known.
    pub trials: Option<PtTrials<'a>>,
}

/// The kinds of material there are to choose from: a library's.
///
/// Who puts one on tends to try another, and each may be a kind the scene had
/// not — seconds of a compiler's work, the view not being traced meanwhile.
/// So the first of them that is put on has a shader for them all built aside
/// ([`PathTracer::build_aside`]), and the next is traced by that one at once.
#[derive(Clone, Copy, Debug)]
pub struct PtTrials<'a> {
    pub shapes: &'a [PtShape],
    /// What they ask of a shader: see [`Uses::of`].
    pub uses: Uses,
}

/// The resolve's shader, for the portability tests.
pub fn resolve_source() -> &'static str {
    include_str!("shaders/pathtrace_resolve.wgsl")
}

/// Number of `vec4<f32>` entries stored per pixel in `pt_aux`: the mixer's, a
/// vec4 to a channel, are behind all of them. See [`PathTracer::channels`].
pub const PT_AUX_STRIDE: usize = 6;

/// The most channels the mixer keeps: what is round the scene, what glows in
/// it, and the lamps' after those.
pub const MIXER_CHANNELS: u32 = 8;
/// How many of them are not lamps'.
pub const MIXER_OTHERS: u32 = 2;

/// How many samples a still view takes before it stops.
pub const SAMPLES: u32 = 512;

/// One mesh of the scene: its triangles in its own space, where it is, and
/// which of the flat surfaces it is made of.
#[derive(Clone, Copy)]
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
    /// Which class of object it is, below [`crate::lights::CLASSES`], for the
    /// lamps that light some of them only: see
    /// [`crate::lights::PlacedLight::lit`].
    pub light_class: u32,
    /// Where the mesh changes surface, for one whose faces wear different
    /// materials: from each run's first index into `indices` on, that
    /// surface. Empty for one surface throughout; before the first run is
    /// `surface`.
    pub runs: &'a [(u32, u32)],
    /// A number for these very positions, normals, coordinates, colours and
    /// indices ([`serial`]), by which they are known again when the scene is
    /// next handed over, and stay on the device as they are. Zero for none:
    /// they are then read and written again each time.
    pub serial: u64,
}

/// A number no shape has yet, for [`PtMesh::serial`].
pub fn serial() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// A stretch of a mesh's triangles, `from` one up to another, of one surface.
struct Worn {
    from: usize,
    to: usize,
    surface: u32,
}

impl PtMesh<'_> {
    /// Its triangles by the surface they wear, in their order.
    fn wears(&self) -> Vec<Worn> {
        let all = self.indices.len() / 3;
        let mut out = Vec::with_capacity(self.runs.len() + 1);
        let (mut from, mut surface) = (0, self.surface);
        for &(start, next) in self.runs {
            let to = (start as usize).div_ceil(3).clamp(from, all);
            if to > from {
                out.push(Worn { from, to, surface });
            }
            (from, surface) = (to, next);
        }
        if all > from {
            out.push(Worn {
                from,
                to: all,
                surface,
            });
        }
        out
    }
}

/// A thin lens: depth of field, from a camera with an aperture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    /// The aperture's radius, in metres: half of focal length over f-number.
    pub radius: f32,
    /// How far away is in focus, in metres.
    pub focus: f32,
}

/// What a frame looks at, and by how many lights.
pub struct Look {
    /// The rasteriser's, unjittered.
    pub projection: Mat4,
    pub view: Mat4,
    /// Where the camera is in the world.
    pub eye: glam::DVec3,
    pub light_count: u32,
    /// See [`crate::lights::Lights::suns`].
    pub suns: [u32; 4],
    pub lens: Option<Lens>,
}

/// What a frame adds to the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The first of the samples it traces, counted from one, and how many of
    /// them, up to [`MAX_BATCH`].
    pub sample: u32,
    pub batch: u32,
    /// The rows it traces them for, from the first — a multiple of eight — up
    /// to the second.
    pub rows: (u32, u32),
}

/// The panel an area light shines from: the side its normals face, and where
/// that light goes.
///
/// It is where light comes from and not an object. The camera sees its face;
/// from behind it is not there, nor is it in the way of any other light, as in
/// every renderer with such lamps: one standing in a window would keep the sun
/// out of the room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PtPanel {
    /// How wide it shines, in radians from side to side: every way it faces at
    /// π. Below that its light grows less from the middle on, and is none at
    /// this angle, as behind the grid of a softbox.
    pub spread: f32,
    /// Whether the camera sees it. What mirrors it does either way.
    pub seen: bool,
    /// As [`crate::lights::PlacedLight`] has them.
    pub cast_shadow: bool,
    pub affect_diffuse: bool,
    pub affect_specular: bool,
    /// Which of the lights handed over it is the panel of: what it shows, what
    /// it lights and which of the mixer's channels it goes to are that one's.
    pub light: Option<u32>,
}

impl Default for PtPanel {
    fn default() -> Self {
        Self {
            spread: std::f32::consts::PI,
            seen: true,
            cast_shadow: true,
            affect_diffuse: true,
            affect_specular: true,
            light: None,
        }
    }
}

/// The camera sees the panel (`PT_LAMP_SEEN`): beside the lamps' own flags.
const LAMP_SEEN: u32 = 32;
/// It is a panel, whatever else it is not (`PT_LAMP`).
const LAMP: u32 = 64;

impl PtPanel {
    /// What it does, in the bits the shader asks for.
    fn bits(&self) -> u32 {
        use crate::lights::{FLAG_DIFFUSE, FLAG_SHADOW, FLAG_SPECULAR};
        [
            (self.cast_shadow, FLAG_SHADOW),
            (self.affect_diffuse, FLAG_DIFFUSE),
            (self.affect_specular, FLAG_SPECULAR),
            (self.seen, LAMP_SEEN),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .fold(LAMP, |all, (_, bit)| all | bit)
    }

    /// By how much its light has grown less where the way there is as far
    /// aside as it is ahead: the cotangent of the angle it ends at.
    pub fn narrowness(&self) -> f32 {
        let half = self.spread * 0.5;
        if half.is_nan() || half >= std::f32::consts::FRAC_PI_2 - 1e-3 {
            return 0.0;
        }
        1.0 / half.max(1e-3).tan()
    }

    /// How much of its light goes off its face at an angle whose cosine is
    /// `c`, as a part of what goes straight ahead per unit of the face seen:
    /// the shader's `pt_lamp_beam`, and nothing behind.
    pub fn beam(&self, c: f32) -> f32 {
        if c.is_nan() || c <= 0.0 {
            return 0.0;
        }
        let aside = (1.0 - c * c).max(0.0).sqrt() / c.max(1e-6);
        (1.0 - self.narrowness() * aside).max(0.0)
    }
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
    /// It is the panel of an area light. Anything else that glows does so
    /// from both sides.
    pub panel: Option<PtPanel>,
    /// How much passes through, zero to one, and how it bends.
    pub transmission: f32,
    pub ior: f32,
    /// A sheet of it — a window's pane, a bubble — rather than a solid: what
    /// passes through goes on as it came.
    pub thin: bool,
    /// Which of the compiled materials gives the surface its colour, metal,
    /// roughness and normal, if any: the flat values and images above are
    /// then not read. A light's panel has none.
    pub material: Option<u32>,
    /// A cut-out's threshold, read against `base_color_image`'s alpha where a
    /// ray meets the surface — so the cut is a hole for shadows too, which
    /// the material's code, run only at the hit kept, cannot make. With both
    /// given, what the code itself would cut away is not asked.
    pub alpha_clip: f32,
    /// Whether the material's code may cut parts of the surface away, by a
    /// picture or whatever else it makes its alpha of.
    pub may_cut: bool,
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
    /// What its compiled material may have, for a shader without what no
    /// surface of the scene has. Anything, unless told.
    pub uses: Uses,
}

impl PtSurface {
    /// Whether no ray gets through it, whatever its material's code says.
    fn solid(&self) -> bool {
        self.transmission <= 0.0 && self.alpha_clip <= 0.0 && !self.translucent
    }

    /// What the surface asks of the shader.
    fn asks(&self) -> Uses {
        // Only a compiled material has layers; the rest is a surface's own.
        let of_material = Uses::GLASS
            .with(Uses::COAT, true)
            .with(Uses::SHEEN, true)
            .with(Uses::ANISOTROPY, true)
            .with(Uses::IRIDESCENCE, true)
            .with(Uses::SUBSURFACE, true)
            .with(Uses::BEVEL, true)
            .with(Uses::SHADOW_CATCHER, true);
        let made = match self.material {
            Some(_) => self.uses.only(of_material),
            None => Uses::NONE,
        };
        made.with(Uses::GLASS, self.transmission > 0.0)
            // As `pt_mnee_caustic` looks for it.
            .with(
                Uses::CAUSTICS,
                self.transmission >= 0.5
                    && self.roughness <= 0.28
                    && self.ior >= 1.01
                    && !self.thin,
            )
            .with(Uses::SHADOW_CATCHER, self.shadow_catcher)
    }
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
    /// Which of the lights are suns: see [`crate::lights::Lights::suns`].
    suns: [u32; 4],
    /// x: the first row traced. y: the mixer's channels.
    turn: [u32; 4],
}

/// How much of what stands on the floor it shows, looking straight down; a
/// grazing look sees more, as a polished floor does.
const FLOOR_REFLECTION: f32 = 0.08;

/// The most of the last frames a pixel carries over when the view moves:
/// its own samples outweigh them from this many on.
pub const HISTORY: u32 = 16;

/// A placing of a mesh, as `PtInstance` in the shader reads it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuInstance {
    world: [[f32; 4]; 3],
    local: [[f32; 4]; 3],
    root: u32,
    first: u32,
    /// Which of the meshes handed over it is, plus one.
    mesh: u32,
    /// What it is, in bits: see [`layout::Run::marks`].
    marks: u32,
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

struct Scene {
    shapes: shapes::Shapes,
    images: images::Images,
    /// The trees the shader walks, where it does, and where each shape's
    /// begins.
    nodes: wgpu::Buffer,
    order: wgpu::Buffer,
    roots: Vec<u32>,
    surfaces: wgpu::Buffer,
    /// The glowing triangles: each one's index and its place in the
    /// cumulative distribution.
    emitters: wgpu::Buffer,
    /// Every material's constants.
    values: wgpu::Buffer,
    /// The placings: see `GpuInstance`, and how many.
    instances: wgpu::Buffer,
    placed: usize,
    extent: layout::Extent,
    /// The device's acceleration structure, where it traces with one.
    hardware: Option<wgpu::Tlas>,
    /// What `surfaces` was packed from, for packing it again when another
    /// shader is taken up: which arm a kind of material is, is the shader's.
    flat: Vec<PtSurface>,
    materials: Vec<PtMaterial>,
    kinds: Vec<String>,
    /// What the surfaces ask of the shader.
    asks: Uses,
    value_count: usize,
    emitter_count: u32,
    emitter_total: f32,
    /// The lowest point of the scene: where its floor is, when it is below
    /// the ground.
    lowest: f32,
}

/// The surfaces as the shader reads them: five vec4s each. `arms` says which
/// arm of the shader in use each of the scene's kinds of material is.
fn pack_surface_data(
    surfaces: &[PtSurface],
    place: impl Fn(Option<usize>) -> f32,
    materials: &[PtMaterial],
    arms: &[Option<u32>],
) -> Vec<[f32; 4]> {
    // A material of a kind the shader has: its arm, and where its own begin.
    let made = |s: &PtSurface| {
        let m = materials.get(s.material? as usize)?;
        let arm = (*arms.get(m.shape as usize)?)?;
        Some((arm + 1, m.values))
    };
    let mut surface_data: Vec<[f32; 4]> = surfaces
        .iter()
        .flat_map(|s| {
            let (arm, values) = made(s).unwrap_or_default();
            [
                [
                    s.base_color[0],
                    s.base_color[1],
                    s.base_color[2],
                    s.metallic,
                ],
                [
                    s.roughness,
                    place(s.base_color_image),
                    place(s.metallic_roughness_image),
                    s.transmission,
                ],
                [
                    s.emission[0],
                    s.emission[1],
                    s.emission[2],
                    if s.thin {
                        -s.ior.max(1.0)
                    } else {
                        s.ior.max(1.0)
                    },
                ],
                [
                    s.panel.map_or(0, |p| p.bits()) as f32,
                    // One past the kind of material, so zero is none.
                    arm as f32,
                    s.alpha_clip.clamp(0.0, 1.0),
                    if s.shadow_catcher { 1.0 } else { 0.0 },
                ],
                [
                    match &s.panel {
                        Some(panel) => panel.narrowness(),
                        None => s.dispersion.clamp(0.0, 1.0),
                    },
                    match &s.panel {
                        // Which of the lights it is, one past, so zero is none.
                        Some(panel) => panel.light.map_or(0, |l| l + 1) as f32,
                        None if s.dispersion_abbe > 1.0 => s.dispersion_abbe.clamp(10.0, 100.0),
                        None => 55.0,
                    },
                    values as f32,
                    f32::from(u8::from(s.may_cut || s.alpha_clip > 0.0)),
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

/// Maximum path-tracing samples batched into one command encoder submission.
pub const MAX_BATCH: u32 = 8;

pub struct PathTracer {
    /// The environment's importance map (see `environment::ImportanceMap`),
    /// or one zero when there is none; and its columns and rows.
    env_map: wgpu::Buffer,
    env_size: Option<(u32, u32)>,
    /// The shader in use. Built with the first scene and not before: it takes
    /// seconds, and one built without the scene's materials would only be
    /// thrown away.
    trace: Option<(Arc<Program>, wgpu::ComputePipeline)>,
    /// Counts the shaders there have been in use.
    shaders: u32,
    trace_layout: wgpu::PipelineLayout,
    /// What the scene as it stands asks of its shader.
    needed: Recipe,
    /// Whether a shader has been looked for since `needed` was last another.
    sought: bool,
    /// A shader for just that, being built or built and to be taken up: the
    /// one in use, if any, has not all of it, or has more.
    wanted: Option<Arc<Program>>,
    /// What a shader for whatever may be tried on next is built from, to be
    /// asked for when the scene's own is there: see [`PtTrials`].
    ahead: Option<Recipe>,
    /// That shader, held for as long as there is a scene.
    spare: Option<Arc<Program>>,
    /// Whether a shader is built on a thread of its own, nothing being traced
    /// until there is one that will do ([`PathTracer::ready`]), and not before
    /// [`PathTracer::set_scene`] returns. A window wants this, a test does not.
    ///
    /// Its pictures too are then put on the device by others, and are their
    /// mean colours until they are there ([`PathTracer::waiting`]).
    pub build_aside: bool,
    /// How large a side of a picture may be here. The viewport's, so that both
    /// read the same.
    pub picture_limit: u32,
    /// How the pictures are bound.
    way: images::Way,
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
    /// How many of the mixer's channels there is room for behind it.
    aux_channels: u32,
    /// The last frame's sum and then its `aux`, copied when the view moves,
    /// and for how many pixels there is room.
    prev: wgpu::Buffer,
    prev_pixels: u32,
    /// Whether a view that moved a little carries the last one's picture over
    /// ([`HISTORY`]). Without it the copy that takes is not made.
    pub carry: bool,
    /// The rows this frame traces.
    rows: (u32, u32),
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
    /// What a denoiser makes of the sums, shown in the mean's place.
    cleaner: clean::Cleaner,
    /// The cleaned picture of the view being left, for the last frame's copy.
    handing_on: Option<wgpu::BindGroup>,
    /// The view is to be cleaned as it refines ([`PathTracer::refine`]).
    pub clean: bool,
    /// Reads how much light there is in the pictures, once that was asked.
    meter: Option<meter::Meter>,
    /// Times the batches, where the device keeps time.
    clock: Option<clock::Clock>,
    size: (u32, u32),
    sample: u32,
    /// Adaptive sampling: a pixel stops taking samples once the standard
    /// error of its mean is under this fraction of the mean. Zero traces
    /// every pixel every sample.
    pub noise_threshold: f32,
    /// The light that is shown as white: what one rare path may add to a
    /// pixel is measured by it.
    pub white: f32,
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
    /// Some lamp does not light everything, or not everything throws a shadow
    /// in its light.
    pub links: bool,
    /// Some lamp has a picture in its beam or on its panel.
    pub pictures: bool,
    /// There is fog.
    pub fog: bool,
    /// How many channels of a mixer to keep each pixel's light apart in, by
    /// where it is from: [`MIXER_OTHERS`] and the lamps', up to
    /// [`MIXER_CHANNELS`]. None for a picture nobody will mix.
    pub channels: u32,
    /// A baked gas the paths travel through: group 1.
    volume: PtVolumeGpu,
    means: Means,
    /// Whether the driver runs a shader it has not met before many times
    /// slower at first: Intel's, on DX12, begins with a version made in a
    /// hurry, and makes a better one meanwhile.
    slow_starts: bool,
    trees: trees::Trees,
}

/// Intel, as graphics devices say who made them.
const INTEL: u32 = 0x8086;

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
        let means = Means::of(device);
        let way = images::Way::new(device, means.pictures_by_number);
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
            .chain(means.ray_queries.then_some(wgpu::BindGroupLayoutEntry {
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
            bind_group_layouts: &[
                Some(&scene_layout),
                Some(&volume.layout),
                Some(shading),
                Some(&way.layout),
            ],
            immediate_size: 0,
        });

        let f = wgpu::ShaderStages::FRAGMENT;
        let resolve_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path trace resolve"),
            entries: &[
                storage(0, true, f),
                uniform(1, f),
                storage(2, true, f),
                storage(3, true, f),
            ],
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
            trace: None,
            shaders: 0,
            trace_layout,
            needed: Recipe::default(),
            sought: false,
            wanted: None,
            ahead: None,
            spare: None,
            build_aside: false,
            picture_limit: 4096,
            way,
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
            aux_channels: 0,
            prev,
            prev_pixels: 1,
            carry: true,
            rows: (0, 0),
            previous: None,
            history_ok: false,
            reproject_now: false,
            scene_bind: None,
            resolve_bind: None,
            cleaner: clean::Cleaner::new(device),
            handing_on: None,
            clean: false,
            meter: None,
            clock: None,
            size: (0, 0),
            sample: 0,
            ground: false,
            transparent_background: false,
            tile: None,
            links: false,
            pictures: false,
            fog: false,
            channels: 0,
            noise_threshold: 0.01,
            white: 1.0,
            max_bounces: 4,
            volume,
            means,
            slow_starts: device.adapter_info().vendor == INTEL,
            trees: trees::Trees::default(),
        }
    }

    /// Seconds the device takes over one pixel's sample, once it has said.
    pub fn sample_time(&self) -> Option<f64> {
        self.clock.as_ref()?.each()
    }

    /// The same, or what it may be thought to be until then, by what it was
    /// before the last change. None where nothing is known: a scene of another
    /// size, or a shader that may be slow to start.
    pub fn thought_time(&self) -> Option<f64> {
        self.clock.as_ref()?.thought()
    }

    /// Which shader is in use, by a number that is another for every other
    /// one.
    pub fn shader(&self) -> u32 {
        self.shaders
    }

    /// Traces with `program` from here on.
    fn take_up(&mut self, program: Arc<Program>, pipeline: wgpu::ComputePipeline) {
        let same = self
            .trace
            .as_ref()
            .is_some_and(|(p, _)| Arc::ptr_eq(p, &program));
        if !same {
            self.shaders = self.shaders.wrapping_add(1);
            if let Some(clock) = &mut self.clock {
                clock.forget(!self.slow_starts);
            }
        }
        self.trace = Some((program, pipeline));
    }

    /// Whether the rays are asked of the device's ray tracing.
    pub fn traces_in_hardware(&self) -> bool {
        self.means.ray_queries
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

    /// Whether the shader in use can draw the scene as it stands.
    fn covered(&self) -> bool {
        self.trace
            .as_ref()
            .is_some_and(|(p, _)| p.recipe.covers(&self.needed))
    }

    /// Finds a shader for what is `needed`.
    ///
    /// One there already is, if it has all of it: it may have more, which
    /// costs time on every ray, so then the one for just this scene is built
    /// besides — aside, and taken up between two samples when it is there.
    fn want(&mut self, device: &wgpu::Device) {
        self.wanted = None;
        let in_use = self.trace.as_ref().map(|(p, _)| p.clone());
        if in_use.is_some_and(|p| p.recipe.matches(&self.needed)) {
            return;
        }
        if let Some(program) = programs::at_hand(device, &self.needed) {
            if let Outcome::Ready(pipeline) = program.now() {
                self.take_up(program, pipeline);
            }
        }
        if self.build_aside {
            let exact = self
                .trace
                .as_ref()
                .is_some_and(|(p, _)| p.recipe.matches(&self.needed));
            if !exact {
                let recipe = self.needed.clone();
                self.wanted = Some(programs::request(device, &self.trace_layout, recipe, true));
            }
            return;
        }
        if self.covered() {
            return;
        }
        let recipe = self.needed.clone();
        let program = programs::request(device, &self.trace_layout, recipe, false);
        match program.wait() {
            Outcome::Ready(pipeline) => self.take_up(program, pipeline),
            // As `wgpu` itself does with a shader nobody else is told of.
            Outcome::Failed(why) => panic!("the path tracer's shader: {why}"),
            Outcome::Building => {}
        }
    }

    /// Has a shader built aside for whatever may be tried on next, when the
    /// scene's own is in use and somebody has begun to: see [`PtTrials`].
    fn build_ahead(&mut self, device: &wgpu::Device) {
        if self.wanted.is_some() {
            return;
        }
        let Some(recipe) = self.ahead.take() else {
            return;
        };
        let held = self.spare.as_ref();
        if !held.is_some_and(|p| p.recipe.covers(&recipe)) {
            let layout = &self.trace_layout;
            self.spare = Some(
                programs::at_hand(device, &recipe)
                    .unwrap_or_else(|| programs::request(device, layout, recipe, true)),
            );
        }
    }

    /// Whether that shader is there: the next of the materials there are to
    /// try is traced as soon as it is put on.
    pub fn ready_for_trials(&self) -> bool {
        self.spare
            .as_ref()
            .is_some_and(|p| matches!(p.now(), Outcome::Ready(_)))
    }

    /// Writes the surfaces out for the shader in use.
    fn write_surfaces(&self, queue: &wgpu::Queue) {
        if let Some(scene) = &self.scene {
            let by_number = self.means.pictures_by_number;
            let data = pack_surface_data(
                &scene.flat,
                |picture| scene.images.place(by_number, picture),
                &scene.materials,
                &self.arms_of(&scene.kinds),
            );
            queue.write_buffer(&scene.surfaces, 0, bytemuck::cast_slice(&data));
        }
    }

    /// Takes up what was made aside and is there: the scene's pictures, and a
    /// shader. Whether the picture starts here: it does with one of the
    /// first, and where nothing could be traced before it with the second
    /// ([`PathTracer::ready`]) — a shader that only takes the place of a
    /// slower one goes on with its picture.
    pub fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        let way = &self.way;
        let on = images::On { device, queue, way };
        let mut afresh = self.scene.as_mut().is_some_and(|s| s.images.take_up(on));
        let built = self
            .wanted
            .as_ref()
            .and_then(|program| match program.now() {
                Outcome::Ready(pipeline) => Some((program.clone(), pipeline)),
                _ => None,
            });
        if let Some((program, pipeline)) = built {
            afresh |= !self.covered();
            self.take_up(program, pipeline);
            self.wanted = None;
            self.write_surfaces(queue);
        }
        if afresh {
            self.sample = 0;
            self.history_ok = false;
        }
        afresh
    }

    /// Whether some of the scene's pictures are not on the device yet, and
    /// what is traced has their mean colours.
    pub fn waiting(&self) -> bool {
        self.scene.as_ref().is_some_and(|s| s.images.waiting())
    }

    /// Which arm of the shader in use each of these kinds of material is.
    fn arms_of(&self, kinds: &[String]) -> Vec<Option<u32>> {
        kinds
            .iter()
            .map(|name| self.trace.as_ref()?.0.recipe.arm(name))
            .collect()
    }

    /// Whether there is a scene, and a shader that can draw it — or, where
    /// shaders are waited for, one that will be there once the frame is made
    /// ready.
    pub fn ready(&self) -> bool {
        self.scene.is_some() && (self.covered() || !self.build_aside)
    }

    /// Whether nothing can be traced yet, and will be: the scene's shader is
    /// being built, or is there for the next [`PathTracer::poll`].
    pub fn building(&self) -> bool {
        self.scene.is_some() && !self.covered() && self.wanted.is_some() && self.failure().is_none()
    }

    /// Why the scene cannot be traced, when its shader could not be built.
    pub fn failure(&self) -> Option<String> {
        if self.covered() {
            return None;
        }
        match self.wanted.as_ref()?.now() {
            Outcome::Failed(why) => Some(why),
            _ => None,
        }
    }

    /// Whether a scene has been handed over.
    pub fn has_scene(&self) -> bool {
        self.scene.is_some()
    }

    /// Hands over the scene: its meshes, placed, and the surfaces they name.
    /// Done when the scene changes, not when the camera does; what costs is
    /// the shapes and the pictures it did not have before.
    ///
    /// A picture is known by where it is among `images`: to a surface by its
    /// place in the list, and to a material by what [`places_of`] the list
    /// says of it.
    #[allow(clippy::too_many_arguments)]
    pub fn set_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: &[PtMesh<'_>],
        surfaces: &[PtSurface],
        images: &[Arc<Picture>],
        materials: &PtMaterials<'_>,
    ) {
        let asks = Uses::of(surfaces);
        // Its shader is seen to when the frame is made ready, by when it is
        // known what is round the scene: see `settle`.
        let needed = Recipe::new(materials, self.with_surroundings(asks), self.means);
        if let Some(trials) = materials.trials.filter(|_| self.build_aside) {
            if needed.tries(&self.needed, &trials) {
                self.ahead = Some(needed.and(&trials));
            }
        }
        self.needed = needed;
        self.sought = false;
        let layout::Layout { runs, placings } = layout::lay_out(meshes);
        let before = self.scene.take();
        // Whether every shape is what it was, and where: then all that can
        // have changed is where they are placed.
        let same = before.as_ref().is_some_and(|b| {
            let was = &b.shapes.runs;
            was.len() == runs.len()
                && was
                    .iter()
                    .zip(&runs)
                    .all(|(b, r)| r.shape.is_still(&b.shape))
        });
        let extent = layout::Extent::of(&runs, &placings);
        if let Some(clock) = self.clock.as_mut().filter(|_| !same) {
            clock.forget(before.as_ref().is_some_and(|b| extent.like(&b.extent)));
        }
        let (shapes_before, walk_before, images_before) = match before {
            Some(b) => (
                Some(b.shapes),
                (same && b.placed == placings.len()).then_some((b.nodes, b.order, b.roots)),
                Some(b.images),
            ),
            None => (None, None, None),
        };
        let shapes = shapes::Shapes::put(shapes_before, device, queue, runs, meshes);
        let marks: Vec<u32> = shapes
            .runs
            .iter()
            .map(|r| r.marks(&meshes[r.mesh], surfaces))
            .collect();
        let ray_queries = self.means.ray_queries;
        let hardware = ray_queries.then(|| {
            self.trees
                .build(device, queue, &placings, &shapes, meshes, surfaces, &marks)
        });
        let (nodes, order, roots) = match walk_before {
            Some((nodes, order, roots)) => {
                if !ray_queries {
                    // The tree over the placings, over the one there was.
                    let (upper, over) = trees::upper(&placings, &shapes.boxes);
                    queue.write_buffer(&nodes, 0, bytemuck::cast_slice(&upper));
                    queue.write_buffer(&order, 0, bytemuck::cast_slice(&over));
                }
                (nodes, order, roots)
            }
            None => {
                // The device's ray tracing never reads them.
                let walk = if ray_queries {
                    trees::Walk::none(shapes.runs.len())
                } else {
                    self.trees.walk(&placings, &shapes, meshes)
                };
                (
                    shapes::buffer(device, "path trace nodes", &walk.nodes),
                    shapes::buffer(device, "path trace order", &walk.order),
                    walk.roots,
                )
            }
        };
        let instances: Vec<GpuInstance> = placings
            .iter()
            .map(|p| {
                let run = &shapes.runs[p.run];
                GpuInstance {
                    world: rows(p.to),
                    local: rows(p.to.inverse()),
                    root: roots[p.run],
                    first: run.first_triangle,
                    mesh: p.mesh as u32 + 1,
                    marks: marks[p.run]
                        | ((meshes[p.mesh].light_class % crate::lights::CLASSES) << 8),
                }
            })
            .collect();
        let way = &self.way;
        let images = images::Images::put(
            images_before,
            images::On { device, queue, way },
            images,
            self.picture_limit,
            self.build_aside,
        );
        let kinds: Vec<String> = materials.shapes.iter().map(|s| s.name.clone()).collect();
        let surface_data = pack_surface_data(
            surfaces,
            |picture| images.place(self.means.pictures_by_number, picture),
            materials.materials,
            &self.arms_of(&kinds),
        );
        let (emitters, emitter_total) =
            layout::emitters_of(&placings, &shapes.runs, meshes, surfaces);
        // What the floor is laid under: the things, not the lamps.
        let things: Vec<layout::Placing> = placings
            .iter()
            .filter(|p| marks[p.run] & layout::PANEL == 0)
            .copied()
            .collect();
        let lowest = layout::lowest(&things, &shapes.runs, meshes, &shapes.boxes);
        self.scene = Some(Scene {
            images,
            nodes,
            order,
            roots,
            surfaces: shapes::buffer(device, "path trace surfaces", &surface_data),
            emitters: shapes::buffer(device, "path trace emitters", &emitters),
            values: shapes::buffer(device, "path trace material values", materials.values),
            instances: shapes::buffer(device, "path trace placings", &instances),
            placed: placings.len(),
            extent,
            hardware,
            flat: surfaces.to_vec(),
            materials: materials.materials.to_vec(),
            kinds,
            asks,
            value_count: materials.values.len(),
            emitter_count: emitters.len() as u32,
            emitter_total,
            lowest,
            shapes,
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
        if surfaces.len() != scene.flat.len() || values.len() != scene.value_count {
            return false;
        }
        // A device's own ray tracing is told with the shapes which of them no
        // light passes: glass turned solid, or back, is shapes handed again.
        let turned = |(a, b): (&PtSurface, &PtSurface)| a.solid() != b.solid();
        if self.means.ray_queries && surfaces.iter().zip(&scene.flat).any(turned) {
            return false;
        }
        // And every placing says whether it is a thing or a lamp's panel.
        if surfaces
            .iter()
            .zip(&scene.flat)
            .any(|(a, b)| a.panel.is_some() != b.panel.is_some())
        {
            return false;
        }
        // A varnish where there was none may be more than the shader has: the
        // next `prepare` sees to that.
        let asks = Uses::of(surfaces);
        if !values.is_empty() {
            queue.write_buffer(&scene.values, 0, bytemuck::cast_slice(values));
        }
        if let Some(scene) = &mut self.scene {
            scene.flat = surfaces.to_vec();
            scene.asks = asks;
        }
        self.write_surfaces(queue);
        self.sample = 0;
        self.history_ok = false;
        true
    }

    /// What the scene asks of its shader: what its surfaces do, and what is
    /// round them.
    fn with_surroundings(&self, asks: Uses) -> Uses {
        asks.with(Uses::SMOKE, self.volume.last.info[0] > 0)
            .with(Uses::FLOOR, self.ground)
            .with(Uses::LINKS, self.links)
            .with(Uses::PICTURES, self.pictures)
            .with(Uses::FOG, self.fog)
            .with(Uses::MIXER, self.channels > 0)
    }

    /// Sees to it that the shader is for the scene as it stands: a new one,
    /// or one whose numbers, floor or smoke have changed. To be called before
    /// a frame is drawn; [`PathTracer::ready`] then says whether it can be.
    pub fn settle(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let Some(scene) = &self.scene else { return };
        let uses = self.with_surroundings(scene.asks);
        if self.sought && uses == self.needed.uses {
            return;
        }
        self.needed.uses = uses;
        self.sought = true;
        self.want(device);
        // Another shader may count the kinds of material otherwise.
        self.write_surfaces(queue);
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
        self.aux_channels = 0;
        self.prev = buffer("path trace previous", ((2 + PT_AUX_STRIDE) * 16) as u64);
        self.prev_pixels = 1;
        self.sum_pixels = 1;
        self.cleaner.release(device);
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
        self.needed = Recipe::default();
        self.ahead = None;
        self.spare = None;
        self.scene_bind = None;
        self.sample = 0;
        self.history_ok = false;
        self.trees.clear();
        self.meter = None;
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

    /// Makes the next frame ready: what it looks at, in a picture `region`
    /// big, and which samples it adds there.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        look: Look,
        region: (u32, u32),
        turn: Turn,
    ) {
        let Look {
            projection,
            view,
            eye,
            light_count,
            suns,
            lens,
        } = look;
        let sample = turn.sample;
        let pixels = region.0.max(1) * region.1.max(1);
        let buffer = |label, vec4s: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: pixels as u64 * vec4s * 16,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        // The mixer's channels, where a device has the room for them.
        let limits = device.limits();
        let most = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let channels = match self.channels.min(MIXER_CHANNELS) {
            c if u64::from(pixels) * (PT_AUX_STRIDE as u64 + u64::from(c)) * 16 <= most => c,
            _ => 0,
        };
        if pixels > self.sum_pixels || self.size != region || channels != self.aux_channels {
            if pixels > self.sum_pixels || channels != self.aux_channels {
                // Two vec4s a pixel for `pt_sum`, `PT_AUX_STRIDE` for `pt_aux`.
                self.sum = buffer("path trace sum", 2);
                self.aux = buffer("path trace aux", PT_AUX_STRIDE as u64 + u64::from(channels));
                self.aux_channels = channels;
                self.sum_pixels = pixels;
                self.fb_generation = self.fb_generation.wrapping_add(1);
            }
            self.size = region;
            self.scene_bind = None;
            self.resolve_bind = None;
            self.sample = 0;
            self.history_ok = false;
        }
        if self.carry && pixels > self.prev_pixels {
            // Both again, for the last frame's.
            self.prev = buffer("path trace previous", (2 + PT_AUX_STRIDE) as u64);
            self.prev_pixels = pixels;
            self.scene_bind = None;
        }
        if let (None, Some(scene)) = (&self.scene_bind, &self.scene) {
            let mut entries: Vec<wgpu::BindGroupEntry> = [
                &self.params,
                &scene.shapes.positions,
                &scene.shapes.normals,
                &scene.shapes.triangles,
                &scene.nodes,
                &scene.order,
                &scene.surfaces,
                &self.sum,
                &scene.shapes.uvs,
            ]
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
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
                resource: scene.shapes.local.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 16,
                resource: scene.shapes.colors.as_entire_binding(),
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
                    resource: hardware.as_binding(),
                });
            }
            self.scene_bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("path trace scene"),
                layout: &self.scene_layout,
                entries: &entries,
            }));
        }
        if self.clean && self.cleaner.fit(device, u64::from(pixels)) {
            self.resolve_bind = None;
        }
        if self.resolve_bind.is_none() {
            self.bind_resolve(device);
        }
        match &mut self.clock {
            Some(clock) => clock.follow(),
            None => self.clock = clock::Clock::new(device, queue),
        }
        let batch = turn.batch.clamp(1, MAX_BATCH);
        self.batch_count = batch;
        self.sample = sample + batch - 1;
        let from = turn.rows.0.min(region.1);
        self.rows = (from, turn.rows.1.clamp(from, region.1));
        // Whether the picture starts here, and not further down in its first
        // sample.
        let begins = sample <= 1 && self.rows.0 == 0;
        // A first sample of a moved view, the scene as it was: each pixel
        // finds its first hit on the last frame's picture and carries that
        // pixel's mean over, while its own samples are few.
        let here = (projection * view, eye);
        let before = self
            .previous
            .filter(|_| self.carry && self.history_ok && self.tile.is_none());
        self.reproject_now = begins && before.is_some();
        if begins {
            // The picture shown until now goes into the copy of the view it
            // was of: what a moved view carries over is then not grainy.
            self.handing_on = if self.reproject_now && !self.transparent_background {
                self.cleaner
                    .to_hand_on(device, queue, &self.prev, self.size)
            } else {
                None
            };
            self.cleaner.forget();
            if let Some(meter) = &mut self.meter {
                meter.another_picture();
            }
        }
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
            lens: {
                let (radius, focus) = lens.map_or((0.0, 0.0), |l| (l.radius, l.focus));
                [radius, focus, self.white, 0.0]
            },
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
            suns,
            turn: [self.rows.0, self.aux_channels, 0, 0],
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
        self.write_resolve(queue);
        self.build_ahead(device);
    }

    fn bind_resolve(&mut self, device: &wgpu::Device) {
        let entries = [
            &self.sum,
            &self.resolve_params,
            &self.aux,
            self.cleaner.picture(),
        ];
        let entries: Vec<_> = (0u32..)
            .zip(entries)
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        self.resolve_bind = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path trace resolve"),
            layout: &self.resolve_layout,
            entries: &entries,
        }));
    }

    /// How the sums are to be shown.
    fn write_resolve(&self, queue: &wgpu::Queue) {
        queue.write_buffer(
            &self.resolve_params,
            0,
            bytemuck::cast_slice(&[
                self.size.0,
                self.size.1,
                u32::from(self.transparent_background),
                u32::from(self.cleaner.shows()),
            ]),
        );
    }

    /// Once a frame, `samples` of `limit` having been traced and submitted:
    /// has the picture so far denoised when it is time to, on a thread of its
    /// own, and shows what has come back in the mean's place. Whether another
    /// picture is there to be shown.
    pub fn refine(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        samples: u32,
        limit: u32,
    ) -> bool {
        if !self.clean || self.scene_bind.is_none() {
            return false;
        }
        let gathering = clean::Gathering {
            sum: &self.sum,
            aux: &self.aux,
            room: &self.prev,
            size: self.size,
            transparent: self.transparent_background,
        };
        let another = self
            .cleaner
            .refine(device, queue, gathering, samples, limit);
        if another {
            self.write_resolve(queue);
        }
        another
    }

    /// Denoises the picture as it stands, `samples` having been traced and
    /// submitted, with all care: a finished render's. Waits for it; the next
    /// [`PathTracer::resolve`] shows it.
    pub fn clean_now(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        samples: u32,
        off: Option<&std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<bool, String> {
        let pixels = u64::from(self.size.0) * u64::from(self.size.1);
        if pixels == 0 || self.scene_bind.is_none() {
            return Err("nothing has been traced".into());
        }
        if self.cleaner.fit(device, pixels) || self.resolve_bind.is_none() {
            self.bind_resolve(device);
        }
        let gathering = clean::Gathering {
            sum: &self.sum,
            aux: &self.aux,
            room: &self.prev,
            size: self.size,
            transparent: self.transparent_background,
        };
        let done = self.cleaner.now(device, queue, gathering, samples, off)?;
        self.write_resolve(queue);
        Ok(done)
    }

    /// Once a frame, before it is prepared, those before it having been
    /// submitted: has the light in the picture read when that would say
    /// something new, and takes up what has come back, for
    /// [`PathTracer::light`]. Waits for nothing.
    pub fn follow_light(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        // Of a first sample in parts, the rest of the picture is the last
        // one's. A whole picture is read though its scene has moved on since:
        // a view of something being dragged is never anything else.
        let whole = self.sample > 1 || self.rows.1 >= self.size.1;
        let samples = match whole && self.scene_bind.is_some() {
            true => self.sample,
            false => 0,
        };
        self.meter
            .get_or_insert_with(|| meter::Meter::new(device))
            .follow(device, queue, [&self.sum, &self.aux], self.size, samples);
    }

    /// How much light the surfaces in the picture stand in, in lux, as last
    /// read.
    pub fn light(&self) -> Option<f32> {
        self.meter.as_ref()?.last()
    }

    /// The same of the picture as it stands, waiting for it. None when there
    /// is next to nothing in it.
    pub fn light_now(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Option<f32>, String> {
        if self.sample == 0 || self.scene_bind.is_none() {
            return Err("nothing has been traced".into());
        }
        self.meter
            .get_or_insert_with(|| meter::Meter::new(device))
            .now(device, queue, [&self.sum, &self.aux], self.size)
    }

    /// Whether a denoised picture is shown in the mean's place.
    pub fn cleaned(&self) -> bool {
        self.cleaner.shows()
    }

    /// Whether a view with all its `samples` still waits for its last
    /// denoised picture.
    pub fn cleaning(&self, samples: u32) -> bool {
        self.clean && self.scene_bind.is_some() && self.cleaner.unfinished(samples)
    }

    /// What the samples have gathered, read back: for a denoiser, each
    /// pixel's mean light and its first surface's colour and normal; and, for
    /// a render's file, its `passes`.
    pub fn read_gathered(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        passes: bool,
    ) -> Result<Gathered, String> {
        use rayon::prelude::*;
        let (w, h) = self.size;
        let pixels = w as usize * h as usize;
        if pixels == 0 || self.scene_bind.is_none() {
            return Err("nothing has been traced".into());
        }
        let bytes = |vec4s: usize| pixels as u64 * vec4s as u64 * 16;
        let sums = copied(device, queue, &self.sum, bytes(2))?;
        let channels = match passes {
            true => self.aux_channels as usize,
            false => 0,
        };
        let aux = copied(device, queue, &self.aux, bytes(PT_AUX_STRIDE + channels))?;
        let (sums, aux) = (sums.slice(..), aux.slice(..));
        let (sums, aux) = (sums.get_mapped_range(), aux.get_mapped_range());
        let sums: &[[f32; 4]] = bytemuck::cast_slice(&sums);
        let aux: &[[f32; 4]] = bytemuck::cast_slice(&aux);
        fn every<T: Send>(pixels: usize, of: impl Fn(usize) -> T + Send + Sync) -> Vec<T> {
            (0..pixels).into_par_iter().map(of).collect()
        }
        let over = |v: [f32; 4], n: f32| [v[0] / n, v[1] / n, v[2] / n];
        let transparent = self.transparent_background;
        // How much of a pixel something was met in: its light is spread over
        // that much of it, where the background is left out.
        let hits = |p: usize| aux[p * PT_AUX_STRIDE + 1][3];
        let color = every(pixels, |p| {
            let s = sums[p * 2];
            if transparent {
                // As `pathtrace_resolve.wgsl` has it: the denoiser sees
                // straight colours, with no dark edge about what is cut out.
                let hits = hits(p);
                return if hits > 1e-4 { over(s, hits) } else { [0.0; 3] };
            }
            // The resolve pass's own arithmetic: the carried mean counts for
            // the frames it stands for, less this pixel's own.
            let c = aux[p * PT_AUX_STRIDE + 2];
            let k = (c[3] - s[3]).max(0.0);
            let d = (s[3] + k).max(1.0);
            [0, 1, 2].map(|i| (s[i] + c[i] * k) / d)
        });
        let coverage = every(pixels, |p| match transparent {
            true => (hits(p) / sums[p * 2][3].max(1.0)).clamp(0.0, 1.0),
            false => 1.0,
        });
        let albedo = every(pixels, |p| match sums[p * 2][3] {
            n if n > 0.0 => over(sums[p * 2 + 1], n.max(1.0)),
            _ => [1.0; 3],
        });
        let normal = every(pixels, |p| {
            let n = aux[p * PT_AUX_STRIDE + 1];
            let long = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if long > 1e-6 {
                over(n, long)
            } else {
                [0.0; 3]
            }
        });
        // The rest only for who asks.
        let more = if passes { pixels } else { 0 };
        let pass = |at: usize| {
            every(more, move |p| {
                let n = match transparent {
                    true => hits(p),
                    false => sums[p * 2][3].max(1.0),
                };
                if n > 1e-4 {
                    over(aux[p * PT_AUX_STRIDE + at], n)
                } else {
                    [0.0; 3]
                }
            })
        };
        let id = |at: usize| {
            every(more, move |p| {
                aux[p * PT_AUX_STRIDE + at][3].max(0.0).round() as u32
            })
        };
        Ok(Gathered {
            width: w,
            height: h,
            color,
            coverage,
            albedo,
            normal,
            diffuse: pass(3),
            specular: pass(4),
            emission: pass(5),
            material_ids: id(3),
            mesh_ids: id(4),
            first: every(more, |p| aux[p * PT_AUX_STRIDE]),
            lights: (0..channels)
                .map(|c| {
                    let behind = pixels * PT_AUX_STRIDE + c;
                    every(pixels, move |p| {
                        let n = match transparent {
                            true => hits(p),
                            false => sums[p * 2][3].max(1.0),
                        };
                        match n > 1e-4 {
                            true => over(aux[behind + p * channels], n),
                            false => [0.0; 3],
                        }
                    })
                })
                .collect(),
        })
    }

    /// The mean onto `picture`: after samples were traced, or with none, once
    /// it has been denoised.
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder, picture: &wgpu::TextureView) {
        let Some(resolve_bind) = &self.resolve_bind else {
            return;
        };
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

    /// Traces `batch_count` samples per pixel into the sum, then resolves the
    /// running mean once onto `picture`.
    pub fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shading: &wgpu::BindGroup,
        picture: &wgpu::TextureView,
    ) {
        if self.gather(encoder, shading) {
            self.resolve(encoder, picture);
        }
    }

    /// Traces them, and shows nothing. Whether there was anything to trace.
    pub fn gather(&self, encoder: &mut wgpu::CommandEncoder, shading: &wgpu::BindGroup) -> bool {
        let (Some((_, trace)), Some(scene), Some(scene_bind)) =
            (&self.trace, &self.scene, &self.scene_bind)
        else {
            return false;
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
            if let Some(bind) = &self.handing_on {
                self.cleaner.hand_on(encoder, bind, self.size);
            }
        }
        let params_size = std::mem::size_of::<Params>() as u64;
        let groups_x = self.size.0.div_ceil(8);
        let groups_y = (self.rows.1 - self.rows.0).div_ceil(8);
        let batch = self.batch_count.max(1);
        for i in 0..batch {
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
                timestamp_writes: self.clock.as_ref().and_then(|clock| clock.notes(i, batch)),
            });
            pass.set_pipeline(trace);
            pass.set_bind_group(0, scene_bind, &[]);
            pass.set_bind_group(1, &self.volume.bind, &[]);
            pass.set_bind_group(2, shading, &[]);
            pass.set_bind_group(3, &scene.images.bind, &[]);
            pass.dispatch_workgroups(groups_x, groups_y, 1);
        }
        if let Some(clock) = &self.clock {
            let rows = f64::from(self.rows.1 - self.rows.0);
            clock.noted(encoder, f64::from(self.size.0) * rows * f64::from(batch));
        }
        true
    }
}

/// What the path tracer has gathered, read back: see
/// [`PathTracer::read_gathered`]. Rows from the top.
pub struct Gathered {
    pub width: u32,
    pub height: u32,
    /// Each pixel's mean light, scene-linear and before the exposure.
    pub color: Vec<[f32; 3]>,
    /// How much of each pixel is covered, where the background is left out of
    /// the picture; one all over where it is not.
    pub coverage: Vec<f32>,
    /// Each pixel's first surface's colour; white where nothing was met.
    pub albedo: Vec<[f32; 3]>,
    /// Each pixel's first surface's normal, in the world; zero where nothing.
    pub normal: Vec<[f32; 3]>,
    /// Direct + indirect diffuse AOV, scene-linear before exposure. This and
    /// what follows only where the passes were asked for.
    pub diffuse: Vec<[f32; 3]>,
    /// Direct + indirect specular / glossy AOV, scene-linear before exposure.
    pub specular: Vec<[f32; 3]>,
    /// Self-emission + sky/background AOV, scene-linear before exposure.
    pub emission: Vec<[f32; 3]>,
    /// Primary surface index + 1 (`0` where background).
    pub material_ids: Vec<u32>,
    /// Which of the meshes handed over is met first, plus one; zero where
    /// nothing is.
    pub mesh_ids: Vec<u32>,
    /// Where the first surface is, from the eye, and one; the last number is
    /// zero where there is none.
    pub first: Vec<[f32; 4]>,
    /// The same light by where it is from, a channel after the other: what is
    /// round the scene, what glows in it, and the lamps by their
    /// [`crate::lights::PlacedLight::channel`]. Together they are `color`. None
    /// where the mixer was not asked for: [`PathTracer::channels`].
    pub lights: Vec<Vec<[f32; 3]>>,
}

impl Gathered {
    /// Puts `below`, a picture as wide, under this one.
    pub fn append(&mut self, below: Self) {
        debug_assert_eq!(self.width, below.width);
        self.height += below.height;
        self.color.extend(below.color);
        self.coverage.extend(below.coverage);
        self.albedo.extend(below.albedo);
        self.normal.extend(below.normal);
        self.diffuse.extend(below.diffuse);
        self.specular.extend(below.specular);
        self.emission.extend(below.emission);
        self.material_ids.extend(below.material_ids);
        self.mesh_ids.extend(below.mesh_ids);
        self.first.extend(below.first);
        if self.lights.len() != below.lights.len() {
            self.lights.clear();
        }
        for (here, below) in self.lights.iter_mut().zip(below.lights) {
            here.extend(below);
        }
    }
}

/// The first `bytes` of a storage buffer, where the processor can read them.
fn copied(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &wgpu::Buffer,
    bytes: u64,
) -> Result<wgpu::Buffer, String> {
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
    crate::wait::mapped(device, &staging, bytes)?;
    Ok(staging)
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
