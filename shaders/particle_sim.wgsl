// Particle simulation: one compute step per fixed tick. Particles collide with
// whatever the distance field says is solid, with no CPU involvement. In a frame that splats
// its points, the particles also offer their pixels a key here (`offer`).

struct Particle {
    pos: vec2f,
    vel: vec2f,
    color: u32,
    life: f32, // ticks left; <= 0 is dead
    kind: u32, // the kind number, and REVERSED above it
    age: f32,  // ticks since it set off. Below zero: ticks before a piece of a shattered sprite
               // leaves, or ticks a reversed piece still flies
};
struct Kind {
    gravity: f32,
    drag: f32,
    bounce: f32,
    friction: f32,
    emissive: f32,
    fade: f32,   // ticks over which it dithers out at the end of its life
    collide: f32,
    layer: f32,
    wind: f32,     // how much the wind carries it, 0 to 1
    streak: f32,   // length of the line drawn back along the velocity
    hit_life: f32, // life left at most, once it touches a solid; 0 no change
    fluid: f32,    // how much the fluid carries it, 0 to 1
    flutter: f32,    // how far it sways to the sides, pixels
    additive: f32,   // > 0.5: rendered additively in Pass 9 instead of opaque Pass 4
    ramp_count: f32, // 0 = no ramp; 2..=4 = stops in kind_ramps
    pad2: f32,
};
@group(1) @binding(0) var<storage, read_write> parts: array<Particle>;
@group(1) @binding(1) var<uniform> kinds: array<Kind, 64>;
@group(1) @binding(2) var sdf_t: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;
struct Ring {
    center: vec2f,
    radius: f32,
    width: f32,
    strength: f32,
    p0: f32,
    p1: f32,
    p2: f32,
};
// A time bubble (src/bubbles.rs): in `a` a circle's centre and radius, or a rectangle's
// corners; in `b`, 0 for a circle or 1 for a rectangle, then the rate.
struct Bubble {
    a: vec4f,
    b: vec4f,
};
struct Rings {
    count: vec4u, // rings, (unused here), the fluid's cell in internal pixels (0 no fluid), the main ring's size
    items: array<Ring, 16>,
    bubble_count: vec4u, // x: how many time bubbles
    bubbles: array<Bubble, 16>,
};
// The frame's distortion rings (shaders/distort.wgsl): they push wind-driven particles.
@group(1) @binding(4) var<uniform> rings: Rings;
// The first slot of every chunk that may still hold a living particle (`CHUNK` in
// src/gfx/particles.rs). Each chunk gets CHUNK_GROUPS workgroups.
@group(1) @binding(5) var<storage, read> live: array<u32>;
const CHUNK_GROUPS: u32 = 4u;
// One word for each pixel of the internal image: the key of the particle to draw there, or 0.
// `fs_resolve` in particle_draw.wgsl draws them.
@group(1) @binding(6) var<storage, read_write> keys: array<atomic<u32>>;
// The fluid's velocity, in cells a tick (src/gfx/fluid.rs), or a stand-in with no fluid.
@group(1) @binding(7) var fluid_t: texture_2d<f32>;

// `wind_at`, the wind at world x with its gusts, is in common.wgsl, shared with sprite sway.

// Set on the pieces of a sprite that is assembling: they run their flight backwards.
const REVERSED: u32 = 0x100u;

fn sdf(p: vec2f) -> f32 {
    return textureSampleLevel(sdf_t, samp, p / g.internal, 0.0).r;
}

// How fast time runs at a world point: 1 outside every bubble, and where bubbles overlap the
// product of their rates, at most 4. `Bubbles::rate_at` in Rust is the same.
fn rate_at(p: vec2f) -> f32 {
    var r = 1.0;
    for (var i = 0u; i < rings.bubble_count.x; i++) {
        let b = rings.bubbles[i];
        let d = p - b.a.xy;
        let inside = select(dot(d, d) <= b.a.z * b.a.z, all(p >= b.a.xy) && all(p <= b.a.zw), b.b.x > 0.5);
        if (inside) { r *= b.b.y; }
    }
    return min(r, 4.0);
}

// A share `s` of the way per step, over `r` steps; exactly `s` at a rate of 1.
fn over(s: f32, r: f32) -> f32 {
    return select(1.0 - pow(max(1.0 - s, 0.0), r), s, r == 1.0);
}

