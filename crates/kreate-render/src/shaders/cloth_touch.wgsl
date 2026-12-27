// What a cloth on the graphics card lies on: `physics::cloth::touch` and
// `physics::collide` of `kreate-scene`, stage for stage.

struct Step {
    gravity: vec3f,
    h: f32,
    per: f32,
    of_step: f32,
    done: f32,
    keep: f32,
    dt: f32,
    through: f32,
    // When of the frame the step begins and ends.
    before: f32,
    after: f32,
    vertices: u32,
    colliders: u32,
    layers: u32,
    gap: f32,
}

// A part of a collider's tree. A leaf has `count` triangles from `first` on;
// any other has two parts, `first` and the one after it.
struct Node {
    low: vec3f,
    first: u32,
    high: vec3f,
    count: u32,
}

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(3) var<storage, read_write> x: array<vec4f>;
@group(0) @binding(4) var<storage, read_write> was: array<vec4f>;
@group(0) @binding(5) var<storage, read_write> v: array<vec4f>;
@group(0) @binding(6) var<storage, read_write> seen: array<vec4f>;

@group(1) @binding(0) var<storage, read_write> planes: array<vec4f>;
@group(1) @binding(1) var<storage, read> nodes: array<Node>;
// Two for each vertex of the colliders: where it is when the frame begins,
// and when it ends.
@group(1) @binding(2) var<storage, read> points: array<vec4f>;
// Eight for each collider, see `head`, and then the triangles.
@group(1) @binding(3) var<storage, read> solid: array<u32>;

const SIDE: u32 = 64u;
const SEEN: u32 = 3u;
const PLANES: u32 = 7u;
// How fast one that starts out too near is let out, metres a second.
const LET_OUT: f32 = 0.5;
const DEEP: u32 = 48u;
const FAR: f32 = 1e30;

struct Head {
    root: u32,
    tris: u32,
    points: u32,
    gap: f32,
    grip: f32,
    // How far a point of it goes in the frame at the most.
    stride: f32,
}

fn head(c: u32) -> Head {
    let at = c * 8u;
    return Head(
        solid[at],
        solid[at + 1u],
        solid[at + 2u],
        bitcast<f32>(solid[at + 3u]),
        bitcast<f32>(solid[at + 4u]),
        bitcast<f32>(solid[at + 5u]),
    );
}

struct Corners {
    a: vec3f,
    b: vec3f,
    c: vec3f,
}

fn corner(h: Head, t: u32, k: u32, when: f32) -> vec3f {
    let p = (h.points + solid[h.tris + t * 3u + k]) * 2u;
    return mix(points[p].xyz, points[p + 1u].xyz, when);
}

fn corners(h: Head, t: u32, when: f32) -> Corners {
    return Corners(corner(h, t, 0u, when), corner(h, t, 1u, when), corner(h, t, 2u, when));
}

fn unit(a: vec3f) -> vec3f {
    let long = length(a);
    return select(vec3f(0.0), a / long, long > 1e-20);
}

// What each corner counts in the point of a triangle nearest `p`.
fn weights_on(p: vec3f, t: Corners) -> vec3f {
    let ab = t.b - t.a;
    let ac = t.c - t.a;
    let ap = p - t.a;
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return vec3f(1.0, 0.0, 0.0);
    }
    let bp = p - t.b;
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
    let cp = p - t.c;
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

fn weigh(t: Corners, w: vec3f) -> vec3f {
    return t.a * w.x + t.b * w.y + t.c * w.z;
}

// How far a point is from a box, squared.
fn to_box(p: vec3f, n: Node) -> f32 {
    let d = max(max(n.low - p, p - n.high), vec3f(0.0));
    return dot(d, d);
}

struct On {
    // Which triangle, and one more: nought is none.
    triangle: u32,
    weights: vec3f,
}

// The place on a collider nearest `p`, if there is one within `reach`.
fn nearest(h: Head, p: vec3f, reach: f32, when: f32) -> On {
    var best = reach * reach;
    var on = On(0u, vec3f(0.0));
    var stack: array<u32, DEEP>;
    var top = 1u;
    stack[0] = 0u;
    while top > 0u {
        top--;
        let n = nodes[h.root + stack[top]];
        if to_box(p, n) > best {
            continue;
        }
        if n.count == 0u {
            if top + 2u <= DEEP {
                // The nearer of the two is looked at first.
                let left = to_box(p, nodes[h.root + n.first]);
                let right = to_box(p, nodes[h.root + n.first + 1u]);
                let nearer = select(0u, 1u, right < left);
                stack[top] = n.first + 1u - nearer;
                stack[top + 1u] = n.first + nearer;
                top += 2u;
            }
            continue;
        }
        for (var k = n.first; k < n.first + n.count; k++) {
            let t = corners(h, k, when);
            let w = weights_on(p, t);
            let off = weigh(t, w) - p;
            let far = dot(off, off);
            if far <= best {
                best = far;
                on = On(k + 1u, w);
            }
        }
    }
    return on;
}

// A triangle's own axes, its normal the last of them.
fn axes(t: Corners) -> mat3x3f {
    let z = unit(cross(t.b - t.a, t.c - t.a));
    let e = t.b - t.a;
    let u = unit(e - z * dot(e, z));
    return mat3x3f(u, cross(z, u), z);
}

