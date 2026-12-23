// Destructible terrain: one world-space texture drawn as a single quad.
// Alpha 0 is empty. Alpha 1/255 is a liquid: drawn over the back wall, and no obstacle to
// anything. Alpha above that is solid, and below 1 it glows (emissive = 1 - alpha).

struct TerrainU {
    origin: vec2f,       // world position of the terrain's top-left pixel
    size: vec2f,
    depth: f32,
    bevel: f32,
    back_dim: f32,
    paint: f32,          // the paint layer the terrain's layer receives, 0 for none
    liquid_waves: f32,   // global Terrain Liquid surface wave/shimmer scale (0 = flat)
    wave_time: f32,      // global world time in seconds (pauses on pause_world/hitstop, reverses on rewind)
    world_tick: f32,     // the gusts' tick: gust_tick of the world's clock, as g.tick
    light_dims: f32,
};
@group(1) @binding(0) var<uniform> tu: TerrainU;
@group(1) @binding(1) var terrain_t: texture_2d<f32>;
@group(1) @binding(2) var back_t: texture_2d<f32>; // wall shown where the front is empty
@group(1) @binding(3) var mat_t: texture_2d<u32>;  // what each pixel is made of: its material's number
// Per-material table uniform (`TerrainMaterialsUniform`, 5632 bytes):
// - `see_through[0..16]`: 1 minus opacity; `see_through[16..32]`: mark (0 solid, 1..1.49 liquid + glow, 2 gas).
// - `liquid_a[m]`: (idle_amp, idle_speed, wind_scale, impulse_scale)
// - `liquid_b[m]`: (impulse_speed, impulse_damping, meniscus, gloss)
// - `liquid_c[m]`: (shimmer, depth_tint, fizz, emissive_crest)
struct TerrainMaterials {
    see_through: array<vec4f, 32>,
    liquid_a: array<vec4f, 64>,
    liquid_b: array<vec4f, 64>,
    liquid_c: array<vec4f, 64>,
};
@group(1) @binding(4) var<uniform> mats: TerrainMaterials;

const MAX_WAVES: u32 = 64u;
const TAU: f32 = 6.28318530718;

struct WaveRaw {
    pos_age_rad: vec4f,     // (pos.x, pos.y, age, radius)
    amp_spd_wl_dec: vec4f,  // (amplitude, speed, wavelength, decay_ticks)
};

struct WaveFieldUniform {
    count: vec4u,           // (active_wave_count, 0, 0, 0)
    items: array<WaveRaw, 64>,
};
@group(1) @binding(5) var<uniform> wave_field: WaveFieldUniform;

const MAX_WAVE_DISP: i32 = 4;
const MAX_SURFACE_SEARCH: i32 = 16;

struct SurfaceWave {
    disp_px: i32,
    slope: f32,
    col_depth: i32,
    amp_abs: f32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4f(p * 2.0 - 1.0, tu.depth, 1.0);
}

fn in_bounds(q: vec2i) -> bool {
    return q.x >= 0 && q.y >= 0 && q.x < i32(tu.size.x) && q.y < i32(tu.size.y);
}

fn solid(q: vec2i) -> f32 {
    if (!in_bounds(q)) { return 0.0; }
    return step(0.006, textureLoad(terrain_t, q, 0).a);
}

fn mat_at(q: vec2i) -> u32 {
    return min(textureLoad(mat_t, q, 0).r, 63u);
}

fn mat_mark(m: u32) -> f32 {
    return mats.see_through[16u + m / 4u][m % 4u];
}

// Empty air (above terrain top counts as open air; sides/bottom act as support).
fn is_empty_air(q: vec2i) -> bool {
    if (!in_bounds(q)) { return q.y < 0; }
    return textureLoad(terrain_t, q, 0).a < 0.002;
}

