// Pictures stood in the scene to work from: a drawing, a frame of a film.
//
// Each is four corners and what is on it, in the colours it is seen in: it is
// lit by nothing and lights nothing. Against the picture's depth it is only
// looked up, so that it hides nothing that is clicked on or drawn after.
//
// The floor's lines are no surface and have no depth to look up. So each
// picture is drawn in two parts, one before them and one after: what the
// floor is in front of, and what is in front of the floor.

struct Picture {
    view_proj: mat4x4<f32>,
    // Relative to the camera, from the top left on clockwise.
    corners: array<vec4<f32>, 4>,
    // x: how much of it is seen. y: 0 where it stands, 1 behind everything,
    // 2 over everything. z: how high the eye is over the floor. w: which way
    // every ray goes, up or down, in a parallel view; 0 in perspective.
    seen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> picture: Picture;
@group(0) @binding(1) var pixels: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;
@group(1) @binding(0) var scene_depth: texture_depth_2d;

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) from_eye: vec3<f32>,
    // 1 in the part that is drawn over the floor's lines.
    @location(2) @interpolate(flat) after: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> Out {
    var order = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);
    let k = order[i % 6u];
    var out: Out;
    out.clip = picture.view_proj * vec4<f32>(picture.corners[k].xyz, 1.0);
    out.at = vec2<f32>(f32(k == 1u || k == 2u), f32(k >= 2u));
    out.from_eye = picture.corners[k].xyz;
    // The first six corners are of the one part, the next six of the other.
    out.after = i / 6u;
    return out;
}

// Whether the floor is in front of the picture here: the picture is on the
// far side of it. What lies in the floor is on top of it, as the underside of
// a part standing there is.
fn under_the_floor(from_eye: vec3<f32>) -> bool {
    let up = select(from_eye.z, picture.seen.w, picture.seen.w != 0.0);
    let over = from_eye.z + picture.seen.z;
    return over * sign(up) > 3e-4 * length(from_eye);
}

@fragment
fn fs_main(in: Out) -> @location(0) vec4<f32> {
    // Four looks at it for a pixel, which keeps a large picture seen small
    // from shimmering as the view is turned.
    let across = dpdx(in.at) * 0.25;
    let down = dpdy(in.at) * 0.25;
    var color = textureSampleLevel(pixels, smooth_sampler, in.at - across - down, 0.0);
    color += textureSampleLevel(pixels, smooth_sampler, in.at + across - down, 0.0);
    color += textureSampleLevel(pixels, smooth_sampler, in.at - across + down, 0.0);
    color += textureSampleLevel(pixels, smooth_sampler, in.at + across + down, 0.0);
    color *= 0.25;
    // Reversed-Z: larger is nearer, and 0 is where nothing is.
    let there = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    let first = (picture.seen.y > 0.5 && picture.seen.y < 1.5)
        || (picture.seen.y < 0.5 && under_the_floor(in.from_eye));
    if (first == (in.after == 1u)) {
        discard;
    }
    if (picture.seen.y < 0.5) {
        if (there > in.clip.z) {
            discard;
        }
    } else if (picture.seen.y < 1.5 && there > 0.0) {
        discard;
    }
    return vec4<f32>(color.rgb, color.a * picture.seen.x);
}
