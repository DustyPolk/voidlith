// Foresight's film (SPEC.md section 6): which pixels of a frame are the held present, which
// the film's future, and which the bar that says how far the film has played. The quantizer
// and the composite read it; nothing here draws.

// One byte for each internal pixel, in a frame that shows a film (`g.film.x` is 2). The
// binding is `film::MARKS_BINDING` in Rust.
@group(1) @binding(10) var film_marks_t: texture_2d<u32>;

// No film, or a pixel the film changed: drawn as it is in any frame.
const FILM_AS_EVER: u32 = 0u;
// The held present: drawn in the present's palette, or in the cold tint without one.
const FILM_PRESENT: u32 = 1u;
const FILM_BAR_DARK: u32 = 2u;
const FILM_BAR_LIGHT: u32 = 3u;

fn film_mark(p: vec2i) -> u32 {
    if (g.film.x < 0.5) { return FILM_AS_EVER; }
    if (g.film.x < 1.5) { return FILM_PRESENT; }
    return textureLoad(film_marks_t, p, 0).r;
}

// The palette slot of the held present, and whether the game named one.
fn film_palette() -> u32 {
    return u32(max(g.film.y, 1.0)) - 1u;
}
fn film_has_palette() -> bool {
    return g.film.y > 0.5;
}

// The cold tint, for a held present with no palette of its own: a blue-grey of the pixel's
// lightness, most blue in the mid tones, and never brighter than a pale grey, so that what
// the film changed is the brightest and the only warm thing in the picture.
fn film_cold(c: vec3f) -> vec3f {
    let l = min(oklab(c).x, 0.667);
    let chroma = 22.0 * l * l * l * exp(-7.9 * l);
    return max(oklab_to_linear(vec3f(l, 0.122 * chroma, -0.993 * chroma)), vec3f(0.0));
}