// Non-gas Terrain Liquid (Phase::Liquid).
fn is_liquid_cell(q: vec2i) -> bool {
    if (!in_bounds(q)) { return false; }
    let a = textureLoad(terrain_t, q, 0).a;
    if (a < 0.002 || a >= 0.006) { return false; }
    return mat_mark(mat_at(q)) <= 1.5;
}

fn is_open_liquid_surface(q: vec2i) -> bool {
    return is_liquid_cell(q) && is_empty_air(vec2i(q.x, q.y - 1));
}

// True when a liquid pixel belongs to a narrow (1..=3 px) falling stream surrounded by air
// on both sides, or sits directly over empty air without support.
fn is_falling_jet(q: vec2i) -> bool {
    if (is_empty_air(vec2i(q.x, q.y + 1))) { return true; }
    var hit_l = false;
    var dl = 0;
    for (var dx = 1; dx <= 3; dx++) {
        let p = vec2i(q.x - dx, q.y);
        if (!in_bounds(p)) { break; }
        let a = textureLoad(terrain_t, p, 0).a;
        if (a < 0.002) {
            hit_l = true;
            dl = dx;
            break;
        }
        if (a >= 0.006) { break; }
    }
    if (!hit_l) { return false; }
    var hit_r = false;
    var dr = 0;
    for (var dx = 1; dx <= 3; dx++) {
        let p = vec2i(q.x + dx, q.y);
        if (!in_bounds(p)) { break; }
        let a = textureLoad(terrain_t, p, 0).a;
        if (a < 0.002) {
            hit_r = true;
            dr = dx;
            break;
        }
        if (a >= 0.006) { break; }
    }
    return hit_r && (dl + dr - 1) <= 3;
}

// Wind at world x, its gusts at `tu.world_tick`: `gust_tick` of the world's clock
// (`Time::world_ticks`), as `g.tick` is, so the chop stands still while the world is held or
// in hit-stop and goes back with a rewind.
fn liquid_wind_at(x: f32) -> vec2f {
    let w = g.wind.xy;
    if (w.x == 0.0 && w.y == 0.0) { return vec2f(0.0); }
    let u = x / max(g.wind.w, 1.0) - tu.world_tick * g.wind2.x * sign(w.x);
    return w * (1.0 + g.wind.z * (2.0 * wind_noise(u) - 1.0));
}

// Continuous world-anchored ambient swell (±1 px at rest for Water) plus directional wind chop,
// modulated by per-material LiquidSurface `mat_a = (idle_amp, idle_speed, wind_scale, ...)`.
// Returns (height_px, slope_dh_dx) where negative height crests upward (-Y).
fn liquid_ambient_wave(wx: f32, wy: f32, time: f32, scale: f32, mat_a: vec4f) -> vec2f {
    let idle_amp = mat_a.x;
    let idle_speed = mat_a.y;
    let wind_scale = mat_a.z;
    let t_idle = time * idle_speed;

    let p1 = wx * 0.23 + wy * 0.17 + t_idle * 2.1;
    let p2 = wx * 0.41 - wy * 0.13 - t_idle * 3.3;
    let p3 = wx * 0.11 + t_idle * 1.15;

    var h = (sin(p1) * 0.62 + sin(p2) * 0.34 + cos(p3) * 0.18) * idle_amp;
    var slope = (cos(p1) * (0.62 * 0.23) + cos(p2) * (0.34 * 0.41) - sin(p3) * (0.18 * 0.11)) * idle_amp;

    let w = liquid_wind_at(wx);
    let wlen = length(w);
    if (wlen > 0.001 && wind_scale > 0.001) {
        let wdir = select(1.0, sign(w.x), abs(w.x) > 0.001);
        let drive = clamp(wlen * 0.85, 0.0, 1.8);
        let t_wind = time * mix(0.35, 1.0, clamp(idle_speed, 0.0, 1.2));
        let wp1 = wx * 0.52 - wdir * t_wind * (5.2 + drive * 3.2);
        let wp2 = wx * 0.89 - wdir * t_wind * (8.4 + drive * 4.0) + wy * 0.21;
        let camp = drive * 0.85 * wind_scale;
        h += (sin(wp1) * 0.65 + sin(wp2) * 0.35) * camp;
        slope += (cos(wp1) * (0.65 * 0.52) + cos(wp2) * (0.35 * 0.89)) * camp;
    }

    return vec2f(h * scale, slope * scale);
}

