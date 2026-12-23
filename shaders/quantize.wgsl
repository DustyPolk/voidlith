// Last world pass: snaps the lit image to the palette with ordered dithering.
// The search is exact (no lookup table), so colours that are already in the
// palette pass through untouched. At low resolution the per-pixel loop is cheap.

struct Pal {
    count: vec4u, // x = how many colours, y = the impact frame's four flash colours, a palette index a byte
    lab: array<vec4f, 256>, // OKLab coordinates of each palette colour
};
// For the stable dither (SPEC.md section 9.14); unused by the plain entry point.
struct Hold {
    shift: vec2f,   // add to a pixel to find the same world pixel in last frame's choices
    hold: f32,      // how far the target may move, in OKLab, before a pixel chooses again
    carried: f32,   // 1 when `last_t` holds last frame's choices
};
@group(1) @binding(0) var lit_t: texture_2d<f32>;
@group(1) @binding(1) var<storage, read> palettes: array<Pal, 8>;
@group(1) @binding(2) var pal_t: texture_2d<f32>;
@group(1) @binding(3) var<uniform> hold: Hold;
@group(1) @binding(4) var last_t: texture_2d<f32>; // rgb = the target a pixel chose for, a = 1 + pid * 256 + choice (exact f16), negative for a cold pixel
@group(1) @binding(5) var mask_t: texture_2d<f32>; // the mask wipe's image, red = when a pixel is covered
@group(1) @binding(8) var blue_noise_t: texture_2d<f32>; // built-in 64x64 void-and-cluster blue noise
@group(1) @binding(9) var custom_dither_t: texture_2d<f32>; // user custom dither texture (1x1 stand-in until set)

fn bayer2_idx(x: u32, y: u32) -> u32 {
    return (((x ^ y) & 1u) << 1u) | (y & 1u);
}

fn bayer2(p: vec2i) -> f32 {
    let u = vec2u(p & vec2i(1));
    return (f32(bayer2_idx(u.x, u.y)) + 0.5) / 4.0;
}

fn bayer8(p: vec2i) -> f32 {
    let u = vec2u(p & vec2i(7));
    let idx = (bayer2_idx(u.x, u.y) << 4u)
        | (bayer2_idx(u.x >> 1u, u.y >> 1u) << 2u)
        | bayer2_idx(u.x >> 2u, u.y >> 2u);
    return (f32(idx) + 0.5) / 64.0;
}

// Quantizer dither threshold in (0, 1). Default Bayer4 + World takes the immediate fast path
// with exact existing arithmetic and zero texture loads.
fn dither_threshold(pos: vec2f) -> f32 {
    let p = select(world_px(pos), vec2i(floor(pos - vec2f(g.guard))), g.wind2.z > 0.5);
    let pat = g.wind2.y;
    if (pat < 0.5) { return bayer4(p); }
    if (pat < 1.5) { return bayer2(p); }
    if (pat < 2.5) { return bayer8(p); }
    if (pat < 3.5) {
        let v = textureLoad(blue_noise_t, p & vec2i(63), 0).r;
        return (v * 255.0 + 0.5) / 256.0;
    }
    let dims = vec2i(textureDimensions(custom_dither_t));
    let q = ((p % dims) + dims) % dims;
    let v = textureLoad(custom_dither_t, q, 0).r;
    return (v * 255.0 + 0.5) / 256.0;
}

// A transition (SPEC.md section 9.10) covers this pixel: the wipe of kind `kind` (1 dither,
// 2 circle, 3 mask) has reached it. Positions are in the view, so the wipe does not scroll.
fn covered(pos: vec2f, kind: f32) -> bool {
    let progress = g.trans.w;
    if (progress <= 0.0) { return false; }
    if (progress >= 1.0) { return true; }
    let v = pos - vec2f(g.guard);
    var t: f32;
    if (kind < 1.5) {
        t = bayer4(vec2i(v));
    } else if (kind < 2.5) {
        t = 1.0 - distance(pos, g.trans2.xy) / g.trans2.z;
    } else {
        let size = vec2f(textureDimensions(mask_t));
        let m = clamp(vec2i(floor(v / g.virt * size)), vec2i(0), vec2i(size) - 1);
        t = textureLoad(mask_t, m, 0).r;
    }
    return t < progress;
}

// The colour this pixel quantizes, in linear HDR, with the transition applied: read from the
// middle of its mosaic block, darkened by the fade, and replaced where a wipe covers it.
fn source(pos: vec2f) -> vec3f {
    var p = vec2i(pos);
    let block = g.trans.y;
    if (block > 1.5) {
        let b = i32(block);
        let gd = vec2i(i32(g.guard));
        let cell = vec2i(floor(vec2f(p - gd) / block)) * b + vec2i(b / 2) + gd;
        p = clamp(cell, vec2i(0), vec2i(g.internal) - 1);
    }
    var c = textureLoad(lit_t, p, 0).rgb * g.trans.x;
    if (g.trans.z > 0.5 && covered(pos, g.trans.z)) {
        c = g.trans3.rgb;
    }
    return c;
}

