// Opaque sprite pass. One instanced draw for every sprite; quads are built from
// the vertex index, so there is no vertex buffer.

struct SpriteInfo { xy: u32, wh: u32, pivot: u32, page: u32 };
// params: emissive, dissolve, trail, sway; outline: rgb colour, w 1 inner, 2 outer, 0 none;
// more: x the palette swap set plus 1 (0 for none), yzw the wobble's amplitude, frequency
// and speed; silhouette: rgb its colour; transform: the 2x2 matrix a b c d, sprite to screen;
// crop: xy the size of the top-left part shown, 0 for all of it; z gloss; w Clean Rotation override (0 inherit, 1 on, -1 off)
struct Fx { tint: vec4f, flash: vec4f, params: vec4f, outline: vec4f, more: vec4f, silhouette: vec4f, transform: vec4f, crop: vec4f };

@group(1) @binding(0) var<storage, read> sprites: array<SpriteInfo>;
@group(1) @binding(1) var<storage, read> fxs: array<Fx>;
@group(1) @binding(2) var atlas: texture_2d_array<f32>;
@group(1) @binding(3) var<uniform> layers: array<vec4f, 256>; // parallax.xy, y-sort, paint layer
// Same layout as the atlas: rg = normal, b = emissive, a = occluder. Read only for sprites
// whose table entry has HAS_AUX set; a 1x1 stand-in is bound until some sprite has one.
@group(1) @binding(4) var aux_atlas: texture_2d_array<f32>;
// Palette swap sets: row = set, texel 2i its i-th "from" colour, 2i + 1 the "to" colour;
// a "from" with alpha 0 ends the set. The same format as the atlas, so colours match exactly.
@group(1) @binding(5) var swaps: texture_2d<f32>;
// Deterministic CPU Push Field entries uploaded for interactive `.sway()` foliage (ADR-0002).
struct PushRaw {
    pos_rad_kind: vec4f, // xy world pos, z radius, w kind (0 = wake/gust, 1 = blast)
    vel_env: vec4f,      // xy vel, z envelope (or speed * envelope for blast), w unused
};
struct PushFieldUniform {
    count: vec4u,        // x active push count (0..=32), y fluid cell scale (0 when off)
    items: array<PushRaw, 32>,
};
@group(1) @binding(6) var<uniform> pushes: PushFieldUniform;
// Fluid velocity grid (cells a tick), or a 1x1 zero stand-in when fluid is off.
@group(1) @binding(7) var fluid_vel_t: texture_2d<f32>;
@group(1) @binding(8) var atlas_linear: sampler;
@group(1) @binding(9) var atlas_nearest: sampler;

// The colour a sprite's texel shows through swap set `row`: its pair's "to", or itself.
fn swapped(rgb: vec3f, row: i32) -> vec3f {
    for (var i = 0; i < 16; i++) {
        let was = textureLoad(swaps, vec2i(2 * i, row), 0);
        if (was.a < 0.5) { break; }
        if (all(abs(was.rgb - rgb) < vec3f(1e-4))) {
            return textureLoad(swaps, vec2i(2 * i + 1, row), 0).rgb;
        }
    }
    return rgb;
}

const FLIP_X: u32 = 1u;
const FLIP_Y: u32 = 2u;
const WOBBLE: u32 = 4u;    // the effect entry's more.yzw say how
const TRANSFORM: u32 = 8u; // the effect entry's transform turns and scales it
const UNLIT: u32 = 16u;
const SHADOW: u32 = 32u;
const SWAY: u32 = 64u;   // the effect entry's params.w is the sway amount
const OUTLINE: u32 = 128u; // the effect entry's outline says how
const HAS_AUX: u32 = 0x10000u; // in SpriteInfo.page, above the page number
const FILTER_NEAREST: u32 = 0x20000u;

struct VsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2f,
    @location(1) sf: vec2u,   // sprite id, fx index
    @location(2) lofo: vec4u, // layer, order, flags, opacity
};

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) rect: vec4u,  // atlas x, y, w, h
    @location(2) @interpolate(flat) info4: vec4u,  // page | HAS_AUX, fx, flags, opacity
    // Where in the drawn quad, in pixels from the sprite's own top-left before flipping (an
    // outer outline or sway widens the quad, so it can go below 0 or past the size), and
    // how far the top row shifts with sway (zero without).
    @location(3) local: vec2f,
    @location(4) @interpolate(flat) sway: f32,
    // The layer's scroll offset, which turns a fragment into a pixel of the layer's own
    // coordinates, and the paint layer it receives (0 for none).
    @location(5) @interpolate(flat) paint: vec3f,
    // The pivot, flipped as the sprite is. A transformed sprite's `local` is measured from it.
    @location(6) @interpolate(flat) pivot: vec2f,
    // A translucent sprite's blend (SPEC 8.7): 0 alpha, 1 additive, 2 multiply; 0 elsewhere.
    @location(7) @interpolate(flat) blend: u32,
    // The power of a row's share of the height that its sway shift follows (`Sway::stiffness`).
    @location(8) @interpolate(flat) stiffness: f32,
};

fn unpack_lo(v: u32) -> u32 { return v & 0xffffu; }
fn unpack_hi(v: u32) -> u32 { return v >> 16u; }
fn sext16(v: u32) -> i32 { return (i32(v << 16u)) >> 16u; }

@vertex
fn vs(in: VsIn) -> VsOut {
    return place(in);
}

