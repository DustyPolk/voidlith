// Final pass: internal image -> window. Applies the sub-pixel camera offset,
// sharp-bilinear filter (crisp at whole-number scales, 1 px of blending otherwise),
// UI compositing, and optional window-resolution screen filters (SPEC 9.12).

struct Upscale {
    dst_origin: vec2f, // letterboxed rectangle in window pixels
    dst_size: vec2f,
    src_origin: vec2f, // top-left of the visible window inside the internal image
    src_size: vec2f,
    filters0: vec4f, // crt_scanlines, crt_mask, crt_curvature, chromatic_aberration
    filters1: vec4f, // vignette, affect_ui (1.0/0.0), hdr_src (1.0 when sampling HDR lit directly), pixel_snap (1.0/0.0)
};
@group(1) @binding(0) var<uniform> u: Upscale;
@group(1) @binding(1) var src: texture_2d<f32>;
@group(1) @binding(2) var samp: sampler;
@group(1) @binding(3) var ui: texture_2d<f32>;

fn sample_scene(uv: vec2f, scale: vec2f, region: vec2f, dims: vec2f, pixel_snap: bool) -> vec3f {
    let half_px = vec2f(0.5) / u.dst_size;
    let clamped = clamp(uv, half_px, vec2f(1.0) - half_px);
    let texel = u.src_origin + clamped * u.src_size;
    var sample_uv = texel / dims;
    if (pixel_snap) {
        let fl = floor(texel);
        let dist = fract(texel) - 0.5;
        let f = (dist - clamp(dist, -region, region)) * scale + 0.5;
        sample_uv = (fl + f) / dims;
    }
    var rgb = textureSampleLevel(src, samp, sample_uv, 0.0).rgb;
    if (u.filters1.z > 0.5) {
        rgb = soft_clip(rgb);
    }
    return rgb;
}

fn sample_ui(uv: vec2f, scale: vec2f, region: vec2f, pixel_snap: bool) -> vec4f {
    let half_px = vec2f(0.5) / u.dst_size;
    let clamped = clamp(uv, half_px, vec2f(1.0) - half_px);
    let ut = clamped * u.src_size;
    var ui_uv = ut / u.src_size;
    if (pixel_snap) {
        let ud = fract(ut) - 0.5;
        let uf = (ud - clamp(ud, -region, region)) * scale + 0.5;
        ui_uv = (floor(ut) + uf) / u.src_size;
    }
    return textureSampleLevel(ui, samp, ui_uv, 0.0);
}

fn composite_ui(scene: vec3f, over: vec4f) -> vec3f {
    return scene * (1.0 - over.a) + over.rgb;
}

