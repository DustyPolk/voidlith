// Optional sprite palette-mask pass (`r8uint`).
// Draws sprite silhouettes into `t.palette_mask` writing `palette_id` (`u32`) where atlas
// alpha >= 0.5. Reuses `Layouts::sprite_pl` (`@group(0)` globals, `@group(1)` `sprite_bg`)
// and carries its 2x2 transform matrix directly on each instance so no `FxEntry` slot is used.

struct SpriteInfo { xy: u32, wh: u32, pivot: u32, page: u32 };

@group(1) @binding(0) var<storage, read> sprites: array<SpriteInfo>;
@group(1) @binding(2) var atlas: texture_2d_array<f32>;
@group(1) @binding(3) var<uniform> layers: array<vec4f, 256>;

const FLIP_X: u32 = 1u;
const FLIP_Y: u32 = 2u;
const TRANSFORM: u32 = 8u;
const CLEAN_OVERRIDE: u32 = 16u;
const CLEAN_ON: u32 = 32u;

struct VsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2f,
    @location(1) transform: vec4f, // 2x2 matrix a b c d, sprite to screen
    @location(2) sp: vec2u,        // x = sprite id
    @location(3) lpf: vec4u,       // x = layer, y = palette_id, z = flags
};

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) rect: vec4u,      // atlas x, y, w, h
    @location(2) @interpolate(flat) info4: vec4u,     // page | HAS_AUX, palette_id, flags, 0
    @location(3) @interpolate(flat) pivot: vec2f,
    @location(4) @interpolate(flat) transform: vec4f,
};

fn unpack_lo(v: u32) -> u32 { return v & 0xffffu; }
fn unpack_hi(v: u32) -> u32 { return v >> 16u; }
fn sext16(v: u32) -> i32 { return (i32(v << 16u)) >> 16u; }

@vertex
fn vs(in: VsIn) -> VsOut {
    let info = sprites[in.sp.x];
    let size = vec2f(f32(unpack_lo(info.wh)), f32(unpack_hi(info.wh)));
    var pivot = vec2f(f32(sext16(unpack_lo(info.pivot))), f32(sext16(unpack_hi(info.pivot))));
    let flags = in.lpf.z;
    let corner = vec2f(f32(in.vi & 1u), f32(in.vi >> 1u));

    if ((flags & FLIP_X) != 0u) { pivot.x = size.x - pivot.x; }
    if ((flags & FLIP_Y) != 0u) { pivot.y = size.y - pivot.y; }

    let lay = layers[in.lpf.x];
    let at = floor(in.pos + 0.5) - floor(g.origin * lay.xy + 0.5);
    var p: vec2f;
    var local: vec2f;
    if ((flags & TRANSFORM) != 0u) {
        let m = in.transform;
        let a = -pivot;
        let b = size - pivot;
        let c0 = vec2f(m.x * a.x + m.y * a.y, m.z * a.x + m.w * a.y);
        let c1 = vec2f(m.x * b.x + m.y * a.y, m.z * b.x + m.w * a.y);
        let c2 = vec2f(m.x * a.x + m.y * b.y, m.z * a.x + m.w * b.y);
        let c3 = vec2f(m.x * b.x + m.y * b.y, m.z * b.x + m.w * b.y);
        let lo = floor(min(min(c0, c1), min(c2, c3)));
        let hi = ceil(max(max(c0, c1), max(c2, c3)));
        local = mix(lo, hi, corner);
        p = at + local;
    } else {
        local = corner * size;
        p = at - pivot + local;
    }

    var out: VsOut;
    out.pos = vec4f(p.x / g.internal.x * 2.0 - 1.0, 1.0 - p.y / g.internal.y * 2.0, 0.0, 1.0);
    out.local = local;
    out.rect = vec4u(unpack_lo(info.xy), unpack_hi(info.xy), vec2u(size));
    out.info4 = vec4u(info.page, in.lpf.y, flags, 0u);
    out.pivot = pivot;
    out.transform = in.transform;
    return out;
}

fn pm_to_atlas(in: VsOut, q: vec2i) -> vec2i {
    let size = vec2i(in.rect.zw);
    let flags = in.info4.z;
    var t = q;
    if ((flags & FLIP_X) != 0u) { t.x = size.x - 1 - t.x; }
    if ((flags & FLIP_Y) != 0u) { t.y = size.y - 1 - t.y; }
    return t;
}

fn pm_sample(in: VsOut, q: vec2i) -> vec4f {
    let at = pm_to_atlas(in, q);
    let size = vec2i(in.rect.zw);
    if (any(at < vec2i(0)) || any(at >= size)) { return vec4f(0.0); }
    return textureLoad(atlas, vec2i(in.rect.xy) + at, i32(in.info4.x & 0xffffu), 0);
}

fn pm_similar(c1: vec4f, c2: vec4f) -> bool {
    if (c1.a < 0.01 && c2.a < 0.01) { return true; }
    if (abs(c1.a - c2.a) > 0.1) { return false; }
    let s1 = sqrt(max(c1.rgb, vec3f(0.0)));
    let s2 = sqrt(max(c2.rgb, vec3f(0.0)));
    return length(s1 - s2) < 0.05;
}

