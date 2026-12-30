// Screen-space reflections for the rendered view.
//
// The rendered pass writes, beside its light, three things per pixel: the
// normal and roughness; how much of the light arriving along the mirror
// direction the surface sends back (its specular share); and how much of that
// it already sent back from the environment. Here a ray leaves each pixel
// along the mirror direction and is followed over the picture as the straight
// line it is there; where it goes through something that is drawn, the
// environment's reflection is swapped for that thing's light. Swapped, not
// added: the picture already holds the sky in a metal floor, and adding the
// cube on top would make the floor twice as bright where the cube is.
//
// What the screen does not hold — behind the camera, off the edge, behind
// something — keeps the environment's reflection, faded in rather than cut.
// Very rough surfaces keep it too: what they reflect has no shape left. One
// less rough spreads its rays, each pixel and each frame of a still view its
// own way, and is smoothed as it is laid over the picture.

struct Params {
    projection: mat4x4<f32>,
    inverse_projection: mat4x4<f32>,
    // World (eye-relative) to view: the camera's rotation.
    view: mat4x4<f32>,
    region: vec2<f32>,
    // How far a ray may go, in view units.
    reach: f32,
    // Which frame of a still view's average this is.
    seed: f32,
};

@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var surface: texture_2d<f32>;
@group(0) @binding(3) var share: texture_2d<f32>;
@group(0) @binding(4) var environment: texture_2d<f32>;
@group(0) @binding(5) var<uniform> params: Params;
// What was traced, for the pass that lays it over the picture.
@group(0) @binding(6) var reflections: texture_2d<f32>;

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

// Where a point lands on the picture, in pixels, and how deep it is there: the
// clip w, which divides everything that is straight in space into something
// straight on the picture.
fn to_pixel(p: vec3<f32>) -> vec3<f32> {
    let clip = params.projection * vec4<f32>(p, 1.0);
    let ndc = clip.xy / clip.w;
    return vec3<f32>((ndc.x * 0.5 + 0.5) * params.region.x, (0.5 - ndc.y * 0.5) * params.region.y, clip.w);
}

// How near what is drawn at a pixel is: its view z, which grows toward the
// eye. Nothing drawn is as far off as can be.
fn nearness(px: vec2<f32>) -> f32 {
    let p = clamp(vec2<i32>(px), vec2<i32>(0), vec2<i32>(params.region) - 1);
    let d = textureLoad(depth, p, 0);
    if (d <= 0.0) {
        return -1e30;
    }
    let m = params.inverse_projection;
    return (m[2].z * d + m[3].z) / (m[2].w * d + m[3].w);
}

// A ray, and the straight line it is on the picture.
struct Ray {
    origin: vec3<f32>,
    along: vec3<f32>,
    // How far it goes in space.
    reach: f32,
    // Its first pixel, and how far its last is from it.
    start: vec2<f32>,
    across: vec2<f32>,
    // One over the clip w at either end, which is straight on the picture.
    k0: f32,
    k1: f32,
};

// How far along in space the ray is, a share `s` of its way over the picture.
fn along_at(ray: Ray, s: f32) -> f32 {
    return ray.reach * s * ray.k1 / mix(ray.k0, ray.k1, s);
}

// Whether the ray is behind what is drawn where it is on the picture.
fn is_behind(ray: Ray, s: f32) -> bool {
    return ray.origin.z + ray.along.z * along_at(ray, s) < nearness(ray.start + ray.across * s);
}

// Where the ray goes through the surface drawn at `there`, taken as going on
// flat past its edges: through from its front, and between `lo` and `hi`
// along the ray. Negative when it does not.
//
// This is what tells a surface that is met from one that only hides the ray:
// the ray passes behind both, but only goes through one. A surface does not
// meet its own rays either way: a flat one they leave, and a round one lies
// behind the plane of every other point of it.
fn meets(ray: Ray, there: vec3<f32>, n: vec3<f32>, lo: f32, hi: f32) -> f32 {
    let toward = -dot(ray.along, n);
    let over = dot(ray.origin - there, n);
    if (toward <= 1e-3 || over <= 0.0) {
        return -1.0;
    }
    let t = over / toward;
    let slack = (hi - lo) * 0.5 + 0.004 * abs(there.z);
    return select(-1.0, t, t > lo - slack && t < hi + slack);
}

// The normal of what is drawn at a pixel, in view space.
fn normal_at(px: vec2<f32>) -> vec3<f32> {
    let p = clamp(vec2<i32>(px), vec2<i32>(0), vec2<i32>(params.region) - 1);
    return (params.view * vec4<f32>(textureLoad(surface, p, 0).xyz, 0.0)).xyz;
}

