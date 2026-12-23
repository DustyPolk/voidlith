// Pixel bloom at low resolution: bright and emissive pixels are blurred and added
// back before the quantizer, so glows come out as dithered palette colours.

@group(1) @binding(0) var src: texture_2d<f32>;
@group(1) @binding(1) var material_t: texture_2d<f32>;

fn tap_weight(i: i32) -> f32 {
    return exp(-f32(i * i) / 14.0);
}

// Horizontal blur of the glowing part of the lit image.
@fragment
fn fs_h(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = vec2i(pos.xy);
    let dims = vec2i(textureDimensions(src));
    var acc = vec3f(0.0);
    var total = 0.0;
    for (var i = -6; i <= 6; i++) {
        let q = vec2i(clamp(p.x + i, 0, dims.x - 1), p.y);
        let c = textureLoad(src, q, 0).rgb;
        let m = textureLoad(material_t, q, 0);
        let peak = max(c.r, max(c.g, c.b));
        let glow = c * (m.r * m.a + smoothstep(g.params3.x, g.params3.x + 0.6, peak));
        let w = tap_weight(i);
        acc += glow * w;
        total += w;
    }
    return vec4f(acc / total, 1.0);
}

// Vertical blur of the result.
@fragment
fn fs_v(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = vec2i(pos.xy);
    let dims = vec2i(textureDimensions(src));
    var acc = vec3f(0.0);
    var total = 0.0;
    for (var i = -6; i <= 6; i++) {
        let q = vec2i(p.x, clamp(p.y + i, 0, dims.y - 1));
        let w = tap_weight(i);
        acc += textureLoad(src, q, 0).rgb * w;
        total += w;
    }
    return vec4f(acc / total, 1.0);
}

// Vertical blur scaled by `g.params3.y` (`Settings::bloom`) for additive blending directly onto
// `lit[0]` when Pass 10 (`distort`) is bypassed.
@fragment
fn fs_v_add(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = vec2i(pos.xy);
    let dims = vec2i(textureDimensions(src));
    var acc = vec3f(0.0);
    var total = 0.0;
    for (var i = -6; i <= 6; i++) {
        let q = vec2i(p.x, clamp(p.y + i, 0, dims.y - 1));
        let w = tap_weight(i);
        acc += textureLoad(src, q, 0).rgb * w;
        total += w;
    }
    return vec4f((acc / total) * g.params3.y, 1.0);
}
