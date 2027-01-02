fn material_color(
    base: vec4<f32>,
    uv: vec2<f32>,
    local_uv: vec2<f32>,
    world: vec2<f32>,
    parameters: array<vec4<f32>, 4>,
) -> vec4<f32> {
    let drift = 0.045 * sin(parameters[0].x * 0.55);
    let distance = abs(local_uv.x - 0.52 - local_uv.y * 0.21 - drift);
    let reflection = 1.0 - smoothstep(0.03, 0.26, distance);
    let strength = reflection * 0.25;
    return vec4<f32>(mix(base.rgb, vec3<f32>(0.53, 0.72, 0.94), strength), base.a);
}