// Returns true when solid terrain separates an impulse at `imp_world` from surface cell `s`,
// keeping Wave Impulses in one basin from bleeding through walls or floors into another pool.
fn wave_wall_blocked(s: vec2i, imp_world: vec2f) -> bool {
    let imp_q = vec2i(floor(imp_world - tu.origin));
    let dx = s.x - imp_q.x;
    let dy_raw = s.y - imp_q.y;
    let start_y = select(imp_q.y, s.y, abs(dy_raw) <= 3);
    let dy = s.y - start_y;
    let span = max(abs(dx), abs(dy));
    if (span <= 1) { return false; }
    let steps = min(span - 1, 96);
    let inv = 1.0 / f32(steps + 1);
    for (var i = 1; i <= steps; i++) {
        let t = f32(i) * inv;
        let qx = imp_q.x + i32(round(f32(dx) * t));
        let qy = start_y + i32(round(f32(dy) * t));
        if (solid(vec2i(qx, qy)) > 0.5) {
            return true;
        }
    }
    return false;
}

// Evaluates active CPU Wave Field impulses at open-air surface cell `s` (material `m`).
// Returns (height_px, slope_dh_dx, crest_energy), where negative height crests upward (-Y).
fn liquid_impulse_wave(s: vec2i, wp_surf: vec2f, m: u32) -> vec3f {
    let count = min(wave_field.count.x, MAX_WAVES);
    if (count == 0u) { return vec3f(0.0); }

    let imp_scale = mats.liquid_a[m].w;
    if (imp_scale <= 0.001) { return vec3f(0.0); }
    let imp_speed = mats.liquid_b[m].x;
    let imp_damping = mats.liquid_b[m].y;

    var sum_h = 0.0;
    var sum_slope = 0.0;
    var sum_crest = 0.0;

    for (var i = 0u; i < count; i++) {
        let w = wave_field.items[i];
        let pos = w.pos_age_rad.xy;
        let age = w.pos_age_rad.z;
        let radius = w.pos_age_rad.w;
        let amp = w.amp_spd_wl_dec.x;
        let speed = w.amp_spd_wl_dec.y;
        let wavelength = w.amp_spd_wl_dec.z;
        let decay_ticks = w.amp_spd_wl_dec.w;

        let life_t = (age * imp_damping) / max(decay_ticks, 1.0);
        if (life_t >= 1.0) { continue; }

        let dx_signed = wp_surf.x - pos.x;
        let dist_x = abs(dx_signed);
        if (dist_x > radius) { continue; }

        let dy_surf = abs(wp_surf.y - pos.y);
        let vert_reach = max(radius * 0.6, 12.0);
        if (dy_surf > vert_reach) { continue; }

        let front = age * speed * imp_speed;
        let sigma = max(wavelength * 0.65, 5.0);
        let u = (dist_x - front) / sigma;
        let packet = exp(-0.5 * u * u);
        let time_env = exp(-1.6 * life_t) * (1.0 - life_t);
        let rad_t = dist_x / max(radius, 1.0);
        let rad_env = 1.0 - rad_t * rad_t;
        let vert_fade = 1.0 - smoothstep(vert_reach * 0.6, vert_reach, dy_surf);
        let env = amp * imp_scale * time_env * rad_env * vert_fade * packet;
        if (env < 0.015) { continue; }

        if (wave_wall_blocked(s, pos)) { continue; }

        let k = TAU / max(wavelength, 2.0);
        let phase = (dist_x - front) * k;
        let c = cos(phase);
        let sn = sin(phase);
        let h_i = -env * c;
        let dir = dx_signed / max(dist_x, 1.0);
        let slope_i = env * (k * sn + (u / sigma) * c) * dir;
        let crest_i = max(-h_i, 0.0) + 0.30 * abs(slope_i);

        sum_h += h_i;
        sum_slope += slope_i;
        sum_crest += crest_i;
    }

    return vec3f(sum_h, sum_slope, sum_crest) * tu.liquid_waves;
}

