// Screen-space reflections for the rendered view.
//
// The rendered pass writes, beside its light, three things per pixel: the
// normal and roughness; how much of the light arriving along the mirror
// direction the surface sends back (its specular share); and how much of that
// it already sent back from the environment. Here a ray leaves each pixel
// along the mirror direction and walks the depth buffer; where it meets
// something on screen, the environment's reflection is swapped for that
// thing's light. Swapped, not added: the picture already holds the sky in a
// metal floor, and adding the cube on top would make the floor twice as
// bright where the cube is.
//
// What the screen does not hold — behind the camera, off the edge, behind
// something — keeps the environment's reflection, faded in rather than cut.
// Rough surfaces keep it too: a blurred reflection wants a blur this pass
// does not do.

struct Params {
    projection: mat4x4<f32>,
    inverse_projection: mat4x4<f32>,
    // World (eye-relative) to view: the camera's rotation.
    view: mat4x4<f32>,
    region: vec2<f32>,
    // How far a ray may go, in view units.
    reach: f32,
    // How thick a surface is taken to be behind its depth, in view units.
    thickness: f32,
    // Which frame of a still view's average this is.
    seed: f32,
};

@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var surface: texture_2d<f32>;
@group(0) @binding(3) var share: texture_2d<f32>;
@group(0) @binding(4) var environment: texture_2d<f32>;
@group(0) @binding(5) var<uniform> params: Params;

// The composite binds only this, in a group of its own.
@group(1) @binding(0) var reflections: texture_2d<f32>;

