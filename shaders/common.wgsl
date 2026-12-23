// Shared by every pass. Prepended to each shader file at load time.

struct Globals {
    origin: vec2f,     // world position of internal pixel (0, 0)
    internal: vec2f,   // internal target size in pixels
    virt: vec2f,       // visible size in pixels
    cam_frac: vec2f,   // sub-pixel camera remainder, applied only by the upscale
    guard: f32,
    time: f32,         // seconds of simulated time
    tick: f32,         // the world's tick (Time::world_ticks) as the gusts read it
    alpha: f32,        // fraction of a tick since the last update
    ambient: vec4f,
    sky_top: vec4f,
    sky_bottom: vec4f,
    params: vec4f,     // x lighting on, y emissive scale, z light bands, w penetration px
    params2: vec4f,    // x quantize on, y dither strength, z far-pair penalty
    params3: vec4f,    // x bloom threshold, y bloom strength, z ramp-aware lighting 0..1, w animated tiles' ms (bitcast to u32)
    wind: vec4f,       // xy the wind in pixels a tick, z gust 0..1, w gust band width in pixels
    wind2: vec4f,      // x gust bands' speed in widths a tick, y dither pattern (0 Bayer4, 1 Bayer2, 2 Bayer8, 3 BlueNoise, 4 Custom), z dither anchor (0 World, 1 Screen), w 1 for Clean Rotation
    wet: vec4f,        // x wetness 0..1 (0 off), y soak depth in pixels, z darkening at full wetness, w 1 to mirror
    trans: vec4f,      // a transition (SPEC 9.10): x brightness 0..1, y mosaic block px, z wipe (0 none, 1 dither, 2 circle, 3 mask), w wipe progress
    trans2: vec4f,     // xy the circle wipe's centre in internal pixels, z its radius when open
    trans3: vec4f,     // rgb the colour a wipe covers with, linear
    ambient2: vec4f,   // rgb the ambient light at the bottom of the view; w 1 for a gradient
    spec: vec4f,       // x specular strength, y shininess (2..128), z rim strength, w wet ground gloss
    ao: vec4f,         // x Cavity AO strength (0..1, 0 off), y radius px (1..32), zw directional pixel bias
    film: vec4f,       // Foresight's film (SPEC 6): x 0 none, 1 the held present alone, 2 a film by its marks; y 1 + the present's palette slot, 0 for the cold tint
    view: vec4f,       // x camera zoom, y pixel_snap (1/0), z default_filter_nearest (1/0), w atlas_page_size
};
@group(0) @binding(0) var<uniform> g: Globals;

// The ambient light at internal row `y`: flat, or a gradient from the top of the view to
// its bottom (SPEC 9.4).
fn ambient_at(y: f32) -> vec3f {
    if (g.ambient2.w < 0.5) { return g.ambient.rgb; }
    return mix(g.ambient.rgb, g.ambient2.rgb, clamp((y - g.guard) / g.virt.y, 0.0, 1.0));
}

// 4x4 ordered dither threshold in (0, 1).
fn bayer4(p: vec2i) -> f32 {
    var m = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0);
    let i = (p.x & 3) + (p.y & 3) * 4;
    return (m[i] + 0.5) / 16.0;
}

fn hash21(p: vec2f) -> f32 {
    var q = fract(p * vec2f(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

// Brings an HDR colour into 0..1. Very bright light rolls off towards white instead of
// clamping per channel.
fn soft_clip(hdr: vec3f) -> vec3f {
    var c = hdr;
    let peak = max(c.r, max(c.g, c.b));
    if (peak > 1.0) { c = mix(c / peak, vec3f(1.0), clamp((peak - 1.0) * 0.35, 0.0, 1.0)); }
    return clamp(c, vec3f(0.0), vec3f(1.0));
}

// Linear RGB to OKLab, a colour space in which distance matches how different two colours look.
fn oklab(c: vec3f) -> vec3f {
    let lms = pow(vec3f(
        0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b,
        0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b,
        0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b), vec3f(1.0 / 3.0));
    return vec3f(
        0.2104542553 * lms.x + 0.7936177850 * lms.y - 0.0040720468 * lms.z,
        1.9779984951 * lms.x - 2.4285922050 * lms.y + 0.4505937099 * lms.z,
        0.0259040371 * lms.x + 0.7827717662 * lms.y - 0.8086757660 * lms.z);
}

// And back. Colours outside what RGB can show come out with a channel below zero; the caller clamps.
fn oklab_to_linear(c: vec3f) -> vec3f {
    let l = c.x + 0.3963377774 * c.y + 0.2158037573 * c.z;
    let m = c.x - 0.1055613458 * c.y - 0.0638541728 * c.z;
    let s = c.x - 0.0894841775 * c.y - 1.2914855480 * c.z;
    let lms = vec3f(l * l * l, m * m * m, s * s * s);
    return vec3f(
        4.0767416621 * lms.x - 3.3077115913 * lms.y + 0.2309699292 * lms.z,
        -1.2684380046 * lms.x + 2.6097574011 * lms.y - 0.3413193965 * lms.z,
        -0.0041960863 * lms.x - 0.7034186147 * lms.y + 1.7076147010 * lms.z);
}

// The gusts: value noise over an integer hash, the same as `weather::wind_at` in Rust.
fn wind_hash(i: i32) -> f32 {
    var x = bitcast<u32>(i) * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    x = (x >> 22u) ^ x;
    return f32(x >> 8u) / 16777216.0;
}
fn wind_noise(u: f32) -> f32 {
    let i = floor(u);
    let f = u - i;
    let s = f * f * (3.0 - 2.0 * f);
    let a = wind_hash(i32(i));
    let b = wind_hash(i32(i) + 1);
    return a + (b - a) * s;
}
// The wind at world x: the mean wind, varied by bands that travel with it, `part` of a tick
// after the world's tick.
fn wind_after(x: f32, part: f32) -> vec2f {
    let w = g.wind.xy;
    if (w.x == 0.0 && w.y == 0.0) { return vec2f(0.0); }
    let speed = g.wind2.x * sign(w.x);
    let u = x / max(g.wind.w, 1.0) - g.tick * speed - part * speed;
    return w * (1.0 + g.wind.z * (2.0 * wind_noise(u) - 1.0));
}
fn wind_at(x: f32) -> vec2f {
    return wind_after(x, 0.0);
}
// The wind as drawn: between ticks too, so what sways moves on every frame and not in steps
// of a tick, whatever the display's rate.
fn drawn_wind_at(x: f32) -> vec2f {
    return wind_after(x, g.alpha);
}

// World pixel under an internal-target fragment.
fn world_px(frag: vec2f) -> vec2i {
    return vec2i(floor(frag + g.origin));
}

@vertex
fn fullscreen_vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}
