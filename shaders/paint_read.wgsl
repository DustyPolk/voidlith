// What the passes that draw scene layers (sprites, tile maps and terrain) read in group 2:
// the paint layers (SPEC 13.2) and the colour cycles (SPEC 9.15).

struct PaintGrid {
    size: vec2i,             // chunks across and down; 0 until something has been painted
    pad: vec2i,
    start: array<vec2i, 4>,  // per paint layer, the chunk at the grid's top-left
    slots: array<i32>,       // per paint layer, row by row: the chunk's slot, or -1
};
@group(2) @binding(0) var<storage, read> paint_grid: PaintGrid;
@group(2) @binding(1) var paint_chunks: texture_2d_array<f32>;

// `albedo` with paint layer `layer` (1 to 4) laid over it, at pixel `p` of the layer's own
// coordinates. The paint is premultiplied.
fn painted(albedo: vec3f, layer: u32, p: vec2i) -> vec3f {
    let at = (p >> vec2u(8u)) - paint_grid.start[layer - 1u];
    if (any(at < vec2i(0)) || any(at >= paint_grid.size)) { return albedo; }
    let slot = paint_grid.slots[(i32(layer - 1u) * paint_grid.size.y + at.y) * paint_grid.size.x + at.x];
    if (slot < 0) { return albedo; }
    let paint = textureLoad(paint_chunks, p & vec2i(255), slot, 0);
    return albedo * (1.0 - paint.a) + paint.rgb;
}

// The colour cycles (`gfx::cycles`). Each cycle is a run of entries: the colours of a palette
// ramp, dark to light, as `0xRRGGBB` keys and as linear colours with their luminance.
struct Cycles {
    count: vec4u,                // x how many cycles; 0 for none
    cycle: array<vec4u, 8>,      // first entry, how many, steps moved, steps moved by the share that blends ahead
    share: array<vec4f, 2>,      // per cycle, the share of pixels that already show the next step
    key: array<vec4u, 32>,       // per entry, four to a vector
    colour: array<vec4f, 128>,   // per entry: rgb linear, a luminance
};
@group(2) @binding(2) var<uniform> cycles: Cycles;

// A colour as the bytes it was painted with, `0xRRGGBB`: the atlas and the terrain hand
// colours over decoded, so they are encoded again to compare exactly.
fn painted_key(c: vec3f) -> u32 {
    let s = select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308));
    let b = vec3u(round(clamp(s, vec3f(0.0), vec3f(1.0)) * 255.0));
    return (b.r << 16u) | (b.g << 8u) | b.b;
}

// What a pixel of colour `rgb` shows at pixel `p` of the world: `color`, the colour a cycle
// moved it to, or itself; and `glow`, how much its emissive strength is scaled by, the
// luminance of the colour it shows against the one it was painted, so the glow moves with
// the colour. Only a colour that is exactly one of a cycle's entries moves.
struct Cycled { color: vec3f, glow: f32 };

fn cycled(rgb: vec3f, p: vec2i) -> Cycled {
    var out = Cycled(rgb, 1.0);
    let n = cycles.count.x;
    if (n == 0u) { return out; }
    let key = painted_key(rgb);
    for (var c = 0u; c < n; c++) {
        let cy = cycles.cycle[c];
        for (var i = 0u; i < cy.y; i++) {
            let e = cy.x + i;
            if (cycles.key[e / 4u][e % 4u] != key) { continue; }
            let ahead = bayer4(p) < cycles.share[c / 4u][c % 4u];
            let now = cycles.colour[cy.x + (i + select(cy.z, cy.w, ahead)) % cy.y];
            out.color = now.rgb;
            out.glow = now.a / max(cycles.colour[e].a, 1e-4);
            return out;
        }
    }
    return out;
}
