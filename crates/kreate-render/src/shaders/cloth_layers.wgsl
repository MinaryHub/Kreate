// A cloth on the graphics card against itself: `physics::cloth::layers` of
// `kreate-scene`, stage for stage. What each does and why is said there.
//
// What is near what is found once a step: the boxes of two trees, one of the
// faces and one of the edges, are fitted to where all of it goes, every
// corner looks for faces and every edge for edges, and of what they find the
// pairs that are too near, or about to be, are kept. In each part of the step
// every pair then asks to be parted, in whole numbers, since many ask of one
// vertex at once and a sum of those comes to the same in any order.

struct Step {
    gravity: vec3f,
    h: f32,
    per: f32,
    of_step: f32,
    done: f32,
    keep: f32,
    // The seconds of the step.
    dt: f32,
    through: f32,
    before: f32,
    after: f32,
    vertices: u32,
    colliders: u32,
    layers: u32,
    // How far the cloth is kept off itself.
    gap: f32,
}

struct Run {
    start: u32,
    count: u32,
}

// Where in `sheet` each part of what does not change begins, and how much
// there is room for.
struct Layout {
    tris: u32,
    edges: u32,
    // Two for each node of the trees, the faces' and then the edges': a leaf
    // has `count` things from `first` on, any other has two parts, `first`
    // and the one after it.
    nodes: u32,
    order: u32,
    // The nodes, those farthest from the root first.
    levels: u32,
    // How far round each vertex is looked, and where it was at rest.
    off: u32,
    rest: u32,
    // The first of the edges' nodes, and how many nodes there are.
    lines: u32,
    count: u32,
    edge_count: u32,
    // How many finds, and how many pairs, there is room for.
    finds: u32,
    pairs: u32,
    // How many can be remembered, less one: a power of two.
    wrong: u32,
    // Two parts of the sheet that were nearer than this at rest, and face the
    // same way, are beside one another and not on one another.
    reach: f32,
}

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var<uniform> run: Run;
@group(0) @binding(3) var<storage, read_write> x: array<vec4f>;
@group(0) @binding(4) var<storage, read_write> was: array<vec4f>;
@group(0) @binding(5) var<storage, read_write> v: array<vec4f>;
@group(0) @binding(6) var<storage, read_write> seen: array<vec4f>;

@group(1) @binding(0) var<uniform> at: Layout;
@group(1) @binding(1) var<storage, read> sheet: array<u32>;
// Two for each node, its box, and then two for each vertex.
@group(1) @binding(2) var<storage, read_write> boxes: array<vec4f>;
// Counts, see below; of each vertex, whether it is near a face; and then what
// was found, two for each.
@group(1) @binding(3) var<storage, read_write> found: array<atomic<u32>>;
// Four for each pair: its corners, what each counts, the way they are pushed
// apart and how far, and how heavy they are and which they were.
@group(1) @binding(4) var<storage, read_write> pairs: array<vec4u>;
@group(1) @binding(5) var<storage, read_write> moves: array<atomic<i32>>;
// Two for each pair that ended the last step on the wrong side of one
// another: which it is, and which side is the right one.
@group(1) @binding(6) var<storage, read_write> wrong: array<atomic<u32>>;

const SIDE: u32 = 64u;
const SEEN: u32 = 3u;
const FINE: f32 = 16777216.0;
const DEEP: u32 = 48u;

// Of `found`: how many finds and pairs there are, the most there were of
// each, the sum of how the vertices go, and where the rest begins.
const FINDS: u32 = 0u;
const PAIRS: u32 = 1u;
const MOST_FINDS: u32 = 2u;
const MOST_PAIRS: u32 = 3u;
const DRIFT: u32 = 4u;
const NEAR: u32 = 8u;

// As there.
const GRIP: f32 = 0.35;
const NEXT: f32 = 0.7;
const WATCH: f32 = 0.1;

// The bit of a find, or of a pair, that says it is of two edges; and the one
// that says which side is right.
const EDGES: u32 = 0x80000000u;
const PROBES: u32 = 32u;

