// The scene's pictures, on a device whose shaders can index only the layers of
// one texture: each in a layer, all of one size, the colours in one texture
// (sRGB, decoded by the sampler) and the numbers in another (as stored).
//
// Which layer each is in is `places_of`'s to say (`pathtrace/images.rs`).

@group(3) @binding(0) var pt_colour_images: texture_2d_array<f32>;
@group(3) @binding(1) var pt_data_images: texture_2d_array<f32>;

// What a material's code reads at `uv`, the picture being at `at`.
fn pt_image(at: vec4<f32>, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    if (at.z > 0.5) {
        return textureSampleGrad(pt_data_images, pt_image_sampler, uv, i32(at.y), dx, dy);
    }
    return textureSampleGrad(pt_colour_images, pt_image_sampler, uv, i32(at.y), dx, dy);
}

// The same of a colour picture a surface names itself, from close by.
fn pt_colour_image(at: f32, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(pt_colour_images, pt_image_sampler, uv, i32(at), 0.0);
}

// And of one of numbers.
fn pt_data_image(at: f32, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(pt_data_images, pt_image_sampler, uv, i32(at), 0.0);
}
