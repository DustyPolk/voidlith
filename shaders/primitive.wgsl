// Pixel-perfect world primitives & ribbons.
// Reuses `Layouts::sprite_pl` (Pass 1 opaque) and `Layouts::translucent_pl` (Pass 9 translucent).

struct SpriteInfo { xy: u32, wh: u32, pivot: u32, page: u32 };

@group(1) @binding(0) var<storage, read> sprites: array<SpriteInfo>;
@group(1) @binding(2) var atlas: texture_2d_array<f32>;
@group(1) @binding(3) var<uniform> layers: array<vec4f, 256>;
@group(1) @binding(4) var aux_atlas: texture_2d_array<f32>;
@group(1) @binding(8) var atlas_linear: sampler;
@group(3) @binding(0) var translucent_light: texture_2d<f32>;

const HAS_AUX: u32 = 0x10000u;
const FILTER_NEAREST: u32 = 0x20000u;

const PRIM_UNLIT: u32 = 1u;
const PRIM_CASTS_SHADOW: u32 = 2u;
const PRIM_HAS_SPRITE: u32 = 4u;
const PRIM_SHAPE_CIRCLE: u32 = 8u;
const PRIM_SHAPE_RING: u32 = 16u;
const PRIM_BLEND_ADD: u32 = 32u;
const PRIM_BLEND_MUL: u32 = 64u;

struct VsIn {
    @location(0) pos: vec2f,
    @location(1) uv: vec2f,
    @location(2) color: vec4f,
    @location(3) params: vec4f, // emissive, gloss, opacity, trail
    @location(4) info: vec4u,   // x: layer | (order << 8) | (flags << 16), y: sprite_id, z: shape_param, w: shape_param2
};

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
    @location(2) params: vec4f,
    @location(3) @interpolate(flat) info: vec4u,
};

struct GBuffer {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @location(2) material: vec4f, // emissive, occluder, lit amount, coverage
};

fn unpack_lo(v: u32) -> u32 { return v & 0xffffu; }
fn unpack_hi(v: u32) -> u32 { return v >> 16u; }

