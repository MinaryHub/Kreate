// The display transform, on the GPU.
//
// A line-for-line mirror of `kreate_math::agx`, and the two are held together
// by a device test rather than by discipline — the same arrangement as the
// octahedral normal encoding, and for the same reason: two implementations of
// one formula drift, and the drift shows up as "the viewport and the render
// disagree", which §5's second risk says is a bug report that recurs forever.
//
// Everything about *why* is in the Rust module. What is here is the translation
// and the two things that are specific to WGSL.
//
// # Why the matrices are written out as dot products
//
// WGSL's `mat3x3` is column-major and the published AgX constants are quoted
// column-major too, so `mat3x3<f32>(vec3(...), vec3(...), vec3(...))` happens
// to be right — and is right for a reason nobody reading it can check. A
// transposed colour matrix is still a plausible colour matrix: it produces a
// picture, with a cast. Written as explicit rows, the numbers here can be
// compared against the Rust ones by eye, which is what a mirror needs.
//
// # Why a resolve pass rather than a line in the fragment shader
//
// The display transform belongs at the *end*, once, on a linear image. Doing
// it per-fragment would apply it before blending, and blending two
// display-referred colours is not blending light — which is exactly the bug
// §2.1 records as "the viewport composited seven times too dark". A separate
// pass also gives the progressive accumulation of §2.5 the shape it needs:
// accumulate in linear, resolve for the screen.
//
// When the forward path does need it inline, this file's functions are
// concatenated into that shader's source. There is no `#import` in this build
// (no `naga_oil` in the render crate), and inventing one for a single function
// would be a build step to maintain.

const MIN_EV: f32 = -12.47393;
const MAX_EV: f32 = 4.026069;

// Rec.709 linear to Rec.2020 linear, by rows. See the Rust module: derived
// from the primaries rather than copied, because the published rounded forms
// are not exact inverses and a grey with a blue cast is what that costs.
const R709_TO_R2020_0 = vec3<f32>(0.6274039, 0.32928304, 0.043313066);
const R709_TO_R2020_1 = vec3<f32>(0.06909729, 0.9195404, 0.011362316);
const R709_TO_R2020_2 = vec3<f32>(0.016391439, 0.08801331, 0.89559525);

const R2020_TO_R709_0 = vec3<f32>(1.660491, -0.58764114, -0.072849864);
const R2020_TO_R709_1 = vec3<f32>(-0.124550475, 1.1328999, -0.008349423);
const R2020_TO_R709_2 = vec3<f32>(-0.018150763, -0.1005789, 1.1187297);

// The inset: the reason for choosing AgX. Rotates the primaries inward before
// the curve so a channel about to be crushed pulls the others up with it, and
// the colour desaturates toward white instead of changing hue. Every row sums
// to one, which is what keeps a neutral grey neutral.
const INSET_0 = vec3<f32>(0.85662715, 0.09512124, 0.048251606);
const INSET_1 = vec3<f32>(0.13731897, 0.761242, 0.10143904);
const INSET_2 = vec3<f32>(0.11189821, 0.07679942, 0.8113024);

// The outset: a *partial* inverse, so the midtones get their saturation back
// and the highlights do not.
const OUTSET_0 = vec3<f32>(1.1271006, -0.11060664, -0.01649394);
const OUTSET_1 = vec3<f32>(-0.14132976, 1.1578237, -0.01649394);
const OUTSET_2 = vec3<f32>(-0.14132976, -0.11060664, 1.2519364);

// Which view transform. Matches `kreate_math::ViewTransform`'s order, and
// that order is the wire format between the two implementations — a `u32`
// because a uniform block has no enums.
const VIEW_AGX: u32 = 0u;
const VIEW_STANDARD: u32 = 1u;
const VIEW_AGX_PUNCHY: u32 = 2u;
const VIEW_AGX_HIGH_CONTRAST: u32 = 3u;
const VIEW_KHRONOS_PBR_NEUTRAL: u32 = 4u;
const VIEW_ACES2: u32 = 5u;

// Blender's Punchy and High-Contrast looks, as `kreate_math::agx` applies them.
const PUNCHY_POWER: f32 = 1.35;
const PUNCHY_SATURATION: f32 = 1.4;
const HIGH_CONTRAST_POWER: f32 = 1.55;
const HIGH_CONTRAST_SATURATION: f32 = 1.25;

