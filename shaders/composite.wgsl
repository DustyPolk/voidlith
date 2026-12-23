// Combines the scene buffers into the lit HDR image: albedo x light + emissive.
// Pixels nothing was drawn on get the sky gradient.

// For ramp-aware lighting (SPEC.md section 9.13). `home[i]` says where colour i's ramp starts
// in `items`, how long it is, and where the colour sits in it. A ramp runs from dark to light.
struct Ramps {
    count: vec4u,
    lab: array<vec4f, 256>,   // OKLab coordinates of each palette colour
    home: array<vec4u, 256>,  // x = start, y = length (0 = the colour is in no ramp), z = position
    items: array<vec4u, 128>, // palette indices, four to an entry
};
@group(1) @binding(0) var albedo_t: texture_2d<f32>;
@group(1) @binding(1) var material_t: texture_2d<f32>;
@group(1) @binding(2) var light_t: texture_2d<f32>;
@group(1) @binding(3) var<storage, read> ramps: array<Ramps, 8>;
// Wet ground (SPEC.md section 15.5): b of the normal buffer marks ground, solid terrain and
// solid tiles; the sky line says where the sky ends over each column, in world y.
@group(1) @binding(4) var normal_t: texture_2d<f32>;
@group(1) @binding(5) var sky_t: texture_2d<f32>;
@group(1) @binding(8) var sdf_t: texture_2d<f32>;

fn ramp_item(pid: u32, i: u32) -> vec3f {
    return ramps[pid].lab[ramps[pid].items[i / 4u][i % 4u]].xyz;
}

// A colour scaled to another lightness. Darkening a colour scales all three OKLab coordinates alike.
fn at_lightness(lab: vec3f, lightness: f32) -> vec3f {
    return lab * (lightness / max(lab.x, 0.0001));
}

// How far a pixel artist's ramp pulls a colour away from plain darkening or brightening.
// `albedo` is the surface colour and `lit` what plain lighting made of it, both in OKLab.
// The answer has no lightness in it: only the hue and the saturation move.
fn ramp_shift(pid: u32, albedo: vec3f, lit: vec3f) -> vec3f {
    let n = ramps[pid].count.x;
    if (n == 0u) { return vec3f(0.0); }
    var nearest = 0u;
    var best = 1e9;
    for (var i = 0u; i < n; i++) {
        let d = albedo - ramps[pid].lab[i].xyz;
        let dd = dot(d, d);
        if (dd < best) { best = dd; nearest = i; }
    }
    let home = ramps[pid].home[nearest];
    let own = ramps[pid].lab[nearest].xyz;
    if (home.y < 2u || own.x < 0.0001) { return vec3f(0.0); }

    // Where the ramp is at the lit lightness. Past either end, the end colour is scaled on.
    let want = lit.x;
    var on_ramp = at_lightness(ramp_item(pid, home.x), want);
    let top = ramp_item(pid, home.x + home.y - 1u);
    if (want >= top.x) {
        on_ramp = at_lightness(top, want);
    } else {
        for (var k = 0u; k + 1u < home.y; k++) {
            let lo = ramp_item(pid, home.x + k);
            let hi = ramp_item(pid, home.x + k + 1u);
            if (want >= lo.x && want < hi.x) {
                on_ramp = mix(lo, hi, (want - lo.x) / max(hi.x - lo.x, 0.00001));
                break;
            }
        }
    }
    return on_ramp - at_lightness(own, want);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = vec2i(pos.xy);
    let m = textureLoad(material_t, p, 0);
    if (m.a < 0.5) {
        let t = clamp((pos.y - g.guard) / g.virt.y, 0.0, 1.0);
        return vec4f(mix(g.sky_top.rgb, g.sky_bottom.rgb, t), 1.0);
    }
    let a = textureLoad(albedo_t, p, 0).rgb;
    var light = vec3f(1.0);
    var spec_lift = 0.0;
    if (g.params.x > 0.5) {
        let l4 = textureLoad(light_t, p, 0);
        light = l4.rgb;
        spec_lift = clamp(1.0 - l4.a, 0.0, 1.0) * m.b;
    }
    let eff_a = mix(a, max(a, vec3f(0.85)), spec_lift);
    var lit = eff_a * mix(vec3f(1.0), light, m.b);
    if (g.ao.x > 0.0 && m.g < 0.5 && m.b > 0.0) {
        // SDF Cavity AO: darken non-occluder lit surfaces near solid occluders with optional directional bias.
        let dims = vec2i(textureDimensions(sdf_t));
        let q = clamp(p + vec2i(round(g.ao.zw)), vec2i(0), dims - vec2i(1));
        let d = textureLoad(sdf_t, q, 0).r;
        let factor = smoothstep(0.0, max(g.ao.y, 1.0), max(d, 0.0));
        lit *= mix(1.0 - clamp(g.ao.x, 0.0, 1.0), 1.0, factor);
    }
    if (g.params3.z > 0.0 && g.params.x > 0.5 && m.b > 0.0) {
        // Ramp-aware lighting: light moves the colour along its palette ramp, so shadows and
        // highlights change hue the way they are painted, not only in brightness.
        let pid = resolve_palette_region(p, pos.xy).pid;
        if (ramps[pid].count.x > 0u) {
            let plain = oklab(lit);
            lit = max(oklab_to_linear(plain + ramp_shift(pid, oklab(a), plain) * (g.params3.z * m.b)), vec3f(0.0));
        }
    }
    if (g.wet.x > 0.0) {
        // Ground within the soak depth below the sky line is wet skin: darker.
        let ground = textureLoad(normal_t, p, 0).b > 0.5;
        let wy = f32(p.y) + g.origin.y;
        let sky = textureLoad(sky_t, vec2i(p.x, 0), 0).r;
        if (ground && wy >= sky && wy < sky + g.wet.y) {
            lit *= 1.0 - g.wet.z * g.wet.x;
        }
    }
    return vec4f(lit + a * m.r * g.params.y, 1.0);
}
