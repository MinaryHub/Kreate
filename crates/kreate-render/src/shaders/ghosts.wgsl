// Ghosts: a shape as it is at other frames, thin as glass round the one there
// is now. An animator's onion skin.
//
// Each ghost is drawn twice into a depth of its own — first its depth, then
// its colour where that depth is — so that it is one sheet of glass, however
// many of its own surfaces lie behind each other. Against the picture's depth
// it is only looked up: a ghost hides nothing and is hidden by what is there.

struct Ghost {
    view_proj: mat4x4<f32>,
    // xyz: where its vertices are measured from, relative to the camera.
    origin: vec4<f32>,
    color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> ghost: Ghost;
@group(1) @binding(0) var scene_depth: texture_depth_2d;

struct Out {
    // The two passes' depths have to be the same to the last bit.
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    // From the camera to the surface.
    @location(1) sight: vec3<f32>,
};

@vertex
fn vs_main(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>) -> Out {
    var out: Out;
    let at = position + ghost.origin.xyz;
    out.clip = ghost.view_proj * vec4<f32>(at, 1.0);
    out.normal = normal;
    out.sight = at;
    return out;
}

@fragment
fn fs_main(in: Out) -> @location(0) vec4<f32> {
    // Reversed-Z: larger is nearer. What is as near as the surface that is
    // there has not moved, and is no ghost.
    let there = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    if (there * 1.002 >= in.clip.z) {
        discard;
    }
    // Thin where it is looked at squarely, and stronger to its edge, which is
    // what tells one frame's shape from the next.
    let facing = abs(dot(normalize(in.normal), normalize(in.sight)));
    let edge = (1.0 - facing) * (1.0 - facing);
    // Thinner still over what is there, so that the pose that is now stays the
    // one that is seen. (Nothing is there where the depth is 0, the farthest.)
    let over = select(1.0, 0.35, there > 0.0);
    return vec4<f32>(ghost.color.rgb, ghost.color.a * over * mix(0.3, 1.0, edge));
}
