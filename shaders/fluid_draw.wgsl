// Draws the fluid's dye over the lit image (SPEC.md section 12), blended
// by its opacity, before the palette pass: the colour comes from the dye's density (thin to
// thick) and its temperature (warm to hot), and the hot end glows so that bloom takes it.

struct LookU {
    thin: vec4f,
    thick: vec4f,
    warm: vec4f,
    hot: vec4f,
    params: vec4f, // x opacity, y glow, z internal pixels a cell, w 1 if cold dye is lit
};
@group(1) @binding(0) var<uniform> look: LookU;
@group(1) @binding(1) var dye_t: texture_2d<f32>;
@group(1) @binding(2) var samp: sampler;
@group(1) @binding(3) var light_t: texture_2d<f32>;

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let uv = pos.xy / look.params.z / vec2f(textureDimensions(dye_t));
    let d = textureSampleLevel(dye_t, samp, uv, 0.0);
    let density = max(d.x, 0.0);
    let heat = clamp(d.y, 0.0, 1.0);
    let alpha = clamp(density * look.params.x, 0.0, 1.0);
    if (alpha < 0.004) { discard; }
    var light = vec3f(1.0);
    if (g.params.x > 0.5 && look.params.w > 0.5) {
        light = textureLoad(light_t, vec2i(pos.xy), 0).rgb;
    }
    let cold = mix(look.thin.rgb, look.thick.rgb, clamp(density, 0.0, 1.0)) * light;
    let fire = mix(look.warm.rgb, look.hot.rgb, clamp(heat * 2.0 - 1.0, 0.0, 1.0)) * (1.0 + look.params.y * heat);
    let rgb = mix(cold, fire, smoothstep(0.05, 0.5, heat));
    return vec4f(rgb, alpha);
}
