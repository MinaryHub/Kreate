// Lamps that are panels, as the surfaces they are.
//
// A mirror of `kreate_render::area`, held to it by a device test: see there for
// what a linearly transformed cosine is and where its table comes from. It goes
// between `lights.wgsl` and `shading.wgsl` in the composed shader, and reads
// the table from behind the DFG's in the one buffer they share.

/// Where the fitted matrices start in `dfg`: after the DFG table, the sheen's
/// and the averages of both. Two entries to a matrix.
fn ltc_base() -> u32 {
    return 2u * (ALBEDO_LUT * ALBEDO_LUT + ALBEDO_LUT);
}

fn ltc_cell(x: u32, y: u32) -> vec4<f32> {
    let i = ltc_base() + 2u * (y * ALBEDO_LUT + x);
    return vec4<f32>(dfg[i], dfg[i + 1u]);
}

/// The matrix a panel is carried through, as its four numbers that are not
/// nought or one: see `area::inverse_at`.
fn ltc_at(nov: f32, roughness: f32) -> vec4<f32> {
    let x = lut_index(nov);
    let y = lut_index(roughness);
    let x0 = u32(floor(x));
    let y0 = u32(floor(y));
    let x1 = min(x0 + 1u, ALBEDO_LUT - 1u);
    let y1 = min(y0 + 1u, ALBEDO_LUT - 1u);
    let near = mix(ltc_cell(x0, y0), ltc_cell(x1, y0), x - floor(x));
    let far = mix(ltc_cell(x0, y1), ltc_cell(x1, y1), x - floor(x));
    return mix(near, far, y - floor(y));
}

fn ltc_carry(m: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(m.x * v.x + m.y * v.z, v.y, m.z * v.x + m.w * v.z);
}

/// A panel seen from a point: its middle, and from there to the middles of two
/// of its sides.
struct Face {
    middle: vec3<f32>,
    across: vec3<f32>,
    along: vec3<f32>,
    round: bool,
}

/// Whether a light is a panel.
fn is_face(light: Light) -> bool {
    return (light.flags & FLAG_FACE) != 0u;
}

fn face_of(light: Light, position: vec3<f32>) -> Face {
    var f: Face;
    f.middle = light.position.xyz - position;
    f.across = lights[light.index].across.xyz;
    f.along = lights[light.index].along.xyz;
    f.round = lights[light.index].across.w > 1.5;
    return f;
}

/// So small from there that it is the point in its middle: a hundredth of a
/// radian, where what an outline adds up to is lost in the rounding.
fn face_is_a_point(light: Light, position: vec3<f32>) -> bool {
    let away = light.position.xyz - position;
    return lights[light.index].along.w * dot(away, away) > 1e4;
}

/// The panel in the frame whose columns are the given vectors.
fn face_in(f: Face, x: vec3<f32>, y: vec3<f32>, z: vec3<f32>) -> Face {
    var g: Face;
    g.middle = vec3<f32>(dot(x, f.middle), dot(y, f.middle), dot(z, f.middle));
    g.across = vec3<f32>(dot(x, f.across), dot(y, f.across), dot(z, f.across));
    g.along = vec3<f32>(dot(x, f.along), dot(y, f.along), dot(z, f.along));
    g.round = f.round;
    return g;
}

fn face_edge(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let c = cross(a, b);
    let sine = length(c);
    if sine < 1e-7 {
        return 0.0;
    }
    return c.z / sine * atan2(sine, dot(a, b));
}

fn flat_unit(v: vec3<f32>) -> vec3<f32> {
    let l = length(v.xy);
    if l < 1e-12 {
        return vec3<f32>(0.0);
    }
    return vec3<f32>(v.xy / l, 0.0);
}

/// What the edges of an outline add up to so far, and which way it goes under
/// the surface and comes up again.
struct Rim {
    sum: f32,
    down: vec3<f32>,
    up: vec3<f32>,
    cut: bool,
}

/// One edge more, carried through `m`, as far as it is over the surface then:
/// a step of `area::seen_share`.
fn rim_edge(rim: ptr<function, Rim>, m: vec4<f32>, one: vec3<f32>, other: vec3<f32>) {
    var start = ltc_carry(m, one);
    var end = ltc_carry(m, other);
    if start.z > 0.0 || end.z > 0.0 {
        if start.z <= 0.0 || end.z <= 0.0 {
            let on = start + (end - start) * (start.z / (start.z - end.z));
            if start.z <= 0.0 {
                start = vec3<f32>(on.xy, 0.0);
                (*rim).up = flat_unit(on);
            } else {
                end = vec3<f32>(on.xy, 0.0);
                (*rim).down = flat_unit(on);
            }
            (*rim).cut = true;
        }
        if dot(start, start) > 0.0 && dot(end, end) > 0.0 {
            (*rim).sum += face_edge(normalize(start), normalize(end));
        }
    }
}

