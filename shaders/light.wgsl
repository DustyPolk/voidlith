// Direct lighting with shadows marched through the distance field.

struct Light {
    pos: vec2f,          // world pixels
    height: f32,
    radius: f32,
    color: vec3f,
    softness: f32,       // 0 = no shadow; larger = harder edge
    dir: vec2f,          // a spot's axis or a directional light's rays, normalized; zero for a point
    cone: vec2f,         // a spot's cosines of its outer and inner half-angles; -2 for none
    cookie_xform: vec4f, // cos(angle), sin(angle), scale, 0
    cookie_offset: vec2f,// UV offset for point/spot; world-pixel scroll for directional
    cookie_id: u32,      // 0 = no cookie; sprite.0 + 1 = atlas sprite index
    _cookie_pad: u32,
};
// x: lights in the frame, y: light tiles across, z: tiles in all. Each tile of 16 by 16
// pixels lists the lights whose circles reach it, up to 64 (SPEC 9.4): `tiles` holds for
// tile t where its list starts (word 2t) and how long it is (2t + 1), then the lists.
struct LightInfo { count: vec4u };
@group(1) @binding(0) var<uniform> info: LightInfo;
@group(1) @binding(1) var normal_t: texture_2d<f32>;
@group(1) @binding(2) var material_t: texture_2d<f32>;
@group(1) @binding(3) var sdf_t: texture_2d<f32>;
@group(1) @binding(4) var seeds_t: texture_2d<f32>;
@group(1) @binding(5) var samp: sampler;
@group(1) @binding(6) var<storage, read> lights: array<Light>;
@group(1) @binding(7) var<storage, read> tiles: array<u32>;
@group(1) @binding(8) var sky_t: texture_2d<f32>;
@group(1) @binding(9) var<storage, read> cookie_sprites: array<CookieSpriteInfo>;
@group(1) @binding(10) var cookie_atlas: texture_2d_array<f32>;
const TILE: u32 = 16u;

struct LiquidTable {
    skipped: array<vec4f, 224>,
    light_absorb: array<vec4f, 64>,
};
struct LiquidTerrain { origin_size: vec4f, mid: vec4f, tail: vec4f };
@group(2) @binding(0) var liquid_mat: texture_2d<u32>;
@group(2) @binding(1) var<uniform> liquid_tab: LiquidTable;
@group(2) @binding(2) var<uniform> liquid_t: LiquidTerrain;
@group(2) @binding(3) var liquid_cells: texture_2d<u32>;
@group(2) @binding(4) var<uniform> liquid_box: vec4f;
const LIQUID_STEPS: u32 = 256u;
const LIQUID_CELL: i32 = 16;
const LIQUID_EDGE: f32 = 0.25;
const SKY_REACH: f32 = 512.0;

fn liquid_transmit(a: vec2f, b: vec2f) -> vec3f {
    if (liquid_t.tail.w < 0.5 || any(liquid_box.zw <= liquid_box.xy)) { return vec3f(1.0); }
    let to = b - a;
    let steps = min(u32(ceil(length(to) / 2.0)), LIQUID_STEPS);
    if (steps == 0u) { return vec3f(1.0); }
    let step = to / f32(steps);
    let ahead = sign(step) * LIQUID_EDGE;
    let first = a + g.origin - liquid_t.origin_size.xy + step * 0.5;
    let size = liquid_t.origin_size.zw;
    let t0 = (liquid_box.xy - 1.0 - first) / step;
    let t1 = (liquid_box.zw + 1.0 - first) / step;
    let across = step != vec2f(0.0);
    let held = (first >= liquid_box.xy - 1.0) & (first < liquid_box.zw + 1.0);
    let enter = select(select(vec2f(1e9), vec2f(-1e9), held), min(t0, t1), across);
    let leave = select(select(vec2f(-1e9), vec2f(1e9), held), max(t0, t1), across);
    let from_t = max(enter.x, enter.y);
    let to_t = min(leave.x, leave.y);
    if (from_t > to_t || to_t < 0.0 || from_t >= f32(steps)) { return vec3f(1.0); }
    let last = min(u32(ceil(to_t)) + 1u, steps);
    var tau = vec3f(0.0);
    var i = u32(max(floor(from_t), 0.0));
    loop {
        if (i >= last) { break; }
        let p = a + step * (f32(i) + 0.5) + g.origin - liquid_t.origin_size.xy;
        if (any(p < vec2f(0.0)) || any(p >= size)) {
            i++;
            continue;
        }
        let q = vec2i(floor(p));
        let cell = q / LIQUID_CELL;
        if (textureLoad(liquid_cells, cell, 0).r == 0u) {
            let lo = vec2f(cell * LIQUID_CELL);
            let wall = select(lo, lo + f32(LIQUID_CELL), step > vec2f(0.0)) - ahead;
            let t = select(vec2f(1e9), (wall - p) / step, across);
            var jump = max(u32(max(min(t.x, t.y), 0.0)), 1u);
            if (all(vec2i(floor(p + step * f32(jump) + ahead)) / LIQUID_CELL == cell)) { jump++; }
            i += jump;
            continue;
        }
        let k = liquid_tab.light_absorb[min(textureLoad(liquid_mat, q, 0).r, 63u)].xyz;
        tau += -log(vec3f(1.0) - k);
        i++;
    }
    return exp(-tau * length(step));
}