// The translucent pass's vertex stage: the same quad, and the sprite's blend from a second
// buffer of instances.
@vertex
fn vs_translucent(in: VsIn, @location(3) blend: u32) -> VsOut {
    var out = place(in);
    out.blend = blend;
    return out;
}

fn scene_depth(layer: u32, lay: vec4f, base: f32, order: u32) -> f32 {
    var frac = f32(order) / 256.0;
    if (lay.z > 0.5) { // y-sorted layer: lower on screen is nearer
        // Squeezed about the middle row, which stays at 0.5 where particles on the layer are drawn, so that a tall sprite seen with its base up to a screen height below the image still sorts.
        frac = clamp(0.5 + (base / g.internal.y - 0.5) * 0.3, 0.0, 0.996) + f32(order) / 65536.0;
    }
    return 1.0 - ((f32(layer) + frac) / 256.0) * 0.999 - 0.0005;
}

const FOLIAGE_TAU: f32 = 6.2831853;
const FOLIAGE_STIR_TICKS: f32 = 4096.0;
const FOLIAGE_ROLL_TURNS: f32 = 45.0;
const FOLIAGE_ROLL_PX: f32 = 56.0;
const FOLIAGE_FLUTTER_TURNS: f32 = 51.0;
const FOLIAGE_STIR: f32 = 2.0;

fn foliage_stir(cell: vec2i, downwind: f32) -> f32 {
    let pace = wind_hash(cell.x * 7919 + cell.y);
    let phase = wind_hash(cell.y * 7919 - cell.x);
    let t = (g.tick % FOLIAGE_STIR_TICKS + g.alpha) / FOLIAGE_STIR_TICKS;
    // `sin` is only exact near zero on some GPUs, so it is given the fraction of a turn.
    let roll = sin(FOLIAGE_TAU * fract(FOLIAGE_ROLL_TURNS * t - (downwind * f32(cell.x) + 0.5 * f32(cell.y)) / FOLIAGE_ROLL_PX + 0.2 * phase));
    let flutter = sin(FOLIAGE_TAU * fract((FOLIAGE_FLUTTER_TURNS + floor(34.0 * pace)) * t + phase));
    return 0.65 * roll + 0.35 * flutter;
}

fn foliage_wind(x: f32, cell: vec2i, stir_share: f32) -> f32 {
    let wind = drawn_wind_at(x).x;
    if (stir_share == 0.0) { return wind; }
    let own = abs(wind) * stir_share * FOLIAGE_STIR * foliage_stir(cell, sign(wind));
    return wind + own;
}

fn foliage_push(base: vec2f) -> f32 {
    let push_n = min(pushes.count.x, 32u);
    let fluid_scale = pushes.count.y;
    var push_dx = 0.0;
    for (var i = 0u; i < push_n; i++) {
        let item = pushes.items[i];
        let rad = item.pos_rad_kind.z;
        let delta = base - item.pos_rad_kind.xy;
        let d2 = dot(delta, delta);
        if (d2 < rad * rad) {
            let d = sqrt(d2);
            if (d < rad) {
                let u = 1.0 - d / rad;
                let falloff = u * u;
                if (item.pos_rad_kind.w > 0.5) {
                    if (d >= 1e-4) {
                        push_dx += (delta.x / d) * (falloff * item.vel_env.z);
                    }
                } else {
                    push_dx += item.vel_env.x * (falloff * item.vel_env.z);
                }
            }
        }
    }
    var fluid_dx = 0.0;
    if (fluid_scale > 0u) {
        let fscale = f32(fluid_scale);
        let c = vec2i(floor((base - g.origin) / fscale));
        let dims = vec2i(textureDimensions(fluid_vel_t));
        if (all(c >= vec2i(0)) && all(c < dims)) {
            fluid_dx = textureLoad(fluid_vel_t, c, 0).x * fscale;
        }
    }
    return push_dx + fluid_dx;
}