fn unit(a: vec3f) -> vec3f {
    let long = length(a);
    return select(vec3f(0.0), a / long, long > 1e-20);
}

fn place(i: u32) -> vec3f {
    return seen[i * SEEN].xyz;
}

fn facing(i: u32) -> vec3f {
    return seen[i * SEEN + 1u].xyz;
}

fn rest(i: u32) -> vec3f {
    let r = at.rest + i * 3u;
    return vec3f(bitcast<f32>(sheet[r]), bitcast<f32>(sheet[r + 1u]), bitcast<f32>(sheet[r + 2u]));
}

fn tri(f: u32) -> vec3u {
    let t = at.tris + f * 3u;
    return vec3u(sheet[t], sheet[t + 1u], sheet[t + 2u]);
}

fn edge(e: u32) -> vec2u {
    return vec2u(sheet[at.edges + e * 2u], sheet[at.edges + e * 2u + 1u]);
}

struct Box {
    low: vec3f,
    high: vec3f,
}

// Where vertex `i` goes in the step if nothing stops it.
fn way(i: u32) -> Box {
    let b = (at.count + i) * 2u;
    return Box(boxes[b].xyz, boxes[b + 1u].xyz);
}

fn both(a: Box, b: Box) -> Box {
    return Box(min(a.low, b.low), max(a.high, b.high));
}

fn wider(b: Box, by: f32) -> Box {
    return Box(b.low - by, b.high + by);
}

fn meet_boxes(a: Box, b: Box) -> bool {
    return all(a.low <= b.high) && all(b.low <= a.high);
}

fn way_of_face(f: u32) -> Box {
    let t = tri(f);
    return both(both(way(t.x), way(t.y)), way(t.z));
}

fn way_of_edge(e: u32) -> Box {
    let t = edge(e);
    return both(way(t.x), way(t.y));
}

var<workgroup> going: array<vec3f, SIDE>;

// What a vertex a second is in the sum of them.
fn drift_scale() -> f32 {
    return 1073741824.0 / (64.0 * f32(max(step.vertices, 64u)));
}

// Nothing is found yet; and how all of it goes, which brings no two parts of
// it nearer.
@compute @workgroup_size(1)
fn begin_layers() {
    atomicStore(&found[FINDS], 0u);
    atomicStore(&found[PAIRS], 0u);
    for (var k = 0u; k < 3u; k++) {
        atomicStore(&found[DRIFT + k], 0u);
    }
}

@compute @workgroup_size(SIDE)
fn drift(
    @builtin(global_invocation_id) id: vec3u,
    @builtin(local_invocation_index) k: u32,
) {
    var go = vec3f(0.0);
    if id.x < step.vertices {
        go = clamp(v[id.x].xyz, vec3f(-60.0), vec3f(60.0));
    }
    going[k] = go;
    workgroupBarrier();
    if k == 0u {
        var sum = vec3f(0.0);
        for (var j = 0u; j < SIDE; j++) {
            sum += going[j];
        }
        let whole = vec3i(round(sum * drift_scale()));
        atomicAdd(&found[DRIFT], bitcast<u32>(whole.x));
        atomicAdd(&found[DRIFT + 1u], bitcast<u32>(whole.y));
        atomicAdd(&found[DRIFT + 2u], bitcast<u32>(whole.z));
    }
}

@compute @workgroup_size(SIDE)
fn ways(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= step.vertices {
        return;
    }
    let sum = vec3f(
        f32(bitcast<i32>(atomicLoad(&found[DRIFT]))),
        f32(bitcast<i32>(atomicLoad(&found[DRIFT + 1u]))),
        f32(bitcast<i32>(atomicLoad(&found[DRIFT + 2u]))),
    );
    let all = sum / (drift_scale() * f32(step.vertices));
    let here = place(i);
    let goal = here + (v[i].xyz - all) * step.dt;
    let b = (at.count + i) * 2u;
    boxes[b] = vec4f(min(here, goal), 0.0);
    boxes[b + 1u] = vec4f(max(here, goal), 0.0);
}

