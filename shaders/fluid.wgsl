// The fluid (SPEC.md section 12): a grid at internal resolution or half,
// stepped by fragment passes. Velocity is in cells a tick; dye holds density, temperature
// and two free channels. Cells inside an occluder (the distance field below half a pixel)
// are obstacles: nothing flows into them. The advection keeps no flow and no dye in a cell
// of terrain liquid, and the liquid's own flow carries the fluid beside it. In a time bubble
//  each cell's step is scaled by the rate where it is.

// A time bubble (src/bubbles.rs): in `a` a circle's centre and radius, or a rectangle's
// corners; in `b`, 0 for a circle or 1 for a rectangle, then the rate.
struct Bubble {
    a: vec4f,
    b: vec4f,
};

struct FluidU {
    size: vec2f,       // the grid in cells
    scale: f32,        // internal pixels a cell: 1 or 2
    dt: f32,           // ticks a step: 1
    shift: vec2f,      // cells the camera moved by: the content moves the other way
    buoyancy: f32,     // upward push a tick for each unit of temperature
    keep_dye: f32,     // share of the dye kept each step
    keep_vel: f32,     // share of the velocity kept each step
    splats: u32,       // how many splats this frame
    wind: f32,
    liquid_push: f32,  // share of the way to the terrain liquid's speed a step
    // Splats, two vec4 each: x, y (cells), radius (cells), kind (0 a push, 1 dye, 2 a burst);
    // then the push's velocity in cells a tick in xy, the dye to add in xyzw, or the burst's
    // speed in x.
    splat: array<vec4f, 64>,
    origin: vec2f,     // the world point at the grid's top-left corner
    bubble_count: u32, // how many time bubbles; 0, and every cell runs at 1
    _pad2: u32,
    bubbles: array<Bubble, 16>,
};
@group(1) @binding(0) var<uniform> u: FluidU;
@group(1) @binding(1) var vel_t: texture_2d<f32>;
@group(1) @binding(2) var dye_t: texture_2d<f32>;
@group(1) @binding(3) var pressure_t: texture_2d<f32>;
@group(1) @binding(4) var sdf_t: texture_2d<f32>;

// A group's bindings count from 0 with no gap: the prebuilt SPIR-V keeps the numbers
// written here, and the Vulkan backend numbers a layout's bindings in order.
struct TerrainTable {
    see_through: array<vec4f, 16>,
    phase_mark: array<vec4f, 16>,
    skipped: array<vec4f, 256>,
    flame: array<vec4f, 64>,
};
struct TerrainU {
    origin: vec2f,
    size: vec2f,
    skipped: array<vec4f, 2>,
    flame_feed: vec4f,
};
@group(2) @binding(0) var terrain_mat: texture_2d<u32>;
@group(2) @binding(1) var<uniform> terrain_tab: TerrainTable;
@group(2) @binding(2) var<uniform> terrain_u: TerrainU;
// Where the terrain's liquid went in the last tick: for each region of 16 by 16 terrain
// pixels, the sum of its pixels' steps in pixels, in xy, and how many steps, in z.
@group(2) @binding(3) var terrain_flow: texture_2d<i32>;

fn cell(pos: vec4f) -> vec2i {
    return vec2i(pos.xy);
}

fn inside(c: vec2i) -> bool {
    return all(c >= vec2i(0)) && all(c < vec2i(u.size));
}

// Whether a cell is an obstacle: its middle pixel in the internal image is in an occluder.
fn solid(c: vec2i) -> bool {
    if (!inside(c)) { return false; }
    let px = vec2i((vec2f(c) + 0.5) * u.scale);
    return textureLoad(sdf_t, px, 0).r < 0.5;
}

