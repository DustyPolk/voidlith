// Shatter (SPEC.md section 11.3): turns a sprite into particles, one for every opaque texel,
// with the texel's colour. The CPU only says which sprite, where and how; this pass reads
// the texels from the atlas and writes the particles into the ring.
//
// Run with `ticks` above zero, it writes the same flight backwards (assemble): every piece
// starts where it would have been after flying that long, and particle_sim.wgsl undoes one
// step of the flight per tick until the piece is back on its texel.

struct Particle {
    pos: vec2f,
    vel: vec2f,
    color: u32,
    life: f32,
    kind: u32,
    age: f32, // below zero: ticks before a piece leaves, or ticks a reversed piece still flies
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
    wind: f32,     // how much the wind carries it, 0 to 1
    streak: f32,   // length of the line drawn back along the velocity
    hit_life: f32, // life left at most, once it touches a solid; 0 no change
    fluid: f32,
    flutter: f32,
    additive: f32,
    ramp_count: f32,
    pad2: f32,
};
struct SpriteInfo { xy: u32, wh: u32, pivot: u32, page: u32 };
struct Cmd {
    top_left: vec2f, // world position of the sprite's top-left texel, as it was drawn
    life: f32,       // ticks a piece lives once it has left
    ticks: f32,      // 0 = shatter; otherwise assemble, whole after this many ticks
    sprite: u32,
    base: u32,       // first ring slot
    start: u32,      // index of this command's first texel among all texels of this frame
    count: u32,      // width * height
    kind: u32,
    seed: u32,
    pattern: u32,
    flip: u32,       // 1 = mirrored left to right, 2 = top to bottom
    a: vec4f,        // the pattern's settings
};
struct Cmds {
    n: vec4u,
    items: array<Cmd, 16>,
};

@group(1) @binding(0) var<storage, read_write> parts: array<Particle>;
@group(1) @binding(1) var<uniform> kinds: array<Kind, 64>;
@group(1) @binding(2) var<uniform> cmds: Cmds;
@group(1) @binding(3) var<storage, read> sprites: array<SpriteInfo>;
@group(1) @binding(4) var atlas: texture_2d_array<f32>;

const REVERSED: u32 = 0x100u; // in Particle.kind, above the kind number

const EXPLODE: u32 = 0u;
const SLICE: u32 = 1u;
const CRUMBLE: u32 = 2u;
const BLOW_AWAY: u32 = 3u;

// PCG hash: a different, repeatable number for every texel of every seed.
fn hash(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}
fn unit(h: u32) -> f32 {
    return f32(h >> 8u) / 16777216.0;
}

@compute @workgroup_size(64)
fn spawn(@builtin(global_invocation_id) id: vec3u) {
    // Which sprite of this frame does this texel belong to?
    var cmd: Cmd;
    var found = false;
    for (var i = 0u; i < cmds.n.x; i++) {
        let c = cmds.items[i];
        if (id.x >= c.start && id.x < c.start + c.count) {
            cmd = c;
            found = true;
        }
    }
    if (!found) { return; }
    let local = id.x - cmd.start;

    let info = sprites[cmd.sprite];
    let size = vec2u(info.wh & 0xffffu, info.wh >> 16u);
    let t = vec2u(local % size.x, local / size.x);
    let texel = textureLoad(atlas, vec2i(vec2u(info.xy & 0xffffu, info.xy >> 16u) + t), i32(info.page & 0xffffu), 0);
    // Transparent texels make no particle, and leave whatever was in their slot alone.
    if (texel.a < 0.5) { return; }

    // Where the texel was drawn. A flipped sprite is mirrored within its own rectangle.
    var at = vec2f(t);
    if ((cmd.flip & 1u) != 0u) { at.x = f32(size.x) - 1.0 - at.x; }
    if ((cmd.flip & 2u) != 0u) { at.y = f32(size.y) - 1.0 - at.y; }
    let half = vec2f(size) * 0.5;
    let rel = at + 0.5 - half; // from the centre of the sprite
    let home = cmd.top_left + at + 0.5;

    let h0 = hash(cmd.seed * 0x9e3779b9u + local);
    let h1 = hash(h0);
    let h2 = hash(h1);
    let r = vec3f(unit(h0), unit(h1), unit(h2));

    // The impulse: how fast a piece sets off, and how many ticks it waits first.
    var vel = vec2f(0.0);
    var delay = 0.0;
    switch cmd.pattern {
        case SLICE { // cut through the centre; the two halves slide apart along the cut
            let dir = normalize(cmd.a.xy);
            let across = vec2f(-dir.y, dir.x);
            let side = select(-1.0, 1.0, dot(rel, across) >= 0.0);
            vel = (dir + across * 0.25) * side * cmd.a.z + (r.xy - 0.5) * 0.04 * cmd.a.z;
        }
        case CRUMBLE { // falls apart from the bottom up, with almost no speed of its own
            delay = floor((f32(size.y) - 1.0 - at.y) * cmd.a.x + r.x * 3.0);
            vel = vec2f((r.y - 0.5) * 0.6, r.z * 0.3);
        }
        case BLOW_AWAY { // carried off by a wind, wearing away from the sheltered side first
            let speed = max(length(cmd.a.xy), 0.001);
            let dir = cmd.a.xy / speed;
            let reach = dot(abs(dir), half);           // half the sprite's extent along the wind
            let from_lee = reach - dot(rel, dir);      // pixels from the downwind edge
            delay = floor(from_lee * 2.0 / max(speed, 0.25) + r.x * 4.0);
            vel = cmd.a.xy * (0.5 + 0.5 * r.y) + (vec2f(r.z, r.x) - 0.5) * 0.4 * speed;
        }
        default { // EXPLODE: away from a point, each piece at its own speed
            var d = rel - cmd.a.xy;
            if (dot(d, d) < 0.01) { d = vec2f(r.y - 0.5, r.z - 0.5); }
            let turn = (r.x - 0.5) * 0.7;
            let dir = normalize(d);
            let turned = vec2f(dir.x * cos(turn) - dir.y * sin(turn), dir.x * sin(turn) + dir.y * cos(turn));
            vel = turned * cmd.a.z * (0.35 + 0.65 * r.y);
        }
    }

    // The atlas hands premultiplied linear colours over; recover straight RGB then encode sRGB bytes.
    let straight = texel.rgb / max(texel.a, 1e-5);
    let enc = select(1.055 * pow(straight, vec3f(1.0 / 2.4)) - 0.055, straight * 12.92, straight <= vec3f(0.0031308));
    let bytes = vec3u(round(clamp(enc, vec3f(0.0), vec3f(1.0)) * 255.0));

    var p: Particle;
    p.color = bytes.x | (bytes.y << 8u) | (bytes.z << 16u) | 0xff000000u;
    if (cmd.ticks <= 0.0) {
        p.pos = home;
        p.vel = vel;
        p.kind = cmd.kind;
        p.life = cmd.life;
        p.age = -delay;
    } else {
        // Assemble. Fly the piece forward, without collisions, for as long as it has, and
        // hand it over at the far end with the flag that makes the simulation run it backwards.
        let k = kinds[cmd.kind & 63u];
        let flying = max(cmd.ticks - delay, 0.0);
        var pos = home;
        for (var i = 0.0; i < flying; i += 1.0) {
            vel.y += k.gravity;
            vel *= 1.0 - k.drag;
            pos += vel;
        }
        p.pos = pos;
        p.vel = vel;
        p.kind = cmd.kind | REVERSED;
        p.life = cmd.ticks + 1.0; // whole for one tick, then the game draws the sprite
        p.age = -flying;
    }
    // The main ring wraps at its own end (cmds.n.y slots); the streak slice follows it.
    parts[(cmd.base + local) % cmds.n.y] = p;
}

