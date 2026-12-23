// Motion trails (SPEC.md section 9.8). Sprites drawn with `.trail(..)` leave their lit colour
// behind in the history buffer, which is carried from frame to frame, shifted with the
// camera so that it stays on the same world pixels, and fades tick by tick. Where a trail
// is still strong enough it is drawn over whatever lies behind it, thinned out with the
// same ordered dither as sprite opacity, so a fading trail is made of whole pixels.

struct Trails {
    shift: vec2f,   // add to a pixel to find the same world pixel in last frame's history
    fade: f32,      // strength lost since the last frame
    history: f32,   // 1 when `last_t` holds last frame's history
};
@group(1) @binding(0) var<uniform> tr: Trails;
@group(1) @binding(1) var lit_t: texture_2d<f32>;
@group(1) @binding(2) var albedo_t: texture_2d<f32>;      // a = 1 - the trail amount of the sprite drawn here
@group(1) @binding(3) var material_t: texture_2d<f32>;
@group(1) @binding(4) var depth_t: texture_depth_2d;
@group(1) @binding(5) var last_t: texture_2d<f32>;        // rgb = trail colour, a = strength left
@group(1) @binding(6) var last_depth_t: texture_2d<f32>;  // the depth the trail was left at

struct Out {
    @location(0) lit: vec4f,
    @location(1) trail: vec4f,
    @location(2) depth: vec4f,
};

@fragment
fn fs(@builtin(position) pos: vec4f) -> Out {
    let p = vec2i(pos.xy);
    var out: Out;
    out.lit = textureLoad(lit_t, p, 0);
    out.trail = vec4f(0.0);
    out.depth = vec4f(1.0);

    // A sprite that leaves a trail is here now: it is drawn as usual and leaves its colour.
    let depth = textureLoad(depth_t, p, 0);
    if (textureLoad(material_t, p, 0).a >= 0.5) {
        let amount = 1.0 - textureLoad(albedo_t, p, 0).a;
        if (amount > 0.004) {
            out.trail = vec4f(out.lit.rgb, amount);
            out.depth = vec4f(depth);
            return out;
        }
    }

    // Otherwise carry on what was left here before, a little weaker.
    let q = p + vec2i(tr.shift);
    if (tr.history < 0.5 || q.x < 0 || q.y < 0 || q.x >= i32(g.internal.x) || q.y >= i32(g.internal.y)) { return out; }
    let last = textureLoad(last_t, q, 0);
    let strength = last.a - tr.fade;
    if (strength <= 0.0) { return out; }
    let left_at = textureLoad(last_depth_t, q, 0).r;
    out.trail = vec4f(last.rgb, strength);
    out.depth = vec4f(left_at);
    // Shown only over things that are behind where the trail was left, so a trail never
    // covers a wall in front of it, nor the sprite that left it.
    if (left_at < depth - 0.001 && strength > bayer4(world_px(pos.xy))) {
        out.lit = vec4f(last.rgb, 1.0);
    }
    return out;
}