fn place(in: VsIn) -> VsOut {
    // A sprite of opacity 0 draws no pixel: its quad shrinks to a point outside the image. A
    // translucent sprite is left so in the opaque pass's list (SPEC 8.7).
    if (in.lofo.w == 0u) {
        var none: VsOut;
        none.pos = vec4f(2.0, 2.0, 2.0, 1.0);
        return none;
    }
    let info = sprites[in.sf.x];
    var size = vec2f(f32(unpack_lo(info.wh)), f32(unpack_hi(info.wh)));
    // A crop shows the top-left part alone, as if the sprite were that small.
    let crop = fxs[in.sf.y].crop.xy;
    size = select(size, min(size, crop), crop > vec2f(0.0));
    var pivot = vec2f(f32(sext16(unpack_lo(info.pivot))), f32(sext16(unpack_hi(info.pivot))));
    let flags = in.lofo.z;
    let corner = vec2f(f32(in.vi & 1u), f32(in.vi >> 1u));

    var uv = corner * size;
    if ((flags & FLIP_X) != 0u) { uv.x = size.x - uv.x; pivot.x = size.x - pivot.x; }
    if ((flags & FLIP_Y) != 0u) { uv.y = size.y - uv.y; pivot.y = size.y - pivot.y; }

    let lay = layers[in.lofo.x];
    let zoom = max(g.view.x, 1e-4);
    let snap = g.view.y > 0.5;
    // In `pixel_snap` mode, the layer's scroll offset and sprite pos are rounded so every sprite
    // lands on the same integer pixel grid; in smooth HD mode, positions stay continuous.
    let origin_l = select(g.origin * lay.xy, floor(g.origin * lay.xy + 0.5), snap);
    let pos_w = select(in.pos, floor(in.pos + 0.5), snap);
    let top_left_w = pos_w - origin_l - pivot;
    var p = (top_left_w + corner * size) * zoom;

    // Sway: the top row shifts by `amount × foliage_wind(base)`; the quad is widened by
    // that much on both sides so that the shifted rows are still covered.
    var sway = 0.0;
    var stiffness = 1.0;
    var local = corner * size;
    // An outer outline lies a pixel outside the sprite: the quad grows by one on every side.
    if ((flags & OUTLINE) != 0u && fxs[in.sf.y].outline.w > 1.5) {
        let grow = corner * 2.0 - 1.0;
        p += grow * zoom;
        local += grow;
    }
    // Wobble: rows shift sideways by up to the amplitude, so the quad widens by that much.
    if ((flags & WOBBLE) != 0u) {
        let dx = (corner.x * 2.0 - 1.0) * ceil(abs(fxs[in.sf.y].more.y));
        p.x += dx * zoom;
        local.x += dx;
    }
    // A transform turns and scales the sprite about its pivot: the quad is the box round the
    // turned rectangle, and `local` is measured from the pivot's pixel.
    if ((flags & TRANSFORM) != 0u) {
        let fx = fxs[in.sf.y];
        let m = fx.transform;
        let at = (pos_w - origin_l) * zoom;
        let a = -pivot;
        let b = size - pivot;
        let c0 = vec2f(m.x * a.x + m.y * a.y, m.z * a.x + m.w * a.y);
        let c1 = vec2f(m.x * b.x + m.y * a.y, m.z * b.x + m.w * a.y);
        let c2 = vec2f(m.x * a.x + m.y * b.y, m.z * a.x + m.w * b.y);
        let c3 = vec2f(m.x * b.x + m.y * b.y, m.z * b.x + m.w * b.y);
        let raw_lo = min(min(c0, c1), min(c2, c3));
        let raw_hi = max(max(c0, c1), max(c2, c3));
        var lo = select(raw_lo, floor(raw_lo), snap);
        var hi = select(raw_hi, ceil(raw_hi), snap);
        // Room for an outer outline, analytical AA margin in smooth mode, and wobble.
        var grow = select(0.0, 1.0, (flags & OUTLINE) != 0u && fx.outline.w > 1.5);
        grow += select(1.0 / zoom, 0.0, snap);
        if ((flags & WOBBLE) != 0u) {
            grow += ceil(abs(fx.more.y) * max(length(m.xz), length(m.yw)));
        }
        lo -= grow;
        hi += grow;
        local = mix(lo, hi, corner);
        p = at + local * zoom;
    } else if ((flags & SWAY) != 0u) {
        let amount = fxs[in.sf.y].params.w;
        let packed = u32(fxs[in.sf.y].silhouette.w);
        let own = vec2f(f32(packed & 255u), f32(packed >> 8u)) / 255.0;
        let base_x = pos_w.x - pivot.x + size.x * 0.5;
        let base = vec2f(base_x, pos_w.y - pivot.y + size.y);
        let wind_sway = amount * foliage_wind(base_x, vec2i(floor(base)), own.x);
        let max_extra = max(size.y, 16.0);
        sway = wind_sway + clamp(foliage_push(base) * amount, -max_extra, max_extra);
        stiffness = 1.0 + 3.0 * own.y;
        let widen = ceil(abs(sway));
        let dx = (corner.x * 2.0 - 1.0) * widen;
        p.x += dx * zoom;
        local.x += dx;
    }

    let depth = scene_depth(in.lofo.x, lay, (top_left_w.y + size.y) * zoom, in.lofo.y);

    var out: VsOut;
    out.pos = vec4f(p.x / g.internal.x * 2.0 - 1.0, 1.0 - p.y / g.internal.y * 2.0, depth, 1.0);
    out.uv = uv;
    out.rect = vec4u(unpack_lo(info.xy), unpack_hi(info.xy), vec2u(size));
    out.info4 = vec4u(info.page, in.sf.y, flags, in.lofo.w);
    out.local = local;
    out.sway = sway;
    out.stiffness = stiffness;
    out.paint = vec3f(floor(g.origin * lay.xy + 0.5), lay.w);
    out.pivot = pivot;
    return out;
}

// A shift rounded to whole pixels, halves away from zero, so that a push either way is alike.
fn whole(shift: f32) -> i32 {
    return i32(sign(shift) * floor(abs(shift) + 0.5));
}

// Maps a display-space sprite texel coordinate `q` into atlas-local texel space, applying
// wobble and horizontal/vertical flips.
fn to_atlas_texel(in: VsOut, q: vec2i) -> vec2i {
    let size = vec2i(in.rect.zw);
    var t = q;
    if ((in.info4.z & WOBBLE) != 0u) {
        let w = fxs[in.info4.y].more;
        t.x -= whole(w.y * sin(6.2831853 * (w.z * f32(t.y) + w.w * g.time)));
    }
    if ((in.info4.z & FLIP_X) != 0u) { t.x = size.x - 1 - t.x; }
    if ((in.info4.z & FLIP_Y) != 0u) { t.y = size.y - 1 - t.y; }
    return t;
}

