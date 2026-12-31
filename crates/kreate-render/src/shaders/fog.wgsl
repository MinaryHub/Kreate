// What hangs in the air: fog, or the dust a beam of light is seen in.
//
// As thick everywhere under its base, and over it thinner the higher, or as
// thick as below and ending at a height. So how much of it there is along a
// way has a closed form, and so has how far one gets through so much of it:
// no steps are taken through it but where light falls into it.
//
// All places are from the eye, as the lamps' are.

fn fog_on() -> bool {
    return shading.fog.x > 0.0;
}

/// How thick it is at a height, for one where it is thickest.
fn fog_thick(z: f32) -> f32 {
    if z > shading.fog_color.w {
        return 0.0;
    }
    return exp(-max(z - shading.fog.z, 0.0) * shading.fog.y);
}

/// How much there is over its base up to `z`, in metres of where it is
/// thickest: less than nothing under the base.
fn fog_metres(z: f32) -> f32 {
    let over = min(z, shading.fog_color.w) - shading.fog.z;
    if over <= 0.0 || shading.fog.y <= 0.0 {
        return over;
    }
    return (1.0 - exp(-over * shading.fog.y)) / shading.fog.y;
}

/// How deep the fog is `reach` along `dir`: what gets through is `exp` of it
/// less than nought.
fn fog_depth(begins: vec3<f32>, dir: vec3<f32>, reach: f32) -> f32 {
    if abs(dir.z) < 1e-5 {
        return shading.fog.x * fog_thick(begins.z) * reach;
    }
    let metres = (fog_metres(begins.z + dir.z * reach) - fog_metres(begins.z)) / dir.z;
    return shading.fog.x * max(metres, 0.0);
}

/// Farther than there is anything.
const FOG_FAR: f32 = 1e7;

/// How far along `dir` it is so deep; `FOG_FAR` for one that never is.
fn fog_free(begins: vec3<f32>, dir: vec3<f32>, depth: f32) -> f32 {
    let metres = depth / shading.fog.x;
    if abs(dir.z) < 1e-5 {
        return min(metres / max(fog_thick(begins.z), 1e-12), FOG_FAR);
    }
    let at = fog_metres(begins.z) + metres * dir.z;
    var z = shading.fog.z + at;
    if at > 0.0 && shading.fog.y > 0.0 {
        let left = 1.0 - at * shading.fog.y;
        if left <= 1e-7 {
            return FOG_FAR;
        }
        z = shading.fog.z - log(left) / shading.fog.y;
    }
    // Out at the top, and nothing over it.
    if dir.z > 0.0 && z >= shading.fog_color.w {
        return FOG_FAR;
    }
    return clamp((z - begins.z) / dir.z, 0.0, FOG_FAR);
}

/// How much of the light going one way goes on another `cosine` off it, for
/// each unit of solid angle: Henyey and Greenstein's.
fn fog_sends(cosine: f32) -> f32 {
    let g = shading.fog.w;
    let d = max(1.0 + g * g - 2.0 * g * cosine, 1e-4);
    return (1.0 - g * g) / (4.0 * PI_SHADING * d * sqrt(d));
}

/// The stretch of a ray a lamp that is somewhere shines on, as the lamp sees
/// it: where on the ray it is nearest, how far off it is there, and the angles
/// to either end. What a lamp sends into a stretch goes by the angle it sees
/// it under, so places picked evenly by that angle each bring as much.
struct FogAngle {
    foot: f32,
    off: f32,
    start: f32,
    end: f32,
}

fn fog_angle(toward: vec3<f32>, dir: vec3<f32>, reach: f32, radius: f32) -> FogAngle {
    var a: FogAngle;
    a.foot = dot(toward, dir);
    a.off = max(length(toward - dir * a.foot), max(radius, 1e-3));
    a.start = atan(-a.foot / a.off);
    a.end = atan((reach - a.foot) / a.off);
    return a;
}

/// The place at `u` of the way between the angles, along the ray; and one over
/// the chance for each metre of having picked it.
fn fog_place(a: FogAngle, u: f32, reach: f32) -> vec2<f32> {
    let angle = mix(a.start, a.end, u);
    let along = a.off * tan(angle);
    return vec2<f32>(
        clamp(a.foot + along, 0.0, reach),
        (a.end - a.start) * (a.off + along * along / a.off),
    );
}
