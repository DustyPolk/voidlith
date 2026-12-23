// Draws every particle as one pixel into the scene buffers, so particles are lit,
// glow, and get quantized like everything else. Particles in the streak slice are drawn a
// second time as a line back along their velocity (`vs_line`).

struct Particle {
    pos: vec2f,
    vel: vec2f,
    color: u32,
    life: f32,
    kind: u32,
    age: f32,
};
struct Kind {
    gravity: f32,
    drag: f32,
    bounce: f32,
    friction: f32,
    emissive: f32,
    fade: f32,
    collide: f32,
    layer: f32,
    wind: f32,       // how much the wind carries it, 0 to 1
    streak: f32,     // length of the line drawn back along the velocity
    hit_life: f32,   // life left at most, once it touches a solid; 0 no change
    fluid: f32,
    flutter: f32,
    additive: f32,   // > 0.5: rendered additively in Pass 9 instead of opaque Pass 4
    ramp_count: f32, // 0 = no ramp; 2..=4 = stops in kind_ramps
    pad2: f32,
};
struct KindRamp {
    colors: array<vec4f, 4>, // rgb = linear RGB, a = emissive
    ts: vec4f,               // sorted normalized lifetime positions in [0, 1]
};
@group(1) @binding(0) var<storage, read> parts: array<Particle>;
@group(1) @binding(1) var<uniform> kinds: array<Kind, 64>;
// One word for each pixel of the internal image: the key of the particle to draw there, or 0
// (`offer` in particle_sim.wgsl).
@group(1) @binding(2) var<storage, read_write> keys: array<atomic<u32>>;
@group(1) @binding(3) var<uniform> kind_ramps: array<KindRamp, 64>;

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) color: vec3f,
    @location(1) @interpolate(flat) emissive: f32,
    @location(2) @interpolate(flat) fade: f32,
};

fn srgb_to_linear(c: vec3f) -> vec3f {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3f(2.4));
    return select(hi, lo, c <= vec3f(0.04045));
}

fn layer_depth(layer: f32) -> f32 {
    return 1.0 - ((layer + 0.5) / 256.0) * 0.999 - 0.0005;
}

fn point_color(p: Particle) -> vec3f {
    let c = vec3f(f32(p.color & 0xffu), f32((p.color >> 8u) & 0xffu), f32((p.color >> 16u) & 0xffu)) / 255.0;
    return srgb_to_linear(c);
}

// Evaluates a particle's linear RGB (.rgb) and emissive strength (.a).
// When the kind carries a Particle Ramp (ramp_count >= 2) and the particle is neither
// assembling (REVERSED, 0x100) nor waiting to detach (age < 0), linearly interpolates
// colour and emissive across its stops and multiplies `point_color(p)` by the ramp RGB.
fn eval_particle(p: Particle, k: Kind) -> vec4f {
    let base = point_color(p);
    if (k.ramp_count < 2.0 || (p.kind & 0x100u) != 0u || p.age < 0.0) {
        return vec4f(base, k.emissive);
    }
    let kid = p.kind & 63u;
    let n = min(u32(k.ramp_count + 0.5), 4u);
    let r = kind_ramps[kid];
    let t = clamp(p.age / max(p.age + p.life, 0.0001), 0.0, 1.0);
    var stop = r.colors[0];
    if (t <= r.ts[0]) {
        stop = r.colors[0];
    } else if (t >= r.ts[n - 1u]) {
        stop = r.colors[n - 1u];
    } else {
        for (var i = 0u; i + 1u < n; i++) {
            let t1 = r.ts[i + 1u];
            if (t <= t1) {
                let t0 = r.ts[i];
                let frac = clamp((t - t0) / max(t1 - t0, 0.00001), 0.0, 1.0);
                stop = mix(r.colors[i], r.colors[i + 1u], frac);
                break;
            }
        }
    }
    return vec4f(base * stop.rgb, stop.a);
}

