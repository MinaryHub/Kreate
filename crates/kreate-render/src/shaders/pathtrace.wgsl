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
    // focus, in metres. z: the light that is shown as white.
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
    // Which of the lights are suns — light from one direction — the first
    // four; `PT_NONE` for none. They are aimed at apart from the lamps.
    suns: vec4<u32>,
    // x: the first row traced, `pt_main` counting from there. y: how many
    // channels the mixer keeps for each pixel, behind all the rest of
    // `pt_aux`; none where nobody asked.
    turn: vec4<u32>,
};

@group(0) @binding(0) var<uniform> pt: PtParams;
// Each vertex where its mesh keeps it, in its own space, and its normal
// there: `pt_world` and `pt_normal_world` carry them out through a placing.
// Only a mesh its placing flattens is kept in the world.
@group(0) @binding(1) var<storage, read> pt_positions: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> pt_normals: array<vec4<f32>>;
// a, b, c, and the material.
@group(0) @binding(3) var<storage, read> pt_triangles: array<vec4<u32>>;
// Five per surface: base colour and metallic; roughness, where the base colour
// image is, where the metallic-roughness image is (-1 for none) and the
// transmission; emission and index of refraction, below zero for a thin
// sheet; what it does as an area light's panel (`PT_LAMP`, zero when it is
// none), kind of material (one past it, zero for none), alpha clip, shadow
// catcher; dispersion strength — or of a panel how narrow it shines, see
// `pt_lamp_beam` — and Abbe number — or of a panel which of the lights it is,
// from one on —, where the material's constants begin, and whether its code
// may cut parts of it away.
const PT_SURFACE: u32 = 5u;
const PT_AUX_STRIDE: u32 = 6u;
// Glass rougher than this scatters what goes through it, and light through it
// is not where it would be without it.
const PT_FROSTED: f32 = 0.1;
// How much a shiny surface is softened, as the highlight's width, where a
// path meets it that something matt has spread already. The sun a chrome leg
// throws on a wall is a bright spot few paths find, and each that does is a
// white speck: a little wider it is found by many, and the wall is lit by as
// much. What the camera sees, straight or in a mirror, is never softened, nor
// is glass, which would let less light into a room. Blender's Cycles does the
// same, by more: its Filter Glossy.
const PT_SOFTEN: f32 = 0.3;
// After a bounce a picture is read over this share of the way between where
// the path went and where it might as well have gone, instead of over a pixel.
// Nothing seen by its reflection on something matt shows its texels, and read
// one by one, all over a picture of 4096 squared, they are never in the cache:
// a room of such pictures took six times as long. Every renderer that can
// afford large pictures does it; Arnold calls it the diffuse texture blur.
const PT_BLUR: f32 = 0.1;
// And what a material cuts away by its own code over this share of a pixel.
// The alpha of a leaf and of the gap beside it, read as one, is under the
// threshold: a far tree would lose its twigs, and then its leaves.
const PT_CUT: f32 = 0.25;
// How wide a path has been spread, in radians, when the bumps of what it meets
// are left out. Each is its pattern worked out three times over, and the light
// that comes back off a wall is that of a level one.
const PT_LEVEL: f32 = 0.05;
@group(0) @binding(6) var<storage, read> pt_surfaces: array<vec4<f32>>;
// Two per pixel: the radiance's sum and how many samples; the first
// surface's colour summed and the radiance's luminance squared summed. The
// first is the picture; the second is what the denoiser guides by and what
// it and the adaptive sampling read the noise from.
@group(0) @binding(7) var<storage, read_write> pt_sum: array<vec4<f32>>;
@group(0) @binding(8) var<storage, read> pt_uvs: array<vec2<f32>>;
// How the images are read. `pt_image`, `pt_colour_image` and `pt_data_image`,
// and the images themselves, are appended: each by its number
// (`pathtrace_numbered.wgsl`), or as a layer of one of two textures
// (`pathtrace_layers.wgsl`) where a device cannot.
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
// Where the constants of the material about to be run begin: many materials
// are one function, told apart by this. Set before `pt_material` is called.
var<private> pt_values_at: u32;
// The vertices kept in the world, as they are in their object's own space: two
// to a vertex, the position, then the normal. A procedural texture is read
// there, so that it sits on the object here as it does in the viewport.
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
    // Which of the scene's meshes it is, from one on; and what it is, in the
    // bits below.
    mesh: u32,
    marks: u32,
};
// Kept in the world, its own space in `pt_local`.
const PT_FLATTENED: u32 = 1u;
// A thing, which every ray meets, or the panel of an area light, which only a
// path does: it is where light comes from and not an object, and the light of
// the sun or of another lamp goes through it. One in a window would keep the
// day out of the room.
const PT_THING: u32 = 2u;
const PT_PANEL: u32 = 4u;
@group(0) @binding(19) var<storage, read> pt_instances: array<PtInstance>;

// Which class of object a placing is, for the lamps that light some of them
// only: see `lights::PlacedLight::lit`. In the marks, over the bits above.
fn pt_class(inst: u32) -> u32 {
    return (pt_instances[inst].marks >> 8u) & 31u;
}

// Which classes are in the way of the light now asked after: all, but for a
// lamp in whose light some throw no shadow.
const PT_EVERY_CLASS: u32 = 0xffffffffu;
var<private> pt_blockers: u32 = PT_EVERY_CLASS;

// Whether light `k` is found by aiming alone: through what throws no shadow in
// it no path gets to it, so what comes upon it by a bounce is not counted.
fn pt_aimed_alone(k: u32) -> bool {
    return (lights[k].flags & FLAG_SHADOW) == 0u || (PT_LINKS && !shadowed_by_all(k));
}

// --- the mixer ------------------------------------------------------------------
//
// What each lamp adds to the picture, kept apart, so that a finished one can
// have a lamp turned down, off or another colour without being traced again:
// light is a sum, and so is the picture. The first channel is what is round
// the scene, the second what glows in it, and the lamps' come after those.

const PT_CHANNELS: u32 = 8u;
const PT_CHANNEL_WORLD: u32 = 0u;
const PT_CHANNEL_GLOW: u32 = 1u;
var<private> pt_mix: array<vec3<f32>, 8>;

fn pt_mixes(channel: u32, light: vec3<f32>) {
    if (PT_MIXER) {
        let c = min(channel, PT_CHANNELS - 1u);
        pt_mix[c] = pt_mix[c] + light;
    }
}

// The channel light `k` goes to.
fn pt_channel(k: u32) -> u32 {
    return lights[k].links.w + 2u;
}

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
// Burley's "Practical Hash-based Owen Scrambling" (JCGT 2020), by twos: each
// draw is Sobol's first two dimensions, taken in an order shuffled and with
// values scrambled by a hash of the pixel and the draw. So a draw of two is
// stratified over both and over each, and no two draws know of each other. A
// draw is uniform whatever it is used for, so a path that branches and takes
// more or fewer stays unbiased; draws are laid out per bounce
// (`pt_dimensions`) so that the same use lands on the same draw from sample
// to sample, which is where the gain is.
//
// And without a table. Sobol's first dimension is the index with its bits
// reversed, its second the index times Pascal's triangle modulo two — which
// is five shifts and exclusive ors (Ahmed, "An Implementation Algorithm of 2D
// Sobol Sequence Fast, Elegant, and Compact", EGSR 2024). A table of direction
// numbers, looked up by a computed index, lives in each thread's own memory,
// the slowest there is: walking one a bit at a time, twice a number, was four
// fifths of what a sample took.

// Which sample of this pixel this is, its bits reversed; the pixel's
// scramble; and the next draw.
var<private> pt_index: u32;
var<private> pt_seed: u32;
var<private> pt_draw: u32;

// Laine and Karras's hash, which permutes a value's bits the way a nested
// uniform scramble does when the bits are reversed around it.
fn pt_permute(x0: u32, seed: u32) -> u32 {
    var x = x0 + seed;
    x ^= x * 0x6c50b47cu;
    x ^= x * 0xb82f1e52u;
    x ^= x * 0xc7afe638u;
    x ^= x * 0x8d22f6e6u;
    return x;
}

// Sobol's second dimension of index `i`, its bits reversed.
fn pt_pascal(i: u32) -> u32 {
    var x = i;
    x ^= (x & 0xffff0000u) >> 16u;
    x ^= (x & 0xff00ff00u) >> 8u;
    x ^= (x & 0xf0f0f0f0u) >> 4u;
    x ^= (x & 0xccccccccu) >> 2u;
    x ^= (x & 0xaaaaaaaau) >> 1u;
    return x;
}

// Bits as a number from zero up to one: 24 of them, so that it stays below
// one in `f32`.
fn pt_unit(bits: u32) -> f32 {
    return f32(bits >> 8u) / 16777216.0;
}

// Starts this bounce's draws: the same uses take the same ones on every
// sample. `step` counts the loop's turns, bounces and glass alike. Never
// back: a turn that drew more than its 32 (a march through smoke) must not
// hand the next turn numbers it has already used.
fn pt_dimensions(step: u32) {
    pt_draw = max(pt_draw, 8u + step * 32u);
}

fn pt_random() -> f32 {
    let seed = pt_hash(pt_seed ^ (pt_draw * 0x9e3779b9u));
    pt_draw = pt_draw + 1u;
    let i = reverseBits(pt_permute(pt_index, seed));
    return pt_unit(reverseBits(pt_permute(i, seed * 0x2c1b3c6du + 0x297a2d39u)));
}

