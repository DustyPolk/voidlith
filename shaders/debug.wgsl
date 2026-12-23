struct SpriteInfo { xy: u32, wh: u32, pivot: u32, page: u32 };
struct Screen { size: vec2f, pad: vec2f };

@group(0) @binding(0) var<uniform> screen: Screen;
@group(0) @binding(1) var<storage, read> sprites: array<SpriteInfo>;
@group(0) @binding(2) var atlas: texture_2d_array<f32>;

struct Inst {
    @location(0) pos: vec2i,
    @location(1) size: vec2u,
    @location(2) color: vec4f,
    @location(3) sprite: u32,
};
struct VsOut {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) origin: vec2i,
    @location(1) @interpolate(flat) color: vec3f,
    @location(2) @interpolate(flat) sprite: u32,
};

fn srgb_to_linear(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VsOut {
    let corners = array<vec2f, 6>(vec2f(0, 0), vec2f(1, 0), vec2f(0, 1), vec2f(0, 1), vec2f(1, 0), vec2f(1, 1));
    let id = inst.sprite & SPRITE_ID_MASK;
    var size = vec2f(inst.size);
    if (id != 0u) {
        let info = sprites[id - 1u];
        size = vec2f(f32(info.wh & 0xffffu), f32(info.wh >> 16u)) * f32(inst.sprite >> SPRITE_SCALE_SHIFT);
    }
    let px = vec2f(inst.pos) + corners[vi] * size;
    var out: VsOut;
    out.clip = vec4f(px.x / screen.size.x * 2.0 - 1.0, 1.0 - px.y / screen.size.y * 2.0, 0.0, 1.0);
    out.origin = inst.pos;
    out.color = srgb_to_linear(inst.color.rgb);
    out.sprite = inst.sprite;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4f {
    let id = in.sprite & SPRITE_ID_MASK;
    if (id == 0u) { return vec4f(in.color, 1.0); }
    let info = sprites[id - 1u];
    let scale = i32(in.sprite >> SPRITE_SCALE_SHIFT);
    let local = (vec2i(floor(in.clip.xy)) - in.origin) / scale;
    let texel = vec2i(i32(info.xy & 0xffffu), i32(info.xy >> 16u)) + local;
    let t = textureLoad(atlas, texel, i32(info.page & 0xffffu), 0);
    if (t.a < 0.5) { discard; }
    let rgb = t.rgb / max(t.a, 1e-5);
    return vec4f(in.color * rgb, 1.0);
}
