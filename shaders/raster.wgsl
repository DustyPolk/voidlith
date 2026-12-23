// Per-row raster effects (SPEC.md section 9.9): whole-pixel horizontal shifts,
// optional mirrored source rows, and linear RGB colour multipliers applied in
// low-res HDR before quantization (Rule R2).

struct RasterRow {
    tint_shift: vec4f, // rgb = linear colour multiplier, w = horizontal shift in pixels
    src_pad: vec4f,    // x = internal source row override (< 0.0 => identity), yzw = unused
};

@group(1) @binding(0) var lit_t: texture_2d<f32>;
@group(1) @binding(1) var<storage, read> rows: array<RasterRow>;

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let dims = vec2i(textureDimensions(lit_t));
    let p = clamp(vec2i(floor(pos.xy)), vec2i(0), dims - 1);
    let min_row = clamp(i32(g.guard), 0, dims.y - 1);
    let max_row = clamp(i32(g.guard) + max(i32(g.virt.y) - 1, 0), min_row, dims.y - 1);
    let row = rows[u32(clamp(p.y, min_row, max_row))];
    let shift = i32(round(row.tint_shift.w));
    let src_x = clamp(p.x - shift, 0, dims.x - 1);
    var src_y = p.y;
    if (row.src_pad.x >= 0.0) {
        src_y = clamp(i32(round(row.src_pad.x)), 0, dims.y - 1);
    }
    let c = textureLoad(lit_t, vec2i(src_x, src_y), 0);
    return vec4f(c.rgb * row.tint_shift.rgb, c.a);
}
