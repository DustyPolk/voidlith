// Global illumination, step 3 of 3 (SPEC.md section 9.5): from the lowest cascade to light
// per pixel. Writes the bounced light on its own (kept for next frame's bounce and for the
// buffer inspector) and adds it to the light buffer.

struct Gi {
    shift: vec2f,
    strength: f32,
    bounce: f32,
    history: f32,
    pad0: f32,
    size: vec2f,    // size of the cascade textures
    anchor: vec2f,  // see gi_cascade.wgsl
    pad1: vec2f,
};
@group(1) @binding(0) var<uniform> gi: Gi;
@group(1) @binding(1) var cascade_t: texture_2d<f32>;  // level 0
@group(1) @binding(2) var scene_t: texture_2d<f32>;
@group(1) @binding(3) var dist_t: texture_2d<f32>;
@group(1) @binding(4) var seeds_t: texture_2d<f32>;    // ba = nearest pixel where rays do not stop
@group(1) @binding(5) var normal_t: texture_2d<f32>;
@group(1) @binding(6) var material_t: texture_2d<f32>;

struct Out {
    @location(0) bounced: vec4f,
    @location(1) light: vec4f, // blended: added to what the light pass wrote
};

const TAU: f32 = 6.2831853;

fn blocked(p: vec2f) -> bool {
    if (p.x < 0.0 || p.y < 0.0 || p.x >= g.internal.x || p.y >= g.internal.y) { return true; }
    return textureLoad(dist_t, vec2i(p), 0).r < 0.0;
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> Out {
    let p = vec2i(pos.xy);
    var out: Out;
    out.bounced = vec4f(0.0, 0.0, 0.0, 1.0);
    out.light = vec4f(0.0);

    // A pixel where rays stop takes the light of its nearest open pixel and fades with
    // depth, the same way direct light reaches into solids.
    var c = floor(pos.xy) + 0.5;
    var reach = 1.0;
    if (textureLoad(scene_t, p, 0).a > 0.5) {
        let seed = textureLoad(seeds_t, p, 0).ba;
        if (seed.x < 0.0) { return out; }
        reach = clamp(1.0 - (distance(seed, floor(pos.xy)) - 1.0) / max(g.params.w, 1.0), 0.0, 1.0);
        if (reach <= 0.0) { return out; }
        c = seed + 0.5;
        // Step a little further out from the surface. Open pixels tucked into the corners of
        // a ragged edge see less than their neighbours, and copying them inwards draws stripes.
        let away = c - (floor(pos.xy) + 0.5);
        let out_c = c + away / max(length(away), 0.001) * 1.5;
        if (!blocked(out_c) && !blocked(mix(c, out_c, 0.5))) { c = out_c; }
    }

    let n = textureLoad(normal_t, p, 0).rg * 2.0 - 1.0;
    let count = vec2i(gi.size) / 2;
    let u = (c + gi.anchor) / 2.0 - 0.5;
    let base = vec2i(floor(u));
    let f = fract(u);
    var sum = vec3f(0.0);
    var weight = 0.0;
    for (var j = 0; j < 4; j++) {
        let o = vec2i(j & 1, j >> 1);
        let q = base + o;
        if (q.x < 0 || q.y < 0 || q.x >= count.x || q.y >= count.y) { continue; }
        // A probe counts only if nothing stands between it and this pixel. The probe's own
        // point is not tested: it may sit right on a surface.
        let q_origin = (vec2f(q) + 0.5) * 2.0 - gi.anchor;
        if (blocked(mix(c, q_origin, 0.33)) || blocked(mix(c, q_origin, 0.66)) || blocked(mix(c, q_origin, 0.95))) { continue; }
        var light = vec3f(0.0);
        for (var k = 0; k < 4; k++) {
            let ang = (f32(k) + 0.5) * TAU / 4.0;
            // Light from the side a surface faces counts for more, as in the light pass.
            let facing = clamp(1.0 + 0.9 * dot(n, vec2f(cos(ang), sin(ang))), 0.15, 1.9);
            light += textureLoad(cascade_t, q * 2 + vec2i(k & 1, k >> 1), 0).rgb * facing;
        }
        let w = select(1.0 - f.x, f.x, o.x == 1) * select(1.0 - f.y, f.y, o.y == 1);
        sum += light * (0.25 * w);
        weight += w;
    }
    if (weight <= 0.0) { return out; }
    let bounced = clamp(sum / weight * reach, vec3f(0.0), vec3f(64.0));
    out.bounced = vec4f(bounced, 1.0);
    let m = textureLoad(material_t, p, 0);
    if (m.a > 0.5 && m.b > 0.01) { out.light = vec4f(bounced, 0.0); }
    return out;
}
