// A point, its material, and every light in the scene.
//
// The tail of the composed shader: `brdf.wgsl` and `lights.wgsl` are
// concatenated ahead of this, so `brdf_evaluate`, `illuminance_at`, the `dfg`
// table and the `lights` array are all already in scope. See
// `kreate_render::shading::shader_source`.
//
// A mirror of `kreate_render::shading`, held to it by a device test. The loop
// is small and its decisions do not show in a picture, which is precisely why
// they are worth a test: lights add rather than compete, a light can skip a
// lobe, and nothing is clamped because the display transform owns the range.

/// How many lights are live, and what to do with them.
///
/// A count rather than the buffer's length, because the buffer is grown and
/// never shrunk — the slots past the count hold an earlier frame's lights, and
/// a pass looping to the array's length would light the scene from lamps the
/// user deleted.
struct Shading {
    /// How many tiles across the target is. See `kreate_render::tiles`.
    tiles_across: u32,
    /// How many light indices one tile's list can hold.
    tile_capacity: u32,
    /// The drawn region in pixels: where a point projected onto the screen
    /// lands. Zero outside the rendered view.
    region: vec2<u32>,
    /// rgb: the world's radiance, linear. w: nonzero when an environment cube
    /// is bound and this colour is not what lights the scene.
    ///
    /// One colour in every direction, which is what §2.2's flat background is.
    /// It is not a special case of the image path but the *same* one: a uniform
    /// environment irradiates every direction with `πL` and prefilters to `L`
    /// at every roughness, so `ambient_from` takes both as arguments and this
    /// supplies them directly.
    world: vec4<f32>,
    /// x: `cos` of the world's rotation about up, y: `sin` of it.
    /// z: the roughest mip of the environment cube. w: how much light it gives.
    ///
    /// The rotation is applied to the *sampling direction* rather than baked
    /// into the cube, so that dragging the slider costs a rotation per fragment
    /// instead of rebuilding six faces and their mips.
    environment: vec4<f32>,
    /// Irradiance coefficients, with the cosine-lobe factors already folded in.
    /// See `kreate_render::environment::irradiance_sh9`.
    sh9: array<vec4<f32>, 9>,
    /// Turns a clip position back into a world direction, for the background.
    ///
    /// Here rather than in a buffer of the background's own, because it changes
    /// with the camera and so does everything else in this uniform — two
    /// buffers to keep in step with one camera is one too many.
    inv_view_proj: mat4x4<f32>,
    /// The camera, eye-relative and nudged as this frame's sample is: where a
    /// point lands in the depth contact shadows march through.
    view_proj: mat4x4<f32>,
    /// x: nonzero when contact shadows are on. y: the brightest a glow is
    /// shown, zero for as bright as it is (see `shown_glow`). z: which frame
    /// of a still view's average this is, and one while the view moves.
    flags: vec4<f32>,
    /// What is seen behind the scene in place of the environment: rgb the
    /// top of the frame, w nonzero when there is a backdrop; and the bottom.
    backdrop: vec4<f32>,
    backdrop_low: vec4<f32>,
    /// What hangs in the air: see `fog.wgsl`. x: what part of the light a metre
    /// of it takes where it is thickest, zero for none. y: one over how much
    /// higher it is a third as thick, zero for as thick at every height. z: the
    /// height it lies from, from the eye. w: how far forward it scatters.
    fog: vec4<f32>,
    /// rgb: what part of the light it meets it sends on. w: where it ends, from
    /// the eye.
    fog_color: vec4<f32>,
}

/// The backdrop at a height in the frame, clip y from -1 at the bottom to 1
/// at the top: a sweep from the low colour to the top one, eased, as light
/// falls off a paper backdrop.
fn backdrop_at(ndc_y: f32) -> vec3<f32> {
    let t = smoothstep(-1.0, 1.0, ndc_y);
    return mix(shading.backdrop_low.rgb, shading.backdrop.rgb, t);
}

/// A glow as it is shown: as it is, or in the preview held to `flags.y`.
fn shown_glow(e: vec3<f32>) -> vec3<f32> {
    let cap = shading.flags.y;
    let l = dot(e, vec3<f32>(0.2126, 0.7152, 0.0722));
    if (cap <= 0.0 || l <= cap) {
        return e;
    }
    return e * (cap / l);
}

@group(2) @binding(2) var<uniform> shading: Shading;
/// The rendered view's depth, drawn before it is shaded. See `march_from`.
@group(2) @binding(8) var contact_depth: texture_depth_2d;

// Contact shadows: a short march from the point toward the light through the
// picture's own depth.
//
// The shadow maps cannot do the last centimetres. Their texels are a scene's
// width over a thousand, and the biases that keep a lit face from shadowing
// itself push the shadow off the foot that casts it — so an object stood on a
// floor looks set down a little above it. A march in screen space has the
// screen's resolution, which near the camera is far finer, and it needs no
// bias but a sliver.
//
// Short by design: what the march cannot see — what is off screen, or behind
// something — it cannot shadow, and over a short distance that is rarely
// anything. The shadow maps carry everything longer.
//
// With many lamps this is most of what a pixel costs, so each gets the steps
// that what it brings is worth: one lamp's shadow is looked for in as many as
// show, and that of one among forty, which changes the picture by a fortieth,
// in two. Each lamp starts at its own fraction of a step, so that forty in two
// steps look in eighty places.
struct March {
    /// Where every march from this pixel starts, eye-relative and on screen.
    start: vec3<f32>,
    from_clip: vec4<f32>,
    /// How far the point is from the eye, and how far a march goes.
    distance: f32,
    reach: f32,
    jitter: f32,
}

