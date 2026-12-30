//! Turning a shading graph into WGSL.
//!
//! §3's fifth "decide now", and the half of it that is code:
//!
//! > **One graph, one compiler, two consumers.** The viewport and the renderer
//! > both run what this emits. No hand-written shading mode is added.
//!
//! Two systems that each interpret a material will diverge, the user will
//! report it as a bug, and it will be one — recurring for as long as both
//! implementations exist. §5's second risk is about exactly this, and the only
//! defence that works is that there is nothing to diverge *from*.
//!
//! # Its own crate, and the seam it keeps
//!
//! `kreate-render` never sees a [`Document`](kreate_scene::Document), and it
//! does not see a [`ShaderGraph`](kreate_scene::shader::ShaderGraph) either: a
//! material reaches it as text and a block of numbers, the way a mesh reaches
//! it as buffers. So the compiler sits where it can see the datablock and
//! cannot see the GPU, and what binds it to the renderer is a *contract* —
//! the `Surface` struct and the bindings named below — held honest by a test on
//! the renderer's side that composes what this emits against the real library.
//!
//! # Constants are data, not text
//!
//! A colour typed into a panel must not recompile a shader. So a node's
//! constants go into a uniform and the *shape* of the graph decides the text:
//! two materials that differ only in their numbers produce identical WGSL and
//! share a pipeline. That is what makes a pipeline cache possible at all, and
//! it is a property this file's tests assert rather than a hope.
//!
//! # What the emitted code assumes
//!
//! ```text
//! struct Surface        from kreate-render's brdf.wgsl
//! @group(3) @binding(0) var<uniform> material: MaterialConstants
//! @group(3) @binding(1) var material_sampler: sampler
//! @group(3) @binding(2) var material_image_0: texture_2d<f32>
//! @group(3) @binding(3) var material_image_1: texture_2d<f32>          and so on
//! ```
//!
//! A binding per image, in the order [`Compiled::images`] lists them. That
//! makes the layout depend on how many images a material has — and so does its
//! code, which a pipeline is built for anyway, so it costs no pipeline more.
//! What it buys is that an image is a texture of its own: one on the device
//! for however many materials read it, at its own size, where an array of
//! layers has to be made for each set of images and is as large as the largest
//! of them throughout.
//!
//! **An image is either a colour or a number**, and which is its declared
//! [`ColorSpace`], asked of the caller — see [`compile_with`]. A colour's
//! texture is an sRGB format, so the sampler decodes each tap before it
//! filters, which is the only order that is right; a roughness or a normal map
//! through one would come back bent by a curve it was never encoded with, and
//! is plain `Unorm`. The code is the same for both.
//!
//! # What the emitted function is
//!
//! ```text
//! fn material_sample(uv, uv_dx, uv_dy, geometry) -> MaterialSample
//! struct MaterialSample { surface: Surface, normal: vec3<f32> }
//! struct MaterialGeometry { position, normal, position_dx, position_dy, facing, level }
//! ```
//!
//! `geometry` is the point being shaded *in its object's space*, and how that
//! point moves across a pixel: what a procedural texture is read at. Object
//! space so that a texture moves with its object and does not swim when the
//! camera does, which an eye-relative position would make it do. How far it
//! moves says how much of a pattern there is to see, and what is finer than
//! that is not worked out (`kr_fbm`). `facing` is the cosine the surface is
//! seen at, and `level` leaves its bumps out: the tracer's, for light that
//! has been spread too wide to tell.
//!
//! The UV's screen derivatives are *arguments*. A fragment pass has them from
//! `dpdx`, and a compute pass — §2.5's path tracer — has none and must supply
//! its own from a ray cone. Computing them in here would make the material
//! compile only into fragment shaders. They choose the mip level: the sample
//! is `textureSampleGrad`, never `textureSample`, because the UV is wrapped
//! with `fract` first and the derivative of a wrapped coordinate jumps at the
//! wrap — `textureSample` would read that jump as a texture minified to one
//! texel and draw a seam in the smallest mip.
//!
//! `normal` is tangent-space, +Z out of the surface. The pass owns the tangent
//! frame, because it is geometry and the material is not.

use kreate_scene::document::ImageId;
use kreate_scene::shader::{
    GradientKind, MathOp, NodeKind, Projection, RampMode, ShaderGraph, Socket, WaveKind,
};
use kreate_scene::ColorSpace;
use std::fmt::Write as _;

/// The bind group a material's own data arrives in.
pub const MATERIAL_GROUP: u32 = 3;

/// The layers a material may have over the standard surface: what a renderer
/// can leave out of a shader made for materials that have none of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layers {
    pub coat: bool,
    pub sheen: bool,
    pub anisotropy: bool,
    pub iridescence: bool,
    pub subsurface: bool,
    /// Edges rounded where the normal is worked out: the bevel node.
    pub bevel: bool,
}

/// What a compiled material needs alongside its code.
#[derive(Clone, Debug, PartialEq)]
pub struct Compiled {
    /// Which constant holds the transmission (x) and the index of
    /// refraction (y): what a renderer reads to know the material is glass,
    /// which decides when it is drawn.
    pub transmission_slot: usize,
    /// How much light passes when a wire says and not the constant: the
    /// number itself where the wire comes from one, and a half where what it
    /// brings varies over the surface — glass, which decides when it is drawn,
    /// casting neither a full shadow nor none.
    pub wired_transmission: Option<f32>,
    /// Whether the index of refraction comes by a wire, over its constant.
    pub wired_ior: bool,
    /// Which layers come by a wire, whatever their constants say. See
    /// [`Compiled::layers`].
    pub wired_layers: Layers,
    /// The function `material_sample(uv, uv_dx, uv_dy, geometry) -> MaterialSample`
    /// and its struct, and nothing else: no entry point, no library. A pass
    /// appends this to the shading library and calls it.
    pub wgsl: String,
    /// One `vec4` per constant slot, in the order the code indexes them.
    ///
    /// Padded to `vec4` because a `vec3` in a uniform array is aligned to
    /// sixteen bytes anyway — packing them tight would put every slot after the
    /// first in the wrong place, which is a material that is wrong in a way
    /// nobody can see the cause of.
    pub constants: Vec<[f32; 4]>,
    /// The images the graph samples, in the order the graph reaches them.
    pub images: Vec<ImageId>,
    /// Parallel to `images`: whether each is a colour or numbers.
    pub image_spaces: Vec<ColorSpace>,
    /// The constant slot of each image, parallel to `images`.
    ///
    /// What the path tracer finds the image by among the whole scene's
    /// ([`for_tracer`]), and whoever hands it the constants writes it: which
    /// one that is is not something a graph knows. The rasterised code has a
    /// binding for each image and reads none of them. Stated as a list rather
    /// than left to be derived, so that nobody writes into a colour.
    pub image_slots: Vec<usize>,
    /// What the graph asked for and did not get.
    pub notes: Vec<Note>,
}

/// Something the compiler had to decide for the author.
///
/// Returned rather than logged, for the reason [`kreate_io`]'s notes are: a
/// fidelity claim that reports into a log is one nothing can test.
///
/// [`kreate_io`]: https://docs.rs/kreate-io
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// An image node with no image. It reads as white, so a material being
    /// built looks unfinished rather than broken.
    EmptyImage { node: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileError {
    /// Nothing to shade.
    NoSurface,
    /// A wire pointing at a node that is not there.
    ///
    /// Not reachable through [`ShaderGraph::link`], which checks. Reachable
    /// through a file, which can say anything.
    BrokenLink,
}

/// Compiles a graph whose images are all colours.
///
/// For a graph that only has a base colour map — and for tests, which is most
/// callers. Anything with a data map wants [`compile_with`], because the
/// images' spaces are the document's to say and not this crate's to guess.
pub fn compile(graph: &ShaderGraph) -> Result<Compiled, CompileError> {
    compile_with(graph, |_| ColorSpace::Srgb)
}

/// Compiles a graph, asking `space_of` what each image's numbers are.
///
/// A lookup rather than a copy in the graph, because the image datablock
/// already says — a second record of it in every node that samples it is a
/// second authority, and the two part company the first time somebody changes
/// an image's declared space.
pub fn compile_with(
    graph: &ShaderGraph,
    space_of: impl Fn(ImageId) -> ColorSpace,
) -> Result<Compiled, CompileError> {
    // Groups opened up: the shader is the same folded or not.
    let flat;
    let graph = if graph.has_groups() {
        flat = graph.flattened();
        &flat
    } else {
        graph
    };
    let output = graph.output().ok_or(CompileError::NoSurface)?;
    let mut out = Emitter {
        graph,
        space_of: &space_of,
        constants: Vec::new(),
        images: Vec::new(),
        image_spaces: Vec::new(),
        image_slots: Vec::new(),
        notes: Vec::new(),
        body: String::new(),
        emitted: vec![None; graph.nodes.len()],
        procedural: false,
        functions: String::new(),
        look: true,
    };
    out.emit(output)?;

    let NodeKind::Surface { .. } = graph.nodes[output].kind else {
        return Err(CompileError::NoSurface);
    };
    // The surface's own slot: rgb is the base colour a disconnected socket
    // takes, w is the metallic. Emitted even when every socket is wired, so
    // that the slot layout is a function of the graph's *shape* — a layout that
    // shrank when a wire was added would make two materials of the same shape
    // index different slots.
    let surface_slot = out.emitted[output].expect("the surface was emitted");

    let mut wgsl = String::new();
    // **Nothing here names the material**, and the omission is load-bearing.
    // A header comment saying which graph this came from is the obvious
    // courtesy, and it is the one thing that must not be written: the text is
    // the pipeline cache's key, so a name in it makes every material its own
    // pipeline and a scene of tinted plastics compiles a shader apiece. The
    // name belongs on the pipeline's *label*, where a debugger reads it and a
    // cache does not.
    let _ = writeln!(
        wgsl,
        "struct MaterialConstants {{ values: array<vec4<f32>, {}> }}",
        out.constants.len().max(1)
    );
    let _ = writeln!(
        wgsl,
        "@group({MATERIAL_GROUP}) @binding(0) var<uniform> material: MaterialConstants;"
    );
    let _ = writeln!(
        wgsl,
        "@group({MATERIAL_GROUP}) @binding(1) var material_sampler: sampler;"
    );
    for k in 0..out.images.len() {
        let _ = writeln!(
            wgsl,
            "@group({MATERIAL_GROUP}) @binding({}) var material_image_{k}: texture_2d<f32>;",
            2 + k
        );
    }
    let _ = writeln!(wgsl);
    let _ = writeln!(
        wgsl,
        "struct MaterialGeometry {{ position: vec3<f32>, normal: vec3<f32>, position_dx: vec3<f32>, position_dy: vec3<f32>, facing: f32, level: bool }}"
    );
    // Where a coordinate lands in an image, which is stored top row first
    // while V runs up — Blender's and OBJ's way, and Kreate's. Without the
    // turn every texture was upside down, which an atlas of parts shows as
    // the wrong part on every face.
    if !out.images.is_empty() {
        wgsl.push_str(TEXEL);
    }
    // Only when something reads it: the text is the pipeline cache's key, and
    // two hundred lines of noise in every flat plastic's shader is a slower
    // compile for nothing.
    if out.procedural {
        wgsl.push_str(PROCEDURAL);
    }
    let _ = writeln!(
        wgsl,
        "struct MaterialSample {{ surface: Surface, normal: vec3<f32>, gradient: vec3<f32>, emission: vec3<f32>, transmission: f32, ior: f32, alpha: f32, clip: f32, occlusion: f32, bevel_radius: f32, shadow_catcher: f32, dispersion: f32, dispersion_abbe: f32 }}"
    );
    let _ = writeln!(wgsl);
    wgsl.push_str(&out.functions);
    let _ = writeln!(
        wgsl,
        "fn material_sample(uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, geometry: MaterialGeometry) -> MaterialSample {{\n{}    var s = surface_default();",
        out.body
    );

    // The three inputs, each either a wire or the slot beside it.
    let base = out.input_expr(output, 0, &format!("material.values[{surface_slot}].rgb"))?;
    let metallic = out.input_expr(output, 1, &format!("material.values[{surface_slot}].w"))?;
    let roughness = out.input_expr(
        output,
        2,
        &format!("material.values[{}].x", surface_slot + 1),
    )?;
    let _ = writeln!(wgsl, "    s.base_color = {base};");
    let _ = writeln!(wgsl, "    s.metallic = clamp({metallic}, 0.0, 1.0);");
    // Clamped away from zero at the bottom, because a roughness of exactly zero
    // is a delta lobe and the microfacet arithmetic divides by its square.
    let _ = writeln!(wgsl, "    s.roughness = clamp({roughness}, 0.02, 1.0);");
    // The layers, from their slots (or wired sockets 7..=16): see where the
    // constants are pushed.
    let coat = out.input_expr(
        output,
        7,
        &format!("material.values[{}].y", surface_slot + 3),
    )?;
    let anisotropy = out.input_expr(
        output,
        8,
        &format!("material.values[{}].w", surface_slot + 4),
    )?;
    let transmission = out.input_expr(
        output,
        9,
        &format!("material.values[{}].x", surface_slot + 2),
    )?;
    let wired_transmission = (transmission != format!("material.values[{}].x", surface_slot + 2))
        .then(|| out.value_behind(output, 9).unwrap_or(0.5).clamp(0.0, 1.0));
    let subsurface = out.input_expr(
        output,
        10,
        &format!("material.values[{}].y", surface_slot + 5),
    )?;
    let coat_roughness = out.input_expr(
        output,
        11,
        &format!("material.values[{}].z", surface_slot + 3),
    )?;
    let specular = out.input_expr(
        output,
        12,
        &format!("material.values[{}].x", surface_slot + 3),
    )?;
    let own_ior = format!("material.values[{}].y", surface_slot + 2);
    let ior = out.input_expr(output, 13, &own_ior)?;
    let sheen_color = out.input_expr(
        output,
        14,
        &format!("material.values[{}].rgb", surface_slot + 4),
    )?;
    let diffuse_roughness = out.input_expr(
        output,
        15,
        &format!("material.values[{}].x", surface_slot + 8),
    )?;
    let iridescence = out.input_expr(
        output,
        16,
        &format!("material.values[{}].z", surface_slot + 8),
    )?;
    let _ = writeln!(
        wgsl,
        "    s.ior = max({ior}, 1.0);\n    s.specular = max({specular}, 0.0);\n    s.coat = clamp({coat}, 0.0, 1.0);\n    s.coat_roughness = clamp({coat_roughness}, 0.02, 1.0);\n    s.sheen_roughness = clamp(material.values[{0}].w, 0.02, 1.0);\n    s.sheen_color = max({sheen_color}, vec3<f32>(0.0));\n    s.anisotropy = clamp({anisotropy}, 0.0, 1.0);\n    s.anisotropy_rotation = material.values[{1}].x;\n    s.subsurface = clamp({subsurface}, 0.0, 1.0);\n    s.subsurface_radius = max(material.values[{1}].z, 0.0);\n    s.attenuation_distance = max(material.values[{1}].w, 0.0);\n    s.subsurface_color = clamp(material.values[{2}].rgb, vec3<f32>(0.0), vec3<f32>(1.0));\n    s.attenuation_color = clamp(material.values[{3}].rgb, vec3<f32>(0.0), vec3<f32>(1.0));\n    s.diffuse_roughness = clamp({diffuse_roughness}, 0.0, 1.0);\n    s.coat_ior = clamp(material.values[{4}].y, 1.0, 4.0);\n    s.iridescence = clamp({iridescence}, 0.0, 1.0);\n    s.iridescence_ior = clamp(material.values[{4}].w, 1.0, 4.0);\n    s.coat_tint = clamp(material.values[{5}].rgb, vec3<f32>(0.0), vec3<f32>(1.0));\n    s.iridescence_thickness = clamp(material.values[{5}].w, 0.0, 1200.0);",
        surface_slot + 3,
        surface_slot + 5,
        surface_slot + 6,
        surface_slot + 7,
        surface_slot + 8,
        surface_slot + 9,
    );
    // Straight up when nothing is wired: the geometric normal, unchanged.
    let normal = out.input_expr(output, 3, "vec3<f32>(0.0, 0.0, 1.0)")?;
    let _ = writeln!(wgsl, "    var out: MaterialSample;");
    let _ = writeln!(wgsl, "    out.surface = s;");
    let _ = writeln!(wgsl, "    out.normal = {normal};");
    let gradient = out.gradient_expr(output, 3)?;
    let _ = writeln!(wgsl, "    out.gradient = {gradient};");
    let bevel_radius = out.bevel_expr(output, 3)?;
    let wired = |expr: &str, slot: usize, part: &str| {
        expr != format!("material.values[{}].{part}", surface_slot + slot)
    };
    let wired_layers = Layers {
        coat: wired(&coat, 3, "y"),
        sheen: wired(&sheen_color, 4, "rgb"),
        anisotropy: wired(&anisotropy, 4, "w"),
        iridescence: wired(&iridescence, 8, "z"),
        subsurface: wired(&subsurface, 5, "y"),
        bevel: bevel_radius != "0.0",
    };
    let _ = writeln!(wgsl, "    out.bevel_radius = max({bevel_radius}, 0.0);");
    // In the roughness's slot, beside it: emitted light, in nits — tinted by
    // whatever is wired to the Emission socket, so a texture can say where a
    // surface glows and the material says how brightly.
    // Unwired, the line is what it always was: the shader text is the
    // pipeline cache's key, and a glow nobody tinted should not cost one.
    match out.graph.incoming(output, 4) {
        Some(_) => {
            let tint = out.input_expr(output, 4, "vec3<f32>(1.0)")?;
            let _ = writeln!(
                wgsl,
                "    out.emission = material.values[{}].yzw * {tint};",
                surface_slot + 1
            );
        }
        None => {
            let _ = writeln!(
                wgsl,
                "    out.emission = material.values[{}].yzw;",
                surface_slot + 1
            );
        }
    }
    // The third slot: how much passes through, and how it bends. A wired
    // index leaves its constant free to say the sheet is thin, which bends
    // nothing whatever the wire says: see `make_thin`.
    let wired_ior = ior != own_ior;
    let bend = if wired_ior {
        format!("select(max({ior}, 1.0), 1.0, {own_ior} <= 0.0)")
    } else {
        format!("max({own_ior}, 1.0)")
    };
    let _ = writeln!(
        wgsl,
        "    out.transmission = clamp({transmission}, 0.0, 1.0);\n    out.ior = {bend};"
    );
    // Opacity, and below what it is cut away: the constant, times whatever
    // is wired to Alpha — an image's alpha, as glTF multiplies its factor.
    let alpha = match out.graph.incoming(output, 5) {
        Some(_) => format!(
            "material.values[{}].z * {}",
            surface_slot + 2,
            out.input_expr(output, 5, "1.0")?
        ),
        None => format!("material.values[{}].z", surface_slot + 2),
    };
    let _ = writeln!(
        wgsl,
        "    out.alpha = clamp({alpha}, 0.0, 1.0);\n    out.clip = material.values[{}].w;",
        surface_slot + 2
    );
    // How much of the surroundings' light reaches in: one, all of it, when
    // nothing says otherwise.
    let occlusion = out.input_expr(output, 6, "1.0")?;
    let _ = writeln!(wgsl, "    out.occlusion = clamp({occlusion}, 0.0, 1.0);");
    let _ = writeln!(
        wgsl,
        "    out.shadow_catcher = clamp(material.values[{}].x, 0.0, 1.0);\n    out.dispersion = clamp(material.values[{}].y, 0.0, 1.0);\n    out.dispersion_abbe = clamp(material.values[{}].z, 10.0, 100.0);",
        surface_slot + 10,
        surface_slot + 10,
        surface_slot + 10,
    );
    let _ = writeln!(wgsl, "    return out;\n}}");

    Ok(Compiled {
        transmission_slot: surface_slot + 2,
        wired_transmission,
        wired_ior,
        wired_layers,
        wgsl,
        constants: out.constants,
        images: out.images,
        image_spaces: out.image_spaces,
        image_slots: out.image_slots,
        notes: out.notes,
    })
}

/// Walks the graph and writes the statements.
struct Emitter<'a> {
    graph: &'a ShaderGraph,
    space_of: &'a dyn Fn(ImageId) -> ColorSpace,
    constants: Vec<[f32; 4]>,
    images: Vec<ImageId>,
    image_spaces: Vec<ColorSpace>,
    image_slots: Vec<usize>,
    notes: Vec<Note>,
    body: String,
    /// For each node, the first constant slot it was given — and whether it has
    /// been emitted at all, which is what keeps a node feeding two sockets from
    /// being evaluated twice.
    emitted: Vec<Option<usize>>,
    /// Whether a procedural texture was reached, and so the noise library is
    /// wanted.
    procedural: bool,
    /// Functions the body calls: a bump's height, which it reads three times.
    functions: String,
    /// Whether what is written is looked at, as a colour is, and not a bump's
    /// height, of which only the slope is asked. See `kr_fbm`.
    look: bool,
}

