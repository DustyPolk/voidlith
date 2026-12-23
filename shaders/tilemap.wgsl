// Tile layer: one draw per chunk of 256 by 256 tiles in view (SPEC 8.8), each a full-screen
// triangle cut to the chunk's rectangle by a scissor. Each fragment finds the tile under it
// in the chunk's index texture, then reads that tile's pixels from the atlas; a layer whose
// pictures are larger than its cells also looks at the cells they reach over from. Cost does
// not depend on map size.

struct SpriteInfo { xy: u32, wh: u32, pivot: u32, page: u32 };
struct TilemapU {
    origin: vec2f, // world position of the map's top-left corner, plus the layer's offset
    size: vec2f,   // in tiles
    tile: vec2f,   // tile size in pixels
    depth: f32,
    paint: f32,    // the paint layer this layer receives, 0 for none
    parallax: vec2f, // how much the layer moves with the camera; not 1 means scenery (SPEC 8.8)
    opacity: f32,  // below 1, dithered by the layer's own pixels (SPEC 8.8)
    collides: f32,
    tint: vec4f,   // Tiled's tintcolor in sRGB: rgb multiplies each tile's colour as Tiled does, a the opacity
};
@group(1) @binding(0) var<uniform> tm: TilemapU;
// The chunk's cells: tile id, flip bits and the solid bit.
@group(1) @binding(1) var index_t: texture_2d<u32>;
@group(1) @binding(2) var<storage, read> sprites: array<SpriteInfo>;
@group(1) @binding(3) var atlas: texture_2d_array<f32>;
// Same layout as the atlas: rg = normal, b = emissive, a = occluder. Read only for tiles whose
// sprite has HAS_AUX set, exactly as in sprite.wgsl.
@group(1) @binding(4) var aux_atlas: texture_2d_array<f32>;
// Animated tiles (SPEC 8.8): for each sprite id, 0 or one past where its animation starts in
// `anim_words`: its length in ms, its frame count, then per frame the frame's sprite id (bit
// 16 set if solid) and the ms at which the frame ends.
@group(1) @binding(5) var<storage, read> anim_index: array<u32>;
@group(1) @binding(6) var<storage, read> anim_words: array<u32>;
const FRAME_SOLID: u32 = 0x10000u;
// The chunk drawn: its first cell in the map's storage and its size in cells (`at`), and how
// many cells the layer's pictures reach past their own, right and up (`reach`). The index
// texture holds the chunk's cells after `reach.x` columns of the cells left of it, and above
// `reach.y` rows of those below it, so that a picture reaching in from there is drawn too. A
// fragment of a cell outside the chunk is another chunk's, where the scissor's margin
// overlaps it.
struct TileChunk { at: vec4u, reach: vec4u };
@group(1) @binding(7) var<uniform> tile_chunk: TileChunk;

const FLIP_H: u32 = 0x80000000u;
const FLIP_V: u32 = 0x40000000u;
const FLIP_D: u32 = 0x20000000u;
const SOLID: u32 = 0x10000000u;
const HAS_AUX: u32 = 0x10000u; // in SpriteInfo.page, above the page number

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4f(p * 2.0 - 1.0, tm.depth, 1.0);
}

struct GBuffer {
    @location(0) albedo: vec4f,
    @location(1) normal: vec4f,
    @location(2) material: vec4f,
};

// One pixel of a tile: what a material is given (SPEC 10.3), and whether the pixel is
// ground (a solid tile), which wet ground reads.
struct TilePx { m: MaterialIn, ground: bool };

// The tile a cell shows now, and whether it is solid: an animated tile shows the frame for the
// tiles' clock (the bits of `g.params3.w`: ms, `Renderer::set_tile_clock`), which is the one
// collision sees, so it is solid by that frame as collision is.
fn shown_tile(v: u32, scenery: bool) -> vec2u {
    var id = v & 0xffffu;
    var solid = (v & SOLID) != 0u && !scenery;
    if (id - 1u < arrayLength(&anim_index)) {
        let at = anim_index[id - 1u];
        if (at != 0u) {
            let total = anim_words[at - 1u];
            let n = anim_words[at];
            let t = bitcast<u32>(g.params3.w) % total;
            var frame = anim_words[at + 1u];
            for (var k = 0u; k < n; k++) {
                frame = anim_words[at + 1u + k * 2u];
                if (t < anim_words[at + 2u + k * 2u]) { break; }
            }
            id = (frame & 0xffffu) + 1u;
            solid = solid || ((frame & FRAME_SOLID) != 0u && !scenery);
        }
    }
    return vec2u(id, select(0u, 1u, solid));
}