fn sample_composite(uv: vec2f, scale: vec2f, region: vec2f, dims: vec2f, include_ui: bool, pixel_snap: bool) -> vec3f {
    let scene = sample_scene(uv, scale, region, dims, pixel_snap);
    if (!include_ui) {
        return scene;
    }
    let over = sample_ui(uv, scale, region, pixel_snap);
    return composite_ui(scene, over);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let t0 = (pos.xy - u.dst_origin) / u.dst_size;
    if (t0.x < 0.0 || t0.y < 0.0 || t0.x > 1.0 || t0.y > 1.0) { return vec4f(0.0, 0.0, 0.0, 1.0); }
    // Below a scale of 1 (Fit or Stretch into a window smaller than the virtual size) this is plain bilinear.
    let scale = max(u.dst_size / u.src_size, vec2f(1.0));
    let region = 0.5 - 0.5 / scale;
    let dims = vec2f(textureDimensions(src));

    let scanlines = u.filters0.x;
    let mask = u.filters0.y;
    let curvature = u.filters0.z;
    let aberration = u.filters0.w;
    let vignette = u.filters1.x;
    let affect_ui = u.filters1.y > 0.5;
    let pixel_snap = u.filters1.w > 0.5;

    // Fast path: when all filters are off, use smooth bilinear (HD) or exact sharp-bilinear (pixel_snap).
    if (scanlines <= 0.0 && mask <= 0.0 && curvature <= 0.0 && aberration <= 0.0 && vignette <= 0.0) {
        let texel = u.src_origin + t0 * u.src_size;
        var sample_uv = texel / dims;
        if (pixel_snap) {
            let fl = floor(texel);
            let dist = fract(texel) - 0.5;
            let f = (dist - clamp(dist, -region, region)) * scale + 0.5;
            sample_uv = (fl + f) / dims;
        }
        var scene = textureSampleLevel(src, samp, sample_uv, 0.0).rgb;
        if (u.filters1.z > 0.5) {
            scene = soft_clip(scene);
        }

        // The overlay is not shifted by the sub-pixel camera, so interface text stays still.
        let ut = t0 * u.src_size;
        var ui_uv = ut / u.src_size;
        if (pixel_snap) {
            let ud = fract(ut) - 0.5;
            let uf = (ud - clamp(ud, -region, region)) * scale + 0.5;
            ui_uv = (floor(ut) + uf) / u.src_size;
        }
        let over = textureSampleLevel(ui, samp, ui_uv, 0.0);
        return vec4f(composite_ui(scene, over), 1.0);
    }

    // 1. Barrel curvature on normalized display UV.
    var t = t0;
    var in_bounds = true;
    if (curvature > 0.0) {
        let d = t0 * 2.0 - 1.0;
        let k = curvature * 0.25;
        let curved = d * (1.0 + k * dot(d, d));
        t = curved * 0.5 + 0.5;
        if (t.x < 0.0 || t.y < 0.0 || t.x > 1.0 || t.y > 1.0) {
            if (affect_ui) {
                return vec4f(0.0, 0.0, 0.0, 1.0);
            }
            in_bounds = false;
        }
    }

    // 2. Scene (and UI when affect_ui is true), with optional symmetric R/B chromatic aberration.
    var color = vec3f(0.0);
    if (in_bounds) {
        if (aberration > 0.0) {
            let ca = (t - vec2f(0.5)) * (aberration * 0.03);
            let r = sample_composite(t - ca, scale, region, dims, affect_ui, pixel_snap).r;
            let g = sample_composite(t, scale, region, dims, affect_ui, pixel_snap).g;
            let b = sample_composite(t + ca, scale, region, dims, affect_ui, pixel_snap).b;
            color = vec3f(r, g, b);
        } else {
            color = sample_composite(t, scale, region, dims, affect_ui, pixel_snap);
        }

        // 3. Virtual-row-aligned CRT scanlines (fract(t.y * src_size.y) avoids moire aliasing).
        if (scanlines > 0.0) {
            let wave = 0.5 + 0.5 * sin(fract(t.y * u.src_size.y) * 6.2831853);
            color *= 1.0 - scanlines * 0.85 * (1.0 - wave);
        }

        // 4. 3-column RGB aperture-grille phosphor mask derived from physical window pos.x.
        if (mask > 0.0) {
            let col = u32(floor(pos.x)) % 3u;
            var triad = vec3f(0.45, 0.45, 0.45);
            if (col == 0u) {
                triad = vec3f(1.15, 0.45, 0.45);
            } else if (col == 1u) {
                triad = vec3f(0.45, 1.15, 0.45);
            } else {
                triad = vec3f(0.45, 0.45, 1.15);
            }
            color *= mix(vec3f(1.0), triad, mask);
        }

        // 5. Smooth radial vignette darkening toward corners.
        if (vignette > 0.0) {
            let vd = t * 2.0 - 1.0;
            let r2 = dot(vd, vd) * 0.5;
            color *= 1.0 - vignette * smoothstep(0.15, 1.0, r2) * 0.85;
        }
    }

    // 6. When affect_ui is false, composite UI cleanly above all screen filters.
    if (!affect_ui) {
        let over = sample_ui(t0, scale, region, pixel_snap);
        color = composite_ui(clamp(color, vec3f(0.0), vec3f(1.0)), over);
    }

    return vec4f(color, 1.0);
}