impl Emitter<'_> {
    /// Emits `node` and everything it depends on, once.
    fn emit(&mut self, node: usize) -> Result<(), CompileError> {
        if self.emitted.get(node).copied().flatten().is_some() {
            return Ok(());
        }
        let kind = &self
            .graph
            .nodes
            .get(node)
            .ok_or(CompileError::BrokenLink)?
            .kind;
        // Depth first, so an upstream node's `let` is written before the
        // statement that reads it. WGSL wants a declaration before its use, and
        // a graph is acyclic by construction — `ShaderGraph::link` refuses the
        // alternative.
        // Not a bump's height: that is read in a function of its own, at three
        // points, and evaluating it here as well would be a fourth for nothing.
        let bump = matches!(kind, NodeKind::Bump { .. });
        let feeding: Vec<usize> = (0..kind.inputs().len())
            .filter(|socket| !(bump && *socket == 2))
            .filter_map(|socket| self.graph.incoming(node, socket).map(|l| l.from_node))
            .collect();
        for upstream in feeding {
            self.emit(upstream)?;
        }

        let slot = self.constants.len();
        let name = self.graph.nodes[node].name.clone();
        match self.graph.nodes[node].kind {
            // Opened before compiling; one still here came round some other
            // way and is not something to guess about.
            NodeKind::Group(_) => return Err(CompileError::BrokenLink),
            NodeKind::Color(c) => {
                self.constants.push([c.r, c.g, c.b, 0.0]);
                let _ = writeln!(self.body, "    let n{node} = material.values[{slot}].rgb;");
            }
            NodeKind::Value(v) => {
                self.constants.push([v, 0.0, 0.0, 0.0]);
                let _ = writeln!(self.body, "    let n{node} = material.values[{slot}].x;");
            }
            NodeKind::Image {
                image,
                projection,
                blend,
                scale,
            } => {
                // A slot even though nothing reads it, so that the constant
                // layout depends on the graph's shape and not on which kinds
                // happen to need numbers. A layout that skipped a node would
                // change when an image was swapped for a colour.
                self.constants.push([0.0; 4]);
                // And for a box, a second: the blend and the scale. Only for
                // a box, which is a different shape anyway.
                if projection == Projection::Box {
                    self.constants.push([blend, scale, 0.0, 0.0]);
                }
                match image {
                    Some(id) => {
                        let space = (self.space_of)(id);
                        let tap = format!(
                            "textureSampleGrad(material_image_{}, material_sampler",
                            self.images.len()
                        );
                        self.images.push(id);
                        self.image_spaces.push(space);
                        self.image_slots.push(slot);
                        // The gradients are taken from the *unwrapped* UV,
                        // which is the point of passing them: see the module
                        // docs on the seam `fract` would draw.
                        let custom_coord = if self.graph.incoming(node, 0).is_some() {
                            Some(self.input_expr(node, 0, "vec3<f32>(uv, 0.0)")?)
                        } else {
                            None
                        };
                        match projection {
                            Projection::Flat => {
                                if let Some(coord) = custom_coord {
                                    let _ = writeln!(
                                        self.body,
                                        "    let n{node}_uv = ({coord}).xy;\n    let n{node}_rgba = {tap}, kr_texel(n{node}_uv), kr_down(uv_dx), kr_down(uv_dy));"
                                    );
                                } else {
                                    let _ = writeln!(
                                        self.body,
                                        "    let n{node}_rgba = {tap}, kr_texel(uv), kr_down(uv_dx), kr_down(uv_dy));"
                                    );
                                }
                            }
                            Projection::Box => {
                                // Three samples, one down each axis, each with
                                // the position's own gradients in that plane —
                                // and weighted by how squarely the surface
                                // faces it. A blend of zero is a hard edge
                                // (a high power), one an even mix.
                                let b = slot + 1;
                                let p_src = custom_coord.as_deref().unwrap_or("geometry.position");
                                let _ = writeln!(
                                    self.body,
                                    "    let n{node}_k = mix(48.0, 1.0, clamp(material.values[{b}].x, 0.0, 1.0));\n    let n{node}_a = pow(abs(geometry.normal), vec3<f32>(n{node}_k)) + vec3<f32>(1e-6);\n    let n{node}_w = n{node}_a / (n{node}_a.x + n{node}_a.y + n{node}_a.z);\n    let n{node}_p = ({p_src}) * material.values[{b}].y;\n    let n{node}_dx = geometry.position_dx * material.values[{b}].y;\n    let n{node}_dy = geometry.position_dy * material.values[{b}].y;"
                                );
                                let mut taps = Vec::new();
                                for (axis, plane) in [("x", "yz"), ("y", "xz"), ("z", "xy")] {
                                    let _ = writeln!(
                                        self.body,
                                        "    let n{node}_{axis} = {tap}, kr_texel(n{node}_p.{plane}), kr_down(n{node}_dx.{plane}), kr_down(n{node}_dy.{plane}));"
                                    );
                                    taps.push(format!("n{node}_{axis} * n{node}_w.{axis}"));
                                }
                                let _ = writeln!(
                                    self.body,
                                    "    let n{node}_rgba = {};",
                                    taps.join(" + ")
                                );
                            }
                        }
                    }
                    None => {
                        // White, so a material being built looks unfinished
                        // rather than broken — the same judgement a missing
                        // environment's grey makes.
                        self.notes.push(Note::EmptyImage { node: name });
                        let _ = writeln!(self.body, "    let n{node}_rgba = vec4<f32>(1.0);");
                    }
                }
            }
            NodeKind::Multiply => {
                // A slot it does not read, for the reason the image node takes
                // one: the constant layout is the graph's *shape*, so swapping
                // a kind for another must not move everything after it.
                self.constants.push([0.0; 4]);
                // White on both sides, so an unwired factor is the identity
                // rather than black — a node that darkens to nothing while it
                // is being built reads as a broken material.
                let a = self.input_expr(node, 0, "vec3<f32>(1.0)")?;
                let b = self.input_expr(node, 1, "vec3<f32>(1.0)")?;
                let _ = writeln!(self.body, "    let n{node} = {a} * {b};");
            }
            NodeKind::SeparateRgb => {
                self.constants.push([0.0; 4]);
                let c = self.input_expr(node, 0, "vec3<f32>(1.0)")?;
                let _ = writeln!(self.body, "    let n{node} = {c};");
            }
            NodeKind::MultiplyValue => {
                self.constants.push([0.0; 4]);
                // One on both sides, for the reason the colour multiply uses
                // white: an unwired factor is the identity.
                let a = self.input_expr(node, 0, "1.0")?;
                let b = self.input_expr(node, 1, "1.0")?;
                let _ = writeln!(self.body, "    let n{node} = {a} * {b};");
            }
            NodeKind::MixColor { factor } => {
                self.constants.push([factor, 0.0, 0.0, 0.0]);
                let f = self.input_expr(node, 0, &format!("material.values[{slot}].x"))?;
                let a = self.input_expr(node, 1, "vec3<f32>(0.5)")?;
                let b = self.input_expr(node, 2, "vec3<f32>(0.5)")?;
                let _ = writeln!(
                    self.body,
                    "    let n{node} = mix({a}, {b}, clamp({f}, 0.0, 1.0));"
                );
            }
            NodeKind::Math { op, a, b } => {
                self.constants.push([a, b, 0.0, 0.0]);
                let x = self.input_expr(node, 0, &format!("material.values[{slot}].x"))?;
                let y = self.input_expr(node, 1, &format!("material.values[{slot}].y"))?;
                // Blender's answers where the arithmetic has none: zero for a
                // division by zero, and for a power of a negative number.
                let e = match op {
                    MathOp::Add => format!("{x} + {y}"),
                    MathOp::Subtract => format!("{x} - {y}"),
                    MathOp::Multiply => format!("{x} * {y}"),
                    MathOp::Divide => format!("select(0.0, {x} / {y}, {y} != 0.0)"),
                    MathOp::Power => format!("select(0.0, pow({x}, {y}), {x} > 0.0)"),
                    MathOp::Minimum => format!("min({x}, {y})"),
                    MathOp::Maximum => format!("max({x}, {y})"),
                    MathOp::Sine => format!("sin({x})"),
                    MathOp::Cosine => format!("cos({x})"),
                    MathOp::Absolute => format!("abs({x})"),
                    MathOp::Floor => format!("floor({x})"),
                    MathOp::Fraction => format!("fract({x})"),
                    MathOp::SquareRoot => format!("select(0.0, sqrt({x}), {x} > 0.0)"),
                    // Blender's: the sign of the first, as C's `fmod`.
                    MathOp::Modulo => {
                        format!("select(0.0, {x} - {y} * trunc({x} / {y}), {y} != 0.0)")
                    }
                    MathOp::LessThan => format!("select(0.0, 1.0, {x} < {y})"),
                    MathOp::GreaterThan => format!("select(0.0, 1.0, {x} > {y})"),
                };
                let _ = writeln!(self.body, "    let n{node} = {e};");
            }
            NodeKind::Invert => {
                self.constants.push([0.0; 4]);
                let c = self.input_expr(node, 0, "vec3<f32>(0.0)")?;
                let _ = writeln!(self.body, "    let n{node} = vec3<f32>(1.0) - {c};");
            }
            NodeKind::Reroute { .. } | NodeKind::Frame { .. } => {
                self.constants.push([0.0; 4]);
            }
            NodeKind::Bump { strength, distance } => {
                self.constants.push([strength, distance, 0.0, 0.0]);
                let strength = self.input_expr(node, 0, &format!("material.values[{slot}].x"))?;
                let distance = self.input_expr(node, 1, &format!("material.values[{slot}].y"))?;
                match self.graph.incoming(node, 2).map(|l| l.from_node) {
                    Some(from) => {
                        // The height's subgraph, as a function of where it is
                        // read. Emitted with its own record of what has been
                        // written — the function cannot see the body's `let`s —
                        // into the same constants, so its slots are the shape's.
                        let body = std::mem::take(&mut self.body);
                        let emitted = std::mem::replace(
                            &mut self.emitted,
                            vec![None; self.graph.nodes.len()],
                        );
                        let look = std::mem::replace(&mut self.look, false);
                        self.emit(from)?;
                        let height = self.input_expr(node, 2, "0.0")?;
                        let inner = std::mem::replace(&mut self.body, body);
                        self.emitted = emitted;
                        self.look = look;
                        // Read here and one pixel across and down, the way a
                        // fragment's derivatives would — but by evaluating, so
                        // the same code runs where there are no derivatives.
                        // In turns, from one place: a compiler writes a
                        // function out wherever it is called from, and three
                        // of everything a height is made of took it seconds.
                        let _ = writeln!(
                            self.functions,
                            "fn kr_height_{node}(uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, geometry: MaterialGeometry) -> f32 {{\n{inner}    return {height};\n}}\n\nfn kr_height_{node}_near(uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>, geometry: MaterialGeometry) -> vec3<f32> {{\n    var three = vec3<f32>(0.0);\n    if geometry.level {{\n        return three;\n    }}\n    for (var i = 0; i < 3; i++) {{\n        let one = vec3<f32>(vec3<i32>(i) == vec3<i32>(0, 1, 2));\n        var there = geometry;\n        there.position += geometry.position_dx * one.y + geometry.position_dy * one.z;\n        three += one * kr_height_{node}(uv + uv_dx * one.y + uv_dy * one.z, uv_dx, uv_dy, there);\n    }}\n    return three;\n}}\n"
                        );
                        // Then Mikkelsen's surface gradient, in object space.
                        let _ = writeln!(
                            self.body,
                            "    let n{node}_h = kr_height_{node}_near(uv, uv_dx, uv_dy, geometry);\n    let n{node}_dhx = (n{node}_h.y - n{node}_h.x) * {distance};\n    let n{node}_dhy = (n{node}_h.z - n{node}_h.x) * {distance};\n    let n{node}_r1 = cross(geometry.position_dy, geometry.normal);\n    let n{node}_r2 = cross(geometry.normal, geometry.position_dx);\n    let n{node}_det = dot(geometry.position_dx, n{node}_r1);\n    let n{node}_g = select(vec3<f32>(0.0), (n{node}_dhx * n{node}_r1 + n{node}_dhy * n{node}_r2) * (sign(n{node}_det) / max(abs(n{node}_det), 1e-30)), abs(n{node}_det) > 1e-30) * clamp({strength}, 0.0, 1.0);"
                        );
                    }
                    None => {
                        let _ = writeln!(self.body, "    let n{node}_g = vec3<f32>(0.0);");
                    }
                }
                // The tilt passes a normal wired into it through unchanged:
                // the bump's own tilt rides beside it, as a gradient.
                let n = self.input_expr(node, 3, "vec3<f32>(0.0, 0.0, 1.0)")?;
                let _ = writeln!(self.body, "    let n{node} = {n};");
            }
            NodeKind::Bevel { radius, samples } => {
                self.constants.push([radius, samples as f32, 0.0, 0.0]);
                let r = self.input_expr(node, 0, &format!("material.values[{slot}].x"))?;
                let n = self.input_expr(node, 1, "vec3<f32>(0.0, 0.0, 1.0)")?;
                let _ = writeln!(self.body, "    let n{node}_bevel = max({r}, 0.0);");
                let _ = writeln!(self.body, "    let n{node} = {n};");
            }
            NodeKind::NormalMap { strength } => {
                self.constants.push([strength, 0.0, 0.0, 0.0]);
                // Unwired is the flat normal's encoding, so the node alone is
                // the identity rather than a surface tipped toward +X+Y.
                let c = self.input_expr(node, 0, "vec3<f32>(0.5, 0.5, 1.0)")?;
                let _ = writeln!(self.body, "    let n{node}_t = {c} * 2.0 - vec3<f32>(1.0);");
                // Strength scales the tilt, not the vector: glTF's rule. Z is
                // kept off zero and off the back, because a badly encoded map
                // with a texel pointing into the surface would otherwise light
                // that texel from behind.
                let _ = writeln!(
                    self.body,
                    "    let n{node} = normalize(vec3<f32>(n{node}_t.xy * material.values[{slot}].x, max(n{node}_t.z, 1e-3)));"
                );
            }
            NodeKind::Noise {
                scale,
                detail,
                roughness,
                distortion,
            } => {
                self.procedural = true;
                self.constants.push([scale, detail, roughness, distortion]);
                let [s, d, r, w] = self.numbers(node, slot)?;
                let at = self.input_expr(node, 4, "geometry.position")?;
                let wide = self.wide(node, 4, &s);
                // Two more octave stacks for the colour, so only when the
                // colour is wired — reading the shape, as everything here does.
                let count = if self.feeds(node, 1) { 3 } else { 1 };
                let _ = writeln!(
                    self.body,
                    "    let n{node}_c = kr_clouds({at} * {s}, {d}, {r}, {w}, {count}, {wide});\n    let n{node}_f = n{node}_c.x;"
                );
            }
            NodeKind::Voronoi { scale, randomness } => {
                self.procedural = true;
                self.constants.push([scale, randomness, 0.0, 0.0]);
                let s = self.input_expr(node, 0, &format!("material.values[{slot}].x"))?;
                let j = self.input_expr(node, 1, &format!("material.values[{slot}].y"))?;
                let at = self.input_expr(node, 2, "geometry.position")?;
                let wide = self.wide(node, 2, &s);
                let _ = writeln!(
                    self.body,
                    "    let n{node}_v = kr_voronoi({at} * {s}, clamp({j}, 0.0, 1.0), {wide});"
                );
                let _ = writeln!(self.body, "    let n{node}_f = n{node}_v.x;");
                let _ = writeln!(self.body, "    let n{node}_c = n{node}_v.yzw;");
            }
            NodeKind::Checker {
                scale,
                color1,
                color2,
            } => {
                self.procedural = true;
                self.constants.push([scale, 0.0, 0.0, 0.0]);
                self.constants.push([color1.r, color1.g, color1.b, 0.0]);
                self.constants.push([color2.r, color2.g, color2.b, 0.0]);
                let a = self.input_expr(node, 0, &format!("material.values[{}].rgb", slot + 1))?;
                let b = self.input_expr(node, 1, &format!("material.values[{}].rgb", slot + 2))?;
                let s = self.input_expr(node, 2, &format!("material.values[{slot}].x"))?;
                let at = self.input_expr(node, 3, "geometry.position")?;
                let _ = writeln!(self.body, "    let n{node}_f = kr_checker({at} * {s});");
                let _ = writeln!(self.body, "    let n{node}_c = mix({b}, {a}, n{node}_f);");
            }
            NodeKind::Wave {
                kind,
                scale,
                distortion,
                detail,
                detail_scale,
            } => {
                self.procedural = true;
                self.constants
                    .push([scale, distortion, detail, detail_scale]);
                let [s, w, d, ds] = self.numbers(node, slot)?;
                // Which way the stripes run is the shape, like a Math node's
                // operation: it changes what the code does, not a number in it.
                let at = self.input_expr(node, 4, "geometry.position")?;
                let wide = self.wide(node, 4, &s);
                let wave =
                    |rings: bool| format!("kr_wave({at} * {s}, {rings}, {w}, {d}, {ds}, {wide})");
                let cloth = |twill: bool| {
                    // The way the surface looks in the pattern's own space,
                    // which a Mapping node may have turned.
                    let across = match self.reach(node, 4) {
                        Some((dx, dy)) => format!("cross({dx}, {dy})"),
                        None => "vec3<f32>(0.0)".into(),
                    };
                    format!("kr_weave({at} * {s}, {across}, geometry.normal, {twill}, {wide})")
                };
                let f = match kind {
                    WaveKind::Bands => wave(false),
                    WaveKind::Rings => wave(true),
                    WaveKind::Weave => cloth(false),
                    WaveKind::Twill => cloth(true),
                };
                let _ = writeln!(self.body, "    let n{node}_f = {f};");
                let _ = writeln!(self.body, "    let n{node}_c = vec3<f32>(n{node}_f);");
            }
            NodeKind::ColorRamp {
                interpolation,
                count,
                stops,
            } => {
                // One slot a stop, in order along the ramp: the position and
                // the colour. How many and how they blend are the shape.
                let count = (count as usize).clamp(2, kreate_scene::shader::RAMP_STOPS);
                let mut used = stops[..count].to_vec();
                used.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (at, c) in &used {
                    self.constants.push([*at, c.r, c.g, c.b]);
                }
                let fac = self.input_expr(node, 0, "0.5")?;
                let _ = writeln!(
                    self.body,
                    "    let n{node}_t = clamp({fac}, 0.0, 1.0);\n    var n{node} = material.values[{slot}].yzw;"
                );
                for i in 1..count {
                    let (here, before) = (slot + i, slot + i - 1);
                    let w = match interpolation {
                        RampMode::Constant => {
                            format!("select(0.0, 1.0, n{node}_t >= material.values[{here}].x)")
                        }
                        RampMode::Linear | RampMode::Ease => {
                            let linear = format!(
                                "clamp((n{node}_t - material.values[{before}].x) / max(material.values[{here}].x - material.values[{before}].x, 1e-6), 0.0, 1.0)"
                            );
                            if interpolation == RampMode::Ease {
                                format!("smoothstep(0.0, 1.0, {linear})")
                            } else {
                                linear
                            }
                        }
                    };
                    let _ = writeln!(
                        self.body,
                        "    n{node} = mix(n{node}, material.values[{here}].yzw, {w});"
                    );
                }
            }
            NodeKind::TexCoord => {
                // Nothing to compute: each output is a name the function
                // already has. A slot all the same, for the shape.
                self.constants.push([0.0; 4]);
            }
            NodeKind::Mapping {
                location,
                rotation,
                scale,
            } => {
                self.procedural = true;
                self.constants
                    .push([location[0], location[1], location[2], 0.0]);
                self.constants
                    .push([rotation[0], rotation[1], rotation[2], 0.0]);
                self.constants.push([scale[0], scale[1], scale[2], 0.0]);
                let v = self.input_expr(node, 0, "geometry.position")?;
                let _ = writeln!(
                    self.body,
                    "    let n{node}_r = radians(material.values[{}].xyz);\n    let n{node}_s = material.values[{}].xyz;\n    let n{node} = kr_rotate({v} * n{node}_s, n{node}_r) + material.values[{slot}].xyz;",
                    slot + 1,
                    slot + 2
                );
                if let Some((dx, dy)) = self.reach(node, 0) {
                    let _ = writeln!(
                        self.body,
                        "    let n{node}_dx = kr_rotate({dx} * n{node}_s, n{node}_r);\n    let n{node}_dy = kr_rotate({dy} * n{node}_s, n{node}_r);"
                    );
                }
            }
            NodeKind::Fresnel { ior } => {
                self.procedural = true;
                self.constants.push([ior, 0.0, 0.0, 0.0]);
                let ior = self.input_expr(node, 0, &format!("material.values[{slot}].x"))?;
                let _ = writeln!(
                    self.body,
                    "    let n{node} = kr_fresnel(geometry.facing, max({ior}, 1e-5));"
                );
            }
            NodeKind::LayerWeight { blend } => {
                self.procedural = true;
                self.constants.push([blend, 0.0, 0.0, 0.0]);
                let b = self.input_expr(node, 0, &format!("material.values[{slot}].x"))?;
                let _ = writeln!(
                    self.body,
                    "    let n{node}_b = clamp({b}, 0.0, 1.0);\n    let n{node}_fr = kr_fresnel(geometry.facing, 1.0 / max(1.0 - n{node}_b, 1e-5));\n    let n{node}_fa = kr_facing(geometry.facing, n{node}_b);"
                );
            }
            NodeKind::MapRange {
                value,
                from_min,
                from_max,
                to_min,
                to_max,
            } => {
                self.constants.push([value, from_min, from_max, to_min]);
                self.constants.push([to_max, 0.0, 0.0, 0.0]);
                let [v, a, b, c] = self.numbers(node, slot)?;
                let d = self.input_expr(node, 4, &format!("material.values[{}].x", slot + 1))?;
                let _ = writeln!(
                    self.body,
                    "    let n{node} = mix({c}, {d}, clamp(select(0.0, ({v} - {a}) / ({b} - {a}), {b} != {a}), 0.0, 1.0));"
                );
            }
            NodeKind::Gradient { kind } => {
                self.constants.push([kind.index() as f32, 0.0, 0.0, 0.0]);
                let at = self.input_expr(node, 0, "geometry.position")?;
                // Which ramp is the shape, as a wave's stripes are.
                let f = match kind {
                    GradientKind::Linear => format!("clamp(({at}).x, 0.0, 1.0)"),
                    GradientKind::Quadratic => {
                        format!("clamp(max(({at}).x, 0.0) * max(({at}).x, 0.0), 0.0, 1.0)")
                    }
                    GradientKind::Spherical => format!("max(1.0 - length({at}), 0.0)"),
                };
                let _ = writeln!(self.body, "    let n{node}_f = {f};");
                let _ = writeln!(self.body, "    let n{node}_c = vec3<f32>(n{node}_f);");
            }
            NodeKind::SeparateXyz => {
                self.constants.push([0.0; 4]);
                let c = self.input_expr(node, 0, "geometry.position")?;
                let _ = writeln!(self.body, "    let n{node} = {c};");
            }
            NodeKind::CombineXyz(v) | NodeKind::CombineRgb(v) => {
                self.constants.push([v[0], v[1], v[2], 0.0]);
                let [x, y, z, _] = self.numbers_upto(node, slot, 3)?;
                let _ = writeln!(self.body, "    let n{node} = vec3<f32>({x}, {y}, {z});");
            }
            NodeKind::Surface {
                base_color,
                metallic,
                roughness,
                emission,
                transmission,
                ior,
                alpha,
                clip,
                specular,
                coat,
                coat_roughness,
                sheen_color,
                sheen_roughness,
                anisotropy,
                anisotropy_rotation,
                subsurface,
                subsurface_color,
                subsurface_radius,
                attenuation_color,
                attenuation_distance,
                diffuse_roughness,
                coat_ior,
                coat_tint,
                iridescence,
                iridescence_ior,
                iridescence_thickness,
                shadow_catcher,
                dispersion,
                dispersion_abbe,
            } => {
                // Two slots: the colour and the metallic share one, the
                // roughness has the next. Always both, so that the layout is
                // the graph's shape — see the comment where they are read.
                self.constants
                    .push([base_color.r, base_color.g, base_color.b, metallic]);
                self.constants
                    .push([roughness, emission.r, emission.g, emission.b]);
                self.constants.push([transmission, ior, alpha, clip]);
                // The layers over the plain surface, three slots more: the
                // specular weight and the varnish; the sheen; the stretch's
                // turn. Always all three, as above.
                self.constants
                    .push([specular, coat, coat_roughness, sheen_roughness]);
                self.constants
                    .push([sheen_color.r, sheen_color.g, sheen_color.b, anisotropy]);
                self.constants.push([
                    anisotropy_rotation,
                    subsurface,
                    subsurface_radius,
                    attenuation_distance,
                ]);
                // Two more: the colours light comes back and goes through with.
                self.constants.push([
                    subsurface_color.r,
                    subsurface_color.g,
                    subsurface_color.b,
                    0.0,
                ]);
                self.constants.push([
                    attenuation_color.r,
                    attenuation_color.g,
                    attenuation_color.b,
                    0.0,
                ]);
                // OpenPBR extensions + shadow catcher + spectral dispersion (slots +8..=+10).
                self.constants
                    .push([diffuse_roughness, coat_ior, iridescence, iridescence_ior]);
                self.constants
                    .push([coat_tint.r, coat_tint.g, coat_tint.b, iridescence_thickness]);
                self.constants
                    .push([shadow_catcher, dispersion, dispersion_abbe, 0.0]);
            }
        }
        self.emitted[node] = Some(slot);
        Ok(())
    }

    /// A node's four scalar inputs, each a wire or its slot's channel.
    fn numbers(&self, node: usize, slot: usize) -> Result<[String; 4], CompileError> {
        let mut out: [String; 4] = Default::default();
        for (socket, channel) in ["x", "y", "z", "w"].into_iter().enumerate() {
            out[socket] =
                self.input_expr(node, socket, &format!("material.values[{slot}].{channel}"))?;
        }
        Ok(out)
    }

    /// A node's first `count` scalar inputs, each a wire or its slot's
    /// channel; the rest are the channel alone.
    fn numbers_upto(
        &self,
        node: usize,
        slot: usize,
        count: usize,
    ) -> Result<[String; 4], CompileError> {
        let mut out: [String; 4] = Default::default();
        for (socket, channel) in ["x", "y", "z", "w"].into_iter().enumerate() {
            let fallback = format!("material.values[{slot}].{channel}");
            out[socket] = if socket < count {
                self.input_expr(node, socket, &fallback)?
            } else {
                fallback
            };
        }
        Ok(out)
    }

    /// How the coordinate an input reads moves from a pixel to the next one
    /// across, and to the next one down. `None` when it is what other nodes
    /// made of a coordinate: nobody can say, short of working it out there.
    fn reach(&self, node: usize, socket: usize) -> Option<(String, String)> {
        let point = || ("geometry.position_dx".into(), "geometry.position_dy".into());
        let mut at = (node, socket);
        // No further than there are nodes: a file can say a loop.
        for _ in 0..=self.graph.nodes.len() {
            let Some(link) = self.graph.incoming(at.0, at.1) else {
                return Some(point());
            };
            let from = self.graph.nodes.get(link.from_node)?;
            if from.muted || matches!(from.kind, NodeKind::Reroute { .. }) {
                // Passed on, as `input_expr` does.
                let kind = *from.kind.outputs().get(link.from_socket)?;
                match from.kind.inputs().iter().position(|&s| s == kind) {
                    Some(socket) => at = (link.from_node, socket),
                    None => return Some(point()),
                }
                continue;
            }
            return match (&from.kind, link.from_socket) {
                (NodeKind::TexCoord, 0) => Some(point()),
                (NodeKind::TexCoord, 1) => Some((
                    "vec3<f32>(uv_dx, 0.0)".into(),
                    "vec3<f32>(uv_dy, 0.0)".into(),
                )),
                (NodeKind::Mapping { .. }, _) => {
                    let node = link.from_node;
                    self.reach(node, 0)
                        .map(|_| (format!("n{node}_dx"), format!("n{node}_dy")))
                }
                _ => None,
            };
        }
        None
    }

    /// The last two arguments of a pattern read at the coordinate of an input
    /// times `scale`: how many of its cells one look takes in — none, where
    /// that cannot be told, and then all of it is worked out — and whether it
    /// is looked at or only its slope is wanted.
    fn wide(&self, node: usize, socket: usize, scale: &str) -> String {
        let wide = match self.reach(node, socket) {
            Some((dx, dy)) => format!("kr_wide({dx}, {dy}) * abs({scale})"),
            None => "0.0".into(),
        };
        format!("{wide}, {}", self.look)
    }

    /// Whether anything reads an output.
    fn feeds(&self, node: usize, socket: usize) -> bool {
        self.graph
            .links
            .iter()
            .any(|l| l.from_node == node && l.from_socket == socket)
    }

    /// The surface gradient a normal input carries: what every bump up its
    /// wire adds, in object space. Zero when nothing bumps it.
    fn gradient_expr(&self, node: usize, socket: usize) -> Result<String, CompileError> {
        let Some(link) = self.graph.incoming(node, socket) else {
            return Ok("vec3<f32>(0.0)".to_string());
        };
        let from = self
            .graph
            .nodes
            .get(link.from_node)
            .ok_or(CompileError::BrokenLink)?;
        // Muted, a node adds nothing of its own and passes on what is below
        // it, as `input_expr` does with the normal beside this.
        if from.muted {
            return match from.kind {
                NodeKind::Bump { .. } => self.gradient_expr(link.from_node, 3),
                NodeKind::Bevel { .. } => self.gradient_expr(link.from_node, 1),
                NodeKind::Reroute { .. } => self.gradient_expr(link.from_node, 0),
                _ => Ok("vec3<f32>(0.0)".to_string()),
            };
        }
        Ok(match from.kind {
            NodeKind::Bump { .. } => {
                let below = self.gradient_expr(link.from_node, 3)?;
                if below == "vec3<f32>(0.0)" {
                    format!("n{}_g", link.from_node)
                } else {
                    format!("(n{}_g + {below})", link.from_node)
                }
            }
            NodeKind::Bevel { .. } => self.gradient_expr(link.from_node, 1)?,
            NodeKind::Reroute { .. } => self.gradient_expr(link.from_node, 0)?,
            _ => "vec3<f32>(0.0)".to_string(),
        })
    }

    /// The number a wire brings, when it comes from a Value node — through
    /// any reroutes on the way.
    fn value_behind(&self, node: usize, socket: usize) -> Option<f32> {
        let mut at = (node, socket);
        // No further than there are nodes: a file can say a loop.
        for _ in 0..=self.graph.nodes.len() {
            let link = self.graph.incoming(at.0, at.1)?;
            match self.graph.nodes.get(link.from_node)?.kind {
                NodeKind::Value(v) => return Some(v),
                NodeKind::Reroute { .. } => at = (link.from_node, 0),
                _ => return None,
            }
        }
        None
    }

    /// The CAD bevel rounding radius carried along a normal wire (zero when no
    /// [`NodeKind::Bevel`] feeds the normal chain).
    fn bevel_expr(&self, node: usize, socket: usize) -> Result<String, CompileError> {
        let Some(link) = self.graph.incoming(node, socket) else {
            return Ok("0.0".to_string());
        };
        let from = self
            .graph
            .nodes
            .get(link.from_node)
            .ok_or(CompileError::BrokenLink)?;
        if from.muted {
            return match from.kind {
                NodeKind::Bevel { .. } => self.bevel_expr(link.from_node, 1),
                NodeKind::Bump { .. } => self.bevel_expr(link.from_node, 3),
                _ => Ok("0.0".to_string()),
            };
        }
        Ok(match from.kind {
            NodeKind::Bevel { .. } => format!("n{}_bevel", link.from_node),
            NodeKind::Bump { .. } => self.bevel_expr(link.from_node, 3)?,
            NodeKind::Reroute { .. } => self.bevel_expr(link.from_node, 0)?,
            _ => "0.0".to_string(),
        })
    }

    /// What feeds one input: a wire's expression, or the fallback.
    fn input_expr(
        &self,
        node: usize,
        socket: usize,
        fallback: &str,
    ) -> Result<String, CompileError> {
        self.input_expr_depth(node, socket, fallback, 0)
    }

    fn input_expr_depth(
        &self,
        node: usize,
        socket: usize,
        fallback: &str,
        depth: usize,
    ) -> Result<String, CompileError> {
        if depth > 64 {
            return Ok(fallback.to_string());
        }
        let Some(link) = self.graph.incoming(node, socket) else {
            return Ok(fallback.to_string());
        };
        let from = self
            .graph
            .nodes
            .get(link.from_node)
            .ok_or(CompileError::BrokenLink)?;
        let kind = *from
            .kind
            .outputs()
            .get(link.from_socket)
            .ok_or(CompileError::BrokenLink)?;
        if from.muted || matches!(from.kind, NodeKind::Reroute { .. }) {
            // Bypass: forward the first input socket matching the requested output type,
            // or fall back to the downstream socket's own default value.
            if let Some(in_idx) = from.kind.inputs().iter().position(|&s| s == kind) {
                return self.input_expr_depth(link.from_node, in_idx, fallback, depth + 1);
            }
            return Ok(fallback.to_string());
        }
        Ok(match (&from.kind, kind) {
            // An image's two outputs come out of one sample, which is why the
            // statement names the whole `vec4` and the sockets slice it.
            (NodeKind::Image { .. }, Socket::Color) => format!("n{}_rgba.rgb", link.from_node),
            (NodeKind::Image { .. }, Socket::Scalar) => format!("n{}_rgba.a", link.from_node),
            // A procedural texture names its number and its colour apart,
            // because only some of them compute both.
            (
                NodeKind::Noise { .. }
                | NodeKind::Voronoi { .. }
                | NodeKind::Checker { .. }
                | NodeKind::Wave { .. }
                | NodeKind::Gradient { .. },
                Socket::Scalar,
            ) => format!("n{}_f", link.from_node),
            (
                NodeKind::Noise { .. }
                | NodeKind::Voronoi { .. }
                | NodeKind::Checker { .. }
                | NodeKind::Wave { .. }
                | NodeKind::Gradient { .. },
                _,
            ) => format!("n{}_c", link.from_node),
            (NodeKind::LayerWeight { .. }, _) => match link.from_socket {
                0 => format!("n{}_fr", link.from_node),
                _ => format!("n{}_fa", link.from_node),
            },
            (NodeKind::TexCoord, _) => match link.from_socket {
                0 => "geometry.position".to_string(),
                1 => "vec3<f32>(uv, 0.0)".to_string(),
                _ => "geometry.normal".to_string(),
            },
            (NodeKind::SeparateRgb | NodeKind::SeparateXyz, _) => {
                let channel = ["x", "y", "z"]
                    .get(link.from_socket)
                    .ok_or(CompileError::BrokenLink)?;
                format!("n{}.{channel}", link.from_node)
            }
            _ => format!("n{}", link.from_node),
        })
    }
}