// Clamped atlas read for Clean Rotation: anything outside [0, size - 1] is transparent so
// neighbouring atlas sprites can never bleed into the 3x3 neighbourhood.
fn clean_sample(in: VsOut, q: vec2i) -> vec4f {
    let at = to_atlas_texel(in, q);
    if (!inside(in, at)) { return vec4f(0.0); }
    return textureLoad(atlas, vec2i(in.rect.xy) + at, i32(in.info4.x & 0xffffu), 0);
}

// Perceptual colour similarity for Clean Rotation slope detection: transparent pixels are
// distinct from opaque/translucent ones, and RGB is compared in approximate sRGB (sqrt linear).
fn clean_similar(c1: vec4f, c2: vec4f) -> bool {
    if (c1.a < 0.01 && c2.a < 0.01) { return true; }
    if (abs(c1.a - c2.a) > 0.1) { return false; }
    let s1 = sqrt(max(c1.rgb, vec3f(0.0)));
    let s2 = sqrt(max(c2.rgb, vec3f(0.0)));
    return length(s1 - s2) < 0.05;
}

// Signed distance into one corner's CleanEdge slope region (< 0.0 inside; 1.0 when inactive).
// Recognises 45-degree diagonals, shallow/steep 2:1 slopes, sharp 90-degree corners, and
// preserves 1-pixel thin diagonal strokes without breaking or eroding them.
fn clean_corner_dist(
    u: f32, v: f32,
    mc: vec4f, nx: vec4f, ny: vec4f,
    diag: vec4f, flank_h: vec4f, flank_v: vec4f,
    opp_x: vec4f, opp_y: vec4f,
) -> f32 {
    if (!clean_similar(nx, ny) || clean_similar(nx, mc)) { return 1.0; }
    let ext_h = clean_similar(flank_h, ny);
    let ext_v = clean_similar(flank_v, nx);
    if (ext_h && ext_v) { return 1.0; }
    let is_thin_self = !clean_similar(opp_x, mc) && !clean_similar(opp_y, mc)
        && (clean_similar(flank_h, mc) || clean_similar(flank_v, mc));
    if (is_thin_self) {
        return (u + v) - 0.25;
    }
    if (ext_h) {
        return (u + 2.0 * v - 1.0) * 0.5;
    }
    if (ext_v) {
        return (2.0 * u + v - 1.0) * 0.5;
    }
    let thresh = select(0.5, 0.75, !clean_similar(diag, nx));
    return (u + v) - thresh;
}

// CleanEdge 3x3 exact-texel reconstruction in display sprite space. Returns an integer offset
// from `floor(p)` (either (0,0) or one of the 4 cardinal neighbours) so no colours are blended.
fn clean_edge_offset(in: VsOut, p: vec2f) -> vec2i {
    let base = vec2i(floor(p));
    let size = vec2i(in.rect.zw);
    if ((in.info4.z & WOBBLE) == 0u && (any(base < vec2i(0)) || any(base >= size))) {
        return vec2i(0);
    }
    let f = p - floor(p);
    let tl = clean_sample(in, base + vec2i(-1, -1));
    let tc = clean_sample(in, base + vec2i( 0, -1));
    let tr = clean_sample(in, base + vec2i( 1, -1));
    let ml = clean_sample(in, base + vec2i(-1,  0));
    let mc = clean_sample(in, base);
    let mr = clean_sample(in, base + vec2i( 1,  0));
    let bl = clean_sample(in, base + vec2i(-1,  1));
    let bc = clean_sample(in, base + vec2i( 0,  1));
    let br = clean_sample(in, base + vec2i( 1,  1));
    // Leave pure checkerboards / X-crossings unmodified.
    if (clean_similar(tl, mc) && clean_similar(tr, mc) && clean_similar(bl, mc) && clean_similar(br, mc)
        && !clean_similar(tc, mc) && !clean_similar(ml, mc) && !clean_similar(mr, mc) && !clean_similar(bc, mc)) {
        return vec2i(0);
    }

    var best_d = 0.0;
    var best_off = vec2i(0);

    let d_tl = clean_corner_dist(f.x, f.y, mc, ml, tc, tl, tr, bl, mr, bc);
    if (d_tl < best_d) {
        best_d = d_tl;
        best_off = select(vec2i(0, -1), vec2i(-1, 0), f.x < f.y);
    }
    let d_tr = clean_corner_dist(1.0 - f.x, f.y, mc, mr, tc, tr, tl, br, ml, bc);
    if (d_tr < best_d) {
        best_d = d_tr;
        best_off = select(vec2i(0, -1), vec2i(1, 0), (1.0 - f.x) < f.y);
    }
    let d_bl = clean_corner_dist(f.x, 1.0 - f.y, mc, ml, bc, bl, br, tl, mr, tc);
    if (d_bl < best_d) {
        best_d = d_bl;
        best_off = select(vec2i(0, 1), vec2i(-1, 0), f.x < (1.0 - f.y));
    }
    let d_br = clean_corner_dist(1.0 - f.x, 1.0 - f.y, mc, mr, bc, br, bl, tr, ml, tc);
    if (d_br < best_d) {
        best_d = d_br;
        best_off = select(vec2i(0, 1), vec2i(1, 0), (1.0 - f.x) < (1.0 - f.y));
    }
    return best_off;
}