fn march_from(position: vec3<f32>, normal: vec3<f32>, pixel: vec2<u32>) -> March {
    var m: March;
    m.distance = length(position);
    // A few percent of how far away the point is: centimetres on a close-up,
    // tens of them across a room. A fixed length in metres would be the whole
    // screen in one and a pixel in the other.
    m.reach = clamp(m.distance * 0.04, 0.01, 0.6);
    m.start = position + normal * (m.distance * 0.002);
    m.from_clip = shading.view_proj * vec4<f32>(m.start, 1.0);
    // Each pixel starts at its own fraction of a step, so the steps' banding
    // is noise — which accumulation then averages away.
    m.jitter = fract(52.9829189 * fract(0.06711056 * f32(pixel.x) + 0.00583715 * f32(pixel.y)));
    return m;
}

/// Whether something in the picture stands close before the point, toward a
/// light that brings `share` of what the point has.
fn blocked_close_by(m: March, to_light: vec3<f32>, light: u32, share: f32) -> bool {
    let region = vec2<f32>(shading.region);
    let distance = m.distance;
    let reach = m.reach;
    let start = m.start;
    let from_clip = m.from_clip;
    let step_clip = shading.view_proj * vec4<f32>(to_light * reach, 0.0);
    let steps = clamp(i32(ceil(share * CONTACT_STEPS)), 2, 12);
    let jitter = fract(m.jitter + f32(light) * 0.618034);
    for (var i = 0; i < steps; i++) {
        let t = (f32(i) + jitter) / f32(steps);
        let clip = from_clip + step_clip * t;
        if (clip.w <= 0.0) {
            return false;
        }
        let ndc = clip.xy / clip.w;
        if (abs(ndc.x) >= 1.0 || abs(ndc.y) >= 1.0) {
            return false;
        }
        let at = vec2<i32>(vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * region);
        let d = textureLoad(contact_depth, at, 0);
        // Reversed-Z: nothing there, or nothing nearer the eye than the march
        // is. That is most steps, and all there is to ask of them.
        if (d <= max(clip.z / clip.w, 0.0)) {
            continue;
        }
        // What the picture has at that pixel, back in eye-relative metres;
        // the march is in front of it by how much nearer the eye that is.
        let back = shading.inv_view_proj * vec4<f32>(ndc, d, 1.0);
        let surface = back.xyz / back.w;
        let behind = length(start + to_light * (reach * t)) - length(surface);
        // Behind the surface the picture has, but not so far behind that it
        // is a different thing altogether — a thin pole in front of a far
        // wall does not shadow the wall.
        if (behind > distance * 0.003 && behind < reach) {
            return true;
        }
    }
    return false;
}

/// One entry per light, parallel to the light array.
///
/// Six frames, because a point light sees in every direction and one frustum
/// cannot. Everything else uses face zero — which for it is not a direction but
/// the slot the sampler looks in.
///
/// `layers` says which layer of the depth array each face landed in, or -1 for
/// a face with nothing in it, and `texels` how much world one texel of that
/// face covers. `params` is z: the depth bias, w: nonzero if this light casts.
/// See `kreate_render::shadow::GpuShadow`.
struct ShadowInfo {
    view_proj: array<mat4x4<f32>, 6>,
    layers: array<i32, 8>,
    /// One texel in metres per unit clip `w`, per face.
    texels: array<f32, 8>,
    /// Texels of penumbra per unit of stored-depth difference, per face.
    /// Zero for a source with no size. See `kreate_render::shadow::GpuShadow`.
    penumbra: array<f32, 8>,
    params: vec4<f32>,
}

/// Which face of a cube a direction points through.
///
/// The largest component decides, which is what a cube map means. The order is
/// `+X -X +Y -Y +Z -Z`, matching `kreate_render::shadow::point_view` — the one
/// thing this file and that one have to agree about, and the reason the frames
/// themselves are stored rather than rebuilt here.
fn cube_face(d: vec3<f32>) -> i32 {
    let a = abs(d);
    if a.x >= a.y && a.x >= a.z {
        return select(1, 0, d.x > 0.0);
    }
    if a.y >= a.z {
        return select(3, 2, d.y > 0.0);
    }
    return select(5, 4, d.z > 0.0);
}

/// How far off the surface to move a lookup, in shadow texels.
///
/// Enough to clear the texel the surface itself wrote, with room for the 3×3
/// filter's neighbours. Larger detaches a shadow from thin geometry — a leaf
/// or a sheet thinner than this stops shadowing itself, which is the price and
/// is the right way round: an unshadowed crease is a picture, and acne is a
/// fault.
const NORMAL_OFFSET_TEXELS: f32 = 2.0;

/// How far out to look for something casting, in texels.
///
/// The blocker search has to cover the widest penumbra it could produce, or a
/// shadow softer than this is found only near its own edge and hardens in the
/// middle. It also cannot be unbounded: every texel of it is a tap.
///
/// Twelve texels, searched with twelve taps of a turned disc: wide enough
/// for the filter's widest penumbra to be found across its middle, and
/// twelve taps rather than the hundred a grid that wide would want.
const BLOCKER_SEARCH_TEXELS: f32 = 12.0;

