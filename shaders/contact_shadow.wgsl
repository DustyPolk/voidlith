// Depth-tested, sky-clipped Contact Shadow pass.
// Draws instanced elliptical quads onto `lit[0]` (`LoadOp::Load`) with multiplicative
// darkening (`dst.rgb * (1 - alpha)`), clipping strictly to drawn scene geometry
// (`depth < 1.0`) and obeying layer depth ordering.

struct ContactShadow {
    pos_rad: vec4f, // xy world center, zw radius (rx, ry)
    params: vec4f,  // x strength (0..1), y softness (0..1), z layer_depth, w unused
};

@group(1) @binding(0) var depth_t: texture_depth_2d;
@group(1) @binding(1) var<storage, read> shadows: array<ContactShadow>;

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) idx: u32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let s = shadows[ii];
    let corner = vec2f(f32(vi & 1u), f32(vi >> 1u));
    let center = s.pos_rad.xy - g.origin;
    let rad = s.pos_rad.zw;
    let lo = floor(center - rad) - 1.0;
    let hi = ceil(center + rad) + 1.0;
    let p = mix(lo, hi, corner);

    var out: VsOut;
    out.pos = vec4f(p.x / g.internal.x * 2.0 - 1.0, 1.0 - p.y / g.internal.y * 2.0, 0.0, 1.0);
    out.idx = ii;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4f {
    let s = shadows[in.idx];
    let dims = vec2i(textureDimensions(depth_t));
    let p = clamp(vec2i(floor(in.pos.xy)), vec2i(0), dims - 1);
    let scene_depth = textureLoad(depth_t, p, 0);

    // Clip strictly to drawn scene geometry (never darken empty sky) and obey layer occlusion.
    if (scene_depth >= 1.0 - 1e-5 || scene_depth < s.params.z - 1e-5) {
        discard;
    }

    let center = s.pos_rad.xy - g.origin;
    let rad = max(s.pos_rad.zw, vec2f(0.5));
    let dist = length((in.pos.xy - center) / rad);
    if (dist >= 1.0) {
        discard;
    }

    var falloff = 1.0;
    let soft = clamp(s.params.y, 0.0, 1.0);
    if (soft > 1e-4) {
        falloff = 1.0 - smoothstep(1.0 - soft, 1.0, dist);
    }
    let alpha = clamp(s.params.x * falloff, 0.0, 1.0);
    if (alpha <= 0.0) {
        discard;
    }
    return vec4f(0.0, 0.0, 0.0, alpha);
}