fn pm_corner_dist(
    u: f32, v: f32,
    mc: vec4f, nx: vec4f, ny: vec4f,
    diag: vec4f, flank_h: vec4f, flank_v: vec4f,
    opp_x: vec4f, opp_y: vec4f,
) -> f32 {
    if (!pm_similar(nx, ny) || pm_similar(nx, mc)) { return 1.0; }
    let ext_h = pm_similar(flank_h, ny);
    let ext_v = pm_similar(flank_v, nx);
    if (ext_h && ext_v) { return 1.0; }
    let is_thin_self = !pm_similar(opp_x, mc) && !pm_similar(opp_y, mc)
        && (pm_similar(flank_h, mc) || pm_similar(flank_v, mc));
    if (is_thin_self) { return (u + v) - 0.25; }
    if (ext_h) { return (u + 2.0 * v - 1.0) * 0.5; }
    if (ext_v) { return (2.0 * u + v - 1.0) * 0.5; }
    let thresh = select(0.5, 0.75, !pm_similar(diag, nx));
    return (u + v) - thresh;
}

fn pm_clean_offset(in: VsOut, p: vec2f) -> vec2i {
    let base = vec2i(floor(p));
    let size = vec2i(in.rect.zw);
    if (any(base < vec2i(0)) || any(base >= size)) { return vec2i(0); }
    let f = p - floor(p);
    let tl = pm_sample(in, base + vec2i(-1, -1));
    let tc = pm_sample(in, base + vec2i( 0, -1));
    let tr = pm_sample(in, base + vec2i( 1, -1));
    let ml = pm_sample(in, base + vec2i(-1,  0));
    let mc = pm_sample(in, base);
    let mr = pm_sample(in, base + vec2i( 1,  0));
    let bl = pm_sample(in, base + vec2i(-1,  1));
    let bc = pm_sample(in, base + vec2i( 0,  1));
    let br = pm_sample(in, base + vec2i( 1,  1));
    if (pm_similar(tl, mc) && pm_similar(tr, mc) && pm_similar(bl, mc) && pm_similar(br, mc)
        && !pm_similar(tc, mc) && !pm_similar(ml, mc) && !pm_similar(mr, mc) && !pm_similar(bc, mc)) {
        return vec2i(0);
    }
    var best_d = 0.0;
    var best_off = vec2i(0);
    let d_tl = pm_corner_dist(f.x, f.y, mc, ml, tc, tl, tr, bl, mr, bc);
    if (d_tl < best_d) { best_d = d_tl; best_off = select(vec2i(0, -1), vec2i(-1, 0), f.x < f.y); }
    let d_tr = pm_corner_dist(1.0 - f.x, f.y, mc, mr, tc, tr, tl, br, ml, bc);
    if (d_tr < best_d) { best_d = d_tr; best_off = select(vec2i(0, -1), vec2i(1, 0), (1.0 - f.x) < f.y); }
    let d_bl = pm_corner_dist(f.x, 1.0 - f.y, mc, ml, bc, bl, br, tl, mr, tc);
    if (d_bl < best_d) { best_d = d_bl; best_off = select(vec2i(0, 1), vec2i(-1, 0), f.x < (1.0 - f.y)); }
    let d_br = pm_corner_dist(1.0 - f.x, 1.0 - f.y, mc, mr, bc, br, bl, tr, ml, tc);
    if (d_br < best_d) { best_d = d_br; best_off = select(vec2i(0, 1), vec2i(1, 0), (1.0 - f.x) < (1.0 - f.y)); }
    return best_off;
}

@fragment
fn fs(in: VsOut) -> @location(0) u32 {
    let size = vec2i(in.rect.zw);
    let flags = in.info4.z;
    var t: vec2i;
    if ((flags & TRANSFORM) != 0u) {
        let m = in.transform;
        let det = m.x * m.w - m.y * m.z;
        if (abs(det) < 1e-6) { discard; }
        let back = vec2f(m.w * in.local.x - m.y * in.local.y, m.x * in.local.y - m.z * in.local.x) / det;
        let p = back + in.pivot;
        let axis_aligned = (abs(m.y) < 1e-4 && abs(m.z) < 1e-4) || (abs(m.x) < 1e-4 && abs(m.w) < 1e-4);
        t = vec2i(floor(p));
        let use_clean = select(g.wind2.w > 0.5, (flags & CLEAN_ON) != 0u, (flags & CLEAN_OVERRIDE) != 0u);
        if (use_clean && !axis_aligned) {
            t += pm_clean_offset(in, p);
        }
    } else {
        t = vec2i(floor(in.local));
    }
    t = pm_to_atlas(in, t);
    if (any(t < vec2i(0)) || any(t >= size)) { discard; }
    let texel = textureLoad(atlas, vec2i(in.rect.xy) + t, i32(in.info4.x & 0xffffu), 0);
    if (texel.a < 0.5) { discard; }
    return in.info4.y;
}
