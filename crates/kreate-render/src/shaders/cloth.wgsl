// A step of a cloth on the graphics card: what `kreate-scene`'s
// `physics::cloth` does on the processor, stage for stage. What each does and
// why is said there.
//
// Each dispatch is a usage scope of its own, so a stage sees all that the one
// before it wrote. Within one nothing reads what another writes: the threads
// and ribs of a dispatch are of one colour, and have no vertex in common.

struct Step {
    gravity: vec3f,
    // The seconds of a part of the step, and one over their square.
    h: f32,
    per: f32,
    // How much of the step a part is, and how much of it is done at the
    // part's end.
    of_step: f32,
    done: f32,
    // What of its speed a vertex keeps in a part.
    keep: f32,
    // The seconds of the step.
    dt: f32,
    // How much of the frame is over at the part's end, for the pins; and when
    // the step begins and ends, for what the cloth touches.
    through: f32,
    before: f32,
    after: f32,
    vertices: u32,
    colliders: u32,
    // Whether the cloth is kept off itself, and by how much.
    layers: u32,
    gap: f32,
}

// The things a dispatch goes over.
struct Run {
    start: u32,
    count: u32,
}

// Where in `table` each part of what does not change begins.
struct Contents {
    folds_at: u32,
    folds: u32,
    tethers_at: u32,
    tethers: u32,
    threads: u32,
    ribs: u32,
    faces_at: u32,
    faces: u32,
    tris: u32,
    creased_at: u32,
    creased: u32,
    creases: u32,
}

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var<uniform> run: Run;
@group(0) @binding(2) var<uniform> contents: Contents;

// Where each vertex is and how easily it is moved, one over its mass and
// nought if it is pinned.
@group(0) @binding(3) var<storage, read_write> x: array<vec4f>;
// Where it was at the end of the last part, and how fast it goes.
@group(0) @binding(4) var<storage, read_write> was: array<vec4f>;
@group(0) @binding(5) var<storage, read_write> v: array<vec4f>;
// Of each vertex: where it was when the step began, the way it faces, what
// the creases push it with.
@group(0) @binding(6) var<storage, read_write> seen: array<vec4f>;

@group(1) @binding(0) var<storage, read> table: array<u32>;
// Where the pinned vertices are when the frame begins and when it ends.
@group(1) @binding(1) var<storage, read> pins: array<vec4f>;
@group(1) @binding(2) var<storage, read_write> planes: array<vec4f>;
// What a vertex is moved by to part it from the rest of the cloth, and how
// many ask for it: whole numbers, which come to the same in any order.
@group(1) @binding(3) var<storage, read_write> moves: array<atomic<i32>>;

const SIDE: u32 = 64u;
// What a push back is worth against a pull, as `PUSHED` there.
const PUSHED: f32 = 0.25;
// How many whole numbers a metre is in `moves`.
const FINE: f32 = 16777216.0;
// Of `seen`, and of `planes`.
const SEEN: u32 = 3u;
const PLANES: u32 = 7u;

fn number(at: u32) -> f32 {
    return bitcast<f32>(table[at]);
}

fn unit(a: vec3f) -> vec3f {
    let long = length(a);
    return select(vec3f(0.0), a / long, long > 1e-20);
}

// The way an edge between two faces faces.
fn facing_of(a: vec3f, b: vec3f, c: vec3f, d: vec3f) -> vec3f {
    let e = b - a;
    return unit(unit(cross(e, c - a)) + unit(cross(d - a, e)));
}

@compute @workgroup_size(SIDE)
fn begin(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= step.vertices {
        return;
    }
    let here = x[i].xyz;
    var up = vec3f(0.0);
    for (var k = table[contents.faces_at + i]; k < table[contents.faces_at + i + 1u]; k++) {
        let t = contents.tris + table[contents.faces + k] * 3u;
        let a = x[table[t]].xyz;
        up += cross(x[table[t + 1u]].xyz - a, x[table[t + 2u]].xyz - a);
    }
    var push = vec3f(0.0);
    for (var k = table[contents.creased_at + i]; k < table[contents.creased_at + i + 1u]; k++) {
        let which = table[contents.creased + k];
        // The four ends, what each counts, how bent, how stiff.
        let c = contents.creases + (which >> 2u) * 10u;
        let n = facing_of(
            x[table[c]].xyz,
            x[table[c + 1u]].xyz,
            x[table[c + 2u]].xyz,
            x[table[c + 3u]].xyz,
        );
        push += n * (number(c + 9u) * number(c + 4u + (which & 3u)) * number(c + 8u));
    }
    seen[i * SEEN] = vec4f(here, 0.0);
    seen[i * SEEN + 1u] = vec4f(unit(up), 0.0);
    seen[i * SEEN + 2u] = vec4f(push, 0.0);
}