@vertex
fn ssr_vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(index) - 1) * 2.0;
    let y = f32(i32(index & 1u) * 4 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn view_at(px: vec2<i32>) -> vec4<f32> {
    let p = clamp(px, vec2<i32>(0), vec2<i32>(params.region) - 1);
    let d = textureLoad(depth, p, 0);
    if (d <= 0.0) {
        return vec4<f32>(0.0);
    }
    let ndc = vec2<f32>(
        (f32(p.x) + 0.5) / params.region.x * 2.0 - 1.0,
        1.0 - (f32(p.y) + 0.5) / params.region.y * 2.0,
    );
    let h = params.inverse_projection * vec4<f32>(ndc, d, 1.0);
    return vec4<f32>(h.xyz / h.w, 1.0);
}

fn to_pixel(p: vec3<f32>) -> vec3<f32> {
    let clip = params.projection * vec4<f32>(p, 1.0);
    if (clip.w <= 1e-6) {
        return vec3<f32>(-1.0, -1.0, 0.0);
    }
    let ndc = clip.xy / clip.w;
    return vec3<f32>((ndc.x * 0.5 + 0.5) * params.region.x, (0.5 - ndc.y * 0.5) * params.region.y, 1.0);
}

@fragment
fn ssr_trace(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(position.xy);
    let info = textureLoad(surface, px, 0);
    let roughness = info.a;
    // Nothing drawn here, or fully diffuse where screen-space reflection adds little.
    if (dot(info.xyz, info.xyz) < 0.5 || roughness > 0.85) {
        return vec4<f32>(0.0);
    }
    let here = view_at(px);
    if (here.w == 0.0) {
        return vec4<f32>(0.0);
    }
    let n = normalize((params.view * vec4<f32>(info.xyz, 0.0)).xyz);
    let p = here.xyz + n * (0.002 * abs(here.z));
    let start = vec2<f32>(position.xy);
    let v = select(normalize(p), vec3<f32>(0.0, 0.0, -1.0), params.projection[2][3] == 0.0);

    // Temporally jittered GGX micro-normal perturbation so rough surfaces trace
    // a physically spreading cone that converges cleanly under TAA.
    let h1 = fract(52.9829189 * fract(0.06711056 * position.x + 0.00583715 * position.y)
        + params.seed * 0.618034);
    let h2 = fract(52.9829189 * fract(0.03711056 * position.y + 0.00913715 * position.x)
        + params.seed * 0.381966);
    var trace_n = n;
    if roughness > 0.04 {
        let up_ref = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.z) > 0.95);
        let t_x = normalize(cross(up_ref, n));
        let t_y = cross(n, t_x);
        let a = roughness * roughness * 0.45;
        let phi = 6.2831853 * h2;
        let cos_theta = sqrt((1.0 - h1) / max(1.0 + (a * a - 1.0) * h1, 1e-4));
        let sin_theta = sqrt(max(0.0, 1.0 - cos_theta * cos_theta));
        let h_vec = normalize(t_x * (sin_theta * cos(phi)) + t_y * (sin_theta * sin(phi)) + n * cos_theta);
        if dot(h_vec, n) > 0.1 {
            trace_n = h_vec;
        }
    }
    var r = reflect(v, trace_n);
    if (dot(r, n) <= 0.05) {
        r = reflect(v, n);
    }
    if (dot(r, n) <= 0.0) {
        return vec4<f32>(0.0);
    }

    const STEPS: i32 = 48;
    let step = params.reach / f32(STEPS);
    var t = step * (0.5 + h1);
    var hit = vec2<f32>(-1.0);
    var hit_z = 0.0;
    var before = 0.0;
    for (var i = 0; i < STEPS; i++) {
        let q = p + r * t;
        let s = to_pixel(q);
        if (s.z == 0.0 || s.x < 0.0 || s.y < 0.0 || s.x >= params.region.x || s.y >= params.region.y) {
            break;
        }
        let scene = view_at(vec2<i32>(s.xy));
        if (scene.w != 0.0 && q.z < scene.z && scene.z - q.z < params.thickness) {
            var lo = before;
            var hi = t;
            for (var k = 0; k < 5; k++) {
                let mid = 0.5 * (lo + hi);
                let m = p + r * mid;
                let ms = to_pixel(m);
                let mscene = view_at(vec2<i32>(ms.xy));
                if (mscene.w != 0.0 && m.z < mscene.z) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let hit_p = p + r * hi;
            hit = to_pixel(hit_p).xy;
            hit_z = hit_p.z;
            t = hi;
            if (distance(hit, start) < 2.5) {
                hit = vec2<f32>(-1.0);
            }
            break;
        }
        before = t;
        t += step;
    }
    if (hit.x < 0.0) {
        return vec4<f32>(0.0);
    }
    let edge = min(min(hit.x, params.region.x - hit.x), min(hit.y, params.region.y - hit.y));
    var confidence = clamp(edge / (0.08 * min(params.region.x, params.region.y)), 0.0, 1.0);
    confidence *= 1.0 - smoothstep(0.6, 1.0, t / params.reach);
    confidence *= 1.0 - smoothstep(0.55, 0.85, roughness);
    confidence *= 1.0 - smoothstep(0.2, 0.8, r.z);

    // 5-tap depth-aware Vogel gather scaled by roughness & hit distance for frosted reflections.
    let max_px = vec2<i32>(params.region) - vec2<i32>(1);
    let cone_r = roughness * roughness * clamp(t * 2.5, 0.0, 10.0);
    var seen = textureLoad(picture, clamp(vec2<i32>(hit), vec2<i32>(0), max_px), 0).rgb;
    if cone_r > 0.5 {
        var sum = seen;
        var w_sum = 1.0;
        let base_ang = h2 * 6.2831853;
        for (var k = 0; k < 4; k++) {
            let ang = base_ang + f32(k) * 1.5707963;
            let tap_p = clamp(vec2<i32>(hit + vec2<f32>(cos(ang), sin(ang)) * cone_r), vec2<i32>(0), max_px);
            let tap_v = view_at(tap_p);
            let dz = abs(tap_v.z - hit_z);
            let w = select(0.0, 1.0 / (1.0 + dz * 4.0), tap_v.w != 0.0);
            sum += textureLoad(picture, tap_p, 0).rgb * w;
            w_sum += w;
        }
        seen = sum / w_sum;
    }
    let weight = textureLoad(share, px, 0).rgb;
    let sky = textureLoad(environment, px, 0).rgb;
    return vec4<f32>((weight * seen - sky) * confidence, 0.0);
}

@fragment
fn ssr_composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(reflections, vec2<i32>(position.xy), 0).rgb, 0.0);
}
