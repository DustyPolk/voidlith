// Built-in HDR Feedback pass: blends camera-aligned Frame History
// into the current HDR `lit` image before Stage::BeforeQuantize and palette quantization,
// using nearest whole-pixel `textureLoad` to preserve crisp pixel art (Rules R2, R3).

struct FeedbackUniform {
    params0: vec4f, // x: decay (0..=0.98), y: zoom (0.8..=1.2), z: threshold (>= 0), w: blend (0 Max, 1 Mix, 2 Add)
    params1: vec4f, // xy: normalized center (0..=1), zw: per-frame pixel offset
    params2: vec4f, // xy: whole-pixel camera delta, z: world_locked (1 or 0), w: history valid (1 or 0)
    tint: vec4f,    // rgb: linear tint multiplier, w: unused
};

@group(1) @binding(0) var<uniform> u: FeedbackUniform;
@group(1) @binding(1) var lit_t: texture_2d<f32>;
@group(1) @binding(2) var history_t: texture_2d<f32>;

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let dims = vec2i(textureDimensions(lit_t));
    let p = clamp(vec2i(floor(pos.xy)), vec2i(0), dims - 1);
    let cur = textureLoad(lit_t, p, 0);

    let decay = u.params0.x;
    let valid = u.params2.w;
    if (valid < 0.5 || decay <= 0.0) {
        return cur;
    }

    let zoom = u.params0.y;
    let threshold = u.params0.z;
    let blend = u.params0.w;
    let center = vec2f(g.guard) + u.params1.xy * g.virt;
    let offset = u.params1.zw;
    let shift = u.params2.xy;
    let world_locked = u.params2.z;

    var src = center + (vec2f(p) + 0.5 - center) / zoom - offset;
    if (world_locked > 0.5) {
        src += shift;
    }
    let q = vec2i(round(src - 0.5));
    if (q.x < 0 || q.y < 0 || q.x >= dims.x || q.y >= dims.y) {
        return cur;
    }

    let prev = textureLoad(history_t, q, 0).rgb;
    if (threshold > 0.0) {
        let lum = dot(prev, vec3f(0.2126, 0.7152, 0.0722));
        if (lum < threshold) {
            return cur;
        }
    }

    let tinted = prev * u.tint.rgb;
    let carried = tinted * decay;
    var out_rgb: vec3f;
    if (blend < 0.5) {
        out_rgb = max(cur.rgb, carried);
    } else if (blend < 1.5) {
        out_rgb = mix(cur.rgb, tinted, decay);
    } else {
        out_rgb = cur.rgb + carried;
    }
    return vec4f(out_rgb, cur.a);
}
