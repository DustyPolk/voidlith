// GPU SDF Fog of War pass (Pass 9d, ADR-0003).
// Evaluates up to 8 live SDF sight viewers (circles and directional cones) against the
// Jump-Flood `sdf` texture and combines them with the optional `128 x 128` CPU explored
// `FogMap`, MRT-writing fog-shaded HDR colour to `lit[1]` and the `R8Unorm` mask to `fog`.

struct FogViewer {
    pos_rad_soft: vec4f, // xy world pos, z radius (px), w effective soft edge (px)
    dir_angle: vec4f,    // xy normalized facing dir, z half_angle (rad), w unused
};

struct FogUniform {
    unexplored_color: vec4f,    // rgb linear unexplored colour
    explored_tint_desat: vec4f, // rgb linear explored tint, a desaturation (0..1)
    params: vec4f,              // x penetration (px), y default soft_edge (px), z has_map (0/1), w map_cell_size
    map_origin: vec4f,          // xy world origin of FogMap cell (0, 0)
    counts: vec4u,              // x viewer_count (0..=8)
    viewers: array<FogViewer, 8>,
};

@group(1) @binding(0) var<uniform> u: FogUniform;
@group(1) @binding(1) var lit_t: texture_2d<f32>;
@group(1) @binding(2) var sdf_t: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;
@group(1) @binding(4) var fog_map_t: texture_2d<f32>;

struct FogOut {
    @location(0) lit: vec4f,
    @location(1) mask: vec4f,
};

// Sphere-traces from viewer `vp` to fragment `px` (both in internal pixel coordinates) through
// `sdf_t` (positive outside solids, negative inside solids). Open pixels behind any solid wall
// are strictly occluded; solid pixels on the front face of a blocking wall remain visible up to
// `u.params.x` (`penetration`) pixels deep.
fn sdf_visibility(vp: vec2f, px: vec2f, here_d: f32) -> f32 {
    let to = px - vp;
    let dist = length(to);
    let pen = u.params.x;
    if (here_d <= 0.0) {
        if (pen <= 0.0 || -here_d > pen + 1.0) {
            return 0.0;
        }
    }
    if (dist < 0.5) {
        return 1.0;
    }
    let dir = to / dist;
    var t = 0.5;
    if (any(vp < vec2f(0.0)) || any(vp >= g.internal)) {
        var tmin = vec2f(-1e9, -1e9);
        if (abs(dir.x) > 1e-5) {
            let a = (0.5 - vp.x) / dir.x;
            let b = (g.internal.x - 0.5 - vp.x) / dir.x;
            tmin.x = min(a, b);
        }
        if (abs(dir.y) > 1e-5) {
            let a = (0.5 - vp.y) / dir.y;
            let b = (g.internal.y - 0.5 - vp.y) / dir.y;
            tmin.y = min(a, b);
        }
        t = max(0.5, max(tmin.x, tmin.y));
    }
    for (var i = 0; i < 96; i++) {
        if (t >= dist) {
            break;
        }
        let sp = vp + dir * t;
        let uv = clamp(sp / g.internal, vec2f(0.0), vec2f(1.0));
        let d = textureSampleLevel(sdf_t, samp, uv, 0.0).r;
        if (d <= 0.0) {
            if (here_d > 0.0 || pen <= 0.0) {
                return 0.0;
            }
            let rem = dist - t;
            if (rem > pen) {
                return 0.0;
            }
            // Reject a second solid separated by an open air gap behind the first blocking wall.
            if (rem > 2.0) {
                let q1_uv = clamp((vp + dir * (t + rem * 0.25)) / g.internal, vec2f(0.0), vec2f(1.0));
                let q2_uv = clamp((vp + dir * (t + rem * 0.50)) / g.internal, vec2f(0.0), vec2f(1.0));
                let q3_uv = clamp((vp + dir * (t + rem * 0.75)) / g.internal, vec2f(0.0), vec2f(1.0));
                if (textureSampleLevel(sdf_t, samp, q1_uv, 0.0).r > 0.5
                    || textureSampleLevel(sdf_t, samp, q2_uv, 0.0).r > 0.5
                    || textureSampleLevel(sdf_t, samp, q3_uv, 0.0).r > 0.5)
                {
                    return 0.0;
                }
            }
            let fade_start = max(pen - 2.0, pen * 0.5);
            if (pen > fade_start + 0.001) {
                return 1.0 - smoothstep(fade_start, pen, rem);
            }
            return 1.0;
        }
        t += max(d, 0.5);
    }
    if (t < dist) {
        return 0.0;
    }
    return 1.0;
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> FogOut {
    let p = vec2i(pos.xy);
    let px = vec2f(p) + 0.5;
    let world_pos = g.origin + px;
    let here_d = textureLoad(sdf_t, p, 0).r;

    var vis = 0.0;
    let count = min(u.counts.x, 8u);
    for (var i = 0u; i < count; i++) {
        let v = u.viewers[i];
        let v_pos = v.pos_rad_soft.xy;
        let radius = v.pos_rad_soft.z;
        let soft = v.pos_rad_soft.w;
        let delta = world_pos - v_pos;
        let dist = length(delta);
        if (dist > radius) {
            continue;
        }

        var dist_vis = 1.0;
        if (soft > 0.001) {
            dist_vis = 1.0 - smoothstep(max(radius - soft, 0.0), radius, dist);
        } else {
            dist_vis = select(0.0, 1.0, dist <= radius);
        }
        if (dist_vis <= vis) {
            continue;
        }

        var cone_vis = 1.0;
        let half_angle = v.dir_angle.z;
        if (half_angle < 3.14149 && dist > 0.5) {
            let dir_to_px = delta / dist;
            let angle = acos(clamp(dot(dir_to_px, v.dir_angle.xy), -1.0, 1.0));
            if (angle >= half_angle) {
                continue;
            }
            let feather = min(0.08, half_angle);
            if (feather > 0.001) {
                cone_vis = 1.0 - smoothstep(max(half_angle - feather, 0.0), half_angle, angle);
            }
        }
        let potential = dist_vis * cone_vis;
        if (potential <= vis) {
            continue;
        }

        let ray_vis = sdf_visibility(v_pos - g.origin, px, here_d);
        vis = max(vis, potential * ray_vis);
        if (vis >= 0.999) {
            vis = 1.0;
            break;
        }
    }

    var explored = 0.0;
    if (u.params.z > 0.5) {
        let cell = vec2i(floor((world_pos - u.map_origin.xy) / u.params.w));
        let map_dims = vec2i(textureDimensions(fog_map_t));
        if (cell.x >= 0 && cell.y >= 0 && cell.x < map_dims.x && cell.y < map_dims.y) {
            explored = textureLoad(fog_map_t, cell, 0).r;
        }
    }

    let cur = textureLoad(lit_t, p, 0).rgb;
    let lum = dot(cur, vec3f(0.2126, 0.7152, 0.0722));
    let explored_col = mix(cur, vec3f(lum), u.explored_tint_desat.a) * u.explored_tint_desat.rgb;
    let base = mix(u.unexplored_color.rgb, explored_col, explored);

    var out: FogOut;
    out.lit = vec4f(mix(base, cur, vis), 1.0);
    out.mask = vec4f(max(vis, explored * 0.5), 0.0, 0.0, 1.0);
    return out;
}
