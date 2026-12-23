struct Treader { x: f32, row: i32, half_width: f32, pad: u32 };

struct Footprint { pos: vec2f, swing: f32, pad: f32 };

struct MeadowUniform {
    layer: u32,
    treader_count: u32,
    footprint_count: u32,
    show_cut: u32,
    sway: f32,
    variation: f32,
    bend_radius: f32,
    part_px: f32,
    squash: f32,
    foreshorten: f32,
    squash_edge: f32,
    pad: f32,
    busy_lo: vec2f,
    busy_hi: vec2f,
    sprites: array<vec4u, 2>,
    treaders: array<Treader, 8>,
    footprints: array<Footprint, 96>,
};
@group(3) @binding(0) var<uniform> meadow: MeadowUniform;

const BODY_TAPER: f32 = 4.0;
const TUFT_VARIANT: u32 = 7u;
const TUFT_FLIP: u32 = 8u;
const TUFT_GIVE_SHIFT: u32 = 8u;
const TUFT_GIVE_MASK: u32 = 255u;
const IDENTITY_FX: u32 = 0u;
const OPAQUE_OPACITY: u32 = 255u;
const BEHIND: u32 = 1u;
const IN_FRONT: u32 = 2u;

struct TuftIn {
    @builtin(vertex_index) vi: u32,
    @location(0) base: vec2i,
    @location(1) look: u32,
};

struct GrassOut {
    @builtin(position) pos: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) rect: vec4u,
    @location(2) @interpolate(flat) page: u32,
    @location(3) @interpolate(flat) flags: u32,
    @location(4) @interpolate(flat) cut_side: u32,
    @location(5) @interpolate(flat) drawn: i32,
    @location(6) @interpolate(flat) bend: f32,
    @location(7) @interpolate(flat) paint: vec3f,
};

struct Trodden {
    push: f32,
    rows: f32,
    side: u32,
};

fn away(dx: f32) -> f32 { return select(-1.0, 1.0, dx >= 0.0); }

fn trodden(base: vec2f, row: i32, size: vec2f) -> Trodden {
    var out = Trodden(0.0, size.y, 0u);
    if (meadow.treader_count + meadow.footprint_count == 0u || any(base < meadow.busy_lo) || any(base > meadow.busy_hi)) { return out; }

    let radius = meadow.bend_radius;
    var held = 0.0;
    var rows = size.y;
    for (var i = 0u; i < min(meadow.treader_count, 8u); i++) {
        let t = meadow.treaders[i];
        let dx = base.x - t.x;
        let below = row - t.row;

        let dist = length(vec2f(max(abs(dx) - t.half_width, 0.0), f32(below) * meadow.foreshorten));
        if (dist < radius) {
            let k = 1.0 - dist / radius;
            out.push += clamp(dx / BODY_TAPER, -1.0, 1.0) * k * meadow.part_px;
            if (k > held) {
                held = k;
                out.side = select(BEHIND, IN_FRONT, below > 0);
            }
        }

        if (below > 0) {
            let gap = max(abs(dx) - t.half_width - size.x * 0.5, 0.0);
            let near = 1.0 - clamp(gap / meadow.squash_edge, 0.0, 1.0);
            let most = min(f32(below - 1) + floor(size.y * meadow.squash), size.y);
            rows = min(rows, mix(size.y, most, near));
        }
    }
    out.rows = clamp(floor(rows + 0.5), 1.0, size.y);

    var swing = 0.0;
    for (var i = 0u; i < min(meadow.footprint_count, 96u); i++) {
        let f = meadow.footprints[i];
        var d = base - f.pos;
        d.y *= meadow.foreshorten;
        let dist = length(d);
        if (dist < radius) { swing += away(d.x) * (1.0 - dist / radius) * f.swing; }
    }
    out.push += swing * (1.0 - held);
    return out;
}

