// Shared atlas-backed Light Cookie projection and zero-bleed bilinear sampling
// (ADR-0001). Prepended before `light.wgsl` and `volumetrics.wgsl`; declares no
// `@group`/`@binding` so each pass binds the sprite table and atlas at its own slots.

struct CookieSpriteInfo {
    xy: u32,
    wh: u32,
    pivot: u32,
    page: u32,
};

// Planar UV for a point light across `[-radius * scale, +radius * scale]` centered on the
// light, rotated by `cookie_angle` (`xform = [cos_a, sin_a, scale, 0]`).
fn cookie_point_uv(delta: vec2f, radius: f32, xform: vec4f, offset: vec2f) -> vec2f {
    let rx = delta.x * xform.x + delta.y * xform.y;
    let ry = -delta.x * xform.y + delta.y * xform.x;
    let denom = max(radius * max(xform.z, 0.001), 0.001);
    return vec2f(rx, ry) / denom * 0.5 + 0.5 + offset;
}

// Cone-mapped UV for a spot light: lateral angle normalized by the outer half-angle and
// radial distance `dist / radius`, rotated/scaled around `(0.5, 0.5)` by `xform` and shifted
// by `offset`.
fn cookie_spot_uv(delta: vec2f, radius: f32, dir: vec2f, cone_outer_cos: f32, xform: vec4f, offset: vec2f) -> vec2f {
    let dist = length(delta);
    let right = vec2f(dir.y, -dir.x);
    let forward = dot(delta, dir);
    let side = dot(delta, right);
    let half_angle = max(acos(clamp(cone_outer_cos, -1.0, 1.0)), 0.001);
    let theta = select(0.0, atan2(side, forward), dist > 0.0001);
    let lat = theta / half_angle;
    let rad = dist / max(radius, 0.001);
    let centered = vec2f(lat, rad * 2.0 - 1.0);
    let rx = centered.x * xform.x + centered.y * xform.y;
    let ry = -centered.x * xform.y + centered.y * xform.x;
    let scale = max(xform.z, 0.001);
    return vec2f(rx, ry) / scale * 0.5 + 0.5 + offset;
}

// World-space tiling UV for a directional light: projects `world_pos` into rotated cookie
// axes, adds `offset`, and divides by the world tile size (`xform.z`).
fn cookie_dir_uv(world_pos: vec2f, xform: vec4f, offset: vec2f) -> vec2f {
    let rx = world_pos.x * xform.x + world_pos.y * xform.y;
    let ry = -world_pos.x * xform.y + world_pos.y * xform.x;
    let tile = max(xform.z, 1.0);
    return (vec2f(rx, ry) + offset) / tile;
}

// Manual 4-tap bilinear `textureLoad` clamped strictly inside `[xy, xy + wh - 1]` so
// neighbouring atlas sprites can never bleed. Returns `vec3f(0.0)` outside `[0, 1]`,
// `vec3f(1.0)` for empty/invalid sprite entries, and premultiplied `c.rgb * c.a` inside.
fn sample_cookie_clamped(info: CookieSpriteInfo, atlas: texture_2d_array<f32>, uv: vec2f) -> vec3f {
    if (any(uv < vec2f(0.0)) || any(uv > vec2f(1.0))) {
        return vec3f(0.0);
    }
    let ox = i32(info.xy & 0xffffu);
    let oy = i32(info.xy >> 16u);
    let w = i32(info.wh & 0xffffu);
    let h = i32(info.wh >> 16u);
    let page = info.page & 0xffffu;
    if (w <= 0 || h <= 0 || page >= textureNumLayers(atlas)) {
        return vec3f(1.0);
    }
    let tc = uv * vec2f(f32(w), f32(h)) - 0.5;
    let base = vec2i(floor(tc));
    let f = tc - vec2f(base);
    let max_xy = vec2i(w - 1, h - 1);
    let p0 = clamp(base, vec2i(0), max_xy);
    let p1 = clamp(base + vec2i(1, 1), vec2i(0), max_xy);
    let origin = vec2i(ox, oy);
    let t00 = textureLoad(atlas, origin + vec2i(p0.x, p0.y), page, 0);
    let t10 = textureLoad(atlas, origin + vec2i(p1.x, p0.y), page, 0);
    let t01 = textureLoad(atlas, origin + vec2i(p0.x, p1.y), page, 0);
    let t11 = textureLoad(atlas, origin + vec2i(p1.x, p1.y), page, 0);
    let c0 = mix(t00.rgb, t10.rgb, f.x);
    let c1 = mix(t01.rgb, t11.rgb, f.x);
    return mix(c0, c1, f.y);
}

// Manual 4-tap bilinear `textureLoad` wrapped modulo `wh` strictly inside `[xy, xy + wh - 1]`
// for seamless world-space tiling with zero bleed from neighbouring atlas sprites.
fn sample_cookie_wrapped(info: CookieSpriteInfo, atlas: texture_2d_array<f32>, uv: vec2f) -> vec3f {
    let ox = i32(info.xy & 0xffffu);
    let oy = i32(info.xy >> 16u);
    let w = i32(info.wh & 0xffffu);
    let h = i32(info.wh >> 16u);
    let page = info.page & 0xffffu;
    if (w <= 0 || h <= 0 || page >= textureNumLayers(atlas)) {
        return vec3f(1.0);
    }
    let u = fract(uv);
    let tc = u * vec2f(f32(w), f32(h)) - 0.5;
    let base = vec2i(floor(tc));
    let f = tc - vec2f(base);
    let wh = vec2i(w, h);
    let p0 = ((base % wh) + wh) % wh;
    let p1 = (((base + vec2i(1, 1)) % wh) + wh) % wh;
    let origin = vec2i(ox, oy);
    let t00 = textureLoad(atlas, origin + vec2i(p0.x, p0.y), page, 0);
    let t10 = textureLoad(atlas, origin + vec2i(p1.x, p0.y), page, 0);
    let t01 = textureLoad(atlas, origin + vec2i(p0.x, p1.y), page, 0);
    let t11 = textureLoad(atlas, origin + vec2i(p1.x, p1.y), page, 0);
    let c0 = mix(t00.rgb, t10.rgb, f.x);
    let c1 = mix(t01.rgb, t11.rgb, f.x);
    return mix(c0, c1, f.y);
}