/// The share of a cosine lobe about Z that the panel fills once carried through
/// `m`: `area::seen_share` of what `area::above` leaves of `area::outline`.
///
/// Corner by corner, with none of them kept: a list of corners is what the
/// older of DirectX's compilers cannot write to in a loop.
fn face_share(f: Face, m: vec4<f32>) -> f32 {
    // Each corner is the last turned on by a quarter or an eighth: a square's,
    // or those of an octagon as large as the circle.
    var corner = vec2<f32>(-1.0, 1.0);
    var turn = vec2<f32>(0.0, 1.0);
    var count = 4u;
    if f.round {
        // Half an eighth before the first, by how far out they are.
        corner = vec2<f32>(0.9736834, -0.4033129);
        turn = vec2<f32>(0.70710678, 0.70710678);
        count = 8u;
    }
    var rim: Rim;
    // Where the outline goes under the surface itself, and comes up again.
    var leaves = vec3<f32>(0.0);
    var enters = vec3<f32>(0.0);
    var halved = false;
    var a = f.middle + f.across * corner.x + f.along * corner.y;
    for (var i = 0u; i < count; i = i + 1u) {
        corner = vec2<f32>(
            corner.x * turn.x - corner.y * turn.y,
            corner.x * turn.y + corner.y * turn.x,
        );
        let b = f.middle + f.across * corner.x + f.along * corner.y;
        if a.z > 0.0 || b.z > 0.0 {
            var start = a;
            var end = b;
            if a.z <= 0.0 || b.z <= 0.0 {
                let on = vec3<f32>((a + (b - a) * (a.z / (a.z - b.z))).xy, 0.0);
                if a.z <= 0.0 {
                    start = on;
                    enters = on;
                } else {
                    end = on;
                    leaves = on;
                }
                halved = true;
            }
            rim_edge(&rim, m, start, end);
        }
        a = b;
    }
    if halved {
        rim_edge(&rim, m, leaves, enters);
    }
    if rim.cut {
        rim.sum += face_edge(rim.down, rim.up);
    }
    return min(abs(rim.sum) * 0.15915494, 1.0);
}

/// The share of a mirror lobe the panel fills: `area::gloss_share`.
fn face_gloss(f: Face, nov: f32, roughness: f32) -> f32 {
    let m = ltc_at(nov, roughness);
    // What of the fitted lobe is over the surface: `area::over_the_surface`.
    let over = 0.5 + 0.5 * m.x * inverseSqrt(max(m.x * m.x + m.z * m.z, 1e-24));
    return min(face_share(f, m) / over, 1.0);
}

/// How much of a panel's own light comes from its face as seen from the point,
/// where a grid in front of it lets less by aside: `area::beam_over`.
fn face_beam(f: Face, axis: vec3<f32>, narrowness: f32) -> f32 {
    if narrowness <= 0.0 {
        return 1.0;
    }
    var through = 0.0;
    var whole = 0.0;
    for (var i = 0u; i < 9u; i = i + 1u) {
        let u = (f32(i % 3u) - 1.0) * 0.66666667;
        let v = (f32(i / 3u) - 1.0) * 0.66666667;
        let way = f.middle + f.across * u + f.along * v;
        let d2 = max(dot(way, way), 1e-12);
        let c = -dot(way, axis) * inverseSqrt(d2);
        if c <= 0.0 {
            continue;
        }
        let weight = c / d2;
        whole += weight;
        through += weight * max(1.0 - narrowness * sqrt(max(1.0 - c * c, 0.0)) / c, 0.0);
    }
    return select(0.0, through / whole, whole > 0.0);
}

/// The shares of a panel's light that a surface scatters, mirrors and mirrors
/// in its varnish: what `ambient_weights` are for.
struct FaceSeen {
    scattered: f32,
    mirrored: f32,
    varnish: f32,
}

/// `normal` is the surface's, `bent` the one its reflection is about: see
/// `reflection_normal`.
fn face_seen(
    f: Face,
    normal: vec3<f32>,
    bent: vec3<f32>,
    view: vec3<f32>,
    roughness: f32,
    coat: f32,
    coat_roughness: f32,
) -> FaceSeen {
    var out: FaceSeen;
    let nov = clamp(dot(normal, view), 1e-4, 1.0);
    let x = face_frame(normal, view);
    let here = face_in(f, x, cross(normal, x), normal);
    out.scattered = face_share(here, vec4<f32>(1.0, 0.0, 0.0, 1.0));
    var lobe = here;
    if any(bent != normal) {
        let bx = face_frame(bent, view);
        lobe = face_in(f, bx, cross(bent, bx), bent);
    }
    out.mirrored = face_gloss(lobe, nov, roughness);
    out.varnish = 0.0;
    if coat > 0.0 {
        out.varnish = face_gloss(here, nov, coat_roughness);
    }
    return out;
}

/// Along the surface, toward the viewer.
fn face_frame(n: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let level = v - n * dot(n, v);
    let l = length(level);
    if l > 1e-6 {
        return level / l;
    }
    let other = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
    return normalize(cross(n, other));
}