// A field read with bilinear weights at a point in cells (cell centres at i + 0.5). Beyond
// the grid it is zero: what leaves the grid is lost.
fn bilinear(t: texture_2d<f32>, q: vec2f) -> vec4f {
    let p = q - 0.5;
    let i = vec2i(floor(p));
    let f = p - floor(p);
    var s = vec4f(0.0);
    for (var k = 0; k < 4; k++) {
        let o = vec2i(k & 1, k >> 1);
        let c = i + o;
        let w = select(1.0 - f.x, f.x, o.x == 1) * select(1.0 - f.y, f.y, o.y == 1);
        if (inside(c)) { s += textureLoad(t, c, 0) * w; }
    }
    return s;
}

// How fast time runs at a cell's middle: 1 outside every bubble, and where bubbles overlap the
// product of their rates, at most 4. `Bubbles::rate_at` in Rust, and `rate_at` in
// particle_sim.wgsl, are the same.
fn rate(c: vec2i) -> f32 {
    if (u.bubble_count == 0u) { return 1.0; }
    let p = u.origin + (vec2f(c) + 0.5) * u.scale;
    var r = 1.0;
    for (var i = 0u; i < u.bubble_count; i++) {
        let b = u.bubbles[i];
        let d = p - b.a.xy;
        let inside = select(dot(d, d) <= b.a.z * b.a.z, all(p >= b.a.xy) && all(p <= b.a.zw), b.b.x > 0.5);
        if (inside) { r *= b.b.y; }
    }
    return min(r, 4.0);
}

// The share of a field kept over `r` steps, from `keep` a step; exactly `keep` at 1.
fn kept(keep: f32, r: f32) -> f32 {
    return select(pow(keep, r), keep, r == 1.0);
}

fn load(t: texture_2d<f32>, c: vec2i) -> vec4f {
    if (!inside(c)) { return vec4f(0.0); }
    return textureLoad(t, c, 0);
}

const EMPTY_OR_ROCK: u32 = 0u;

fn material_at(px: vec2i) -> u32 {
    let q = vec2i(floor(vec2f(px) + 0.5 + u.origin - terrain_u.origin));
    if (any(q < vec2i(0)) || any(q >= vec2i(terrain_u.size))) { return EMPTY_OR_ROCK; }
    return min(textureLoad(terrain_mat, q, 0).r, 63u);
}

fn air(px: vec2i) -> bool {
    if (any(px < vec2i(0)) || any(px >= vec2i(g.internal))) { return false; }
    return textureLoad(sdf_t, px, 0).r >= 0.5 && material_at(px) == EMPTY_OR_ROCK;
}

const LIQUID_MARK: f32 = 1.0;
const LIQUID_MARK_END: f32 = 1.5;

fn is_liquid(m: u32) -> bool {
    let mark = terrain_tab.phase_mark[m / 4u][m % 4u];
    return mark >= LIQUID_MARK && mark < LIQUID_MARK_END;
}

fn wet(c: vec2i) -> bool {
    return is_liquid(material_at(vec2i((vec2f(c) + 0.5) * u.scale)));
}

fn walled(c: vec2i) -> bool {
    return solid(c) || wet(c);
}

const FLOW_REGION: f32 = 16.0;
// Liquid that runs out along a floor can move hundreds of pixels in a step.
const LIQUID_SPEED_LIMIT: f32 = 2.0;

// The mean step of the liquid that moved into a region, in pixels.
fn region_flow(q: vec2i) -> vec2f {
    let f = textureLoad(terrain_flow, q, 0).xyz;
    if (f.z == 0) { return vec2f(0.0); }
    return vec2f(f.xy) / f32(f.z);
}

// The terrain liquid's speed at a cell's middle, in pixels a step: the mean step of the
// liquid in each region, read with bilinear weights between the regions' middles.
fn liquid_flow(c: vec2i) -> vec2f {
    let size = vec2i(textureDimensions(terrain_flow));
    let p = (u.origin + (vec2f(c) + 0.5) * u.scale - terrain_u.origin) / FLOW_REGION - 0.5;
    let i = vec2i(floor(p));
    let f = p - floor(p);
    var s = vec2f(0.0);
    for (var k = 0; k < 4; k++) {
        let o = vec2i(k & 1, k >> 1);
        let q = i + o;
        let w = select(1.0 - f.x, f.x, o.x == 1) * select(1.0 - f.y, f.y, o.y == 1);
        if (all(q >= vec2i(0)) && all(q < size)) { s += region_flow(q) * w; }
    }
    let speed = length(s);
    return select(s, s * (LIQUID_SPEED_LIMIT / speed), speed > LIQUID_SPEED_LIMIT);
}