// The tile pixel under a fragment; one with no tile, or a clear texel, is discarded here.
fn tile_in(pos: vec4f) -> TilePx {
    // A layer with parallax scrolls by its share of the camera, rounded to whole pixels as
    // a sprite layer's scroll is; such a layer is scenery, and neither collides nor casts
    // shadows.
    let zoom = max(g.view.x, 1e-4);
    let snap = g.view.y > 0.5;
    let origin_l = select(g.origin * tm.parallax, floor(g.origin * tm.parallax + 0.5), snap);
    let w = floor(pos.xy / zoom + origin_l - tm.origin);
    let scenery = any(tm.parallax != vec2f(1.0));
    let cell = vec2i(floor(w / tm.tile));
    let in_chunk = cell - vec2i(tile_chunk.at.xy);
    if (any(in_chunk < vec2i(0)) || any(in_chunk >= vec2i(tile_chunk.at.zw))) { discard; }
    // Partial opacity is a dither, as a sprite's is; the pattern moves with the layer.
    let opacity = tm.opacity * tm.tint.a;
    if (opacity < 1.0 && opacity <= bayer4(vec2i(w))) { discard; }

    // A tile's picture sits on its cell's bottom-left corner, as Tiled draws it: a picture
    // smaller than the cell leaves the rest clear, a larger one reaches over the cells above
    // it and to its right. A diagonal flip shows it on its side, so the shape on screen is
    // its size turned. Tiled draws rows top to bottom, each left to right, so of the
    // pictures over this pixel the one from the lowest row wins, and in it the rightmost:
    // the cells are tried in that order, and the first opaque texel is the one shown.
    let ts = vec2i(tm.tile);
    let reach = vec2i(tile_chunk.reach.xy);
    for (var dy = reach.y; dy >= 0; dy--) {
        for (var dx = 0; dx <= reach.x; dx++) {
            let near = in_chunk + vec2i(-dx, dy);
            let v = textureLoad(index_t, near + vec2i(reach.x, 0), 0).r;
            if ((v & 0xffffu) == 0u) { continue; }
            let tile = shown_tile(v, scenery || tm.collides == 0.0);
            let info = sprites[tile.x - 1u];
            let ss = vec2i(i32(info.wh & 0xffffu), i32(info.wh >> 16u));
            let shown = select(ss, ss.yx, (v & FLIP_D) != 0u);
            var local = vec2i(w) - (cell + vec2i(-dx, dy)) * ts + vec2i(0, shown.y - ts.y);
            if (any(local < vec2i(0)) || any(local >= shown)) { continue; }
            if ((v & FLIP_H) != 0u) { local.x = shown.x - 1 - local.x; }
            if ((v & FLIP_V) != 0u) { local.y = shown.y - 1 - local.y; }
            if ((v & FLIP_D) != 0u) { local = local.yx; }
            let at = vec2i(i32(info.xy & 0xffffu), i32(info.xy >> 16u)) + local;
            let texel = textureLoad(atlas, at, i32(info.page & 0xffffu), 0);
            if (texel.a < 0.5) { continue; }
            let straight = vec4f(texel.rgb / max(texel.a, 1e-5), texel.a);
            return tile_px(pos, w, v, tile.y != 0u, scenery, info, at, local, ss, straight);
        }
    }
    discard;
    var none: TilePx;
    return none;
}

// The colour multiplied by the layer's tint in sRGB, as Tiled multiplies the bytes, and back
// to linear.
fn tinted_srgb(c: vec3f) -> vec3f {
    if (all(tm.tint.rgb == vec3f(1.0))) { return c; }
    let s = select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308)) * tm.tint.rgb;
    return select(pow((s + 0.055) / 1.055, vec3f(2.4)), s / 12.92, s <= vec3f(0.04045));
}

// What a material is given for the texel `at` of a tile's picture, from cell value `v`.
fn tile_px(pos: vec4f, w: vec2f, v: u32, solid: bool, scenery: bool, info: SpriteInfo, at: vec2i, local: vec2i, ss: vec2i, texel: vec4f) -> TilePx {
    var m: MaterialIn;
    m.texel = texel;
    m.aux = vec4f(0.5, 0.5, 0.0, 0.0);
    m.normal = vec2f(0.5);
    m.emissive = 0.0;
    m.occluder = select(0.0, 1.0, solid);
    m.gloss = 0.0;
    if ((info.page & HAS_AUX) != 0u) {
        let a = textureLoad(aux_atlas, at, i32(info.page & 0xffffu), 0);
        m.aux = a;
        // Turn the painted normal with the tile: undo the flips in the opposite order.
        // Flat is 128, so a component is mirrored around 128/255.
        m.normal = a.rg;
        if ((v & FLIP_D) != 0u) { m.normal = m.normal.yx; }
        if ((v & FLIP_V) != 0u) { m.normal.y = 256.0 / 255.0 - m.normal.y; }
        if ((v & FLIP_H) != 0u) { m.normal.x = 256.0 / 255.0 - m.normal.x; }
        m.emissive = a.b;
        let raw_a = u32(round(a.a * 255.0));
        let occ = f32((raw_a & 128u) != 0u);
        m.occluder = max(m.occluder, select(occ, 0.0, scenery));
        m.gloss = f32(raw_a & 127u) / 127.0;
    }

    // A colour cycle (SPEC 9.15) moves the texel's colour, before the paint, and its glow with it.
    m.world = w + tm.origin;
    let c = cycled(texel.rgb, vec2i(floor(m.world)));
    m.color = tinted_srgb(c.color);
    m.emissive *= c.glow;
    if (tm.paint > 0.0) { m.color = painted(m.color, u32(tm.paint), world_px(pos.xy)); }
    m.local = local;
    m.size = ss;
    m.time = g.time;
    m.lit = true;
    return TilePx(m, solid);
}

// Writes what the standard look or a material gave to the scene buffers.
fn tile_out(t: TilePx, m: MaterialOut) -> GBuffer {
    var out: GBuffer;
    out.albedo = vec4f(m.albedo, 1.0);
    out.normal = vec4f(m.normal, select(0.0, 1.0, t.ground), clamp(m.gloss, 0.0, 1.0)); // b = ground, a = gloss
    out.material = vec4f(m.emissive, m.occluder, select(0.0, 1.0, m.lit), 1.0);
    return out;
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> GBuffer {
    let t = tile_in(pos);
    return tile_out(t, standard(t.m));
}