// Evaluates displaced surface height and slope for an open-air liquid surface pixel `s`
// (material `m`, world coords `wp_surf`), enforcing shallow-puddle and falling-jet guards.
fn eval_surface_wave(s: vec2i, wp_surf: vec2f, m: u32) -> SurfaceWave {
    // Measure contiguous same-material column depth below `s` and verify floor/liquid support.
    var col_depth = 1;
    var supported = true;
    for (var d = 1; d < 8; d++) {
        let p = vec2i(s.x, s.y + d);
        if (!in_bounds(p)) { break; }
        let pa = textureLoad(terrain_t, p, 0).a;
        if (pa < 0.002) {
            supported = false;
            break;
        }
        if (pa >= 0.006) { break; }
        if (mat_at(p) != m) { break; }
        col_depth += 1;
    }

    // Horizontal confinement guard (Guard 4): suppress cresting on narrow falling streams/droplets.
    let l1_air = is_empty_air(vec2i(s.x - 1, s.y));
    let r1_air = is_empty_air(vec2i(s.x + 1, s.y));
    let l2_air = is_empty_air(vec2i(s.x - 2, s.y));
    let r2_air = is_empty_air(vec2i(s.x + 2, s.y));
    let has_liq_horiz = is_liquid_cell(vec2i(s.x - 1, s.y)) || is_liquid_cell(vec2i(s.x + 1, s.y));
    let confined = !l1_air && !r1_air && !(l2_air && r2_air) && has_liq_horiz;

    if (!supported || !confined) {
        return SurfaceWave(0, 0.0, col_depth, 0.0);
    }

    let amb = liquid_ambient_wave(wp_surf.x, wp_surf.y, tu.wave_time, tu.liquid_waves, mats.liquid_a[m]);
    let imp = liquid_impulse_wave(s, wp_surf, m);
    let total_h = amb.x + imp.x;
    let total_slope = amb.y + imp.y;

    // Shallow puddle guard (Guard 2): 1 px puddles stay at 0 displacement (gentle glint only);
    // 2..3 px puddles scale down and clamp troughs so the floor is never exposed.
    if (col_depth <= 1) {
        return SurfaceWave(0, total_slope * 0.35, col_depth, 0.0);
    }

    let depth_scale = clamp(f32(col_depth - 1) / 3.0, 0.0, 1.0);
    let raw_h = total_h * depth_scale;
    let max_crest = min(max(col_depth - 1, 0), MAX_WAVE_DISP);
    let max_trough = min(max(col_depth - 2, 0), MAX_WAVE_DISP);
    let disp_px = clamp(i32(round(raw_h)), -max_crest, max_trough);
    let slope = total_slope * mix(0.45, 1.0, depth_scale);
    return SurfaceWave(disp_px, slope, col_depth, imp.z * depth_scale);
}

struct GBuffer {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @location(2) material: vec4f,
};