@compute @workgroup_size(SIDE)
fn go(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= step.vertices {
        return;
    }
    let light = x[i].w;
    if light == 0.0 {
        let to = mix(pins[i * 2u].xyz, pins[i * 2u + 1u].xyz, step.through);
        x[i] = vec4f(to, 0.0);
        return;
    }
    let old = was[i].xyz;
    var sum = seen[i * SEEN + 2u].xyz;
    var total = 0.0;
    for (var k = table[contents.folds_at + i]; k < table[contents.folds_at + i + 1u]; k++) {
        let q = number(contents.folds + k * 2u + 1u);
        sum -= (was[table[contents.folds + k * 2u]].xyz - old) * q;
        total -= q;
    }
    let bend = sum / (step.per / light + 2.0 * max(total, 0.0));
    let by = (v[i].xyz * step.keep + step.gravity * step.h) * step.h;
    x[i] = vec4f(old + (by + bend), light);
}

@compute @workgroup_size(SIDE)
fn draw(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= run.count {
        return;
    }
    let e = run.start + id.x;
    let t = contents.threads + e * 4u;
    let a = table[t];
    let b = table[t + 1u];
    // One that only pulls has its length written as less than nothing.
    let rest = number(t + 2u);
    let xa = x[a];
    let xb = x[b];
    let d = xb.xyz - xa.xyz;
    let long = length(d);
    if long < 1e-12 {
        return;
    }
    var off = long - abs(rest);
    if off < 0.0 {
        if rest < 0.0 {
            return;
        }
        off *= PUSHED;
    }
    let pull = d * (off / (long * (xa.w + xb.w + number(t + 3u) * step.per)));
    x[a] = vec4f(xa.xyz + pull * xa.w, xa.w);
    x[b] = vec4f(xb.xyz - pull * xb.w, xb.w);
}

@compute @workgroup_size(SIDE)
fn unbend(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= run.count {
        return;
    }
    let e = run.start + id.x;
    let r = contents.ribs + e * 6u;
    let a = table[r];
    let i = table[r + 1u];
    let b = table[r + 2u];
    let wb = number(r + 3u);
    let wa = 1.0 - wb;
    let xa = x[a];
    let xi = x[i];
    let xb = x[b];
    let up = seen[i * SEEN + 1u].xyz;
    let off = dot((xi.xyz - xa.xyz) * wa + (xi.xyz - xb.xyz) * wb, up) - number(r + 4u);
    let heavy = xi.w + xa.w * wa * wa + xb.w * wb * wb + number(r + 5u) * step.per;
    if heavy <= 0.0 {
        return;
    }
    let push = up * (off / heavy);
    x[a] = vec4f(xa.xyz + push * (wa * xa.w), xa.w);
    x[i] = vec4f(xi.xyz - push * xi.w, xi.w);
    x[b] = vec4f(xb.xyz + push * (wb * xb.w), xb.w);
}

@compute @workgroup_size(SIDE)
fn stay(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= step.vertices {
        return;
    }
    let old = was[i].xyz;
    let light = x[i].w;
    var to = x[i].xyz;
    if light != 0.0 {
        if step.layers != 0u {
            let m = i * 4u;
            let count = f32(atomicLoad(&moves[m + 3u]));
            let sum = vec3f(
                f32(atomicLoad(&moves[m])),
                f32(atomicLoad(&moves[m + 1u])),
                f32(atomicLoad(&moves[m + 2u])),
            );
            to += sum / (FINE * max(count, 1.0));
            for (var k = 0u; k < 4u; k++) {
                atomicStore(&moves[m + k], 0);
            }
        }
        for (var k = table[contents.tethers_at + i]; k < table[contents.tethers_at + i + 1u]; k++) {
            let off = to - x[table[contents.tethers + k * 2u]].xyz;
            let far = length(off);
            let most = number(contents.tethers + k * 2u + 1u);
            if far > most {
                to -= off * (1.0 - most / far);
            }
        }
        // Twice where there are two planes: out of the one may be into the
        // other.
        let at = i * PLANES;
        let count = u32(planes[at].x);
        for (var k = 0u; k < count * count; k++) {
            let p = at + 1u + (k % count) * 3u;
            let normal = planes[p].xyz;
            let slip = planes[p + 1u].xyz;
            let short = planes[p].w + planes[p + 1u].w * step.done - dot(normal, to);
            if short <= 0.0 {
                continue;
            }
            to += normal * short;
            let slid = to - old - slip * step.of_step;
            let along = slid - normal * dot(slid, normal);
            let far = length(along);
            if far > 1e-9 {
                to -= along * min(short * planes[p + 2u].x / far, 1.0);
            }
        }
        x[i] = vec4f(to, light);
    }
    v[i] = vec4f((to - old) / step.h, 0.0);
    was[i] = vec4f(to, 0.0);
}