fn shadow(start: vec2f, target_px: vec2f, k: f32) -> f32 {
    let to = target_px - start;
    let dist = length(to);
    if (dist < 1.5) { return 1.0; }
    let dir = to / dist;
    var t = 1.0;
    var sh = 1.0;
    for (var i = 0; i < 40; i++) {
        if (t >= dist) { break; }
        let d = textureSampleLevel(sdf_t, samp, (start + dir * t) / g.internal, 0.0).r;
        if (d < 0.5) { return 0.0; }
        sh = min(sh, k * d / t);
        t += max(d, 1.0);
    }
    return clamp(sh, 0.0, 1.0);
}

// The same through the distance field toward a light far away along `to_light`, until the
// ray leaves the internal image: a directional light's shadow reaches across the view.
fn shadow_far(start: vec2f, to_light: vec2f, k: f32) -> f32 {
    var t = 1.0;
    var sh = 1.0;
    for (var i = 0; i < 96; i++) {
        let p = start + to_light * t;
        if (any(p < vec2f(0.0)) || any(p >= g.internal)) { break; }
        let d = textureSampleLevel(sdf_t, samp, p / g.internal, 0.0).r;
        if (d < 0.5) { return 0.0; }
        sh = min(sh, k * d / t);
        t += max(d, 1.0);
    }
    return clamp(sh, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = vec2i(pos.xy);
    let m = textureLoad(material_t, p, 0);
    if (m.a < 0.5 || m.b < 0.01) { return vec4f(ambient_at(pos.y), 1.0); }

    let n_raw = textureLoad(normal_t, p, 0);
    let nxy = n_raw.rg * 2.0 - 1.0;
    let nz = sqrt(max(1.0 - dot(nxy, nxy), 0.0));
    let n3 = vec3f(nxy, nz);
    var gloss = n_raw.a;
    if (g.wet.x > 0.0 && g.spec.w > 0.0 && n_raw.b > 0.5) {
        let wy = f32(p.y) + g.origin.y;
        let sky = textureLoad(sky_t, vec2i(p.x, 0), 0).r;
        if (wy >= sky && wy < sky + g.wet.y) {
            gloss = max(gloss, g.wet.x * g.spec.w);
        }
    }
    let want_spec = gloss > 0.004 && g.spec.x > 0.0;
    let want_rim = g.spec.z > 0.0;

    // Solid pixels are lit from their nearest open pixel and fade with depth, so
    // surfaces show a lit face and the interior of thick walls stays dark.
    var start = pos.xy;
    var reach = 1.0;
    if (m.g > 0.5) {
        let seed = textureLoad(seeds_t, p, 0).ba;
        if (seed.x < 0.0) {
            reach = 0.0;
        } else {
            let depth = distance(seed, floor(pos.xy));
            reach = clamp(1.0 - (depth - 1.0) / max(g.params.w, 1.0), 0.0, 1.0);
            start = seed + 0.5;
        }
    }

    var total = ambient_at(pos.y) * mix(0.35, 1.0, reach);
    var spec_lift = 0.0;
    if (reach > 0.0) {
        let tile = vec2u(pos.xy) / TILE;
        let t = (tile.y * info.count.y + tile.x) * 2u;
        let first = info.count.z * 2u + tiles[t];
        let n = tiles[t + 1u];
        for (var i = 0u; i < n; i++) {
            let l = lights[tiles[first + i]];
            if (l.radius <= 0.0) {
                // Directional: the same everywhere, but for facing, shadow and optional cookie.
                var lcolor = l.color;
                var cookie_peak = 1.0;
                if (l.cookie_id != 0u) {
                    let ci = l.cookie_id - 1u;
                    if (ci < arrayLength(&cookie_sprites)) {
                        let uv = cookie_dir_uv(pos.xy + g.origin, l.cookie_xform, l.cookie_offset);
                        let ck = sample_cookie_wrapped(cookie_sprites[ci], cookie_atlas, uv);
                        cookie_peak = max(ck.r, max(ck.g, ck.b));
                        if (cookie_peak <= 0.0) { continue; }
                        lcolor *= ck;
                    }
                }
                let to_light = -l.dir;
                let shade = clamp(1.0 + 0.9 * dot(nxy, to_light), 0.15, 1.9);
                var sh = 1.0;
                if (l.softness > 0.0) {
                    sh = shadow_far(start, to_light, l.softness);
                    if (sh > 0.0) { lcolor *= liquid_transmit(start, start + to_light * SKY_REACH); }
                }
                let vis = sh * reach;
                total += lcolor * (shade * vis);
                if (vis > 0.0 && (want_spec || want_rim)) {
                    let L = normalize(vec3f(to_light, 0.5));
                    if (want_spec) {
                        let H = normalize(L + vec3f(0.0, 0.0, 1.0));
                        let spec = pow(max(dot(n3, H), 0.0), g.spec.y) * gloss * g.spec.x * vis;
                        total += lcolor * spec;
                        spec_lift += spec * cookie_peak;
                    }
                    if (want_rim) {
                        let rim = pow(1.0 - nz, 2.0) * max(dot(nxy, L.xy), 0.0) * g.spec.z * vis;
                        total += lcolor * rim;
                    }
                }
                continue;
            }
            let lp = l.pos - g.origin;
            let to = lp - pos.xy;
            let dist = length(to);
            if (dist >= l.radius) { continue; }
            var att = 1.0 - (dist / l.radius) * (dist / l.radius);
            att *= att;
            if (l.cone.x > -1.5) {
                // A spot: full within the inner angle, fading to nothing at the outer one.
                att *= smoothstep(l.cone.x, l.cone.y, dot(-to / max(dist, 0.001), l.dir));
            }
            var lcolor = l.color;
            var cookie_peak = 1.0;
            if (l.cookie_id != 0u) {
                let ci = l.cookie_id - 1u;
                if (ci < arrayLength(&cookie_sprites)) {
                    var uv: vec2f;
                    if (l.cone.x > -1.5) {
                        uv = cookie_spot_uv(-to, l.radius, l.dir, l.cone.x, l.cookie_xform, l.cookie_offset);
                    } else {
                        uv = cookie_point_uv(-to, l.radius, l.cookie_xform, l.cookie_offset);
                    }
                    let ck = sample_cookie_clamped(cookie_sprites[ci], cookie_atlas, uv);
                    cookie_peak = max(ck.r, max(ck.g, ck.b));
                    if (cookie_peak <= 0.0) { continue; }
                    lcolor *= ck;
                }
            }
            // Edges that face the light brighten; edges that face away darken.
            let facing = dot(nxy, to / max(dist, 0.001));
            let shade = clamp(1.0 + 0.9 * facing, 0.15, 1.9);
            var sh = 1.0;
            if (l.softness > 0.0) {
                sh = shadow(start, lp, l.softness);
                if (sh > 0.0) { lcolor *= liquid_transmit(start, lp); }
            }
            let vis = att * sh * reach;
            total += lcolor * (shade * vis);
            if (vis > 0.0 && (want_spec || want_rim)) {
                let L = normalize(vec3f(to, max(l.height, 1.0)));
                if (want_spec) {
                    let H = normalize(L + vec3f(0.0, 0.0, 1.0));
                    let spec = pow(max(dot(n3, H), 0.0), g.spec.y) * gloss * g.spec.x * vis;
                    total += lcolor * spec;
                    spec_lift += spec * cookie_peak;
                }
                if (want_rim) {
                    let rim = pow(1.0 - nz, 2.0) * max(dot(nxy, L.xy), 0.0) * g.spec.z * vis;
                    total += lcolor * rim;
                }
            }
        }
    }

    // Optional banding: brightness snaps to steps, with a dithered boundary.
    let bands = g.params.z;
    if (bands > 0.5) {
        let peak = max(total.r, max(total.g, total.b));
        if (peak > 0.0001) {
            let stepped = floor(peak * bands + bayer4(world_px(pos.xy))) / bands;
            total *= stepped / peak;
        }
    }
    return vec4f(total, 1.0 - clamp(spec_lift, 0.0, 1.0));
}