fn shade_living_liquid(
    wp: vec2i,
    src_q: vec2i,
    back_col: vec3f,
    back_alpha: f32,
    has_open_surf: bool,
    vis_depth: i32,
    sw: SurfaceWave,
    falling_jet: bool,
) -> GBuffer {
    let src_texel = textureLoad(terrain_t, src_q, 0);
    let src_own = cycled(src_texel.rgb, wp);
    let src_m = mat_at(src_q);
    let src_mark = mat_mark(src_m);
    let show = mats.see_through[src_m / 4u][src_m % 4u];
    let ls_a = mats.liquid_a[src_m];
    let ls_b = mats.liquid_b[src_m];
    let ls_c = mats.liquid_c[src_m];
    let idle_speed = ls_a.y;
    let meniscus_str = ls_b.z;
    let gloss_str = ls_b.w;
    let shimmer_str = ls_c.x;
    let depth_tint_str = ls_c.y;
    let fizz_str = ls_c.z;
    let emissive_crest_str = ls_c.w;

    let glow_frac = clamp((src_mark - 1.0) / 0.49, 0.0, 1.0);
    var glow = glow_frac * src_own.glow;
    let glowing = glow_frac > 0.05;
    let lw_vis = clamp(tu.liquid_waves, 0.0, 1.5);
    let wx = f32(wp.x);
    let wy = f32(wp.y);
    let t = tu.wave_time;
    let t_surf = t * max(idle_speed, 0.25);

    var colour = mix(src_own.color, back_col, show * step(0.004, back_alpha));

    // Depth-aware interior tint darkening and subtle animated caustic shimmer.
    let depth_t = select(0.65, clamp(f32(max(vis_depth, 0)) / 14.0, 0.0, 1.0), has_open_surf);
    if (vis_depth > 0 || !has_open_surf) {
        let darken = mix(1.0, 1.0 - clamp(depth_tint_str, 0.0, 0.9), depth_t * min(lw_vis, 1.0));
        colour *= darken;
        if (shimmer_str > 0.001) {
            let s1 = sin(wx * 0.37 + wy * 0.29 - t_surf * 2.3 + sin(wy * 0.41 + t_surf * 1.4));
            let s2 = cos(wx * 0.23 - wy * 0.53 + t_surf * 1.9);
            let caustic = smoothstep(0.45, 0.95, 0.5 + 0.25 * (s1 + s2));
            let shim_fade = mix(1.0, 0.35, depth_t) * min(lw_vis, 1.0);
            if (glowing || emissive_crest_str > 0.05) {
                colour *= 1.0 + (caustic - 0.3) * shimmer_str * shim_fade;
            } else {
                colour = mix(colour, mix(colour, vec3f(1.0), 0.35), caustic * shimmer_str * shim_fade);
            }
        }
    }

    // Broken pixel-art meniscus glints and/or warm glowing emissive crest/crust modulation.
    let slope_mag = clamp(abs(sw.slope) * 2.2, 0.0, 1.0);
    if (has_open_surf && vis_depth <= 1) {
        let g1 = sin(wx * 0.55 - t_surf * 3.6 + sw.slope * 3.5);
        let g2 = cos(wx * 1.13 + t_surf * 2.7 - f32(sw.disp_px) * 1.4);
        let glint_raw = 0.5 + 0.28 * g1 + 0.22 * g2 + slope_mag * 0.22;
        if (vis_depth == 0) {
            if (meniscus_str > 0.001) {
                let meniscus = select(select(0.08, 0.24, glint_raw > 0.48), 0.48, glint_raw > 0.70) * meniscus_str;
                colour = mix(colour, vec3f(1.0), clamp(meniscus, 0.0, 0.85));
            }
            if (emissive_crest_str > 0.001) {
                let crest_band = clamp(
                    0.5 + 0.35 * sin(wx * 0.33 - t_surf * 2.1 + sw.slope * 2.5) + 0.25 * cos(wx * 0.71 + t_surf * 1.4) + 0.20 * f32(-sw.disp_px),
                    0.0,
                    1.0,
                );
                let mod_f = mix(1.0 - 0.30 * emissive_crest_str, 1.0 + 0.55 * emissive_crest_str, crest_band);
                colour *= vec3f(mod_f, mix(mod_f * 0.92, mod_f * 1.08, crest_band), mod_f * 0.75);
                glow = clamp(glow * mix(0.84, 1.0 + 0.48 * emissive_crest_str, crest_band + slope_mag * 0.25), 0.0, 1.0);
            }
        } else {
            if (meniscus_str > 0.001 && glint_raw > 0.74) {
                colour = mix(colour, vec3f(1.0), clamp(0.07 * meniscus_str, 0.0, 0.35));
            }
            if (emissive_crest_str > 0.001) {
                let sub_band = 0.5 + 0.5 * sin(wx * 0.41 + t_surf * 1.7);
                colour *= mix(1.0 - 0.14 * emissive_crest_str, 1.0 + 0.18 * emissive_crest_str, sub_band);
            }
        }
    }

    // Animated effervescent bubble / fizz pops rising near the open-air surface (e.g. Acid).
    if (fizz_str > 0.001 && has_open_surf && vis_depth <= 4) {
        let cell_x = floor(wx * 0.5);
        let phase_seed = fract(sin(cell_x * 127.1 + 311.7) * 43758.5453);
        let cycle = t * (1.8 + phase_seed * 1.4) + phase_seed * 13.7;
        let life = fract(cycle);
        let cycle_id = floor(cycle);
        let burst = fract(sin(cell_x * 269.5 + cycle_id * 183.3) * 43758.5453);
        if (burst > 0.52) {
            let sub_x = i32(wp.x) & 1;
            let pick_x = i32(step(0.5, fract(burst * 17.3)));
            if (sub_x == pick_x) {
                let rise_depth = i32(round((1.0 - life) * 4.0));
                if (vis_depth == rise_depth) {
                    let pop = select(0.38, 0.72, vis_depth == 0);
                    let fizz_amt = clamp(pop * fizz_str * min(lw_vis, 1.0), 0.0, 0.85);
                    let fizz_col = clamp(src_own.color * 1.35 + vec3f(0.28, 0.30, 0.24), vec3f(0.0), vec3f(1.0));
                    colour = mix(colour, fizz_col, fizz_amt);
                }
            }
        }
    }

    // Lightweight animated froth brightening on narrow unsupported falling liquid jets
    // and energetic reactive wave crests (warm crest boost instead of white foam when meniscus == 0).
    if (falling_jet && meniscus_str > 0.001 && !glowing) {
        let f_pat = sin(wy * 0.9 - t * 11.0 + wx * 1.7) * 0.5 + 0.5;
        let froth = mix(0.20, 0.44, step(0.42, f_pat)) * min(lw_vis, 1.0) * clamp(meniscus_str, 0.0, 1.0);
        colour = mix(colour, vec3f(1.0), froth);
    }
    if (has_open_surf && vis_depth <= 1 && sw.amp_abs > 0.65) {
        let crest_energy = smoothstep(0.65, 2.4, sw.amp_abs) * min(lw_vis, 1.0);
        if (meniscus_str > 0.001 && !glowing) {
            let sf_pat = sin(wx * 1.35 + wy * 0.8 - t * 9.5 + sw.slope * 2.5) * 0.5 + 0.5;
            let sf_row = select(0.55, 1.0, vis_depth == 0);
            let sf_amt = mix(0.24, 0.58, step(0.30, sf_pat)) * crest_energy * sf_row * clamp(meniscus_str, 0.0, 1.0);
            colour = mix(colour, vec3f(1.0), sf_amt);
        } else if (vis_depth == 0 && (emissive_crest_str > 0.001 || glowing)) {
            let boost = crest_energy * max(emissive_crest_str, 0.30);
            colour *= vec3f(1.0 + 0.45 * boost, 1.0 + 0.30 * boost, max(1.0 - 0.15 * boost, 0.70));
            glow = clamp(glow + 0.30 * boost, 0.0, 1.0);
        }
    }

    if (tu.paint > 0.0) { colour = painted(colour, u32(tu.paint), wp); }

    // Wave-tilted G-buffer normal + per-material gloss (b = 0.0 so wet-ground never treats liquid as solid ground).
    var nxy = vec2f(0.0);
    var gloss = 0.0;
    if (has_open_surf && vis_depth <= 3) {
        let fade = clamp(1.0 - f32(vis_depth) * 0.28, 0.0, 1.0);
        let nx = clamp(sw.slope * 1.55, -0.78, 0.78);
        let ny = clamp(-0.24 - abs(sw.slope) * 0.22, -0.55, -0.10);
        nxy = vec2f(nx, ny) * fade;
        if (gloss_str > 0.001) {
            let row_scale = select(select(0.28, 0.60, vis_depth == 1), 1.0, vis_depth == 0);
            gloss = clamp(gloss_str * row_scale * min(lw_vis, 1.0), 0.0, 1.0);
        }
    }

    var bo: GBuffer;
    bo.albedo = vec4f(colour, 1.0);
    bo.normal = vec4f(nxy * 0.5 + 0.5, 0.0, gloss);
    bo.material = vec4f(glow, 0.0, 1.0, 1.0);
    return bo;
}

