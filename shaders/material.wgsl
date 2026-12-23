// Custom materials (SPEC 10.3): what a material is given for one pixel of a sprite or a tile,
// and what it gives back. The sprite and tile shaders build a `MaterialIn` for each pixel
// they draw, pass it to `standard` (the engine's own look) or to a game's
// `fn material(in: MaterialIn) -> MaterialOut`, and write the result to the scene buffers.

struct MaterialIn {
    color: vec3f,   // the colour the engine draws here, linear: the texel after the palette swap, colour cycle, tint, flash and paint
    texel: vec4f,   // the texel itself, as the atlas holds it (linear colour, alpha)
    aux: vec4f,     // its aux data (SPEC 8.5): rg the normal, b emissive, a 1-bit occluder (bit 7) + 7-bit gloss (bits 0..6); (0.5, 0.5, 0, 0) without
    world: vec2f,   // the pixel in the world, in whole pixels (in the layer's own coordinates when it has parallax)
    local: vec2i,   // the texel within the sprite or tile, from its top-left
    size: vec2i,    // the sprite's or tile's size in pixels
    time: f32,      // seconds of game time
    // What the engine would write here:
    normal: vec2f,  // the normal, 0.5 flat; x points right, y down the screen
    emissive: f32,  // how strongly it glows
    occluder: f32,  // 1 where it blocks light
    lit: bool,      // whether light falls on it
    gloss: f32,     // specular gloss 0..1, written to normal.a
};

struct MaterialOut {
    albedo: vec3f,  // linear colour
    normal: vec2f,
    emissive: f32,
    occluder: f32,
    lit: bool,
    gloss: f32,
};

// What the engine draws without a material.
fn standard(in: MaterialIn) -> MaterialOut {
    return MaterialOut(in.color, in.normal, in.emissive, in.occluder, in.lit, in.gloss);
}
