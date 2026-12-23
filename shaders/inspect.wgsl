// Buffer inspector (SPEC.md section 18.2): shows one scene buffer in place of the
// quantized image. Data buffers are written so that the byte in the output image is
// the stored value; the two HDR images get the quantizer's soft clip.

// x = which buffer (the numbers match `BufferView` in gfx/mod.rs), y = 1 if global illumination ran,
// z = 1 or 2 for the history texture the trails pass wrote last, 0 if it did not run,
// w = 1 if anything wrote to the distortion buffer.
// extra: x = 1 or 2 for the active fluid dye texture (0 if fluid did not run), y = fluid cell scale,
// z = 1 if volumetric SDF god rays ran on this frame,
// w = 1 or 2 for the captured Frame History texture (0 if Frame History was not captured).
// extra2: x = 1 if GPU SDF Fog of War ran on this frame.
struct Inspect { view: vec4u, extra: vec4u, extra2: vec4u };
@group(1) @binding(0) var<uniform> u: Inspect;
@group(1) @binding(1) var albedo_t: texture_2d<f32>;
@group(1) @binding(2) var normal_t: texture_2d<f32>;
@group(1) @binding(3) var material_t: texture_2d<f32>;
@group(1) @binding(4) var depth_t: texture_depth_2d;
@group(1) @binding(5) var sdf_t: texture_2d<f32>;
@group(1) @binding(6) var light_t: texture_2d<f32>;
@group(1) @binding(7) var lit_t: texture_2d<f32>;
@group(1) @binding(8) var gi_t: texture_2d<f32>;
@group(1) @binding(9) var history_t: texture_2d<f32>;
@group(1) @binding(10) var distortion_t: texture_2d<f32>;
@group(1) @binding(11) var fluid_t: texture_2d<f32>;
@group(1) @binding(12) var inspect_samp: sampler;
@group(1) @binding(13) var volumetrics_t: texture_2d<f32>;
@group(1) @binding(14) var frame_history_t: texture_2d<f32>;
@group(1) @binding(15) var fog_t: texture_2d<f32>;

// The target is sRGB. Undoing the encoding here makes a stored 0.5 come out as byte 128.
fn exact(v: vec3f) -> vec4f {
    let c = clamp(v, vec3f(0.0), vec3f(1.0));
    return vec4f(select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045)), 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = vec2i(pos.xy);
    switch u.view.x {
        case 1u { // albedo: the base colour, as drawn
            return vec4f(textureLoad(albedo_t, p, 0).rgb, 1.0);
        }
        case 2u { // normal: x and y as stored, z rebuilt; a flat surface is (128, 128, 255)
            let n = textureLoad(normal_t, p, 0).rg;
            let v = n * 2.0 - 1.0;
            let z = sqrt(max(1.0 - dot(v, v), 0.0));
            return exact(vec3f(n, z * 0.5 + 0.5));
        }
        case 3u { // material: red = emissive, green = occluder, blue = lit amount
            return exact(textureLoad(material_t, p, 0).rgb);
        }
        case 4u { // depth: brighter is nearer, black where nothing was drawn
            let d = textureLoad(depth_t, p, 0);
            if (d >= 1.0) { return vec4f(0.0, 0.0, 0.0, 1.0); }
            // Not `exact`: the display curve spreads the low layers, where games put most things,
            // and the small floor keeps layer 0 apart from an empty pixel.
            return vec4f(vec3f(0.02 + 0.98 * (1.0 - d)), 1.0);
        }
        case 5u { // distance field: orange inside solids, blue outside, a band every 8 pixels
            let d = textureLoad(sdf_t, p, 0).r;
            let band = select(1.0, 0.8, (i32(floor(abs(d) / 8.0)) & 1) == 1);
            if (d < 0.0) {
                return vec4f(mix(vec3f(0.35, 0.12, 0.0), vec3f(1.0, 0.65, 0.1), clamp(-d / 32.0, 0.0, 1.0)) * band, 1.0);
            }
            return vec4f(mix(vec3f(0.0, 0.02, 0.08), vec3f(0.6, 0.8, 1.0), clamp(d / 64.0, 0.0, 1.0)) * band, 1.0);
        }
        case 6u { // light: what the composite multiplies albedo by; white while lighting is off
            if (g.params.x < 0.5) { return vec4f(1.0); }
            return vec4f(soft_clip(textureLoad(light_t, p, 0).rgb), 1.0);
        }
        case 8u { // the light global illumination added; black while it is off
            if (u.view.y == 0u) { return vec4f(0.0, 0.0, 0.0, 1.0); }
            return vec4f(soft_clip(textureLoad(gi_t, p, 0).rgb), 1.0);
        }
        case 9u { // the trails left behind, faded by how much strength they have left
            if (u.view.z == 0u) { return vec4f(0.0, 0.0, 0.0, 1.0); }
            let h = textureLoad(history_t, p, 0);
            return vec4f(soft_clip(h.rgb * h.a), 1.0);
        }
        case 10u { // distortion: grey is no push; redder is pushed right, greener down, bluer brightened; 8 pixels is full scale
            if (u.view.w == 0u) { return exact(vec3f(0.5)); }
            let push = textureLoad(distortion_t, p, 0);
            return exact(vec3f(push.xy / 16.0 + 0.5, 0.5 + push.z * 0.5));
        }
        case 11u { // fluid: cyan/white for cold smoke density, orange/yellow for heat; black while off
            if (u.extra.x == 0u) { return vec4f(0.0, 0.0, 0.0, 1.0); }
            let scale = max(f32(u.extra.y), 1.0);
            let fd = textureSampleLevel(fluid_t, inspect_samp, pos.xy / scale / vec2f(textureDimensions(fluid_t)), 0.0);
            let density = max(fd.x, 0.0);
            let heat = clamp(fd.y, 0.0, 1.0);
            let cold = vec3f(0.25, 0.7, 0.95) * density;
            let hot = vec3f(1.0, 0.55, 0.1) * (heat * max(density, heat) * 2.0);
            return vec4f(soft_clip(cold + hot), 1.0);
        }
        case 12u { // volumetric SDF god rays: isolated scatter, soft-clipped; black when off
            if (u.extra.z == 0u) { return vec4f(0.0, 0.0, 0.0, 1.0); }
            return vec4f(soft_clip(textureLoad(volumetrics_t, p, 0).rgb), 1.0);
        }
        case 13u { // gloss: per-pixel specular gloss stored in normal.a, exact grayscale 0..255
            return exact(vec3f(textureLoad(normal_t, p, 0).a));
        }
        case 14u { // Frame History: captured HDR lit image, soft-clipped; black while unused
            if (u.extra.w == 0u) { return vec4f(0.0, 0.0, 0.0, 1.0); }
            let fh = textureLoad(frame_history_t, p, 0);
            return vec4f(soft_clip(fh.rgb), 1.0);
        }
        case 15u { // Fog of War: 0 unexplored, 0.5 explored, 1.0 visible; black while off
            if (u.extra2.x == 0u) { return vec4f(0.0, 0.0, 0.0, 1.0); }
            return exact(vec3f(textureLoad(fog_t, p, 0).r));
        }
        default { // the lit image, exactly as the quantizer receives it
            return vec4f(soft_clip(textureLoad(lit_t, p, 0).rgb), 1.0);
        }
    }
}