// Particle Burst: expands compact GPU burst commands over a shape without per-particle CPU work.
struct BurstCmd {
    pos_shape: vec4f,  // xy = world pos, zw = shape params (radius / angle,spread / half)
    speed_life: vec4f, // x = speed_min, y = speed_max, z = life_min, w = life_max
    span: vec4u,       // x = start, y = count, z = base, w = ring_offset
    info: vec4u,       // x = ring_size, y = color, z = kind | (shape << 8), w = seed
};
struct Bursts {
    n: vec4u, // x = command count
    items: array<BurstCmd, 32>,
};
@group(1) @binding(1) var<uniform> bursts: Bursts;

const BURST_POINT: u32 = 0u;
const BURST_CIRCLE: u32 = 1u;
const BURST_RING: u32 = 2u;
const BURST_CONE: u32 = 3u;
const BURST_BOX: u32 = 4u;
const BURST_TAU: f32 = 6.28318530718;

@compute @workgroup_size(64)
fn burst(@builtin(global_invocation_id) id: vec3u) {
    var cmd: BurstCmd;
    var found = false;
    for (var i = 0u; i < bursts.n.x; i++) {
        let c = bursts.items[i];
        if (id.x >= c.span.x && id.x < c.span.x + c.span.y) {
            cmd = c;
            found = true;
        }
    }
    if (!found) { return; }
    let local = id.x - cmd.span.x;

    let h0 = hash(cmd.info.w * 0x9e3779b9u + local);
    let h1 = hash(h0);
    let h2 = hash(h1);
    let h3 = hash(h2);
    let h4 = hash(h3);
    let r0 = unit(h0);
    let r1 = unit(h1);
    let r2 = unit(h2);
    let r3 = unit(h3);
    let r4 = unit(h4);

    let shape = (cmd.info.z >> 8u) & 7u;
    var offset = vec2f(0.0);
    var dir = vec2f(1.0, 0.0);
    switch shape {
        case BURST_CIRCLE {
            let ang = r1 * BURST_TAU;
            let radial = vec2f(cos(ang), sin(ang));
            offset = radial * (sqrt(r0) * cmd.pos_shape.z);
            dir = radial;
        }
        case BURST_RING {
            let ang = r1 * BURST_TAU;
            let radial = vec2f(cos(ang), sin(ang));
            offset = radial * cmd.pos_shape.z;
            dir = radial;
        }
        case BURST_CONE {
            let ang = cmd.pos_shape.z + (r0 - 0.5) * cmd.pos_shape.w;
            dir = vec2f(cos(ang), sin(ang));
        }
        case BURST_BOX {
            offset = (vec2f(r0, r1) * 2.0 - 1.0) * cmd.pos_shape.zw;
            let ang = r4 * BURST_TAU;
            dir = vec2f(cos(ang), sin(ang));
        }
        default { // BURST_POINT
            let ang = r0 * BURST_TAU;
            dir = vec2f(cos(ang), sin(ang));
        }
    }

    let spd = mix(cmd.speed_life.x, cmd.speed_life.y, r2);
    var p: Particle;
    p.pos = cmd.pos_shape.xy + offset;
    p.vel = dir * spd;
    p.color = cmd.info.y;
    p.life = mix(cmd.speed_life.z, cmd.speed_life.w, r3);
    p.kind = cmd.info.z & 63u;
    p.age = 0.0;
    parts[cmd.span.w + (cmd.span.z + local) % cmd.info.x] = p;
}
