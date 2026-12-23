// The path tracer: §2.5's renderer. See `pathtrace.rs` for what it does.
//
// Appended to the shading library, so the lights, their units, the BRDF and
// the environment are the rendered view's own — one model, two consumers, as
// §3's fifth decision has it. A pixel's ray walks the scene's triangles
// through a BVH; at each surface one source is sampled directly (with a shadow
// ray) and the path continues by sampling the BRDF, diffuse or specular; a
// path that leaves the scene takes the environment's light. One sample per
// pixel per frame, added to a running sum the viewport divides out.
//
// The scene is in world space, not eye-relative like the rasteriser's: a
// path-traced scene is built once and the camera moves through it. It is
// placed copies of meshes: each placing (`PtInstance`) names a mesh's
// triangles, stored once in the mesh's own space, and where they go. A mesh
// placed once is stored already in the world, under one placing that moves
// nothing; a mesh placed many times is stored once and walked into each. The
// lights arrive eye-relative, as every pass gets them, and are moved back with
// `pt.eye` where they are used.

struct PtParams {
    // Clip to world, unjittered: the ray through each pixel.
    inv_view_proj: mat4x4<f32>,
    // xyz: the eye in world space.
    eye: vec4<f32>,
    // The camera's right and up in the world, for the lens.
    right: vec4<f32>,
    up: vec4<f32>,
    // x: the lens's radius in metres, zero for a pinhole. y: the distance in
    // focus, in metres.
    lens: vec4<f32>,
    // The region traced, in pixels.
    size: vec2<u32>,
    // Which sample this frame is, for the random numbers.
    sample: u32,
    light_count: u32,
    max_bounces: u32,
    // The glowing triangles, and their summed area times luminance.
    emitter_count: u32,
    emitter_total: f32,
    // How quiet a pixel's mean has to be — its standard error over its
    // value — before it stops taking samples; zero takes them all.
    noise_threshold: f32,
    // The environment's importance map: columns, rows, nonzero when there is
    // one.
    env: vec4<u32>,
    // The last traced frame's clip from its eye-relative world, and where
    // its eye is from this one's.
    prev_view_proj: mat4x4<f32>,
    prev_eye: vec4<f32>,
    // x: this sample carries the last frame's mean over; y: the most frames
    // a pixel keeps.
    reproject: vec4<u32>,
    // x: the floor's height. y: nonzero when there is a floor. z: how much
    // of a mirror it is.
    ground: vec4<f32>,
    // Sub-region tile for high-resolution tiled rendering:
    // (offset_x, offset_y, full_width, full_height). Zero full size means
    // untiled rendering of `pt.size`.
    tile: vec4<u32>,
};

@group(0) @binding(0) var<uniform> pt: PtParams;
// Each vertex where its mesh keeps it — in the world for the meshes placed
// once, in their own space for the ones placed many times — and its normal
// there. `pt_world` and `pt_normal_world` carry them out through a placing.
@group(0) @binding(1) var<storage, read> pt_positions: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> pt_normals: array<vec4<f32>>;
// a, b, c, and the material.
@group(0) @binding(3) var<storage, read> pt_triangles: array<vec4<u32>>;
// Five per material: base colour and metallic; roughness, the base colour
// image's layer, the metallic-roughness image's (-1 for none) and the
// transmission; emission and index of refraction; one-sidedness, material,
// alpha clip, shadow catcher; dispersion strength and Abbe number.
const PT_SURFACE: u32 = 5u;
const PT_AUX_STRIDE: u32 = 6u;
@group(0) @binding(6) var<storage, read> pt_surfaces: array<vec4<f32>>;
// Two per pixel: the radiance's sum and how many samples; the first
// surface's colour summed and the radiance's luminance squared summed. The
// first is the picture; the second is what the denoiser guides by and what
// it and the adaptive sampling read the noise from.
@group(0) @binding(7) var<storage, read_write> pt_sum: array<vec4<f32>>;
@group(0) @binding(8) var<storage, read> pt_uvs: array<vec2<f32>>;
// The images, one per layer at one size: colour (sRGB, decoded by the
// sampler) and data (metallic and roughness, as stored).
@group(0) @binding(9) var pt_colour_images: texture_2d_array<f32>;
@group(0) @binding(10) var pt_data_images: texture_2d_array<f32>;
@group(0) @binding(11) var pt_image_sampler: sampler;
// The glowing triangles: x the triangle's index (its bits), y where it ends
// in the cumulative distribution of area times luminance, z the placing it
// is seen through (its bits).
@group(0) @binding(12) var<storage, read> pt_emitters: array<vec4<f32>>;
// The environment's cumulative distributions: the rows, then each row's
// columns. See `environment::ImportanceMap`.
@group(0) @binding(13) var<storage, read> pt_env_cdf: array<f32>;
// Every material's constants, one after another: what the compiled materials
// read where the viewport's read their own uniform. See `pt_material`.
@group(0) @binding(14) var<storage, read> pt_material_values: array<vec4<f32>>;
// Each vertex in its object's own space, two to a vertex: the position, then
// the normal. What a procedural texture is read at, so that it sits on the
// object here as it does in the viewport.
@group(0) @binding(15) var<storage, read> pt_local: array<vec4<f32>>;
// Each vertex's colour, a byte a channel, red lowest: what multiplies the
// surface's base colour, white where the mesh has none.
@group(0) @binding(16) var<storage, read> pt_colors: array<u32>;
// Per pixel: its first hit relative to the eye (w one when there is one),
// that hit's normal, and the mean carried over from earlier frames with how
// many frames it stands for.
@group(0) @binding(17) var<storage, read_write> pt_aux: array<vec4<f32>>;
// The last frame's sum, then its aux: copied when the view moves.
@group(0) @binding(18) var<storage, read> pt_prev: array<vec4<f32>>;

// A mesh placed in the scene: the rows of its object-to-world matrix, then
// of world-to-object; the root of its triangles' tree in `pt_nodes`, and the
// first of its triangles, which the hardware's numbering counts from.
struct PtInstance {
    world: array<vec4<f32>, 3>,
    local: array<vec4<f32>, 3>,
    root: u32,
    first: u32,
    pad0: u32,
    pad1: u32,
};
@group(0) @binding(19) var<storage, read> pt_instances: array<PtInstance>;

fn pt_point_through(m: array<vec4<f32>, 3>, p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(m[0].xyz, p) + m[0].w, dot(m[1].xyz, p) + m[1].w, dot(m[2].xyz, p) + m[2].w);
}

fn pt_vector_through(m: array<vec4<f32>, 3>, d: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(m[0].xyz, d), dot(m[1].xyz, d), dot(m[2].xyz, d));
}

// Vertex `i` of a mesh seen through placing `inst`, in the world.
fn pt_world(inst: u32, i: u32) -> vec3<f32> {
    return pt_point_through(pt_instances[inst].world, pt_positions[i].xyz);
}

// A normal in a mesh's space, carried into the world by placing `inst`:
// by the inverse's transpose, so a squashed object's normals stay normal.
fn pt_normal_world(inst: u32, n: vec3<f32>) -> vec3<f32> {
    let m = pt_instances[inst].local;
    return normalize(m[0].xyz * n.x + m[1].xyz * n.y + m[2].xyz * n.z);
}

// What a compiled material decided at a point: the generated `pt_material`
// fills it, from whichever material the surface names.
// Baked gases: smoke that absorbs and scatters, flame that glows. Up to
// four, their grids stacked along Z in one texture.
const PT_MAX_VOLUMES: u32 = 4u;

struct PtVolume {
    // The box in the world.
    lo: vec4<f32>,
    // w: how thick the smoke is per metre at full density.
    hi: vec4<f32>,
    // The smoke's colour — what of the light it scatters, not absorbs — and
    // w: how brightly the flame glows.
    color: vec4<f32>,
    // x: how much finer-than-cell wisps carve the smoke; y: their frequency
    // per metre; z: seconds, which they drift with; w: the most the
    // thickness can reach anywhere, which the tracking steps by.
    detail: vec4<f32>,
    // The cells along X, Y and Z, and w: the first layer of the stack
    // that is this gas's.
    cells: vec4<u32>,
};

struct PtVolumes {
    // x: how many gases; y: how many glowing cells the flames can be aimed
    // at by (`pt_flame_cells`).
    info: vec4<u32>,
    // The stack's size in texels.
    atlas: vec4<f32>,
    items: array<PtVolume, 4>,
};

@group(1) @binding(0) var<uniform> pt_volumes: PtVolumes;
@group(1) @binding(1) var pt_volume_grid: texture_3d<f32>;
@group(1) @binding(2) var pt_volume_sampler: sampler;
// The cells the flames can glow in, each with the running share of the glow
// up to and including it: x the gas (top three bits) and the cell's index as
// bits, y the share.
@group(1) @binding(3) var<storage, read> pt_flame_cells: array<vec2<f32>>;

struct PtMaterialOut {
    surface: Surface,
    // Tangent-space, +Z out of the surface.
    normal: vec3<f32>,
    // A bump's surface gradient, in object space.
    gradient: vec3<f32>,
    // Emitted radiance evaluated by the compiled material graph (in nits).
    emission: vec3<f32>,
    // Opacity, and below what the surface is cut away (zero: never).
    alpha: f32,
    clip: f32,
    // Transmissive glass share, index of refraction, and baked ambient occlusion.
    transmission: f32,
    ior: f32,
    occlusion: f32,
    // CAD micro-edge normal bevel radius (0 = off) and shadow catcher flag.
    bevel_radius: f32,
    shadow_catcher: f32,
    // Spectral dispersion strength (0..=1) and Cauchy Abbe number V_d.
    dispersion: f32,
    dispersion_abbe: f32,
};

// How the texture coordinate changes along `d`, a vector in the triangle's
// plane: `d` written in the edges' terms, and the UVs' edges in the same.
fn pt_uv_along(d: vec3<f32>, e1: vec3<f32>, e2: vec3<f32>, du1: vec2<f32>, du2: vec2<f32>) -> vec2<f32> {
    let g11 = dot(e1, e1);
    let g12 = dot(e1, e2);
    let g22 = dot(e2, e2);
    let det = g11 * g22 - g12 * g12;
    if (abs(det) < 1e-30) {
        return vec2<f32>(0.0);
    }
    let r1 = dot(d, e1);
    let r2 = dot(d, e2);
    let a = (g22 * r1 - g12 * r2) / det;
    let b = (g11 * r2 - g12 * r1) / det;
    return du1 * a + du2 * b;
}

// The vector in the plane of (f1, f2) whose dots with them are r1 and r2.
fn pt_dual(f1: vec3<f32>, f2: vec3<f32>, r1: f32, r2: f32) -> vec3<f32> {
    let g11 = dot(f1, f1);
    let g12 = dot(f1, f2);
    let g22 = dot(f2, f2);
    let det = g11 * g22 - g12 * g12;
    if (abs(det) < 1e-30) {
        return vec3<f32>(0.0);
    }
    return f1 * ((g22 * r1 - g12 * r2) / det) + f2 * ((g11 * r2 - g12 * r1) / det);
}

// --- random numbers -----------------------------------------------------------

fn pt_hash(x: u32) -> u32 {
    var v = x;
    v ^= v >> 16u;
    v *= 0x7feb352du;
    v ^= v >> 15u;
    v *= 0x846ca68bu;
    v ^= v >> 16u;
    return v;
}

// Each pixel's samples are a scrambled Sobol sequence, not independent
// random numbers: sample `i` of a pixel fills the gaps samples `0..i` left,
// so the mean converges faster than white noise's `1/sqrt(n)` — the same
// picture in fewer samples, and less for the denoiser to guess at.
//
// Burley's "Practical Hash-based Owen Scrambling" (JCGT 2020): four
// dimensions of Sobol, Owen-scrambled per pixel by a hash, and every further
// four the same four again with the sample order shuffled by another hash —
// so dimensions in a group are stratified together and groups are
// independent. A draw is uniform whatever it is used for, so a path that
// branches and takes more or fewer numbers stays unbiased; dimensions are
// laid out per bounce (`pt_dimensions`) so that the same use lands on the
// same dimension from sample to sample, which is where the gain is.

// The first four Sobol dimensions' direction numbers (Joe & Kuo), 32 each.
const PT_SOBOL: array<u32, 128> = array<u32, 128>(
    0x80000000u, 0x40000000u, 0x20000000u, 0x10000000u, 0x08000000u, 0x04000000u, 0x02000000u, 0x01000000u,
    0x00800000u, 0x00400000u, 0x00200000u, 0x00100000u, 0x00080000u, 0x00040000u, 0x00020000u, 0x00010000u,
    0x00008000u, 0x00004000u, 0x00002000u, 0x00001000u, 0x00000800u, 0x00000400u, 0x00000200u, 0x00000100u,
    0x00000080u, 0x00000040u, 0x00000020u, 0x00000010u, 0x00000008u, 0x00000004u, 0x00000002u, 0x00000001u,
    0x80000000u, 0xc0000000u, 0xa0000000u, 0xf0000000u, 0x88000000u, 0xcc000000u, 0xaa000000u, 0xff000000u,
    0x80800000u, 0xc0c00000u, 0xa0a00000u, 0xf0f00000u, 0x88880000u, 0xcccc0000u, 0xaaaa0000u, 0xffff0000u,
    0x80008000u, 0xc000c000u, 0xa000a000u, 0xf000f000u, 0x88008800u, 0xcc00cc00u, 0xaa00aa00u, 0xff00ff00u,
    0x80808080u, 0xc0c0c0c0u, 0xa0a0a0a0u, 0xf0f0f0f0u, 0x88888888u, 0xccccccccu, 0xaaaaaaaau, 0xffffffffu,
    0x80000000u, 0xc0000000u, 0x60000000u, 0x90000000u, 0xe8000000u, 0x5c000000u, 0x8e000000u, 0xc5000000u,
    0x68800000u, 0x9cc00000u, 0xee600000u, 0x55900000u, 0x80680000u, 0xc09c0000u, 0x60ee0000u, 0x90550000u,
    0xe8808000u, 0x5cc0c000u, 0x8e606000u, 0xc5909000u, 0x6868e800u, 0x9c9c5c00u, 0xeeee8e00u, 0x5555c500u,
    0x8000e880u, 0xc0005cc0u, 0x60008e60u, 0x9000c590u, 0xe8006868u, 0x5c009c9cu, 0x8e00eeeeu, 0xc5005555u,
    0x80000000u, 0xc0000000u, 0x20000000u, 0x50000000u, 0xf8000000u, 0x74000000u, 0xa2000000u, 0x93000000u,
    0xd8800000u, 0x25400000u, 0x59e00000u, 0xe6d00000u, 0x78080000u, 0xb40c0000u, 0x82020000u, 0xc3050000u,
    0x208f8000u, 0x51474000u, 0xfbea2000u, 0x75d93000u, 0xa0858800u, 0x914e5400u, 0xdbe79e00u, 0x25db6d00u,
    0x58800080u, 0xe54000c0u, 0x79e00020u, 0xb6d00050u, 0x800800f8u, 0xc00c0074u, 0x200200a2u, 0x50050093u
);