// The texel of the sprite at a point of the quad; it may lie outside the sprite. `l` is in
// pixels from the sprite's own top-left before flipping, or, for a transformed sprite, from
// its pivot on screen, which the inverse of the transform takes back into the sprite: either
// the texel a pixel's centre lands in, or its CleanEdge cardinal neighbour (`clean_edge_offset`)
// when Clean Rotation is active on a non-axis-aligned transform, so no colour is mixed. With sway, each row is shifted
// sideways by whole pixels, the top row by `sway` and the base not at all; with wobble, each
// row by its place in a travelling wave.
fn texel_at(in: VsOut, l: vec2f) -> vec2i {
    let size = vec2i(in.rect.zw);
    var t: vec2i;
    if ((in.info4.z & TRANSFORM) != 0u) {
        let fx = fxs[in.info4.y];
        let m = fx.transform;
        let det = m.x * m.w - m.y * m.z;
        if (abs(det) < 1e-6) { return vec2i(-1); }
        let back = vec2f(m.w * l.x - m.y * l.y, m.x * l.y - m.z * l.x) / det;
        let p = back + in.pivot;
        let cr_ov = fx.crop.w;
        let use_clean = select(g.wind2.w > 0.5, cr_ov > 0.0, abs(cr_ov) > 0.5);
        let axis_aligned = (abs(m.y) < 1e-4 && abs(m.z) < 1e-4) || (abs(m.x) < 1e-4 && abs(m.w) < 1e-4);
        t = vec2i(floor(p));
        if (use_clean && !axis_aligned) {
            t += clean_edge_offset(in, p);
        }
    } else {
        t = vec2i(floor(l));
        if (in.sway != 0.0) {
            let r = clamp(t.y, 0, size.y - 1);
            let above = f32(size.y - 1 - r) / f32(max(size.y - 1, 1));
            // `pow` is not exact at 1 on every GPU, and a linear sway must stay as it was.
            t.x -= whole(in.sway * select(pow(above, in.stiffness), above, in.stiffness == 1.0));
        }
    }
    return to_atlas_texel(in, t);
}

fn inside(in: VsOut, t: vec2i) -> bool {
    return all(t >= vec2i(0)) && all(t < vec2i(in.rect.zw));
}

// Is the sprite opaque at texel `t`? Nothing outside it is.
fn opaque(in: VsOut, t: vec2i) -> bool {
    return inside(in, t) && textureLoad(atlas, vec2i(in.rect.xy) + t, i32(in.info4.x & 0xffffu), 0).a >= 0.5;
}

// Is any of the four pixels next to this point of the quad opaque (`want` true), or clear?
fn neighbour(in: VsOut, want: bool) -> bool {
    let l = in.local;
    return opaque(in, texel_at(in, l + vec2f(1.0, 0.0))) == want
        || opaque(in, texel_at(in, l - vec2f(1.0, 0.0))) == want
        || opaque(in, texel_at(in, l + vec2f(0.0, 1.0))) == want
        || opaque(in, texel_at(in, l - vec2f(0.0, 1.0))) == want;
}

// `outline` is true for a pixel drawn in the outline's colour, which has no texel of its own
// for an outer outline: it takes no aux data. `own` is the texel's colour after the palette
// swap, and `plain` is true when `color` is that colour tinted and flashed (not an outline
// nor a burning edge), so a colour cycle can move it.
struct Shaded { color: vec3f, emissive: f32, texel: vec2i, rgba: vec4f, outline: bool, own: vec3f, plain: bool };

// The colour a texel of colour `rgb` is drawn in: tinted, then flashed.
fn tinted(fx: Fx, rgb: vec3f) -> vec3f {
    return mix(rgb * fx.tint.rgb, fx.flash.rgb, fx.flash.a);
}

struct AtlasSample {
    texel: vec4f,
    texel_i: vec2i,
    in_bounds: bool,
    edge_aa: f32,
    use_nearest: bool,
};

fn should_use_nearest(in: VsOut) -> bool {
    let fx = fxs[in.info4.y];
    if (fx.tint.w < -0.5) { return true; }
    if (fx.tint.w > 0.5) { return false; }
    if ((in.info4.z & TRANSFORM) != 0u) {
        let cr_ov = fx.crop.w;
        let use_clean = select(g.wind2.w > 0.5, cr_ov > 0.0, abs(cr_ov) > 0.5);
        let m = fx.transform;
        let axis_aligned = (abs(m.y) < 1e-4 && abs(m.z) < 1e-4) || (abs(m.x) < 1e-4 && abs(m.w) < 1e-4);
        if (use_clean && !axis_aligned) { return true; }
    }
    return ((in.info4.x & FILTER_NEAREST) != 0u) || (g.view.z > 0.5);
}

fn sprite_local_f(in: VsOut) -> vec2f {
    let size = vec2f(in.rect.zw);
    var p: vec2f;
    if ((in.info4.z & TRANSFORM) != 0u) {
        let fx = fxs[in.info4.y];
        let m = fx.transform;
        let det = m.x * m.w - m.y * m.z;
        let safe_det = select(det, 1.0, abs(det) < 1e-6);
        let back = vec2f(m.w * in.local.x - m.y * in.local.y, m.x * in.local.y - m.z * in.local.x) / safe_det;
        p = back + in.pivot;
    } else {
        p = in.local;
        if (in.sway != 0.0) {
            let r = clamp(floor(p.y), 0.0, max(size.y - 1.0, 0.0));
            let above = (size.y - 1.0 - r) / max(size.y - 1.0, 1.0);
            let s = in.sway * select(pow(above, in.stiffness), above, in.stiffness == 1.0);
            p.x -= select(s, f32(whole(s)), g.view.y > 0.5);
        }
    }
    if ((in.info4.z & WOBBLE) != 0u) {
        let w = fxs[in.info4.y].more;
        let shift = w.y * sin(6.2831853 * (w.z * floor(p.y) + w.w * g.time));
        p.x -= select(shift, f32(whole(shift)), g.view.y > 0.5);
    }
    return p;
}

