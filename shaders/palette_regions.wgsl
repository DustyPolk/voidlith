// Shared world-space palette region resolution (T4/T5).
// Included by both `composite.wgsl` and `quantize.wgsl` so ramp-aware lighting and
// quantization evaluate the exact same sprite-mask, analytic SDF, feather, and rim math.

struct PaletteRegion {
    shape: vec4f,   // circle: (cx, cy, radius, 0); rect: (min_x, min_y, max_x, max_y)
    params: vec4f,  // x = kind (0 circle, 1 rect), y = palette_id (0..7, or <0 keep), z = feather px, w = has_rim
    rim: vec4f,     // linear rim RGB + alpha
};

struct PaletteRegionsU {
    header: vec4u,  // x = region_count, y = mask_active (0 or 1)
    regions: array<PaletteRegion, 32>,
};

@group(1) @binding(6) var<uniform> palette_regions: PaletteRegionsU;
@group(1) @binding(7) var pmask_t: texture_2d<u32>;

struct PaletteHit {
    pid: u32,
    on_rim: bool,
    rim_rgb: vec3f,
    // The pixel is the held present of Foresight's film and takes the cold tint (film.wgsl).
    cold: bool,
};

// Resolves the winning palette slot and optional 1 px perimeter rim at internal pixel `p` / `pos`.
// Fast-paths immediately to `pid = 0` when no regions or sprite masks are active.
// Precedence: sprite mask (`pmask_t` when `mask_active != 0`) first, then analytic regions `0..count` (last wins).
// The held present of Foresight's film (SPEC.md section 6) is what they all override: its own
// palette, or the cold tint, where no mask or region chose a palette.
fn resolve_palette_region(p: vec2i, pos: vec2f) -> PaletteHit {
    var hit = PaletteHit(0u, false, vec3f(0.0), false);
    if (film_mark(p) == FILM_PRESENT) {
        hit.pid = film_palette();
        hit.cold = !film_has_palette();
    }
    let count = palette_regions.header.x;
    let mask_active = palette_regions.header.y;
    if (count == 0u && mask_active == 0u) {
        return hit;
    }
    if (mask_active != 0u) {
        let mask_id = textureLoad(pmask_t, p, 0).r;
        if (mask_id > 0u && mask_id < 8u) {
            hit.pid = mask_id;
            hit.cold = false;
        }
    }
    if (count == 0u) {
        return hit;
    }
    let wp = pos + g.origin;
    let wpi = world_px(pos);
    let n = min(count, 32u);
    for (var i = 0u; i < n; i++) {
        let r = palette_regions.regions[i];
        var sd = 1e9;
        if (r.params.x < 0.5) {
            if (r.shape.z <= 0.0) { continue; }
            sd = length(wp - r.shape.xy) - r.shape.z;
        } else {
            let h = (r.shape.zw - r.shape.xy) * 0.5;
            if (h.x <= 0.0 || h.y <= 0.0) { continue; }
            let c = (r.shape.xy + r.shape.zw) * 0.5;
            let q = abs(wp - c) - h;
            sd = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0);
        }
        let feather = r.params.z;
        let inside = sd <= 0.0 || (feather > 0.0 && sd < feather && (1.0 - sd / feather) > bayer4(wpi));
        if (inside) {
            let rpid = i32(round(r.params.y));
            if (rpid >= 0 && rpid < 8) {
                hit.pid = u32(rpid);
                hit.on_rim = false;
                hit.cold = false;
            }
        }
        if (r.params.w > 0.5 && abs(sd) <= 0.75) {
            hit.on_rim = true;
            hit.rim_rgb = r.rim.rgb;
        }
    }
    return hit;
}
