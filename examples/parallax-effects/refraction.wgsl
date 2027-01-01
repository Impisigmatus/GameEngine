fn material_color(base: vec4<f32>, uv: vec2<f32>, local_uv: vec2<f32>, world: vec2<f32>, parameters: array<vec4<f32>, 4>) -> vec4<f32> {
    let relative = (world - parameters[0].xy) * parameters[0].zw;
    let screen = vec2<f32>(relative.x + 0.5, 0.5 - relative.y);
    let wave = sin(screen.y * 85.0 + parameters[1].z) * parameters[1].x;
    let background = material_sample_input(screen + vec2<f32>(wave, 0.0));
    let water = mix(background.rgb, vec3<f32>(0.018, 0.25, 0.32), parameters[1].y);
    return vec4<f32>(water, base.a);
}