// Samples the sprite atlas using linear + mipmaps or opt-in nearest. Must be called at the top
// of every fragment entry point before any non-uniform branch or discard so derivatives stay valid.
fn sample_sprite_atlas(in: VsOut) -> AtlasSample {
    let size = vec2f(in.rect.zw);
    let size_i = vec2i(in.rect.zw);
    let page = i32(in.info4.x & 0xffffu);
    var p = sprite_local_f(in);
    if ((in.info4.z & FLIP_X) != 0u) { p.x = size.x - p.x; }
    if ((in.info4.z & FLIP_Y) != 0u) { p.y = size.y - p.y; }

    let inv_page = 1.0 / max(g.view.w, 1.0);
    let uv_raw = (vec2f(in.rect.xy) + p) * inv_page;
    let duv_dx = dpdx(uv_raw);
    let duv_dy = dpdy(uv_raw);
    let fw_p = max(fwidth(p), vec2f(1e-4));

    let p_clamped = clamp(p, vec2f(0.5), max(size - vec2f(0.5), vec2f(0.5)));
    let uv_clamped = (vec2f(in.rect.xy) + p_clamped) * inv_page;
    let linear_texel = textureSampleGrad(atlas, atlas_linear, uv_clamped, page, duv_dx, duv_dy);

    let use_nearest = should_use_nearest(in);
    let snap = g.view.y > 0.5;
    let fx = fxs[in.info4.y];
    let det_zero = ((in.info4.z & TRANSFORM) != 0u) && abs(fx.transform.x * fx.transform.w - fx.transform.y * fx.transform.z) < 1e-6;

    var out: AtlasSample;
    out.use_nearest = use_nearest;
    if (det_zero) {
        out.texel = vec4f(0.0);
        out.texel_i = vec2i(-1);
        out.in_bounds = false;
        out.edge_aa = 0.0;
        return out;
    }

    if (use_nearest) {
        let t = texel_at(in, in.local);
        let ok = inside(in, t);
        out.texel = select(vec4f(0.0), textureLoad(atlas, vec2i(in.rect.xy) + t, page, 0), ok);
        out.texel_i = t;
        out.in_bounds = ok;
        out.edge_aa = select(0.0, 1.0, ok);
        return out;
    }

    let edge_dist = min(p, size - p);
    let aa_xy = clamp(edge_dist / fw_p + 0.5, vec2f(0.0), vec2f(1.0));
    let in_rect = all(p >= vec2f(0.0)) && all(p < size);
    let edge_aa = select(aa_xy.x * aa_xy.y, select(0.0, 1.0, in_rect), snap);
    let ok = all(p >= -fw_p) && all(p <= size + fw_p) && edge_aa > 0.0;
    out.texel = select(vec4f(0.0), linear_texel, ok);
    out.texel_i = clamp(vec2i(floor(p)), vec2i(0), max(size_i - vec2i(1), vec2i(0)));
    out.in_bounds = in_rect;
    out.edge_aa = edge_aa;
    return out;
}

fn shade_with(in: VsOut, samp: AtlasSample) -> Shaded {
    var t: vec2i;
    var solid: bool;
    var edge = false;
    var texel: vec4f;

    if (samp.use_nearest || (in.info4.z & OUTLINE) != 0u) {
        t = texel_at(in, in.local);
        solid = opaque(in, t);
        // An outline (SPEC 8.4): outer, on clear pixels next to the sprite; inner, on the
        // sprite's pixels next to clear ones or its edge.
        if ((in.info4.z & OUTLINE) != 0u) {
            let mode = fxs[in.info4.y].outline.w;
            edge = select(solid && neighbour(in, false), !solid && neighbour(in, true), mode > 1.5);
        }
        if (!solid && !edge) { discard; }
        texel = select(vec4f(0.0), textureLoad(atlas, vec2i(in.rect.xy) + t, i32(in.info4.x & 0xffffu), 0), inside(in, t));
    } else {
        t = samp.texel_i;
        solid = samp.in_bounds && samp.texel.a >= 0.5;
        if (!solid) { discard; }
        texel = samp.texel;
    }

    let wp = world_px(in.pos.xy);
    if (in.info4.w < 255u && f32(in.info4.w) / 255.0 <= bayer4(wp)) { discard; }

    let fx = fxs[in.info4.y];
    if (fx.params.y > 0.0) {
        // Dissolve: noise is fixed to the sprite's own texels so it travels with it.
        let n = hash21(vec2f(t) + 17.0);
        if (n < fx.params.y) { discard; }
    }
    // Recover straight RGB from premultiplied atlas storage (exact no-op when alpha == 1.0).
    let straight_rgb = select(vec3f(0.0), texel.rgb / max(texel.a, 1e-5), texel.a > 1e-5);
    var s: Shaded;
    s.texel = t;
    s.rgba = vec4f(straight_rgb, texel.a);
    s.outline = edge && !solid;
    var rgb = straight_rgb;
    if (fx.more.x > 0.5) {
        rgb = swapped(rgb, i32(fx.more.x) - 1);
    }
    s.own = rgb;
    s.plain = !edge;
    s.color = select(tinted(fx, rgb), mix(fx.outline.rgb, fx.flash.rgb, fx.flash.a), edge);
    s.emissive = fx.params.x;
    if (fx.params.y > 0.0 && hash21(vec2f(t) + 17.0) < fx.params.y + 0.12) {
        s.color = vec3f(1.0, 0.55, 0.15); // burning edge
        s.emissive = 1.0;
        s.plain = false;
    }
    return s;
}