/// The widest the filter will spread, in texels.
///
/// The taps are a disc turned differently at every point, so spreading them
/// does not band — it grains, and the still view's average of its jittered
/// frames smooths the grain away. A grid's limit was eight before its steps
/// showed; a turned disc goes a good deal further.
const MAX_PENUMBRA_TEXELS: f32 = 20.0;

/// Taps in the blocker search and in the filter.
const BLOCKER_TAPS: u32 = 12u;
const FILTER_TAPS: u32 = 24u;

/// How far out the `i`th of `count` points of a sunflower spiral is, which
/// fills the unit disc: evenly spread for any number of taps, and with no
/// axis for a shadow's edge to step along.
fn vogel_radius(i: u32, count: u32) -> f32 {
    return sqrt((f32(i) + 0.5) / f32(count));
}

/// The direction of its next point from that of the last: the golden angle
/// on, and no sine or cosine for a tap.
fn vogel_turn(v: vec2<f32>) -> vec2<f32> {
    const C: f32 = -0.7373688;
    const S: f32 = 0.6754903;
    return vec2<f32>(v.x * C - v.y * S, v.x * S + v.y * C);
}

/// A turn for the taps at a point: from which shadow texel the point is in,
/// so it holds still while the view moves — the jitter of a moving view
/// once turned it every frame, and a penumbra that had been smooth started
/// to crawl the moment a drag began — and from the frame of a still view's
/// average, so the frames of that average differ and smooth it.
fn tap_spin(position: vec3<f32>, texel: f32) -> f32 {
    let cell = floor(position / max(texel, 1e-6));
    let h = dot(cell, vec3<f32>(127.1, 311.7, 74.7));
    return fract(fract(sin(h) * 43758.547) + shading.flags.z * 0.618034) * 6.2831853;
}

/// How much of the map is worth searching before giving up on softness.
///
/// A hard source needs none of this: the search finds nothing to average and
/// the filter is the three-by-three it always was, at the cost it always had.
/// Only a light with a size pays for the rest.
fn average_blocker(
    layer: i32,
    centre: vec2<i32>,
    size: vec2<f32>,
    depth: f32,
    spin: f32,
) -> f32 {
    var total = 0.0;
    var found = 0.0;
    var turn = vec2<f32>(cos(spin), sin(spin));
    for (var i = 0u; i < BLOCKER_TAPS; i = i + 1u) {
        let o = turn * (vogel_radius(i, BLOCKER_TAPS) * BLOCKER_SEARCH_TEXELS);
        turn = vogel_turn(turn);
        let at = clamp(
            centre + vec2<i32>(o),
            vec2<i32>(0, 0),
            vec2<i32>(size) - vec2<i32>(1, 1),
        );
        let stored = textureLoad(shadow_maps, at, layer, 0);
        // Reversed-Z: a blocker is *nearer the light*, so its depth is the
        // greater one.
        if stored > depth {
            total = total + stored;
            found = found + 1.0;
        }
    }
    return select(-1.0, total / found, found > 0.0);
}

/// Per tile: a count, then that many light indices.
///
/// The shading loop walks this rather than every light, which is the whole of
/// what the cull pass buys. See `kreate_render::tiles`.
@group(2) @binding(5) var<storage, read> tile_lights: array<u32>;

/// The prefiltered environment. Mip `m` is the roughness `m / roughest`.
///
/// Always bound, even when there is no environment — a bind group cannot have
/// a hole in it, so "no environment" is a one-texel black cube and the flag in
/// `shading.world.w` is what says not to read it.
@group(2) @binding(6) var environment_cube: texture_cube<f32>;
@group(2) @binding(7) var environment_sampler: sampler;
/// The picture the cube was made from, equirectangular, as it came: what a
/// mirror and the background show. One texel when there is no environment.
@group(2) @binding(10) var environment_image: texture_2d<f32>;

/// The pictures in the lamps' beams, a layer each. See
/// `kreate_render::light_pictures`. One black texel when there are none, which
/// `links.z` says not to read.
@group(2) @binding(12) var light_pictures: texture_2d_array<f32>;

/// Light `i`'s picture at `uv`, over `wide` of it across.
fn picture_of(i: u32, uv: vec2<f32>, wide: f32) -> vec3<f32> {
    let level = log2(max(wide * f32(textureDimensions(light_pictures).x), 1.0));
    return textureSampleLevel(
        light_pictures, environment_sampler, uv, lights[i].links.z - 1u, level,
    ).rgb;
}

/// What a spot's slide lets by toward `at`, over so many metres there: one
/// where there is no slide.
fn slide_lets(light: Light, at: vec3<f32>, metres: f32) -> vec3<f32> {
    let i = light.index;
    if (light.flags & (FLAG_PICTURE | FLAG_FACE)) != FLAG_PICTURE {
        return vec3<f32>(1.0);
    }
    let away = at - light.position.xyz;
    let ahead = dot(away, light.direction.xyz);
    if ahead <= 1e-6 {
        return vec3<f32>(0.0);
    }
    let right = lights[i].across.xyz;
    let uv = vec2<f32>(
        0.5 + dot(away, right) / ahead,
        0.5 - dot(away, lights[i].along.xyz) / ahead,
    );
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return vec3<f32>(0.0);
    }
    return picture_of(i, uv, metres * length(right) / ahead);
}

