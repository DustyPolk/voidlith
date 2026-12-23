// Paint stamps (SPEC 13.2): sprites drawn into one 256x256 chunk of a paint layer. The four
// modes differ only in the blend state of their pipelines; all of them get the stamp's colour
// premultiplied by its coverage.

struct SpriteInfo { xy: u32, wh: u32, pivot: u32, page: u32 };
@group(1) @binding(0) var<storage, read> sprites: array<SpriteInfo>;
@group(1) @binding(1) var atlas: texture_2d_array<f32>;

const FLIP_X: u32 = 1u;
const FLIP_Y: u32 = 2u;

struct VsIn {
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2i,   // top-left in the chunk's pixels
    @location(1) sf: vec2u,    // sprite id, flips
    @location(2) color: vec4f, // rgb multiplies the sprite, a scales its coverage
};

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) rect: vec4u,
    @location(2) @interpolate(flat) page: u32,
    @location(3) @interpolate(flat) color: vec4f,
};

@vertex
fn vs(in: VsIn) -> VsOut {
    let info = sprites[in.sf.x];
    let size = vec2f(f32(info.wh & 0xffffu), f32(info.wh >> 16u));
    let corner = vec2f(f32(in.vi & 1u), f32(in.vi >> 1u));
    var uv = corner * size;
    if ((in.sf.y & FLIP_X) != 0u) { uv.x = size.x - uv.x; }
    if ((in.sf.y & FLIP_Y) != 0u) { uv.y = size.y - uv.y; }
    let p = vec2f(in.pos) + corner * size;
    var out: VsOut;
    out.pos = vec4f(p.x / 128.0 - 1.0, 1.0 - p.y / 128.0, 0.0, 1.0);
    out.uv = uv;
    out.rect = vec4u(info.xy & 0xffffu, info.xy >> 16u, info.wh & 0xffffu, info.wh >> 16u);
    out.page = info.page & 0xffffu;
    out.color = in.color;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4f {
    let t = clamp(vec2i(floor(in.uv)), vec2i(0), vec2i(in.rect.zw) - 1);
    let texel = textureLoad(atlas, vec2i(in.rect.xy) + t, i32(in.page), 0);
    let a = texel.a * in.color.a;
    return vec4f(texel.rgb * in.color.rgb * in.color.a, a);
}