const ACES_IN_0 = vec3<f32>(0.59719, 0.35458, 0.04823);
const ACES_IN_1 = vec3<f32>(0.07600, 0.90834, 0.01566);
const ACES_IN_2 = vec3<f32>(0.02840, 0.13383, 0.83777);

const ACES_OUT_0 = vec3<f32>(1.60475, -0.53108, -0.07367);
const ACES_OUT_1 = vec3<f32>(-0.10208, 1.10813, -0.00605);
const ACES_OUT_2 = vec3<f32>(-0.00327, -0.07276, 1.07602);

struct Display {
    /// Stops. The picture's exposure, not a light's — see the Rust module.
    exposure: f32,
    view: u32,
    /// How many colours to resolve. Checked per invocation, because a
    /// dispatch is rounded up to whole workgroups and the tail must not write
    /// past the buffer.
    count: u32,
    _pad: u32,
    /// The white balance: what each channel is times besides.
    white: vec4<f32>,
}

fn row3(r0: vec3<f32>, r1: vec3<f32>, r2: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(r0, v), dot(r1, v), dot(r2, v));
}

fn nonneg(v: f32) -> f32 {
    if v > 0.0 {
        return v;
    }
    return 0.0;
}

fn nonneg3(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(nonneg(v.x), nonneg(v.y), nonneg(v.z));
}

fn contrast(x: f32) -> f32 {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x
        + 0.4298 * x2 + 0.1191 * x - 0.00232;
}

fn apply_look(c: vec3<f32>, power: f32, saturation: f32) -> vec3<f32> {
    let p = pow(nonneg3(c), vec3<f32>(power));
    let luma = dot(p, vec3<f32>(0.2126, 0.7152, 0.0722));
    return vec3<f32>(luma) + saturation * (p - vec3<f32>(luma));
}

fn agx_look(color: vec3<f32>, power: f32, saturation: f32) -> vec3<f32> {
    var c = row3(R709_TO_R2020_0, R709_TO_R2020_1, R709_TO_R2020_2, color);
    c = nonneg3(c);
    c = row3(INSET_0, INSET_1, INSET_2, c);

    let range = MAX_EV - MIN_EV;
    c = vec3<f32>(
        log2(max(c.x, 1e-10)),
        log2(max(c.y, 1e-10)),
        log2(max(c.z, 1e-10)),
    );
    c = clamp((c - vec3<f32>(MIN_EV)) / vec3<f32>(range), vec3<f32>(0.0), vec3<f32>(1.0));
    c = vec3<f32>(contrast(c.x), contrast(c.y), contrast(c.z));
    if power != 1.0 || saturation != 1.0 {
        c = apply_look(c, power, saturation);
    }

    c = row3(OUTSET_0, OUTSET_1, OUTSET_2, c);
    c = pow(nonneg3(c), vec3<f32>(2.2)); // srgb-exempt: AgX's own encoding, not sRGB
    return row3(R2020_TO_R709_0, R2020_TO_R709_1, R2020_TO_R709_2, c);
}

