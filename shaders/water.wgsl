// Low-resolution HDR 2D water volume pass.
// Draws instanced quads covering each active water volume onto `lit[0]` (`LoadOp::Load`),
// sampling `lit[1]` for overhead reflections and underwater refraction, `depth` for layer
// occlusion, `sdf` for shoreline foam, and `light` for light-modulated caustics.

struct WaterVolume {
    rect: vec4f,            // min.x, min.y, size.x, size.y (world pixels)
    shallow_opacity: vec4f, // rgb shallow tint, a opacity (0..1)
    deep_reflection: vec4f, // rgb deep tint, a reflection strength (0..1)
    foam: vec4f,            // rgb shoreline foam colour, a foam_width (px)
    highlight: vec4f,       // rgb 1px meniscus highlight, a active (0 or 1)
    fx: vec4f,              // x refraction px, y caustics strength, z caustics scale, w layer depth
    wave_bounds: vec4f,     // x wave_min_x, y wave_max_x, z wave_min_h, w unused
    wave_meta: vec4u,       // x wave_offset, y wave_cols, z layer, w flags
};

@group(1) @binding(0) var lit_t: texture_2d<f32>;
@group(1) @binding(1) var depth_t: texture_depth_2d;
@group(1) @binding(2) var sdf_t: texture_2d<f32>;
@group(1) @binding(3) var light_t: texture_2d<f32>;
@group(1) @binding(4) var<storage, read> volumes: array<WaterVolume>;
@group(1) @binding(5) var<storage, read> wave_heights: array<f32>;

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) vol_idx: u32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let v = volumes[ii];
    let corner = vec2f(f32(vi & 1u), f32(vi >> 1u));
    let x0 = floor(v.rect.x) - g.origin.x;
    let x1 = ceil(v.rect.x + v.rect.z) - g.origin.x;
    // Expand top bound to accommodate upward wave crests (negative displacement in +y down).
    let y0 = floor(v.rect.y + min(v.wave_bounds.z, 0.0)) - 2.0 - g.origin.y;
    let y1 = ceil(v.rect.y + v.rect.w) - g.origin.y;
    let p = vec2f(mix(x0, x1, corner.x), mix(y0, y1, corner.y));

    var out: VsOut;
    out.pos = vec4f(p.x / g.internal.x * 2.0 - 1.0, 1.0 - p.y / g.internal.y * 2.0, 0.0, 1.0);
    out.vol_idx = ii;
    return out;
}

// Interpolates attached WaterSurface height offset (relative to rect.y) and slope dh/dx at world X.
fn sample_wave(v: WaterVolume, wx: f32) -> vec2f {
    let cols = v.wave_meta.y;
    if (cols < 2u) {
        return vec2f(0.0, 0.0);
    }
    let min_x = v.wave_bounds.x;
    let max_x = v.wave_bounds.y;
    let span = max_x - min_x;
    let base = v.wave_meta.x;
    if (span <= 1e-4) {
        return vec2f(wave_heights[base], 0.0);
    }
    let t = clamp((wx - min_x) / span, 0.0, 1.0);
    let scaled = t * f32(cols - 1u);
    let i0 = min(u32(floor(scaled)), cols - 1u);
    let i1 = min(i0 + 1u, cols - 1u);
    let frac = scaled - f32(i0);
    let h0 = wave_heights[base + i0];
    let h1 = wave_heights[base + i1];
    let h = mix(h0, h1, frac);
    let dx = span / f32(cols - 1u);
    let slope = (h1 - h0) / max(dx, 1.0);
    return vec2f(h, slope);
}