fn shade(in: VsOut) -> Shaded {
    let samp = sample_sprite_atlas(in);
    return shade_with(in, samp);
}

struct GBuffer {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @location(2) material: vec4f, // emissive, occluder, lit amount, coverage
};

// What a material is given for this pixel (SPEC 10.3), with the effects of 8.4 applied; a
// pixel the sprite does not draw is discarded here.
fn sprite_in(in: VsOut) -> MaterialIn {
    let s = shade(in);
    var m: MaterialIn;
    m.world = floor(in.pos.xy) + in.paint.xy;
    m.color = s.color;
    // A colour cycle (SPEC 9.15) moves the texel's own colour, before the tint, the flash
    // and the paint, and its glow with it.
    var glow = 1.0;
    if (s.plain && cycles.count.x > 0u) {
        let c = cycled(s.own, vec2i(m.world));
        m.color = tinted(fxs[in.info4.y], c.color);
        glow = c.glow;
    }
    if (in.paint.z > 0.0) {
        m.color = painted(m.color, u32(in.paint.z), vec2i(floor(in.pos.xy) + in.paint.xy));
    }
    m.texel = s.rgba;
    m.aux = vec4f(0.5, 0.5, 0.0, 0.0);
    m.local = s.texel;
    m.size = vec2i(in.rect.zw);
    m.time = g.time;
    m.normal = vec2f(0.5);
    m.emissive = s.emissive;
    m.occluder = select(0.0, 1.0, (in.info4.z & SHADOW) != 0u);
    m.gloss = fxs[in.info4.y].crop.z;
    if ((in.info4.x & HAS_AUX) != 0u && !s.outline) {
        let a = textureLoad(aux_atlas, vec2i(in.rect.xy) + s.texel, i32(in.info4.x & 0xffffu), 0);
        m.aux = a;
        m.normal = a.rg;
        // A mirrored sprite's surface faces the other way. Flat is 128, so mirror around 128/255.
        if ((in.info4.z & FLIP_X) != 0u) { m.normal.x = 256.0 / 255.0 - m.normal.x; }
        if ((in.info4.z & FLIP_Y) != 0u) { m.normal.y = 256.0 / 255.0 - m.normal.y; }
        if ((in.info4.z & TRANSFORM) != 0u) {
            // Rotate the normal by the orthonormalized 2x2 transform columns so scaling does not skew it.
            let t = fxs[in.info4.y].transform;
            let c0_raw = vec2f(t.x, t.z);
            let c1_raw = vec2f(t.y, t.w);
            let l0 = length(c0_raw);
            let l1 = length(c1_raw);
            if (l0 > 1e-5 && l1 > 1e-5) {
                let n2 = m.normal * 2.0 - 1.0;
                let rot = (c0_raw / l0) * n2.x + (c1_raw / l1) * n2.y;
                m.normal = clamp(rot * 0.5 + 0.5, vec2f(0.0), vec2f(1.0));
            }
        }
        m.emissive = max(m.emissive, a.b);
        let raw_a = u32(round(a.a * 255.0));
        m.occluder = max(m.occluder, f32((raw_a & 128u) != 0u));
        m.gloss = max(m.gloss, f32(raw_a & 127u) / 127.0);
    }
    m.emissive *= glow;
    m.lit = (in.info4.z & UNLIT) == 0u;
    return m;
}

// Writes what the standard look or a material gave to the scene buffers.
fn sprite_out(in: VsOut, m: MaterialOut) -> GBuffer {
    var out: GBuffer;
    // Alpha is not coverage here (that is material.a): it says how strong a trail this sprite leaves.
    out.albedo = vec4f(m.albedo, 1.0 - fxs[in.info4.y].params.z);
    out.normal = vec4f(m.normal, 0.0, clamp(m.gloss, 0.0, 1.0));
    out.material = vec4f(m.emissive, m.occluder, select(0.0, 1.0, m.lit), 1.0);
    return out;
}

@fragment
fn fs(in: VsOut) -> GBuffer {
    return sprite_out(in, standard(sprite_in(in)));
}

// Translucent variants (SPEC 8.7): the sprite's colour and its soft alpha, times its
// opacity, for the pipeline's blend to mix over the lit image. The colour is lit as the
// composite lights a pixel (9.2, pass 7), by the light buffer where the sprite is, and glows
// by its emissive strength; the multiply variant filters by the colour as it is.
@group(3) @binding(0) var translucent_light: texture_2d<f32>;