fn khronos_pbr_neutral(color: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.76;
    let desaturation = 0.15;
    let x = min(color.x, min(color.y, color.z));
    var offset = 0.04;
    if x < 0.08 {
        offset = x - 6.25 * x * x;
    }
    var c = color - vec3<f32>(offset);
    let peak = max(c.x, max(c.y, c.z));
    if peak < start_compression {
        return c;
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    c = c * (new_peak / peak);
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(c, vec3<f32>(new_peak), g);
}

fn aces2_filmic(color: vec3<f32>) -> vec3<f32> {
    let v = row3(ACES_IN_0, ACES_IN_1, ACES_IN_2, color);
    let a = v * (v + vec3<f32>(0.0245786)) - vec3<f32>(0.000090537);
    let b = v * (0.983729 * v + vec3<f32>(0.432951)) + vec3<f32>(0.238081);
    return row3(ACES_OUT_0, ACES_OUT_1, ACES_OUT_2, a / b);
}

fn display_transform(color: vec3<f32>, params: Display) -> vec3<f32> {
    let exposed = nonneg3(color * exp2(params.exposure) * params.white.rgb);
    var display = exposed;
    if params.view == VIEW_AGX {
        display = agx_look(exposed, 1.0, 1.0);
    } else if params.view == VIEW_AGX_PUNCHY {
        display = agx_look(exposed, PUNCHY_POWER, PUNCHY_SATURATION);
    } else if params.view == VIEW_AGX_HIGH_CONTRAST {
        display = agx_look(exposed, HIGH_CONTRAST_POWER, HIGH_CONTRAST_SATURATION);
    } else if params.view == VIEW_KHRONOS_PBR_NEUTRAL {
        display = khronos_pbr_neutral(exposed);
    } else if params.view == VIEW_ACES2 {
        display = aces2_filmic(exposed);
    }
    return clamp(display, vec3<f32>(0.0), vec3<f32>(1.0));
}

// --- the resolve pass ------------------------------------------------------

@group(0) @binding(0) var<storage, read> scene: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> shown: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params: Display;

// --- the screen pass -------------------------------------------------------
//
// The same transform, from a linear HDR texture to whatever the window wants.
// This is what a viewport runs: shade into `Rgba16Float`, then one fullscreen
// pass turns the light into a picture.
//
// `textureLoad` and no sampler. The source is the same size as the target, so
// there is nothing to filter — and a sampler would put the interpolation in
// fixed-function hardware whose rounding the parity test cannot see.

@group(0) @binding(3) var scene_texture: texture_2d<f32>;

/// A triangle that covers the viewport.
///
/// Three vertices and no buffers: the positions come from the vertex index.
/// One oversized triangle rather than two triangles, because the diagonal seam
/// of a quad is a place where two invocations of the same fragment can round
/// differently.
@vertex
fn resolve_vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(index) / 2) * 4.0 - 1.0;
    let y = f32(i32(index) & 1) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn resolve_fragment(@builtin(position) coord: vec4<f32>) -> @location(0) vec4<f32> {
    let source = textureLoad(scene_texture, vec2<i32>(coord.xy), 0);
    // Alpha carried through untouched: it is coverage, not light.
    return vec4<f32>(display_transform(source.rgb, params), source.a);
}

/// The same onto a screen of eight bits a channel: with under a step of
/// noise, so a slow sweep is rounded into grain too fine to see and not
/// into bands. A target that holds more is given the transform as it is.
@fragment
fn resolve_fragment_dithered(@builtin(position) coord: vec4<f32>) -> @location(0) vec4<f32> {
    let source = textureLoad(scene_texture, vec2<i32>(coord.xy), 0);
    return vec4<f32>(dithered(display_transform(source.rgb, params), coord.xy), source.a);
}

/// `colour` with under a step of noise on it, a different speck at every
/// pixel, so that eight bits round a slow sweep — a backdrop from grey to
/// white — into grain too fine to see and not into bands. The step is one
/// of the screen's own, so the noise goes on in its encoding and comes back.
fn dithered(colour: vec3<f32>, at: vec2<f32>) -> vec3<f32> {
    // Two hashes of the pixel, their difference: a triangle about nought.
    let p = vec2<u32>(at);
    var a = p.x * 1973u + p.y * 9277u + 26699u;
    a = (a ^ (a >> 15u)) * 0x2c1b3c6du;
    a = (a ^ (a >> 12u)) * 0x297a2d39u;
    a = a ^ (a >> 15u);
    var b = a * 747796405u + 2891336453u;
    b = (b ^ (b >> 16u)) * 0x7feb352du;
    b = b ^ (b >> 15u);
    let noise = (f32(a >> 8u) - f32(b >> 8u)) / 16777216.0;
    let encoded = pow(nonneg3(colour), vec3<f32>(1.0 / 2.2)); // srgb-exempt: a step's width, not a transfer
    let stepped = clamp(encoded + noise / 255.0, vec3<f32>(0.0), vec3<f32>(1.0));
    return pow(stepped, vec3<f32>(2.2)); // srgb-exempt: the same, undone
}

@compute @workgroup_size(64)
fn resolve(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.count {
        return;
    }
    let source = scene[i];
    // Alpha is carried through untouched. It is a coverage fraction, not
    // light: putting it through a tone curve would make a half-covered edge
    // pixel a different shape of edge.
    shown[i] = vec4<f32>(display_transform(source.rgb, params), source.a);
}
