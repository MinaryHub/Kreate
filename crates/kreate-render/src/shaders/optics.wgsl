// Scene-linear HDR optical post-processing & colour grading pass:
// real-time 16-tap Bokeh DOF, radial chromatic aberration, optical vignette,
// photographic film grain, and contrast/saturation/lift-gamma-gain grading.

struct OpticsParams {
    region: vec2<f32>,
    alloc: vec2<f32>,
    // x: dof_scale (pixels per dioptre), y: focus_distance, z: focal_length_m, w: aperture_m
    dof: vec4<f32>,
    // x: ca_pixels, y: vignette, z: film_grain, w: seed
    lens: vec4<f32>,
    // x: contrast, y: saturation, z: exposure_scale, w: flags (bit 0 = dof_enabled)
    grade: vec4<f32>,
    // xyz: lift, w: pad
    lift: vec4<f32>,
    // xyz: gamma, w: pad
    gamma: vec4<f32>,
    // xyz: gain, w: pad
    gain: vec4<f32>,
    // x: near plane (reversed-Z depth_to_dist = near / max(d, 1e-6)), y: is_ortho, z/w: pad
    proj: vec4<f32>,
};

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var source_sampler: sampler;
@group(0) @binding(3) var<uniform> params: OpticsParams;

@vertex
fn optics_vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(index) - 1) * 2.0;
    let y = f32(i32(index & 1u) * 4 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn coc_radius_at(px: vec2<i32>, max_px: vec2<i32>) -> f32 {
    let p = clamp(px, vec2<i32>(0), max_px);
    let d = textureLoad(depth_tex, p, 0);
    if d <= 1e-6 || params.proj.y > 0.5 {
        return clamp(params.dof.x * 0.5, 0.0, 14.0);
    }
    let dist = params.proj.x / max(d, 1e-6);
    let focus = max(params.dof.y, 1e-3);
    let coc = abs(dist - focus) / max(dist, 1e-3) * params.dof.x;
    return clamp(coc, 0.0, 14.0);
}

fn sample_clamped(uv: vec2<f32>, uv_max: vec2<f32>) -> vec4<f32> {
    let c = clamp(uv, vec2<f32>(0.0), uv_max);
    return textureSampleLevel(source, source_sampler, c, 0.0);
}

@fragment
fn optics_fragment(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let scale = params.region / params.alloc;
    let uv_max = (params.region - vec2<f32>(0.5)) / params.alloc;
    let f = pos.xy / params.region;
    let uv = f * scale;
    let max_px = vec2<i32>(params.region) - vec2<i32>(1);
    let px = vec2<i32>(pos.xy);

    var rgba = sample_clamped(uv, uv_max);

    // 1. Real-time 16-tap Vogel Bokeh Depth of Field (scene-linear HDR).
    let dof_on = (u32(params.grade.w) & 1u) != 0u && params.dof.x > 0.05;
    if dof_on {
        let center_coc = coc_radius_at(px, max_px);
        if center_coc > 0.35 {
            var acc = rgba.rgb;
            var w_sum = 1.0;
            let texel = 1.0 / params.alloc;
            let rot = fract(52.9829189 * fract(0.06711056 * pos.x + 0.00583715 * pos.y)
                + params.lens.w * 0.618034) * 6.2831853;
            for (var k = 1; k <= 15; k++) {
                let rad = center_coc * sqrt(f32(k) / 15.0);
                let ang = rot + f32(k) * 2.3999632;
                let off_px = vec2<f32>(cos(ang), sin(ang)) * rad;
                let tap_px = px + vec2<i32>(off_px);
                let tap_coc = coc_radius_at(tap_px, max_px);
                // Prevent sharp foreground edges from leaking harshly onto background.
                let w = clamp(tap_coc / max(center_coc, 0.5), 0.15, 1.0);
                let tap_c = sample_clamped(uv + off_px * texel, uv_max).rgb;
                acc += tap_c * w;
                w_sum += w;
            }
            rgba = vec4<f32>(acc / w_sum, rgba.a);
        }
    }

    // 2. Radial Chromatic Aberration (subtle edge prism shift).
    let ca = params.lens.x;
    if ca > 0.01 {
        let radial = f - vec2<f32>(0.5);
        let shift = radial * (ca / max(params.alloc.x, 1.0));
        let r = sample_clamped(uv + shift, uv_max).r;
        let b = sample_clamped(uv - shift, uv_max).b;
        rgba = vec4<f32>(r, rgba.g, b, rgba.a);
    }

    var rgb = max(rgba.rgb, vec3<f32>(0.0));

    // 3. Optical Vignette (cos^4-like natural lens falloff).
    let vig = params.lens.y;
    if vig > 0.001 {
        let d2 = dot(f - vec2<f32>(0.5), f - vec2<f32>(0.5)) * 4.0;
        let atten = clamp(1.0 - vig * d2 * 0.65, 0.05, 1.0);
        rgb *= atten * atten;
    }

    // 4. Scene-linear Lift / Gamma / Gain + Contrast + Saturation colour grading.
    let exp_s = max(params.grade.z, 1e-6);
    let graded = rgb * exp_s;
    var g_col = max(graded * params.gain.rgb + params.lift.rgb, vec3<f32>(0.0));
    let inv_gamma = vec3<f32>(1.0) / max(params.gamma.rgb, vec3<f32>(0.05));
    g_col = pow(g_col, inv_gamma);
    let contrast = params.grade.x;
    if abs(contrast - 1.0) > 1e-3 {
        let pivot = 0.18;
        g_col = pivot * pow(max(g_col / pivot, vec3<f32>(1e-6)), vec3<f32>(contrast));
    }
    let sat = params.grade.y;
    if abs(sat - 1.0) > 1e-3 {
        let luma = dot(g_col, vec3<f32>(0.2126, 0.7152, 0.0722));
        g_col = max(mix(vec3<f32>(luma), g_col, sat), vec3<f32>(0.0));
    }
    rgb = g_col / exp_s;

    // 5. Photographic Film Grain (luminance-adaptive subtle texture).
    let grain = params.lens.z;
    if grain > 0.001 {
        let n = fract(sin(dot(pos.xy + vec2<f32>(params.lens.w * 13.7, params.lens.w * 7.3), vec2<f32>(12.9898, 78.233))) * 43758.5453) - 0.5;
        let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        rgb = max(rgb + vec3<f32>(n * grain * 0.12 * (luma + 0.05 / exp_s)), vec3<f32>(0.0));
    }

    return vec4<f32>(rgb, rgba.a);
}