@compute @workgroup_size(SIDE)
fn touch(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= step.vertices {
        return;
    }
    let at = i * PLANES;
    var count = 0u;
    var clear = FAR;
    var slack: array<f32, 2>;
    if x[i].w != 0.0 {
        let p = x[i].xyz;
        let by = (v[i].xyz + step.gravity * step.dt) * step.dt;
        for (var c = 0u; c < step.colliders; c++) {
            let h = head(c);
            let go = length(by) * 1.5 + h.stride * (step.after - step.before);
            clear = min(clear, go);
            let on = nearest(h, p, h.gap + go, step.before);
            if on.triangle == 0u {
                continue;
            }
            let t = corners(h, on.triangle - 1u, step.before);
            let point = weigh(t, on.weights);
            let off = p - point;
            let apart = length(off);
            let own = axes(t);
            var way = own[2];
            if apart > 1e-7 {
                way = off / apart;
            }
            way = way * own;
            // Where that place is and how it lies at the end of the step.
            let ended = corners(h, on.triangle - 1u, step.after);
            let normal = unit(axes(ended) * way);
            let slip = weigh(ended, on.weights) - point;
            let room = min(h.gap, apart);
            let rise = dot(normal, slip) + min(h.gap, room + LET_OUT * step.dt) - room;
            let loose = apart - h.gap;
            // The two that are nearest, should there be more.
            var place = count;
            if count > 0u && loose < slack[0] {
                place = 0u;
            } else if count > 1u && loose < slack[1] {
                place = 1u;
            }
            if place > 1u {
                continue;
            }
            if place == 0u && count > 0u {
                slack[1] = slack[0];
                for (var k = 0u; k < 3u; k++) {
                    planes[at + 4u + k] = planes[at + 1u + k];
                }
            }
            slack[place] = loose;
            planes[at + 1u + place * 3u] = vec4f(normal, dot(normal, point) + room);
            planes[at + 2u + place * 3u] = vec4f(slip, rise);
            planes[at + 3u + place * 3u] = vec4f(h.grip, f32(c), 0.0, 0.0);
            count = min(count + 1u, 2u);
        }
    }
    planes[at] = vec4f(f32(count), clear, 0.0, 0.0);
}

// How far along `way` from `old` a triangle is met, or nothing under zero.
fn meets(old: vec3f, way: vec3f, t: Corners) -> f32 {
    let e1 = t.b - t.a;
    let e2 = t.c - t.a;
    let p = cross(way, e2);
    let det = dot(e1, p);
    if abs(det) < 1e-20 {
        return -1.0;
    }
    let s = old - t.a;
    let u = dot(s, p) / det;
    let q = cross(s, e1);
    let w = dot(way, q) / det;
    if u < 0.0 || w < 0.0 || u + w > 1.0 {
        return -1.0;
    }
    return dot(e2, q) / det;
}

fn into_box(old: vec3f, over: vec3f, n: Node, most: f32) -> bool {
    let a = (n.low - old) * over;
    let b = (n.high - old) * over;
    let near = max(max(min(a.x, b.x), min(a.y, b.y)), max(min(a.z, b.z), 0.0));
    let far = min(min(max(a.x, b.x), max(a.y, b.y)), min(max(a.z, b.z), most));
    return near <= far;
}

struct Crossing {
    far: f32,
    normal: vec3f,
}

// The first of a collider's triangles between `old` and `to`.
fn crossing(h: Head, old: vec3f, to: vec3f, when: f32) -> Crossing {
    var out = Crossing(-1.0, vec3f(0.0));
    let d = to - old;
    let long = length(d);
    if long < 1e-7 {
        return out;
    }
    let way = d / long;
    let held = select(way, vec3f(1e-12), abs(way) < vec3f(1e-12));
    let over = 1.0 / held;
    var most = long;
    var stack: array<u32, DEEP>;
    var top = 1u;
    stack[0] = 0u;
    while top > 0u {
        top--;
        let n = nodes[h.root + stack[top]];
        if !into_box(old, over, n, most) {
            continue;
        }
        if n.count == 0u {
            if top + 2u <= DEEP {
                stack[top] = n.first;
                stack[top + 1u] = n.first + 1u;
                top += 2u;
            }
            continue;
        }
        for (var k = n.first; k < n.first + n.count; k++) {
            let t = corners(h, k, when);
            let far = meets(old, way, t);
            if far >= 0.0 && far <= most {
                most = far;
                out = Crossing(far, unit(cross(t.b - t.a, t.c - t.a)));
            }
        }
    }
    return out;
}

// Nothing that ended up on the wrong side of a collider stays there.
@compute @workgroup_size(SIDE)
fn keep_out(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    if i >= step.vertices || x[i].w == 0.0 {
        return;
    }
    let at = i * PLANES;
    let count = u32(planes[at].x);
    let start = seen[i * SEEN].xyz;
    let here = x[i].xyz;
    if count == 0u && distance(here, start) <= planes[at].y {
        return;
    }
    var to = here;
    for (var c = 0u; c < step.colliders; c++) {
        let h = head(c);
        var old = start;
        for (var k = 0u; k < count; k++) {
            if u32(planes[at + 3u + k * 3u].y) == c {
                old += planes[at + 2u + k * 3u].xyz;
            }
        }
        let hit = crossing(h, old, to, step.after);
        if hit.far >= 0.0 {
            let point = old + unit(to - old) * hit.far;
            let side = select(-hit.normal, hit.normal, dot(old - point, hit.normal) >= 0.0);
            to = point + side * h.gap;
            continue;
        }
        let least = h.gap * 0.5;
        let on = nearest(h, to, least, step.after);
        if on.triangle != 0u {
            let off = to - weigh(corners(h, on.triangle - 1u, step.after), on.weights);
            let apart = length(off);
            if apart > 1e-7 {
                to += off * ((least - apart) / apart);
            }
        }
    }
    if any(to != here) {
        x[i] = vec4f(to, x[i].w);
        was[i] = vec4f(to, 0.0);
        v[i] = vec4f(v[i].xyz + (to - here) / step.dt, 0.0);
    }
}
