// Distortion (SPEC.md section 9.7). Everything that bends the picture adds an offset in
// pixels to the distortion buffer: rings here (`fs_rings`), sprites in sprite.wgsl
// (`fs_distort`). The last entry point, `fs`, then re-samples the lit image at the summed
// offset, rounded to whole pixels.

struct Ring {
    center: vec2f, // world pixels
    radius: f32,
    width: f32,
    strength: f32,
    p0: f32,
    p1: f32,
    p2: f32,
};
struct Rings {
    count: vec4u, // x = how many rings, y = 1 when anything wrote to the distortion buffer this frame
    items: array<Ring, 16>,
};
@group(1) @binding(0) var<uniform> rings: Rings;
@group(1) @binding(1) var lit_t: texture_2d<f32>;
@group(1) @binding(2) var bloom_t: texture_2d<f32>;
@group(1) @binding(3) var distortion_t: texture_2d<f32>; // rg = push in pixels, b = brightening
// The wet mirror (SPEC.md section 15.5): b of the normal buffer marks ground, and the sky line
// says where the sky ends over each column, in world y.
@group(1) @binding(4) var normal_t: texture_2d<f32>;
@group(1) @binding(5) var sky_t: texture_2d<f32>;

// Rings push pixels outward from their centre (shockwaves, ripples) and brighten their crest.
@fragment
fn fs_rings(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let world = pos.xy + g.origin;
    var off = vec2f(0.0);
    var crest = 0.0;
    for (var i = 0u; i < rings.count.x; i++) {
        let r = rings.items[i];
        let d = world - r.center;
        let len = length(d);
        let x = (len - r.radius) / max(r.width, 0.001);
        if (abs(x) < 1.0 && len > 0.001) {
            let w = 1.0 - x * x;
            off += d / len * (r.strength * w);
            crest += w * min(abs(r.strength) / 6.0, 1.0);
        }
    }
    return vec4f(off, crest, 0.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    var push = vec3f(0.0);
    if (rings.count.y != 0u) { push = textureLoad(distortion_t, vec2i(pos.xy), 0).rgb; }
    let dims = vec2i(textureDimensions(lit_t));
    var src = clamp(vec2i(floor(pos.xy - round(push.xy))), vec2i(0), dims - 1);
    if (g.wet.w > 0.5) {
        // The wet mirror: a share of the wet skin, by the ordered dither and up to one pixel in
        // two at full wetness, shows the pixel as far above the sky line as it lies below it.
        let p = vec2i(pos.xy);
        let d = i32(f32(p.y) + g.origin.y - textureLoad(sky_t, vec2i(p.x, 0), 0).r);
        if (d >= 0 && f32(d) < g.wet.y && textureLoad(normal_t, p, 0).b > 0.5 && bayer4(world_px(pos.xy)) < 0.5 * g.wet.x) {
            src = vec2i(p.x, max(p.y - 2 * d - 1, 0));
        }
    }
    let c = textureLoad(lit_t, src, 0);
    let bloom = textureLoad(bloom_t, src, 0).rgb * g.params3.y;
    return vec4f(c.rgb * (1.0 + 0.35 * push.z) + bloom, 1.0);
}