fn translucent(in: VsOut, lit: bool) -> vec4f {
    let samp = sample_sprite_atlas(in);
    let op = f32(in.info4.w) / 255.0;
    let cov = op * samp.edge_aa;
    let a = samp.texel.a * cov;
    if (a <= 0.0) { discard; }
    let fx = fxs[in.info4.y];
    // `samp.texel.rgb` is already premultiplied by `samp.texel.a`.
    var rgb = samp.texel.rgb;
    if (fx.more.x > 0.5) {
        let straight = rgb / max(samp.texel.a, 1e-5);
        rgb = swapped(straight, i32(fx.more.x) - 1) * samp.texel.a;
    }
    rgb = mix(rgb * fx.tint.rgb, fx.flash.rgb * samp.texel.a, fx.flash.a) * cov;
    if (!lit) { return vec4f(rgb, a); }
    var emissive = fx.params.x;
    if ((in.info4.x & HAS_AUX) != 0u) {
        let page = i32(in.info4.x & 0xffffu);
        emissive = max(emissive, textureLoad(aux_atlas, vec2i(in.rect.xy) + samp.texel_i, page, 0).b);
    }
    var light = vec3f(1.0);
    if (g.params.x > 0.5 && (in.info4.z & UNLIT) == 0u) {
        light = textureLoad(translucent_light, vec2i(in.pos.xy), 0).rgb;
    }
    return vec4f(rgb * light + rgb * emissive * g.params.y, a);
}

// Premultiplied, for one pipeline to blend alpha and additive sprites alike, in the order
// they are drawn: it adds the colour and keeps `1 - alpha` of what is behind, so an additive
// sprite gives alpha 0 and keeps all of it.
@fragment
fn fs_translucent(in: VsOut) -> @location(0) vec4f {
    let c = translucent(in, true);
    return vec4f(c.rgb, select(c.a, 0.0, in.blend == 1u));
}

@fragment
fn fs_translucent_multiply(in: VsOut) -> @location(0) vec4f {
    let c = translucent(in, false);
    return vec4f(vec3f(1.0 - c.a) + c.rgb, 1.0);
}

// Silhouette variant: drawn a second time where something nearer hides the sprite (the
// depth test is turned round), its shape in one flat colour, unlit. The pipeline writes
// only the colour and the lit amount; what hides the sprite keeps its normal and occluder.
@fragment
fn fs_silhouette(in: VsOut) -> GBuffer {
    if (!opaque(in, texel_at(in, in.local))) { discard; }
    let wp = world_px(in.pos.xy);
    if (in.info4.w < 255u && f32(in.info4.w) / 255.0 <= bayer4(wp)) { discard; }
    var out: GBuffer;
    out.albedo = vec4f(fxs[in.info4.y].silhouette.rgb, 1.0);
    out.normal = vec4f(0.5, 0.5, 0.0, 0.0);
    out.material = vec4f(0.0, 0.0, 0.0, 1.0);
    return out;
}

// Overlay variant: smooth premultiplied alpha blending in HD mode, palette-exact cutout in pixel_snap mode.
@fragment
fn fs_overlay(in: VsOut) -> @location(0) vec4f {
    let samp = sample_sprite_atlas(in);
    let fx = fxs[in.info4.y];
    let use_cutout = (g.view.y > 0.5) || ((in.info4.z & OUTLINE) != 0u) || (fx.params.y > 0.0);
    if (use_cutout) {
        let s = shade_with(in, samp);
        return vec4f(s.color, 1.0);
    }
    let op = f32(in.info4.w) / 255.0;
    let cov = op * samp.edge_aa;
    let a = samp.texel.a * cov;
    if (a <= 0.0) { discard; }
    var rgb = samp.texel.rgb;
    if (fx.more.x > 0.5) {
        let straight = rgb / max(samp.texel.a, 1e-5);
        rgb = swapped(straight, i32(fx.more.x) - 1) * samp.texel.a;
    }
    rgb = mix(rgb * fx.tint.rgb, fx.flash.rgb * samp.texel.a, fx.flash.a) * cov;
    return vec4f(rgb, a);
}

// Distortion variant: the sprite bends the picture instead of being drawn. It writes a push
// in pixels, added to whatever else is in the distortion buffer (distort.wgsl resamples).
// The effect entry is used differently here: params = strength in pixels, kind, wavelength, speed.
@fragment
fn fs_distort(in: VsOut) -> @location(0) vec4f {
    let t = clamp(vec2i(floor(in.uv)), vec2i(0), vec2i(in.rect.zw) - 1);
    let texel = textureLoad(atlas, vec2i(in.rect.xy) + t, i32(in.info4.x & 0xffffu), 0);
    let fx = fxs[in.info4.y];
    // The sprite's alpha is how much of the strength a pixel gets, so soft edges fade the effect out.
    let strength = fx.params.x * texel.a;
    if (fx.params.y < 0.5) {
        // Heat haze: a sideways wobble in waves that rise through the sprite.
        let w = floor(in.pos.xy + g.origin);
        let phase = 6.2831853 * (w.y / max(fx.params.z, 1.0) + g.time * fx.params.w);
        return vec4f(sin(phase + sin(w.x * 0.9) * 0.8) * strength, 0.0, 0.0, 0.0);
    }
    // Map: red and green say which way the picture is pushed, 128 meaning not at all. The
    // atlas hands premultiplied linear colours over; recover straight RG, then encode sRGB bytes.
    let lin = select(vec2f(0.0), texel.rg / max(texel.a, 1e-5), texel.a > 1e-5);
    let byte = select(1.055 * pow(lin, vec2f(1.0 / 2.4)) - 0.055, lin * 12.92, lin <= vec2f(0.0031308)) * 255.0;
    var dir = (byte - 128.0) / 127.0;
    if ((in.info4.z & FLIP_X) != 0u) { dir.x = -dir.x; }
    if ((in.info4.z & FLIP_Y) != 0u) { dir.y = -dir.y; }
    return vec4f(dir * strength, 0.0, 0.0);
}
