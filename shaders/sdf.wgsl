// Distance field by jump flooding. Each pixel tracks two seeds:
//   rg = nearest solid pixel, ba = nearest empty pixel. (-1, -1) means none found yet.

@group(1) @binding(0) var src: texture_2d<f32>;
@group(1) @binding(1) var<uniform> jump: vec4f; // x = step in pixels

// First pass: `src` is the material buffer; g channel is the occluder mask.
@fragment
fn fs_init(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = floor(pos.xy);
    let occ = textureLoad(src, vec2i(p), 0).g > 0.5;
    if (occ) { return vec4f(p, -1.0, -1.0); }
    return vec4f(-1.0, -1.0, p);
}

// The same for a mask kept in the alpha channel: the pixels where global illumination's rays stop.
@fragment
fn fs_init_alpha(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = floor(pos.xy);
    if (textureLoad(src, vec2i(p), 0).a > 0.5) { return vec4f(p, -1.0, -1.0); }
    return vec4f(-1.0, -1.0, p);
}

fn d2(seed: vec2f, p: vec2f) -> f32 {
    if (seed.x < 0.0) { return 1e20; }
    let d = seed - p;
    return dot(d, d);
}

@fragment
fn fs_step(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = floor(pos.xy);
    let dims = vec2i(textureDimensions(src));
    let s = i32(jump.x);
    var best = textureLoad(src, vec2i(p), 0);
    var best_s = d2(best.rg, p);
    var best_e = d2(best.ba, p);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            if (dx == 0 && dy == 0) { continue; }
            let q = vec2i(p) + vec2i(dx, dy) * s;
            if (q.x < 0 || q.y < 0 || q.x >= dims.x || q.y >= dims.y) { continue; }
            let c = textureLoad(src, q, 0);
            let ds = d2(c.rg, p);
            if (ds < best_s) { best_s = ds; best = vec4f(c.rg, best.ba); }
            let de = d2(c.ba, p);
            if (de < best_e) { best_e = de; best = vec4f(best.rg, c.ba); }
        }
    }
    return best;
}

// Last pass: signed distance in pixels. Positive outside solids, negative inside.
@fragment
fn fs_resolve(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = floor(pos.xy);
    let seeds = textureLoad(src, vec2i(p), 0);
    let far = 512.0;
    let outside = min(sqrt(d2(seeds.rg, p)), far);
    let inside = min(sqrt(d2(seeds.ba, p)), far);
    let is_solid = seeds.rg.x == p.x && seeds.rg.y == p.y;
    return vec4f(select(outside, -inside, is_solid), 0.0, 0.0, 1.0);
}
