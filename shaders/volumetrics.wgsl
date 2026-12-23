// Volumetric SDF god rays (SPEC.md section 9.4).
// Marches opt-in directional, spot, and point lights through the Jump-Flood SDF with
// world-anchored Bayer jitter and wind-drifted 2D dust noise. Writes isolated shafts to
// location 0 (`volumetrics`) and additively blends the same scatter into location 1 (`lit[0]`).

struct VolLight {
    pos_rad_str: vec4f,  // xy world pos, z radius (0 = directional), w volumetric strength
    color: vec4f,        // rgb linear colour * intensity
    dir_cone: vec4f,     // xy normalized direction, zw spot cone cosines (-2 for none)
    cookie_xform: vec4f, // cos(angle), sin(angle), scale, 0
    cookie_offset: vec2f,// UV offset for point/spot; world-pixel scroll for directional
    cookie_id: u32,      // 0 = no cookie; sprite.0 + 1 = atlas sprite index
    _cookie_pad: u32,
};

struct VolParams {
    counts: vec4u, // x light count, y steps, z bands
    params: vec4f, // x density, y dust_strength, z dust_scale, w dust_speed
};

@group(1) @binding(0) var<uniform> vp: VolParams;
@group(1) @binding(1) var sdf_t: texture_2d<f32>;
@group(1) @binding(2) var samp: sampler;
@group(1) @binding(3) var<storage, read> vol_lights: array<VolLight>;
@group(1) @binding(4) var<storage, read> cookie_sprites: array<CookieSpriteInfo>;
@group(1) @binding(5) var cookie_atlas: texture_2d_array<f32>;

struct VolOut {
    @location(0) isolated: vec4f,
    @location(1) additive: vec4f,
};