// The boxes of the nodes that are so far from the root.
@compute @workgroup_size(SIDE)
fn fit(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= run.count {
        return;
    }
    let n = sheet[at.levels + run.start + id.x];
    let first = sheet[at.nodes + n * 2u];
    let count = sheet[at.nodes + n * 2u + 1u];
    var b: Box;
    if count == 0u {
        b = Box(
            min(boxes[first * 2u].xyz, boxes[first * 2u + 2u].xyz),
            max(boxes[first * 2u + 1u].xyz, boxes[first * 2u + 3u].xyz),
        );
    } else {
        b = Box(vec3f(1e30), vec3f(-1e30));
        for (var k = first; k < first + count; k++) {
            let which = sheet[at.order + k];
            if n < at.lines {
                b = both(b, way_of_face(which));
            } else {
                b = both(b, way_of_edge(which));
            }
        }
    }
    boxes[n * 2u] = vec4f(b.low, 0.0);
    boxes[n * 2u + 1u] = vec4f(b.high, 0.0);
}

// Whether two parts of the sheet, a vertex of each and the way each faces
// given, are beside one another in it.
fn beside(a: u32, faces: vec3f, b: u32, other: vec3f) -> bool {
    let off = rest(a) - rest(b);
    return dot(off, off) < at.reach * at.reach && dot(faces, other) > 0.5;
}

// Whether two things so far apart can come too near in the step: no more of
// it is told here than keeps what is written down short.
fn may_meet(apart: f32, by: f32) -> bool {
    return apart >= 0.0 && apart - by * step.dt < step.gap * (1.0 + WATCH);
}

fn find(a: u32, b: u32) {
    let k = atomicAdd(&found[FINDS], 1u);
    if k < at.finds {
        let to = NEAR + step.vertices + k * 2u;
        atomicStore(&found[to], a);
        atomicStore(&found[to + 1u], b);
    }
}

// Every face near a corner.
@compute @workgroup_size(SIDE)
fn corners(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= step.vertices {
        return;
    }
    let faces = facing(i);
    let around = wider(way(i), bitcast<f32>(sheet[at.off + i]));
    var near = 0u;
    var stack: array<u32, DEEP>;
    var top = 1u;
    stack[0] = 0u;
    while top > 0u {
        top--;
        let n = stack[top];
        if !meet_boxes(Box(boxes[n * 2u].xyz, boxes[n * 2u + 1u].xyz), around) {
            continue;
        }
        let first = sheet[at.nodes + n * 2u];
        let count = sheet[at.nodes + n * 2u + 1u];
        if count == 0u {
            if top + 2u <= DEEP {
                stack[top] = first;
                stack[top + 1u] = first + 1u;
                top += 2u;
            }
            continue;
        }
        for (var k = first; k < first + count; k++) {
            let f = sheet[at.order + k];
            let t = tri(f);
            if any(t == vec3u(i)) || !meet_boxes(way_of_face(f), around) {
                continue;
            }
            let a = place(t.x);
            let b = place(t.y);
            let c = place(t.z);
            if beside(i, faces, t.x, unit(cross(b - a, c - a))) {
                continue;
            }
            near = 1u;
            let go = v[i].xyz;
            let by = max(
                distance(go, v[t.x].xyz),
                max(distance(go, v[t.y].xyz), distance(go, v[t.z].xyz)),
            );
            if may_meet(corner(place(i), a, b, c).apart, by) {
                find(i, f);
            }
        }
    }
    atomicStore(&found[NEAR + i], near);
}

fn is_near(i: u32) -> bool {
    return atomicLoad(&found[NEAR + i]) != 0u;
}