/// What a panel's picture shows at `rel` from its middle, over `wide` of it.
fn panel_shows(i: u32, rel: vec3<f32>, wide: f32) -> vec3<f32> {
    let a = lights[i].across.xyz;
    let b = lights[i].along.xyz;
    let uv = vec2<f32>(
        0.5 - 0.5 * dot(rel, a) / max(dot(a, a), 1e-12),
        0.5 - 0.5 * dot(rel, b) / max(dot(b, b), 1e-12),
    );
    return picture_of(i, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), wide);
}

/// The environment itself along `d` — a direction already in the
/// environment's own frame (`unrotate`) — at the picture's own sharpness.
/// The cube's first level is a hundred and twenty-eight texels to a face:
/// in a chromed part it was a smear, and behind the part a blur.
fn environment_sharp(d: vec3<f32>) -> vec3<f32> {
    let u = 0.5 + atan2(d.x, -d.y) / 6.2831853;
    let v = acos(clamp(d.z, -1.0, 1.0)) / 3.14159265;
    return textureSampleLevel(environment_image, environment_sampler, vec2<f32>(u, v), 0.0).rgb;
}

/// The same at the picture's own texel, not between texels: what an aim at
/// the environment's light is weighed by. The chance of aiming somewhere
/// is the same across a texel, and so then is the light found there — read
/// between texels, a sun two texels tall was half as bright at its rim as
/// its chance said, and every sample of it a different weight.
fn environment_texel(d: vec3<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(environment_image));
    let u = fract(0.5 + atan2(d.x, -d.y) / 6.2831853);
    let v = acos(clamp(d.z, -1.0, 1.0)) / 3.14159265;
    let at = min(vec2<u32>(vec2<f32>(u, v) * size), vec2<u32>(size) - vec2<u32>(1u, 1u));
    return textureLoad(environment_image, at, 0).rgb;
}

@group(2) @binding(3) var<storage, read> shadows: array<ShadowInfo>;
@group(2) @binding(4) var shadow_maps: texture_depth_2d_array;

