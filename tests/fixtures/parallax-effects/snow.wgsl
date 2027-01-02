fn material_color(base: vec4<f32>, uv: vec2<f32>, local_uv: vec2<f32>, world: vec2<f32>, parameters: array<vec4<f32>, 4>) -> vec4<f32> {
    let mask = material_sample_input(local_uv).r;
    let grain = 0.94 + 0.06 * sin(floor(world.x * 71.0) + floor(world.y * 83.0));
    return vec4<f32>(vec3<f32>(0.75, 0.90, 1.0) * grain, base.a * mask * 0.85);
}
