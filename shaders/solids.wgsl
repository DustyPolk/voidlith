// Moving Solids (SPEC 15.3): one instanced quad each, at a whole-pixel place of the internal
// image, drawn where the solid has a pixel. A box fills its rectangle in one colour. A pixel
// shape keeps a bit mask of its rectangle and one colour per set bit; `rank` says how many
// bits are set before each mask word, so a pixel's colour is one read away.

struct Inst {
    rect: vec4i,   // top-left in internal pixels, then size
    shape: vec4u,  // first mask word, words a row, first texel, 1 for a pixel shape
    color: vec4f,  // a box's linear colour; w is the depth
};
@group(1) @binding(0) var<uniform> insts: array<Inst, 64>;
@group(1) @binding(1) var<storage, read> masks: array<vec2u>;
@group(1) @binding(2) var<storage, read> rank: array<u32>;
@group(1) @binding(3) var<storage, read> texels: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) id: u32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) id: u32) -> VsOut {
    let inst = insts[id];
    let corner = vec2f(f32(vi & 1u), f32(vi >> 1u));
    let lo = vec2f(inst.rect.xy);
    let p = clamp(lo + corner * vec2f(inst.rect.zw), vec2f(0.0), g.internal);
    var out: VsOut;
    out.pos = vec4f(p.x / g.internal.x * 2.0 - 1.0, 1.0 - p.y / g.internal.y * 2.0, inst.color.w, 1.0);
    out.id = id;
    return out;
}

struct GBuffer {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @location(2) material: vec4f,
};

fn srgb_to_linear(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

@fragment
fn fs(in: VsOut) -> GBuffer {
    let inst = insts[in.id];
    let at = vec2i(floor(in.pos.xy)) - inst.rect.xy;
    var colour = inst.color.rgb;
    if (inst.shape.w != 0u) {
        let x = u32(at.x);
        let word = inst.shape.x + u32(at.y) * inst.shape.y + (x >> 6u);
        let k = x & 63u;
        let m = masks[word];
        var below: u32;
        var bit: u32;
        if (k < 32u) {
            bit = (m.x >> k) & 1u;
            below = countOneBits(m.x & ((1u << k) - 1u));
        } else {
            let j = k - 32u;
            bit = (m.y >> j) & 1u;
            below = countOneBits(m.x) + countOneBits(m.y & ((1u << j) - 1u));
        }
        if (bit == 0u) { discard; }
        colour = srgb_to_linear(unpack4x8unorm(texels[inst.shape.z + rank[word] + below]).rgb);
    }
    var out: GBuffer;
    out.albedo = vec4f(colour, 1.0);
    out.normal = vec4f(0.5, 0.5, 0.0, 0.0);
    // No glow; occluder 1; lit; covered.
    out.material = vec4f(0.0, 1.0, 1.0, 1.0);
    return out;
}
