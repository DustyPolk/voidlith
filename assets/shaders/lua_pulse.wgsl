struct Params { tint: vec4f, glow: f32 };

fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = mix(out.albedo, params.tint.rgb, params.tint.a);
    out.emissive = max(out.emissive, params.glow);
    return out;
}
