struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) world: vec3<f32>,
    @location(3) normal_uv: vec2<f32>,
    @location(4) tangent: vec4<f32>,
    @location(5) flash: vec4<f32>,
    @location(6) local_uv: vec2<f32>,
}

struct PointLight {
    position: vec4<f32>,
    color: vec4<f32>,
}

struct Lighting {
    ambient: vec4<f32>,
    inverse_viewport: vec4<f32>,
    points: array<PointLight, 4>,
}

@group(0) @binding(0) var sprite_texture: texture_2d<f32>;
@group(0) @binding(1) var sprite_sampler: sampler;
@group(1) @binding(0) var normal_texture: texture_2d<f32>;
@group(2) @binding(0) var<uniform> lighting: Lighting;
@group(2) @binding(1) var shadow_mask: texture_2d_array<f32>;

@vertex
fn vertex_main(
    @location(0) position: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) tint: vec4<f32>,
    @location(3) world: vec3<f32>,
    @location(4) normal_uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) flash: vec4<f32>,
    @location(7) local_uv: vec2<f32>,
) -> VertexOutput {
    return VertexOutput(position, uv, tint, world, normal_uv, tangent, flash, local_uv);
}

fn sprite_color(input: VertexOutput) -> vec4<f32> {
    let color = textureSample(sprite_texture, sprite_sampler, input.uv) * input.tint;
    if lighting.ambient.w == 0.0 || input.world.z == 0.0 {
        return vec4<f32>(mix(color.rgb, input.flash.rgb, input.flash.a), color.a);
    }
    var illumination = lighting.ambient.rgb;
    let count = u32(lighting.inverse_viewport.z);
    if count > 0u {
        let dimensions = vec2<f32>(textureDimensions(shadow_mask));
        let mask_uv = input.position.xy * lighting.inverse_viewport.xy;
        let coordinate = vec2<i32>(clamp(mask_uv * dimensions, vec2<f32>(0.0), dimensions - 1.0));
        let normal_sample = textureSampleLevel(normal_texture, sprite_sampler, input.normal_uv, 0.0);
        let n = (normal_sample.rgb * 255.0 - 128.0) / 127.0;
        let world_normal = vec3<f32>(input.tangent.xy * n.x + input.tangent.zw * n.y, n.z);
        let unit_normal = world_normal * inverseSqrt(max(dot(world_normal, world_normal), 0.00001));
        for (var index = 0u; index < count; index += 1u) {
            let point = lighting.points[index];
            let to_light = point.position.xy - input.world.xy;
            let distance = length(to_light);
            if point.color.w > 0.0 && distance < point.position.z {
                let shadow = textureLoad(shadow_mask, coordinate, i32(index), 0).r;
                if shadow == 0.0 {
                    let diffuse = max(dot(unit_normal, normalize(vec3<f32>(to_light, point.position.w))), 0.0);
                    let falloff = 1.0 - distance / point.position.z;
                    illumination += point.color.rgb * point.color.w * diffuse * falloff * falloff;
                }
            }
        }
    }
    return vec4<f32>(mix(color.rgb * illumination, input.flash.rgb, input.flash.a), color.a);
}

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return sprite_color(input);
}