@vertex
fn vs(in: VsIn) -> VsOut {
    let layer = in.info.x & 0xffu;
    let order = (in.info.x >> 8u) & 0xffu;
    let lay = layers[layer];
    let zoom = max(g.view.x, 1e-4);
    let snap = g.view.y > 0.5;
    let origin_l = select(g.origin * lay.xy, floor(g.origin * lay.xy + 0.5), snap);
    let p = (in.pos - origin_l) * zoom;
    let frac = f32(order) / 256.0;
    let depth = 1.0 - ((f32(layer) + frac) / 256.0) * 0.999 - 0.0005;

    var out: VsOut;
    out.pos = vec4f(p.x / g.internal.x * 2.0 - 1.0, 1.0 - p.y / g.internal.y * 2.0, depth, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.params = in.params;
    out.info = in.info;
    return out;
}

// Analytical SDF coverage for circle and ring primitives: smooth anti-aliased edges in HD mode,
// exact rounded pixel cutout in `pixel_snap` mode. Called before any discard (uniform control flow).
fn shape_coverage(uv: vec2f, flags: u32, p1: u32, p2: u32) -> f32 {
    let fw = max(length(fwidth(uv)) * 0.70710678, 1e-4);
    let snap = g.view.y > 0.5;
    if ((flags & PRIM_SHAPE_CIRCLE) != 0u) {
        let r = bitcast<f32>(p1);
        if (snap) {
            let d = round(uv);
            return select(1.0, 0.0, dot(d, d) > r * r + 1e-4);
        }
        let dist = length(uv);
        return 1.0 - smoothstep(r - fw * 0.5, r + fw * 0.5, dist - 1e-3);
    } else if ((flags & PRIM_SHAPE_RING) != 0u) {
        let inner = bitcast<f32>(p1);
        let outer = bitcast<f32>(p2);
        if (snap) {
            let d = round(uv);
            let d2 = dot(d, d);
            return select(1.0, 0.0, d2 > outer * outer + 1e-4 || (inner > 0.0 && d2 <= inner * inner + 1e-4));
        }
        let dist = length(uv);
        let outer_cov = 1.0 - smoothstep(outer - fw * 0.5, outer + fw * 0.5, dist - 1e-3);
        let inner_cov = select(1.0, smoothstep(inner - fw * 0.5, inner + fw * 0.5, dist - 1e-3), inner > 0.0);
        return outer_cov * inner_cov;
    }
    return 1.0;
}

struct Sampled {
    rgb: vec3f,       // premultiplied by tex_alpha when PRIM_HAS_SPRITE is set
    tex_alpha: f32,
    normal: vec2f,
    emissive: f32,
    occluder: f32,
    gloss: f32,
};

// Samples the primitive colour and optional sprite texture. Must run before any `discard` so
// `dpdx`/`dpdy` stay in uniform control flow.
fn sample_prim(in: VsOut, flags: u32) -> Sampled {
    let info = sprites[in.info.y];
    let rect_xy = vec2i(i32(unpack_lo(info.xy)), i32(unpack_hi(info.xy)));
    let size = vec2i(max(i32(unpack_lo(info.wh)), 1), max(i32(unpack_hi(info.wh)), 1));
    let size_f = vec2f(size);
    let page = i32(info.page & 0xffffu);

    var suv = in.uv;
    if ((flags & PRIM_SHAPE_CIRCLE) != 0u) {
        let r = max(bitcast<f32>(in.info.z), 1.0);
        suv = in.uv / (2.0 * r) + 0.5;
    } else if ((flags & PRIM_SHAPE_RING) != 0u) {
        let r = max(bitcast<f32>(in.info.w), 1.0);
        suv = in.uv / (2.0 * r) + 0.5;
    }

    let inv_page = 1.0 / max(g.view.w, 1.0);
    let raw_uv = (vec2f(rect_xy) + suv * size_f) * inv_page;
    let duv_dx = dpdx(raw_uv);
    let duv_dy = dpdy(raw_uv);

    let u = select(fract(suv.x), suv.x, suv.x >= 0.0 && suv.x <= 1.0);
    let v = select(fract(suv.y), suv.y, suv.y >= 0.0 && suv.y <= 1.0);
    let p_clamped = clamp(vec2f(u, v) * size_f, vec2f(0.5), max(size_f - vec2f(0.5), vec2f(0.5)));
    let uv_clamped = (vec2f(rect_xy) + p_clamped) * inv_page;
    let linear_texel = textureSampleGrad(atlas, atlas_linear, uv_clamped, page, duv_dx, duv_dy);

    var s: Sampled;
    s.rgb = in.color.rgb;
    s.tex_alpha = 1.0;
    s.normal = vec2f(0.5);
    s.emissive = in.params.x;
    s.occluder = select(0.0, 1.0, (flags & PRIM_CASTS_SHADOW) != 0u);
    s.gloss = clamp(in.params.y, 0.0, 1.0);

    if ((flags & PRIM_HAS_SPRITE) != 0u) {
        let tx = clamp(i32(floor(u * size_f.x)), 0, size.x - 1);
        let ty = clamp(i32(floor(v * size_f.y)), 0, size.y - 1);
        let use_nearest = ((info.page & FILTER_NEAREST) != 0u) || (g.view.z > 0.5);
        let texel = select(linear_texel, textureLoad(atlas, rect_xy + vec2i(tx, ty), page, 0), use_nearest);
        s.rgb = texel.rgb * in.color.rgb;
        s.tex_alpha = texel.a;

        if ((info.page & HAS_AUX) != 0u) {
            let a = textureLoad(aux_atlas, rect_xy + vec2i(tx, ty), page, 0);
            s.normal = a.rg;
            s.emissive = max(s.emissive, a.b);
            let raw_a = u32(round(a.a * 255.0));
            s.occluder = max(s.occluder, f32((raw_a & 128u) != 0u));
            s.gloss = max(s.gloss, f32(raw_a & 127u) / 127.0);
        }
    }
    return s;
}

@fragment
fn fs_opaque(in: VsOut) -> GBuffer {
    let flags = in.info.x >> 16u;
    let cov = shape_coverage(in.uv, flags, in.info.z, in.info.w);
    let s = sample_prim(in, flags);
    if (cov < 0.5) { discard; }
    if ((flags & PRIM_HAS_SPRITE) != 0u && s.tex_alpha < 0.5) { discard; }

    let opacity = clamp(in.params.z * in.color.a, 0.0, 1.0);
    if (opacity <= 0.0) { discard; }
    if (opacity < 0.999) {
        let wp = world_px(in.pos.xy);
        if (opacity <= bayer4(wp)) { discard; }
    }

    let albedo = select(s.rgb, s.rgb / max(s.tex_alpha, 1e-5), (flags & PRIM_HAS_SPRITE) != 0u);
    let lit = (flags & PRIM_UNLIT) == 0u;
    var out: GBuffer;
    out.albedo = vec4f(albedo, 1.0 - clamp(in.params.w, 0.0, 1.0));
    out.normal = vec4f(s.normal, 0.0, clamp(s.gloss, 0.0, 1.0));
    out.material = vec4f(s.emissive, s.occluder, select(0.0, 1.0, lit), 1.0);
    return out;
}

@fragment
fn fs_translucent(in: VsOut) -> @location(0) vec4f {
    let flags = in.info.x >> 16u;
    let cov = shape_coverage(in.uv, flags, in.info.z, in.info.w);
    let s = sample_prim(in, flags);
    let op = clamp(in.params.z * in.color.a, 0.0, 1.0) * cov;
    let a = s.tex_alpha * op;
    if (a <= 0.0) { discard; }

    var light = vec3f(1.0);
    if (g.params.x > 0.5 && (flags & PRIM_UNLIT) == 0u) {
        light = textureLoad(translucent_light, vec2i(in.pos.xy), 0).rgb;
    }
    let rgb = (s.rgb * light + s.rgb * s.emissive * g.params.y) * op;
    let is_add = (flags & PRIM_BLEND_ADD) != 0u;
    return vec4f(rgb, select(a, 0.0, is_add));
}

@fragment
fn fs_translucent_multiply(in: VsOut) -> @location(0) vec4f {
    let flags = in.info.x >> 16u;
    let cov = shape_coverage(in.uv, flags, in.info.z, in.info.w);
    let s = sample_prim(in, flags);
    let op = clamp(in.params.z * in.color.a, 0.0, 1.0) * cov;
    let a = s.tex_alpha * op;
    if (a <= 0.0) { discard; }

    return vec4f(vec3f(1.0 - a) + s.rgb * op, 1.0);
}