// Which sample of this pixel this is, the pixel's scramble, and the next
// dimension to draw.
var<private> pt_index: u32;
var<private> pt_seed: u32;
var<private> pt_dim: u32;

// Laine and Karras's hash, which permutes a value's bits the way a nested
// uniform scramble does when the bits are reversed around it.
fn pt_lk_permute(x0: u32, seed: u32) -> u32 {
    var x = x0 + seed;
    x ^= x * 0x6c50b47cu;
    x ^= x * 0xb82f1e52u;
    x ^= x * 0xc7afe638u;
    x ^= x * 0x8d22f6e6u;
    return x;
}

fn pt_owen(x: u32, seed: u32) -> u32 {
    return reverseBits(pt_lk_permute(reverseBits(x), seed));
}

fn pt_sobol(index: u32, dim: u32) -> u32 {
    var x = 0u;
    for (var bit = 0u; bit < 32u; bit = bit + 1u) {
        if (((index >> bit) & 1u) != 0u) {
            x ^= PT_SOBOL[dim * 32u + bit];
        }
    }
    return x;
}

// Starts this bounce's dimensions: the same uses take the same dimensions
// on every sample. `step` counts the loop's turns, bounces and glass alike.
// Never back: a turn that drew more than its 32 (a march through smoke)
// must not hand the next turn numbers it has already used.
fn pt_dimensions(step: u32) {
    pt_dim = max(pt_dim, 8u + step * 32u);
}

fn pt_random() -> f32 {
    let group = pt_dim >> 2u;
    let d = pt_dim & 3u;
    pt_dim = pt_dim + 1u;
    let group_seed = pt_hash(pt_seed ^ pt_hash(group + 0x9e3779b9u));
    let index = pt_owen(pt_index, group_seed);
    let x = pt_owen(pt_sobol(index, d), pt_hash(group_seed + d + 1u));
    // 24 bits, so the result is below one in `f32`.
    return f32(x >> 8u) / 16777216.0;
}

// --- intersection -------------------------------------------------------------

struct PtHit {
    t: f32,
    triangle: u32,
    u: f32,
    v: f32,
    // The placing it was met through.
    instance: u32,
};

// `skip` is a triangle the ray leaves from and must not meet again — its
// placing, then its index — or `PT_NOWHERE`. With one, the ray may start
// exactly on its surface — and so meet a surface lying flush against it, the
// floor under a glass on a table, which any offset would step past.
const PT_NONE: u32 = 0xffffffffu;
const PT_NOWHERE: vec2<u32> = vec2<u32>(0xffffffffu, 0xffffffffu);

// Whether a ray that reaches triangle `index` at `(u, v)` stops there.
fn pt_admit(index: u32, u: f32, v: f32, any: bool) -> bool {
    let tri = pt_triangles[index];
    // A shadow ray passes through a see-through surface as often as light
    // does: always through clear glass, a fifth of the time through a
    // fifth-transmissive one, so its shadow is four fifths dark. Untinted —
    // the caustic a real block would focus is a path no shadow ray can find,
    // and a black shadow under a window is the worse of the two errors.
    if (any && pt_random() < pt_surfaces[tri.w * PT_SURFACE + 1u].w) {
        return false;
    }
    // A cut-out: where its picture is clear there is nothing to hit — for
    // the camera's rays and the shadows' alike, so a leaf casts a leaf's
    // shadow and not its card's.
    let cut = pt_surfaces[tri.w * PT_SURFACE + 3u].z;
    let layer = pt_surfaces[tri.w * PT_SURFACE + 1u].y;
    if (cut > 0.0 && layer >= 0.0) {
        let w = 1.0 - u - v;
        let at = fract(pt_uvs[tri.x] * w + pt_uvs[tri.y] * u + pt_uvs[tri.z] * v);
        let alpha = textureSampleLevel(pt_colour_images, pt_image_sampler, vec2<f32>(at.x, 1.0 - at.y), i32(layer), 0.0).a;
        if (alpha < cut) {
            return false;
        }
    }
    return true;
}

// `pt_trace`, the nearest hit or `t` < 0 (`any` stops at the first: a
// shadow ray), is appended: walked through the scene's own trees
// (`pathtrace_bvh.wgsl`), or asked of the device's ray tracing
// (`pathtrace_rq.wgsl`) where it has some.

// --- shading ------------------------------------------------------------------

fn pt_environment(dir: vec3<f32>) -> vec3<f32> {
    if (shading.world.w <= 0.0) {
        return shading.world.rgb;
    }
    return environment_sharp(unrotate(dir)) * shading.environment.w;
}

// The environment's light along a direction it was aimed at by: by the
// texel, as the aiming's chances are (see `environment_texel`).
fn pt_environment_aimed(dir: vec3<f32>) -> vec3<f32> {
    if (shading.world.w <= 0.0) {
        return shading.world.rgb;
    }
    return environment_texel(unrotate(dir)) * shading.environment.w;
}

fn pt_orthonormal(n: vec3<f32>) -> mat3x3<f32> {
    let up = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(n.x) > 0.9);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    return mat3x3<f32>(t, b, n);
}

fn pt_luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// --- glowing surfaces as lights ------------------------------------------------
//
// A small bright panel found only by paths that happen to bounce into it is a
// picture of speckles for thousands of samples. So at each surface the tracer
// also aims at one: picked in proportion to its light, a point on it chosen
// uniformly, a shadow ray to it. Both ways can find the same light, so each is
// weighted by multiple importance sampling — the power heuristic, Veach's —
// and the two shares add up to one: nothing is counted twice and each way
// carries the cases it is good at (aiming for small lights and rough
// surfaces, bouncing for big lights and mirrors).

// How often each way of aiming is taken — at a lamp, at a glowing triangle,
// at the environment's bright part: every one that exists, at every surface.
// One of them by turns left a studio's softboxes unaimed-at at half its
// surfaces and its key lamp at the other half: twice the grain for the same
// samples, and a shadow ray is the cheap part of a sample.
fn pt_aim_ways() -> f32 {
    return 1.0;
}

// How often a surface aims at a glowing triangle.
fn pt_emitter_share() -> f32 {
    if (pt.emitter_count == 0u) {
        return 0.0;
    }
    return 1.0 / pt_aim_ways();
}

fn pt_env_share() -> f32 {
    if (pt.env.z == 0u) {
        return 0.0;
    }
    return 1.0 / pt_aim_ways();
}

fn pt_lamp_share() -> f32 {
    if (pt.light_count == 0u) {
        return 0.0;
    }
    return 1.0 / pt_aim_ways();
}

// --- the environment as a light -------------------------------------------------
//
// An image sky lit only through bounces is grain around every bright patch,
// and a sun in it is grain for good. So the tracer aims at it too, in
// proportion to where its light is, and weighs that against bouncing into it
// as it does for glowing surfaces.

// The environment's own frame from the world's: its turn about up undone.
fn pt_env_local(dir: vec3<f32>) -> vec3<f32> {
    return unrotate(dir);
}

// The world's frame from the environment's: the turn done.
fn pt_env_world(d: vec3<f32>) -> vec3<f32> {
    let c = shading.environment.x;
    let s = shading.environment.y;
    return vec3<f32>(d.x * c - d.y * s, d.x * s + d.y * c, d.z);
}

// The probability per solid angle of aiming at direction `dir` (world).
fn pt_env_pdf(dir: vec3<f32>) -> f32 {
    let columns = pt.env.x;
    let rows = pt.env.y;
    let d = pt_env_local(dir);
    let u = 0.5 + atan2(d.x, -d.y) / 6.2831853;
    let v = acos(clamp(d.z, -1.0, 1.0)) / 3.14159265;
    let row = min(u32(v * f32(rows)), rows - 1u);
    let column = min(u32(fract(u) * f32(columns)), columns - 1u);
    let row_p = pt_env_cdf[row] - select(0.0, pt_env_cdf[max(row, 1u) - 1u], row > 0u);
    let at = rows + row * columns + column;
    let col_p = pt_env_cdf[at] - select(0.0, pt_env_cdf[max(at, 1u) - 1u], column > 0u);
    let sin_t = sqrt(max(1.0 - d.z * d.z, 0.0));
    if (sin_t < 1e-4) {
        return 0.0;
    }
    // A cell's probability spread over its area of the unit square, then over
    // the sphere: the equirectangular map stretches by 2π² sinθ.
    return row_p * col_p * f32(rows * columns) / (2.0 * 3.14159265 * 3.14159265 * sin_t);
}