@fragment
fn ssr_trace(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(position.xy);
    let info = textureLoad(surface, px, 0);
    let roughness = info.a;
    // Nothing drawn here, or too rough for what is reflected to have a shape.
    if (dot(info.xyz, info.xyz) < 0.5 || roughness > 0.85) {
        return vec4<f32>(0.0);
    }
    let here = view_at(px);
    if (here.w == 0.0) {
        return vec4<f32>(0.0);
    }
    let flat_view = params.projection[2][3] == 0.0;
    let n = normalize((params.view * vec4<f32>(info.xyz, 0.0)).xyz);
    let size = select(abs(here.z), params.reach * 0.5, flat_view);
    let p = here.xyz + n * (0.0005 * size);
    let v = select(normalize(p), vec3<f32>(0.0, 0.0, -1.0), flat_view);

    // Three numbers a pixel and a frame, each its own: two turn the mirror
    // for a rough surface, one moves the steps. Over the frames of a still
    // view they fill the cube evenly (Roberts' R3 sequence).
    let h = fract(vec3<f32>(
        52.9829189 * fract(dot(position.xy, vec2<f32>(0.06711056, 0.00583715))),
        52.9829189 * fract(dot(position.xy + 47.0, vec2<f32>(0.00583715, 0.06711056))),
        52.9829189 * fract(dot(position.xy + 113.0, vec2<f32>(0.06711056, 0.00583715))),
    ) + params.seed * vec3<f32>(0.8191725, 0.6710436, 0.5497005));
    var trace_n = n;
    let a = roughness * roughness * 0.45;
    if roughness > 0.04 {
        let up_ref = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.z) > 0.95);
        let t_x = normalize(cross(up_ref, n));
        let t_y = cross(n, t_x);
        let phi = 6.2831853 * h.y;
        // Without the last tenth of the spread, which is a few rays going
        // far off the others and a dot for each.
        let u = h.x * 0.9;
        let cos_theta = sqrt((1.0 - u) / max(1.0 + (a * a - 1.0) * u, 1e-4));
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
    // Toward the eye it would meet the far side of things, which is not drawn.
    let away = 1.0 - smoothstep(0.3, 0.75, r.z);
    if (dot(r, n) <= 0.0 || away <= 0.0) {
        return vec4<f32>(0.0);
    }

    // The ray as a line on the picture (McGuire and Mara, "Efficient GPU
    // Screen-Space Ray Tracing", 2014): up to where it would pass the eye,
    // and no further than the picture's edge.
    var ray: Ray;
    ray.origin = p;
    ray.along = r;
    ray.reach = params.reach;
    if (!flat_view && r.z > 0.0) {
        ray.reach = min(ray.reach, 0.95 * abs(p.z) / r.z);
    }
    let first = to_pixel(p);
    let last = to_pixel(p + r * ray.reach);
    ray.start = first.xy;
    ray.across = last.xy - first.xy;
    ray.k0 = 1.0 / first.z;
    ray.k1 = 1.0 / last.z;
    let ahead = select(-ray.start, params.region - ray.start, ray.across > vec2<f32>(0.0));
    let room = ahead / select(vec2<f32>(1e-6), ray.across, abs(ray.across) > vec2<f32>(1e-6));
    let whole = max(length(ray.across), 1e-3);
    let end = min(min(abs(room.x), abs(room.y)), 1.0) * whole;

    const STEPS: i32 = 48;
    var hit = -1.0;
    var hit_t = 0.0;
    // The last place the ray was seen in front of everything.
    var seen_s = 0.0;
    var seen_t = 0.0;
    // What hides it, once something does.
    var hidden = false;
    var cover = vec3<f32>(0.0);
    // A ray that goes away from the eye and in behind an edge is inside what
    // the edge is of, which is taken to be a tenth as thick as it is far.
    let thick = 0.1 * size * (1.0 - smoothstep(0.0, 0.2, r.z));
    for (var i = 0; i < STEPS; i++) {
        // Close together at first, where what is reflected is near and sharp,
        // and never closer than the pixels.
        let i_f = f32(i) + h.z;
        let u = i_f / f32(STEPS);
        let x = max(i_f + 1.0, end * u * sqrt(u));
        if (x >= end) {
            break;
        }
        let s = x / whole;
        let t = along_at(ray, s);
        if (!is_behind(ray, s)) {
            seen_s = s;
            seen_t = t;
            hidden = false;
            continue;
        }
        if (!hidden) {
            // Behind something since the last step: to within a pixel of
            // where it went.
            var lo = seen_s;
            var hi = s;
            for (var k = 0; k < 6 && (hi - lo) * whole > 0.75; k++) {
                let mid = 0.5 * (lo + hi);
                if (is_behind(ray, mid)) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let hi_px = ray.start + ray.across * hi;
            let there = view_at(vec2<i32>(hi_px)).xyz;
            let n_there = normal_at(hi_px);
            // Met if it is only just behind it, as near as the surface's own
            // slope from one pixel to the next lets that be told; behind an
            // edge it is any way off.
            let t_hi = along_at(ray, hi);
            let gap = there.z - (ray.origin.z + ray.along.z * t_hi);
            let slope = min(abs(nearness(hi_px + ray.across / whole) - there.z), 0.05 * size);
            let step_z = abs(ray.along.z) * (t_hi - along_at(ray, lo));
            let near = 2.0 * (slope + step_z) + thick;
            let met = meets(ray, there, n_there, seen_t, t);
            if (met >= 0.0 && gap < near) {
                hit = hi;
                hit_t = met;
                break;
            }
            hidden = true;
            cover = there;
        }
        // Out of sight. What is drawn here may still be what it met there: a
        // floor that goes on behind what stands on it.
        let here_px = ray.start + ray.across * s;
        let there = view_at(vec2<i32>(here_px)).xyz;
        let n_there = normal_at(here_px);
        if (dot(cover - there, n_there) > 0.002 * size) {
            let met = meets(ray, there, n_there, seen_t, t);
            if (met >= 0.0) {
                hit = s;
                hit_t = met;
                break;
            }
        }
        cover = there;
    }
    if (hit < 0.0) {
        return vec4<f32>(0.0);
    }
    let at = ray.start + ray.across * hit;
    let edge = min(min(at.x, params.region.x - at.x), min(at.y, params.region.y - at.y));
    var confidence = clamp(edge / (0.08 * min(params.region.x, params.region.y)), 0.0, 1.0);
    confidence *= 1.0 - smoothstep(0.6, 1.0, hit_t / params.reach);
    confidence *= 1.0 - smoothstep(0.55, 0.85, roughness);
    confidence *= away;

    // A few of the pixels about it for a rough surface, as wide as half the
    // cone its rays spread in, so fewer frames are needed for a smooth one.
    let max_px = vec2<i32>(params.region) - vec2<i32>(1);
    let cone_r = clamp(a * hit * whole, 0.0, 10.0);
    var seen = textureLoad(picture, clamp(vec2<i32>(at), vec2<i32>(0), max_px), 0).rgb;
    if cone_r > 0.5 {
        let hit_z = nearness(at);
        var sum = seen;
        var w_sum = 1.0;
        let base_ang = h.y * 6.2831853;
        for (var k = 0; k < 4; k++) {
            let ang = base_ang + f32(k) * 1.5707963;
            let tap = at + vec2<f32>(cos(ang), sin(ang)) * cone_r;
            let dz = abs(nearness(tap) - hit_z);
            let w = 1.0 / (1.0 + dz / (0.02 * size));
            sum += textureLoad(picture, clamp(vec2<i32>(tap), vec2<i32>(0), max_px), 0).rgb * w;
            w_sum += w;
        }
        seen = sum / w_sum;
    }
    let weight = textureLoad(share, px, 0).rgb;
    let sky = textureLoad(environment, px, 0).rgb;
    return vec4<f32>((weight * seen - sky) * confidence, 0.0);
}