// Moves the flow `n` along `goal`'s direction a `share` of the way to its speed, and leaves
// the flow across it alone.
fn toward_along(n: vec2f, goal: vec2f, share: f32) -> vec2f {
    let speed = length(goal);
    let along = goal / speed;
    return n + along * ((speed - dot(n, along)) * share);
}

fn over_flame(px: vec2i) -> bool {
    return terrain_tab.flame[material_at(px + vec2i(0, 1))].x > 0.0;
}

const FEED_DEPTH_THROUGH_OBSTACLES: i32 = 4;

fn lit_air_in_obstacle_cells_under(top: vec2i, pixels_a_cell: i32) -> f32 {
    var lit = 0.0;
    var px = top;
    for (var k = 0; k < FEED_DEPTH_THROUGH_OBSTACLES; k++) {
        if (!air(px) || !solid(px / pixels_a_cell)) { break; }
        if (over_flame(px)) { lit += 1.0; }
        px.y += 1;
    }
    return lit;
}

fn flame_share(c: vec2i) -> f32 {
    if (all(terrain_u.flame_feed.xy == vec2f(0.0))) { return 0.0; }
    let s = i32(u.scale);
    let over_obstacle = s > 1 && solid(c + vec2i(0, 1));
    var lit = 0.0;
    for (var i = 0; i < s; i++) {
        for (var j = 0; j < s; j++) {
            let px = c * s + vec2i(i, j);
            if (over_flame(px) && air(px)) { lit += 1.0; }
        }
        let bottom = c * s + vec2i(i, s - 1);
        if (over_obstacle && air(bottom)) { lit += lit_air_in_obstacle_cells_under(bottom + vec2i(0, 1), s); }
    }
    return lit / f32(s * s);
}

// The camera moved: the content moves the other way by `shift` cells.
@fragment
fn fs_shift_vel(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return bilinear(vel_t, pos.xy + u.shift);
}
@fragment
fn fs_shift_dye(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return bilinear(dye_t, pos.xy + u.shift);
}

// How much of splat `i` reaches a cell centre: a smooth disc.
fn splat_weight(i: u32, q: vec2f) -> f32 {
    let s = u.splat[i * 2u];
    let d = length(q - s.xy) / max(s.z, 0.5);
    return select(0.0, (1.0 - d * d) * (1.0 - d * d), d < 1.0);
}

@fragment
fn fs_splat_vel(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    var v = load(vel_t, cell(pos));
    for (var i = 0u; i < u.splats; i++) {
        let kind = u.splat[i * 2u].w;
        if (kind < 0.5) { v += vec4f(u.splat[i * 2u + 1u].xy, 0.0, 0.0) * splat_weight(i, pos.xy); }
        // A burst pushes away from its centre.
        if (kind > 1.5) {
            let away = pos.xy - u.splat[i * 2u].xy;
            v += vec4f(away / max(length(away), 0.5) * u.splat[i * 2u + 1u].x, 0.0, 0.0) * splat_weight(i, pos.xy);
        }
    }
    return v;
}
@fragment
fn fs_splat_dye(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    var d = load(dye_t, cell(pos));
    for (var i = 0u; i < u.splats; i++) {
        let kind = u.splat[i * 2u].w;
        if (kind > 0.5 && kind < 1.5) { d += u.splat[i * 2u + 1u] * splat_weight(i, pos.xy); }
    }
    return d;
}

const WIND_SPEED_LIMIT: f32 = 1e6;

fn is_finite_wind(speed: f32) -> bool {
    return speed > 0.0 && speed < WIND_SPEED_LIMIT;
}