/// What a path tracer declares once, ahead of every material it runs: the
/// two structs the material functions trade in, and the noise library.
///
/// Once rather than per material, because a module with two `struct
/// MaterialSample`s does not compile — which is also why
/// [`for_tracer`] strips them from each material.
pub fn tracer_declarations() -> String {
    format!(
        "struct MaterialGeometry {{ position: vec3<f32>, normal: vec3<f32>, position_dx: vec3<f32>, position_dy: vec3<f32>, facing: f32, level: bool }}\nstruct MaterialSample {{ surface: Surface, normal: vec3<f32>, gradient: vec3<f32>, emission: vec3<f32>, transmission: f32, ior: f32, alpha: f32, clip: f32, occlusion: f32, bevel_radius: f32, shadow_catcher: f32, dispersion: f32, dispersion_abbe: f32 }}\n{TEXEL}{PROCEDURAL}"
    )
}

/// What the path tracer calls a compiled material's function: the same name
/// for the same code, whichever material and whichever run it came from.
pub fn tracer_name(compiled: &Compiled) -> String {
    // FNV-1a, which does not change from one build to the next as the
    // standard library's hash may.
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in compiled.wgsl.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// A compiled material rewritten to run inside the path tracer, as
/// `material_sample_{name}` with [`tracer_name`]'s name.
///
/// **The same code, not a second interpretation of the graph.** What the
/// viewport runs is what this returns, with its names moved: the tracer has
/// one buffer of every material's constants rather than a uniform each, and
/// one list of the scene's images rather than bindings each. So each
/// `material.values[slot]` reads that buffer `slot` past `pt_values_at` —
/// which the tracer sets to where this material's own begin before it calls —
/// and each sample of an image asks `pt_image` for the one that its own slot
/// ([`Compiled::image_slots`]) names.
///
/// **Neither a material's numbers nor which images it has are in the code**,
/// so twenty paints that differ in their colour, or in their pictures, are one
/// function with twenty sets of numbers. A scene's shader is then as long as
/// it has kinds of material, not as it has materials: it is built sooner, a
/// new paint needs none built at all, and rays that land on different paints
/// still run the same code.
pub fn for_tracer(compiled: &Compiled) -> String {
    let name = tracer_name(compiled);
    let code = compiled.wgsl.replace(PROCEDURAL, "").replace(TEXEL, "");
    let mut out = String::new();
    for line in code.lines() {
        // The declarations the tracer makes once, and the bindings it has
        // its own of.
        if line.starts_with("struct MaterialConstants")
            || line.starts_with("struct MaterialSample")
            || line.starts_with("struct MaterialGeometry")
            || line.starts_with("@group(")
        {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    let out = out
        .replace(
            "fn material_sample(",
            &format!("fn material_sample_{name}("),
        )
        .replace("kr_height_", &format!("kr_height_{name}_"));
    let out = renumber(&out, "material.values[", "]", |n| {
        format!("pt_material_values[pt_values_at + {n}u]")
    });
    // Whoever hands the tracer the constants says in an image's slot which of
    // the scene's it is.
    compiled
        .image_slots
        .iter()
        .enumerate()
        .fold(out, |out, (k, slot)| {
            out.replace(
                &format!("textureSampleGrad(material_image_{k}, material_sampler, "),
                &format!("pt_image(pt_material_values[pt_values_at + {slot}u], "),
            )
        })
}

/// Replaces each `{open}N{close}` with `with(N)`; anything else after
/// `open` is left as it was.
fn renumber(text: &str, open: &str, close: &str, with: impl Fn(u32) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(open) {
        out.push_str(&rest[..at]);
        let after = &rest[at + open.len()..];
        match after
            .find(close)
            .and_then(|end| Some((end, after[..end].trim().parse::<u32>().ok()?)))
        {
            Some((end, n)) => {
                out.push_str(&with(n));
                rest = &after[end + close.len()..];
            }
            None => {
                out.push_str(open);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The image coordinate of a texture coordinate, and of a step in one: wrapped,
/// and turned so that V runs up the picture.
const TEXEL: &str = "fn kr_texel(uv: vec2<f32>) -> vec2<f32> { return vec2<f32>(fract(uv.x), 1.0 - fract(uv.y)); }\nfn kr_down(d: vec2<f32>) -> vec2<f32> { return vec2<f32>(d.x, -d.y); }\n";

/// What the procedural textures are made of, written once into a material
/// that uses any.
///
/// Hashed with integers (Jarzynski and Olano's PCG3D) rather than the
/// `fract(sin(...))` every listing uses: that one depends on how a GPU rounds
/// a large sine, so the same material would be a different texture on
/// another vendor's card — and a different one again in the path tracer.
///
/// `kr_` on every name, because this lands in the same module as the shading
/// library and a pass's own functions.
const PROCEDURAL: &str = r#"
// PCG3D, all but its first step: see `kr_seed`.
fn kr_stir(seed: vec3<u32>) -> vec3<u32> {
    var v = seed;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3<u32>(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

// Its first step, for a lattice point. Being a multiplication and a sum, it is
// taken once for a whole neighbourhood: the next point along has 1664525 more.
fn kr_seed(c: vec3<f32>) -> vec3<u32> {
    return bitcast<vec3<u32>>(vec3<i32>(c)) * 1664525u + vec3<u32>(1013904223u);
}

// Three numbers in [0, 1) for a lattice point.
fn kr_cell(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(kr_stir(kr_seed(c))) * (1.0 / 4294967296.0);
}

// How far one look at a pattern reaches: what a pixel covers of it.
fn kr_wide(dx: vec3<f32>, dy: vec3<f32>) -> f32 {
    return sqrt(max(dot(dx, dx), dot(dy, dy)));
}

// How much is made of a pattern when one look takes in `wide` of its cells.
// Of a bump's height, whose slope is all that is asked (`look` false), all up
// to one cell and nothing from two: the slope from one to the next but one is
// no surface's. Of a colour, all up to four and nothing from eight: averaged
// over a pixel, grains a quarter as wide still show a little.
fn kr_shown(wide: f32, look: bool) -> f32 {
    return clamp(2.0 - wide * select(1.0, 0.25, look), 0.0, 1.0);
}

fn kr_corner(seed: vec3<u32>, f: vec3<f32>, o: vec3<u32>) -> f32 {
    let slope = vec3<f32>(kr_stir(seed + o * 1664525u)) * (2.0 / 4294967296.0) - vec3<f32>(1.0);
    return dot(slope, f - vec3<f32>(o));
}

// Gradient noise, roughly -1 to 1. Its eight corners in four turns: a compiler
// writes a function out wherever it is called, and every octave of every
// texture calls this one.
fn kr_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * f * (f * (f * 6.0 - vec3<f32>(15.0)) + vec3<f32>(10.0));
    let seed = kr_seed(i);
    var sum = 0.0;
    for (var c = 0u; c < 4u; c++) {
        let o = vec3<u32>(0u, c & 1u, c >> 1u);
        let near = mix(vec2<f32>(1.0) - u.yz, u.yz, vec2<f32>(o.yz));
        let along = mix(kr_corner(seed, f, o), kr_corner(seed, f, o + vec3<u32>(1u, 0u, 0u)), u.x);
        sum += near.x * near.y * along;
    }
    return sum;
}

// Octaves of noise, zero to one. A fractional detail fades the last octave in,
// so dragging the number does not jump.
//
// `wide` is how many of the pattern's cells one look takes in. An octave much
// finer than that is not worked out (`kr_shown`): it is something else at
// every look, and all that comes of it is how far it spreads the number. So
// one random number, of that spread, stands for it and all the finer ones, and
// a colour ramp gives as much of each colour as it would have, from however
// far. For a slope nothing stands for them.
fn kr_fbm(p: vec3<f32>, detail: f32, roughness: f32, wide: f32, look: bool) -> f32 {
    let octaves = clamp(detail, 0.0, 15.0);
    let whole = i32(floor(octaves));
    let part = octaves - f32(whole);
    // Short of one, where the sum of a series divides by nothing.
    let gain = clamp(roughness, 0.0, 0.9999);
    var sum = 0.0;
    var norm = 0.0;
    var amplitude = 1.0;
    var frequency = 1.0;
    var value = 0.0;
    // What is left out: its variance, and the first octave it is left out of.
    var missing = 0.0;
    var finer = 0.0;
    for (var o = 0; o <= whole + i32(part > 0.0); o++) {
        let shown = kr_shown(wide * frequency, look);
        if shown < 1.0 && finer == 0.0 {
            finer = frequency;
        }
        if shown <= 0.0 {
            // This octave and all that are left, summed as the series they are.
            let end = pow(gain, octaves + 1.0);
            norm = (1.0 - end) / (1.0 - gain);
            missing += max(amplitude * amplitude - end * end, 0.0) / (1.0 - gain * gain);
            value = sum / norm;
            break;
        }
        let there = select(part, 1.0, o <= whole);
        sum += amplitude * shown * kr_noise(p * frequency);
        missing += amplitude * amplitude * there * there * (1.0 - shown * shown);
        norm += amplitude;
        amplitude *= gain;
        frequency *= 2.0;
        value = mix(value, sum / norm, there);
    }
    if look && missing > 0.0 {
        // Three hashed numbers together spread by one, and an octave by 0.191.
        // Another cell's, as this one's are the slopes of the noise itself.
        let any = dot(kr_cell(floor(p * finer) + vec3<f32>(113.0, 57.0, 71.0)), vec3<f32>(2.0)) - 3.0;
        value += any * 0.191 * sqrt(missing) / norm;
    }
    return clamp(value * 0.5 + 0.5, 0.0, 1.0);
}

// The noise texture: one number, or three for a colour (`count`), read where
// the point is pushed to by noise of its own when it is distorted, as
// Blender's is. All of it in turns, from the one place in the code.
fn kr_clouds(p: vec3<f32>, detail: f32, roughness: f32, distortion: f32, count: i32, wide: f32, look: bool) -> vec3<f32> {
    var at = p;
    var push = vec3<f32>(0.0);
    var read = vec3<f32>(0.0);
    for (var i = select(0, -3, distortion != 0.0); i < count; i++) {
        // The three below zero are the push, along one axis after another.
        let one = vec3<f32>(vec3<i32>(select(i, i + 3, i < 0)) == vec3<i32>(0, 1, 2));
        let aside = select(one.y * vec3<f32>(17.3, 5.1, 9.7) + one.z * vec3<f32>(3.9, 23.2, 13.4), one * 13.5, i < 0);
        let f = kr_fbm(at + aside, detail, roughness, wide, look);
        if i < 0 {
            push += one * f;
        } else {
            read += one * f;
        }
        if i == -1 {
            at = p + (push * 2.0 - vec3<f32>(1.0)) * distortion;
        }
    }
    return read;
}

// The distance to the nearest scattered point, and that point's cell's colour.
// `wide` and `look` are as `kr_fbm` has them: where one look takes in many
// cells, the eight about the point are asked and not all that could have it.
fn kr_voronoi(p: vec3<f32>, randomness: f32, wide: f32, look: bool) -> vec4<f32> {
    let shown = kr_shown(wide, look);
    if shown <= 0.0 && !look {
        return vec4<f32>(0.5);
    }
    let i = floor(p);
    let f = p - i;
    let seed = kr_seed(i);
    let first = select(vec3<i32>(-1), -vec3<i32>(f < vec3<f32>(0.5)), shown <= 0.0);
    let last = first + select(2, 1, shown <= 0.0);
    var best = 1e18;
    var cell = vec3<i32>(0);
    for (var z = first.z; z <= last.z; z++) {
        for (var y = first.y; y <= last.y; y++) {
            for (var x = first.x; x <= last.x; x++) {
                let o = vec3<i32>(x, y, z);
                let point = vec3<f32>(kr_stir(seed + bitcast<vec3<u32>>(o) * 1664525u)) * (1.0 / 4294967296.0);
                let away = vec3<f32>(o) + point * randomness - f;
                let d = dot(away, away);
                if d < best {
                    best = d;
                    cell = o;
                }
            }
        }
    }
    let colour = kr_cell(i + vec3<f32>(cell) + vec3<f32>(71.0, 37.0, 11.0));
    return mix(vec4<f32>(0.5), vec4<f32>(sqrt(best), colour), select(shown, 1.0, look));
}

// One where the cube the point is in is even, zero where odd. Nudged off the
// integers so a face lying exactly on one does not flicker between the two.
fn kr_checker(p: vec3<f32>) -> f32 {
    let c = floor(p * 0.999999 + vec3<f32>(1e-6));
    let s = c.x + c.y + c.z;
    return select(0.0, 1.0, s - 2.0 * floor(s * 0.5) < 0.5);
}

// Rotated about X, then Y, then Z, by angles in radians: Blender's XYZ Euler.
fn kr_rotate(p: vec3<f32>, r: vec3<f32>) -> vec3<f32> {
    let c = cos(r);
    let s = sin(r);
    let x = vec3<f32>(p.x, c.x * p.y - s.x * p.z, s.x * p.y + c.x * p.z);
    let y = vec3<f32>(c.y * x.x + s.y * x.z, x.y, -s.y * x.x + c.y * x.z);
    return vec3<f32>(c.z * y.x - s.z * y.y, s.z * y.x + c.z * y.y, y.z);
}

// The share a dielectric of relative index `eta` reflects, light arriving
// at `c`, the cosine to its normal: Blender's `fresnel_dielectric_cos`.
fn kr_fresnel(c: f32, eta: f32) -> f32 {
    let g2 = eta * eta - 1.0 + c * c;
    if g2 <= 0.0 {
        return 1.0;
    }
    let g = sqrt(g2);
    let a = (g - c) / (g + c);
    let b = (c * (g + c) - 1.0) / (c * (g - c) + 1.0);
    return 0.5 * a * a * (1.0 + b * b);
}

// Layer Weight's facing: one at the rim, bent by the blend.
fn kr_facing(c: f32, blend: f32) -> f32 {
    var f = abs(c);
    if blend != 0.5 {
        let b = clamp(blend, 0.0, 0.99999);
        f = pow(f, select(0.5 / (1.0 - b), 2.0 * b, b < 0.5));
    }
    return 1.0 - f;
}

// Blender's sine profile, along the diagonal or out from the origin: some
// three waves to a cell. `wide` and `look` are as `kr_fbm` has them.
fn kr_wave(p: vec3<f32>, rings: bool, distortion: f32, detail: f32, detail_scale: f32, wide: f32, look: bool) -> f32 {
    var n = (p.x + p.y + p.z) * 10.0;
    if rings {
        n = length(p) * 20.0;
    }
    if distortion != 0.0 {
        n += distortion * (kr_fbm(p * detail_scale, detail, 0.5, wide * abs(detail_scale), look) * 2.0 - 1.0);
    }
    let shown = select(kr_shown(wide * 3.0, false), 1.0, look);
    return 0.5 + 0.5 * shown * sin(n - 1.5707963);
}

// Threads over and under each other, a cell to a thread, in whichever of the
// three planes the surface lies nearest to (`across`, its normal in the
// pattern's space, however long; `normal` where that is not known). A half in
// the gaps between them, and all over where one look takes in many threads:
// as far above it for the one way's as below it for the other's.
fn kr_weave(p: vec3<f32>, across: vec3<f32>, normal: vec3<f32>, twill: bool, wide: f32, look: bool) -> f32 {
    let shown = kr_shown(wide * 2.0, false);
    if shown <= 0.0 {
        return 0.5;
    }
    let n = abs(select(normal, across, dot(across, across) > 0.0));
    var at = p.xy;
    if n.x > max(n.y, n.z) {
        at = p.yz;
    } else if n.y > n.z {
        at = p.xz;
    }
    // Off the integers, so a flat side lying on one does not flicker.
    at = at + vec2<f32>(1e-4);
    let cell = floor(at);
    let f = at - cell;
    // Which step of its repeat the cell is, and for how many a thread is up.
    let up = select(1.0, 2.0, twill);
    let turn = cell.x + cell.y;
    let step = turn - 2.0 * up * floor(turn / (2.0 * up));
    let first = step < up;
    let across_it = 2.0 * select(f.x, f.y, first) - 1.0;
    let along = 2.0 * select(step - up + f.y, step + f.x, first) / up - 1.0;
    let round = 1.0 - across_it * across_it;
    let dive = 1.0 - along * along * along * along;
    return 0.5 + select(-0.5, 0.5, first) * round * dive * shown;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_math::SceneRgb;
    use kreate_scene::shader::{Link, Node};

    fn flat() -> ShaderGraph {
        ShaderGraph::standard("Grey", SceneRgb::new(0.8, 0.7, 0.6), 0.25, 0.4)
    }

    #[test]
    fn emission_rides_beside_the_roughness() {
        // In the slot the roughness already has, so a glow changes a number
        // and never the shape of the constants — the pipeline cache's key.
        let mut g = flat();
        let plain = compile(&g).expect("compiles");
        if let NodeKind::Surface { emission, .. } = &mut g.nodes[0].kind {
            *emission = SceneRgb::new(3.0, 2.0, 1.0);
        }
        let glowing = compile(&g).expect("compiles");
        assert_eq!(plain.wgsl, glowing.wgsl);
        assert_eq!(glowing.constants[1], [0.4, 3.0, 2.0, 1.0]);
        assert!(glowing
            .wgsl
            .contains("out.emission = material.values[1].yzw;"));
    }

    /// Each new node wired to where the surface reads its type, through a
    /// noise for a point: compiles, and validates as WGSL.
    #[test]
    fn the_rim_masks_ranges_gradients_and_combines_compile_and_validate() {
        let wire = |g: &mut ShaderGraph, from: usize, socket: usize, to: usize, at: usize| {
            g.link(Link {
                from_node: from,
                from_socket: socket,
                to_node: to,
                to_socket: at,
            })
            .expect("connects");
        };
        for tag in [
            "fresnel",
            "layer_weight",
            "map_range",
            "gradient",
            "separate_xyz",
            "combine_xyz",
            "combine_rgb",
        ] {
            let kind = NodeKind::new_of(tag).expect("a kind");
            let outputs = kind.outputs().to_vec();
            let mut g = flat();
            let n = g.add_node(Node::new(tag, kind)).unwrap();
            for (socket, ty) in outputs.iter().enumerate() {
                match ty {
                    Socket::Color => wire(&mut g, n, socket, 0, 0),
                    Socket::Scalar => wire(&mut g, n, socket, 0, 1 + socket % 2),
                    Socket::Coordinate => {
                        let noise = g
                            .add_node(Node::new("N", NodeKind::new_of("noise").unwrap()))
                            .unwrap();
                        wire(&mut g, n, socket, noise, 4);
                        wire(&mut g, noise, 0, 0, 2);
                    }
                    Socket::Vector => unreachable!("{tag}"),
                }
            }
            // A point fed in where one is read, so the input side is
            // exercised too.
            if g.nodes[n].kind.inputs().first() == Some(&Socket::Coordinate) {
                let coord = g
                    .add_node(Node::new("T", NodeKind::new_of("tex_coord").unwrap()))
                    .unwrap();
                wire(&mut g, coord, 0, n, 0);
            }
            let compiled = compile(&g).unwrap_or_else(|e| panic!("{tag}: {e:?}"));
            validates(&compiled);
        }
    }

    #[test]
    fn every_math_operation_compiles_and_the_unary_ones_read_one_number() {
        for op in MathOp::ALL {
            let mut g = flat();
            let m = g
                .add_node(Node::new("M", NodeKind::Math { op, a: 0.3, b: 2.0 }))
                .unwrap();
            g.link(Link {
                from_node: m,
                from_socket: 0,
                to_node: 0,
                to_socket: 2,
            })
            .unwrap();
            let compiled = compile(&g).expect("compiles");
            validates(&compiled);
            assert_eq!(
                MathOp::from_index(op.index()),
                op,
                "{} keeps its number",
                op.tag()
            );
            let slot = compiled
                .constants
                .iter()
                .position(|c| *c == [0.3, 2.0, 0.0, 0.0])
                .expect("the math's slot");
            assert_eq!(
                compiled
                    .wgsl
                    .contains(&format!("material.values[{slot}].y")),
                !op.unary(),
                "{}",
                op.tag()
            );
        }
        // The seven a file from before knew keep their numbers.
        assert_eq!(MathOp::from_index(6), MathOp::Maximum);
    }

    #[test]
    fn a_map_range_takes_two_slots_and_a_fresnel_reads_the_facing() {
        let mut g = flat();
        let r = g
            .add_node(Node::new("R", NodeKind::new_of("map_range").unwrap()))
            .unwrap();
        g.link(Link {
            from_node: r,
            from_socket: 0,
            to_node: 0,
            to_socket: 2,
        })
        .unwrap();
        let compiled = compile(&g).expect("compiles");
        assert!(compiled.constants.contains(&[1.0, 0.0, 1.0, 0.0]));
        assert!(compiled.constants.contains(&[1.0, 0.0, 0.0, 0.0]));

        let mut g = flat();
        let f = g
            .add_node(Node::new("F", NodeKind::new_of("fresnel").unwrap()))
            .unwrap();
        g.link(Link {
            from_node: f,
            from_socket: 0,
            to_node: 0,
            to_socket: 1,
        })
        .unwrap();
        let compiled = compile(&g).expect("compiles");
        assert!(compiled.wgsl.contains("kr_fresnel(geometry.facing"));
        assert!(compiled.constants.contains(&[1.45, 0.0, 0.0, 0.0]));
    }

    /// An image identity, which only a document can hand out.
    ///
    /// A real one rather than a placeholder, because a node with no image takes
    /// the white fallback and never samples anything — which is how the first
    /// version of the sampling test asked its question of a branch that does
    /// not sample.
    fn an_image() -> kreate_scene::document::ImageId {
        let mut doc = kreate_scene::Document::new();
        doc.add_image(kreate_scene::Image::new(
            "Albedo",
            16,
            16,
            kreate_scene::PixelFormat::Rgba8,
        ))
    }

    /// Parses the emitted function against a stand-in for the real `Surface`.
    ///
    /// A stand-in and not the real library, because that lives in
    /// `kreate-render` and this crate does not depend on it. What binds the two
    /// is a test *there* that composes this output against the real thing —
    /// this one only says the generated text is WGSL at all.
    fn parses(compiled: &Compiled) {
        let source = format!(
            "struct Surface {{ base_color: vec3<f32>, metallic: f32, roughness: f32, specular: f32, ior: f32, coat: f32, coat_roughness: f32, sheen_color: vec3<f32>, sheen_roughness: f32, anisotropy: f32, anisotropy_rotation: f32, tangent: vec3<f32>, subsurface: f32, subsurface_color: vec3<f32>, subsurface_radius: f32, attenuation_color: vec3<f32>, attenuation_distance: f32, diffuse_roughness: f32, coat_ior: f32, coat_tint: vec3<f32>, iridescence: f32, iridescence_ior: f32, iridescence_thickness: f32, diffuse_weight: f32 }} fn surface_default() -> Surface {{ var s: Surface; s.ior = 1.5; s.specular = 1.0; s.coat_ior = 1.5; s.coat_tint = vec3<f32>(1.0); s.iridescence_ior = 1.3; s.iridescence_thickness = 400.0; s.diffuse_weight = 1.0; return s; }}\n{}",
            compiled.wgsl
        );
        naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    /// Parses and validates, against the stand-in `Surface`.
    pub(super) fn validates(compiled: &Compiled) {
        let source = format!(
            "struct Surface {{ base_color: vec3<f32>, metallic: f32, roughness: f32, specular: f32, ior: f32, coat: f32, coat_roughness: f32, sheen_color: vec3<f32>, sheen_roughness: f32, anisotropy: f32, anisotropy_rotation: f32, tangent: vec3<f32>, subsurface: f32, subsurface_color: vec3<f32>, subsurface_radius: f32, attenuation_color: vec3<f32>, attenuation_distance: f32, diffuse_roughness: f32, coat_ior: f32, coat_tint: vec3<f32>, iridescence: f32, iridescence_ior: f32, iridescence_thickness: f32, diffuse_weight: f32 }} fn surface_default() -> Surface {{ var s: Surface; s.ior = 1.5; s.specular = 1.0; s.coat_ior = 1.5; s.coat_tint = vec3<f32>(1.0); s.iridescence_ior = 1.3; s.iridescence_thickness = 400.0; s.diffuse_weight = 1.0; return s; }}\n{}",
            compiled.wgsl
        );
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    #[test]
    fn every_physical_material_compiles() {
        // The library's finishes are graphs nobody drew in an editor; each
        // is WGSL the renderers will take, or a material that draws black.
        for m in kreate_scene::material_library::LIBRARY {
            if let Some(graph) = m.material(m.id).graph {
                let compiled = compile(&graph).unwrap_or_else(|e| panic!("{}: {e:?}", m.id));
                validates(&compiled);
            }
        }
    }

    /// Every procedural texture, each output wired somewhere: noise's colour
    /// mixed with a checker by a voronoi's distance into the base colour, a
    /// wave's number into the roughness and the noise's into the metallic.
    fn procedural(wave: WaveKind, noise_scale: f32) -> ShaderGraph {
        let mut g = flat();
        let add = |g: &mut ShaderGraph, kind| g.add_node(Node::new("n", kind)).expect("added");
        let noise = add(
            &mut g,
            NodeKind::Noise {
                scale: noise_scale,
                detail: 2.5,
                roughness: 0.5,
                distortion: 0.3,
            },
        );
        let voronoi = add(&mut g, NodeKind::new_of("voronoi").expect("a kind"));
        let checker = add(&mut g, NodeKind::new_of("checker").expect("a kind"));
        let wave = add(
            &mut g,
            NodeKind::Wave {
                kind: wave,
                scale: 2.0,
                distortion: 3.0,
                detail: 2.0,
                detail_scale: 1.0,
            },
        );
        let mix = add(&mut g, NodeKind::MixColor { factor: 0.5 });
        for (from, fs, to, ts) in [
            (voronoi, 0, mix, 0),
            (noise, 1, mix, 1),
            (checker, 0, mix, 2),
            (voronoi, 1, checker, 0),
            (mix, 0, 0, 0),
            (wave, 1, 0, 2),
            (noise, 0, 0, 1),
            (checker, 1, wave, 0),
        ] {
            g.link(Link {
                from_node: from,
                from_socket: fs,
                to_node: to,
                to_socket: ts,
            })
            .unwrap_or_else(|e| panic!("{from}->{to}: {e:?}"));
        }
        g
    }

    #[test]
    fn procedural_textures_compile_and_type_check() {
        for kind in WaveKind::ALL {
            let compiled = compile(&procedural(kind, 5.0)).expect("compiles");
            validates(&compiled);
            assert_eq!(compiled.wgsl.matches("fn kr_fbm(").count(), 1);
            assert!(compiled.wgsl.contains("geometry.position"));
        }
        // Each unwired, too: the fallbacks are expressions of their own.
        for tag in ["noise", "voronoi", "checker", "wave"] {
            let mut g = flat();
            let node = g
                .add_node(Node::new("n", NodeKind::new_of(tag).expect("a kind")))
                .expect("added");
            let colour = node_output(&g, node, Socket::Color);
            g.link(Link {
                from_node: node,
                from_socket: colour,
                to_node: 0,
                to_socket: 0,
            })
            .expect("a colour into the base colour");
            validates(&compile(&g).expect("compiles"));
        }
    }

    fn node_output(g: &ShaderGraph, node: usize, socket: Socket) -> usize {
        g.nodes[node]
            .kind
            .outputs()
            .iter()
            .position(|s| *s == socket)
            .expect("the socket")
    }

    #[test]
    fn a_textures_numbers_are_constants_and_its_kind_is_the_shape() {
        // A scale typed into a panel must not recompile; bands to rings must,
        // because it is a different function.
        let a = compile(&procedural(WaveKind::Bands, 5.0)).expect("compiles");
        let b = compile(&procedural(WaveKind::Bands, 9.0)).expect("compiles");
        let c = compile(&procedural(WaveKind::Rings, 5.0)).expect("compiles");
        assert_eq!(a.wgsl, b.wgsl);
        assert_ne!(a.constants, b.constants);
        assert_ne!(a.wgsl, c.wgsl);
    }

    #[test]
    fn a_box_projected_image_samples_three_ways_and_type_checks() {
        let mut g = flat();
        let image = g
            .add_node(Node::new(
                "Tiles",
                NodeKind::Image {
                    image: Some(an_image()),
                    projection: Projection::Box,
                    blend: 0.3,
                    scale: 2.0,
                },
            ))
            .expect("added");
        g.link(Link {
            from_node: image,
            from_socket: 0,
            to_node: 0,
            to_socket: 0,
        })
        .expect("a colour into the base colour");
        let compiled = compile(&g).expect("compiles");
        validates(&compiled);
        // One image, sampled down each axis.
        assert_eq!(compiled.images.len(), 1);
        assert_eq!(compiled.wgsl.matches("textureSampleGrad").count(), 3);
        // The blend and scale sit after the image's own slot.
        let slot = compiled.image_slots[0];
        assert_eq!(compiled.constants[slot + 1][..2], [0.3, 2.0]);
    }

    #[test]
    fn a_bump_reads_its_height_three_times_and_chains_with_a_normal_map() {
        let mut g = flat();
        let add = |g: &mut ShaderGraph, kind| g.add_node(Node::new("n", kind)).expect("added");
        let noise = add(&mut g, NodeKind::new_of("noise").expect("a kind"));
        let bump = add(&mut g, NodeKind::new_of("bump").expect("a kind"));
        let image = add(&mut g, NodeKind::image(Some(an_image())));
        let map = add(&mut g, NodeKind::NormalMap { strength: 1.0 });
        let second = add(&mut g, NodeKind::new_of("bump").expect("a kind"));
        let wave = add(&mut g, NodeKind::new_of("wave").expect("a kind"));
        for (from, fs, to, ts) in [
            (noise, 0, bump, 2),
            (image, 0, map, 0),
            (map, 0, bump, 3),
            (wave, 1, second, 2),
            (bump, 0, second, 3),
            (second, 0, 0, 3),
            // The same noise also colours the surface: it is in the body and
            // in the height function both.
            (noise, 1, 0, 0),
        ] {
            g.link(Link {
                from_node: from,
                from_socket: fs,
                to_node: to,
                to_socket: ts,
            })
            .unwrap_or_else(|e| panic!("{from}->{to}: {e:?}"));
        }
        let compiled = compile(&g).expect("compiles");
        validates(&compiled);
        // In turns, from one place in the code.
        let height = format!("kr_height_{bump}(");
        assert_eq!(compiled.wgsl.matches(&height).count(), 2);
        assert!(compiled.wgsl.contains("i < 3"));
        assert!(compiled
            .wgsl
            .contains(&format!("out.gradient = (n{second}_g + n{bump}_g);")));
        // The normal map's tilt goes through both bumps to the surface.
        assert!(compiled.wgsl.contains(&format!("let n{bump} = n{map};")));
    }

    #[test]
    fn a_pattern_is_told_how_much_of_it_a_look_takes_in() {
        // Read at the point, at the UV, through a Mapping (which stretches the
        // look as it does the point), and at what other nodes made of a
        // point, which nobody can say of; as a colour and as a bump's height.
        let mut g = flat();
        let add = |g: &mut ShaderGraph, tag| {
            g.add_node(Node::new("n", NodeKind::new_of(tag).expect("a kind")))
                .expect("added")
        };
        let link = |g: &mut ShaderGraph, from_node, from_socket, to_node, to_socket| {
            g.link(Link {
                from_node,
                from_socket,
                to_node,
                to_socket,
            })
            .unwrap_or_else(|e| panic!("{from_node}->{to_node}: {e:?}"));
        };
        let noise = add(&mut g, "noise");
        let bump = add(&mut g, "bump");
        link(&mut g, noise, 0, 0, 2);
        link(&mut g, noise, 0, bump, 2);
        link(&mut g, bump, 0, 0, 3);
        let told = |g: &ShaderGraph| -> Vec<String> {
            let c = compile(g).expect("compiles");
            validates(&c);
            c.wgsl
                .lines()
                .filter(|l| l.contains(&format!("let n{noise}_c = kr_clouds(")))
                .map(|l| {
                    let from = l.find(", 1, ").expect("one number") + 5;
                    l[from..].trim_end_matches(");").to_string()
                })
                .collect()
        };
        let scale = "* abs(material.values[";
        let at_point = told(&g);
        assert_eq!(at_point.len(), 2, "the height's, then the surface's");
        for (said, look) in at_point.iter().zip(["false", "true"]) {
            assert!(
                said.starts_with("kr_wide(geometry.position_dx, geometry.position_dy) * abs("),
                "{said}"
            );
            assert!(said.contains(scale) && said.ends_with(look), "{said}");
        }
        let coordinates = add(&mut g, "tex_coord");
        link(&mut g, coordinates, 1, noise, 4);
        for said in told(&g) {
            assert!(
                said.starts_with("kr_wide(vec3<f32>(uv_dx, 0.0), vec3<f32>(uv_dy, 0.0)) * abs("),
                "{said}"
            );
        }
        let mapping = add(&mut g, "mapping");
        let dot = add(&mut g, "reroute");
        link(&mut g, coordinates, 0, mapping, 0);
        link(&mut g, mapping, 0, dot, 0);
        link(&mut g, dot, 0, noise, 4);
        for said in told(&g) {
            let wide = format!("kr_wide(n{mapping}_dx, n{mapping}_dy) * abs(");
            assert!(said.starts_with(&wide), "{said}");
        }
        let made = add(&mut g, "combine_xyz");
        link(&mut g, made, 0, mapping, 0);
        for (said, look) in told(&g).iter().zip(["false", "true"]) {
            assert_eq!(said, &format!("0.0, {look}"), "all of it, then");
        }
    }

    #[test]
    fn a_muted_bump_adds_nothing_and_a_rerouted_one_still_bumps() {
        let mut g = flat();
        let add = |g: &mut ShaderGraph, kind| g.add_node(Node::new("n", kind)).expect("added");
        let noise = add(&mut g, NodeKind::new_of("noise").expect("a kind"));
        let under = add(&mut g, NodeKind::new_of("bump").expect("a kind"));
        let over = add(&mut g, NodeKind::new_of("bump").expect("a kind"));
        let dot = add(&mut g, NodeKind::new_of("reroute").expect("a kind"));
        for (from, to, ts) in [
            (noise, under, 2),
            (noise, over, 2),
            (under, over, 3),
            (over, dot, 0),
            (dot, 0, 3),
        ] {
            g.link(Link {
                from_node: from,
                from_socket: 0,
                to_node: to,
                to_socket: ts,
            })
            .unwrap_or_else(|e| panic!("{from}->{to}: {e:?}"));
        }
        let gradient = |g: &ShaderGraph| {
            let c = compile(g).expect("compiles");
            validates(&c);
            let from = c.wgsl.find("out.gradient = ").expect("written") + 15;
            c.wgsl[from..].split(';').next().unwrap().to_string()
        };
        assert_eq!(gradient(&g), format!("(n{over}_g + n{under}_g)"));
        g.nodes[over].muted = true;
        assert_eq!(gradient(&g), format!("n{under}_g"), "the one below stays");
        g.nodes[under].muted = true;
        assert_eq!(gradient(&g), "vec3<f32>(0.0)");
    }

    #[test]
    fn without_a_bump_the_gradient_is_zero() {
        let compiled = compile(&flat()).expect("compiles");
        assert!(compiled.wgsl.contains("out.gradient = vec3<f32>(0.0);"));
        // A bump with no height tilts nothing, and needs no function.
        let mut g = flat();
        let bump = g
            .add_node(Node::new("b", NodeKind::new_of("bump").expect("a kind")))
            .expect("added");
        g.link(Link {
            from_node: bump,
            from_socket: 0,
            to_node: 0,
            to_socket: 3,
        })
        .expect("a normal into the normal");
        let compiled = compile(&g).expect("compiles");
        validates(&compiled);
        assert!(!compiled.wgsl.contains("kr_height_"));
    }

    #[test]
    fn materials_rewritten_for_the_tracer_live_in_one_module() {
        // Two materials of every kind of node, side by side in one module
        // against the tracer's bindings: no declaration twice, no name the
        // viewport's bindings own, and each image the one its slot names.
        let mut bumped = procedural(WaveKind::Rings, 3.0);
        let bump = bumped
            .add_node(Node::new("b", NodeKind::new_of("bump").expect("a kind")))
            .expect("added");
        let wave = bumped
            .add_node(Node::new("w", NodeKind::new_of("wave").expect("a kind")))
            .expect("added");
        for (from, fs, to, ts) in [(wave, 1, bump, 2), (bump, 0, 0, 3)] {
            bumped
                .link(Link {
                    from_node: from,
                    from_socket: fs,
                    to_node: to,
                    to_socket: ts,
                })
                .expect("connects");
        }
        let (mapped, ids) = crate::map_tests::mapped();
        let first = compile(&bumped).expect("compiles");
        let second = compile_with(&mapped, crate::map_tests::spaces(ids)).expect("compiles");
        let a = for_tracer(&first);
        let b = for_tracer(&second);
        assert!(!a.contains("material.values") && !b.contains("material.values"));
        assert!(!b.contains("material_image_") && !b.contains("textureSample"));
        assert_eq!(second.image_slots.len(), 3);
        for slot in &second.image_slots {
            let own = format!("pt_image(pt_material_values[pt_values_at + {slot}u], ");
            assert_eq!(b.matches(&own).count(), 1, "{b}");
        }
        let source = format!(
            "struct Surface {{ base_color: vec3<f32>, metallic: f32, roughness: f32, specular: f32, ior: f32, coat: f32, coat_roughness: f32, sheen_color: vec3<f32>, sheen_roughness: f32, anisotropy: f32, anisotropy_rotation: f32, tangent: vec3<f32>, subsurface: f32, subsurface_color: vec3<f32>, subsurface_radius: f32, attenuation_color: vec3<f32>, attenuation_distance: f32, diffuse_roughness: f32, coat_ior: f32, coat_tint: vec3<f32>, iridescence: f32, iridescence_ior: f32, iridescence_thickness: f32, diffuse_weight: f32 }} fn surface_default() -> Surface {{ var s: Surface; s.ior = 1.5; s.specular = 1.0; s.coat_ior = 1.5; s.coat_tint = vec3<f32>(1.0); s.iridescence_ior = 1.3; s.iridescence_thickness = 400.0; s.diffuse_weight = 1.0; return s; }}
@group(0) @binding(0) var<storage, read> pt_material_values: array<vec4<f32>>;
@group(0) @binding(1) var pt_pictures: binding_array<texture_2d<f32>>;
@group(0) @binding(2) var pt_image_sampler: sampler;
var<private> pt_values_at: u32;
fn pt_image(at: vec4<f32>, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {{
    return textureSampleGrad(pt_pictures[u32(at.x)], pt_image_sampler, uv, dx, dy);
}}
{}
{a}
{b}",
            tracer_declarations()
        );
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    /// A layer is there when its number is above nothing or comes by a wire,
    /// and each is told apart from the rest.
    #[test]
    fn a_material_says_which_layers_it_may_have() {
        use kreate_scene::shader::{Link, Node};
        let with = |set: &dyn Fn(&mut kreate_scene::Material)| {
            let mut m = kreate_scene::Material::default();
            set(&mut m);
            compile(&ShaderGraph::for_material(&m)).unwrap().layers()
        };
        assert_eq!(with(&|_| {}), Layers::default(), "a plain paint has none");
        let coat = with(&|m| m.layers.coat = 0.5);
        assert_eq!(
            coat,
            Layers {
                coat: true,
                ..Default::default()
            }
        );
        let sheen = with(&|m| m.layers.sheen_color = kreate_math::SceneRgb::new(0.0, 0.2, 0.0));
        assert_eq!(
            sheen,
            Layers {
                sheen: true,
                ..Default::default()
            }
        );
        assert!(with(&|m| m.layers.anisotropy = 0.4).anisotropy);
        assert!(with(&|m| m.layers.iridescence = 0.4).iridescence);
        assert!(with(&|m| m.layers.subsurface = 0.4).subsurface);
        // The same socket with its number at nothing and a wire into it.
        let mut graph = flat();
        let from_node = graph
            .add_node(Node::new("n", NodeKind::new_of("noise").unwrap()))
            .unwrap();
        graph
            .link(Link {
                from_node,
                from_socket: 0,
                to_node: 0,
                to_socket: 7,
            })
            .unwrap();
        assert_eq!(compile(&graph).unwrap().layers(), coat);
        // A bevel is in the normal's wire and nowhere else.
        let mut graph = flat();
        let from_node = graph
            .add_node(Node::new("b", NodeKind::new_of("bevel").unwrap()))
            .unwrap();
        graph
            .link(Link {
                from_node,
                from_socket: 0,
                to_node: 0,
                to_socket: 3,
            })
            .unwrap();
        assert!(compile(&graph).unwrap().layers().bevel);
    }

    #[test]
    fn materials_that_differ_in_their_numbers_are_one_function() {
        // Two paints of the same kind: the same name and the same code, their
        // colours in the constants. A third with a texture is its own.
        let paint = |scale: f32| compile(&procedural(WaveKind::Rings, scale)).expect("compiles");
        let (red, blue) = (paint(3.0), paint(7.5));
        assert_ne!(red.constants, blue.constants, "different numbers");
        assert_eq!(tracer_name(&red), tracer_name(&blue));
        assert_eq!(for_tracer(&red), for_tracer(&blue));
        let (mapped, ids) = crate::map_tests::mapped();
        let other = compile_with(&mapped, crate::map_tests::spaces(ids)).expect("compiles");
        assert_ne!(tracer_name(&red), tracer_name(&other));
        assert!(
            for_tracer(&other).contains(&format!("fn material_sample_{}(", tracer_name(&other)))
        );
    }

    #[test]
    fn a_ramp_and_a_mapped_coordinate_compile_and_type_check() {
        // UV through a mapping into a wave, the wave's number through a
        // ramp into the base colour — each ramp mode — and the object's
        // normal straight into a checker.
        for mode in RampMode::ALL {
            let mut g = flat();
            let add = |g: &mut ShaderGraph, kind| g.add_node(Node::new("n", kind)).expect("added");
            let coords = add(&mut g, NodeKind::TexCoord);
            let mapping = add(&mut g, NodeKind::new_of("mapping").expect("a kind"));
            let wave = add(&mut g, NodeKind::new_of("wave").expect("a kind"));
            let ramp = add(
                &mut g,
                NodeKind::ColorRamp {
                    interpolation: mode,
                    count: 3,
                    stops: [(0.5, SceneRgb::new(1.0, 0.5, 0.0)); kreate_scene::shader::RAMP_STOPS],
                },
            );
            let checker = add(&mut g, NodeKind::new_of("checker").expect("a kind"));
            for (from, fs, to, ts) in [
                (coords, 1, mapping, 0),
                (mapping, 0, wave, 4),
                (wave, 1, ramp, 0),
                (ramp, 0, 0, 0),
                (coords, 2, checker, 3),
                (checker, 1, 0, 2),
            ] {
                g.link(Link {
                    from_node: from,
                    from_socket: fs,
                    to_node: to,
                    to_socket: ts,
                })
                .unwrap_or_else(|e| panic!("{from}->{to}: {e:?}"));
            }
            let compiled = compile(&g).expect("compiles");
            validates(&compiled);
            assert!(compiled.wgsl.contains("kr_wave(n"), "{}", compiled.wgsl);
            assert!(compiled.wgsl.contains("vec3<f32>(uv, 0.0)"));
            assert!(compiled.wgsl.contains("kr_checker(geometry.normal"));
        }
        // A normal map's direction is not a place to read a texture at.
        let mut g = flat();
        let map = g
            .add_node(Node::new("m", NodeKind::NormalMap { strength: 1.0 }))
            .expect("added");
        let noise = g
            .add_node(Node::new("n", NodeKind::new_of("noise").expect("a kind")))
            .expect("added");
        assert!(g
            .link(Link {
                from_node: map,
                from_socket: 0,
                to_node: noise,
                to_socket: 4,
            })
            .is_err());
    }

    #[test]
    fn a_ramps_stops_are_read_in_order_whatever_order_they_were_given() {
        let mut stops = [(0.0, SceneRgb::new(0.0, 0.0, 0.0)); kreate_scene::shader::RAMP_STOPS];
        stops[0] = (0.9, SceneRgb::new(1.0, 0.0, 0.0));
        stops[1] = (0.1, SceneRgb::new(0.0, 0.0, 1.0));
        let mut g = flat();
        let ramp = g
            .add_node(Node::new(
                "r",
                NodeKind::ColorRamp {
                    interpolation: RampMode::Linear,
                    count: 2,
                    stops,
                },
            ))
            .expect("added");
        g.link(Link {
            from_node: ramp,
            from_socket: 0,
            to_node: 0,
            to_socket: 0,
        })
        .expect("connects");
        let compiled = compile(&g).expect("compiles");
        let slot = compiled
            .constants
            .iter()
            .position(|c| c[0] == 0.1)
            .expect("the blue stop");
        assert_eq!(compiled.constants[slot + 1][0], 0.9, "red after blue");
    }

    #[test]
    fn a_material_without_a_procedural_texture_carries_no_noise() {
        assert!(!compile(&flat()).expect("compiles").wgsl.contains("kr_"));
    }

    #[test]
    fn mix_math_invert_and_the_emission_socket_compile_and_type_check() {
        // Every operation, each feeding the next, the last into a mix factor;
        // an inverted colour into the glow. Validated, not only parsed: a
        // vec3 where an f32 belongs parses and is still wrong.
        for op in MathOp::ALL {
            let mut g = flat();
            let math = g
                .add_node(Node::new("M", NodeKind::Math { op, a: 0.3, b: 2.0 }))
                .unwrap();
            let mix = g
                .add_node(Node::new("X", NodeKind::MixColor { factor: 0.5 }))
                .unwrap();
            let colour = g
                .add_node(Node::new(
                    "C",
                    NodeKind::Color(SceneRgb::new(0.2, 0.4, 0.6)),
                ))
                .unwrap();
            let invert = g.add_node(Node::new("I", NodeKind::Invert)).unwrap();
            for (from, fs, to, ts) in [
                (math, 0, mix, 0),
                (colour, 0, mix, 1),
                (mix, 0, 0, 0),
                (colour, 0, invert, 0),
                (invert, 0, 0, 4),
            ] {
                g.link(Link {
                    from_node: from,
                    from_socket: fs,
                    to_node: to,
                    to_socket: ts,
                })
                .unwrap_or_else(|e| panic!("{op:?}: {from}->{to}: {e:?}"));
            }
            let compiled = compile(&g).expect("compiles");
            let source = format!(
                "struct Surface {{ base_color: vec3<f32>, metallic: f32, roughness: f32, specular: f32, ior: f32, coat: f32, coat_roughness: f32, sheen_color: vec3<f32>, sheen_roughness: f32, anisotropy: f32, anisotropy_rotation: f32, tangent: vec3<f32>, subsurface: f32, subsurface_color: vec3<f32>, subsurface_radius: f32, attenuation_color: vec3<f32>, attenuation_distance: f32, diffuse_roughness: f32, coat_ior: f32, coat_tint: vec3<f32>, iridescence: f32, iridescence_ior: f32, iridescence_thickness: f32, diffuse_weight: f32 }} fn surface_default() -> Surface {{ var s: Surface; s.ior = 1.5; s.specular = 1.0; s.coat_ior = 1.5; s.coat_tint = vec3<f32>(1.0); s.iridescence_ior = 1.3; s.iridescence_thickness = 400.0; s.diffuse_weight = 1.0; return s; }}
{}",
                compiled.wgsl
            );
            let module = naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{op:?}: {}", e.emit_to_string(&source)));
            assert!(compiled.wgsl.contains("mix("), "{}", compiled.wgsl);
            assert!(compiled.wgsl.contains("].yzw * n"), "{}", compiled.wgsl);
        }
    }

    #[test]
    fn the_math_node_keeps_its_two_numbers_and_the_operation_is_the_shape() {
        // Wired into the roughness: a node nothing reads is not compiled.
        let with = |op, a, b| {
            let mut g = flat();
            let m = g
                .add_node(Node::new("M", NodeKind::Math { op, a, b }))
                .unwrap();
            g.link(Link {
                from_node: m,
                from_socket: 0,
                to_node: 0,
                to_socket: 2,
            })
            .unwrap();
            g
        };
        let a = with(MathOp::Add, 1.0, 2.0);
        let b = with(MathOp::Add, 7.0, 9.0);
        let c = with(MathOp::Power, 1.0, 2.0);
        let (a, b, c) = (
            compile(&a).unwrap(),
            compile(&b).unwrap(),
            compile(&c).unwrap(),
        );
        // The numbers are constants, so they share a pipeline; the operation
        // is code, so it does not.
        assert_eq!(a.wgsl, b.wgsl);
        assert_ne!(a.wgsl, c.wgsl);
        assert!(b.constants.contains(&[7.0, 9.0, 0.0, 0.0]));
    }

    #[test]
    fn a_flat_material_compiles_to_its_eight_constants() {
        let compiled = compile(&flat()).expect("compiles");
        parses(&compiled);
        assert_eq!(
            compiled.constants,
            vec![
                [0.8, 0.7, 0.6, 0.25],
                [0.4, 0.0, 0.0, 0.0],
                // Transmission, IOR, opacity, and no cut-out.
                [0.0, 1.5, 1.0, 0.0],
                // The layers, all at nothing: the specular weight of one, no
                // varnish (its roughness if there were), no sheen's spread...
                [1.0, 0.0, 0.03, 0.3],
                // ...nor colour, no stretch...
                [0.0, 0.0, 0.0, 0.0],
                // ...nor its turn, no scattering inside (its radius if
                // there were), nothing taken from what passes through...
                [0.0, 0.0, 0.01, 0.0],
                // ...the colour it would come back...
                [0.8, 0.8, 0.8, 0.0],
                // ...and clear.
                [1.0, 1.0, 1.0, 0.0],
                // OpenPBR extensions: diffuse roughness, coat IOR, iridescence, iridescence IOR;
                [0.0, 1.5, 0.0, 1.3],
                // coat tint and thin-film thickness (nm);
                [1.0, 1.0, 1.0, 400.0],
                // shadow catcher flag + spectral dispersion (strength, Abbe number).
                [0.0, 0.0, 55.0, 0.0]
            ]
        );
        assert!(compiled.images.is_empty());
        assert!(compiled.notes.is_empty());
    }

    #[test]
    fn two_materials_of_the_same_shape_compile_to_the_same_code() {
        // **The property a pipeline cache is built on**, and the reason
        // constants are data rather than literals. A colour typed into a panel
        // must not recompile a shader — and the way that goes wrong is silent:
        // everything works, and the application stutters once per keystroke on
        // a colour slider.
        let a = compile(&flat()).expect("compiles");
        let b = compile(&ShaderGraph::standard(
            "Other",
            SceneRgb::new(0.1, 0.2, 0.3),
            1.0,
            0.9,
        ))
        .expect("compiles");
        // Compared whole, not with the comments stripped. The first version of
        // this stripped them, and that hid what the generator was doing: it was
        // writing the graph's *name* into a header comment, so every material
        // was its own pipeline — and the test meant to say otherwise had
        // removed the evidence. A test that filters what it compares has
        // decided in advance what could be wrong.
        //
        // Found by the renderer's cache test, which counted a hundred
        // pipelines for a hundred tinted plastics.
        assert_eq!(
            a.wgsl, b.wgsl,
            "the same graph shape produced different code"
        );
        assert_ne!(a.constants, b.constants, "the numbers did not travel");
        // And the two graphs really were named differently, or the claim above
        // is about nothing.
        assert_ne!(flat().name, "Other");
    }

    #[test]
    fn a_wire_wins_over_the_socket_it_covers() {
        // What a connected input means. The constant beside it stays in the
        // layout — see the note where the slots are written — so that adding a
        // wire does not renumber every slot after it.
        let mut graph = flat();
        let surface = graph.output().expect("a surface");
        let red = graph
            .add_node(Node::new(
                "Red",
                NodeKind::Color(SceneRgb::new(1.0, 0.0, 0.0)),
            ))
            .expect("added");
        graph
            .link(Link {
                from_node: red,
                from_socket: 0,
                to_node: surface,
                to_socket: 0,
            })
            .expect("connects");

        let compiled = compile(&graph).expect("compiles");
        parses(&compiled);
        assert!(
            compiled.wgsl.contains(&format!("s.base_color = n{red};")),
            "the base colour reads {:?}",
            compiled.wgsl
        );
        // And the other two still read their slots.
        assert!(compiled
            .wgsl
            .contains("s.metallic = clamp(material.values["));
    }

    #[test]
    fn a_node_feeding_two_sockets_is_evaluated_once() {
        // The reason the walk remembers what it has written. A texture sampled
        // twice because it feeds two inputs is the commonest way a node-based
        // material becomes twice as expensive as it looks.
        let mut graph = flat();
        let surface = graph.output().expect("a surface");
        let value = graph
            .add_node(Node::new("V", NodeKind::Value(0.3)))
            .expect("added");
        for socket in [1, 2] {
            graph
                .link(Link {
                    from_node: value,
                    from_socket: 0,
                    to_node: surface,
                    to_socket: socket,
                })
                .expect("connects");
        }
        let compiled = compile(&graph).expect("compiles");
        parses(&compiled);
        assert_eq!(
            compiled.wgsl.matches(&format!("let n{value} =")).count(),
            1,
            "the node was evaluated more than once:\n{}",
            compiled.wgsl
        );
    }

    #[test]
    fn an_image_is_sampled_once_and_sliced_twice() {
        // Its colour and its alpha come out of one sample. Two `textureSample`
        // calls for one image would be the same cost mistake as above, and this
        // is the case where it is easiest to make — the two sockets look
        // independent.
        let mut graph = flat();
        let surface = graph.output().expect("a surface");
        let image = graph
            .add_node(Node::new("Albedo", NodeKind::image(Some(an_image()))))
            .expect("added");
        graph
            .link(Link {
                from_node: image,
                from_socket: 0,
                to_node: surface,
                to_socket: 0,
            })
            .expect("connects");
        graph
            .link(Link {
                from_node: image,
                from_socket: 1,
                to_node: surface,
                to_socket: 2,
            })
            .expect("connects");

        let compiled = compile(&graph).expect("compiles");
        assert_eq!(compiled.images.len(), 1);
        assert_eq!(compiled.image_slots.len(), 1);
        parses(&compiled);
        assert_eq!(compiled.wgsl.matches("textureSampleGrad(").count(), 1);
        assert!(compiled
            .wgsl
            .contains(&format!("s.base_color = n{image}_rgba.rgb;")));
        assert!(compiled
            .wgsl
            .contains(&format!("clamp(n{image}_rgba.a, 0.02, 1.0)")));
    }

    #[test]
    fn an_image_with_nothing_in_it_reads_white_and_says_so() {
        // A slot nobody has filled is an ordinary state while a material is
        // being built. White makes it look unfinished; black would make it look
        // broken, and the two are worth telling apart — the same judgement the
        // archive's missing-environment grey makes.
        let mut graph = flat();
        let surface = graph.output().expect("a surface");
        let image = graph
            .add_node(Node::new("Albedo", NodeKind::image(None)))
            .expect("added");
        graph
            .link(Link {
                from_node: image,
                from_socket: 0,
                to_node: surface,
                to_socket: 0,
            })
            .expect("connects");
        let compiled = compile(&graph).expect("compiles");
        parses(&compiled);
        assert!(compiled.wgsl.contains("vec4<f32>(1.0)"));
        assert_eq!(
            compiled.notes,
            vec![Note::EmptyImage {
                node: "Albedo".into()
            }]
        );
        assert!(compiled.images.is_empty(), "an empty slot took a layer");
    }

    #[test]
    fn the_roughness_never_reaches_zero() {
        // A roughness of exactly zero is a delta lobe, and the microfacet
        // arithmetic divides by its square. Clamped in the generated code
        // rather than at every place a value could come from — a wire can carry
        // anything, including a texture's alpha.
        let compiled = compile(&flat()).expect("compiles");
        assert!(compiled.wgsl.contains("clamp(") && compiled.wgsl.contains("0.02"));
    }

    #[test]
    fn a_graph_with_nothing_to_shade_is_refused() {
        // Rather than compiled into something that draws a default. A material
        // whose author deleted the surface should say so, not silently become
        // grey plastic.
        let graph = ShaderGraph {
            name: "Empty".into(),
            linkage: kreate_scene::document::Linkage::Local,
            uid: kreate_scene::Uid::NONE,
            nodes: Vec::new(),
            links: Vec::new(),
        };
        assert_eq!(compile(&graph), Err(CompileError::NoSurface));
    }

    #[test]
    fn a_wire_from_a_node_that_is_not_there_is_refused() {
        // Not reachable through `link`, which checks. Reachable through a file,
        // which can say anything — and the compiler is the last place before a
        // shader that indexes past the end of an array.
        let mut graph = flat();
        let surface = graph.output().expect("a surface");
        graph.links.push(Link {
            from_node: 99,
            from_socket: 0,
            to_node: surface,
            to_socket: 0,
        });
        assert_eq!(compile(&graph), Err(CompileError::BrokenLink));
    }
}

#[cfg(test)]
mod multiply_tests {
    use super::*;
    use kreate_math::SceneRgb;
    use kreate_scene::shader::{Link, Node};

    /// The graph a textured material compiles to: image and colour, multiplied.
    fn tinted() -> (ShaderGraph, kreate_scene::document::ImageId) {
        let mut doc = kreate_scene::Document::new();
        let image = doc.add_image(kreate_scene::Image::new(
            "Bricks",
            4,
            4,
            kreate_scene::PixelFormat::Rgba8,
        ));
        let material = kreate_scene::Material {
            base_color: SceneRgb::new(0.5, 0.25, 0.125),
            base_color_image: Some(image),
            ..Default::default()
        };
        (ShaderGraph::for_material(&material), image)
    }

    #[test]
    fn a_tinted_texture_samples_once_and_multiplies() {
        let (graph, image) = tinted();
        let compiled = compile(&graph).expect("it compiles");
        assert_eq!(compiled.images, vec![image], "the texture is not uploaded");
        assert_eq!(
            compiled.wgsl.matches("textureSampleGrad").count(),
            1,
            "a tint should not cost a second tap"
        );
        assert!(
            compiled.wgsl.contains(" * "),
            "nothing is multiplied:\n{}",
            compiled.wgsl
        );
    }

    #[test]
    fn an_unwired_factor_is_white_rather_than_black() {
        // A node being built has one side connected and the other not. Zero
        // would make the surface black, which reads as a broken material rather
        // than an unfinished one — the same judgement the empty image node's
        // white fallback makes.
        let mut graph = ShaderGraph::standard("M", SceneRgb::new(0.8, 0.8, 0.8), 0.0, 0.5);
        let node = graph
            .add_node(Node::new(
                "Multiply",
                kreate_scene::shader::NodeKind::Multiply,
            ))
            .expect("not a surface");
        graph
            .link(Link {
                from_node: node,
                from_socket: 0,
                to_node: 0,
                to_socket: 0,
            })
            .expect("a colour into a base colour");
        let compiled = compile(&graph).expect("it compiles");
        assert!(
            compiled.wgsl.contains("vec3<f32>(1.0) * vec3<f32>(1.0)"),
            "an unwired multiply is not the identity:\n{}",
            compiled.wgsl
        );
    }

    #[test]
    fn two_materials_that_differ_only_in_their_numbers_share_a_pipeline() {
        // The claim the whole design rests on, now that a graph has more than
        // one shape. Two textured materials with different colours and
        // different *images* must compile to the same text: the image is a
        // layer index and the colour is a constant, and neither is code.
        let mut doc = kreate_scene::Document::new();
        let one = doc.add_image(kreate_scene::Image::new(
            "A",
            4,
            4,
            kreate_scene::PixelFormat::Rgba8,
        ));
        let two = doc.add_image(kreate_scene::Image::new(
            "B",
            8,
            8,
            kreate_scene::PixelFormat::Rgba8,
        ));
        let graph_of = |image, color| {
            ShaderGraph::for_material(&kreate_scene::Material {
                base_color: color,
                base_color_image: Some(image),
                ..Default::default()
            })
        };
        let a = compile(&graph_of(one, SceneRgb::new(1.0, 0.0, 0.0))).expect("compiles");
        let b = compile(&graph_of(two, SceneRgb::new(0.0, 0.0, 1.0))).expect("compiles");
        assert_eq!(a.wgsl, b.wgsl, "a texture swap became a pipeline");
        assert_ne!(
            a.constants, b.constants,
            "the colours did not reach the numbers"
        );
    }
}

#[cfg(test)]
mod map_tests {
    use super::*;
    use kreate_math::SceneRgb;

    /// A material with all three maps, each its own image.
    pub(crate) fn mapped() -> (ShaderGraph, [ImageId; 3]) {
        let mut doc = kreate_scene::Document::new();
        let mut add = |name: &str| {
            doc.add_image(kreate_scene::Image::new(
                name,
                4,
                4,
                kreate_scene::PixelFormat::Rgba8,
            ))
        };
        let (colour, packed, normal) = (add("C"), add("MR"), add("N"));
        let material = kreate_scene::Material {
            base_color: SceneRgb::new(0.5, 0.5, 0.5),
            metallic: 0.25,
            roughness: 0.75,
            base_color_image: Some(colour),
            metallic_roughness_image: Some(packed),
            normal_image: Some(normal),
            normal_strength: 0.5,
            ..Default::default()
        };
        (
            ShaderGraph::for_material(&material),
            [colour, packed, normal],
        )
    }

    /// The spaces a document would answer with: the colour map sRGB, the
    /// others raw.
    pub(crate) fn spaces(ids: [ImageId; 3]) -> impl Fn(ImageId) -> ColorSpace {
        move |id| {
            if id == ids[0] {
                ColorSpace::Srgb
            } else {
                ColorSpace::Raw
            }
        }
    }

    fn parses(compiled: &Compiled) {
        let source = format!(
            "struct Surface {{ base_color: vec3<f32>, metallic: f32, roughness: f32, specular: f32, ior: f32, coat: f32, coat_roughness: f32, sheen_color: vec3<f32>, sheen_roughness: f32, anisotropy: f32, anisotropy_rotation: f32, tangent: vec3<f32>, subsurface: f32, subsurface_color: vec3<f32>, subsurface_radius: f32, attenuation_color: vec3<f32>, attenuation_distance: f32, diffuse_roughness: f32, coat_ior: f32, coat_tint: vec3<f32>, iridescence: f32, iridescence_ior: f32, iridescence_thickness: f32, diffuse_weight: f32 }} fn surface_default() -> Surface {{ var s: Surface; s.ior = 1.5; s.specular = 1.0; s.coat_ior = 1.5; s.coat_tint = vec3<f32>(1.0); s.iridescence_ior = 1.3; s.iridescence_thickness = 400.0; s.diffuse_weight = 1.0; return s; }}\n{}",
            compiled.wgsl
        );
        naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    #[test]
    fn each_image_has_a_binding_of_its_own() {
        // In the order the images are listed, whichever space each is in: the
        // rule the renderer binds them by.
        let (graph, ids) = mapped();
        let compiled = compile_with(&graph, spaces(ids)).expect("compiles");
        parses(&compiled);
        assert_eq!(compiled.images.len(), 3);
        assert_eq!(
            compiled.image_spaces,
            compiled
                .images
                .iter()
                .map(|id| spaces(ids)(*id))
                .collect::<Vec<_>>()
        );
        for k in 0..3 {
            let binding = format!("@binding({}) var material_image_{k}: ", 2 + k);
            assert_eq!(compiled.wgsl.matches(&binding).count(), 1);
            let tap = format!("textureSampleGrad(material_image_{k}, material_sampler, ");
            assert_eq!(compiled.wgsl.matches(&tap).count(), 1, "{}", compiled.wgsl);
        }
        assert!(!compiled.wgsl.contains("material_image_3"));
        // And one with no image declares none.
        let plain = ShaderGraph::standard("Plain", SceneRgb::new(0.5, 0.5, 0.5), 0.0, 0.5);
        assert!(!compile(&plain).unwrap().wgsl.contains("texture_2d"));
    }

    #[test]
    fn the_packed_map_feeds_roughness_from_green_and_metallic_from_blue() {
        // glTF's packing. Swapping the two is a material that is shiny where it
        // was painted rough, and nothing but the picture would say so.
        let (graph, ids) = mapped();
        let compiled = compile_with(&graph, spaces(ids)).expect("compiles");
        let line = |field: &str| {
            compiled
                .wgsl
                .lines()
                .find(|l| l.contains(&format!("s.{field} = ")))
                .expect("the field is set")
                .to_string()
        };
        // Each is a product node; find what feeds it.
        let product_of = |field: &str| {
            let l = line(field);
            let name = l
                .split("clamp(")
                .nth(1)
                .and_then(|r| r.split(',').next())
                .expect("a node");
            compiled
                .wgsl
                .lines()
                .find(|x| x.contains(&format!("let {name} = ")))
                .expect("the product is emitted")
                .to_string()
        };
        assert!(
            product_of("roughness").contains(".y *"),
            "{}",
            compiled.wgsl
        );
        assert!(product_of("metallic").contains(".z *"), "{}", compiled.wgsl);
    }

    #[test]
    fn a_normal_map_reaches_the_output_and_nothing_else_does() {
        let (graph, ids) = mapped();
        let compiled = compile_with(&graph, spaces(ids)).expect("compiles");
        assert!(
            compiled.wgsl.contains("* 2.0 - vec3<f32>(1.0)"),
            "the map is not decoded"
        );
        assert!(!compiled
            .wgsl
            .contains("out.normal = vec3<f32>(0.0, 0.0, 1.0);"));
        // And its strength is a constant, not text: two strengths, one shader.
        let flat = compile(&ShaderGraph::standard(
            "F",
            SceneRgb::new(1.0, 1.0, 1.0),
            0.0,
            0.5,
        ))
        .expect("compiles");
        assert!(flat.wgsl.contains("out.normal = vec3<f32>(0.0, 0.0, 1.0);"));
        assert!(
            compiled.constants.iter().any(|c| c[0] == 0.5),
            "the strength did not travel"
        );
    }

    #[test]
    fn a_graph_of_colour_images_compiles_the_same_either_way() {
        // `compile` is `compile_with` everything sRGB. If the two ever
        // differed for a graph with only a base colour, the tests that use the
        // short form would be about a different shader from the application's.
        let (graph, _) = mapped();
        assert_eq!(
            compile(&graph).expect("compiles"),
            compile_with(&graph, |_| ColorSpace::Srgb).expect("compiles")
        );
    }

    /// A thin sheet keeps its transmission and loses only its bend, in the
    /// compiled constants the rasterised view reads.
    #[test]
    fn a_thin_sheet_is_not_bent() {
        let mut graph =
            ShaderGraph::standard("Pane", kreate_math::SceneRgb::new(1.0, 1.0, 1.0), 0.0, 0.02);
        if let kreate_scene::shader::NodeKind::Surface {
            transmission, ior, ..
        } = &mut graph.nodes[0].kind
        {
            *transmission = 1.0;
            *ior = 1.5;
        }
        let mut c = compile(&graph).unwrap();
        assert_eq!(c.constants[c.transmission_slot][1], 1.5);
        c.make_thin();
        assert_eq!(c.constants[c.transmission_slot][1], 1.0);
        assert_eq!(c.transmission(), 1.0);
    }

    /// Wired, the two that make a material glass are read from their wires:
    /// the bend by the shader, and whether it is glass by the renderer.
    #[test]
    fn wired_glass_bends_by_its_wire_and_is_drawn_as_glass() {
        use kreate_scene::shader::{Link, Node};
        let mut graph = ShaderGraph::standard(
            "Glass",
            kreate_math::SceneRgb::new(1.0, 1.0, 1.0),
            0.0,
            0.02,
        );
        let plain = compile(&graph).unwrap();
        assert!(!plain.transmissive());
        assert!(
            plain.wgsl.contains(&format!(
                "out.ior = max(material.values[{}].y, 1.0);",
                plain.transmission_slot
            )),
            "unwired, the text and so the pipeline are what they were"
        );
        let mut wire = |kind, socket| {
            let from_node = graph.add_node(Node::new("n", kind)).unwrap();
            graph
                .link(Link {
                    from_node,
                    from_socket: 0,
                    to_node: 0,
                    to_socket: socket,
                })
                .unwrap();
            from_node
        };
        let ior = wire(NodeKind::Value(2.4), 13);
        let passes = wire(NodeKind::Value(0.75), 9);
        let mut c = compile(&graph).unwrap();
        super::tests::validates(&c);
        assert!(c
            .wgsl
            .contains(&format!("out.ior = select(max(n{ior}, 1.0)")));
        assert_eq!(c.transmission(), 0.75);
        assert!(c.transmissive());
        // A pane bends nothing, wired or not.
        c.make_thin();
        assert_eq!(c.constants[c.transmission_slot][1], 0.0);
        // What varies over the surface is glass somewhere.
        graph.nodes[passes].kind = NodeKind::new_of("noise").unwrap();
        assert!(compile(&graph).unwrap().transmissive());
        // Muted, the constant is back, and it says none.
        graph.nodes[passes].muted = true;
        assert!(!compile(&graph).unwrap().transmissive());
    }

    #[test]
    fn image_node_uses_wired_mapped_uv_vector() {
        use kreate_scene::shader::{Link, Node, NodeKind, Projection, ShaderGraph};

        let mut graph = ShaderGraph::standard(
            "MappedImage",
            kreate_math::SceneRgb::new(1.0, 1.0, 1.0),
            0.0,
            0.5,
        );
        let tc = graph
            .add_node(Node::new("TexCoord", NodeKind::TexCoord))
            .unwrap();
        let map = graph
            .add_node(Node::new(
                "Mapping",
                NodeKind::Mapping {
                    location: [0.1, 0.2, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: [2.0, 3.0, 1.0],
                },
            ))
            .unwrap();
        let mut doc = kreate_scene::Document::new();
        let img_id = doc.add_image(kreate_scene::Image::new(
            "tex",
            4,
            4,
            kreate_scene::PixelFormat::Rgba8,
        ));
        let img = graph
            .add_node(Node::new(
                "Image",
                NodeKind::Image {
                    image: Some(img_id),
                    projection: Projection::Flat,
                    blend: 0.2,
                    scale: 1.0,
                },
            ))
            .unwrap();
        // TexCoord UV (output 1) -> Mapping Vector (input 0) -> Image Vector (input 0) -> Surface BaseColor (input 0)
        graph
            .link(Link {
                from_node: tc,
                from_socket: 1,
                to_node: map,
                to_socket: 0,
            })
            .expect("link tc -> map");
        graph
            .link(Link {
                from_node: map,
                from_socket: 0,
                to_node: img,
                to_socket: 0,
            })
            .expect("link map -> img");
        graph
            .link(Link {
                from_node: img,
                from_socket: 0,
                to_node: 0,
                to_socket: 0,
            })
            .expect("link img -> surface");

        let compiled = compile(&graph).expect("TexCoord -> Mapping -> Image compiles");
        assert!(
            compiled
                .wgsl
                .contains(&format!("let n{img}_uv = (n{map}).xy;")),
            "image node should sample using mapped vector coordinate:\n{}",
            compiled.wgsl
        );
        // Also verify Box projection with custom vector compiles cleanly.
        if let NodeKind::Image { projection, .. } = &mut graph.nodes[img].kind {
            *projection = Projection::Box;
        }
        let boxed = compile(&graph).expect("Box projection with wired Vector compiles");
        assert!(boxed.wgsl.contains(&format!("let n{img}_p = (n{map}) *")));
    }

    #[test]
    fn muted_reroute_frame_and_expanded_surface_sockets_compile() {
        use kreate_scene::shader::{Link, Node};
        let mut graph = ShaderGraph::for_material(&kreate_scene::Material::default());
        let color = graph
            .add_node(Node::new(
                "C",
                NodeKind::Color(kreate_math::SceneRgb::new(0.2, 0.5, 0.8)),
            ))
            .unwrap();
        let inv = graph.add_node(Node::new("Inv", NodeKind::Invert)).unwrap();
        let reroute = graph
            .add_node(Node::new("R", NodeKind::new_of("reroute").unwrap()))
            .unwrap();
        let _frame = graph
            .add_node(Node::new("Notes", NodeKind::new_of("frame").unwrap()))
            .unwrap();
        let val = graph
            .add_node(Node::new("V", NodeKind::Value(0.25)))
            .unwrap();
        let val_reroute = graph
            .add_node(Node::new("VR", NodeKind::new_of("reroute").unwrap()))
            .unwrap();

        graph
            .link(Link {
                from_node: color,
                from_socket: 0,
                to_node: inv,
                to_socket: 0,
            })
            .unwrap();
        graph
            .link(Link {
                from_node: inv,
                from_socket: 0,
                to_node: reroute,
                to_socket: 0,
            })
            .unwrap();
        graph
            .link(Link {
                from_node: reroute,
                from_socket: 0,
                to_node: 0,
                to_socket: 0,
            })
            .unwrap();
        // Auto-adapt val_reroute to Socket::Scalar and wire to Surface socket 11 (Coat Roughness).
        graph
            .link(Link {
                from_node: val,
                from_socket: 0,
                to_node: val_reroute,
                to_socket: 0,
            })
            .unwrap();
        graph
            .link(Link {
                from_node: val_reroute,
                from_socket: 0,
                to_node: 0,
                to_socket: 11,
            })
            .unwrap();

        let unmuted = compile(&graph).expect("unmuted reroute + coat roughness compiles");
        assert!(unmuted.wgsl.contains(&format!("s.base_color = n{inv};")));
        assert!(unmuted
            .wgsl
            .contains(&format!("s.coat_roughness = clamp(n{val}, 0.02, 1.0);")));

        // Muting `inv` bypasses Invert and feeds `color` straight to Surface.base_color!
        graph.nodes[inv].muted = true;
        let muted = compile(&graph).expect("muted invert bypass compiles");
        assert!(
            muted.wgsl.contains(&format!("s.base_color = n{color};")),
            "expected muted Invert to bypass to Color node:\n{}",
            muted.wgsl
        );
    }
}

impl Compiled {
    /// Makes the material a thin sheet for the rasterised view: what is
    /// behind it is seen unbent (see `Material::thin`). Its index of
    /// refraction is left to the path tracer, which follows the light
    /// through both faces of the pane and needs it.
    pub fn make_thin(&mut self) {
        if let Some(c) = self.constants.get_mut(self.transmission_slot) {
            // Nothing, no index at all, is what tells a wired one to be still.
            c[1] = if self.wired_ior { 0.0 } else { 1.0 };
        }
    }

    /// How much light passes through, zero to one.
    pub fn transmission(&self) -> f32 {
        if let Some(wired) = self.wired_transmission {
            return wired;
        }
        self.constants
            .get(self.transmission_slot)
            .map_or(0.0, |c| c[0].clamp(0.0, 1.0))
    }

    /// Whether parts of what wears it may be left out, by the alpha there.
    pub fn may_cut(&self) -> bool {
        self.constants
            .get(self.transmission_slot)
            .is_none_or(|c| c[3] > 0.0)
    }

    /// The surface's colour as its own numbers have it, where a wire says too:
    /// the numbers beside the wire.
    pub fn base_color(&self) -> [f32; 3] {
        let [r, g, b, _] = self.first();
        [r, g, b]
    }

    /// How much of a metal it is, in the same way.
    pub fn metallic(&self) -> f32 {
        self.first()[3].clamp(0.0, 1.0)
    }

    /// The first of the surface's constants: see `compile_with`.
    fn first(&self) -> [f32; 4] {
        let first = self.constants.get(self.transmission_slot - 2);
        first.copied().unwrap_or([0.8, 0.8, 0.8, 0.0])
    }

    /// How rough the surface is, as its own number has it: where a wire says,
    /// the number beside the wire.
    pub fn roughness(&self) -> f32 {
        self.constants
            .get(self.transmission_slot - 1)
            .map_or(0.5, |c| c[0].clamp(0.0, 1.0))
    }

    /// Whether light passes through: drawn after the solids, over them.
    pub fn transmissive(&self) -> bool {
        self.transmission() > 0.0
    }

    /// Which layers the material may have, as its numbers stand: those above
    /// nothing, and those a wire brings, which can be anything.
    pub fn layers(&self) -> Layers {
        // The surface's slots begin two before the glass's: see `compile_with`.
        let first = self.transmission_slot - 2;
        let some = |slot: usize, part: usize| {
            self.constants
                .get(first + slot)
                .is_some_and(|c| c[part] > 0.0)
        };
        let wired = self.wired_layers;
        Layers {
            coat: wired.coat || some(3, 1),
            sheen: wired.sheen || (0..3).any(|k| some(4, k)),
            anisotropy: wired.anisotropy || some(4, 3),
            iridescence: wired.iridescence || some(8, 2),
            subsurface: wired.subsurface || some(5, 1),
            bevel: wired.bevel,
        }
    }
}
