// Global illumination, step 2 of 3 (SPEC.md section 9.5): one radiance cascade.
//
// A cascade is a grid of probes. Each probe owns a square block of texels, one texel per
// direction, and each texel holds the light arriving from that direction over one stretch
// of distance (`t0` to `t1` from the probe). Level 0 has a probe every 2 pixels with 4
// directions and the shortest stretch; each level above has half the probes per axis,
// four times the directions and a stretch four times as long. Levels are filled from the
// top down, and a ray that reaches nothing takes the answer of the level above.

struct Level {
    side: f32,       // texels per probe along one axis, which is also the probe spacing in pixels
    t0: f32,
    t1: f32,
    has_upper: f32,  // 0 for the top level
    size: vec2f,     // size of the cascade textures
    // The probe grid is slid by this many pixels so that the probes of the three lowest
    // levels stay on the same world pixels while the camera scrolls. Without it the
    // light would shimmer as the grid moved over the scene.
    anchor: vec2f,
};
@group(1) @binding(0) var<uniform> lv: Level;
@group(1) @binding(1) var scene_t: texture_2d<f32>;  // from gi_scene.wgsl
@group(1) @binding(2) var dist_t: texture_2d<f32>;   // distance to the nearest pixel where rays stop
@group(1) @binding(3) var upper_t: texture_2d<f32>;  // the level above, already merged
@group(1) @binding(4) var absorb_t: texture_2d<f32>;

struct LiquidTerrain { origin_size: vec4f, mid: vec4f, tail: vec4f };
@group(2) @binding(2) var<uniform> liquid_t: LiquidTerrain;
@group(2) @binding(4) var<uniform> liquid_box: vec4f;

const TAU: f32 = 6.2831853;

fn inside(p: vec2f) -> bool {
    return p.x >= 0.0 && p.y >= 0.0 && p.x < g.internal.x && p.y < g.internal.y;
}

struct Reach {
    light: vec3f,
    open: bool,
    end: vec2f,
};

fn march(a: vec2f, b: vec2f) -> Reach {
    let len = distance(a, b);
    let dir = (b - a) / max(len, 0.0001);
    var t = 0.0;
    for (var i = 0; i < 96; i++) {
        let p = a + dir * t;
        if (!inside(p)) { return Reach(vec3f(0.0), false, p); }
        let ip = vec2i(p);
        let d = textureLoad(dist_t, ip, 0).r;
        if (d < 0.0) { return Reach(textureLoad(scene_t, ip, 0).rgb, false, p); }
        // The distance is measured between pixel centres, so half a pixel is held back.
        // Never less than one pixel: enough to cross open space, too little to jump a wall.
        t += max(d - 0.5, 1.0);
        if (t >= len) { break; }
    }
    return Reach(vec3f(0.0), true, b);
}

const EXACT_LOOKS: i32 = 128;
const APPROXIMATE_LOOKS: i32 = 32;
const INTO_THE_NEXT_TEXEL: f32 = 0.015625;

fn dimmed(light: vec3f, a: vec2f, b: vec2f, dims_light: bool) -> vec3f {
    if (!dims_light || all(light == vec3f(0.0))) { return light; }
    let lo = max(liquid_box.xy + liquid_t.origin_size.xy - g.origin, vec2f(0.0));
    let hi = min(liquid_box.zw + liquid_t.origin_size.xy - g.origin, g.internal);
    let to = b - a;
    let across = to != vec2f(0.0);
    if (any(!across & ((a < lo) | (a >= hi)))) { return light; }
    let at_lo = select(vec2f(0.0), (lo - a) / to, across);
    let at_hi = select(vec2f(1.0), (hi - a) / to, across);
    let enters = max(max(min(at_lo.x, at_hi.x), min(at_lo.y, at_hi.y)), 0.0);
    let leaves = min(min(max(at_lo.x, at_hi.x), max(at_lo.y, at_hi.y)), 1.0);
    if (enters >= leaves) { return light; }

    let len = length(to);
    let dir = to / len;
    let per_dir = 1.0 / dir;
    var t = enters * len;
    let end = leaves * len;
    let size = textureDimensions(absorb_t);
    let top = clamp(i32(floor(log2(end - t))), 0, i32(textureNumLevels(absorb_t)) - 1);
    var mip = top;
    var pixel = vec2u(max(a + dir * (t + INTO_THE_NEXT_TEXEL), vec2f(0.0)));
    var depth = vec3f(0.0);
    for (var look = 0; look < EXACT_LOOKS + APPROXIMATE_LOOKS && t < end; look++) {
        let cell = pixel >> vec2u(u32(mip));
        var depth_per_pixel = vec3f(0.0);
        var mixed = true;
        if (all(cell < max(size >> vec2u(u32(mip)), vec2u(1u)))) {
            let texel = textureLoad(absorb_t, cell, mip);
            depth_per_pixel = texel.rgb;
            mixed = texel.a < 0.0;
        }
        if (mixed && mip > 0 && look < EXACT_LOOKS) {
            mip -= 1;
            continue;
        }
        let far_wall = vec2f(cell + vec2u(step(vec2f(0.0), dir))) * f32(1u << u32(mip));
        let at_wall = select(vec2f(1e9), (far_wall - a) * per_dir, across);
        let next = min(max(min(at_wall.x, at_wall.y), t + INTO_THE_NEXT_TEXEL), end);
        depth += depth_per_pixel * (next - t);
        t = next;
        let entered = vec2u(max(a + dir * (t + INTO_THE_NEXT_TEXEL), vec2f(0.0)));
        let left_parent = (pixel ^ entered) >> vec2u(u32(mip) + 1u);
        if (mip < top && (left_parent.x | left_parent.y) != 0u) { mip += 1; }
        pixel = entered;
    }
    if (all(depth == vec3f(0.0))) { return light; }
    return light * exp(-depth);
}

