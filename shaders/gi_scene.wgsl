// Global illumination, step 1 of 3 (SPEC.md section 9.5): what every pixel sends out.
// rgb = the light a pixel emits plus the light it reflects; a = 1 where a ray stops.
// Rays stop at occluders and at anything that glows; everything else is empty space.

struct Gi {
    shift: vec2f,   // add to a pixel to find the same world pixel in last frame's result
    strength: f32,  // how strongly glowing pixels light the scene
    bounce: f32,    // share of the received light a surface sends on
    history: f32,   // 1 when `last_t` holds last frame's result
    pad0: f32,
    size: vec2f,    // size of the cascade textures
    anchor: vec2f,  // see gi_cascade.wgsl
    pad1: vec2f,
};
struct FluidGi {
    warm: vec4f,
    hot: vec4f,
    params: vec4f,  // x enabled, y scale, z gi_emit, w smoke_occlude
    params2: vec4f, // x opacity, y glow
};
@group(1) @binding(0) var<uniform> gi: Gi;
@group(1) @binding(1) var albedo_t: texture_2d<f32>;
@group(1) @binding(2) var material_t: texture_2d<f32>;
@group(1) @binding(3) var light_t: texture_2d<f32>;
@group(1) @binding(4) var last_t: texture_2d<f32>;
@group(1) @binding(5) var<uniform> fgi: FluidGi;
@group(1) @binding(6) var fluid_dye_t: texture_2d<f32>;
@group(1) @binding(7) var fluid_samp: sampler;

struct LiquidTable {
    skipped: array<vec4f, 224>,
    light_absorb: array<vec4f, 64>,
};
struct LiquidTerrain { origin_size: vec4f, mid: vec4f, tail: vec4f };
@group(2) @binding(0) var liquid_mat: texture_2d<u32>;
@group(2) @binding(1) var<uniform> liquid_tab: LiquidTable;
@group(2) @binding(2) var<uniform> liquid_t: LiquidTerrain;

struct Out {
    @location(0) scene: vec4f,
    @location(1) depth_and_open: vec4f,
};

fn optical_depth_at(pos: vec2f) -> vec3f {
    let q = floor(pos + g.origin - liquid_t.origin_size.xy);
    if (any(q < vec2f(0.0)) || any(q >= liquid_t.origin_size.zw)) { return vec3f(0.0); }
    let k = liquid_tab.light_absorb[min(textureLoad(liquid_mat, vec2i(q), 0).r, 63u)].xyz;
    return -log(vec3f(1.0) - k);
}

fn scene(pos: vec4f) -> vec4f {
    let p = vec2i(pos.xy);
    let m = textureLoad(material_t, p, 0);
    let blocks = m.g > 0.5;
    var out = vec3f(0.0);
    var stops = false;
    if (m.a >= 0.5 && (m.r >= 0.002 || blocks)) {
        let albedo = textureLoad(albedo_t, p, 0).rgb;
        out = albedo * (m.r * g.params.y * gi.strength);
        if (blocks && gi.bounce > 0.0) {
            // A surface passes on the direct light of this frame and the bounced light of the
            // last one. Ambient light is left out: it stands in for bounces already.
            var got = max(textureLoad(light_t, p, 0).rgb - ambient_at(f32(p.y) + 0.5), vec3f(0.0));
            let q = p + vec2i(gi.shift);
            if (gi.history > 0.5 && q.x >= 0 && q.y >= 0 && q.x < i32(g.internal.x) && q.y < i32(g.internal.y)) {
                got += textureLoad(last_t, q, 0).rgb;
            }
            out += albedo * got * (gi.bounce * m.b);
        }
        stops = true;
    }
    if (fgi.params.x > 0.5) {
        let fuv = pos.xy / fgi.params.y / vec2f(textureDimensions(fluid_dye_t));
        let fd = textureSampleLevel(fluid_dye_t, fluid_samp, fuv, 0.0);
        let density = max(fd.x, 0.0);
        let heat = clamp(fd.y, 0.0, 1.0);
        let alpha = clamp(density * fgi.params2.x, 0.0, 1.0);
        if (heat > 0.05 && fgi.params.z > 0.0 && alpha >= 0.004) {
            let fire = mix(fgi.warm.rgb, fgi.hot.rgb, clamp(heat * 2.0 - 1.0, 0.0, 1.0)) * (1.0 + fgi.params2.y * heat);
            let weight = smoothstep(0.05, 0.5, heat) * alpha;
            let emit = fire * (weight * fgi.params.z * gi.strength);
            if (max(emit.r, max(emit.g, emit.b)) > 0.002) {
                out += emit;
                stops = true;
            }
        }
        if (fgi.params.w > 0.0 && density >= fgi.params.w) {
            stops = true;
        }
    }
    if (!stops) { return vec4f(0.0); }
    return vec4f(out, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return scene(pos);
}

@fragment
fn fs_with_liquid(@builtin(position) pos: vec4f) -> Out {
    let sent = scene(pos);
    if (sent.a > 0.5) { return Out(sent, vec4f(0.0)); }
    return Out(sent, vec4f(optical_depth_at(pos.xy), 1.0));
}