// Advection: each cell takes what was where its flow came from, and hot dye rises. In a time
// bubble the step is `rate` ticks long: at 0.25 the flow carries a quarter as far, fades and
// rises a quarter as much, and at 0 a cell keeps what it holds. A cell's middle is read
// exactly, so a frozen cell's value does not change.
@fragment
fn fs_advect_vel(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let c = cell(pos);
    if (walled(c)) { return vec4f(0.0); }
    let r = rate(c);
    let v = load(vel_t, c).xy;
    var n = bilinear(vel_t, pos.xy - v * u.dt * r).xy * kept(u.keep_vel, r);
    n.y -= u.buoyancy * load(dye_t, c).y * u.dt * r;
    if (u.wind > 0.0 && r > 0.0) {
        let wind = wind_at(u.origin.x + (f32(c.x) + 0.5) * u.scale) / u.scale;
        if (is_finite_wind(length(wind))) {
            n = toward_along(n, wind, 1.0 - kept(1.0 - u.wind, r));
        }
    }
    if (u.liquid_push > 0.0 && r > 0.0) {
        let flow = liquid_flow(c) / u.scale;
        if (any(flow != vec2f(0.0))) {
            n = toward_along(n, flow, 1.0 - kept(1.0 - u.liquid_push, r));
        }
    }
    return vec4f(n, 0.0, 0.0);
}
@fragment
fn fs_advect_dye(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let c = cell(pos);
    if (walled(c)) { return vec4f(0.0); }
    let r = rate(c);
    let v = load(vel_t, c).xy;
    let fed = vec4f(terrain_u.flame_feed.xy, 0.0, 0.0) * (flame_share(c) * u.dt * r);
    return bilinear(dye_t, pos.xy - v * u.dt * r) * kept(u.keep_dye, r) + fed;
}

// The flow's velocity at a neighbour, as an obstacle sees it: none.
fn vel_at(c: vec2i) -> vec2f {
    if (solid(c)) { return vec2f(0.0); }
    return load(vel_t, c).xy;
}

@fragment
fn fs_divergence(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let c = cell(pos);
    if (solid(c)) { return vec4f(0.0); }
    let div = 0.5 * (vel_at(c + vec2i(1, 0)).x - vel_at(c - vec2i(1, 0)).x + vel_at(c + vec2i(0, 1)).y - vel_at(c - vec2i(0, 1)).y);
    return vec4f(div, 0.0, 0.0, 0.0);
}

@group(2) @binding(0) var div_t: texture_2d<f32>;

// A neighbour's pressure: an obstacle's is the cell's own, so no flow is pushed into it.
fn pressure_at(c: vec2i, own: f32) -> f32 {
    if (solid(c)) { return own; }
    return load(pressure_t, c).r;
}

@fragment
fn fs_jacobi(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let c = cell(pos);
    if (solid(c)) { return vec4f(0.0); }
    let own = load(pressure_t, c).r;
    let sum = pressure_at(c + vec2i(1, 0), own) + pressure_at(c - vec2i(1, 0), own) + pressure_at(c + vec2i(0, 1), own) + pressure_at(c - vec2i(0, 1), own);
    return vec4f((sum - textureLoad(div_t, c, 0).r) * 0.25, 0.0, 0.0, 0.0);
}

// The pressure keeps the flow from piling up or thinning out, at any rate above 0, so a push
// into a slow bubble does not gather there. A frozen cell is left alone: its flow waits as it
// was until the bubble goes, and the flow round it passes it like a wall that moves.
@fragment
fn fs_project(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let c = cell(pos);
    if (solid(c)) { return vec4f(0.0); }
    let own = load(pressure_t, c).r;
    let grad = 0.5 * vec2f(pressure_at(c + vec2i(1, 0), own) - pressure_at(c - vec2i(1, 0), own), pressure_at(c + vec2i(0, 1), own) - pressure_at(c - vec2i(0, 1), own));
    return vec4f(load(vel_t, c).xy - select(grad, vec2f(0.0), rate(c) == 0.0), 0.0, 0.0);
}
