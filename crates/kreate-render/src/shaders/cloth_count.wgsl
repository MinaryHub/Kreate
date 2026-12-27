// How many groups what `cloth_layers.wgsl` found is gone over in. A shader of
// its own, since what a dispatch takes its size from may not be written by it.

@group(0) @binding(0) var<storage, read_write> found: array<atomic<u32>>;
@group(0) @binding(1) var<storage, read_write> groups: array<u32>;
@group(0) @binding(2) var<uniform> room: vec4u;

const SIDE: u32 = 64u;

// Of what there are so many of: how much of it there is room for, and the
// most there ever was, which says afterwards whether that was enough.
fn count(which: u32) {
    let all = atomicLoad(&found[which]);
    atomicMax(&found[which + 2u], all);
    groups[which * 3u] = (min(all, room[which]) + SIDE - 1u) / SIDE;
    groups[which * 3u + 1u] = 1u;
    groups[which * 3u + 2u] = 1u;
}

@compute @workgroup_size(1)
fn count_finds() {
    count(0u);
}

@compute @workgroup_size(1)
fn count_pairs() {
    count(1u);
}