// The reflections as they are laid over the picture. A rough surface's rays
// go each their own way, so each pixel there is averaged with those about it
// that are of the same surface: three by three of them have the numbers the
// rays were turned by spread out evenly between them.
@fragment
fn ssr_composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(position.xy);
    let own = textureLoad(reflections, px, 0).rgb;
    let info = textureLoad(surface, px, 0);
    if (dot(info.xyz, info.xyz) < 0.5 || info.a <= 0.04 || info.a > 0.85) {
        return vec4<f32>(own, 0.0);
    }
    let here = view_at(px).xyz;
    let n = (params.view * vec4<f32>(info.xyz, 0.0)).xyz;
    let near = 0.002 * select(abs(here.z), params.reach * 0.5, params.projection[2][3] == 0.0);
    let last = vec2<i32>(params.region) - 1;
    var sum = own;
    var count = 1.0;
    for (var i = 0; i < 9; i++) {
        let to = vec2<i32>(i % 3 - 1, i / 3 - 1);
        let p = px + to;
        if (i == 4 || any(p < vec2<i32>(0)) || any(p > last)) {
            continue;
        }
        let other = textureLoad(surface, p, 0);
        let off = abs(dot(view_at(p).xyz - here, n));
        if (dot(other.xyz, info.xyz) > 0.95 && abs(other.a - info.a) < 0.05 && off < near) {
            sum += textureLoad(reflections, p, 0).rgb;
            count += 1.0;
        }
    }
    return vec4<f32>(sum / count, 0.0);
}
