// A level of a picture from the one above it: the mean of two texels by two,
// the last row or column used again where a side is odd. And a picture drawn
// at another size.
//
// A colour's texture is sRGB, so what is loaded is light and what is written
// is encoded again: colours are averaged in light and numbers as they are,
// by the same code.

@group(0) @binding(0) var above: texture_2d<f32>;
@group(0) @binding(1) var to_fit: sampler;

struct Corner {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_level(@builtin(vertex_index) index: u32) -> Corner {
    // One triangle over the whole of it.
    let x = f32(i32(index & 1u) * 4 - 1);
    let y = f32(i32(index >> 1u) * 4 - 1);
    var out: Corner;
    out.at = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x + 1.0, 1.0 - y) * 0.5;
    return out;
}

@fragment
fn fs_level(corner: Corner) -> @location(0) vec4<f32> {
    let last = vec2<i32>(textureDimensions(above)) - vec2<i32>(1);
    let first = vec2<i32>(corner.at.xy) * 2;
    let a = textureLoad(above, min(first, last), 0);
    let b = textureLoad(above, min(first + vec2<i32>(1, 0), last), 0);
    let c = textureLoad(above, min(first + vec2<i32>(0, 1), last), 0);
    let d = textureLoad(above, min(first + vec2<i32>(1, 1), last), 0);
    return (a + b + c + d) * 0.25;
}

// The whole of it at the size of what is drawn on, as a sampler reads it: made
// smaller by its own smaller levels, and larger with its texels running into
// each other, the last into the first.
@fragment
fn fs_fit(corner: Corner) -> @location(0) vec4<f32> {
    return textureSample(above, to_fit, corner.uv);
}