// World-anchored dual-wave interference caustic filaments in [0, 1].
fn caustic_pattern(wp: vec2f, scale: f32, t: f32) -> f32 {
    let p = wp / max(scale, 2.0) * 6.2831853;
    let w1 = sin(p.x + p.y * 0.7 + t * 1.9 + sin(p.y * 0.85 - t * 1.3) * 1.4);
    let w2 = sin(p.x * 0.8 - p.y * 1.15 - t * 1.6 + cos(p.x * 0.95 + t * 1.5) * 1.4);
    let w3 = cos((p.x - p.y) * 0.65 + t * 1.2 + sin((p.x + p.y) * 0.5 - t * 1.1));
    let ridge = 1.0 - abs(w1 + w2) * 0.5;
    let c = pow(clamp(ridge, 0.0, 1.0), 3.0) * (0.65 + 0.35 * (w3 * 0.5 + 0.5));
    return clamp(c, 0.0, 1.0);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4f {
    let v = volumes[in.vol_idx];
    let dims = vec2i(textureDimensions(lit_t));
    let p = clamp(vec2i(floor(in.pos.xy)), vec2i(0), dims - 1);
    let wp = world_px(in.pos.xy);
    let wx = f32(wp.x);
    let wy = f32(wp.y);

    // Clip cleanly to the volume's horizontal span and bottom edge.
    let min_x = floor(v.rect.x);
    let max_x = floor(v.rect.x + v.rect.z);
    let max_y = floor(v.rect.y + v.rect.w);
    if (wx < min_x || wx >= max_x || wy >= max_y) {
        discard;
    }

    // Foreground sprites on higher layers (smaller depth) occlude water cleanly.
    let water_depth = v.fx.w;
    if (textureLoad(depth_t, p, 0) < water_depth - 1e-5) {
        discard;
    }

    // Interpolate wave height at world X; pixels above the wave crest pass through untouched.
    let wave = sample_wave(v, wx + 0.5);
    let surf_y = floor(v.rect.y + wave.x + 0.5);
    let depth_px = wy - surf_y;
    if (depth_px < 0.0) {
        discard;
    }

    let lighting_on = g.params.x > 0.5;
    var scene_light = vec3f(1.0);
    if (lighting_on) {
        scene_light = textureLoad(light_t, p, 0).rgb;
    }

    // Whole-pixel underwater refraction, guarded against sampling foreground occluders.
    let refract_px = v.fx.x;
    var under_p = p;
    if (refract_px > 0.0) {
        let rphase = wy * 0.42 + wx * 0.14 - g.time * 2.8;
        let rdx = i32(round(sin(rphase) * refract_px + wave.y * refract_px * 1.5));
        let cand = vec2i(clamp(p.x + rdx, 0, dims.x - 1), p.y);
        if (textureLoad(depth_t, cand, 0) >= water_depth - 1e-5) {
            under_p = cand;
        }
    }
    let under_rgb = textureLoad(lit_t, under_p, 0).rgb;

    // Depth-tinted water absorption (shallow -> deep), lit by scene light when lighting is on.
    let vol_h = max(v.rect.w, 1.0);
    let depth_t_val = clamp(depth_px / vol_h, 0.0, 1.0);
    let water_tint = mix(v.shallow_opacity.rgb, v.deep_reflection.rgb, depth_t_val) * scene_light;
    let opacity = v.shallow_opacity.a;
    let absorb = clamp(mix(opacity * 0.75, min(opacity * 1.25, 0.96), depth_t_val), 0.0, 1.0);
    var color = mix(under_rgb, water_tint, absorb);

    // World-anchored animated underwater caustics modulated by the scene light buffer.
    let caustics_str = v.fx.y;
    if (caustics_str > 0.0) {
        let c_val = caustic_pattern(vec2f(wx, wy), v.fx.z, g.time);
        let c_depth = mix(1.0, 0.45, depth_t_val);
        let c_light = select(vec3f(0.55), scene_light, lighting_on);
        let c_tint = mix(v.shallow_opacity.rgb, vec3f(1.0), 0.65);
        color += c_tint * (c_val * caustics_str * c_depth) * c_light;
    }

    // Whole-pixel wave-wobbled mirrored reflection with Fresnel-like grazing weight near surface.
    let refl_str = v.deep_reflection.a;
    if (refl_str > 0.0) {
        let surf_iy = i32(surf_y - g.origin.y);
        let raw_refl_y = surf_iy - max(i32(depth_px), 1);
        if (raw_refl_y >= 0 && raw_refl_y < dims.y) {
            var wobble_f = wave.y * min(depth_px * 0.25, 3.0);
            if (refract_px > 0.0) {
                let wphase = depth_px * 0.45 - g.time * 3.4 + wx * 0.16;
                wobble_f += sin(wphase) * min(refract_px, 2.5) * smoothstep(0.0, 6.0, depth_px);
            }
            let refl_p = vec2i(clamp(p.x + i32(round(wobble_f)), 0, dims.x - 1), raw_refl_y);
            let refl_rgb = textureLoad(lit_t, refl_p, 0).rgb;
            let fresnel = mix(1.0, 0.35, depth_t_val);
            let refl_w = clamp(refl_str * fresnel, 0.0, 1.0);
            color = mix(color, refl_rgb, refl_w);
        }
    }

    // SDF-driven animated shoreline foam where 0.0 <= sdf <= foam_width.
    let foam_width = v.foam.a;
    if (foam_width > 0.0) {
        let sdf = textureLoad(sdf_t, p, 0).r;
        if (sdf >= 0.0 && sdf <= foam_width) {
            let d_norm = clamp((sdf - 1.0) / max(foam_width, 1.0), 0.0, 1.0);
            let fwave = sin(wx * 0.45 + wy * 0.35 - g.time * 3.2) * 0.5 + 0.5;
            let foam_str = clamp((1.0 - d_norm) * mix(0.75, 1.0, fwave), 0.0, 1.0);
            let foam_alpha = smoothstep(0.1, 0.6, foam_str);
            let foam_lit = v.foam.rgb * select(vec3f(1.0), max(scene_light, vec3f(0.35)), lighting_on);
            color = mix(color, foam_lit, foam_alpha * 0.9);
        }
    }

    // Crisp 1 px surface meniscus highlight at the waterline row.
    if (depth_px < 0.5 && v.highlight.a > 0.5) {
        let meniscus_light = select(vec3f(1.0), max(scene_light, vec3f(0.5)), lighting_on);
        color = mix(color, v.highlight.rgb * meniscus_light, 0.9);
    }

    return vec4f(max(color, vec3f(0.0)), 1.0);
}