/// How much of a light reaches `position`, from zero to one.
///
/// # No comparison sampler
///
/// `textureLoad` and a hand-written filter, not `textureSampleCompare`. Two
/// reasons, and the second is the one that decided it: a comparison sampler
/// puts the filtering in fixed-function hardware whose rounding a parity test
/// cannot see, and the same code then runs unchanged in a compute pass — which
/// is what §2.5's path tracer will want, and `textureSampleCompare` is not
/// available there.
///
/// # The acne fix is two halves, and the larger one is lateral
///
/// A surface lit at a glancing angle spans more depth across one shadow texel
/// than one lit head-on, so the depth bias is scaled by the tangent of the
/// angle. That alone is not enough and assuming it was is a bug this file
/// shipped with: a depth bias is in clip units, and how many metres one unit
/// of depth covers depends on how large a scene the frustum was fitted to.
///
/// So the sample point is first moved off the surface along its normal, by a
/// multiple of one shadow texel's width *in metres*. That is a lateral move
/// rather than a move in depth, which is why it costs almost nothing at a
/// contact: the offset slides the lookup to a neighbouring texel instead of
/// pushing the comparison toward the light, so a shadow stays attached to what
/// casts it. It is measured in texels, so it scales with the scene by
/// construction — which is exactly what the depth bias cannot do.
fn shadow_sample_face(
    index: u32,
    face: i32,
    position: vec3<f32>,
    normal: vec3<f32>,
    to_light: vec3<f32>,
) -> f32 {
    let layer = shadows[index].layers[face];
    if layer < 0 {
        return 1.0;
    }
    let frame = shadows[index].view_proj[face];
    let first = frame * vec4<f32>(position, 1.0);
    let texel_world = shadows[index].texels[face] * max(first.w, 1.0);
    let incidence = clamp(dot(normal, to_light), 1e-3, 1.0);
    let lateral = sqrt(1.0 - incidence * incidence);
    let offset = texel_world * (1.0 + 2.0 * lateral) * NORMAL_OFFSET_TEXELS;
    let clip = frame * vec4<f32>(position + normal * offset, 1.0);
    if clip.w <= 0.0 {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    if abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0 || ndc.z <= 0.0 {
        return 1.0;
    }

    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let size = vec2<f32>(textureDimensions(shadow_maps));
    let texel = vec2<i32>(uv * size);

    let slope = min(lateral / incidence, 8.0);
    let bias = shadows[index].params.z * (1.0 + slope);

    var radius = 1.0;
    let spin = tap_spin(position, texel_world);
    let scale = shadows[index].penumbra[face];
    if scale > 0.0 {
        let blocker = average_blocker(layer, texel, size, ndc.z + bias, spin);
        if blocker < 0.0 {
            return 1.0;
        }
        radius = clamp(scale * (blocker - ndc.z), 1.0, MAX_PENUMBRA_TEXELS);
    }

    var lit = 0.0;
    var turn = vec2<f32>(cos(spin + 1.7), sin(spin + 1.7));
    for (var i = 0u; i < FILTER_TAPS; i = i + 1u) {
        let o = turn * (vogel_radius(i, FILTER_TAPS) * radius);
        turn = vogel_turn(turn);
        let at = clamp(
            texel + vec2<i32>(round(o)),
            vec2<i32>(0, 0),
            vec2<i32>(size) - vec2<i32>(1, 1),
        );
        let stored = textureLoad(shadow_maps, at, layer, 0);
        lit += select(0.0, 1.0, ndc.z + bias >= stored);
    }
    return lit / f32(FILTER_TAPS);
}

fn shadow_factor(index: u32, position: vec3<f32>, normal: vec3<f32>, to_light: vec3<f32>) -> f32 {
    if shadows[index].params.w == 0.0 {
        return 1.0;
    }

    let light = light_at(index);
    var face = 0;
    var blend_next = 0.0;
    if is_cube(light) {
        face = cube_face(-to_light);
        if shadows[index].layers[face] < 0 {
            return 1.0;
        }
    } else if light.falloff == FALLOFF_PARALLEL {
        var found = -1;
        var edge = 0.0;
        for (var i = 0; i < 6; i = i + 1) {
            if shadows[index].layers[i] < 0 {
                continue;
            }
            let c = shadows[index].view_proj[i] * vec4<f32>(position, 1.0);
            let n = c.xyz / c.w;
            if c.w > 0.0 && abs(n.x) <= 1.0 && abs(n.y) <= 1.0 && n.z > 0.0 {
                found = i;
                edge = max(abs(n.x), abs(n.y));
                break;
            }
        }
        if found < 0 {
            return 1.0;
        }
        face = found;
        // Smoothly cross-fade the outer 15% border into the next coarser cascade.
        if edge > 0.85 && face + 1 < 6 && shadows[index].layers[face + 1] >= 0 {
            blend_next = smoothstep(0.85, 1.0, edge);
        }
    } else if shadows[index].layers[0] < 0 {
        return 1.0;
    }
    // Where one cascade goes over into the next, in both: one look after
    // another, by the one way through (see `face_share`).
    var lit = 0.0;
    let looks = select(1, 2, blend_next > 0.0);
    for (var k = 0; k < looks; k = k + 1) {
        let share = select(1.0 - blend_next, blend_next, k == 1);
        lit += share * shadow_sample_face(index, face + k, position, normal, to_light);
    }
    return lit;
}

/// Which way the light is, from `at`.
///
/// A parallel light has only a direction, and it is the direction it *points*,
/// so the way to it is the other way.
fn direction_to(light: Light, at: vec3<f32>) -> vec3<f32> {
    let axis = light.direction.xyz;
    if light.falloff == FALLOFF_PARALLEL {
        return -axis;
    }
    let offset = light.position.xyz - at;
    // A point exactly on the light has no direction to be lit from; its
    // illuminance is zero anyway, so any unit vector does.
    if dot(offset, offset) <= 0.0 {
        return -axis;
    }
    return normalize(offset);
}

/// What a uniform environment of `radiance` contributes.
///
/// Exact rather than approximate, which is worth saying because ambient terms
/// usually are not. Under an environment that is the same in every direction,
/// the prefiltered radiance is that colour whatever the roughness, so the
/// split-sum specular is `radiance × (F0·a + b)` — the DFG table straight out,
/// with no cube map. And the diffuse half integrates to `albedo × radiance`
/// against the cosine, coupled by the same share the direct path uses.
///
/// Which makes the whole thing conserve by construction: a white surface under
/// an environment of `L` returns `L × (share + 1 - share)`, and a furnace test
/// says so.
fn ambient_from(
    s: Surface,
    nov: f32,
    irradiance: vec3<f32>,
    prefiltered: vec3<f32>,
    coat_prefiltered: vec3<f32>,
) -> vec3<f32> {
    let w = ambient_weights(s, nov);
    return irradiance * w.scattered + prefiltered * w.mirrored + coat_prefiltered * w.varnish;
}

/// What a surface makes of light from all round: a factor for the irradiance,
/// one for what its mirror lobe sees and one for what its varnish's does. The
/// environment goes through these, and so does every lamp that is a panel.
struct AmbientWeights {
    scattered: vec3<f32>,
    mirrored: vec3<f32>,
    varnish: f32,
}

fn ambient_weights(s: Surface, nov: f32) -> AmbientWeights {
    let roughness = surface_lobe_roughness(s);
    let share = specular_share(surface_f0(s), nov, roughness);
    let diffuse = surface_diffuse_albedo(s) * (vec3<f32>(1.0) - share);
    // The sheen over it, lit by the irradiance; then the varnish over both:
    // see `shading::ambient_weights`.
    let sheen_e = sheen_lookup(nov, s.sheen_roughness);
    let sheen_below = 1.0 - sheen_weight(s) * sheen_e;
    let sheen = clamp(s.sheen_color, vec3<f32>(0.0), vec3<f32>(1.0)) * sheen_e;
    let coat = clamp(s.coat, 0.0, 1.0);
    let coat_share = coat_reflects(s, nov);
    let coat_tint = mix(vec3<f32>(1.0), clamp(s.coat_tint, vec3<f32>(0.0), vec3<f32>(1.0)), coat);
    let below = (1.0 - coat * coat_share) * coat_tint;
    var w: AmbientWeights;
    // Irradiance over `π` is the radiance a Lambertian surface reflects, which
    // is the one place the factor belongs: the coefficients carry it in for the
    // lookup and it comes back out here.
    w.scattered = (diffuse * sheen_below + sheen) * below / PI_SHADING;
    w.mirrored = share * sheen_below * below;
    w.varnish = coat * coat_share;
    return w;
}

/// The normal a reflection of the surroundings is about: bent across a
/// stretched highlight (Filament's way) — so a brushed metal's reflection
/// smears along the brushing rather than sitting round. The prefiltered lookup
/// has one width; the bend is what is left to say the lobe is long.
fn reflection_normal(s: Surface, normal: vec3<f32>, view: vec3<f32>) -> vec3<f32> {
    let st = stretch(s, normal, surface_alpha(s));
    if !st.on {
        return normal;
    }
    let across_view = cross(st.across, view);
    let bent_to = cross(across_view, st.across);
    return normalize(mix(normal, bent_to, clamp(s.anisotropy, 0.0, 1.0)));
}

/// The direction it is looked up in: the mirror of the view about that.
fn reflection_direction(s: Surface, normal: vec3<f32>, view: vec3<f32>) -> vec3<f32> {
    return reflect(-view, reflection_normal(s, normal, view));
}

/// What a panel does to a point, its shadows left out: its light, by how much
/// of what the surface scatters from and mirrors is the panel. See `area.wgsl`.
fn face_brings(
    s: Surface,
    w: AmbientWeights,
    bent: vec3<f32>,
    light: Light,
    position: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
) -> vec3<f32> {
    let f = face_of(light, position);
    let axis = light.direction.xyz;
    // It shines from the one side.
    if dot(axis, f.middle) >= 0.0 {
        return vec3<f32>(0.0);
    }
    let t = min(dot(f.middle, f.middle) * light.amount.w, 1.0);
    let window = (1.0 - t * t) * (1.0 - t * t);
    let radiance = light.amount.rgb
        * (lights[light.index].along.w * window * face_beam(f, axis, light.direction.w));
    if all(radiance <= vec3<f32>(0.0)) {
        return vec3<f32>(0.0);
    }
    let seen = face_seen(
        f, normal, bent, view,
        surface_lobe_roughness(s), clamp(s.coat, 0.0, 1.0),
        clamp(s.coat_roughness, MIN_ROUGHNESS, 1.0),
    );
    let pictured = (light.flags & FLAG_PICTURE) != 0u;
    let size = length(f.across) + length(f.along);
    let off = max(-dot(f.middle, axis), 0.0);
    // What is scattered, what is mirrored and what the varnish mirrors, one
    // after another by the one way through: see `face_share`.
    var out = vec3<f32>(0.0);
    let lobes = select(2u, 3u, s.coat > 0.0);
    for (var k = 0u; k < lobes; k = k + 1u) {
        var brings = w.scattered * (PI_SHADING * seen.scattered);
        if k == 1u {
            brings = w.mirrored * seen.mirrored;
        } else if k == 2u {
            brings = vec3<f32>(w.varnish * seen.varnish);
        }
        if (k == 0u && !lights_diffuse(light)) || (k > 0u && !lights_specular(light)) {
            continue;
        }
        if pictured {
            // Its picture, blurred: what is scattered takes in all of it but
            // close up, and what is mirrored more of it the rougher the mirror.
            var at = -axis * off - f.middle;
            var wide = off / size + 0.15;
            if k > 0u {
                let mirror = select(normal, bent, k == 1u);
                let rough = select(s.coat_roughness, surface_lobe_roughness(s), k == 1u);
                let dir = reflect(-view, mirror);
                let ahead = -dot(dir, axis);
                at = vec3<f32>(0.0);
                wide = 1.0;
                if ahead > 0.02 {
                    let far = off / ahead;
                    at = dir * far - f.middle;
                    wide = rough * rough * 2.0 * far / max(size, 1e-6);
                }
            }
            brings *= panel_shows(light.index, at, clamp(wide, 0.0, 1.0));
        }
        out += brings;
    }
    return out * radiance;
}

/// How much of the arriving light the varnish takes, at its roughness; zero
/// with no varnish.
fn coat_reflects(s: Surface, nov: f32) -> f32 {
    if s.coat <= 0.0 {
        return 0.0;
    }
    let r = clamp(s.coat_roughness, MIN_ROUGHNESS, 1.0);
    let cf0 = dielectric_f0(s.coat_ior, 1.0);
    return specular_share(vec3<f32>(cf0), nov, r).x;
}

const PI_SHADING: f32 = 3.14159265359;

/// The flat case, spelled as what it is.
fn ambient(s: Surface, normal: vec3<f32>, view: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
    let nov = clamp(dot(normal, view), 1e-4, 1.0);
    return ambient_from(s, nov, radiance, radiance, radiance);
}

/// The world's rotation, applied to a direction on its way to the cube.
///
/// About up, which is what a world rotation is: turning a sky sideways is
/// framing and turning it end over end is nothing anybody wants.
fn unrotate(dir: vec3<f32>) -> vec3<f32> {
    let c = shading.environment.x;
    let s = shading.environment.y;
    return vec3<f32>(dir.x * c + dir.y * s, -dir.x * s + dir.y * c, dir.z);
}

/// The irradiance the environment sends to a surface facing `normal`.
///
/// Nine numbers and a dot product. Clamped at zero because a truncated harmonic
/// series undershoots around a small bright source, and a negative irradiance
/// darkens a surface the environment is *lighting*.
fn environment_irradiance(normal: vec3<f32>) -> vec3<f32> {
    let d = unrotate(normal);
    var total = shading.sh9[0].rgb * 0.2820948;
    total += shading.sh9[1].rgb * (0.4886025 * d.y);
    total += shading.sh9[2].rgb * (0.4886025 * d.z);
    total += shading.sh9[3].rgb * (0.4886025 * d.x);
    total += shading.sh9[4].rgb * (1.0925484 * d.x * d.y);
    total += shading.sh9[5].rgb * (1.0925484 * d.y * d.z);
    total += shading.sh9[6].rgb * (0.3153916 * (3.0 * d.z * d.z - 1.0));
    total += shading.sh9[7].rgb * (1.0925484 * d.x * d.z);
    total += shading.sh9[8].rgb * (0.5462742 * (d.x * d.x - d.y * d.y));
    return max(total, vec3<f32>(0.0));
}

/// What the environment contributes at a point.
///
/// One branch, and it is on whether an environment is bound rather than on
/// which formula to use: both arms hand the same function an irradiance and a
/// prefiltered radiance. A uniform environment makes the two arms agree
/// exactly, which is what the device test asserts.
fn environment_ambient(s: Surface, normal: vec3<f32>, view: vec3<f32>) -> vec3<f32> {
    let nov = clamp(dot(normal, view), 1e-4, 1.0);
    if shading.world.w <= 0.0 {
        return ambient_from(s, nov, shading.world.rgb * PI_SHADING, shading.world.rgb, shading.world.rgb);
    }
    let roughness = surface_lobe_roughness(s);
    // The mirror direction, which is what a reflection is about. The prefilter
    // assumed the normal and the view agreed, so this is where that assumption
    // is paid for: head on it is exact, and at a grazing angle the highlight
    // does not stretch.
    let reflection = reflection_direction(s, normal, view);
    let level = roughness * shading.environment.z;
    // The strength multiplies both halves, which is what makes it a dimmer on
    // the environment rather than on one lobe of it.
    let strength = shading.environment.w;
    let prefiltered = textureSampleLevel(
        environment_cube,
        environment_sampler,
        unrotate(reflection),
        level,
    ).rgb * strength;
    // The varnish's own reflection, at its own roughness: one more lookup,
    // and only when there is a varnish.
    var coat_prefiltered = prefiltered;
    if s.coat > 0.0 {
        coat_prefiltered = textureSampleLevel(
            environment_cube,
            environment_sampler,
            // The varnish is round, whatever is under it.
            unrotate(reflect(-view, normal)),
            clamp(s.coat_roughness, 0.0, 1.0) * shading.environment.z,
        ).rgb * strength;
    }
    return ambient_from(s, nov, environment_irradiance(normal) * strength, prefiltered, coat_prefiltered);
}

/// The part of [`environment_ambient`] that is the environment's mirror
/// reflection: what screen-space reflections swap for what the screen holds.
fn environment_specular(s: Surface, normal: vec3<f32>, view: vec3<f32>) -> vec3<f32> {
    let nov = clamp(dot(normal, view), 1e-4, 1.0);
    let roughness = surface_lobe_roughness(s);
    // The surface's own reflection, under what the varnish takes; the
    // varnish's is the environment's alone, which the screen does not
    // replace.
    let share = specular_share(surface_f0(s), nov, roughness) * (1.0 - s.coat * coat_reflects(s, nov))
        * (1.0 - sheen_weight(s) * sheen_lookup(nov, s.sheen_roughness));
    if shading.world.w <= 0.0 {
        return shading.world.rgb * share;
    }
    let prefiltered = textureSampleLevel(
        environment_cube,
        environment_sampler,
        unrotate(reflection_direction(s, normal, view)),
        roughness * shading.environment.z,
    ).rgb * shading.environment.w;
    return prefiltered * share;
}

/// The light leaving `position` toward `view`, in the working space.
///
/// Scene-linear and unbounded. Nothing is clamped: a surface under a sun is in
/// the thousands, and clamping before the display transform is the mistake
/// §2.1 records twice.
/// Which tile a pixel is in.
///
/// Taken from the fragment's own position rather than passed down, because
/// every caller would otherwise compute it the same way and one of them would
/// eventually compute it differently.
/// A sweep that flips the x or changes the tile size is caught; one that
/// returns zero for every pixel is not, because in the fixture that reaches
/// this the corner tile happens to hold both lamps. Recorded rather than
/// contorted around — the arithmetic here is what the other two exercise, and a
/// scene built so that the corner excludes a lamp is a fixture of its own.
fn tile_of(pixel: vec2<u32>) -> u32 {
    let across = max(shading.tiles_across, 1u);
    let x = min(pixel.x / TILE_SIZE, across - 1u);
    let y = pixel.y / TILE_SIZE;
    return y * across + x;
}

/// The side of a tile in pixels. See `kreate_render::tiles::TILE_SIZE`.
const TILE_SIZE: u32 = 16u;

fn shade_point(
    s: Surface,
    position: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    pixel: vec2<u32>,
) -> vec3<f32> {
    // The world first, because it is the light that is always there.
    var total = environment_ambient(s, normal, view);

    // This tile's short list rather than every light in the scene. A tile holds
    // a count and then that many indices; a light not in the list does not
    // reach this square of the screen, which is a claim about its range and the
    // reason the range had to exist before this pass could.
    let base = tile_of(pixel) * (shading.tile_capacity + 1u);
    let here = min(tile_lights[base], shading.tile_capacity);
    let seen = brdf_seen(s, normal, view);
    let close_by = shading.flags.x > 0.0 && shading.region.x > 0u;
    let march = march_from(position, normal, pixel);
    // All the light so far, the shadows close by not looked at. What a lamp's
    // share is measured against: too little of it early on, which gives the
    // first few more steps than they need, and never fewer.
    var whole = luminance(total);
    // What the panels need of the surface, worked out for the first of them.
    var weights: AmbientWeights;
    var bent = normal;
    var has_weights = false;
    // About how much of the scene a pixel has here.
    let pixel_wide = select(0.0, march.distance / f32(max(shading.region.y, 1u)), shading.region.y > 0u);
    for (var slot = 0u; slot < here; slot = slot + 1u) {
        let i = tile_lights[base + 1u + slot];
        let light = light_at(i);
        let linked = (light.flags & FLAG_LINKED) != 0u;
        if linked && !lights_this(i) {
            continue;
        }
        let to_light = direction_to(light, position);
        let casts = casts_shadow(light);
        // The picture's depth does not say whose it is: what is told to throw
        // no shadow in this light would throw one close by.
        let marches = casts && close_by && (!linked || shadowed_by_all(i));
        let facing = dot(normal, to_light);
        // What it brings: of a panel what the surface makes of it already, of
        // any other what arrives. Both are asked for their shadows below, in
        // the one place there is for it (see `face_share`).
        var brings = vec3<f32>(0.0);
        // A panel is worked out over its face: part of it can be over the
        // horizon when its middle is not, and a mirror shows its outline.
        let panel = is_face(light) && !face_is_a_point(light, position);
        if panel {
            if !has_weights {
                has_weights = true;
                weights = ambient_weights(s, clamp(dot(normal, view), 1e-4, 1.0));
                bent = reflection_normal(s, normal, view);
            }
            brings = face_brings(s, weights, bent, light, position, normal, view);
        } else if facing > 0.0 {
            brings = illuminance_at(light, position);
            if any(brings > vec3<f32>(0.0)) {
                brings *= slide_lets(light, position, pixel_wide);
            }
        }
        // Behind the surface, out of its reach or outside its cone: nothing
        // comes of it, and that is known before its shadow is looked up,
        // which is most of the work.
        if all(brings <= vec3<f32>(0.0)) {
            continue;
        }
        brings *= fog_between(light, position, to_light);
        if casts {
            let reaching = shadow_factor(i, position, normal, to_light);
            if reaching <= 0.0 {
                continue;
            }
            brings *= reaching;
        }
        if !panel {
            brings = brdf_shade(
                seen,
                to_light,
                brings,
                lights_diffuse(light),
                lights_specular(light),
            );
        }
        let bright = luminance(brings);
        whole += bright;
        // Not toward a panel's middle that is behind the surface or along it:
        // the march would find the surface itself.
        if marches && bright > UNSEEN_SHARE * whole && (!panel || facing > 0.1)
            && blocked_close_by(march, to_light, i, bright / whole) {
            continue;
        }
        total += brings;
    }
    return total;
}

/// What the fog leaves of light `light` on its way to `position`.
fn fog_between(light: Light, position: vec3<f32>, to_light: vec3<f32>) -> f32 {
    if !fog_on() {
        return 1.0;
    }
    var far = FOG_FAR;
    if light.falloff != FALLOFF_PARALLEL {
        far = length(light.position.xyz - position);
    }
    return exp(-fog_depth(position, to_light, far));
}

/// How many steps toward the lights a pixel takes for all it is lit by. One
/// that brings half of it or more has the twelve that show.
const CONTACT_STEPS: f32 = 24.0;
/// What a lamp has to bring for its shadow close by to be looked for at all.
const UNSEEN_SHARE: f32 = 0.005;

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// --- the probe pass --------------------------------------------------------
//
// For the device test. It shades a list of points against the whole light
// buffer, which is the loop a fragment shader runs — so what is compared is
// the sum and the per-light switches, not one evaluation.

struct Sample {
    /// rgb: base colour. w: metallic.
    material: vec4<f32>,
    /// x: roughness. y: the coat. z: its roughness.
    params: vec4<f32>,
    position: vec4<f32>,
    normal: vec4<f32>,
    view: vec4<f32>,
}

struct Probe {
    count: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<storage, read> samples: array<Sample>;
@group(0) @binding(1) var<storage, read_write> answers: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> probe: Probe;

@compute @workgroup_size(64)
fn probe_shading(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= probe.count {
        return;
    }
    let sample = samples[i];
    var s = surface_default();
    s.base_color = sample.material.rgb;
    s.metallic = sample.material.w;
    s.roughness = sample.params.x;
    s.coat = sample.params.y;
    s.coat_roughness = sample.params.z;

    // Tile zero, and the fixture puts every light in it. The probe is about
    // the shading arithmetic and not about which lights reach which square of a
    // screen it does not have — but it goes through the same `shade_point`,
    // because a probe that took a different path would stop being evidence
    // about the one the picture uses.
    let lit = shade_point(
        s,
        sample.position.xyz,
        sample.normal.xyz,
        sample.view.xyz,
        vec2<u32>(0u, 0u),
    );
    answers[i] = vec4<f32>(lit, 0.0);
}