// Every edge near an edge that comes after it. Two that pass one another have
// an end that is near a face.
@compute @workgroup_size(SIDE)
fn lines(@builtin(global_invocation_id) id: vec3u) {
    let e = id.x;
    if e >= at.edge_count {
        return;
    }
    let own = edge(e);
    if !is_near(own.x) && !is_near(own.y) {
        return;
    }
    let faces = unit(facing(own.x) + facing(own.y));
    let around = wider(way_of_edge(e), step.gap * (1.0 + WATCH));
    var stack: array<u32, DEEP>;
    var top = 1u;
    stack[0] = at.lines;
    while top > 0u {
        top--;
        let n = stack[top];
        if !meet_boxes(Box(boxes[n * 2u].xyz, boxes[n * 2u + 1u].xyz), around) {
            continue;
        }
        let first = sheet[at.nodes + n * 2u];
        let count = sheet[at.nodes + n * 2u + 1u];
        if count == 0u {
            if top + 2u <= DEEP {
                stack[top] = first;
                stack[top + 1u] = first + 1u;
                top += 2u;
            }
            continue;
        }
        for (var k = first; k < first + count; k++) {
            let f = sheet[at.order + k];
            if f == e || !meet_boxes(way_of_edge(f), around) {
                continue;
            }
            let t = edge(f);
            // Of two that are both looked for, the first finds the other.
            if f < e && (is_near(t.x) || is_near(t.y)) {
                continue;
            }
            if any(own == t) || any(own == t.yx) {
                continue;
            }
            if beside(own.x, faces, t.x, unit(facing(t.x) + facing(t.y))) {
                continue;
            }
            let go = v[own.x].xyz;
            let turn = distance(go, v[own.y].xyz);
            let by = turn + max(distance(go, v[t.x].xyz), distance(go, v[t.y].xyz));
            let lie = cross_of(place(own.x), place(own.y), place(t.x), place(t.y));
            if may_meet(lie.apart, by) {
                find(e | EDGES, f);
            }
        }
    }
}

// How two things lie: how far apart, the way from the second to the first,
// and what each of the four corners counts. Less than nothing is not at all.
struct Lie {
    apart: f32,
    normal: vec3f,
    weights: vec4f,
}

fn lie_of(off: vec3f, weights: vec4f) -> Lie {
    let apart = length(off);
    return Lie(apart, off / max(apart, 1e-30), weights);
}

// What each corner of a triangle counts in the point of it nearest `p`.
fn weights_on(p: vec3f, a: vec3f, b: vec3f, c: vec3f) -> vec3f {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return vec3f(1.0, 0.0, 0.0);
    }
    let bp = p - b;
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return vec3f(0.0, 1.0, 0.0);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let s = d1 / (d1 - d3);
        return vec3f(1.0 - s, s, 0.0);
    }
    let cp = p - c;
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return vec3f(0.0, 0.0, 1.0);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return vec3f(1.0 - w, 0.0, w);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return vec3f(0.0, 1.0 - w, w);
    }
    return vec3f(va, vb, vc) / (va + vb + vc);
}

// A corner against a face.
fn corner(p: vec3f, a: vec3f, b: vec3f, c: vec3f) -> Lie {
    let w = weights_on(p, a, b, c);
    let off = (p - a) * w.x + (p - b) * w.y + (p - c) * w.z;
    return lie_of(off, vec4f(1.0, -w));
}

// An edge against an edge, where both pass one another between their ends.
fn cross_of(a: vec3f, b: vec3f, c: vec3f, d: vec3f) -> Lie {
    let none = Lie(-1.0, vec3f(0.0), vec4f(0.0));
    let u = b - a;
    let q = d - c;
    let w = a - c;
    let uu = dot(u, u);
    let uq = dot(u, q);
    let qq = dot(q, q);
    let uw = dot(u, w);
    let qw = dot(q, w);
    let det = uu * qq - uq * uq;
    if det <= 1e-6 * uu * qq {
        return none;
    }
    let s = (uq * qw - qq * uw) / det;
    let t = (uu * qw - uq * uw) / det;
    if s < 0.0 || s > 1.0 || t < 0.0 || t > 1.0 {
        return none;
    }
    return lie_of(w + u * s - q * t, vec4f(1.0 - s, s, t - 1.0, -t));
}