// Is the straight line from `a` to `b` free, `b` included? `d_a` is the distance stored at `a`.
fn open_line(a: vec2f, b: vec2f, d_a: f32) -> bool {
    let len = distance(a, b);
    // Nothing can be in the way when the nearest stopping pixel is further off than the line is long.
    if (len < d_a - 1.5) { return true; }
    if (!inside(b)) { return false; }
    let dir = (b - a) / max(len, 0.0001);
    var t = 0.0;
    for (var i = 0; i < 48; i++) {
        let p = a + dir * min(t, len);
        if (textureLoad(dist_t, vec2i(p), 0).r < 0.0) { return false; }
        if (t >= len) { return true; }
        t += max(textureLoad(dist_t, vec2i(p), 0).r - 0.5, 1.0);
    }
    return false;
}

fn cascade(pos: vec4f, dims_light: bool) -> vec4f {
    let side = i32(lv.side);
    let texel = vec2i(pos.xy);
    let probe = texel / side;
    let sub = texel - probe * side;
    let k = sub.x + sub.y * side;
    let ang = (f32(k) + 0.5) * TAU / f32(side * side);
    let dir = vec2f(cos(ang), sin(ang));
    let origin = (vec2f(probe) + 0.5) * lv.side - lv.anchor;

    // Level 0 starts on a pixel corner; the small step puts the first sample in the pixel the ray enters.
    let a = origin + dir * max(lv.t0, 0.01);
    let b = origin + dir * lv.t1;
    let r = march(a, b);
    if (!r.open) { return vec4f(dimmed(r.light, a, r.end, dims_light), 1.0); }
    if (lv.has_upper < 0.5 || !inside(b)) { return vec4f(0.0, 0.0, 0.0, 1.0); }
    let d_b = textureLoad(dist_t, vec2i(b), 0).r;
    if (d_b < 0.0) { return vec4f(dimmed(textureLoad(scene_t, vec2i(b), 0).rgb, a, b, dims_light), 1.0); }

    // The ray reached nothing: continue with the level above, blended from its four nearest
    // probes. Their rays begin a little to the side of where this one ended, so a probe is
    // used only if the line between the two points is free. That is what keeps light from
    // leaking through thin walls.
    let side2 = side * 2;
    let count = vec2i(lv.size) / side2;
    let u = (origin + lv.anchor) / f32(side2) - 0.5;
    let base = vec2i(floor(u));
    let f = fract(u);
    var sum = vec3f(0.0);
    var weight = 0.0;
    for (var j = 0; j < 4; j++) {
        let o = vec2i(j & 1, j >> 1);
        let q = base + o;
        if (q.x < 0 || q.y < 0 || q.x >= count.x || q.y >= count.y) { continue; }
        let start = b + ((vec2f(q) + 0.5) * f32(side2) - lv.anchor - origin);
        if (!open_line(b, start, d_b)) { continue; }
        // This direction covers four directions of the level above.
        var up = vec3f(0.0);
        for (var i = 0; i < 4; i++) {
            let kk = k * 4 + i;
            up += textureLoad(upper_t, q * side2 + vec2i(kk % side2, kk / side2), 0).rgb;
        }
        let w = select(1.0 - f.x, f.x, o.x == 1) * select(1.0 - f.y, f.y, o.y == 1);
        sum += up * (0.25 * w);
        weight += w;
    }
    // In a tight spot none of the four may be in view. Then this ray goes on by itself for
    // the length the level above would have covered.
    if (weight <= 0.0) {
        let further = march(b, origin + dir * (lv.t1 * 5.0 - lv.t0 * 4.0));
        return vec4f(dimmed(dimmed(further.light, b, further.end, dims_light), a, b, dims_light), 1.0);
    }
    return vec4f(dimmed(sum / weight, a, b, dims_light), 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return cascade(pos, false);
}

@fragment
fn fs_with_liquid(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return cascade(pos, true);
}

@fragment
fn fs_absorb(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let first = vec2u(pos.xy) * 2u;
    let size = textureDimensions(absorb_t);
    var depth_sum = vec3f(0.0);
    var open = 0.0;
    var one_depth = vec3f(0.0);
    var mixed = false;
    for (var i = 0u; i < 4u; i++) {
        let q = first + vec2u(i & 1u, i >> 1u);
        if (any(q >= size)) { continue; }
        let child = textureLoad(absorb_t, q, 0);
        let child_open = abs(child.a);
        if (child_open == 0.0) { continue; }
        mixed = mixed || child.a < 0.0 || (open > 0.0 && any(child.rgb != one_depth));
        one_depth = child.rgb;
        depth_sum += child.rgb * child_open;
        open += child_open;
    }
    if (open == 0.0) { return vec4f(0.0); }
    if (!mixed) { return vec4f(one_depth, open / 4.0); }
    return vec4f(depth_sum / open, -open / 4.0);
}