fn dust_noise(wp: vec2f) -> f32 {
    let i = floor(wp);
    let f = wp - i;
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2f(1.0, 0.0));
    let c = hash21(i + vec2f(0.0, 1.0));
    let d = hash21(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn dust_at(world_pos: vec2f) -> f32 {
    if (vp.params.y <= 0.001) { return 1.0; }
    let scale = max(vp.params.z, 4.0);
    // Drift slowly even in still air, and carry along the scene wind when present.
    let drift = (g.wind.xy * 6.0 + vec2f(0.4, -0.7)) * (g.time * vp.params.w);
    let p = (world_pos - drift) / scale;
    let n = dust_noise(p) * 0.65 + dust_noise(p * 2.13 + vec2f(17.3, 9.1)) * 0.35;
    return mix(1.0, 0.35 + 1.3 * n, vp.params.y);
}

// Soft volumetric visibility along a directional ray toward `to_light`, leaving the internal view.
fn march_dir(start: vec2f, to_light: vec2f, jitter: f32, steps: u32) -> f32 {
    let max_dist = length(g.internal);
    var t = 1.0 + jitter * 2.0;
    var vis = 1.0;
    let limit = max(steps * 2u, 16u);
    for (var i = 0u; i < limit; i++) {
        if (t >= max_dist) { break; }
        let p = start + to_light * t;
        if (any(p < vec2f(0.0)) || any(p >= g.internal)) { break; }
        let d = textureSampleLevel(sdf_t, samp, p / g.internal, 0.0).r;
        if (d < 0.5) { return 0.0; }
        vis = min(vis, 4.5 * d / t);
        t += max(d, 1.5);
    }
    return clamp(vis, 0.0, 1.0);
}

// Soft volumetric visibility from `start` to `target_px` (local point or spot light).
fn march_local(start: vec2f, target_px: vec2f, jitter: f32, steps: u32) -> f32 {
    let to = target_px - start;
    let dist = length(to);
    if (dist < 1.5) { return 1.0; }
    let dir = to / dist;
    var t = 1.0 + jitter * 1.5;
    var vis = 1.0;
    let limit = max(steps, 8u);
    for (var i = 0u; i < limit; i++) {
        if (t >= dist) { break; }
        let d = textureSampleLevel(sdf_t, samp, (start + dir * t) / g.internal, 0.0).r;
        if (d < 0.5) { return 0.0; }
        vis = min(vis, 5.0 * d / t);
        t += max(d, 1.25);
    }
    return clamp(vis, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> VolOut {
    let here_d = textureSampleLevel(sdf_t, samp, pos.xy / g.internal, 0.0).r;
    if (here_d < 0.0) {
        return VolOut(vec4f(0.0), vec4f(0.0));
    }

    let wp_i = world_px(pos.xy);
    let jitter = bayer4(wp_i);
    let world_pos = vec2f(wp_i) + 0.5;
    let dust = dust_at(world_pos);
    let steps = vp.counts.y;

    var total = vec3f(0.0);
    for (var i = 0u; i < vp.counts.x; i++) {
        let l = vol_lights[i];
        let strength = l.pos_rad_str.w * vp.params.x;
        if (strength <= 0.0) { continue; }
        let radius = l.pos_rad_str.z;

        if (radius <= 0.0) {
            // Directional shaft (sun/moon/skylight): marches toward -dir until exiting view.
            var lcolor = l.color.rgb;
            if (l.cookie_id != 0u) {
                let ci = l.cookie_id - 1u;
                if (ci < arrayLength(&cookie_sprites)) {
                    let uv = cookie_dir_uv(pos.xy + g.origin, l.cookie_xform, l.cookie_offset);
                    let ck = sample_cookie_wrapped(cookie_sprites[ci], cookie_atlas, uv);
                    if (max(ck.r, max(ck.g, ck.b)) <= 0.0) { continue; }
                    lcolor *= ck;
                }
            }
            let to_light = -l.dir_cone.xy;
            let vis = march_dir(pos.xy, to_light, jitter, steps);
            if (vis <= 0.001) { continue; }
            // Gentle atmospheric depth gradient along the view so rays read as descending shafts.
            let v_frac = clamp((pos.y - g.guard) / max(g.virt.y, 1.0), 0.0, 1.0);
            let air = mix(1.0, 0.45, v_frac);
            // Sample a second world-anchored dust point slightly up-shaft for streaked shafts.
            let streak = 0.5 * (dust + dust_at(world_pos + to_light * (10.0 + jitter * 6.0)));
            total += lcolor * (vis * air * streak * strength * 0.45);
        } else {
            let lp = l.pos_rad_str.xy - g.origin;
            let to = lp - pos.xy;
            let dist = length(to);
            if (dist >= radius) { continue; }
            var att = 1.0 - dist / radius;
            att = att * att;
            if (l.dir_cone.z > -1.5) {
                att *= smoothstep(l.dir_cone.z, l.dir_cone.w, dot(-to / max(dist, 0.001), l.dir_cone.xy));
            }
            if (att <= 0.001) { continue; }
            var lcolor = l.color.rgb;
            if (l.cookie_id != 0u) {
                let ci = l.cookie_id - 1u;
                if (ci < arrayLength(&cookie_sprites)) {
                    var uv: vec2f;
                    if (l.dir_cone.z > -1.5) {
                        uv = cookie_spot_uv(-to, radius, l.dir_cone.xy, l.dir_cone.z, l.cookie_xform, l.cookie_offset);
                    } else {
                        uv = cookie_point_uv(-to, radius, l.cookie_xform, l.cookie_offset);
                    }
                    let ck = sample_cookie_clamped(cookie_sprites[ci], cookie_atlas, uv);
                    if (max(ck.r, max(ck.g, ck.b)) <= 0.0) { continue; }
                    lcolor *= ck;
                }
            }
            let vis = march_local(pos.xy, lp, jitter, steps);
            if (vis <= 0.001) { continue; }
            let streak = 0.5 * (dust + dust_at(world_pos + (to / max(dist, 0.001)) * min(dist * 0.35, 12.0)));
            total += lcolor * (att * vis * streak * strength * 0.55);
        }
    }

    if (vp.counts.z > 0u) {
        let bands = f32(vp.counts.z);
        let peak = max(total.r, max(total.g, total.b));
        if (peak > 0.0001) {
            let stepped = floor(peak * bands + jitter) / bands;
            total *= stepped / peak;
        }
    }

    let c = vec4f(total, 1.0);
    return VolOut(c, vec4f(total, 0.0));
}