// How far two edges are apart, wherever they are.
fn between(a: vec3f, b: vec3f, c: vec3f, d: vec3f) -> f32 {
    let passing = cross_of(a, b, c, d);
    if passing.apart >= 0.0 {
        return passing.apart;
    }
    return min(
        min(corner(a, c, d, d).apart, corner(b, c, d, d).apart),
        min(corner(c, a, b, b).apart, corner(d, a, b, b).apart),
    );
}

// On which side of the second of a pair the first is that is `normal`'s way
// from it.
fn side(edges: bool, a: vec3f, b: vec3f, c: vec3f, d: vec3f, normal: vec3f) -> bool {
    if edges {
        return dot(cross(b - a, d - c), normal) > 0.0;
    }
    return dot(cross(c - b, d - b), normal) > 0.0;
}

// Where in `wrong` a pair is looked for first.
fn hash(a: u32, b: u32) -> u32 {
    var h = a * 0x9e3779b1u ^ (b * 0x85ebca77u);
    h ^= h >> 15u;
    h *= 0xc2b2ae3du;
    return h ^ (h >> 13u);
}

// The right side of a pair that is on the wrong one: 0 if it is not, else 1
// or 2.
fn right_side(a: u32, b: u32) -> u32 {
    var k = hash(a, b);
    for (var n = 0u; n < PROBES; n++) {
        let s = (k & at.wrong) * 2u;
        let who = atomicLoad(&wrong[s]);
        if who == 0u {
            return 0u;
        }
        if who == a + 1u {
            let other = atomicLoad(&wrong[s + 1u]);
            if (other & ~EDGES) == b {
                return 1u + (other >> 31u);
            }
        }
        k++;
    }
    return 0u;
}

// Whether what was found is to be pushed apart.
@compute @workgroup_size(SIDE)
fn meet(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= min(atomicLoad(&found[FINDS]), at.finds) {
        return;
    }
    let find_at = NEAR + step.vertices + id.x * 2u;
    let one = atomicLoad(&found[find_at]);
    let other = atomicLoad(&found[find_at + 1u]);
    let edges = (one & EDGES) != 0u;
    var ends: vec4u;
    if edges {
        ends = vec4u(edge(one & ~EDGES), edge(other));
    } else {
        ends = vec4u(one, tri(other));
    }
    let a = place(ends.x);
    let b = place(ends.y);
    let c = place(ends.z);
    let d = place(ends.w);
    var lie: Lie;
    if edges {
        lie = cross_of(a, b, c, d);
    } else {
        lie = corner(a, b, c, d);
    }
    if lie.apart < 1e-7 {
        return;
    }
    let right = right_side(one, other);
    if right != 0u && (right == 2u) != side(edges, a, b, c, d, lie.normal) {
        lie.apart = -lie.apart;
        lie.normal = -lie.normal;
    }
    // How much nearer they are about to come.
    let w = lie.weights;
    let go = (v[ends.x].xyz * w.x + v[ends.y].xyz * w.y + v[ends.z].xyz * w.z
        + v[ends.w].xyz * w.w) * step.dt;
    let nearest = lie.apart + min(dot(go, lie.normal), 0.0) - step.gap * WATCH;
    if nearest >= step.gap {
        return;
    }
    let ra = rest(ends.x);
    let rb = rest(ends.y);
    let rc = rest(ends.z);
    let rd = rest(ends.w);
    var apart_at_rest: f32;
    if edges {
        apart_at_rest = between(ra, rb, rc, rd);
    } else {
        apart_at_rest = corner(ra, rb, rc, rd).apart;
    }
    let gap = min(step.gap, apart_at_rest * NEXT);
    let light = vec4f(x[ends.x].w, x[ends.y].w, x[ends.z].w, x[ends.w].w);
    let heavy = dot(w * w, light);
    if nearest >= gap || heavy <= 0.0 {
        return;
    }
    let k = atomicAdd(&found[PAIRS], 1u);
    if k < at.pairs {
        pairs[k * 4u] = ends;
        pairs[k * 4u + 1u] = bitcast<vec4u>(w);
        pairs[k * 4u + 2u] = bitcast<vec4u>(vec4f(lie.normal, gap));
        pairs[k * 4u + 3u] = vec4u(bitcast<u32>(1.0 / heavy), one, other, 0u);
    }
}