@vertex
fn vs_grass(in: TuftIn) -> GrassOut {
    let layer = meadow.layer;
    let variant = in.look & TUFT_VARIANT;
    let info = sprites[meadow.sprites[variant >> 2u][variant & 3u]];
    let size = vec2f(f32(unpack_lo(info.wh)), f32(unpack_hi(info.wh)));
    let lay = layers[layer];
    let zoom = max(g.view.x, 1e-4);
    let snap = g.view.y > 0.5;
    let shift = select(g.origin * lay.xy, floor(g.origin * lay.xy + 0.5), snap);
    let left = f32(in.base.x) - floor(size.x * 0.5);

    let x0 = (left - shift.x) * zoom;
    if (x0 + (size.x + size.y) * zoom <= 0.0 || x0 - size.y * zoom >= g.internal.x) {
        var none: GrassOut;
        none.pos = vec4f(2.0, 2.0, 2.0, 1.0);
        return none;
    }

    let base = vec2f(left + size.x * 0.5, f32(in.base.y));
    let t = trodden(base, in.base.y, size);

    let give = 1.0 + meadow.variation * (f32((in.look >> TUFT_GIVE_SHIFT) & TUFT_GIVE_MASK) / 127.5 - 1.0);
    let sway = meadow.sway * (foliage_wind(base.x, in.base, meadow.variation) + foliage_push(base));
    let most = t.rows - 1.0;
    let bend = clamp(give * (sway + t.push), -most, most);

    let corner = vec2f(f32(in.vi & 1u), f32(in.vi >> 1u));
    let widen = ceil(abs(bend));
    let local = vec2f(corner.x * size.x + (corner.x * 2.0 - 1.0) * widen, corner.y * t.rows);
    let foot = (base.y - shift.y) * zoom;
    let p = vec2f(x0, foot - t.rows * zoom) + local * zoom;

    // Only the base row sets the depth: not the bend, and not the rows drawn. Half a row is
    // taken off, so a tuft based on a body's own row is behind it, and one a row lower is in
    // front, each by half a row of depth. Neither case depends on draw order or on two
    // pipelines computing equal bits.
    let depth = scene_depth(layer, lay, foot - 0.5 * zoom, 0u);

    var out: GrassOut;
    out.pos = vec4f(p.x / g.internal.x * 2.0 - 1.0, 1.0 - p.y / g.internal.y * 2.0, depth, 1.0);
    out.local = local;
    out.rect = vec4u(unpack_lo(info.xy), unpack_hi(info.xy), vec2u(size));
    out.page = info.page;
    out.flags = select(0u, FLIP_X, (in.look & TUFT_FLIP) != 0u);
    out.cut_side = select(0u, t.side, meadow.show_cut != 0u);
    out.drawn = i32(t.rows);
    out.bend = bend;
    out.paint = vec3f(shift, lay.w);
    return out;
}

@fragment
fn fs_grass(in: GrassOut) -> GBuffer {
    let tall = i32(in.rect.w);
    let span = max(in.drawn - 1, 1);
    let up = in.drawn - 1 - clamp(i32(floor(in.local.y)), 0, in.drawn - 1);
    let art_up = (up * (tall - 1) + span / 2) / span;

    let shift = whole(in.bend * (f32(up) / f32(span)));
    let texel = vec2i(i32(floor(in.local.x)) - shift, tall - 1 - art_up);

    var s: VsOut;
    s.pos = in.pos;
    s.rect = in.rect;
    s.info4 = vec4u(in.page | FILTER_NEAREST, IDENTITY_FX, in.flags, OPAQUE_OPACITY);
    s.local = vec2f(texel) + 0.5;
    s.paint = in.paint;
    var m = standard(sprite_in(s));
    if (in.cut_side != 0u) {
        m.albedo = mix(m.albedo, select(vec3f(0.1, 0.35, 1.0), vec3f(1.0, 0.45, 0.05), in.cut_side == IN_FRONT), 0.65);
        m.lit = false;
    }
    return sprite_out(s, m);
}