// The palette colour for a target given in OKLab, dithered at this pixel.
fn choose(want: vec3f, pos: vec2f, pid: u32) -> u32 {
    let n = palettes[pid].count.x;
    var first = 0u;
    var best = 1e9;
    for (var i = 0u; i < n; i++) {
        let d = want - palettes[pid].lab[i].xyz;
        let dd = dot(d, d);
        if (dd < best) { best = dd; first = i; }
    }

    var pick = first;
    if (g.params2.y > 0.0 && best > 1e-6) {
        // Second colour: the one whose mix with the first lands closest to the target.
        // Pairs that are far apart are penalised; mixing them reads as noise.
        let a = palettes[pid].lab[first].xyz;
        var second = first;
        var amount = 0.0;
        var score = best;
        for (var i = 0u; i < n; i++) {
            if (i == first) { continue; }
            let ab = palettes[pid].lab[i].xyz - a;
            let len2 = dot(ab, ab);
            let t = clamp(dot(want - a, ab) / max(len2, 1e-9), 0.0, 0.5);
            let d = want - (a + ab * t);
            let sc = dot(d, d) + g.params2.z * len2;
            if (sc < score) { score = sc; second = i; amount = t; }
        }
        if (amount * g.params2.y > dither_threshold(pos)) { pick = second; }
    }
    return pick;
}

// An impact frame of lightning (SPEC.md section 15.5): the nearest of the four flash colours,
// whose palette indices are packed into palettes[pid].count.y, with no dither.
fn impact(want: vec3f, pid: u32) -> u32 {
    let packed = palettes[pid].count.y;
    var pick = packed & 0xffu;
    var best = 1e9;
    for (var k = 0u; k < 4u; k++) {
        let i = (packed >> (k * 8u)) & 0xffu;
        let d = want - palettes[pid].lab[i].xyz;
        let dd = dot(d, d);
        if (dd < best) { best = dd; pick = i; }
    }
    return pick;
}

fn colour(pick: u32, pid: u32) -> vec4f {
    return vec4f(textureLoad(pal_t, vec2i(i32(pick), i32(pid)), 0).rgb, 1.0);
}

fn rim_source(pos: vec2f, rim_rgb: vec3f) -> vec3f {
    var c = rim_rgb * g.trans.x;
    if (g.trans.z > 0.5 && covered(pos, g.trans.z)) {
        c = g.trans3.rgb;
    }
    return soft_clip(c);
}

// The colour a pixel quantizes in a frame of Foresight's film (SPEC.md section 6): the bar
// that says how far the film has played, in the palette's darkest and lightest, and the held
// present in the cold tint when it has no palette of its own.
fn filmed(c: vec3f, mark: u32, cold: bool) -> vec3f {
    if (mark == FILM_BAR_DARK) { return vec3f(0.0); }
    if (mark == FILM_BAR_LIGHT) { return vec3f(1.0); }
    if (cold) { return film_cold(c); }
    return c;
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let hit = resolve_palette_region(vec2i(pos.xy), pos.xy);
    let c = filmed(soft_clip(source(pos.xy)), film_mark(vec2i(pos.xy)), hit.cold);
    if (g.params2.x < 0.5) { return vec4f(c, 1.0); }
    let base_c = select(c, rim_source(pos.xy, hit.rim_rgb), hit.on_rim);
    if (palettes[hit.pid].count.x == 0u) { return vec4f(base_c, 1.0); }
    if (g.params2.w > 0.5) { return colour(impact(oklab(base_c), hit.pid), hit.pid); }
    return colour(choose(oklab(base_c), pos.xy, hit.pid), hit.pid);
}

struct Held {
    @location(0) final_: vec4f,
    @location(1) choice: vec4f,
};

// The same with a memory. A pixel keeps the palette colour it chose until its target has
// moved further than `hold` from the target it chose for, or its winning palette slot changed,
// or it went into or out of the cold tint of Foresight's held present.
// Light that drifts slowly then changes each pixel once in a while, not on every frame, and
// the dither stops shimmering while moving palette boundaries switch immediately with zero ghosting.
@fragment
fn fs_hold(@builtin(position) pos: vec4f) -> Held {
    let p = vec2i(pos.xy);
    let hit = resolve_palette_region(p, pos.xy);
    let c = filmed(soft_clip(source(pos.xy)), film_mark(p), hit.cold);
    let base_c = select(c, rim_source(pos.xy, hit.rim_rgb), hit.on_rim);
    var out: Held;
    if (palettes[hit.pid].count.x == 0u) {
        out.final_ = vec4f(base_c, 1.0);
        out.choice = vec4f(0.0);
        return out;
    }
    let want = oklab(base_c);
    if (g.params2.w > 0.5) {
        // An impact frame keeps nothing: the frame after it chooses afresh.
        out.final_ = colour(impact(want, hit.pid), hit.pid);
        out.choice = vec4f(0.0);
        return out;
    }
    if (hit.on_rim) {
        out.final_ = colour(choose(want, pos.xy, hit.pid), hit.pid);
        out.choice = vec4f(0.0);
        return out;
    }
    let q = p + vec2i(hold.shift);
    if (hold.carried > 0.5 && q.x >= 0 && q.y >= 0 && q.x < i32(g.internal.x) && q.y < i32(g.internal.y)) {
        let last = textureLoad(last_t, q, 0);
        if (abs(last.a) > 0.5) {
            let packed = u32(round(abs(last.a))) - 1u;
            let last_pid = packed >> 8u;
            let last_pick = packed & 255u;
            // The cold tint is another target than the pixel's own colour, however near the
            // two are: a choice made for one is not kept for the other, so the freeze shows at
            // once and nothing of it stays when the hold is over.
            if (last_pid == hit.pid && (last.a < 0.0) == hit.cold && distance(want, last.rgb) < hold.hold) {
                // Keep the choice, and keep measuring from the target it was made for: small
                // steps must add up, or a slow drift would never be let through.
                out.final_ = colour(last_pick, hit.pid);
                out.choice = last;
                return out;
            }
        }
    }
    let pick = choose(want, pos.xy, hit.pid);
    out.final_ = colour(pick, hit.pid);
    out.choice = vec4f(want, select(1.0, -1.0, hit.cold) * f32(hit.pid * 256u + pick + 1u));
    return out;
}
