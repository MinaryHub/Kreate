// The scene's pictures, on a device whose shaders can take any of many
// textures by its number: where they are, each at its own size.
//
// Which has which number is `places_of`'s to say (`pathtrace/images.rs`).

@group(3) @binding(0) var pt_pictures: binding_array<texture_2d<f32>>;

// What a material's code reads at `uv`, the picture being at `at`.
fn pt_image(at: vec4<f32>, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    return textureSampleGrad(pt_pictures[u32(at.x)], pt_image_sampler, uv, dx, dy);
}

// The same of a colour picture a surface names itself, from close by.
fn pt_colour_image(at: f32, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(pt_pictures[u32(at)], pt_image_sampler, uv, 0.0);
}

// And of one of numbers.
fn pt_data_image(at: f32, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(pt_pictures[u32(at)], pt_image_sampler, uv, 0.0);
}