// A direction (world) picked in proportion to the environment's light.
fn pt_env_sample() -> vec3<f32> {
    let columns = pt.env.x;
    let rows = pt.env.y;
    let ur = pt_random();
    var lo = 0u;
    var hi = rows - 1u;
    loop {
        if (lo >= hi) {
            break;
        }
        let mid = (lo + hi) / 2u;
        if (pt_env_cdf[mid] < ur) {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    let row = lo;
    let uc = pt_random();
    lo = 0u;
    hi = columns - 1u;
    loop {
        if (lo >= hi) {
            break;
        }
        let mid = (lo + hi) / 2u;
        if (pt_env_cdf[rows + row * columns + mid] < uc) {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    let column = lo;
    let u = (f32(column) + pt_random()) / f32(columns);
    let v = (f32(row) + pt_random()) / f32(rows);
    let theta = v * 3.14159265;
    let phi = (u - 0.5) * 6.2831853;
    let local = vec3<f32>(sin(theta) * sin(phi), -sin(theta) * cos(phi), cos(theta));
    return pt_env_world(local);
}

// The triangle whose stretch of the distribution `u` falls in.
fn pt_pick_emitter(u: f32) -> u32 {
    var lo = 0u;
    var hi = pt.emitter_count - 1u;
    loop {
        if (lo >= hi) {
            break;
        }
        let mid = (lo + hi) / 2u;
        if (pt_emitters[mid].y < u) {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    return lo;
}

// The probability, per unit solid angle seen from the shading point, that
// aiming at the glowing triangles lands on a point of glow `le` at distance²
// `dist2` whose surface is at `cos_l` to the ray. A point's probability is
// luminance over the total — area cancels — times the share of aiming.
fn pt_emitter_pdf(le: vec3<f32>, dist2: f32, cos_l: f32) -> f32 {
    if (pt.emitter_total <= 0.0 || cos_l <= 1e-6) {
        return 0.0;
    }
    return pt_emitter_share() * pt_luminance(le) / pt.emitter_total * dist2 / cos_l;
}

// --- below the surface ---------------------------------------------------------
//
// Light that enters a skin, a marble, a candle and scatters before it leaves,
// as a random walk through a uniform medium: steps drawn from its mean free
// path, each scattering evenly in every direction and keeping the medium's
// single-scattering albedo, until the walk meets a face of the solid. The
// albedo is found from the colour the light should come back with — the
// whole walk's — by Kulla and Conty's fit of van de Hulst's relation, so the
// colour given is the colour seen.

// What a surface's tinted glass takes per metre: `-ln(c) / d`, zero for a
// clear one.
fn pt_absorption(s: Surface) -> vec3<f32> {
    if (s.attenuation_distance <= 0.0) {
        return vec3<f32>(0.0);
    }
    let c = clamp(s.attenuation_color, vec3<f32>(1e-4), vec3<f32>(1.0));
    return -log(c) / s.attenuation_distance;
}

// The share of the light that walks below: the subsurface weight of the
// diffuse lobe, which a metal has none of.
fn pt_below_weight(s: Surface) -> f32 {
    return clamp(s.subsurface, 0.0, 1.0) * (1.0 - clamp(s.metallic, 0.0, 1.0));
}

// How often the walk is chosen: its share, held below one so the surface's
// own reflection is still sampled.
fn pt_below_chance(s: Surface) -> f32 {
    return min(pt_below_weight(s), 0.9);
}

// The single-scattering albedo that gives a walk's colour `a`.
fn pt_walk_albedo(a: vec3<f32>) -> vec3<f32> {
    let c = clamp(a, vec3<f32>(0.0), vec3<f32>(0.999));
    let k = vec3<f32>(4.09712) + vec3<f32>(4.20863) * c
        - sqrt(vec3<f32>(9.59217) + vec3<f32>(41.6808) * c + vec3<f32>(17.7126) * c * c);
    return vec3<f32>(1.0) - k * k;
}

struct PtWalk {
    // One when the walk came out; zero when it was lost inside.
    out: u32,
    // Where to trace from, and which way, to meet the face it leaves by.
    at: vec3<f32>,
    dir: vec3<f32>,
    // What the scattering kept.
    carried: vec3<f32>,
};

// Henyey-Greenstein phase function sampling about travel direction `d`.
fn pt_sample_hg(d: vec3<f32>, g: f32) -> vec3<f32> {
    let u1 = pt_random();
    let u2 = pt_random();
    var cos_t = 1.0 - 2.0 * u1;
    if (abs(g) > 1e-3) {
        let sq = (1.0 - g * g) / max(1.0 - g + 2.0 * g * u1, 1e-6);
        cos_t = clamp((1.0 + g * g - sq * sq) / (2.0 * g), -1.0, 1.0);
    }
    let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
    let phi = 6.2831853 * u2;
    let frame = pt_orthonormal(d);
    return normalize(frame * vec3<f32>(sin_t * cos(phi), sin_t * sin(phi), cos_t));
}

fn pt_walk(entry: vec3<f32>, inward: vec3<f32>, s: Surface, home_instance: u32) -> PtWalk {
    var out: PtWalk;
    out.out = 0u;
    out.carried = vec3<f32>(1.0);
    let albedo = pt_walk_albedo(s.subsurface_color);
    // Forward-peaked Henyey-Greenstein anisotropy typical of organic/wax media;
    // scaling the per-channel mean free path by `(1 - g)` preserves the exact
    // similarity-relation transport MFP equal to `subsurface_radius`.
    const SSS_G: f32 = 0.25;
    let sc = clamp(s.subsurface_color, vec3<f32>(0.0), vec3<f32>(1.0));
    let sc_max = max(max(sc.r, sc.g), sc.b);
    let mfp_scale = select(
        vec3<f32>(1.0),
        clamp(sc / max(sc_max, 1e-4), vec3<f32>(0.15), vec3<f32>(1.0)),
        sc_max > 1e-4,
    );
    let mfp = max(vec3<f32>(s.subsurface_radius * (1.0 - SSS_G)) * mfp_scale, vec3<f32>(1e-5));
    let sigma_t = vec3<f32>(1.0) / mfp;

    // In by a cosine-weighted direction about the inward normal: the light
    // that crosses a rough boundary.
    let frame = pt_orthonormal(inward);
    let r1 = pt_random();
    let r2 = pt_random();
    let r = sqrt(r1);
    let phi = 6.2831853 * r2;
    var d = frame * vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(1.0 - r1, 0.0)));
    var at = entry;
    for (var k = 0u; k < 256u; k = k + 1u) {
        // Unbiased spectral-MIS channel selection proportional to current throughput.
        let w_sum = max(out.carried.r + out.carried.g + out.carried.b, 0.0);
        let p_ch = select(vec3<f32>(1.0 / 3.0), out.carried / w_sum, w_sum > 1e-7);
        let u_ch = pt_random();
        var s_ch = sigma_t.b;
        if (u_ch < p_ch.r) {
            s_ch = sigma_t.r;
        } else if (u_ch < p_ch.r + p_ch.g) {
            s_ch = sigma_t.g;
        }
        let dist = -log(max(1.0 - pt_random(), 1e-7)) / s_ch;

        // Trace inside the volume while ignoring hits from foreign instances so
        // adjacent or overlapping objects cannot prematurely clip the walk.
        var step_origin = at;
        var remaining = dist;
        var step_skip = PT_NOWHERE;
        var exited = false;
        var exit_at = at;
        var exit_t = 0.0;
        for (var skip_try = 0u; skip_try < 4u; skip_try = skip_try + 1u) {
            let met = pt_trace(step_origin, d, remaining, false, step_skip);
            if (met.t < 0.0) {
                break;
            }
            if (met.instance == home_instance) {
                exited = true;
                exit_at = step_origin;
                exit_t = (dist - remaining) + met.t;
                break;
            }
            step_origin = step_origin + d * met.t;
            remaining = max(remaining - met.t, 0.0);
            step_skip = vec2<u32>(met.instance, met.triangle);
            if (remaining <= 1e-6) {
                break;
            }
        }
        if (exited) {
            let tr = exp(-sigma_t * exit_t);
            let pdf_exit = max(dot(p_ch, tr), 1e-7);
            out.carried *= tr / pdf_exit;
            out.out = 1u;
            out.at = exit_at;
            out.dir = d;
            return out;
        }
        let tr = exp(-sigma_t * dist);
        let pdf_scatter = max(dot(p_ch, sigma_t * tr), 1e-7);
        out.carried *= albedo * sigma_t * tr / pdf_scatter;
        at = at + d * dist;
        // Long walks in a pale medium carry little each: ended at random,
        // the survivors made heavier, as the path itself is.
        if (k >= 8u) {
            let keep = clamp(max(max(out.carried.r, out.carried.g), out.carried.b), 0.05, 0.99);
            if (pt_random() > keep) {
                return out;
            }
            out.carried /= keep;
        }
        d = pt_sample_hg(d, SSS_G);
    }
    return out;
}

// --- choosing a lamp ---------------------------------------------------------
//
// Chosen at random among the lamps, a lamp a hundred times brighter than
// another, or a hundred times nearer, was still chosen as often — and the
// samples spent on the dim one were the noise. So each is chosen in
// proportion to the light it would give this point if nothing were in the
// way: its illuminance here, on the side the surface faces. A tenth of the
// chance is spread evenly, so a lamp the estimate says nothing of (a large
// one just below the horizon, whose disc still reaches over it) is still
// found, and the sum stays unbiased. Past a few dozen lamps the estimate
// costs more than it saves, and the choice is even.

const PT_LAMPS_WEIGHED: u32 = 64u;

struct PtLampChoice {
    k: u32,
    // The chance it was chosen.
    p: f32,
};

fn pt_lamp_weight(k: u32, at: vec3<f32>, geometric: vec3<f32>) -> f32 {
    let light = lights[k];
    if ((light.flags & FLAG_GEOMETRY) != 0u) {
        // Aimed at as glowing geometry instead: never as a lamp.
        return 0.0;
    }
    let facing = max(dot(direction_to(light, at), geometric), 0.0);
    return pt_luminance(illuminance_at(light, at)) * facing;
}

fn pt_pick_lamp(at: vec3<f32>, geometric: vec3<f32>, u: f32) -> PtLampChoice {
    let n = pt.light_count;
    let even = 1.0 / f32(n);
    var choice: PtLampChoice;
    choice.k = min(u32(u * f32(n)), n - 1u);
    choice.p = even;
    if (n > PT_LAMPS_WEIGHED) {
        return choice;
    }
    var total = 0.0;
    for (var k = 0u; k < n; k = k + 1u) {
        total += pt_lamp_weight(k, at, geometric);
    }
    if (!(total > 0.0)) {
        return choice;
    }
    // Walk the mixture's cumulative sum to `u`.
    var sum = 0.0;
    for (var k = 0u; k < n; k = k + 1u) {
        let p = 0.9 * pt_lamp_weight(k, at, geometric) / total + 0.1 * even;
        sum += p;
        if (u < sum || k == n - 1u) {
            choice.k = k;
            choice.p = p;
            break;
        }
    }
    return choice;
}

// Exact discrete probability that `pt_pick_lamp` chose lamp `lamp_idx` at `(at, geometric)`.
fn pt_lamp_pick_prob(lamp_idx: u32, at: vec3<f32>, geometric: vec3<f32>) -> f32 {
    let n = pt.light_count;
    if (n == 0u) {
        return 0.0;
    }
    let even = 1.0 / f32(n);
    if (n > PT_LAMPS_WEIGHED) {
        return even;
    }
    var total = 0.0;
    for (var k = 0u; k < n; k = k + 1u) {
        total += pt_lamp_weight(k, at, geometric);
    }
    if (!(total > 0.0)) {
        return even;
    }
    return 0.9 * pt_lamp_weight(lamp_idx, at, geometric) / total + 0.1 * even;
}

// Exact unpolarized dielectric Fresnel reflectance for `eta = n_i / n_t`.
fn pt_fresnel_dielectric(cos_i: f32, eta: f32) -> f32 {
    let ci = clamp(cos_i, 0.0, 1.0);
    let sin2_t = eta * eta * max(1.0 - ci * ci, 0.0);
    if (sin2_t >= 1.0) {
        return 1.0;
    }
    let ct = sqrt(max(1.0 - sin2_t, 0.0));
    let rs = (eta * ci - ct) / max(eta * ci + ct, 1e-6);
    let rp = (ci - eta * ct) / max(ci + eta * ct, 1e-6);
    return clamp(0.5 * (rs * rs + rp * rp), 0.0, 1.0);
}

// Smith GGX masking/shadowing lambda for isotropic microfacet glass.
fn pt_ggx_lambda(cos_t: f32, alpha: f32) -> f32 {
    let c = max(abs(cos_t), 1e-4);
    let a2 = alpha * alpha;
    let tan2 = max(1.0 - c * c, 0.0) / (c * c);
    return 0.5 * (-1.0 + sqrt(1.0 + a2 * tan2));
}

// Bounded VNDF (Tokuyoshi & Eto 2023) spherical-cap factor `k` for Smith-GGX
// reflections. Uses `min(ax, ay)` so anisotropic lobes stay strictly conservative.
fn pt_vndf_k(v_local: vec3<f32>, ax: f32, ay: f32) -> f32 {
    let a = clamp(min(ax, ay), 0.0, 1.0);
    let s = 1.0 + length(v_local.xy);
    let a2 = a * a;
    let s2 = s * s;
    return (1.0 - a2) * s2 / max(s2 + a2 * v_local.z * v_local.z, 1e-7);
}

// Exact solid-angle PDF of Bounded VNDF reflection for an isotropic GGX lobe.
fn pt_vndf_pdf_iso(nov: f32, noh: f32, alpha: f32) -> f32 {
    let vz = clamp(nov, 1e-4, 1.0);
    let a = clamp(alpha, 0.0, 1.0);
    let a2 = a * a;
    let s = 1.0 + sqrt(max(1.0 - vz * vz, 0.0));
    let s2 = s * s;
    let k = (1.0 - a2) * s2 / max(s2 + a2 * vz * vz, 1e-7);
    let len = sqrt(vz * vz * (1.0 - a2) + a2);
    return distribution(noh, alpha) / max(2.0 * (len + k * vz), 1e-7);
}

// Exact solid-angle PDF of Bounded VNDF reflection for a stretched GGX lobe.
fn pt_vndf_pdf_aniso(
    tov: f32,
    bov: f32,
    nov: f32,
    toh: f32,
    boh: f32,
    noh: f32,
    at: f32,
    ab: f32,
) -> f32 {
    let vz = clamp(nov, 1e-4, 1.0);
    let a = clamp(min(at, ab), 0.0, 1.0);
    let a2 = a * a;
    let s = 1.0 + sqrt(max(tov * tov + bov * bov, 0.0));
    let s2 = s * s;
    let k = (1.0 - a2) * s2 / max(s2 + a2 * vz * vz, 1e-7);
    let len = sqrt((at * tov) * (at * tov) + (ab * bov) * (ab * bov) + vz * vz);
    return distribution_stretched(toh, boh, noh, at, ab) / max(2.0 * (len + k * vz), 1e-7);
}

// Spherical-cap VNDF half-vector in tangent space (`+Z` = normal).
// When `bounded` is true, applies Tokuyoshi & Eto (2023) reflection capping;
// when false, samples the full Dupuy & Benyoub (2023) VNDF needed for glass.
fn pt_vndf_local(v_local: vec3<f32>, ax: f32, ay: f32, bounded: bool) -> vec3<f32> {
    let u1 = pt_random();
    let u2 = pt_random();
    let vz = max(v_local.z, 1e-4);
    let v_std = normalize(vec3<f32>(ax * v_local.x, ay * v_local.y, vz));
    let phi = 6.2831853 * u1;
    let k = select(1.0, pt_vndf_k(v_local, ax, ay), bounded);
    let b = k * v_std.z;
    let z = (1.0 - u2) * (1.0 + b) - b;
    let sin_t = sqrt(clamp(1.0 - z * z, 0.0, 1.0));
    let c = vec3<f32>(sin_t * cos(phi), sin_t * sin(phi), z);
    let h_std = c + v_std;
    return normalize(vec3<f32>(ax * h_std.x, ay * h_std.y, max(h_std.z, 1e-6)));
}

// The probability per solid angle that the bounce sampling below picks `l`:
// the specular lobe's Bounded VNDF density and the cosine lobe's, mixed as
// the sampler mixes them.
fn pt_bsdf_pdf(s: Surface, n: vec3<f32>, v: vec3<f32>, l: vec3<f32>) -> f32 {
    let nol = dot(n, l);
    let nov = dot(n, v);
    if (nol <= 0.0 || nov <= 0.0) {
        return 0.0;
    }
    let lobes = pt_lobes(s, n, v);
    let h = normalize(v + l);
    let noh = max(dot(n, h), 1e-4);
    // The BRDF's own width, floor and all, so the samples are spread as the
    // lobe they stand for is.
    let alpha = surface_alpha(s);
    let st = stretch(s, n, alpha);
    var spec = 0.0;
    if (st.on) {
        spec = pt_vndf_pdf_aniso(
            dot(st.along, v),
            dot(st.across, v),
            nov,
            dot(st.along, h),
            dot(st.across, h),
            noh,
            st.at,
            st.ab,
        );
    } else {
        spec = pt_vndf_pdf_iso(nov, noh, alpha);
    }
    var pdf = lobes.y * spec + lobes.z * nol / PI;
    if (lobes.x > 0.0) {
        let ca = pt_coat_alpha(s);
        pdf += lobes.x * pt_vndf_pdf_iso(nov, noh, ca);
    }
    return pdf;
}

// How a bounce is shared between the lobes: x the varnish, y the surface's
// specular, z its diffuse — summing to one. By how much each reflects from
// this view, roughly: a varnish takes its Fresnel share (at least a little,
// so a sharp one is found), and below it the split there always was.
fn pt_lobes(s: Surface, n: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    var p_coat = 0.0;
    if (s.coat > 0.0) {
        let nov = clamp(dot(n, v), 1e-4, 1.0);
        let m = 1.0 - nov;
        let cf0 = dielectric_f0(s.coat_ior, 1.0);
        let f = cf0 + (1.0 - cf0) * m * m * m * m * m;
        p_coat = clamp(clamp(s.coat, 0.0, 1.0) * (0.25 + f), 0.05, 0.6);
    }
    var p_spec = clamp(mix(0.15, 1.0, s.metallic) * (1.0 - 0.5 * s.roughness), 0.1, 0.95);
    // A sheen is broad, and the cosine lobe stands for it: on a metal, where
    // that lobe would hardly be chosen, it is given its share.
    p_spec = min(p_spec, 1.0 - 0.4 * sheen_weight(s));
    return vec3<f32>(p_coat, (1.0 - p_coat) * p_spec, (1.0 - p_coat) * (1.0 - p_spec));
}

fn pt_coat_alpha(s: Surface) -> f32 {
    let r = clamp(s.coat_roughness, MIN_ROUGHNESS, 1.0);
    return r * r;
}

// Ray-traced CAD micro-edge normal rounding (Cycles-style bevel shader):
// probes 4 local rays within a sphere of radius `radius` around `p`,
// accepting only hits on the same instance so adjacent parts do not bleed
// normals across seams, and blends nearby face normals by a smooth radial
// kernel so flat faces stay sharp while 90° edges catch studio highlights.
fn pt_bevel_normal(
    p: vec3<f32>,
    geometric: vec3<f32>,
    n: vec3<f32>,
    home_instance: u32,
    radius: f32,
) -> vec3<f32> {
    let r = max(radius, 0.0);
    if (r <= 1e-5) {
        return n;
    }
    let frame = pt_orthonormal(geometric);
    let phi = 6.2831853 * pt_random();
    let cp = cos(phi);
    let sp = sin(phi);
    let ax_t = frame[0] * cp + frame[1] * sp;
    let ax_b = -frame[0] * sp + frame[1] * cp;
    var sum = n;
    for (var i = 0u; i < 4u; i = i + 1u) {
        let u1 = pt_random();
        let u2 = pt_random();
        let rad = r * sqrt(u1);
        let ang = 6.2831853 * u2;
        let dx = rad * cos(ang);
        let dy = rad * sin(ang);
        var ray_dir = -geometric;
        var ray_o = p + ax_t * dx + ax_b * dy + geometric * r;
        if (i == 0u) {
            ray_dir = -ax_t;
            ray_o = p + ax_b * dx + geometric * dy + ax_t * r;
        } else if (i == 1u) {
            ray_dir = -ax_b;
            ray_o = p + ax_t * dx + geometric * dy + ax_b * r;
        } else if (i == 2u) {
            ray_dir = ax_t;
            ray_o = p + ax_b * dx + geometric * dy - ax_t * r;
        }
        let h = pt_trace(ray_o, ray_dir, 2.0 * r, false, PT_NOWHERE);
        if (h.t >= 0.0 && h.instance == home_instance) {
            let hp = ray_o + ray_dir * h.t;
            let dist = length(hp - p);
            if (dist < r) {
                let tri = pt_triangles[h.triangle];
                let bw = 1.0 - h.u - h.v;
                let hn = pt_normal_world(
                    h.instance,
                    pt_normals[tri.x].xyz * bw + pt_normals[tri.y].xyz * h.u + pt_normals[tri.z].xyz * h.v,
                );
                if (dot(hn, geometric) > -0.1) {
                    let k = 1.0 - dist / r;
                    sum += hn * (k * k);
                }
            }
        }
    }
    if (dot(sum, sum) < 1e-12) {
        return n;
    }
    return normalize(sum);
}

// A Bounded VNDF half vector for a stretched GGX lobe.
fn pt_ggx_half_stretched(st: Stretch, n: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let v_local = vec3<f32>(dot(st.along, v), dot(st.across, v), max(dot(n, v), 1e-4));
    let h_local = pt_vndf_local(v_local, st.at, st.ab, true);
    return normalize(st.along * h_local.x + st.across * h_local.y + n * h_local.z);
}

// A Bounded VNDF half vector about `frame`'s Z, for isotropic `alpha`.
fn pt_ggx_half(frame: mat3x3<f32>, v: vec3<f32>, alpha: f32) -> vec3<f32> {
    let v_local = vec3<f32>(dot(frame[0], v), dot(frame[1], v), max(dot(frame[2], v), 1e-4));
    let h_local = pt_vndf_local(v_local, alpha, alpha, true);
    return normalize(frame * h_local);
}

fn pt_power(a: f32, b: f32) -> f32 {
    let a2 = a * a;
    let b2 = b * b;
    return select(1.0, a2 / (a2 + b2), a2 + b2 > 0.0);
}

fn pt_volume_on() -> bool {
    return pt_volumes.info.x > 0u;
}

// Where a ray is inside any gas's box: from x to y, empty when y <= x.
fn pt_volume_span(origin: vec3<f32>, dir: vec3<f32>) -> vec2<f32> {
    let inv = 1.0 / dir;
    var start = 1e30;
    var end = 0.0;
    for (var i = 0u; i < min(pt_volumes.info.x, PT_MAX_VOLUMES); i = i + 1u) {
        let v = pt_volumes.items[i];
        let t0 = (v.lo.xyz - origin) * inv;
        let t1 = (v.hi.xyz - origin) * inv;
        let lo = min(t0, t1);
        let hi = max(t0, t1);
        let enter = max(max(max(lo.x, lo.y), lo.z), 0.0);
        let leave = min(min(hi.x, hi.y), hi.z);
        if (leave > enter) {
            start = min(start, enter);
            end = max(end, leave);
        }
    }
    return vec2<f32>(start, end);
}

// The thickest all the gases together can be anywhere: what the tracking
// steps by.
fn pt_majorant() -> f32 {
    var most = 0.0;
    for (var i = 0u; i < min(pt_volumes.info.x, PT_MAX_VOLUMES); i = i + 1u) {
        most += pt_volumes.items[i].detail.w;
    }
    return max(most, 1e-6);
}

fn pt_lattice(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.3183099 + vec3<f32>(0.71, 0.113, 0.419));
    q = q * 17.0;
    return fract(q.x * q.y * q.z * (q.x + q.y + q.z));
}

fn pt_value_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(mix(pt_lattice(i), pt_lattice(i + vec3<f32>(1.0, 0.0, 0.0)), u.x),
            mix(pt_lattice(i + vec3<f32>(0.0, 1.0, 0.0)), pt_lattice(i + vec3<f32>(1.0, 1.0, 0.0)), u.x), u.y),
        mix(mix(pt_lattice(i + vec3<f32>(0.0, 0.0, 1.0)), pt_lattice(i + vec3<f32>(1.0, 0.0, 1.0)), u.x),
            mix(pt_lattice(i + vec3<f32>(0.0, 1.0, 1.0)), pt_lattice(i + vec3<f32>(1.0, 1.0, 1.0)), u.x), u.y),
        u.z);
}

// One gas at a point: its smoke's thickness per metre and its flame — its
// grid read from its layers of the stack, with the thin edges eaten by wisps
// as the viewport draws them.
fn pt_one_volume(i: u32, p: vec3<f32>) -> vec2<f32> {
    let v = pt_volumes.items[i];
    let uvw = (p - v.lo.xyz) / (v.hi.xyz - v.lo.xyz);
    if (any(uvw < vec3<f32>(0.0)) || any(uvw > vec3<f32>(1.0))) {
        return vec2<f32>(0.0);
    }
    // Kept half a texel inside its own cells, so a read never blends in the
    // next gas's layers or the padding beside a smaller grid.
    let n = vec3<f32>(v.cells.xyz);
    let texel = clamp(uvw * n, vec3<f32>(0.5), n - vec3<f32>(0.5));
    let at = (texel + vec3<f32>(0.0, 0.0, f32(v.cells.w))) / pt_volumes.atlas.xyz;
    let g = textureSampleLevel(pt_volume_grid, pt_volume_sampler, at, 0.0).rg;
    var smoke = g.r;
    let d = v.detail;
    if (d.x > 0.0 && smoke > 0.002) {
        let q = (p - v.lo.xyz) * d.y - vec3<f32>(0.0, 0.0, d.z * 0.6 * d.y);
        let wisps = (pt_value_noise(q) * 0.5 + pt_value_noise(q * 2.03) * 0.25 + pt_value_noise(q * 4.07) * 0.125) / 0.875;
        let eaten = d.x * 0.85 * (1.0 - wisps);
        smoke = clamp((smoke - eaten) / max(1.0 - eaten, 0.05), 0.0, 1.0) * (1.0 + d.x);
    }
    return vec2<f32>(smoke * v.hi.w, g.g);
}

// The flame's colour: dark red to orange to yellowish white.
fn pt_flame_ramp(f: f32) -> vec3<f32> {
    let ember = vec3<f32>(0.5, 0.04, 0.0);
    let orange = vec3<f32>(1.0, 0.42, 0.05);
    let white = vec3<f32>(1.0, 0.86, 0.55);
    return mix(mix(ember, orange, smoothstep(0.0, 0.45, f)), white, smoothstep(0.55, 1.0, f));
}

// All the gases at a point: how thick the smoke is, the light the flames
// give per metre, and the smoke's colour, weighted by how thick each is.
struct PtMedium {
    sigma: f32,
    glow: vec3<f32>,
    albedo: vec3<f32>,
};

fn pt_medium(p: vec3<f32>) -> PtMedium {
    var m: PtMedium;
    m.sigma = 0.0;
    m.glow = vec3<f32>(0.0);
    var tint = vec3<f32>(0.0);
    for (var i = 0u; i < min(pt_volumes.info.x, PT_MAX_VOLUMES); i = i + 1u) {
        let here = pt_one_volume(i, p);
        let v = pt_volumes.items[i];
        m.sigma += here.x;
        m.glow += pt_flame_ramp(here.y) * here.y * 8.0 * v.color.w;
        tint += v.color.rgb * here.x;
    }
    m.albedo = select(vec3<f32>(0.0), tint / m.sigma, m.sigma > 0.0);
    return m;
}

// The light a surface at `p` gets straight from the flame: one point picked
// in the flame, as often as its cell glows, and its glow over the distance
// squared — as the lux a lamp would deliver along `l`, which `brdf_shade`
// takes. The smoke between is the caller's to count.
struct PtFlameLight {
    l: vec3<f32>,
    e: vec3<f32>,
    reach: f32,
};

fn pt_flame_light(p: vec3<f32>) -> PtFlameLight {
    var out: PtFlameLight;
    out.e = vec3<f32>(0.0);
    out.l = vec3<f32>(0.0, 0.0, 1.0);
    out.reach = 0.0;
    let count = pt_volumes.info.y;
    if (!pt_volume_on() || count == 0u) {
        return out;
    }
    // The cell, by its share.
    let u = pt_random();
    var lo = 0u;
    var hi = count - 1u;
    loop {
        if (lo >= hi) {
            break;
        }
        let mid = (lo + hi) / 2u;
        if (pt_flame_cells[mid].y < u) {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    var before = 0.0;
    if (lo > 0u) {
        before = pt_flame_cells[lo - 1u].y;
    }
    let share = pt_flame_cells[lo].y - before;
    if (share <= 0.0) {
        return out;
    }
    let tagged = bitcast<u32>(pt_flame_cells[lo].x);
    let v = pt_volumes.items[min(tagged >> 29u, PT_MAX_VOLUMES - 1u)];
    let index = tagged & 0x1fffffffu;
    let n = v.cells.xyz;
    let cell = vec3<u32>(index % n.x, (index / n.x) % n.y, index / (n.x * n.y));
    let size = (v.hi.xyz - v.lo.xyz) / vec3<f32>(n);
    let x = v.lo.xyz + (vec3<f32>(cell) + vec3<f32>(pt_random(), pt_random(), pt_random())) * size;
    let to = x - p;
    let dist2 = max(dot(to, to), 1e-8);
    let reach = sqrt(dist2);
    out.l = to / reach;
    out.reach = reach;
    // Chosen with this probability per cubic metre.
    let pdf = share / (size.x * size.y * size.z);
    out.e = pt_medium(x).glow / (dist2 * pdf);
    return out;
}

// Local dilated 4x4x4 supervoxel majorant at `p`, reading channel B of the
// Rgba16Float 3D volume grid so empty regions take large null-tracking steps.
fn pt_local_majorant(p: vec3<f32>) -> f32 {
    var local_m = 0.0;
    var global_m = 0.0;
    for (var i = 0u; i < min(pt_volumes.info.x, PT_MAX_VOLUMES); i = i + 1u) {
        let v = pt_volumes.items[i];
        global_m += v.detail.w;
        let uvw = (p - v.lo.xyz) / (v.hi.xyz - v.lo.xyz);
        if (all(uvw >= vec3<f32>(0.0)) && all(uvw <= vec3<f32>(1.0))) {
            let n = vec3<f32>(v.cells.xyz);
            let texel = clamp(uvw * n, vec3<f32>(0.5), n - vec3<f32>(0.5));
            let at = (texel + vec3<f32>(0.0, 0.0, f32(v.cells.w))) / pt_volumes.atlas.xyz;
            let b = textureSampleLevel(pt_volume_grid, pt_volume_sampler, at, 0.0).b;
            local_m += b * v.detail.w;
        }
    }
    return clamp(local_m, max(global_m * 0.05, 1e-4), max(global_m, 1e-4));
}

// Henyey-Greenstein anisotropic phase function (forward scattering g = 0.35).
const PT_VOLUME_G: f32 = 0.35;

fn pt_hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4);
    return (1.0 - g2) / (4.0 * PI * denom * sqrt(denom));
}

fn pt_hg_sample(dir: vec3<f32>, g: f32) -> vec3<f32> {
    let u1 = pt_random();
    let u2 = pt_random();
    var cos_t = 1.0 - 2.0 * u1;
    if (abs(g) > 1e-3) {
        let sq = (1.0 - g * g) / max(1.0 - g + 2.0 * g * u1, 1e-4);
        cos_t = clamp((1.0 + g * g - sq * sq) / (2.0 * g), -1.0, 1.0);
    }
    let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
    let phi = 6.2831853 * u2;
    let frame = pt_orthonormal(dir);
    return normalize(frame * vec3<f32>(sin_t * cos(phi), sin_t * sin(phi), cos_t));
}

// How much of the light gets through the smoke along a ray, up to `reach`:
// ratio tracking using local 4x4x4 dilated supervoxel majorants.
fn pt_transmittance(origin: vec3<f32>, dir: vec3<f32>, reach: f32) -> f32 {
    if (!pt_volume_on()) {
        return 1.0;
    }
    let span = pt_volume_span(origin, dir);
    let end = min(span.y, reach);
    if (end <= span.x) {
        return 1.0;
    }
    var t = span.x;
    var through = 1.0;
    for (var i = 0; i < 256; i = i + 1) {
        let local_m = pt_local_majorant(origin + dir * t);
        t += -log(max(1.0 - pt_random(), 1e-6)) / local_m;
        if (t >= end) {
            break;
        }
        let here = pt_medium(origin + dir * t);
        let step_m = max(local_m, here.sigma);
        through *= max(1.0 - here.sigma / step_m, 0.0);
        if (through < 1e-3) {
            return 0.0;
        }
    }
    return through;
}

// Reproject a world-space eye-relative point to the previous frame's pixel index,
// returning -1 if out of frame or geometrically disoccluded.
fn pt_reproject_pixel(at: vec4<f32>, normal: vec3<f32>) -> i32 {
    if (pt.reproject.x == 0u || at.w < 0.5) {
        return -1;
    }
    let from_last = at.xyz - pt.prev_eye.xyz;
    let clip = pt.prev_view_proj * vec4<f32>(from_last, 1.0);
    if (clip.w <= 0.0) {
        return -1;
    }
    let ndc = clip.xy / clip.w;
    let px = vec2<f32>((ndc.x * 0.5 + 0.5) * f32(pt.size.x), (0.5 - ndc.y * 0.5) * f32(pt.size.y));
    if (px.x < 0.0 || px.y < 0.0 || px.x >= f32(pt.size.x) || px.y >= f32(pt.size.y)) {
        return -1;
    }
    let q = u32(px.y) * pt.size.x + u32(px.x);
    let n = pt.size.x * pt.size.y;
    let aux_base = n * 2u + q * PT_AUX_STRIDE;
    let was = pt_prev[aux_base];
    let was_normal = pt_prev[aux_base + 1u].xyz;
    if (was.w < 0.5) {
        return -1;
    }
    let d = length(from_last);
    if (dot(was_normal, was_normal) < 1e-8 || dot(normal, normal) < 1e-8) {
        return -1;
    }
    if (abs(length(was.xyz) - d) > 0.02 * d + 1e-3 || dot(normalize(was_normal), normalize(normal)) < 0.9) {
        return -1;
    }
    return i32(q);
}

// The mean the last frame had where this pixel's first hit was, and how
// many frames it stands for — nothing when the hit is off that picture or
// was not what the last frame saw there: another surface in front, or one
// facing another way. Its own carried mean comes with it, so a moving view
// keeps up to `reproject.y` frames.
fn pt_carried(at: vec4<f32>, normal: vec3<f32>) -> vec4<f32> {
    let qi = pt_reproject_pixel(at, normal);
    if (qi < 0) {
        return vec4<f32>(0.0);
    }
    let q = u32(qi);
    let n = pt.size.x * pt.size.y;
    let own = pt_prev[q * 2u];
    let carried = pt_prev[n * 2u + q * PT_AUX_STRIDE + 2u];
    let k = max(carried.w - own.w, 0.0);
    let weight = own.w + k;
    if (weight <= 0.0) {
        return vec4<f32>(0.0);
    }
    let mean = (own.rgb + carried.rgb * k) / weight;
    return vec4<f32>(mean, min(weight, f32(pt.reproject.y)));
}

// Cauchy spectral dispersion IOR for RGB channel `ch` (0 = Red 656.3nm,
// 1 = Green 587.6nm, 2 = Blue 486.1nm) parameterized by Abbe number V_d.
fn pt_dispersion_ior(base_ior: f32, dispersion: f32, abbe: f32, ch: i32) -> f32 {
    if (dispersion <= 1e-4 || ch < 0) {
        return base_ior;
    }
    let dn = (base_ior - 1.0) / clamp(abbe, 10.0, 100.0);
    let shift = select(select(0.70, 0.0, ch == 1), -0.30, ch == 0);
    return max(1.01, base_ior + shift * dn * clamp(dispersion, 0.0, 1.0));
}

// Manifold Next Event Estimation (MNEE) refractive caustics: when a shadow ray
// from a rough receiver toward a lamp hits a smooth refractive dielectric, trace
// a compact 4-step specular chain through the glass toward the lamp and return
// the focused refractive transmittance (zero if no valid caustic chain exists).
fn pt_mnee_caustic(
    start: vec3<f32>,
    to_light: vec3<f32>,
    reach: f32,
    light_world: vec3<f32>,
    is_parallel: bool,
    hero_ch: i32,
) -> vec3<f32> {
    let first = pt_trace(start, to_light, reach, false, PT_NOWHERE);
    if (first.t < 0.0) {
        return vec3<f32>(0.0);
    }
    let tri0 = pt_triangles[first.triangle];
    let m0 = tri0.w * PT_SURFACE;
    let trans0 = pt_surfaces[m0 + 1u].w;
    let rough0 = pt_surfaces[m0 + 1u].x;
    let base_ior0 = pt_surfaces[m0 + 2u].w;
    if (trans0 < 0.5 || rough0 > 0.28 || base_ior0 < 1.01) {
        return vec3<f32>(0.0);
    }
    let disp0 = pt_surfaces[m0 + 4u].x;
    let abbe0 = pt_surfaces[m0 + 4u].y;
    let tint0 = pt_surfaces[m0].rgb;
    let ior = pt_dispersion_ior(base_ior0, disp0, abbe0, select(hero_ch, 1, hero_ch < 0));
    let w0 = 1.0 - first.u - first.v;
    let p_hit0 = start + to_light * first.t;
    let n_hit0 = pt_normal_world(
        first.instance,
        pt_normals[tri0.x].xyz * w0 + pt_normals[tri0.y].xyz * first.u + pt_normals[tri0.z].xyz * first.v,
    );
    let basis = pt_orthonormal(n_hit0);
    var aim_pt = p_hit0;
    var best_align = -1.0;
    var best_trans = vec3<f32>(0.0);
    let step_scale = max(first.t * 0.12, 0.02);

    // 4-step manifold walk along the refractor entry surface toward the lamp.
    for (var it = 0u; it < 4u; it = it + 1u) {
        let d_in_raw = aim_pt - start;
        let len_in = length(d_in_raw);
        if (len_in < 1e-5) {
            break;
        }
        let d_in = d_in_raw / len_in;
        let h1 = pt_trace(start, d_in, reach, false, PT_NOWHERE);
        if (h1.t < 0.0) {
            break;
        }
        let t1 = pt_triangles[h1.triangle];
        let m1 = t1.w * PT_SURFACE;
        if (pt_surfaces[m1 + 1u].w < 0.5) {
            break;
        }
        let p1 = start + d_in * h1.t;
        let ww1 = 1.0 - h1.u - h1.v;
        var n1 = pt_normal_world(
            h1.instance,
            pt_normals[t1.x].xyz * ww1 + pt_normals[t1.y].xyz * h1.u + pt_normals[t1.z].xyz * h1.v,
        );
        if (dot(n1, d_in) > 0.0) {
            n1 = -n1;
        }
        let f1 = pt_fresnel_dielectric(clamp(dot(-d_in, n1), 0.0, 1.0), 1.0 / ior);
        let r1 = refract(d_in, n1, 1.0 / ior);
        if (dot(r1, r1) < 1e-6) {
            break;
        }
        // Trace inside glass to exit interface.
        let h2 = pt_trace(p1, r1, reach, false, vec2<u32>(h1.instance, h1.triangle));
        if (h2.t < 0.0) {
            break;
        }
        let p2 = p1 + r1 * h2.t;
        let t2 = pt_triangles[h2.triangle];
        let ww2 = 1.0 - h2.u - h2.v;
        var n2 = pt_normal_world(
            h2.instance,
            pt_normals[t2.x].xyz * ww2 + pt_normals[t2.y].xyz * h2.u + pt_normals[t2.z].xyz * h2.v,
        );
        if (dot(n2, r1) > 0.0) {
            n2 = -n2;
        }
        let f2 = pt_fresnel_dielectric(clamp(dot(-r1, n2), 0.0, 1.0), ior);
        let r2 = refract(r1, n2, ior);
        if (dot(r2, r2) < 1e-6) {
            break;
        }
        let l_goal = select(normalize(light_world - p2), to_light, is_parallel);
        let align = dot(normalize(r2), l_goal);
        if (align > best_align) {
            best_align = align;
            if (align > 0.96) {
                // Verify unobstructed exit from refractor to lamp.
                let rem = select(length(light_world - p2) * 0.999, 1e30, is_parallel);
                if (pt_trace(p2, l_goal, rem, true, vec2<u32>(h2.instance, h2.triangle)).t < 0.0) {
                    let focus = smoothstep(0.96, 0.998, align) * 2.5;
                    best_trans = tint0 * ((1.0 - f1) * (1.0 - f2) * trans0 * focus);
                }
            }
        }
        if (align > 0.998) {
            break;
        }
        // Project angular residual onto entry tangent plane to step aim_pt.
        let err = l_goal - normalize(r2);
        let step_t = (basis[0] * dot(err, basis[0]) + basis[1] * dot(err, basis[1])) * (step_scale / f32(it + 1u));
        aim_pt = p1 + step_t;
    }
    return best_trans;
}

@compute @workgroup_size(8, 8)
fn pt_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= pt.size.x || id.y >= pt.size.y) {
        return;
    }
    let pixel = id.y * pt.size.x + id.x;
    pt_seed = pt_hash(pixel * 9781u + 1u);
    pt_index = pt.sample;
    pt_dim = 0u;

    // What this pixel has so far, read before it is added to.
    var before = vec4<f32>(0.0);
    var before_stats = vec4<f32>(0.0);
    if (pt.sample > 1u) {
        before = pt_sum[pixel * 2u];
        before_stats = pt_sum[pixel * 2u + 1u];
    }
    // Adaptive sampling: a pixel whose mean is already quiet takes no more.
    // Never before 32 of its own, and every sixteenth sample goes to every
    // pixel anyway — a pixel that has not yet met a rare bright path looks
    // quiet and is not.
    if (pt.noise_threshold > 0.0 && before.w >= 32.0 && pt.sample % 16u != 0u) {
        let n = before.w;
        let mean = pt_luminance(before.rgb) / n;
        let spread = max(before_stats.w / n - mean * mean, 0.0) / n;
        if (sqrt(spread) < pt.noise_threshold * max(mean, 1e-4)) {
            return;
        }
    }

    // The ray through a random point about the pixel's middle: the
    // antialiasing. Spread as a bell three quarters of a pixel wide and not
    // evenly over the pixel's square — a box lets an edge step from one
    // pixel to the next, where the bell carries a little of each into its
    // neighbour, as a film renderer's filter does.
    let bell = min(sqrt(-2.0 * log(max(pt_random(), 1e-6))) * 0.4, 1.25);
    let around = 6.2831853 * pt_random();
    let jitter = vec2<f32>(0.5) + bell * vec2<f32>(cos(around), sin(around));
    let full_w = select(pt.size.x, pt.tile.z, pt.tile.z > 0u);
    let full_h = select(pt.size.y, pt.tile.w, pt.tile.w > 0u);
    let ndc = vec2<f32>(
        (f32(id.x + pt.tile.x) + jitter.x) / f32(full_w) * 2.0 - 1.0,
        1.0 - (f32(id.y + pt.tile.y) + jitter.y) / f32(full_h) * 2.0,
    );
    let near = pt.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let mid = pt.inv_view_proj * vec4<f32>(ndc, 0.5, 1.0);
    var origin = near.xyz / near.w + pt.eye.xyz;
    var dir = normalize(mid.xyz / mid.w - near.xyz / near.w);
    // A lens, when the camera has an aperture: the ray leaves a random point
    // on it and passes through the point the pinhole ray meets at the focus
    // distance — what is there is sharp, what is not is blurred by as much
    // as a real lens would blur it.
    if (pt.lens.x > 0.0) {
        let forward = normalize(cross(pt.up.xyz, pt.right.xyz));
        let focus = origin + dir * (pt.lens.y / max(dot(dir, forward), 1e-4));
        let r = sqrt(pt_random()) * pt.lens.x;
        let a = 6.2831853 * pt_random();
        origin += pt.right.xyz * (r * cos(a)) + pt.up.xyz * (r * sin(a));
        dir = normalize(focus - origin);
    }

    // How wide a pixel is, as an angle: the ray cone a texture is read over.
    // A bump reads its height one pixel's width across and one down, as the
    // viewport does from its derivatives.
    let beside = pt.inv_view_proj * vec4<f32>(ndc + vec2<f32>(2.0 / f32(full_w), 0.0), 0.5, 1.0);
    let spread = length(normalize(beside.xyz / beside.w - near.xyz / near.w) - normalize(mid.xyz / mid.w - near.xyz / near.w));
    var travelled = 0.0;

    var radiance = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    // The light that reached the first surface straight from a source,
    // set when the path bounces past it: what is left after is the light
    // that came the long way, which is where fireflies come from. Negative
    // until then.
    var direct = vec3<f32>(-1.0);
    // The first surface's colour, for the denoiser to keep a texture's
    // squares apart by: white where the path met nothing, or glass first.
    var first_albedo = vec3<f32>(1.0);
    var met_surface = false;
    var aux_captured = false;
    // Multi-AOV accumulators for this sample: Diffuse, Specular, Emission, and primary material ID.
    var diffuse_aov = vec3<f32>(0.0);
    var specular_aov = vec3<f32>(0.0);
    var emission_aov = vec3<f32>(0.0);
    // 0 = direct/primary (not yet bounced), 1 = primary diffuse bounce, 2 = primary specular/glass bounce.
    var first_lobe = 0u;
    var first_mat_id = 0u;
    // Hero RGB wavelength channel for unbiased Cauchy spectral dispersion (-1 = polychromatic).
    var hero_ch = -1;
    // Per-pixel temporal ReSTIR-DI reservoir state written to pt_aux[+4/+5].w.
    var res_lamp = 0u;
    var res_m = 0u;
    var res_w = 0.0;
    // Negative uses binary `met_surface`; shadow catchers set exact shadow matte alpha.
    var coverage_alpha = -1.0;
    // Where that first surface is, from the eye, and which way it faces.
    var first_at = vec4<f32>(0.0);
    var first_normal = vec3<f32>(0.0);
    // Glass is not counted against the bounces: a path through a block of it
    // crosses two faces and, at the steep angles total internal reflection
    // traps, several more — counted, it would run out inside and come back
    // black. Its own, larger budget instead.
    var bounce = 0u;
    var crossings = 0u;
    var skip = PT_NOWHERE;
    // The probability per solid angle the last bounce had of going where it
    // went, for weighting a glow it finds; negative when the light-aiming
    // could not have found it (the camera's ray, glass), and it counts whole.
    var last_pdf = -1.0;
    // Whether the way the path is going was drawn by smoke, which had just
    // aimed at the lamps: a sun it finds that way is one it has counted.
    var sun_done = false;
    // The floor: whether the camera's ray has been tried against it, and,
    // once it was met, the backdrop it stands for — what a reflection off it
    // that finds nothing shows.
    var floor_tried = false;
    // Whether this is still the camera's own line of sight: gone only
    // through what lets it through — a cut-away, a pane of glass — and not
    // yet turned by anything. What it sees then is the floor and the
    // backdrop, as with nothing in the way: they had been only for a ray
    // that met nothing at all, and a glass on the studio floor stood on
    // the raw environment with no shadow under it.
    var sight = true;
    var floor_back = vec3<f32>(-1.0);
    // Nested dielectrics stack (index 0 = air: IOR 1.0, zero absorption).
    // Pushing/popping by surface index handles nested glass/liquid/ice
    // boundaries and restores enclosing Beer-Lambert absorption on exit.
    var med_ior = array<f32, 4>(1.0, 1.0, 1.0, 1.0);
    var med_abs = array<vec3<f32>, 4>(vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0));
    var med_mat = array<u32, 4>(PT_NONE, PT_NONE, PT_NONE, PT_NONE);
    var med_depth = 0u;
    // Previous surface point/normal (eye-relative) for exact sun-disc MIS on sky miss.
    var prev_hit_at = vec3<f32>(0.0);
    var prev_hit_geo = vec3<f32>(0.0);
    // The path has walked below a surface and is leaving by the face it meets
    // next: that face is lit as the point the light comes out of, not
    // shaded as the material.
    var leaving_below = false;
    var step = 0u;
    loop {
        if (bounce > pt.max_bounces || crossings > 16u) {
            break;
        }
        pt_dimensions(step);
        step = step + 1u;
        let hit = pt_trace(origin, dir, 1e30, false, skip);
        skip = PT_NOWHERE;
        // A product shot's floor, met by the camera's ray before anything
        // else: the backdrop where it is, darkened where what stands on it
        // keeps the light off, and a faint mirror of what is above. Only the
        // camera's ray meets it — it is a backdrop, not a thing in the room,
        // and the light the scene's surfaces get is the room's as before.
        if (pt.ground.y > 0.0 && pt.reproject.z == 0u && !floor_tried && bounce == 0u && sight) {
            floor_tried = true;
            let tg = select(-1.0, (pt.ground.x - origin.z) / dir.z, dir.z < -1e-6);
            // A face lying on the floor is in front of it: without the
            // margin the two took turns, sample by sample.
            if (tg > 0.0 && (hit.t < 0.0 || tg < hit.t - 1e-4 * max(1.0, tg))) {
                let g = origin + dir * tg;
                let back = backdrop_at(ndc.y);
                // The lamps, by how much each gives here, and how much of
                // that gets past what stands between.
                var lamp_all = 0.0;
                var lamp_seen = 0.0;
                for (var k = 0u; k < pt.light_count; k = k + 1u) {
                    let light = lights[k];
                    if ((light.flags & FLAG_GEOMETRY) != 0u) {
                        continue;
                    }
                    let rel = g - pt.eye.xyz;
                    let to_light = direction_to(light, rel);
                    let e = pt_luminance(illuminance_at(light, rel)) * max(to_light.z, 0.0);
                    if (e <= 0.0) {
                        continue;
                    }
                    var reach = 1e30;
                    if (light.falloff != FALLOFF_PARALLEL) {
                        reach = length(light.position.xyz - rel) * 0.999;
                    }
                    lamp_all += e;
                    if (!casts_shadow(light) || pt_trace(g, to_light, reach, true, PT_NOWHERE).t < 0.0) {
                        lamp_seen += e;
                    }
                }
                // The room: one direction over the sky, cosine weighted —
                // the soft dark under and round a part.
                let r1 = pt_random();
                let phi = 6.2831853 * pt_random();
                let rr = sqrt(r1);
                let up = vec3<f32>(rr * cos(phi), rr * sin(phi), sqrt(max(1.0 - r1, 0.0)));
                let sky = select(1.0, 0.0, pt_trace(g, up, 1e30, true, PT_NOWHERE).t >= 0.0);
                var seen = sky;
                if (lamp_all > 0.0) {
                    seen = mix(sky, lamp_seen / lamp_all, 0.6);
                }
                let shade = mix(1.0, seen, 0.8);
                let c = max(-dir.z, 0.0);
                let f = pt.ground.z * (1.0 + 4.0 * pow(clamp(1.0 - c, 0.0, 1.0), 5.0));
                let floor_c = throughput * back * shade * (1.0 - f);
                radiance += floor_c;
                diffuse_aov += floor_c;
                // The floor is the first surface, for the denoiser: plain,
                // facing up — unless glass was, in front of it.
                if (!met_surface) {
                    met_surface = true;
                    first_at = vec4<f32>(g - pt.eye.xyz, 1.0);
                }
                if (!aux_captured) {
                    aux_captured = true;
                    first_albedo = clamp(throughput, vec3<f32>(0.0), vec3<f32>(1.0));
                    first_normal = vec3<f32>(0.0, 0.0, 1.0);
                }
                first_lobe = 2u;
                sight = false;
                throughput *= f;
                floor_back = back;
                origin = g;
                dir = reflect(dir, vec3<f32>(0.0, 0.0, 1.0));
                last_pdf = -1.0;
                continue;
            }
        }
        // Through the smoke first, as far as the surface it would meet:
        // local supervoxel majorant delta tracking + Henyey-Greenstein phase (g = 0.35).
        if (pt_volume_on()) {
            let span = pt_volume_span(origin, dir);
            let end = select(span.y, min(span.y, hit.t), hit.t >= 0.0);
            var scattered = false;
            var at = origin;
            var tint = vec3<f32>(1.0);
            if (end > span.x) {
                var t = span.x;
                for (var i = 0; i < 512; i = i + 1) {
                    let local_m = pt_local_majorant(origin + dir * t);
                    t += -log(max(1.0 - pt_random(), 1e-6)) / local_m;
                    if (t >= end) {
                        break;
                    }
                    let x = origin + dir * t;
                    let here = pt_medium(x);
                    let step_m = max(local_m, here.sigma);
                    if (last_pdf < 0.0 || pt_volumes.info.y == 0u) {
                        let em = throughput * here.glow / step_m;
                        radiance += em;
                        if (first_lobe == 0u) {
                            emission_aov += em;
                        } else if (first_lobe == 1u) {
                            diffuse_aov += em;
                        } else {
                            specular_aov += em;
                        }
                    }
                    if (pt_random() * step_m < here.sigma) {
                        tint = here.albedo;
                        scattered = true;
                        at = x;
                        break;
                    }
                }
            }
            if (scattered) {
                bounce += 1u;
                if (bounce > pt.max_bounces) {
                    break;
                }
                throughput *= tint;
                if (pt.light_count > 0u) {
                    let k = min(u32(pt_random() * f32(pt.light_count)), pt.light_count - 1u);
                    let light = lights[k];
                    if ((light.flags & FLAG_GEOMETRY) == 0u) {
                        let rel = at - pt.eye.xyz;
                        let to_light = direction_to(light, rel);
                        let e = illuminance_at(light, rel) * f32(pt.light_count);
                        var reach = 1e30;
                        if (light.falloff != FALLOFF_PARALLEL) {
                            reach = length(light.position.xyz - rel) * 0.999;
                        }
                        if (pt_luminance(e) > 0.0) {
                            var lit = 1.0;
                            if (casts_shadow(light)) {
                                if (pt_trace(at, to_light, reach, true, PT_NOWHERE).t >= 0.0) {
                                    lit = 0.0;
                                } else {
                                    lit = pt_transmittance(at, to_light, reach);
                                }
                            }
                            let phase = pt_hg_phase(dot(dir, to_light), PT_VOLUME_G);
                            let contrib = throughput * e * (lit * phase);
                            radiance += contrib;
                            if (first_lobe == 2u) {
                                specular_aov += contrib;
                            } else {
                                diffuse_aov += contrib;
                            }
                        }
                    }
                }
                origin = at;
                dir = pt_hg_sample(dir, PT_VOLUME_G);
                last_pdf = -1.0;
                sun_done = true;
                if (bounce >= 3u) {
                    let keep = clamp(max(max(throughput.r, throughput.g), throughput.b), 0.05, 0.95);
                    if (pt_random() > keep) {
                        break;
                    }
                    throughput /= keep;
                }
                continue;
            }
        }
        if (hit.t < 0.0) {
            // Transparent background: primary camera ray escaping directly to
            // sky contributes zero radiance and zero coverage alpha.
            if (pt.reproject.z != 0u && bounce == 0u && sight) {
                break;
            }
            var sky_c = vec3<f32>(0.0);
            if (floor_back.x >= 0.0) {
                sky_c = throughput * floor_back;
            } else if (shading.backdrop.w > 0.0 && bounce == 0u && sight) {
                sky_c = throughput * backdrop_at(ndc.y);
            } else {
                var weight = 1.0;
                if (last_pdf >= 0.0 && pt.env.z != 0u) {
                    weight = pt_power(last_pdf, pt_env_share() * pt_env_pdf(dir));
                }
                sky_c = throughput * pt_environment(dir) * weight;
                if ((bounce > 0u || !sight) && !sun_done && pt.light_count > 0u) {
                    let lamp_share = pt_lamp_share();
                    for (var k = 0u; k < pt.light_count; k = k + 1u) {
                        let light = lights[k];
                        if (light.falloff != FALLOFF_PARALLEL
                            || (light.flags & FLAG_GEOMETRY) != 0u
                            || light.direction.w <= 1e-4) {
                            continue;
                        }
                        let cos_s = cos(light.direction.w);
                        if (dot(dir, -light.direction.xyz) >= cos_s) {
                            let omega = max(2.0 * PI * (1.0 - cos_s), 1e-7);
                            var sun_w = 1.0;
                            if (last_pdf >= 0.0) {
                                let p_sun = pt_lamp_pick_prob(k, prev_hit_at, prev_hit_geo) * lamp_share / omega;
                                sun_w = pt_power(last_pdf, p_sun);
                            }
                            sky_c += throughput * (light.amount.rgb / omega) * sun_w;
                        }
                    }
                }
            }
            radiance += sky_c;
            if (first_lobe == 0u) {
                emission_aov += sky_c;
            } else if (first_lobe == 1u) {
                diffuse_aov += sky_c;
            } else {
                specular_aov += sky_c;
            }
            break;
        }
        // Through a tinted medium, what it took over the way here.
        throughput *= exp(-med_abs[med_depth] * hit.t);
        let tri = pt_triangles[hit.triangle];
        let w = 1.0 - hit.u - hit.v;
        let p = origin + dir * hit.t;
        let a = pt_world(hit.instance, tri.x);
        let e1w = pt_world(hit.instance, tri.y) - a;
        let e2w = pt_world(hit.instance, tri.z) - a;
        var geometric = normalize(cross(e1w, e2w));
        var n = pt_normal_world(hit.instance, pt_normals[tri.x].xyz * w + pt_normals[tri.y].xyz * hit.u + pt_normals[tri.z].xyz * hit.v);
        // Which side the path arrived from, before the normals are turned to
        // face it: glass bends the other way on the way out. Asked of the
        // mesh's normal, which points out of the solid; the winding of one
        // triangle says nothing about which side is inside.
        let entering = dot(n, dir) < 0.0;
        // Both sides lit, as the rasteriser's are.
        if (dot(geometric, dir) > 0.0) {
            geometric = -geometric;
        }
        let turned = dot(n, geometric) < 0.0;
        let m = tri.w * PT_SURFACE;
        travelled += hit.t;

        // The surface's own material, compiled from its graph — the code the
        // viewport runs — when it has one; light panels have none.
        let material_index = pt_surfaces[m + 3u].y;
        var made: PtMaterialOut;
        // The direction U runs on the triangle, in the world: what a
        // stretched highlight is measured from. Zero where the UVs give none.
        var uv_tangent = vec3<f32>(0.0);
        if (material_index > 0.0) {
            let la = pt_local[tri.x * 2u].xyz;
            let lb = pt_local[tri.y * 2u].xyz;
            let lc = pt_local[tri.z * 2u].xyz;
            let local_p = la * w + lb * hit.u + lc * hit.v;
            let local_n = normalize(pt_local[tri.x * 2u + 1u].xyz * w + pt_local[tri.y * 2u + 1u].xyz * hit.u + pt_local[tri.z * 2u + 1u].xyz * hit.v);
            let uva = pt_uvs[tri.x];
            let du1 = pt_uvs[tri.y] - uva;
            let du2 = pt_uvs[tri.z] - uva;
            let uv = uva * w + pt_uvs[tri.y] * hit.u + pt_uvs[tri.z] * hit.v;
            let e1l = lb - la;
            let e2l = lc - la;
            let uv_det = du1.x * du2.y - du2.x * du1.y;
            if (abs(uv_det) > 1e-20) {
                uv_tangent = (e1w * du2.y - e2w * du1.y) / uv_det;
            }
            // How much bigger the object is here than in its own space.
            let grow = sqrt(length(cross(e1w, e2w)) / max(length(cross(e1l, e2l)), 1e-30));
            let width = max(spread * travelled, 1e-4) / max(grow, 1e-30);
            let around = pt_orthonormal(local_n);
            let pdx = around[0] * width;
            let pdy = around[1] * width;
            made = pt_material(
                u32(material_index) - 1u,
                uv,
                pt_uv_along(pdx, e1l, e2l, du1, du2),
                pt_uv_along(pdy, e1l, e2l, du1, du2),
                local_p,
                local_n,
                pdx,
                pdy,
                abs(dot(n, dir)),
            );
            // Cut away (MASK) or stochastic translucency (BLEND): the path goes
            // on as if the triangle were not there, not counted as a bounce.
            let pass_through = (made.clip > 0.0 && made.alpha < made.clip)
                || (made.clip == 0.0
                    && made.alpha < 0.999
                    && pt_random() > clamp(made.alpha, 0.0, 1.0));
            if (pass_through) {
                origin = p;
                skip = vec2<u32>(hit.instance, hit.triangle);
                crossings += 1u;
                // The floor again, from here on.
                floor_tried = false;
                continue;
            }
            // A normal map's tilt, in the frame the UVs give the triangle:
            // +X along U and +Y along V, as the viewport's frame is.
            if (any(made.normal != vec3<f32>(0.0, 0.0, 1.0))) {
                let r = du1.x * du2.y - du2.x * du1.y;
                if (abs(r) > 1e-20) {
                    var t = (e1w * du2.y - e2w * du1.y) / r;
                    var b = (e2w * du1.x - e1w * du2.x) / r;
                    t = t - n * dot(n, t);
                    b = b - n * dot(n, b);
                    if (dot(t, t) > 1e-20 && dot(b, b) > 1e-20) {
                        let tilted = normalize(t) * made.normal.x + normalize(b) * made.normal.y + n * made.normal.z;
                        if (dot(tilted, tilted) > 1e-20) {
                            n = normalize(tilted);
                        }
                    }
                }
            }
            // A bump's gradient, carried from the object's space into the
            // world's: the world vector with the same dots against the
            // triangle's edges, measured against a normal grown as the
            // object has been.
            if (any(made.gradient != vec3<f32>(0.0))) {
                let g = pt_dual(e1w, e2w, dot(made.gradient, e1l), dot(made.gradient, e2l));
                let tilted = n - g * grow;
                if (dot(tilted, tilted) > 1e-20) {
                    n = normalize(tilted);
                }
            }
        }
        if (turned) {
            n = -n;
        }
        // CAD micro-edge normal rounding (Bevel shader node): probe same-instance
        // neighbors within `made.bevel_radius` so hard 90° edges catch highlights.
        if (material_index > 0.0 && made.bevel_radius > 1e-5 && !leaving_below) {
            let n_bev = pt_bevel_normal(p, geometric, n, hit.instance, made.bevel_radius);
            if (dot(n_bev, -dir) > 0.05) {
                n = n_bev;
            }
        }
        // A glowing surface adds its light wherever a path meets it — whole
        // when nothing could have aimed at it, weighted against the aiming
        // otherwise. See `pt_emitter_pdf`.
        // A one-sided glow — an area light's panel — lights only the side its
        // normals face, so a path arriving from behind finds nothing.
        let lit_side = (entering || pt_surfaces[m + 3u].x == 0.0) && !leaving_below;
        let surface_glow = select(pt_surfaces[m + 2u].rgb, made.emission, material_index > 0.0);
        let glow = select(vec3<f32>(0.0), surface_glow, lit_side);
        if (pt_luminance(glow) > 0.0) {
            var weight = 1.0;
            if (last_pdf >= 0.0) {
                let cos_l = abs(dot(geometric, dir));
                weight = pt_power(last_pdf, pt_emitter_pdf(pt_surfaces[m + 2u].rgb, hit.t * hit.t, cos_l));
            }
            let em = throughput * glow * weight;
            radiance += em;
            if (first_lobe == 0u) {
                emission_aov += em;
            } else if (first_lobe == 1u) {
                diffuse_aov += em;
            } else {
                specular_aov += em;
            }
        }
        let extra = pt_surfaces[m + 1u];
        var s = surface_default();
        s.base_color = pt_surfaces[m].rgb;
        s.metallic = pt_surfaces[m].a;
        s.roughness = extra.x;
        var mat_transmission = extra.w;
        var mat_ior = pt_surfaces[m + 2u].w;
        var mat_shadow_catcher = pt_surfaces[m + 3u].w;
        var mat_dispersion = pt_surfaces[m + 4u].x;
        var mat_dispersion_abbe = pt_surfaces[m + 4u].y;
        if (material_index > 0.0) {
            s = made.surface;
            s.tangent = uv_tangent;
            mat_transmission = clamp(made.transmission, 0.0, 1.0);
            mat_ior = max(made.ior, 1.0);
            mat_shadow_catcher = max(mat_shadow_catcher, made.shadow_catcher);
            mat_dispersion = max(mat_dispersion, made.dispersion);
            if (made.dispersion > 0.0) {
                mat_dispersion_abbe = made.dispersion_abbe;
            }
        }
        // The images multiply the dials, as the rasterised material does: the
        // same corner of the same picture, wrapped the same way.
        if (material_index <= 0.0 && (extra.y >= 0.0 || extra.z >= 0.0)) {
            // Turned so V runs up the picture, as the compiled materials do.
            let at = fract(pt_uvs[tri.x] * w + pt_uvs[tri.y] * hit.u + pt_uvs[tri.z] * hit.v);
            let uv = vec2<f32>(at.x, 1.0 - at.y);
            if (extra.y >= 0.0) {
                s.base_color *= textureSampleLevel(pt_colour_images, pt_image_sampler, uv, i32(extra.y), 0.0).rgb;
            }
            if (extra.z >= 0.0) {
                let mr = textureSampleLevel(pt_data_images, pt_image_sampler, uv, i32(extra.z), 0.0);
                s.roughness *= mr.g;
                s.metallic *= mr.b;
            }
        }
        // The vertex colour, as glTF's `COLOR_0` multiplies the base colour.
        let tint = unpack4x8unorm(pt_colors[tri.x]) * w
            + unpack4x8unorm(pt_colors[tri.y]) * hit.u
            + unpack4x8unorm(pt_colors[tri.z]) * hit.v;
        s.base_color *= tint.rgb;
        s.roughness = max(s.roughness, 0.02);
        let surface_albedo = s.base_color * (1.0 - s.metallic) * 0.96
            + mix(vec3<f32>(0.04), s.base_color, s.metallic);
        // Primary hit (for coverage alpha and temporal reprojection): capture
        // even after alpha cut-outs (`crossings > 0`) so foliage/cut-outs are
        // never treated as sky.
        if (!met_surface && bounce == 0u) {
            met_surface = true;
            first_at = vec4<f32>(p - pt.eye.xyz, 1.0);
            first_mat_id = tri.w + 1u;
            // Fallback aux guides if a glass ray reflects or exits to sky.
            first_albedo = clamp(throughput * surface_albedo, vec3<f32>(0.0), vec3<f32>(1.0));
            first_normal = n;
        }
        // Denoiser albedo/normal guides: use the smooth/normal-mapped shading
        // normal `n` and propagate through transmissive glass so details seen
        // behind glass keep crisp OIDN guides.
        if (!aux_captured && (mat_transmission < 0.5 || bounce > 0u)) {
            aux_captured = true;
            first_albedo = clamp(throughput * surface_albedo, vec3<f32>(0.0), vec3<f32>(1.0));
            first_normal = n;
        }
        var v = -dir;
        // Out from below: the face met from inside is where the light comes
        // out, a diffuse emergence — so it is shaded as a white matte facing
        // out, the colour having been taken on the walk.
        let emerging = leaving_below;
        if (emerging) {
            leaving_below = false;
            geometric = -geometric;
            n = select(-n, n, dot(n, geometric) > 0.0);
            s = surface_default();
            s.base_color = vec3<f32>(1.0);
            s.roughness = 1.0;
            s.specular = 0.0;
            v = n;
        }
        let start = p + geometric * 1e-3 * max(1.0, length(p - pt.eye.xyz) * 0.01);

        // Shadow catcher material (primary camera rays): estimates occluded vs
        // unoccluded illumination from scene lamps and sky so the mesh blends
        // seamlessly into the backdrop/HDRI (or outputs a pure shadow matte
        // alpha channel when rendering with transparent background). Indirect
        // bounces still see the mesh's diffuse surface for realistic bounce fill.
        if (mat_shadow_catcher > 0.5 && bounce == 0u && sight && !emerging) {
            var unoccluded_lum = 0.0;
            var lit_lum = 0.0;
            let rel = p - pt.eye.xyz;
            for (var k = 0u; k < pt.light_count; k = k + 1u) {
                let light = lights[k];
                if ((light.flags & FLAG_GEOMETRY) != 0u) {
                    continue;
                }
                let to_light = direction_to(light, rel);
                let facing = max(dot(to_light, n), 0.0);
                let e = pt_luminance(illuminance_at(light, rel)) * facing;
                if (e <= 0.0) {
                    continue;
                }
                var aim = to_light;
                var reach = 1e30;
                let around = pt_orthonormal(to_light);
                if (light.falloff == FALLOFF_PARALLEL) {
                    let spread = light.direction.w;
                    if (spread > 0.0) {
                        let cos_t = 1.0 - pt_random() * (1.0 - cos(spread));
                        let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
                        let a = 6.2831853 * pt_random();
                        aim = around * vec3<f32>(sin_t * cos(a), sin_t * sin(a), cos_t);
                    }
                } else {
                    let r = sqrt(pt_random()) * light.position.w;
                    let a = 6.2831853 * pt_random();
                    let point = light.position.xyz + around * vec3<f32>(r * cos(a), r * sin(a), 0.0);
                    let offset = point - rel;
                    reach = length(offset) * 0.999;
                    aim = offset / max(length(offset), 1e-6);
                }
                unoccluded_lum += e;
                if (!casts_shadow(light) || pt_trace(start, aim, reach, true, PT_NOWHERE).t < 0.0) {
                    lit_lum += e;
                }
            }
            // Sky ambient contribution (cosine-weighted hemisphere sample).
            let sc_frame = pt_orthonormal(n);
            let r1 = pt_random();
            let phi = 6.2831853 * pt_random();
            let rr = sqrt(r1);
            let sky_dir = normalize(sc_frame * vec3<f32>(rr * cos(phi), rr * sin(phi), sqrt(max(1.0 - r1, 0.0))));
            let sky_lum = pt_luminance(pt_environment(sky_dir)) * PI;
            if (sky_lum > 0.0) {
                unoccluded_lum += sky_lum;
                if (pt_trace(start, sky_dir, 1e30, true, PT_NOWHERE).t < 0.0) {
                    lit_lum += sky_lum;
                }
            }
            let shadow_factor = select(1.0, clamp(lit_lum / unoccluded_lum, 0.0, 1.0), unoccluded_lum > 1e-6);
            if (pt.reproject.z != 0u) {
                // Transparent background: clear where lit, opaque black where shadowed.
                coverage_alpha = clamp(1.0 - shadow_factor, 0.0, 1.0);
            } else {
                let bg = select(pt_environment(dir), backdrop_at(ndc.y), shading.backdrop.w > 0.0);
                let sc_c = throughput * bg * shadow_factor;
                radiance += sc_c;
                diffuse_aov += sc_c;
            }
            break;
        }

        // From here the surface chooses where the path goes, not the smoke.
        sun_done = false;
        let transmission = select(mat_transmission, 0.0, emerging);

        // Glass, chosen as often as the surface is glass: uses exact unpolarized
        // dielectric Fresnel, VNDF microfacet normal sampling with Smith G2/G1
        // weighting, Cauchy hero-wavelength spectral dispersion, and a 4-level
        // nested dielectrics stack for glass/liquid interfaces.
        if (transmission > 0.0 && pt_random() < transmission) {
            if (first_lobe == 0u) {
                first_lobe = 2u;
            }
            // Unbiased hero-wavelength channel split on first dispersive glass hit.
            if (mat_dispersion > 1e-4 && hero_ch < 0) {
                hero_ch = i32(min(u32(pt_random() * 3.0), 2u));
                let mask = vec3<f32>(
                    select(0.0, 3.0, hero_ch == 0),
                    select(0.0, 3.0, hero_ch == 1),
                    select(0.0, 3.0, hero_ch == 2),
                );
                throughput *= mask;
            }
            let eff_ior = pt_dispersion_ior(mat_ior, mat_dispersion, mat_dispersion_abbe, hero_ch);
            let cur_ior = med_ior[med_depth];
            // When exiting, find the matching medium in the stack to determine
            // the enclosing medium's IOR (supports both nested and overlapping
            // liquid-in-glass boundaries).
            var exit_idx = med_depth;
            var next_ior = 1.0;
            if (!entering && med_depth > 0u) {
                for (var si = med_depth; si >= 1u; si = si - 1u) {
                    if (med_mat[si] == tri.w) {
                        exit_idx = si;
                        break;
                    }
                }
                next_ior = med_ior[exit_idx - 1u];
            }
            let eta = select(eff_ior / next_ior, cur_ior / eff_ior, entering);
            // Sample visible microfacet normal via full Dupuy-Benyoub VNDF
            // (unbounded, since refracted rays use microfacets across the full
            // visible hemisphere).
            let alpha = s.roughness * s.roughness;
            let gframe = pt_orthonormal(n);
            let v_local = vec3<f32>(dot(gframe[0], v), dot(gframe[1], v), max(dot(n, v), 1e-4));
            var h = n;
            if (alpha > 1e-4) {
                let h_local = pt_vndf_local(v_local, alpha, alpha, false);
                h = normalize(gframe * h_local);
            }
            let cos_i = clamp(dot(v, h), 0.0, 1.0);
            let fresnel = pt_fresnel_dielectric(cos_i, eta);
            let bent = refract(dir, h, eta);
            var next = reflect(dir, h);
            var through = false;
            if (dot(bent, bent) > 0.0 && pt_random() >= fresnel) {
                next = bent;
                through = true;
            }
            // Smith height-correlated microfacet weight `G2(v, l) / G1(v)` for
            // rough glass (equals 1.0 for smooth glass).
            if (alpha > 1e-4) {
                let lv = pt_ggx_lambda(v_local.z, alpha);
                let ll = pt_ggx_lambda(dot(n, next), alpha);
                throughput *= (1.0 + lv) / max(1.0 + lv + ll, 1e-6);
            }
            if (through) {
                if (entering) {
                    throughput *= s.base_color;
                    if (med_depth < 3u) {
                        med_depth += 1u;
                        med_ior[med_depth] = eff_ior;
                        med_abs[med_depth] = pt_absorption(s);
                        med_mat[med_depth] = tri.w;
                    }
                } else if (med_depth > 0u) {
                    // Remove `exit_idx` and preserve any enclosing/inner entries.
                    for (var si = exit_idx; si < med_depth; si = si + 1u) {
                        med_ior[si] = med_ior[si + 1u];
                        med_abs[si] = med_abs[si + 1u];
                        med_mat[si] = med_mat[si + 1u];
                    }
                    med_depth -= 1u;
                }
                // From the surface itself, leaving this triangle behind: an
                // offset through would step past whatever lies flush against
                // the far side.
                origin = p;
                skip = vec2<u32>(hit.instance, hit.triangle);
                // Still the line of sight, bent: the floor again from here.
                floor_tried = false;
            } else {
                if (dot(next, geometric) <= 0.0) {
                    break;
                }
                origin = start;
                // Turned back by the glass: a reflection, not what is seen
                // through it.
                sight = false;
            }
            dir = normalize(next);
            crossings += 1u;
            last_pdf = -1.0;
            continue;
        }
        if (bounce == 1u && direct.x < 0.0) {
            direct = radiance;
        }
        bounce += 1u;

        // Below the surface: as often as its diffuse light scatters inside,
        // the path goes in and walks — scattering by the medium's albedo,
        // lengths drawn from its mean free path — until it meets a face of
        // the solid, which it leaves by next turn. The rest of the time the
        // surface is shaded without that share of its diffuse lobe, which
        // the walk stands for.
        let p_below = pt_below_chance(s);
        if (p_below > 0.0) {
            if (pt_random() < p_below) {
                let share = specular_share(surface_f0(s), clamp(dot(n, v), 1e-4, 1.0), surface_lobe_roughness(s));
                throughput *= (vec3<f32>(1.0) - share) * (pt_below_weight(s) / p_below);
                let walked = pt_walk(
                    p - geometric * 1e-4 * max(1.0, length(p - pt.eye.xyz) * 0.01),
                    -geometric,
                    s,
                    hit.instance,
                );
                if (walked.out == 0u) {
                    break;
                }
                throughput *= walked.carried;
                origin = walked.at;
                dir = walked.dir;
                skip = PT_NOWHERE;
                leaving_below = true;
                last_pdf = -1.0;
                continue;
            }
            throughput /= 1.0 - p_below;
            s.diffuse_weight = 1.0 - clamp(s.subsurface, 0.0, 1.0);
            // What is left is the surface's own colour: the share that went
            // below carried the medium's.
            s.subsurface = 0.0;
        }

        // Aim at a glowing triangle, or at a lamp: one of the two, its share
        // made up by dividing by how often it is chosen.
        let env_share = pt_env_share();
        let aim_at_glow = pt.emitter_count > 0u;
        let aim_at_sky = pt.env.z != 0u;
        if (aim_at_sky) {
            let l = pt_env_sample();
            if (dot(l, geometric) > 0.0) {
                let pdf = env_share * pt_env_pdf(l);
                if (pdf > 0.0 && pt_trace(start, l, 1e30, true, PT_NOWHERE).t < 0.0) {
                    let e = pt_environment_aimed(l) / pdf * pt_transmittance(start, l, 1e30);
                    let weight = pt_power(pdf, pt_bsdf_pdf(s, n, v, l));
                    let nol_e = max(dot(n, l), 0.0);
                    if (nol_e > 0.0) {
                        let ev = brdf_evaluate(s, n, v, l);
                        let sc = throughput * e * (nol_e * weight);
                        let dc = sc * ev.diffuse;
                        let sp = sc * ev.specular;
                        radiance += dc + sp;
                        if (first_lobe == 0u) {
                            diffuse_aov += dc;
                            specular_aov += sp;
                        } else if (first_lobe == 1u) {
                            diffuse_aov += dc + sp;
                        } else {
                            specular_aov += dc + sp;
                        }
                    }
                }
            }
        }
        if (aim_at_glow) {
            // 2-candidate Resampled Importance Sampling (RIS) over emissive
            // triangles: picks candidates weighted by local solid-angle
            // contribution (luminance * facing * cos_emit / dist^2) before
            // casting a single shadow ray, while keeping Veach MIS unbiased.
            let ris_m = select(1u, 2u, pt.emitter_count > 1u);
            var w_sum = 0.0;
            var win_picked = PT_NOWHERE;
            var win_l = vec3<f32>(0.0);
            var win_dist2 = 0.0;
            var win_cos_l = 0.0;
            var win_le = vec3<f32>(0.0);
            var win_p_hat = 0.0;
            for (var c = 0u; c < ris_m; c = c + 1u) {
                let entry = pt_emitters[pt_pick_emitter(pt_random())];
                let picked = vec2<u32>(bitcast<u32>(entry.z), bitcast<u32>(entry.x));
                let et = pt_triangles[picked.y];
                let ea = pt_world(picked.x, et.x);
                let eb = pt_world(picked.x, et.y);
                let ec = pt_world(picked.x, et.z);
                let r1 = sqrt(pt_random());
                let r2 = pt_random();
                let u_res = pt_random();
                let q = ea * (1.0 - r1) + eb * (r1 * (1.0 - r2)) + ec * (r1 * r2);
                let face = cross(eb - ea, ec - ea);
                let to = q - p;
                let dist2 = dot(to, to);
                let l = to * inverseSqrt(max(dist2, 1e-12));
                let cos_l = abs(dot(normalize(face), l));
                var le = pt_surfaces[et.w * PT_SURFACE + 2u].rgb;
                // A one-sided panel lights only what its normals face.
                if (pt_surfaces[et.w * PT_SURFACE + 3u].x != 0.0) {
                    let front = pt_normal_world(picked.x, pt_normals[et.x].xyz + pt_normals[et.y].xyz + pt_normals[et.z].xyz);
                    if (dot(front, -l) <= 0.0) {
                        le = vec3<f32>(0.0);
                    }
                }
                if (any(picked != vec2<u32>(hit.instance, hit.triangle))
                    && dot(l, geometric) > 0.0
                    && cos_l > 1e-6
                    && pt_luminance(le) > 0.0) {
                    let p_prop = pt_emitter_pdf(le, dist2, cos_l);
                    let p_hat = pt_luminance(le) * (max(dot(n, l), 0.0) + 0.05 * max(dot(geometric, l), 0.0));
                    let w_c = select(0.0, p_hat / p_prop, p_prop > 0.0);
                    w_sum += w_c;
                    if (w_c > 0.0 && (ris_m == 1u || u_res * w_sum <= w_c)) {
                        win_picked = picked;
                        win_l = l;
                        win_dist2 = dist2;
                        win_cos_l = cos_l;
                        win_le = le;
                        win_p_hat = p_hat;
                    }
                }
            }
            if (w_sum > 0.0 && win_p_hat > 0.0) {
                let dist = sqrt(win_dist2);
                let visible = pt_trace(start, win_l, dist * 0.999, true, win_picked).t < 0.0;
                if (visible) {
                    let inv_pdf = (w_sum / f32(ris_m)) / win_p_hat;
                    let pdf_mis = pt_emitter_pdf(win_le, win_dist2, win_cos_l);
                    let e = win_le * inv_pdf * pt_transmittance(start, win_l, dist);
                    let weight = pt_power(pdf_mis, pt_bsdf_pdf(s, n, v, win_l));
                    let nol_g = max(dot(n, win_l), 0.0);
                    if (nol_g > 0.0) {
                        let ev = brdf_evaluate(s, n, v, win_l);
                        let sc = throughput * e * (nol_g * weight);
                        let dc = sc * ev.diffuse;
                        let sp = sc * ev.specular;
                        radiance += dc + sp;
                        if (first_lobe == 0u) {
                            diffuse_aov += dc;
                            specular_aov += sp;
                        } else if (first_lobe == 1u) {
                            diffuse_aov += dc + sp;
                        } else {
                            specular_aov += dc + sp;
                        }
                    }
                }
            }
        }

        // The flame, aimed at as a light of its own: without it a floor by a
        // fire found the glow only when a bounce happened to go into it.
        if (pt_volumes.info.y > 0u) {
            let flame = pt_flame_light(p);
            if (pt_luminance(flame.e) > 0.0 && dot(flame.l, geometric) > 0.0) {
                if (pt_trace(start, flame.l, flame.reach * 0.999, true, PT_NOWHERE).t < 0.0) {
                    let through = pt_transmittance(start, flame.l, flame.reach);
                    let nol_f = max(dot(n, flame.l), 0.0);
                    if (nol_f > 0.0) {
                        let ev = brdf_evaluate(s, n, v, flame.l);
                        let sc = throughput * flame.e * (through * nol_f);
                        let dc = sc * ev.diffuse;
                        let sp = sc * ev.specular;
                        radiance += dc + sp;
                        if (first_lobe == 0u) {
                            diffuse_aov += dc;
                            specular_aov += sp;
                        } else if (first_lobe == 1u) {
                            diffuse_aov += dc + sp;
                        } else {
                            specular_aov += dc + sp;
                        }
                    }
                }
            }
        }

        // 4-candidate BRDF-aware Lamp RIS + Temporal ReSTIR-DI + MNEE Refractive Caustics.
        if (pt.light_count > 0u) {
            let at = p - pt.eye.xyz;
            let lamp_share = pt_lamp_share();
            let ris_k = min(pt.light_count, 4u);
            var win_k = 0u;
            var win_p = 1.0;
            var win_p_hat = 0.0;
            var r_w_sum = 0.0;
            var r_m = 0u;
            for (var ci = 0u; ci < ris_k; ci = ci + 1u) {
                let cand = pt_pick_lamp(at, geometric, pt_random());
                let u_pick = pt_random();
                let cl = lights[cand.k];
                r_m += 1u;
                if ((cl.flags & FLAG_GEOMETRY) != 0u) {
                    continue;
                }
                let cl_dir = direction_to(cl, at);
                if (dot(cl_dir, geometric) <= 0.0) {
                    continue;
                }
                let cl_e = illuminance_at(cl, at);
                let p_hat = pt_luminance(brdf_shade(
                    s, n, v, cl_dir, cl_e, lights_diffuse(cl), lights_specular(cl),
                ));
                let w_c = select(0.0, p_hat / max(cand.p, 1e-8), p_hat > 0.0);
                r_w_sum += w_c;
                if (w_c > 0.0 && (ris_k == 1u || u_pick * r_w_sum <= w_c)) {
                    win_k = cand.k;
                    win_p = cand.p;
                    win_p_hat = p_hat;
                }
            }
            // Temporal ReSTIR-DI reuse on primary bounce when camera moves or settles.
            if (bounce == 1u && pt.light_count > 1u && pt.reproject.x != 0u) {
                let qi = pt_reproject_pixel(first_at, first_normal);
                if (qi >= 0) {
                    let prev_base = pt.size.x * pt.size.y * 2u + u32(qi) * PT_AUX_STRIDE;
                    let packed = bitcast<u32>(pt_prev[prev_base + 4u].w);
                    let pk = packed & 0xffffu;
                    let pm = min((packed >> 16u) & 0xffffu, 20u);
                    let pw = pt_prev[prev_base + 5u].w;
                    if (pm > 0u && pw > 0.0 && pk < pt.light_count) {
                        let pl = lights[pk];
                        if ((pl.flags & FLAG_GEOMETRY) == 0u) {
                            let pl_dir = direction_to(pl, at);
                            if (dot(pl_dir, geometric) > 0.0) {
                                let pl_e = illuminance_at(pl, at);
                                let p_hat_prev = pt_luminance(brdf_shade(
                                    s, n, v, pl_dir, pl_e, lights_diffuse(pl), lights_specular(pl),
                                ));
                                let w_prev = p_hat_prev * pw * f32(pm);
                                r_w_sum += w_prev;
                                r_m += pm;
                                if (w_prev > 0.0 && pt_random() * r_w_sum <= w_prev) {
                                    win_k = pk;
                                    win_p = pt_lamp_pick_prob(pk, at, geometric);
                                    win_p_hat = p_hat_prev;
                                }
                            }
                        }
                    }
                }
            }
            let r_final_w = select(
                0.0,
                r_w_sum / max(f32(r_m) * win_p_hat, 1e-8),
                r_w_sum > 0.0 && win_p_hat > 0.0 && r_m > 0u,
            );
            if (bounce == 1u && r_final_w > 0.0) {
                res_lamp = win_k;
                res_m = min(r_m, 20u);
                res_w = r_final_w;
            }
            let light = lights[win_k];
            let as_geometry = (light.flags & FLAG_GEOMETRY) != 0u;
            let to_light = direction_to(light, at);
            let inv_lamp_pdf = select(r_final_w / lamp_share, 1.0 / (win_p * lamp_share), ris_k == 1u && r_m <= 1u);
            let e = illuminance_at(light, at) * inv_lamp_pdf;
            if (!as_geometry && dot(to_light, geometric) > 0.0 && pt_luminance(e) > 0.0) {
                var aim = to_light;
                var reach = 1e30;
                var sun_mis = 1.0;
                let around = pt_orthonormal(to_light);
                let is_parallel = light.falloff == FALLOFF_PARALLEL;
                var light_world = pt.eye.xyz + light.position.xyz;
                if (is_parallel) {
                    let spread = light.direction.w;
                    if (spread > 0.0) {
                        let cos_s = cos(spread);
                        let cos_t = 1.0 - pt_random() * (1.0 - cos_s);
                        let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
                        let a = 6.2831853 * pt_random();
                        aim = around * vec3<f32>(sin_t * cos(a), sin_t * sin(a), cos_t);
                        if (spread > 1e-4) {
                            let omega = max(2.0 * PI * (1.0 - cos_s), 1e-7);
                            let p_sun = win_p * lamp_share / omega;
                            sun_mis = pt_power(p_sun, pt_bsdf_pdf(s, n, v, aim));
                        }
                    }
                } else {
                    let r = sqrt(pt_random()) * light.position.w;
                    let a = 6.2831853 * pt_random();
                    let point = light.position.xyz + around * vec3<f32>(r * cos(a), r * sin(a), 0.0);
                    light_world = pt.eye.xyz + point;
                    let offset = point - at;
                    reach = length(offset) * 0.999;
                    aim = offset / max(length(offset), 1e-6);
                }
                let shade_dir = select(to_light, aim, dot(aim, geometric) > 0.0);
                let lit = !casts_shadow(light) || pt_trace(start, aim, reach, true, PT_NOWHERE).t < 0.0;
                let nol_l = max(dot(n, shade_dir), 0.0);
                if (nol_l > 0.0) {
                    var vis = vec3<f32>(0.0);
                    if (lit) {
                        let through = select(1.0, pt_transmittance(start, aim, reach), casts_shadow(light));
                        vis = vec3<f32>(through * sun_mis);
                    } else if (bounce <= 2u && s.roughness >= 0.15) {
                        // Shadow ray blocked: try MNEE refractive caustic solver through glass occluders.
                        vis = pt_mnee_caustic(start, aim, reach, light_world, is_parallel, hero_ch) * sun_mis;
                    }
                    if (pt_luminance(vis) > 0.0) {
                        let ev = brdf_evaluate(s, n, v, shade_dir);
                        let sc = throughput * e * vis * nol_l;
                        let dc = select(vec3<f32>(0.0), sc * ev.diffuse, lights_diffuse(light));
                        let sp = select(vec3<f32>(0.0), sc * ev.specular, lights_specular(light));
                        radiance += dc + sp;
                        if (first_lobe == 0u) {
                            diffuse_aov += dc;
                            specular_aov += sp;
                        } else if (first_lobe == 1u) {
                            diffuse_aov += dc + sp;
                        } else {
                            specular_aov += dc + sp;
                        }
                    }
                }
            }
        }

        // The next direction: from one of the lobes — the varnish, the
        // specular, the diffuse — chosen by how much each reflects; and
        // weighted by the whole BRDF over the whole mixture's chance of
        // going there. The same BRDF the lamps are shaded with, so the light
        // that comes by bounces is coupled, compensated and layered exactly
        // as the light that comes straight is.
        let lobes = pt_lobes(s, n, v);
        let frame = pt_orthonormal(n);
        var next = vec3<f32>(0.0);
        let lobe = pt_random();
        let chose_spec = lobe < lobes.x + lobes.y;
        if (chose_spec) {
            // Bounded VNDF GGX: a visible half vector from the distribution —
            // the varnish's or the surface's — and the mirror of the view.
            let st = stretch(s, n, surface_alpha(s));
            if (lobe < lobes.x) {
                next = reflect(-v, pt_ggx_half(frame, v, pt_coat_alpha(s)));
            } else if (st.on) {
                next = reflect(-v, pt_ggx_half_stretched(st, n, v));
            } else {
                next = reflect(-v, pt_ggx_half(frame, v, surface_alpha(s)));
            }
        } else {
            let r1 = pt_random();
            let r2 = pt_random();
            let r = sqrt(r1);
            let phi = 6.2831853 * r2;
            next = frame * vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(1.0 - r1, 0.0)));
        }
        if (first_lobe == 0u) {
            first_lobe = select(1u, 2u, chose_spec);
        }
        next = normalize(next);
        let nol = dot(n, next);
        if (nol <= 0.0 || dot(next, geometric) <= 0.0) {
            break;
        }
        let pdf = pt_bsdf_pdf(s, n, v, next);
        if (!(pdf > 0.0)) {
            break;
        }
        let f = brdf_evaluate(s, n, v, next);
        throughput *= (f.diffuse + f.specular) * nol / pdf;
        last_pdf = pdf;
        prev_hit_at = p - pt.eye.xyz;
        prev_hit_geo = geometric;
        // Paths that carry little are ended, the survivors made heavier so the
        // sum stays right.
        if (bounce >= 3u) {
            let keep = clamp(max(max(throughput.r, throughput.g), throughput.b), 0.05, 0.95);
            if (pt_random() > keep) {
                break;
            }
            throughput /= keep;
        }
        origin = start;
        dir = normalize(next);
    }

    // A rare path that found a small bright light through a mirror would
    // stand out as a single white pixel for hundreds of samples. Capped, at
    // a level only such paths reach.
    let l = pt_luminance(radiance);
    let cap = 1e5;
    if (l > cap) {
        let s_cap = cap / l;
        radiance *= s_cap;
        diffuse_aov *= s_cap;
        specular_aov *= s_cap;
        emission_aov *= s_cap;
    }
    // Fireflies: the light that came by bounces, held to a multiple of what
    // this pixel averages so far. A rare path into a small bright light is
    // real light, but one sample of it is hundreds of times the mean and
    // stands as a white speck for hundreds of samples more; held here it
    // adds its share without the speck. Not before eight samples, when the
    // mean is not yet a measure, and never the direct light.
    if (direct.x < 0.0) {
        direct = radiance;
    }
    let came_by_bounces = max(radiance - direct, vec3<f32>(0.0));
    if (before.w >= 8.0) {
        let most = 16.0 * max(pt_luminance(before.rgb) / before.w, 1e-6);
        let li = pt_luminance(came_by_bounces);
        if (li > most) {
            let clamped = direct + came_by_bounces * (most / li);
            let ratio = clamp(pt_luminance(clamped) / max(pt_luminance(radiance), 1e-6), 0.0, 1.0);
            radiance = clamped;
            diffuse_aov *= ratio;
            specular_aov *= ratio;
            emission_aov *= ratio;
        }
    }
    let rl = pt_luminance(radiance);
    let sample = vec4<f32>(radiance, 1.0);
    let stats = vec4<f32>(first_albedo, rl * rl);
    // The first hit, for the next view to find this pixel by, and primary-hit
    // coverage alpha + accumulated shading normal + Multi-AOVs + ReSTIR reservoir
    // into `pt_aux` (stride `PT_AUX_STRIDE = 6u`).
    let hit_alpha = select(select(0.0, 1.0, met_surface), coverage_alpha, coverage_alpha >= 0.0);
    let abase = pixel * PT_AUX_STRIDE;
    let res_packed = bitcast<f32>((res_lamp & 0xffffu) | ((res_m & 0xffffu) << 16u));
    if (pt.sample <= 1u) {
        pt_aux[abase] = first_at;
        pt_aux[abase + 1u] = vec4<f32>(first_normal, hit_alpha);
        pt_aux[abase + 2u] = pt_carried(first_at, first_normal);
        pt_aux[abase + 3u] = vec4<f32>(diffuse_aov, f32(first_mat_id));
        pt_aux[abase + 4u] = vec4<f32>(specular_aov, res_packed);
        pt_aux[abase + 5u] = vec4<f32>(emission_aov, res_w);
        pt_sum[pixel * 2u] = sample;
        pt_sum[pixel * 2u + 1u] = stats;
    } else {
        let prev_aux1 = pt_aux[abase + 1u];
        let prev_diff = pt_aux[abase + 3u];
        let prev_spec = pt_aux[abase + 4u];
        let prev_emit = pt_aux[abase + 5u];
        if (first_at.w > 0.5) {
            pt_aux[abase] = first_at;
        }
        let mat_out = select(prev_diff.w, f32(first_mat_id), first_mat_id > 0u);
        pt_aux[abase + 1u] = vec4<f32>(prev_aux1.xyz + first_normal, prev_aux1.w + hit_alpha);
        pt_aux[abase + 3u] = vec4<f32>(prev_diff.rgb + diffuse_aov, mat_out);
        pt_aux[abase + 4u] = vec4<f32>(prev_spec.rgb + specular_aov, res_packed);
        pt_aux[abase + 5u] = vec4<f32>(prev_emit.rgb + emission_aov, res_w);
        pt_sum[pixel * 2u] = before + sample;
        pt_sum[pixel * 2u + 1u] = before_stats + stats;
    }
}
