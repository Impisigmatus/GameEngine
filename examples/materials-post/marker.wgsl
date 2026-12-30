fn material_color(
    color: vec4<f32>,
    atlas_uv: vec2<f32>,
    local_uv: vec2<f32>,
    world: vec2<f32>,
    params: array<vec4<f32>, 4>,
) -> vec4<f32> {
    let bands = select(0.65, 1.25, fract(local_uv.y * 8.0) < 0.45);
    let tinted = color.rgb * params[0].rgb * bands;
    return vec4<f32>(tinted, color.a);
}
