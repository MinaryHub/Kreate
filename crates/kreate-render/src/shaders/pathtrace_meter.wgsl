// How much light the surfaces of a traced picture stand in, block by block.
// See `pathtrace/meter.rs`.

struct Meter {
    size: vec2<u32>,
    // A block's side in pixels, and how many of them apart those are that are
    // looked at.
    block: u32,
    step: u32,
};

@group(0) @binding(0) var<uniform> meter: Meter;
// The tracer's: a pixel's light and how many samples it is of, then the sum of
// its first colours; and, second of six, the sum of its first normals and how
// many samples met anything.
@group(0) @binding(1) var<storage, read> sum: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> aux: array<vec4<f32>>;
// Lux, or less than nothing where there is too little to say.
@group(0) @binding(3) var<storage, read_write> blocks: array<f32>;

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@compute @workgroup_size(8, 8)
fn read_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let across = (meter.size + meter.block - 1u) / meter.block;
    if (id.x >= across.x || id.y >= across.y) {
        return;
    }
    let first = id.xy * meter.block;
    let end = min(first + meter.block, meter.size);
    var light = 0.0;
    var colour = 0.0;
    var met = 0.0;
    var looked = 0.0;
    for (var y = first.y; y < end.y; y = y + meter.step) {
        for (var x = first.x; x < end.x; x = x + meter.step) {
            let p = y * meter.size.x + x;
            let s = sum[p * 2u];
            looked = looked + 1.0;
            // A pixel with sky in it is as bright as the sky, which says
            // nothing of what stands under it.
            if (s.w < 1.0 || aux[p * 6u + 1u].w < s.w - 0.5) {
                continue;
            }
            met = met + 1.0;
            light = light + luminance(s.rgb) / s.w;
            colour = colour + luminance(sum[p * 2u + 1u].rgb) / s.w;
        }
    }
    var lux = -1.0;
    if (met > 0.0 && met * 4.0 >= looked) {
        // What a surface sends on is what falls on it times its colour, over
        // pi. Nothing is blacker than soot: what a black thing shows beyond
        // that is its gloss.
        lux = 3.14159265 * light / max(colour, 0.05 * met);
    }
    blocks[id.y * across.x + id.x] = lux;
}