// Pieces that are assembling end their life whole, so they do not dither away.
fn point_fade(p: Particle, k: Kind) -> f32 {
    return select(1.0, p.life / k.fade, k.fade > 0.0 && (p.kind & 0x100u) == 0u);
}

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VsOut {
    let p = parts[vi];
    var out: VsOut;
    if (p.life <= 0.0) {
        out.pos = vec4f(2.0, 2.0, 2.0, 1.0); // outside the clip volume
        return out;
    }
    let k = kinds[p.kind & 63u];
    if (k.additive > 0.5) {
        out.pos = vec4f(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let ip = floor(p.pos - g.origin) + 0.5;
    let ce = eval_particle(p, k);
    out.pos = vec4f(ip.x / g.internal.x * 2.0 - 1.0, 1.0 - ip.y / g.internal.y * 2.0, layer_depth(k.layer), 1.0);
    out.color = ce.rgb;
    out.emissive = ce.a;
    out.fade = point_fade(p, k);
    return out;
}

// A streak: a line list, two vertices a particle, from the end of the streak to the
// particle's own pixel. Both ends are rounded to pixel centres (rule R3); the line leaves
// out its last pixel, which the point draw covers. The draw starts at the first vertex of
// the streak slice, so the vertex index halved is the particle's slot.
@vertex
fn vs_line(@builtin(vertex_index) vi: u32) -> VsOut {
    let p = parts[vi / 2u];
    let k = kinds[p.kind & 63u];
    var out: VsOut;
    let speed = length(p.vel);
    if (p.life <= 0.0 || k.additive > 0.5 || k.streak <= 0.0 || speed < 0.0001) {
        out.pos = vec4f(2.0, 2.0, 2.0, 1.0); // outside the clip volume
        return out;
    }
    let head = floor(p.pos - g.origin) + 0.5;
    let tail = floor(p.pos - p.vel / speed * k.streak - g.origin) + 0.5;
    let ip = select(head, tail, (vi & 1u) == 0u);
    let ce = eval_particle(p, k);
    out.pos = vec4f(ip.x / g.internal.x * 2.0 - 1.0, 1.0 - ip.y / g.internal.y * 2.0, layer_depth(k.layer), 1.0);
    out.color = ce.rgb;
    out.emissive = ce.a;
    out.fade = select(1.0, p.life / k.fade, k.fade > 0.0);
    return out;
}

@vertex
fn vs_additive(@builtin(vertex_index) vi: u32) -> VsOut {
    let p = parts[vi];
    var out: VsOut;
    if (p.life <= 0.0) {
        out.pos = vec4f(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let k = kinds[p.kind & 63u];
    if (k.additive <= 0.5) {
        out.pos = vec4f(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let ip = floor(p.pos - g.origin) + 0.5;
    let ce = eval_particle(p, k);
    out.pos = vec4f(ip.x / g.internal.x * 2.0 - 1.0, 1.0 - ip.y / g.internal.y * 2.0, layer_depth(k.layer), 1.0);
    out.color = ce.rgb;
    out.emissive = ce.a;
    out.fade = point_fade(p, k);
    return out;
}

@vertex
fn vs_line_additive(@builtin(vertex_index) vi: u32) -> VsOut {
    let p = parts[vi / 2u];
    let k = kinds[p.kind & 63u];
    var out: VsOut;
    let speed = length(p.vel);
    if (p.life <= 0.0 || k.additive <= 0.5 || k.streak <= 0.0 || speed < 0.0001) {
        out.pos = vec4f(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let head = floor(p.pos - g.origin) + 0.5;
    let tail = floor(p.pos - p.vel / speed * k.streak - g.origin) + 0.5;
    let ip = select(head, tail, (vi & 1u) == 0u);
    let ce = eval_particle(p, k);
    out.pos = vec4f(ip.x / g.internal.x * 2.0 - 1.0, 1.0 - ip.y / g.internal.y * 2.0, layer_depth(k.layer), 1.0);
    out.color = ce.rgb;
    out.emissive = ce.a;
    out.fade = point_fade(p, k);
    return out;
}

struct GBuffer {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @location(2) material: vec4f,
};

@fragment
fn fs(in: VsOut) -> GBuffer {
    if (in.fade < bayer4(world_px(in.pos.xy))) { discard; }
    var out: GBuffer;
    out.albedo = vec4f(in.color, 1.0);
    out.normal = vec4f(0.5, 0.5, 0.0, 0.0);
    out.material = vec4f(in.emissive, 0.0, 1.0, 1.0);
    return out;
}

@fragment
fn fs_additive(in: VsOut) -> @location(0) vec4f {
    if (in.fade < bayer4(world_px(in.pos.xy))) { discard; }
    return vec4f(in.color * (1.0 + in.emissive), 1.0);
}

struct Resolved {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @location(2) material: vec4f,
    @builtin(frag_depth) depth: f32,
};

// One triangle over the image: each pixel draws the particle whose key it kept, at that
// particle's depth, and hands the key back as 0 for the next frame.
@fragment
fn fs_resolve(@builtin(position) pos: vec4f) -> Resolved {
    let at = u32(pos.y) * u32(g.internal.x) + u32(pos.x);
    let key = atomicLoad(&keys[at]);
    if (key == 0u) { discard; }
    atomicStore(&keys[at], 0u);
    let p = parts[(key & 0xffffffu) - 1u];
    let k = kinds[p.kind & 63u];
    let ce = eval_particle(p, k);
    var out: Resolved;
    out.albedo = vec4f(ce.rgb, 1.0);
    out.normal = vec4f(0.5, 0.5, 0.0, 0.0);
    out.material = vec4f(ce.a, 0.0, 1.0, 1.0);
    out.depth = layer_depth(k.layer);
    return out;
}
