// The fog in the rasterised view: what of the picture gets through it, and the
// light that falls into it on the way to the eye.
//
// Over the lit picture, by its depth. Each lamp that reaches the square of the
// screen is looked at in a few places along the ray, its shadow map asked at
// each: so a beam through a window is seen, and what stands in it cuts it. The
// places differ from pixel to pixel and from frame to frame, and a still
// view's average smooths them. The light of the surroundings is taken for the
// same from every side.

struct FogVertex {
    @builtin(position) clip: vec4<f32>,
}

@vertex
fn fog_vertex(@builtin(vertex_index) i: u32) -> FogVertex {
    var out: FogVertex;
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    out.clip = vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

/// How many places all the lamps of a pixel are looked at in together, and one
/// of them at least and at most.
const FOG_PLACES: u32 = 48u;
const FOG_FEWEST: u32 = 3u;
const FOG_MOST: u32 = 16u;

/// Whether light `i` gets to a place in the air: one look at its map.
fn fog_unshaded(i: u32, light: Light, at: vec3<f32>) -> f32 {
    if shadows[i].params.w == 0.0 {
        return 1.0;
    }
    var face = 0;
    if is_cube(light) {
        face = cube_face(at - light.position.xyz);
    }
    let faces = select(1, 6, light.falloff == FALLOFF_PARALLEL);
    for (var k = 0; k < faces; k = k + 1) {
        let layer = shadows[i].layers[face + k];
        if layer < 0 {
            continue;
        }
        let clip = shadows[i].view_proj[face + k] * vec4<f32>(at, 1.0);
        let ndc = clip.xyz / clip.w;
        if clip.w <= 0.0 || abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0 || ndc.z <= 0.0 {
            continue;
        }
        let size = vec2<f32>(textureDimensions(shadow_maps));
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        let texel = min(vec2<i32>(uv * size), vec2<i32>(size) - vec2<i32>(1, 1));
        let stored = textureLoad(shadow_maps, texel, layer, 0);
        return select(0.0, 1.0, ndc.z + shadows[i].params.z >= stored);
    }
    return 1.0;
}

/// The light a lamp brings to a place in the air, all but its shadow.
fn fog_lamp(light: Light, at: vec3<f32>) -> vec3<f32> {
    var e = illuminance_at(light, at);
    if light.falloff == FALLOFF_PARALLEL {
        return e;
    }
    let away = at - light.position.xyz;
    let far2 = max(dot(away, away), 1e-8);
    // No brighter near it than its own face is.
    let near2 = light.position.w * light.position.w;
    e *= min(far2 / max(near2, 1e-8), 1.0);
    if is_face(light) {
        let c = max(dot(away, light.direction.xyz) * inverseSqrt(far2), 0.0);
        let aside = sqrt(max(1.0 - c * c, 0.0)) / max(c, 1e-6);
        return e * (c * max(1.0 - light.direction.w * aside, 0.0));
    }
    return e * slide_lets(light, at, 0.0);
}

@fragment
fn fog_fragment(in: FogVertex) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(in.clip.xy);
    let region = vec2<f32>(shading.region);
    let ndc = vec2<f32>(in.clip.x / region.x * 2.0 - 1.0, 1.0 - in.clip.y / region.y * 2.0);
    let near = shading.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let mid = shading.inv_view_proj * vec4<f32>(ndc, 0.5, 1.0);
    let begins = near.xyz / near.w;
    let dir = normalize(mid.xyz / mid.w - begins);
    let depth = textureLoad(contact_depth, vec2<i32>(pixel), 0);
    var reach = FOG_FAR;
    if depth > 0.0 {
        let seen = shading.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
        reach = max(dot(seen.xyz / seen.w - begins, dir), 0.0);
    }
    let through = exp(-fog_depth(begins, dir, reach));
    let part = 1.0 - through;
    if part <= 1e-5 {
        discard;
    }
    // The mean of what is all round, which is the irradiance's first number.
    var lit = shading.world.rgb;
    if shading.world.w > 0.0 {
        lit = max(shading.sh9[0].rgb, vec3<f32>(0.0)) * (0.2820948 / PI_SHADING) * shading.environment.w;
    }
    lit *= part;

    light_class = 0u;
    let base = tile_of(pixel) * (shading.tile_capacity + 1u);
    let here = min(tile_lights[base], shading.tile_capacity);
    let places = clamp(FOG_PLACES / max(here, 1u), FOG_FEWEST, FOG_MOST);
    let grain = fract(52.9829189 * fract(0.06711056 * f32(pixel.x) + 0.00583715 * f32(pixel.y)));
    for (var slot = 0u; slot < here; slot = slot + 1u) {
        let i = tile_lights[base + 1u + slot];
        if !lights_this(i) {
            continue;
        }
        let light = light_at(i);
        let casts = casts_shadow(light);
        let shift = fract(grain + f32(slot) * 0.618034 + shading.flags.z * 0.7548777);
        let parallel = light.falloff == FALLOFF_PARALLEL;
        let angle = fog_angle(light.position.xyz - begins, dir, reach, light.position.w);
        var sum = vec3<f32>(0.0);
        for (var n = 0u; n < places; n = n + 1u) {
            let u = (f32(n) + shift) / f32(places);
            // Where, and how much each metre there counts for.
            var t = 0.0;
            var counts = part;
            if parallel {
                t = min(fog_free(begins, dir, -log(max(1.0 - u * part, 1e-7))), reach);
            } else {
                let place = fog_place(angle, u, reach);
                t = place.x;
                let x = begins + dir * t;
                counts = place.y * shading.fog.x * fog_thick(x.z) * exp(-fog_depth(begins, dir, t));
            }
            if counts <= 0.0 {
                continue;
            }
            let at = begins + dir * t;
            var e = fog_lamp(light, at);
            if all(e <= vec3<f32>(0.0)) {
                continue;
            }
            if casts {
                e *= fog_unshaded(i, light, at);
            }
            let to_light = direction_to(light, at);
            var far = FOG_FAR;
            if !parallel {
                far = length(light.position.xyz - at);
            }
            sum += e * (counts * fog_sends(dot(dir, to_light)) * exp(-fog_depth(at, to_light, far)));
        }
        lit += sum / f32(places);
    }
    return vec4<f32>(lit * shading.fog_color.rgb, through);
}