// A living particle one step later. In a time bubble the step is scaled by the rate where it
// is: at 0.5 it moves, falls and ages half as far, at 0 not at all. At a rate of 1 every
// product below is exact, so nothing changes outside bubbles.
fn advance(before: Particle, k: Kind, slot: u32) -> Particle {
    var p = before;
    if ((p.kind & REVERSED) != 0u) {
        // Undo one step of the flight: the three lines of the forward step below, backwards.
        // Collisions cannot be undone, so these pieces pass through everything.
        p.life -= 1.0;
        if (p.age < 0.0) {
            p.pos -= p.vel;
            p.vel /= max(1.0 - k.drag, 0.001);
            p.vel.y -= k.gravity;
            p.age += 1.0;
        }
        return p;
    }
    // Assembling pieces, above, must undo their flight exactly, so bubbles do not touch them.
    let rate = rate_at(p.pos);
    if (rate <= 0.0) { return p; }
    if (p.age < 0.0) {
        // A piece of a shattered sprite that has not left yet. It stays on its texel.
        p.age += rate;
        return p;
    }

    p.life -= rate;
    p.age += rate;
    p.vel.y += k.gravity * rate;
    p.vel *= 1.0 - over(k.drag, rate);
    // The wind carries it, and rings on whose crest it lies push it outward. Kinds the wind
    // does not carry skip both.
    if (k.wind > 0.0) {
        p.vel += (wind_at(p.pos.x) - p.vel) * over(k.wind, rate);
        for (var r = 0u; r < rings.count.x; r++) {
            let ring = rings.items[r];
            let d = p.pos - ring.center;
            let len = length(d);
            let x = (len - ring.radius) / max(ring.width, 0.001);
            if (abs(x) < 1.0 && len > 0.001) {
                p.vel += d / len * (ring.strength * (1.0 - x * x) * k.wind * rate);
            }
        }
    }
    // The fluid carries it: its velocity moves toward the flow where it is.
    if (k.fluid > 0.0 && rings.count.z > 0u) {
        let scale = f32(rings.count.z);
        let c = vec2i(floor((p.pos - g.origin) / scale));
        let dims = vec2i(textureDimensions(fluid_t));
        if (all(c >= vec2i(0)) && all(c < dims)) {
            p.vel += (textureLoad(fluid_t, c, 0).xy * scale - p.vel) * over(k.fluid, rate);
        }
    }
    var np = p.pos + p.vel * rate;
    // A flutter (a snowflake's): a sway to the sides, `flutter` pixels each way, on a phase
    // and at a pace of its own from its slot, one sway in 80 to 160 ticks. It moves where the
    // particle goes, not its velocity, so the wind carries it as before.
    if (k.flutter > 0.0) {
        let h = wind_hash(i32(slot));
        let pace = 0.04 + 0.04 * fract(h * 251.0);
        np.x += k.flutter * pace * cos(p.age * pace + h * 6.2831853) * rate;
    }

    if (k.collide > 0.5) {
        let ip = np - g.origin;
        // The field only covers the view plus its guard band; outside it particles fall freely.
        if (ip.x > 1.0 && ip.y > 1.0 && ip.x < g.internal.x - 1.0 && ip.y < g.internal.y - 1.0) {
            let d = sdf(ip);
            if (d < 0.75) {
                var n = vec2f(sdf(ip + vec2f(1.0, 0.0)) - sdf(ip - vec2f(1.0, 0.0)),
                              sdf(ip + vec2f(0.0, 1.0)) - sdf(ip - vec2f(0.0, 1.0)));
                let len = length(n);
                if (len > 0.0001) { n /= len; } else { n = vec2f(0.0, -1.0); }
                let vn = dot(p.vel, n);
                if (vn < 0.0) {
                    // A kind with a hit life has at most that long left once it touches.
                    if (k.hit_life > 0.0) { p.life = min(p.life, k.hit_life); }
                    let normal_part = vn * n;
                    let tangent_part = p.vel - normal_part;
                    p.vel = tangent_part * (1.0 - k.friction) - normal_part * k.bounce;
                    // Settle instead of jittering forever.
                    if (dot(p.vel, p.vel) < 0.02) { p.vel = vec2f(0.0); }
                }
                np = np + n * (0.75 - d);
            }
        }
    }
    p.pos = np;
    return p;
}

// The points, without a primitive each. A particle that `vs` and `fs` of particle_draw.wgsl
// would draw (alive, inside the image, not dithered away) offers its pixel a key, and the
// pixel keeps the highest. The depth test of the point draw keeps the highest layer, and of
// those the last drawn, which is the highest slot: so the key is the layer above the slot plus
// one, and `fs_resolve` draws what the points would have left.
fn offer(i: u32, p: Particle, k: Kind) {
    if (p.life <= 0.0 || k.additive > 0.5) { return; }
    let px = floor(p.pos - g.origin);
    if (!(px.x >= 0.0 && px.y >= 0.0 && px.x < g.internal.x && px.y < g.internal.y)) { return; }
    // `point_fade` of particle_draw.wgsl.
    let fade = select(1.0, p.life / k.fade, k.fade > 0.0 && (p.kind & REVERSED) == 0u);
    if (fade < bayer4(world_px(px + 0.5))) { return; }
    let at = u32(px.y) * u32(g.internal.x) + u32(px.x);
    atomicMax(&keys[at], (u32(k.layer) << 24u) | (i + 1u));
}

fn run(wg: vec3u, li: u32, steps: bool, offers: bool) {
    let first = live[wg.x / CHUNK_GROUPS];
    let i = first + (wg.x % CHUNK_GROUPS) * 256u + li;
    // A ring's last chunk may be short: the main ring ends at slot rings.count.w, the streak
    // slice after it at the end of the buffer.
    if (i >= select(arrayLength(&parts), rings.count.w, first < rings.count.w)) { return; }
    var p = parts[i];
    if (p.life <= 0.0) { return; }
    let k = kinds[p.kind & 63u];
    if (steps) {
        p = advance(p, k, i);
        parts[i] = p;
    }
    if (offers) { offer(i, p, k); }
}

@compute @workgroup_size(256)
fn sim(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) li: u32) {
    run(wg, li, true, false);
}

// The last step of a frame that splats: the particle offers its key as the step leaves it,
// which saves reading every particle a second time.
@compute @workgroup_size(256)
fn sim_splat(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) li: u32) {
    run(wg, li, true, true);
}

// The keys of a frame that splats without a step.
@compute @workgroup_size(256)
fn splat(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) li: u32) {
    run(wg, li, false, true);
}