fn shade_back_wall(back_col: vec3f, back_alpha: f32, wp: vec2i) -> GBuffer {
    if (back_alpha < 0.004) { discard; }
    var colour = back_col;
    if (tu.paint > 0.0) { colour = painted(colour, u32(tu.paint), wp); }
    var bo: GBuffer;
    bo.albedo = vec4f(colour, 1.0);
    bo.normal = vec4f(0.5, 0.5, 0.0, 0.0);
    bo.material = vec4f(0.0, 0.0, 1.0, 1.0);
    return bo;
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> GBuffer {
    let q = vec2i(floor(pos.xy + g.origin - tu.origin));
    if (!in_bounds(q)) { discard; }
    let texel = textureLoad(terrain_t, q, 0);
    // A colour cycle (SPEC 9.15) moves the pixel's colour, before the paint, and its glow with it.
    let wp = world_px(pos.xy);
    let own = cycled(texel.rgb, wp);
    if (texel.a < 0.006) {
        // Open space, gas, or a liquid: none blocks light or movement.
        let b = textureLoad(back_t, q, 0);
        let raw_liquid = texel.a >= 0.002;
        let back_col = cycled(b.rgb, wp).color * tu.back_dim;
        let raw_m = mat_at(q);
        let raw_mark = mat_mark(raw_m);
        let raw_gas = raw_liquid && raw_mark > 1.5;

        // Legacy flat opt-out (liquid_waves <= 0.0) or gas pixels: exact legacy rendering.
        if (tu.liquid_waves <= 0.0 || raw_gas) {
            if (!raw_liquid && b.a < 0.004) { discard; }
            var colour = back_col;
            let glow = select(0.0, clamp((raw_mark - 1.0) / 0.49, 0.0, 1.0), raw_liquid && !raw_gas) * own.glow;
            if (raw_gas) {
                let opacity = 1.0 - mats.see_through[raw_m / 4u][raw_m % 4u];
                if (bayer4(q) < opacity) {
                    colour = own.color;
                } else if (b.a < 0.004) {
                    discard;
                }
            } else if (raw_liquid) {
                let above = textureLoad(terrain_t, vec2i(q.x, max(q.y - 1, 0)), 0).a;
                let surface = f32(q.y == 0 || above < 0.002);
                let show = mats.see_through[raw_m / 4u][raw_m % 4u];
                colour = mix(mix(own.color, colour, show * step(0.004, b.a)), vec3f(1.0), 0.3 * surface);
            }
            if (tu.paint > 0.0) { colour = painted(colour, u32(tu.paint), wp); }
            var bo: GBuffer;
            bo.albedo = vec4f(colour, 1.0);
            bo.normal = vec4f(0.5, 0.5, 0.0, 0.0);
            bo.material = vec4f(glow, 0.0, 1.0, 1.0);
            return bo;
        }

        // Living Terrain Liquid rendering (tu.liquid_waves > 0.0, non-gas).
        if (!raw_liquid) {
            // Empty air cell: check if an open-air liquid surface below crests upward into `q`.
            for (var dy = 1; dy <= MAX_WAVE_DISP; dy++) {
                let p = vec2i(q.x, q.y + dy);
                if (!in_bounds(p)) { break; }
                let pa = textureLoad(terrain_t, p, 0).a;
                if (pa < 0.002) { continue; }
                if (pa >= 0.006) { break; } // Guard 1: solid blocks liquid below
                let pm = mat_at(p);
                if (mat_mark(pm) > 1.5) { break; } // gas blocks
                let wp_surf = vec2f(f32(wp.x), f32(wp.y + dy));
                let sw = eval_surface_wave(p, wp_surf, pm);
                if (p.y + sw.disp_px <= q.y) {
                    let vis_depth = q.y - (p.y + sw.disp_px);
                    return shade_living_liquid(wp, p, back_col, b.a, true, vis_depth, sw, false);
                }
                break;
            }
            return shade_back_wall(back_col, b.a, wp);
        }

        // Non-gas liquid cell: search upward within the same material for an open-air surface
        // (Guard 1 stops at solid ceilings; Guard 3 stops at a different liquid material above).
        var has_open_surf = false;
        var surf_q = q;
        var surf_dist = MAX_SURFACE_SEARCH;
        for (var dy = 0; dy <= MAX_SURFACE_SEARCH; dy++) {
            let p = vec2i(q.x, q.y - dy);
            if (dy > 0) {
                if (!in_bounds(p)) { break; }
                let pa = textureLoad(terrain_t, p, 0).a;
                if (pa < 0.002 || pa >= 0.006) { break; }
                if (mat_at(p) != raw_m) { break; }
            }
            let above_p = vec2i(p.x, p.y - 1);
            if (is_empty_air(above_p)) {
                has_open_surf = true;
                surf_q = p;
                surf_dist = dy;
                break;
            }
            if (in_bounds(above_p) && textureLoad(terrain_t, above_p, 0).a >= 0.006) {
                break; // solid ceiling directly above liquid
            }
        }

        var sw = SurfaceWave(0, 0.0, 8, 0.0);
        var vis_depth = surf_dist;
        if (has_open_surf && surf_dist <= MAX_WAVE_DISP + 3) {
            let wp_surf = vec2f(f32(wp.x), f32(wp.y - surf_dist));
            sw = eval_surface_wave(surf_q, wp_surf, raw_m);
            let vis_y = surf_q.y + sw.disp_px;
            if (q.y < vis_y) {
                // Trough exposed air / back wall at `q`.
                return shade_back_wall(back_col, b.a, wp);
            }
            vis_depth = q.y - vis_y;
        }

        let jet = is_falling_jet(q);
        return shade_living_liquid(wp, q, back_col, b.a, has_open_surf, vis_depth, sw, jet);
    }

    // Edge normal: points from solid towards nearby empty space, so rims catch the light.
    var grad = vec2f(0.0);
    for (var dy = -2; dy <= 2; dy++) {
        for (var dx = -2; dx <= 2; dx++) {
            if (dx == 0 && dy == 0) { continue; }
            let o = vec2f(f32(dx), f32(dy));
            grad += (1.0 - solid(q + vec2i(dx, dy))) * o / dot(o, o);
        }
    }
    let n = clamp(grad * tu.bevel, vec2f(-1.0), vec2f(1.0));

    var albedo = own.color;
    if (tu.paint > 0.0) { albedo = painted(albedo, u32(tu.paint), wp); }

    var out: GBuffer;
    out.albedo = vec4f(albedo, 1.0);
    out.normal = vec4f(n * 0.5 + 0.5, 1.0, 0.0); // b = ground, for wet ground
    out.material = vec4f((1.0 - texel.a) * own.glow, 1.0, 1.0, 1.0);
    return out;
}
