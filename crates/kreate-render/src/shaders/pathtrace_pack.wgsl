// What the samples have gathered, laid out as a denoiser takes it, and a
// denoised picture handed on to the next view. See `pathtrace/clean.rs`.

struct Pack {
    size: vec2<u32>,
    // The background is left out of the picture (1) or part of it (0).
    transparent: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> pack: Pack;
@group(0) @binding(1) var<storage, read> sum: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> aux: array<vec4<f32>>;
// Every pixel's light, then every pixel's first colour, then every pixel's
// first normal: three floats each, with nothing in between.
@group(0) @binding(3) var<storage, read_write> tight: array<f32>;

fn put(at: u32, v: vec3<f32>) {
    tight[at * 3u] = v.x;
    tight[at * 3u + 1u] = v.y;
    tight[at * 3u + 2u] = v.z;
}

@compute @workgroup_size(8, 8)
fn pack_picture(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= pack.size.x || id.y >= pack.size.y) {
        return;
    }
    let p = id.y * pack.size.x + id.x;
    let n = pack.size.x * pack.size.y;
    let s = sum[p * 2u];
    let first = aux[p * 6u + 1u];
    // The mean as `pathtrace_resolve.wgsl` shows it.
    var light = vec3<f32>(0.0);
    if (pack.transparent != 0u) {
        if (first.w > 1e-4) {
            light = s.rgb / first.w;
        }
    } else {
        let c = aux[p * 6u + 2u];
        let k = max(c.w - s.w, 0.0);
        light = (s.rgb + c.rgb * k) / max(s.w + k, 1.0);
    }
    put(p, light);
    // White where a path met nothing: the light is all there is to see.
    var colour = vec3<f32>(1.0);
    if (s.w > 0.0) {
        colour = sum[p * 2u + 1u].rgb / s.w;
    }
    put(n + p, colour);
    var normal = vec3<f32>(0.0);
    let long = length(first.xyz);
    if (long > 1e-6) {
        normal = first.xyz / long;
    }
    put(2u * n + p, normal);
}

// The view before, its sums first and then its guides, as the tracer carries
// a moved view's light over; and what a denoiser made of its light.
@group(0) @binding(4) var<storage, read_write> before: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> cleaned: array<f32>;

// The denoised light in the place of the grainy, for as many samples as that
// stood for: a view set moving starts from the picture it was showing.
@compute @workgroup_size(8, 8)
fn hand_on(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= pack.size.x || id.y >= pack.size.y) {
        return;
    }
    let p = id.y * pack.size.x + id.x;
    let n = pack.size.x * pack.size.y;
    let carried = n * 2u + p * 6u + 2u;
    let weight = max(before[p * 2u].w, before[carried].w);
    let light = vec3<f32>(cleaned[p * 3u], cleaned[p * 3u + 1u], cleaned[p * 3u + 2u]);
    before[p * 2u] = vec4<f32>(light * weight, weight);
    before[carried] = vec4<f32>(0.0);
}