fn ask(i: u32, by: vec3f) {
    if x[i].w == 0.0 {
        return;
    }
    let whole = vec3i(round(clamp(by * x[i].w, vec3f(-1.0), vec3f(1.0)) * FINE));
    atomicAdd(&moves[i * 4u], whole.x);
    atomicAdd(&moves[i * 4u + 1u], whole.y);
    atomicAdd(&moves[i * 4u + 2u], whole.z);
    atomicAdd(&moves[i * 4u + 3u], 1);
}

// Every pair that is too near asks its corners to part.
@compute @workgroup_size(SIDE)
fn part(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= min(atomicLoad(&found[PAIRS]), at.pairs) {
        return;
    }
    let ends = pairs[id.x * 4u];
    let w = bitcast<vec4f>(pairs[id.x * 4u + 1u]);
    let push = bitcast<vec4f>(pairs[id.x * 4u + 2u]);
    let mass = bitcast<f32>(pairs[id.x * 4u + 3u].x);
    let normal = push.xyz;
    // What each counts comes to nought, so all may be told from one of them.
    let a = x[ends.x].xyz;
    let off = (x[ends.y].xyz - a) * w.y + (x[ends.z].xyz - a) * w.z + (x[ends.w].xyz - a) * w.w;
    let short = push.w - dot(off, normal);
    if short <= 0.0 {
        return;
    }
    let slid = (a - was[ends.x].xyz) * w.x + (x[ends.y].xyz - was[ends.y].xyz) * w.y
        + (x[ends.z].xyz - was[ends.z].xyz) * w.z + (x[ends.w].xyz - was[ends.w].xyz) * w.w;
    // What brings the two that far apart, and holds them from sliding by as
    // much as that push can.
    let along = slid - normal * dot(slid, normal);
    let hold = min(GRIP * short / max(length(along), 1e-12), 1.0);
    let by = (normal * short - along * hold) * mass;
    ask(ends.x, by * w.x);
    ask(ends.y, by * w.y);
    ask(ends.z, by * w.z);
    ask(ends.w, by * w.w);
}

@compute @workgroup_size(SIDE)
fn forget(@builtin(global_invocation_id) id: vec3u) {
    if id.x <= at.wrong {
        atomicStore(&wrong[id.x * 2u], 0u);
    }
}

// The step is over: remembers what is on the wrong side of what.
@compute @workgroup_size(SIDE)
fn settle(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= min(atomicLoad(&found[PAIRS]), at.pairs) {
        return;
    }
    let ends = pairs[id.x * 4u];
    let w = bitcast<vec4f>(pairs[id.x * 4u + 1u]);
    let normal = bitcast<vec4f>(pairs[id.x * 4u + 2u]).xyz;
    let which = pairs[id.x * 4u + 3u];
    let a = x[ends.x].xyz;
    let off = (x[ends.y].xyz - a) * w.y + (x[ends.z].xyz - a) * w.z + (x[ends.w].xyz - a) * w.w;
    if dot(off, normal) > 0.0 {
        return;
    }
    let right = side(
        (which.y & EDGES) != 0u,
        place(ends.x),
        place(ends.y),
        place(ends.z),
        place(ends.w),
        normal,
    );
    var k = hash(which.y, which.z);
    var tries = 0u;
    while tries < PROBES * 2u {
        tries++;
        let s = (k & at.wrong) * 2u;
        // Every pair is there once: whatever is there is another.
        let was_there = atomicCompareExchangeWeak(&wrong[s], 0u, which.y + 1u);
        if was_there.exchanged {
            atomicStore(&wrong[s + 1u], which.z | select(0u, EDGES, right));
            return;
        }
        if was_there.old_value != 0u {
            k++;
        }
    }
}