// Two numbers, stratified together: what a point on a disc or a direction is
// made from.
fn pt_random2() -> vec2<f32> {
    let seed = pt_hash(pt_seed ^ (pt_draw * 0x9e3779b9u));
    pt_draw = pt_draw + 1u;
    let i = reverseBits(pt_permute(pt_index, seed));
    return vec2<f32>(
        pt_unit(reverseBits(pt_permute(i, seed * 0x2c1b3c6du + 0x297a2d39u))),
        pt_unit(reverseBits(pt_permute(pt_pascal(i), seed * 0x5851f42du + 0x14057b7eu))),
    );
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

// What an area light's panel does, in bits: it is one, and the camera sees it.
// Beside these it has the lamps' own `FLAG_SHADOW`, `FLAG_DIFFUSE` and
// `FLAG_SPECULAR`.
const PT_LAMP: u32 = 64u;
const PT_LAMP_SEEN: u32 = 32u;

// What the glass in a shadow ray's way makes of its light: how much of each
// colour it lets by; and the way its faces point, summed — nothing where the
// way out undoes the bend of the way in, as through a pane, so that light
// goes on as it came. Then the last face let by, should a device tell of it
// again.
var<private> pt_veil: vec3<f32>;
var<private> pt_bend: vec3<f32>;
var<private> pt_veiled: vec2<u32>;

// Whether a ray going `dir` stops where it reaches triangle `index` of the
// placing `inst`, at `(u, v)`.
fn pt_admit(inst: u32, index: u32, u: f32, v: f32, dir: vec3<f32>, any: bool) -> bool {
    if (PT_LINKS && any && (pt_blockers & (1u << pt_class(inst))) == 0u) {
        return false;
    }
    let tri = pt_triangles[index];
    // A shadow ray goes on through glass, straight, and is the dimmer for it:
    // by what the glass does not let through, what each face turns back, and
    // the glass's colour, taken on the way in as the path takes it.
    if (PT_GLASS && any) {
        let m = tri.w * PT_SURFACE;
        let passes = pt_surfaces[m + 1u].w;
        if (passes > 0.0) {
            if (pt_veiled.x == inst && pt_veiled.y == index) {
                return false;
            }
            let n = pt_normal_world(
                inst,
                pt_normals[tri.x].xyz * (1.0 - u - v) + pt_normals[tri.y].xyz * u + pt_normals[tri.z].xyz * v,
            );
            let facing = dot(n, dir);
            let ior = pt_surfaces[m + 2u].w;
            var veil = vec3<f32>(passes * (1.0 - pt_fresnel_dielectric(abs(facing), 1.0 / abs(ior))));
            if (facing < 0.0) {
                veil *= pt_surfaces[m].rgb;
            }
            pt_veil *= veil;
            if (max(max(pt_veil.r, pt_veil.g), pt_veil.b) > 1e-3) {
                pt_veiled = vec2<u32>(inst, index);
                // A thin sheet bends nothing; a rough one scatters.
                if (pt_surfaces[m + 1u].x > PT_FROSTED) {
                    pt_bend = vec3<f32>(1e3);
                } else if (ior > 0.0) {
                    pt_bend += n;
                }
                return false;
            }
        }
    }
    // A cut-out: where its picture is clear there is nothing to hit — for
    // the camera's rays and the shadows' alike, so a leaf casts a leaf's
    // shadow and not its card's.
    let cut = pt_surfaces[tri.w * PT_SURFACE + 3u].z;
    let picture = pt_surfaces[tri.w * PT_SURFACE + 1u].y;
    if (cut > 0.0 && picture >= 0.0) {
        let w = 1.0 - u - v;
        let at = fract(pt_uvs[tri.x] * w + pt_uvs[tri.y] * u + pt_uvs[tri.z] * v);
        let alpha = pt_colour_image(picture, vec2<f32>(at.x, 1.0 - at.y)).a;
        if (alpha < cut) {
            return false;
        }
    }
    return true;
}

// `pt_trace`, the nearest hit or `t` < 0 (`any` stops at the first: a
// shadow ray) of what `meets` says, `PT_THING` or that and `PT_PANEL`, is
// appended: walked through the scene's own trees (`pathtrace_bvh.wgsl`), or
// asked of the device's ray tracing (`pathtrace_rq.wgsl`) where it has some.

// How much of the light from `reach` away along `dir` gets here, of each
// colour: nothing past a solid thing, and what the glass in between leaves.
//
// Through glass that turns light, a lamp or a sun still shines straight: the
// light it would gather elsewhere is found by no other way, and a black
// shadow under a vase is the worse of the two errors. What a path can also
// bounce into — the sky, a glowing panel — it finds through that glass as the
// glass truly bends it, so `straight` is asked for: only where the glass
// leaves the light its way is it counted here, and then not by the path.
fn pt_shines(origin: vec3<f32>, dir: vec3<f32>, reach: f32, skip: vec2<u32>, straight: bool) -> vec3<f32> {
    pt_veil = vec3<f32>(1.0);
    pt_bend = vec3<f32>(0.0);
    pt_veiled = PT_NOWHERE;
    if (pt_trace(origin, dir, reach, true, PT_THING, skip).t >= 0.0) {
        return vec3<f32>(0.0);
    }
    if (PT_GLASS && straight && dot(pt_bend, pt_bend) > 4e-4) {
        return vec3<f32>(0.0);
    }
    return pt_veil;
}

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

// `1 - cos(a)`, for an `a` of up to a quarter turn. A sun's half a degree
// leaves a cosine short of one by a hundred thousandth, which is less than what
// a device's own `cos` may be off by: on Intel's graphics a sun had no width,
// and its shadows no soft edge.
fn pt_versine(a: f32) -> f32 {
    let x = a * a;
    return 0.5 * x * (1.0 - x / 12.0 * (1.0 - x / 30.0 * (1.0 - x / 56.0 * (1.0 - x / 90.0))));
}

// A direction to a point of a sun's disc, about its middle, which is `z`.
fn pt_on_sun(versine: f32, u: vec2<f32>) -> vec3<f32> {
    let short = u.x * versine;
    let sin_t = sqrt(max(short * (2.0 - short), 0.0));
    let a = 6.2831853 * u.y;
    return vec3<f32>(sin_t * cos(a), sin_t * sin(a), 1.0 - short);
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
    let u_cell = pt_random2();
    let ur = u_cell.x;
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
    let uc = u_cell.y;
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
    let inside = pt_random2();
    let u = (f32(column) + inside.x) / f32(columns);
    let v = (f32(row) + inside.y) / f32(rows);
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
    return pt_luminance(le) / pt.emitter_total * dist2 / cos_l;
}

// How much of its glow a panel of narrowness `k` sends off its face at an
// angle whose cosine is `c`: all of it at zero, and with more as much as gets
// past the slats of the grid before a softbox. Cycles has the same.
fn pt_lamp_beam(k: f32, c: f32) -> f32 {
    return max(1.0 - k * sqrt(max(1.0 - c * c, 0.0)) / max(c, 1e-6), 0.0);
}

// How much of its glow a panel gives a path that comes upon its face, of each
// colour. One the camera looks at (`sight`) is seen or not. One that throws no
// shadow is aimed at through whatever is in the way, as no path gets there: a
// path from a surface that aimed (`aimed`) has all of its light already. And
// one left out of what surfaces scatter, or of what they mirror, gives the
// rest: `diffuse` is how much of what the last one sent on this way was
// scattered.
fn pt_lamp_gives(lamp: u32, sight: bool, aimed: bool, diffuse: vec3<f32>) -> vec3<f32> {
    if (sight) {
        return vec3<f32>(select(0.0, 1.0, (lamp & PT_LAMP_SEEN) != 0u));
    }
    if (aimed && (lamp & FLAG_SHADOW) == 0u) {
        return vec3<f32>(0.0);
    }
    return select(vec3<f32>(0.0), diffuse, (lamp & FLAG_DIFFUSE) != 0u)
        + select(vec3<f32>(0.0), 1.0 - diffuse, (lamp & FLAG_SPECULAR) != 0u);
}

// The picture on the panel of light `k`, where it is at `at` in the world: one
// for a panel without.
fn pt_panel_shows(k: u32, at: vec3<f32>) -> vec3<f32> {
    if (lights[k].links.z == 0u) {
        return vec3<f32>(1.0);
    }
    return panel_shows(k, at - pt.eye.xyz - lights[k].position.xyz, 0.0);
}

struct PtGlowAim {
    l: vec3<f32>,
    reach: f32,
    // The light arriving over the chance of having picked it: zero for none.
    e: vec3<f32>,
    // That chance per solid angle, as a bounce that finds the same triangle
    // works it out: `pt_emitter_pdf`. Zero for a light no bounce counts.
    chance: f32,
    // The triangle, to let a ray to it by; a panel is in no ray's way.
    picked: vec2<u32>,
    // What the light is let do, as a lamp's flags say.
    flags: u32,
    // Which of the lights it is the panel of, from one on; zero for none.
    lamp: u32,
};

// A point on a glowing triangle, picked for a surface at `p`: two looked at
// and one kept, by how much light each would give with nothing in the way.
fn pt_aim_at_glow(p: vec3<f32>, n: vec3<f32>, geometric: vec3<f32>, own: vec2<u32>) -> PtGlowAim {
    var out: PtGlowAim;
    out.l = vec3<f32>(0.0);
    out.reach = 0.0;
    out.e = vec3<f32>(0.0);
    out.chance = 0.0;
    out.picked = PT_NOWHERE;
    out.flags = 0u;
    out.lamp = 0u;
    let looked = select(1u, 2u, pt.emitter_count > 1u);
    var total = 0.0;
    var held = 0.0;
    for (var c = 0u; c < looked; c = c + 1u) {
        let which = pt_random2();
        let entry = pt_emitters[pt_pick_emitter(which.x)];
        let picked = vec2<u32>(bitcast<u32>(entry.z), bitcast<u32>(entry.x));
        let et = pt_triangles[picked.y];
        let ea = pt_world(picked.x, et.x);
        let eb = pt_world(picked.x, et.y);
        let ec = pt_world(picked.x, et.z);
        let r12 = pt_random2();
        let r1 = sqrt(r12.x);
        let r2 = r12.y;
        let to = ea * (1.0 - r1) + eb * (r1 * (1.0 - r2)) + ec * (r1 * r2) - p;
        let dist2 = dot(to, to);
        let l = to * inverseSqrt(max(dist2, 1e-12));
        let cos_l = abs(dot(normalize(cross(eb - ea, ec - ea)), l));
        var le = pt_surfaces[et.w * PT_SURFACE + 2u].rgb;
        let lamp = u32(pt_surfaces[et.w * PT_SURFACE + 3u].x);
        let which_lamp = select(0u, u32(pt_surfaces[et.w * PT_SURFACE + 4u].y), lamp != 0u);
        // A panel lights only what its normals face, and what it is told to.
        if (lamp != 0u) {
            let front = pt_normal_world(picked.x, pt_normals[et.x].xyz + pt_normals[et.y].xyz + pt_normals[et.z].xyz);
            if (dot(front, -l) <= 0.0 || (PT_LINKS && which_lamp != 0u && !lights_this(which_lamp - 1u))) {
                le = vec3<f32>(0.0);
            }
        }
        if (all(picked == own) || dot(l, geometric) <= 0.0 || cos_l <= 1e-6) {
            continue;
        }
        let chance = pt_emitter_pdf(le, dist2, cos_l);
        if (!(chance > 0.0)) {
            continue;
        }
        if (lamp != 0u) {
            le *= pt_lamp_beam(pt_surfaces[et.w * PT_SURFACE + 4u].x, cos_l);
            if (PT_PICTURES && which_lamp != 0u) {
                le *= pt_panel_shows(which_lamp - 1u, p + to);
            }
        }
        let gives = pt_luminance(le) * (max(dot(n, l), 0.0) + 0.05 * max(dot(geometric, l), 0.0));
        let w = gives / chance;
        total += w;
        if (w > 0.0 && which.y * total < w) {
            held = gives;
            out.l = l;
            out.reach = sqrt(dist2);
            out.e = le;
            out.lamp = which_lamp;
            let alone = lamp != 0u && ((lamp & FLAG_SHADOW) == 0u
                || (PT_LINKS && which_lamp != 0u && pt_aimed_alone(which_lamp - 1u)));
            out.chance = select(chance, 0.0, alone);
            out.picked = select(picked, PT_NOWHERE, (pt_instances[picked.x].marks & PT_PANEL) != 0u);
            out.flags = select(lamp, FLAG_SHADOW | FLAG_DIFFUSE | FLAG_SPECULAR, lamp == 0u);
        }
    }
    if (held > 0.0) {
        out.e *= total / f32(looked) / held;
    }
    return out;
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
    let u12 = pt_random2();
    let u1 = u12.x;
    let u2 = u12.y;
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
    let r12 = pt_random2();
    let r1 = r12.x;
    let r = sqrt(r1);
    let phi = 6.2831853 * r12.y;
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
            let met = pt_trace(step_origin, d, remaining, false, PT_THING, step_skip);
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

// Light `k` of the scene, whose light goes on for ever. The distance it is said
// to end at (`lights::PlacedLight::range`) is for the rasterised view, which
// adds up every lamp at every pixel. Here one is chosen, and the lamps of a
// room are not cut short for the sun outside it being so much brighter.
fn pt_light(k: u32) -> Light {
    var light = light_at(k);
    light.amount.w = 0.0;
    return light;
}

// --- choosing a lamp ---------------------------------------------------------
//
// One shadow ray goes to one lamp, so which one is most of the noise. Each is
// chosen in proportion to what it would add here with nothing in the way: how
// much light arrives, how the surface faces it, and roughly how much of that
// goes on toward the eye — the diffuse colour, and a highlight as wide as the
// surface and the lamp together make it. In one pass over the lamps, each
// taking the place of the one held by its share of the sum so far, so every
// lamp is looked at once and the BRDF is asked about one.
//
// The suns are not among them. A sun is a hundred times a lamp, and indoors a
// wall is nearly always in the way of it: chosen from one hat, the lamps that
// do light a room got one sample in a hundred. So a sun has a ray of its own.
//
// A scene of more lamps than are worth looking at one by one is looked at in
// even strides from a random start: every lamp comes up as often, and the
// choice is made among those that did.

const PT_LAMPS_WEIGHED: u32 = 64u;

struct PtLampChoice {
    // `PT_NONE` when nothing lights the point.
    k: u32,
    // The chance it was chosen.
    p: f32,
};

fn pt_lamp_weight(k: u32, at: vec3<f32>, q: Seen, geometric: vec3<f32>) -> f32 {
    let light = pt_light(k);
    // Aimed at as glowing geometry instead, or as a sun: never as a lamp.
    if ((light.flags & FLAG_GEOMETRY) != 0u || any(pt.suns == vec4<u32>(k))) {
        return 0.0;
    }
    if (PT_LINKS && !lights_this(k)) {
        return 0.0;
    }
    var e = pt_luminance(illuminance_at(light, at));
    if (PT_PICTURES && e > 0.0) {
        e *= pt_luminance(slide_lets(light, at, 0.0));
    }
    let to = direction_to(light, at);
    if (!(e > 0.0) || dot(to, geometric) <= 0.0) {
        return 0.0;
    }
    // How big the lamp looks from here: it reaches over the edge of what the
    // surface faces, and widens the highlight.
    var size = light.direction.w;
    if (light.falloff != FALLOFF_PARALLEL) {
        size = min(light.position.w / max(length(light.position.xyz - at), 1e-6), 1.0);
    }
    let nol = clamp((dot(q.normal, to) + size) / (1.0 + size), 0.0, 1.0);
    let h = normalize(q.view + to);
    let noh = clamp(dot(q.normal, h), 0.0, 1.0);
    let voh = clamp(dot(q.view, h), 0.0, 1.0);
    let m = 1.0 - voh;
    let grazing = m * m * m * m * m;
    let wide = min(q.alpha + 0.5 * size, 1.0);
    let f0 = pt_luminance(q.f0);
    var gloss = distribution(noh, wide) * (f0 + (1.0 - f0) * grazing);
    if (q.coat > 0.0) {
        gloss += q.coat * distribution(noh, min(q.coat_alpha + 0.5 * size, 1.0))
            * (q.coat_f0 + (1.0 - q.coat_f0) * grazing);
    }
    // Smith's shadowing, near enough: Hammon's one lerp.
    gloss *= 0.5 / max(mix(2.0 * nol * q.nov, nol + q.nov, wide), 1e-4);
    var takes = 0.0;
    if (lights_diffuse(light)) {
        takes += pt_luminance(q.albedo) * INV_PI;
    }
    if (lights_specular(light)) {
        takes += gloss;
    }
    // Never less than a little of what arrives: what the estimate has no
    // word for — a sheen, a film's colours — must not be a rare bright speck.
    return e * (nol * takes + 0.005);
}

fn pt_pick_lamp(at: vec3<f32>, q: Seen, geometric: vec3<f32>, u0: f32) -> PtLampChoice {
    var choice = PtLampChoice(PT_NONE, 0.0);
    let n = pt.light_count;
    let looked = min(n, PT_LAMPS_WEIGHED);
    var start = 0.0;
    if (n > looked) {
        start = pt_random();
    }
    var u = u0;
    var total = 0.0;
    var held = 0.0;
    for (var i = 0u; i < looked; i = i + 1u) {
        var k = i;
        if (n > looked) {
            k = min(u32((f32(i) + start) * f32(n) / f32(looked)), n - 1u);
        }
        let w = pt_lamp_weight(k, at, q, geometric);
        if (w > 0.0) {
            total += w;
            // The one random number, stretched back over the side it fell.
            let share = w / total;
            if (u < share) {
                choice.k = k;
                held = w;
                u = u / share;
            } else {
                u = (u - share) / (1.0 - share);
            }
            u = min(u, 0.99999994);
        }
    }
    if (total > 0.0) {
        choice.p = held / total * f32(looked) / f32(n);
    }
    return choice;
}

// What a sun lights a surface facing `geometric` with: what the suns are
// chosen between by. The surface's own look at it is left out, so that a
// bounce that finds a sun's disc can tell how often it was aimed at.
fn pt_sun_weight(k: u32, geometric: vec3<f32>) -> f32 {
    if (k == PT_NONE || (PT_LINKS && !lights_this(k))) {
        return 0.0;
    }
    return pt_luminance(lights[k].amount.rgb) * max(-dot(lights[k].direction.xyz, geometric), 0.0);
}

fn pt_sun_weights(geometric: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(
        pt_sun_weight(pt.suns.x, geometric),
        pt_sun_weight(pt.suns.y, geometric),
        pt_sun_weight(pt.suns.z, geometric),
        pt_sun_weight(pt.suns.w, geometric),
    );
}

fn pt_pick_sun(geometric: vec3<f32>, u: f32) -> PtLampChoice {
    let w = pt_sun_weights(geometric);
    let total = w.x + w.y + w.z + w.w;
    if (!(total > 0.0)) {
        return PtLampChoice(PT_NONE, 0.0);
    }
    let at = u * total;
    if (at < w.x) {
        return PtLampChoice(pt.suns.x, w.x / total);
    }
    if (at < w.x + w.y) {
        return PtLampChoice(pt.suns.y, w.y / total);
    }
    if (at < w.x + w.y + w.z || w.w <= 0.0) {
        return PtLampChoice(pt.suns.z, w.z / total);
    }
    return PtLampChoice(pt.suns.w, w.w / total);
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

// The chance, per solid angle, that the bounded sampling below picks a mirror
// direction, over the distribution at its half vector: `1 / (2 (|v'| + k v_z))`,
// which only the view decides. `v_local` in the lobe's own frame.
fn pt_vndf_spread(v_local: vec3<f32>, ax: f32, ay: f32) -> f32 {
    let vz = clamp(v_local.z, 1e-4, 1.0);
    let k = pt_vndf_k(vec3<f32>(v_local.xy, vz), ax, ay);
    let len = length(vec3<f32>(ax * v_local.x, ay * v_local.y, vz));
    return 1.0 / max(2.0 * (len + k * vz), 1e-7);
}

// Spherical-cap VNDF half-vector in tangent space (`+Z` = normal).
// When `bounded` is true, applies Tokuyoshi & Eto (2023) reflection capping;
// when false, samples the full Dupuy & Benyoub (2023) VNDF needed for glass.
fn pt_vndf_local(v_local: vec3<f32>, ax: f32, ay: f32, bounded: bool) -> vec3<f32> {
    let u12 = pt_random2();
    let u1 = u12.x;
    let u2 = u12.y;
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

// A surface seen from where a path came from: the BRDF's half that no light
// changes, and what the chance of bouncing each way is made of.
struct PtSeen {
    brdf: Seen,
    frame: mat3x3<f32>,
    // How a bounce is shared between the lobes: see `pt_lobes`.
    lobes: vec3<f32>,
    // See `pt_vndf_spread`: the surface's own lobe, and the varnish's.
    spread: f32,
    coat_spread: f32,
};

// The BRDF toward `l`, and the chance per solid angle that the bounce
// sampling picks it: the specular lobes' bounded visible normals and the
// diffuse's cosine, mixed as the sampler mixes them.
struct PtToward {
    diffuse: vec3<f32>,
    specular: vec3<f32>,
    chance: f32,
};

fn pt_seen(s: Surface, n: vec3<f32>, v: vec3<f32>) -> PtSeen {
    var q: PtSeen;
    q.brdf = brdf_seen(s, n, v);
    q.frame = pt_orthonormal(n);
    q.lobes = pt_lobes(q.brdf, s);
    let nov = max(dot(n, v), 1e-4);
    let v_local = vec3<f32>(dot(q.frame[0], v), dot(q.frame[1], v), nov);
    let st = q.brdf.stretch;
    if (st.on) {
        q.spread = pt_vndf_spread(vec3<f32>(dot(st.along, v), dot(st.across, v), nov), st.at, st.ab);
    } else {
        q.spread = pt_vndf_spread(v_local, q.brdf.alpha, q.brdf.alpha);
    }
    q.coat_spread = 0.0;
    if (q.lobes.x > 0.0) {
        q.coat_spread = pt_vndf_spread(v_local, q.brdf.coat_alpha, q.brdf.coat_alpha);
    }
    return q;
}

fn pt_toward(q: PtSeen, l: vec3<f32>) -> PtToward {
    let r = brdf_toward(q.brdf, l);
    var out: PtToward;
    out.diffuse = r.diffuse;
    out.specular = r.specular;
    out.chance = 0.0;
    let nol = dot(q.brdf.normal, l);
    if (nol > 0.0 && q.brdf.facing > 0.0) {
        out.chance = q.lobes.x * r.coat_facets * q.coat_spread
            + q.lobes.y * r.facets * q.spread
            + q.lobes.z * nol * INV_PI;
    }
    return out;
}

// How a bounce is shared between the lobes: x the varnish, y the surface's
// specular, z its diffuse — summing to one. By how much each reflects from
// this view, roughly: a varnish takes its Fresnel share (at least a little,
// so a sharp one is found), and below it the split there always was.
fn pt_lobes(q: Seen, s: Surface) -> vec3<f32> {
    var p_coat = 0.0;
    if (q.coat > 0.0) {
        let m = 1.0 - q.nov;
        let f = q.coat_f0 + (1.0 - q.coat_f0) * m * m * m * m * m;
        p_coat = clamp(q.coat * (0.25 + f), 0.05, 0.6);
    }
    var p_spec = clamp(mix(0.15, 1.0, s.metallic) * (1.0 - 0.5 * s.roughness), 0.1, 0.95);
    // A sheen is broad, and the cosine lobe stands for it: on a metal, where
    // that lobe would hardly be chosen, it is given its share.
    p_spec = min(p_spec, 1.0 - 0.4 * q.sheen);
    return vec3<f32>(p_coat, (1.0 - p_coat) * p_spec, (1.0 - p_coat) * (1.0 - p_spec));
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
        let u12 = pt_random2();
        let u1 = u12.x;
        let u2 = u12.y;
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
        let h = pt_trace(ray_o, ray_dir, 2.0 * r, false, PT_THING, PT_NOWHERE);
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

fn pt_power(a: f32, b: f32) -> f32 {
    let a2 = a * a;
    let b2 = b * b;
    return select(1.0, a2 / (a2 + b2), a2 + b2 > 0.0);
}

fn pt_volume_on() -> bool {
    return PT_SMOKE && pt_volumes.info.x > 0u;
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
    let u12 = pt_random2();
    let u1 = u12.x;
    let u2 = u12.y;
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

// --- fog -----------------------------------------------------------------------
//
// The same all over or thinner with the height, so there is no marching: how
// much of it is on a way has a closed form, `fog_depth`. What light it sends on
// is looked for as at a surface: a place along the ray, a lamp, one shadow ray
// between them. Which lamp, and where, is chosen together: each lamp has its own
// place, picked so that one near the ray is looked at where it is near, and one
// of them is kept by what it would bring from there with nothing in the way.

// What the fog leaves of the light from `reach` away along `dir`.
fn pt_fog_lets(origin: vec3<f32>, dir: vec3<f32>, reach: f32) -> f32 {
    if (!PT_FOG) {
        return 1.0;
    }
    return exp(-fog_depth(origin - pt.eye.xyz, dir, min(reach, FOG_FAR)));
}

struct PtFogLight {
    // What the lamps send along the ray toward where it came from.
    light: vec3<f32>,
    // By which of them.
    k: u32,
};

// The lamps' light that the fog on the first `far` of a ray turns along it.
// `part` is what the fog takes on the way.
fn pt_fog_light(origin: vec3<f32>, dir: vec3<f32>, far: f32, part: f32) -> PtFogLight {
    var out = PtFogLight(vec3<f32>(0.0), 0u);
    let n = pt.light_count;
    if (n == 0u) {
        return out;
    }
    let begins = origin - pt.eye.xyz;
    let looked = min(n, PT_LAMPS_WEIGHED);
    var start = 0.0;
    if (n > looked) {
        start = pt_random();
    }
    // Where along the ray, and which of the lamps; and where on it.
    let u = pt_random2();
    let on = pt_random2();
    let on_disc = sqrt(on.x) * vec2<f32>(cos(6.2831853 * on.y), sin(6.2831853 * on.y));
    var pick = u.y;
    var total = 0.0;
    var share = 0.0;
    var brings = vec3<f32>(0.0);
    var at = vec3<f32>(0.0);
    var aim = vec3<f32>(0.0);
    var gap = 0.0;
    for (var i = 0u; i < looked; i = i + 1u) {
        var k = i;
        if (n > looked) {
            k = min(u32((f32(i) + start) * f32(n) / f32(looked)), n - 1u);
        }
        if (PT_LINKS && !lights_this(k)) {
            continue;
        }
        let light = pt_light(k);
        var x = begins;
        var to = -light.direction.xyz;
        var reach = FOG_FAR;
        var e = light.amount.rgb;
        // How much of a metre the place counts for, the fog up to it with it.
        var counts = part;
        if (light.falloff == FALLOFF_PARALLEL) {
            x = begins + dir * min(fog_free(begins, dir, -log(max(1.0 - u.x * part, 1e-7))), far);
            if (light.direction.w > 0.0) {
                to = pt_orthonormal(to) * pt_on_sun(pt_versine(light.direction.w), on);
            }
        } else {
            var spot = light.position.xyz;
            var near = light.position.w;
            let face = is_face(light);
            if (face) {
                let round = lights[k].across.w > 1.5;
                let o = select(on * 2.0 - 1.0, on_disc, round);
                spot += lights[k].across.xyz * o.x + lights[k].along.xyz * o.y;
                near = 0.0;
            }
            let place = fog_place(fog_angle(spot - begins, dir, far, near), u.x, far);
            x = begins + dir * place.x;
            counts = place.y * shading.fog.x * fog_thick(x.z) * exp(-fog_depth(begins, dir, place.x));
            var away = x - spot;
            if (face) {
                let far2 = max(dot(away, away), 1e-6);
                let c = dot(away, light.direction.xyz) * inverseSqrt(far2);
                if (c <= 0.0) {
                    continue;
                }
                e *= c / far2 * pt_lamp_beam(light.direction.w, c);
                if (PT_PICTURES) {
                    e *= pt_panel_shows(k, spot + pt.eye.xyz);
                }
            } else {
                e = illuminance_at(light, x) * min(dot(away, away) / max(near * near, 1e-8), 1.0);
                if (PT_PICTURES) {
                    e *= slide_lets(light, x, 0.0);
                }
                // Its shadow is thrown from a point of the disc it shows.
                let wide = pt_orthonormal(normalize(-away));
                away -= (wide[0] * on_disc.x + wide[1] * on_disc.y) * near;
            }
            reach = max(length(away), 1e-6);
            to = -away / reach;
        }
        let c = e * (counts * fog_sends(dot(dir, to)) * exp(-fog_depth(x, to, reach)));
        let w = pt_luminance(c);
        if (!(w > 0.0)) {
            continue;
        }
        total += w;
        let s = w / total;
        if (pick < s) {
            share = w;
            brings = c;
            at = x;
            aim = to;
            gap = reach;
            out.k = k;
            pick = pick / s;
        } else {
            pick = (pick - s) / (1.0 - s);
        }
        pick = min(pick, 0.99999994);
    }
    if (!(share > 0.0)) {
        return out;
    }
    var through = vec3<f32>(1.0);
    let place = at + pt.eye.xyz;
    let reach = select(gap * 0.999, 1e30, gap >= FOG_FAR);
    if ((lights[out.k].flags & FLAG_SHADOW) != 0u) {
        if (PT_LINKS) {
            pt_blockers = lights[out.k].links.y;
        }
        through = pt_shines(place, aim, reach, PT_NOWHERE, false);
        if (PT_LINKS) {
            pt_blockers = PT_EVERY_CLASS;
        }
        if (all(through <= vec3<f32>(0.0))) {
            return out;
        }
        through *= pt_transmittance(place, aim, reach);
    }
    through *= pt_transmittance(origin, dir, length(at - begins));
    out.light = brings * through * shading.fog_color.rgb * (total / share * f32(n) / f32(looked));
    return out;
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
    let first = pt_trace(start, to_light, reach, false, PT_THING, PT_NOWHERE);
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
        let h1 = pt_trace(start, d_in, reach, false, PT_THING, PT_NOWHERE);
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
        let h2 = pt_trace(p1, r1, reach, false, PT_THING, vec2<u32>(h1.instance, h1.triangle));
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
                let on = pt_shines(p2, l_goal, rem, vec2<u32>(h2.instance, h2.triangle), false);
                if (any(on > vec3<f32>(0.0))) {
                    let focus = smoothstep(0.96, 0.998, align) * 2.5;
                    best_trans = on * tint0 * ((1.0 - f1) * (1.0 - f2) * trans0 * focus);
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

// Whether any of the three is infinite or not a number. By the bits: what a
// comparison makes of one is the compiler's to choose.
fn pt_no_number(v: vec3<f32>) -> bool {
    return any((bitcast<vec3<u32>>(v) & vec3<u32>(0x7f800000u)) == vec3<u32>(0x7f800000u));
}

@compute @workgroup_size(8, 8)
fn pt_main(@builtin(global_invocation_id) here: vec3<u32>) {
    let id = vec2<u32>(here.x, here.y + pt.turn.x);
    if (id.x >= pt.size.x || id.y >= pt.size.y) {
        return;
    }
    let pixel = id.y * pt.size.x + id.x;
    let full_w = select(pt.size.x, pt.tile.z, pt.tile.z > 0u);
    let full_h = select(pt.size.y, pt.tile.w, pt.tile.w > 0u);
    // By where it is in the whole picture: a band of one is what the picture
    // in one piece has there, and not the noise of the band above over again.
    pt_seed = pt_hash(((id.y + pt.tile.y) * full_w + id.x + pt.tile.x) * 9781u + 1u);
    pt_index = reverseBits(max(pt.sample, 1u) - 1u);
    pt_draw = 0u;

    // Adaptive sampling: a pixel whose mean is already quiet takes no more.
    // Never before 32 of its own, and every sixteenth sample goes to every
    // pixel anyway — a pixel that has not yet met a rare bright path looks
    // quiet and is not.
    if (pt.noise_threshold > 0.0 && pt.sample > 32u && pt.sample % 16u != 0u) {
        let so_far = pt_sum[pixel * 2u];
        let n = max(so_far.w, 1.0);
        let mean = pt_luminance(so_far.rgb) / n;
        let spread = select(1e30, max(pt_sum[pixel * 2u + 1u].w / n - mean * mean, 0.0) / n, so_far.w >= 32.0);
        if (sqrt(spread) < pt.noise_threshold * max(mean, 1e-4)) {
            return;
        }
    }

    // The ray through a random point about the pixel's middle: the
    // antialiasing. Spread as a bell three quarters of a pixel wide and not
    // evenly over the pixel's square — a box lets an edge step from one
    // pixel to the next, where the bell carries a little of each into its
    // neighbour, as a film renderer's filter does.
    let spot = pt_random2();
    let bell = min(sqrt(-2.0 * log(max(spot.x, 1e-6))) * 0.4, 1.25);
    let around = 6.2831853 * spot.y;
    let jitter = vec2<f32>(0.5) + bell * vec2<f32>(cos(around), sin(around));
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
        let on_lens = pt_random2();
        let r = sqrt(on_lens.x) * pt.lens.x;
        let a = 6.2831853 * on_lens.y;
        origin += pt.right.xyz * (r * cos(a)) + pt.up.xyz * (r * sin(a));
        dir = normalize(focus - origin);
    }

    // How wide a pixel is, as an angle: the cone a texture is read over.
    // A bump reads its height one pixel's width across and one down, as the
    // viewport does from its derivatives.
    let beside = pt.inv_view_proj * vec4<f32>(ndc + vec2<f32>(2.0 / f32(full_w), 0.0), 0.5, 1.0);
    let spread = length(normalize(beside.xyz / beside.w - near.xyz / near.w) - normalize(mid.xyz / mid.w - near.xyz / near.w));
    var travelled = 0.0;
    // How wide the cone is where the path has got to, and how much wider it
    // gets with every metre: a pixel's, until a bounce spreads it.
    var cone = 0.0;
    var widens = spread;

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
    var first_mesh = 0u;
    // Hero RGB wavelength channel for unbiased Cauchy spectral dispersion (-1 = polychromatic).
    var hero_ch = -1;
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
    // could not have found it (the camera's ray), and it counts whole.
    var last_pdf = -1.0;
    // How far the path has come since that bounce, which way it set out, and
    // whether it has met glass on the way. A light it finds is one the aiming
    // found too only while it still goes as it set out: a pane leaves it so, a
    // lens does not.
    //
    // What is kept here is carried through every step of the path, and costs
    // time at each: two or three numbers fewer are a hundredth of a sample's.
    var flown = 0.0;
    var aimed_dir = vec3<f32>(0.0);
    var glassy = false;
    // The least chance per solid angle any bounce had of going where it went:
    // small once the light has been spread by something matt. See
    // `PT_SOFTEN`.
    var narrowest = 1e30;
    // How much of what the last surface sent on this way it scattered, and did
    // not mirror, a byte for each colour: for the area lights that are left
    // out of the one or the other. What glass turns back is mirrored.
    var diffused = 0u;
    // Whether the way the path is going was drawn by smoke, which had just
    // aimed at the lamps: a sun it finds that way is one it has counted.
    var sun_done = false;
    // And whether by fog, which looks at the area lights too.
    var lamps_done = false;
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
    // What the medium the path is in absorbs is in hand besides, in
    // `absorbs`: an array looked up by a number worked out on the way is kept
    // in the slowest memory there is, and this is asked at every step.
    var med_ior = array<f32, 4>(1.0, 1.0, 1.0, 1.0);
    var med_abs = array<vec3<f32>, 4>(vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0));
    var med_mat = array<u32, 4>(PT_NONE, PT_NONE, PT_NONE, PT_NONE);
    var med_depth = 0u;
    var absorbs = vec3<f32>(0.0);
    // Which way the last surface faced: how often it aimed at each sun, for
    // weighing one that the bounce off it finds.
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
        let hit = pt_trace(origin, dir, 1e30, false, PT_THING | PT_PANEL, skip);
        skip = PT_NOWHERE;
        // How far the ray goes, to what it hits or to the floor.
        var ends_at = select(1e30, hit.t, hit.t >= 0.0);
        var on_floor = false;
        // A product shot's floor, met by the camera's ray before anything
        // else: the backdrop where it is, darkened where what stands on it
        // keeps the light off, and a faint mirror of what is above. Only the
        // camera's ray meets it — it is a backdrop, not a thing in the room,
        // and the light the scene's surfaces get is the room's as before.
        if (PT_FLOOR && pt.ground.y > 0.0 && pt.reproject.z == 0u && !floor_tried && bounce == 0u && sight) {
            floor_tried = true;
            let tg = select(-1.0, (pt.ground.x - origin.z) / dir.z, dir.z < -1e-6);
            // A face lying on the floor is in front of it: without the
            // margin the two took turns, sample by sample.
            if (tg > 0.0 && (hit.t < 0.0 || tg < hit.t - 1e-4 * max(1.0, tg))) {
                on_floor = true;
                ends_at = tg;
            }
        }
        // The fog on the way there: what the lamps light of it, which the eye
        // sees for certain and a bounce as often as it is stopped; and whether
        // it is, and where. A picture without its background is without the
        // fog before that too.
        var fog_at = 1e30;
        if (PT_FOG && fog_on() && med_depth == 0u && !leaving_below
            && !(pt.reproject.z != 0u && bounce == 0u && sight && ends_at >= 1e30)) {
            let begins = origin - pt.eye.xyz;
            let far = min(ends_at, FOG_FAR);
            let part = 1.0 - exp(-fog_depth(begins, dir, far));
            if (part > 1e-6) {
                let u = pt_random();
                let stopped = u < part;
                if (stopped) {
                    fog_at = min(fog_free(begins, dir, -log(max(1.0 - u, 1e-7))), far);
                }
                if (bounce == 0u || stopped) {
                    let class_before = light_class;
                    light_class = 0u;
                    let lit = pt_fog_light(origin, dir, far, part);
                    light_class = class_before;
                    let c = throughput * lit.light * select(1.0 / part, 1.0, bounce == 0u);
                    radiance += c;
                    pt_mixes(pt_channel(lit.k), c);
                    if (first_lobe == 2u) {
                        specular_aov += c;
                    } else {
                        diffuse_aov += c;
                    }
                }
            }
        }
        // Through the smoke first, as far as the surface it would meet:
        // local supervoxel majorant delta tracking + Henyey-Greenstein phase (g = 0.35).
        if (pt_volume_on()) {
            let span = pt_volume_span(origin, dir);
            let end = min(span.y, min(ends_at, fog_at));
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
                        pt_mixes(PT_CHANNEL_GLOW, em);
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
                light_class = 0u;
                if (pt.light_count > 0u) {
                    let k = min(u32(pt_random() * f32(pt.light_count)), pt.light_count - 1u);
                    let light = pt_light(k);
                    if ((light.flags & FLAG_GEOMETRY) == 0u && (!PT_LINKS || lights_this(k))) {
                        let rel = at - pt.eye.xyz;
                        let to_light = direction_to(light, rel);
                        var e = illuminance_at(light, rel) * f32(pt.light_count);
                        if (PT_PICTURES) {
                            e *= slide_lets(light, rel, 0.0);
                        }
                        var reach = 1e30;
                        if (light.falloff != FALLOFF_PARALLEL) {
                            reach = length(light.position.xyz - rel) * 0.999;
                        }
                        if (pt_luminance(e) > 0.0) {
                            var lit = vec3<f32>(1.0);
                            if (casts_shadow(light)) {
                                if (PT_LINKS) {
                                    pt_blockers = lights[k].links.y;
                                }
                                lit = pt_shines(at, to_light, reach, PT_NOWHERE, false);
                                if (PT_LINKS) {
                                    pt_blockers = PT_EVERY_CLASS;
                                }
                                if (any(lit > vec3<f32>(0.0))) {
                                    lit *= pt_transmittance(at, to_light, reach);
                                }
                            }
                            lit *= pt_fog_lets(at, to_light, reach);
                            let phase = pt_hg_phase(dot(dir, to_light), PT_VOLUME_G);
                            let contrib = throughput * e * (lit * phase);
                            radiance += contrib;
                            pt_mixes(pt_channel(k), contrib);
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
                diffused = 0xffffffffu;
                sun_done = true;
                lamps_done = false;
                narrowest = 0.0;
                widens = max(widens, PT_BLUR);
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
        if (PT_FOG && fog_at < 1e30) {
            // Stopped by the fog, and sent on another way.
            if (bounce == 0u && sight) {
                // What stands in it is there all the same.
                if (!met_surface && ends_at < 1e30) {
                    met_surface = true;
                    first_at = vec4<f32>(origin + dir * ends_at - pt.eye.xyz, 1.0);
                }
                aux_captured = true;
            }
            bounce += 1u;
            if (bounce > pt.max_bounces) {
                break;
            }
            throughput *= shading.fog_color.rgb;
            origin = origin + dir * fog_at;
            dir = pt_hg_sample(dir, shading.fog.w);
            last_pdf = -1.0;
            diffused = 0xffffffffu;
            sun_done = true;
            lamps_done = true;
            light_class = 0u;
            narrowest = 0.0;
            widens = max(widens, PT_BLUR);
            if (first_lobe == 0u) {
                first_lobe = 1u;
            }
            if (bounce >= 3u) {
                let keep = clamp(max(max(throughput.r, throughput.g), throughput.b), 0.05, 0.95);
                if (pt_random() > keep) {
                    break;
                }
                throughput /= keep;
            }
            continue;
        }
        if (PT_FLOOR && on_floor) {
            let tg = ends_at;
            let g = origin + dir * tg;
            let back = backdrop_at(ndc.y);
            // The lamps, by how much each gives here, and how much of
            // that gets past what stands between.
            var lamp_all = 0.0;
            var lamp_seen = 0.0;
            for (var k = 0u; k < pt.light_count; k = k + 1u) {
                let light = pt_light(k);
                if ((light.flags & FLAG_GEOMETRY) != 0u || (PT_LINKS && !lights_this(k))) {
                    continue;
                }
                let rel = g - pt.eye.xyz;
                let to_light = direction_to(light, rel);
                var e = pt_luminance(illuminance_at(light, rel)) * max(to_light.z, 0.0);
                if (PT_PICTURES && e > 0.0) {
                    e *= pt_luminance(slide_lets(light, rel, 0.0));
                }
                if (e <= 0.0) {
                    continue;
                }
                var reach = 1e30;
                if (light.falloff != FALLOFF_PARALLEL) {
                    reach = length(light.position.xyz - rel) * 0.999;
                }
                lamp_all += e;
                if (casts_shadow(light)) {
                    if (PT_LINKS) {
                        pt_blockers = lights[k].links.y;
                    }
                    lamp_seen += e * pt_luminance(pt_shines(g, to_light, reach, PT_NOWHERE, false));
                    if (PT_LINKS) {
                        pt_blockers = PT_EVERY_CLASS;
                    }
                } else {
                    lamp_seen += e;
                }
            }
            // The room: one direction over the sky, cosine weighted —
            // the soft dark under and round a part.
            let r12 = pt_random2();
            let r1 = r12.x;
            let phi = 6.2831853 * r12.y;
            let rr = sqrt(r1);
            let up = vec3<f32>(rr * cos(phi), rr * sin(phi), sqrt(max(1.0 - r1, 0.0)));
            let sky = pt_luminance(pt_shines(g, up, 1e30, PT_NOWHERE, false));
            var seen = sky;
            if (lamp_all > 0.0) {
                seen = mix(sky, lamp_seen / lamp_all, 0.6);
            }
            let shade = mix(1.0, seen, 0.8);
            let c = max(-dir.z, 0.0);
            let f = pt.ground.z * (1.0 + 4.0 * pow(clamp(1.0 - c, 0.0, 1.0), 5.0));
            let floor_c = throughput * back * shade * (1.0 - f);
            radiance += floor_c;
            pt_mixes(PT_CHANNEL_WORLD, floor_c);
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
        if (hit.t < 0.0) {
            // Transparent background: primary camera ray escaping directly to
            // sky contributes zero radiance and zero coverage alpha.
            if (pt.reproject.z != 0u && bounce == 0u && sight) {
                break;
            }
            var sky_c = vec3<f32>(0.0);
            if (floor_back.x >= 0.0) {
                sky_c = throughput * floor_back;
                pt_mixes(PT_CHANNEL_WORLD, sky_c);
            } else if (shading.backdrop.w > 0.0 && bounce == 0u && sight) {
                sky_c = throughput * backdrop_at(ndc.y);
                pt_mixes(PT_CHANNEL_WORLD, sky_c);
            } else {
                var weight = 1.0;
                let as_aimed = !glassy || dot(dir, aimed_dir) > 0.99995;
                if (last_pdf >= 0.0 && pt.env.z != 0u && as_aimed) {
                    weight = pt_power(last_pdf, pt_env_pdf(dir));
                }
                sky_c = throughput * pt_environment(dir) * weight;
                pt_mixes(PT_CHANNEL_WORLD, sky_c);
                // A sun is aimed at straight through any glass (`pt_shines`),
                // so one that the glass bent the path into is counted already.
                if ((bounce > 0u || !sight) && !sun_done && (as_aimed || last_pdf < 0.0)) {
                    for (var i = 0u; i < 4u; i = i + 1u) {
                        let k = pt.suns[i];
                        if (k == PT_NONE) {
                            break;
                        }
                        if (PT_LINKS && !lights_this(k)) {
                            continue;
                        }
                        // One the surface aimed at through what is in the way.
                        if (last_pdf >= 0.0 && pt_aimed_alone(k)) {
                            continue;
                        }
                        let disc = lights[k].direction;
                        let versine = pt_versine(disc.w);
                        // How far the two are apart, squared, is twice that.
                        let apart = dir + disc.xyz;
                        if (disc.w > 1e-4 && dot(apart, apart) <= 2.0 * versine) {
                            let omega = max(2.0 * PI * versine, 1e-7);
                            var sun_w = 1.0;
                            if (last_pdf >= 0.0) {
                                let w = pt_sun_weights(prev_hit_geo);
                                let p_sun = w[i] / max(w.x + w.y + w.z + w.w, 1e-20) / omega;
                                sun_w = pt_power(last_pdf, p_sun);
                            }
                            let sun_c = throughput * (lights[k].amount.rgb / omega) * sun_w;
                            sky_c += sun_c;
                            pt_mixes(pt_channel(k), sun_c);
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
        if (PT_GLASS && any(absorbs > vec3<f32>(0.0))) {
            throughput *= exp(-absorbs * hit.t);
        }
        let tri = pt_triangles[hit.triangle];
        let w = 1.0 - hit.u - hit.v;
        let p = origin + dir * hit.t;
        // The triangle where its mesh keeps it, and its edges carried out.
        var la = pt_positions[tri.x].xyz;
        var e1l = pt_positions[tri.y].xyz - la;
        var e2l = pt_positions[tri.z].xyz - la;
        let e1w = pt_vector_through(pt_instances[hit.instance].world, e1l);
        let e2w = pt_vector_through(pt_instances[hit.instance].world, e2l);
        var geometric = normalize(cross(e1w, e2w));
        let nl = pt_normals[tri.x].xyz * w + pt_normals[tri.y].xyz * hit.u + pt_normals[tri.z].xyz * hit.v;
        var n = pt_normal_world(hit.instance, nl);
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
        flown += hit.t;
        cone += widens * hit.t;

        // An area light's panel: light where it faces the path, and nothing
        // in the way. The path goes on through it, the light taken along: the
        // sky behind it is aimed at through it, and would be found that way
        // and not this. Only to the camera is its face something, and an end.
        //
        // Here and not among the surfaces below, which it is none of.
        let lamp = u32(pt_surfaces[m + 3u].x);
        if (lamp != 0u) {
            let which_lamp = u32(pt_surfaces[m + 4u].y);
            let looked_at = sight && bounce == 0u;
            // Fog that had turned the path had looked at the panel itself; and
            // it may not be meant for what the path comes from.
            let not_for_this = PT_LINKS && which_lamp != 0u && !looked_at && !lights_this(which_lamp - 1u);
            if (entering && !leaving_below && !(PT_FOG && lamps_done) && !not_for_this) {
                var does = lamp;
                if (PT_LINKS && which_lamp != 0u && !shadowed_by_all(which_lamp - 1u)) {
                    does = does & ~FLAG_SHADOW;
                }
                var em = throughput * pt_surfaces[m + 2u].rgb
                    * pt_lamp_beam(pt_surfaces[m + 4u].x, abs(dot(geometric, dir)))
                    * pt_lamp_gives(does, looked_at, last_pdf >= 0.0, unpack4x8unorm(diffused).rgb);
                if (PT_PICTURES && which_lamp != 0u) {
                    em *= pt_panel_shows(which_lamp - 1u, p);
                }
                if (last_pdf >= 0.0 && (!glassy || dot(dir, aimed_dir) > 0.99995)) {
                    em *= pt_power(last_pdf, pt_emitter_pdf(pt_surfaces[m + 2u].rgb, flown * flown, abs(dot(geometric, dir))));
                }
                radiance += em;
                if (which_lamp != 0u) {
                    pt_mixes(pt_channel(which_lamp - 1u), em);
                } else {
                    pt_mixes(PT_CHANNEL_GLOW, em);
                }
                if (first_lobe == 0u) {
                    emission_aov += em;
                } else if (first_lobe == 1u) {
                    diffuse_aov += em;
                } else {
                    specular_aov += em;
                }
                if (looked_at && (lamp & PT_LAMP_SEEN) != 0u) {
                    if (!met_surface) {
                        met_surface = true;
                        first_at = vec4<f32>(p - pt.eye.xyz, 1.0);
                        first_mat_id = tri.w + 1u;
                        first_mesh = pt_instances[hit.instance].mesh;
                    }
                    if (!aux_captured) {
                        aux_captured = true;
                        first_albedo = clamp(throughput * 0.04, vec3<f32>(0.0), vec3<f32>(1.0));
                        first_normal = select(n, -n, turned);
                    }
                    break;
                }
            }
            origin = p;
            skip = vec2<u32>(hit.instance, hit.triangle);
            crossings += 1u;
            // The floor again, from here on.
            floor_tried = false;
            continue;
        }

        // The surface's own material, compiled from its graph — the code the
        // viewport runs — when it has one; light panels have none.
        let material_index = pt_surfaces[m + 3u].y;
        var made: PtMaterialOut;
        // The direction U runs on the triangle, in the world: what a
        // stretched highlight is measured from. Zero where the UVs give none.
        var uv_tangent = vec3<f32>(0.0);
        if (material_index > 0.0) {
            var local_n = nl;
            if ((pt_instances[hit.instance].marks & PT_FLATTENED) != 0u) {
                la = pt_local[tri.x * 2u].xyz;
                e1l = pt_local[tri.y * 2u].xyz - la;
                e2l = pt_local[tri.z * 2u].xyz - la;
                local_n = pt_local[tri.x * 2u + 1u].xyz * w + pt_local[tri.y * 2u + 1u].xyz * hit.u + pt_local[tri.z * 2u + 1u].xyz * hit.v;
            }
            local_n = normalize(local_n);
            let local_p = la + e1l * hit.u + e2l * hit.v;
            let uva = pt_uvs[tri.x];
            let du1 = pt_uvs[tri.y] - uva;
            let du2 = pt_uvs[tri.z] - uva;
            let uv = uva + du1 * hit.u + du2 * hit.v;
            let uv_det = du1.x * du2.y - du2.x * du1.y;
            if (abs(uv_det) > 1e-20) {
                uv_tangent = (e1w * du2.y - e2w * du1.y) / uv_det;
            }
            // How much bigger the object is here than in its own space.
            let grow = sqrt(length(cross(e1w, e2w)) / max(length(cross(e1l, e2l)), 1e-30));
            // A leaf cut out of its card is as large however it is come upon:
            // read over all of the card, its alpha would be that of neither.
            let across = select(cone, spread * travelled * PT_CUT, pt_surfaces[m + 4u].w > 0.0);
            let width = max(across, 1e-4) / max(grow, 1e-30);
            let around = pt_orthonormal(local_n);
            let pdx = around[0] * width;
            let pdy = around[1] * width;
            pt_values_at = u32(pt_surfaces[m + 4u].z);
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
                widens >= PT_LEVEL,
            );
            // Cut away (MASK) or stochastic translucency (BLEND): the path goes
            // on as if the triangle were not there, not counted as a bounce.
            // Where the ray has asked the cut-out's picture itself, texel by
            // texel, that stands: see `pt_solid`.
            let asked = pt_surfaces[m + 3u].z > 0.0 && pt_surfaces[m + 1u].y >= 0.0;
            let pass_through = (!asked && made.clip > 0.0 && made.alpha < made.clip)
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
        if (PT_BEVEL && material_index > 0.0 && made.bevel_radius > 1e-5 && !leaving_below) {
            let n_bev = pt_bevel_normal(p, geometric, n, hit.instance, made.bevel_radius);
            if (dot(n_bev, -dir) > 0.05) {
                n = n_bev;
            }
        }
        // A glowing surface adds its light wherever a path meets it — whole
        // when nothing could have aimed at it, weighted against the aiming
        // otherwise. See `pt_emitter_pdf`.
        let surface_glow = select(pt_surfaces[m + 2u].rgb, made.emission, material_index > 0.0);
        let glow = select(surface_glow, vec3<f32>(0.0), leaving_below);
        if (pt_luminance(glow) > 0.0) {
            var weight = 1.0;
            if (last_pdf >= 0.0 && (!glassy || dot(dir, aimed_dir) > 0.99995)) {
                let cos_l = abs(dot(geometric, dir));
                weight = pt_power(last_pdf, pt_emitter_pdf(pt_surfaces[m + 2u].rgb, flown * flown, cos_l));
            }
            let em = throughput * glow * weight;
            radiance += em;
            pt_mixes(PT_CHANNEL_GLOW, em);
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
        // Below zero for a thin sheet: a pane, a bubble.
        var mat_ior = abs(pt_surfaces[m + 2u].w);
        let sheet = pt_surfaces[m + 2u].w < 0.0;
        var mat_shadow_catcher = pt_surfaces[m + 3u].w;
        var mat_dispersion = pt_surfaces[m + 4u].x;
        var mat_dispersion_abbe = pt_surfaces[m + 4u].y;
        if (material_index > 0.0) {
            s = made.surface;
            s.tangent = uv_tangent;
            mat_transmission = clamp(made.transmission, 0.0, 1.0);
            // A sheet's own code says it bends nothing, as the viewport draws
            // it; how much it reflects is by its real index.
            if (!sheet) {
                mat_ior = max(made.ior, 1.0);
            }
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
                s.base_color *= pt_colour_image(extra.y, uv).rgb;
            }
            if (extra.z >= 0.0) {
                let mr = pt_data_image(extra.z, uv);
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
        // Met by a path already spread wide, a shiny thing shines softly.
        let bare_roughness = s.roughness;
        if (narrowest < 1.0) {
            let least = sqrt(PT_SOFTEN * sqrt(1.0 - narrowest));
            s.roughness = max(s.roughness, least);
            s.coat_roughness = max(s.coat_roughness, least);
        }
        // The layers no surface of the scene has, said outright, so that the
        // shader built for it is without them: see `programs::Uses`.
        if (!PT_COAT) {
            s.coat = 0.0;
        }
        if (!PT_SHEEN) {
            s.sheen_color = vec3<f32>(0.0);
        }
        if (!PT_ANISOTROPY) {
            s.anisotropy = 0.0;
        }
        if (!PT_IRIDESCENCE) {
            s.iridescence = 0.0;
        }
        let surface_albedo = s.base_color * (1.0 - s.metallic) * 0.96
            + mix(vec3<f32>(0.04), s.base_color, s.metallic);
        // Primary hit (for coverage alpha and temporal reprojection): capture
        // even after alpha cut-outs (`crossings > 0`) so foliage/cut-outs are
        // never treated as sky.
        if (!met_surface && bounce == 0u) {
            met_surface = true;
            first_at = vec4<f32>(p - pt.eye.xyz, 1.0);
            first_mat_id = tri.w + 1u;
            first_mesh = pt_instances[hit.instance].mesh;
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
        if (PT_SHADOW_CATCHER && mat_shadow_catcher > 0.5 && bounce == 0u && sight && !emerging) {
            var unoccluded_lum = 0.0;
            var lit_lum = 0.0;
            light_class = pt_class(hit.instance);
            let rel = p - pt.eye.xyz;
            for (var k = 0u; k < pt.light_count; k = k + 1u) {
                let light = pt_light(k);
                if ((light.flags & FLAG_GEOMETRY) != 0u || (PT_LINKS && !lights_this(k))) {
                    continue;
                }
                let to_light = direction_to(light, rel);
                let facing = max(dot(to_light, n), 0.0);
                var e = pt_luminance(illuminance_at(light, rel)) * facing;
                if (PT_PICTURES && e > 0.0) {
                    e *= pt_luminance(slide_lets(light, rel, 0.0));
                }
                if (e <= 0.0) {
                    continue;
                }
                var aim = to_light;
                var reach = 1e30;
                let around = pt_orthonormal(to_light);
                if (light.falloff == FALLOFF_PARALLEL) {
                    let spread = light.direction.w;
                    if (spread > 0.0) {
                        aim = around * pt_on_sun(pt_versine(spread), pt_random2());
                    }
                } else {
                    let on_disc = pt_random2();
                    let r = sqrt(on_disc.x) * light.position.w;
                    let a = 6.2831853 * on_disc.y;
                    let point = light.position.xyz + around * vec3<f32>(r * cos(a), r * sin(a), 0.0);
                    let offset = point - rel;
                    reach = length(offset) * 0.999;
                    aim = offset / max(length(offset), 1e-6);
                }
                unoccluded_lum += e;
                if (casts_shadow(light)) {
                    if (PT_LINKS) {
                        pt_blockers = lights[k].links.y;
                    }
                    lit_lum += e * pt_luminance(pt_shines(start, aim, reach, PT_NOWHERE, false));
                    if (PT_LINKS) {
                        pt_blockers = PT_EVERY_CLASS;
                    }
                } else {
                    lit_lum += e;
                }
            }
            // Sky ambient contribution (cosine-weighted hemisphere sample).
            let sc_frame = pt_orthonormal(n);
            let r12 = pt_random2();
            let r1 = r12.x;
            let phi = 6.2831853 * r12.y;
            let rr = sqrt(r1);
            let sky_dir = normalize(sc_frame * vec3<f32>(rr * cos(phi), rr * sin(phi), sqrt(max(1.0 - r1, 0.0))));
            let sky_lum = pt_luminance(pt_environment(sky_dir)) * PI;
            if (sky_lum > 0.0) {
                unoccluded_lum += sky_lum;
                lit_lum += sky_lum * pt_luminance(pt_shines(start, sky_dir, 1e30, PT_NOWHERE, false));
            }
            let shadow_factor = select(1.0, clamp(lit_lum / unoccluded_lum, 0.0, 1.0), unoccluded_lum > 1e-6);
            if (pt.reproject.z != 0u) {
                // Transparent background: clear where lit, opaque black where shadowed.
                coverage_alpha = clamp(1.0 - shadow_factor, 0.0, 1.0);
            } else {
                let bg = select(pt_environment(dir), backdrop_at(ndc.y), shading.backdrop.w > 0.0);
                let sc_c = throughput * bg * shadow_factor;
                radiance += sc_c;
                pt_mixes(PT_CHANNEL_WORLD, sc_c);
                diffuse_aov += sc_c;
            }
            break;
        }

        let transmission = select(0.0, mat_transmission, PT_GLASS && !emerging);

        // Glass, chosen as often as the surface is glass: uses exact unpolarized
        // dielectric Fresnel, VNDF microfacet normal sampling with Smith G2/G1
        // weighting, Cauchy hero-wavelength spectral dispersion, and a 4-level
        // nested dielectrics stack for glass/liquid interfaces.
        if (transmission > 0.0 && pt_random() < transmission) {
            if (first_lobe == 0u) {
                first_lobe = 2u;
            }
            // What a mirror seen by the eye shows of the lamps is its own
            // share of them; a surface behind had aimed at them for itself.
            if (PT_LINKS && last_pdf < 0.0 && !sun_done) {
                light_class = pt_class(hit.instance);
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
            // A sheet is met from the air on either side of it.
            let eta = select(select(eff_ior / next_ior, cur_ior / eff_ior, entering), 1.0 / eff_ior, sheet);
            // Sample visible microfacet normal via full Dupuy-Benyoub VNDF
            // (unbounded, since refracted rays use microfacets across the full
            // visible hemisphere).
            let alpha = bare_roughness * bare_roughness;
            let gframe = pt_orthonormal(n);
            let v_local = vec3<f32>(dot(gframe[0], v), dot(gframe[1], v), max(dot(n, v), 1e-4));
            var h = n;
            if (alpha > 1e-4) {
                let h_local = pt_vndf_local(v_local, alpha, alpha, false);
                h = normalize(gframe * h_local);
            }
            let cos_i = clamp(dot(v, h), 0.0, 1.0);
            let fresnel = pt_fresnel_dielectric(cos_i, eta);
            var next = reflect(dir, h);
            // Through a sheet light goes on as it came, for the way out undoes
            // the bend of the way in; a rough one spreads it as far to the
            // other side as it does what it turns back.
            let bent = select(refract(dir, h, eta), next - 2.0 * dot(next, n) * n, sheet);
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
                    if (!sheet && med_depth < 3u) {
                        med_depth += 1u;
                        med_ior[med_depth] = eff_ior;
                        med_abs[med_depth] = pt_absorption(s);
                        med_mat[med_depth] = tri.w;
                    }
                } else if (!sheet && med_depth > 0u) {
                    // Remove `exit_idx` and preserve any enclosing/inner entries.
                    for (var si = exit_idx; si < med_depth; si = si + 1u) {
                        med_ior[si] = med_ior[si + 1u];
                        med_abs[si] = med_abs[si + 1u];
                        med_mat[si] = med_mat[si + 1u];
                    }
                    med_depth -= 1u;
                }
                absorbs = med_abs[med_depth];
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
            glassy = true;
            if (bare_roughness > PT_FROSTED) {
                aimed_dir = vec3<f32>(0.0);
            }
            continue;
        }
        // From here the surface chooses where the path goes, not the smoke.
        sun_done = false;
        lamps_done = false;
        light_class = pt_class(hit.instance);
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
        let p_below = select(0.0, pt_below_chance(s), PT_SUBSURFACE);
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
                widens = max(widens, PT_BLUR);
                continue;
            }
            throughput /= 1.0 - p_below;
            s.diffuse_weight = 1.0 - clamp(s.subsurface, 0.0, 1.0);
            // What is left is the surface's own colour: the share that went
            // below carried the medium's.
            s.subsurface = 0.0;
        }

        // What there is to aim at, all of it at every surface and each its own
        // way: the environment's bright part, a glowing triangle, a flame, a
        // sun, a lamp. One loop, so that there is one shadow ray and one look
        // at the BRDF in the shader for all of them.
        let q = pt_seen(s, n, v);
        // The last surface of a path that has bounced all it may: no bounce
        // follows to find a light the other way, so aiming counts whole.
        let last = bounce > pt.max_bounces;
        for (var way = 0u; way < 5u; way = way + 1u) {
            var aim = vec3<f32>(0.0);
            var reach = 1e30;
            // The glowing triangle aimed at, which is not in its own way.
            var picked = PT_NOWHERE;
            // The light that arrives, over the chance of having aimed there;
            // and that chance per solid angle, where a bounce could have
            // found the same light: zero where none could.
            var arrives = vec3<f32>(0.0);
            var chance = 0.0;
            var flags = FLAG_SHADOW | FLAG_DIFFUSE | FLAG_SPECULAR;
            // The point of a lamp aimed at, for a caustic to bend toward, or
            // that it has none: light from one direction.
            var lamp_point = vec3<f32>(0.0);
            var parallel = false;
            // Which of the mixer's channels it is, and what is in its way.
            var channel = PT_CHANNEL_WORLD;
            var blockers = PT_EVERY_CLASS;
            if (way == 0u) {
                if (pt.env.z == 0u) {
                    continue;
                }
                aim = pt_env_sample();
                chance = pt_env_pdf(aim);
                if (!(chance > 0.0)) {
                    continue;
                }
                arrives = pt_environment_aimed(aim) / chance;
            } else if (way == 1u) {
                if (pt.emitter_count == 0u) {
                    continue;
                }
                let glow_at = pt_aim_at_glow(p, n, geometric, vec2<u32>(hit.instance, hit.triangle));
                aim = glow_at.l;
                reach = glow_at.reach * 0.999;
                picked = glow_at.picked;
                arrives = glow_at.e;
                chance = glow_at.chance;
                flags = glow_at.flags;
                channel = PT_CHANNEL_GLOW;
                if (glow_at.lamp != 0u) {
                    channel = pt_channel(glow_at.lamp - 1u);
                    blockers = lights[glow_at.lamp - 1u].links.y;
                }
            } else if (way == 2u) {
                // The flame, aimed at as a light of its own: without it a
                // floor by a fire found the glow only when a bounce happened
                // to go into it.
                if (!PT_SMOKE || pt_volumes.info.y == 0u) {
                    continue;
                }
                let flame = pt_flame_light(p);
                aim = flame.l;
                reach = flame.reach * 0.999;
                arrives = flame.e;
                channel = PT_CHANNEL_GLOW;
            } else {
                let at = p - pt.eye.xyz;
                var choice: PtLampChoice;
                if (way == 3u) {
                    if (pt.suns.x == PT_NONE) {
                        continue;
                    }
                    choice = pt_pick_sun(geometric, pt_random());
                } else {
                    if (pt.light_count == 0u) {
                        continue;
                    }
                    choice = pt_pick_lamp(at, q.brdf, geometric, pt_random());
                }
                if (choice.k == PT_NONE || !(choice.p > 0.0)) {
                    continue;
                }
                let light = pt_light(choice.k);
                flags = light.flags;
                channel = pt_channel(choice.k);
                blockers = lights[choice.k].links.y;
                arrives = illuminance_at(light, at) / choice.p;
                if (PT_PICTURES) {
                    arrives *= slide_lets(light, at, 0.0);
                }
                // Not at its middle: at a point on the disc it shows, which
                // is what makes a shadow soft.
                let to_light = direction_to(light, at);
                let around = pt_orthonormal(to_light);
                let on_disc = pt_random2();
                parallel = light.falloff == FALLOFF_PARALLEL;
                if (parallel) {
                    aim = to_light;
                    let spread = light.direction.w;
                    if (spread > 0.0) {
                        let versine = pt_versine(spread);
                        aim = around * pt_on_sun(versine, on_disc);
                        if (way == 3u && spread > 1e-4 && !pt_aimed_alone(choice.k)) {
                            chance = choice.p / max(2.0 * PI * versine, 1e-7);
                        }
                    }
                } else {
                    let r = sqrt(on_disc.x) * light.position.w;
                    let a = 6.2831853 * on_disc.y;
                    let point = light.position.xyz + around * vec3<f32>(r * cos(a), r * sin(a), 0.0);
                    let offset = point - at;
                    let far = max(length(offset), 1e-6);
                    aim = offset / far;
                    reach = far * 0.999;
                    lamp_point = pt.eye.xyz + point;
                }
            }
            let nol = dot(n, aim);
            if (nol <= 0.0 || dot(aim, geometric) <= 0.0 || !(pt_luminance(arrives) > 0.0)) {
                continue;
            }
            // How much of it gets here.
            var through = vec3<f32>(1.0);
            if (PT_LINKS) {
                pt_blockers = blockers;
            }
            if ((flags & FLAG_SHADOW) != 0u) {
                through = pt_shines(start, aim, reach, picked, way < 2u);
                if (any(through > vec3<f32>(0.0))) {
                    through *= pt_transmittance(start, aim, reach);
                } else if (PT_CAUSTICS && way >= 3u && bounce <= 2u && s.roughness >= 0.15) {
                    // Something is in the way: glass may still bend it here.
                    through = pt_mnee_caustic(start, aim, reach, lamp_point, parallel, hero_ch);
                } else {
                    continue;
                }
            }
            through *= pt_fog_lets(start, aim, reach);
            let f = pt_toward(q, aim);
            var weight = 1.0;
            if (chance > 0.0 && !last) {
                weight = pt_power(chance, f.chance);
            }
            let sc = throughput * arrives * through * (nol * weight);
            let dc = select(vec3<f32>(0.0), sc * f.diffuse, (flags & FLAG_DIFFUSE) != 0u);
            let sp = select(vec3<f32>(0.0), sc * f.specular, (flags & FLAG_SPECULAR) != 0u);
            radiance += dc + sp;
            pt_mixes(channel, dc + sp);
            if (first_lobe == 0u) {
                diffuse_aov += dc;
                specular_aov += sp;
            } else if (first_lobe == 1u) {
                diffuse_aov += dc + sp;
            } else {
                specular_aov += dc + sp;
            }
        }
        if (PT_LINKS) {
            pt_blockers = PT_EVERY_CLASS;
        }
        if (last) {
            break;
        }

        // The next direction: from one of the lobes — the varnish, the
        // specular, the diffuse — chosen by how much each reflects; and
        // weighted by the whole BRDF over the whole mixture's chance of
        // going there. The same BRDF the lamps are shaded with, so the light
        // that comes by bounces is coupled, compensated and layered exactly
        // as the light that comes straight is.
        var next = vec3<f32>(0.0);
        let lobe = pt_random();
        let chose_spec = lobe < q.lobes.x + q.lobes.y;
        if (chose_spec) {
            // Bounded VNDF GGX: a visible half vector from the distribution —
            // the varnish's or the surface's — and the mirror of the view.
            var alpha = vec2<f32>(q.brdf.alpha);
            var frame = q.frame;
            if (lobe < q.lobes.x) {
                alpha = vec2<f32>(q.brdf.coat_alpha);
            } else if (q.brdf.stretch.on) {
                alpha = vec2<f32>(q.brdf.stretch.at, q.brdf.stretch.ab);
                frame = mat3x3<f32>(q.brdf.stretch.along, q.brdf.stretch.across, n);
            }
            let v_local = vec3<f32>(dot(frame[0], v), dot(frame[1], v), max(dot(n, v), 1e-4));
            next = reflect(-v, normalize(frame * pt_vndf_local(v_local, alpha.x, alpha.y, true)));
        } else {
            let r12 = pt_random2();
            let r1 = r12.x;
            let r = sqrt(r1);
            let phi = 6.2831853 * r12.y;
            next = q.frame * vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(1.0 - r1, 0.0)));
        }
        if (first_lobe == 0u) {
            first_lobe = select(1u, 2u, chose_spec);
        }
        next = normalize(next);
        let nol = dot(n, next);
        if (nol <= 0.0 || dot(next, geometric) <= 0.0) {
            break;
        }
        let f = pt_toward(q, next);
        if (!(f.chance > 0.0)) {
            break;
        }
        throughput *= (f.diffuse + f.specular) * nol / f.chance;
        diffused = pack4x8unorm(vec4<f32>(f.diffuse / max(f.diffuse + f.specular, vec3<f32>(1e-20)), 0.0));
        last_pdf = f.chance;
        narrowest = min(narrowest, f.chance);
        widens = max(widens, PT_BLUR * inverseSqrt(PI * f.chance));
        prev_hit_geo = geometric;
        // Paths that carry little are ended, the survivors made heavier so the
        // sum stays right. By the root of what they carry and not before the
        // fourth: ended sooner, a room lit round corners is the noisier by
        // more than the time it saves.
        if (bounce >= 4u) {
            let keep = clamp(sqrt(max(max(throughput.r, throughput.g), throughput.b)), 0.05, 1.0);
            if (pt_random() >= keep) {
                break;
            }
            throughput /= keep;
        }
        origin = start;
        dir = normalize(next);
        flown = 0.0;
        aimed_dir = dir;
        glassy = false;
    }

    // A sample that came to no number — a sliver of a triangle with no
    // normal to it, a chance that rounded to nothing — would stay in the sum
    // for good, and the pixel black. It counts as one that found no light.
    // How much of what each lamp brought is kept, with the rest.
    var kept = 1.0;
    if (pt_no_number(radiance)) {
        kept = 0.0;
        radiance = vec3<f32>(0.0);
        direct = vec3<f32>(0.0);
        diffuse_aov = vec3<f32>(0.0);
        specular_aov = vec3<f32>(0.0);
        emission_aov = vec3<f32>(0.0);
    }
    if (pt_no_number(first_normal)) {
        first_normal = vec3<f32>(0.0);
    }
    // A rare path that found a small bright light through a mirror would
    // stand out as a single white pixel for hundreds of samples. Capped, at
    // a level only such paths reach.
    let l = pt_luminance(radiance);
    let cap = 1e5;
    if (l > cap) {
        let s_cap = cap / l;
        kept *= s_cap;
        radiance *= s_cap;
        diffuse_aov *= s_cap;
        specular_aov *= s_cap;
        emission_aov *= s_cap;
    }
    // Fireflies. A rare path into a small bright light is real light, but one
    // sample of it is hundreds of times what the pixel gets otherwise, and
    // stands as a white speck until hundreds more are in. So no one path that
    // came by bounces brings the pixel up by more than white is, nor by more
    // than all it has; the direct light is never held.
    //
    // Both grow with the samples, so what is held back comes to nothing as
    // they come in. A multiple of the pixel's mean, which does not grow, is
    // what a wall lit by a patch of sun across the room lost its light by:
    // the longer it was traced, the darker it was.
    if (direct.x < 0.0) {
        direct = radiance;
    }
    // What the pixel has so far: read here, and not kept from the start for
    // the whole of the path.
    var before = vec4<f32>(0.0);
    var before_stats = vec4<f32>(0.0);
    if (pt.sample > 1u) {
        before = pt_sum[pixel * 2u];
        before_stats = pt_sum[pixel * 2u + 1u];
    }
    let came_by_bounces = max(radiance - direct, vec3<f32>(0.0));
    let most = max(pt_luminance(before.rgb), pt.lens.z * max(before.w, 32.0));
    let li = pt_luminance(came_by_bounces);
    if (li > most) {
        let clamped = direct + came_by_bounces * (most / li);
        let ratio = clamp(pt_luminance(clamped) / max(pt_luminance(radiance), 1e-6), 0.0, 1.0);
        radiance = clamped;
        kept *= ratio;
        diffuse_aov *= ratio;
        specular_aov *= ratio;
        emission_aov *= ratio;
    }
    if (PT_MIXER && pt.turn.y > 0u) {
        let behind = pt.size.x * pt.size.y * PT_AUX_STRIDE + pixel * pt.turn.y;
        for (var c = 0u; c < min(pt.turn.y, PT_CHANNELS); c = c + 1u) {
            var light = vec3<f32>(0.0);
            if (kept > 0.0) {
                light = pt_mix[c] * kept;
            }
            if (pt.sample > 1u) {
                light += pt_aux[behind + c].rgb;
            }
            pt_aux[behind + c] = vec4<f32>(light, 0.0);
        }
    }
    let rl = pt_luminance(radiance);
    let sample = vec4<f32>(radiance, 1.0);
    let stats = vec4<f32>(first_albedo, rl * rl);
    // The first hit, for the next view to find this pixel by, and primary-hit
    // coverage alpha + accumulated shading normal + Multi-AOVs into `pt_aux`
    // (stride `PT_AUX_STRIDE = 6u`).
    let abase = pixel * PT_AUX_STRIDE;
    let hit_alpha = select(select(0.0, 1.0, met_surface), coverage_alpha, coverage_alpha >= 0.0);
    if (pt.sample <= 1u) {
        pt_aux[abase] = first_at;
        pt_aux[abase + 1u] = vec4<f32>(first_normal, hit_alpha);
        pt_aux[abase + 2u] = pt_carried(first_at, first_normal);
        pt_aux[abase + 3u] = vec4<f32>(diffuse_aov, f32(first_mat_id));
        pt_aux[abase + 4u] = vec4<f32>(specular_aov, f32(first_mesh));
        pt_aux[abase + 5u] = vec4<f32>(emission_aov, 0.0);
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
        let mesh_out = select(prev_spec.w, f32(first_mesh), first_mesh > 0u);
        pt_aux[abase + 1u] = vec4<f32>(prev_aux1.xyz + first_normal, prev_aux1.w + hit_alpha);
        pt_aux[abase + 3u] = vec4<f32>(prev_diff.rgb + diffuse_aov, mat_out);
        pt_aux[abase + 4u] = vec4<f32>(prev_spec.rgb + specular_aov, mesh_out);
        pt_aux[abase + 5u] = vec4<f32>(prev_emit.rgb + emission_aov, 0.0);
        pt_sum[pixel * 2u] = before + sample;
        pt_sum[pixel * 2u + 1u] = before_stats + stats;
    }
}
