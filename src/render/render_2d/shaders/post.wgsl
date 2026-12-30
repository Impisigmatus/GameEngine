struct Parameters {
    options: vec4<u32>,
    values: vec4<f32>,
    destination: vec4<f32>,
    palette: array<vec4<f32>, 32>,
}

struct Raster {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var secondary: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> parameters: Parameters;

@vertex
fn vertex_main(@builtin(vertex_index) vertex: u32) -> Raster {
    let uv = array(vec2(0., 0.), vec2(2., 0.), vec2(0., 2.))[vertex];
    return Raster(vec4(uv * vec2(2., -2.) + vec2(-1., 1.), 0., 1.), uv);
}

fn sample_source(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(source, linear_sampler, uv, 0.);
}

fn sample_secondary(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(secondary, linear_sampler, uv, 0.);
}

fn linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(linear, vec3(1. / 2.4)) - 0.055, 12.92 * linear, linear <= vec3(0.0031308));
}

@fragment
fn fragment_main(raster: Raster) -> @location(0) vec4<f32> {
    let mode = parameters.options.x;
    let uv = raster.uv;
    switch mode {
        case 1u: {
            return mix(sample_secondary(uv), sample_source(uv), parameters.values.x);
        }
        case 2u: {
            if uv.x < parameters.values.x {
                return sample_source(uv);
            }
            return sample_secondary(uv);
        }
        case 3u: {
            let rgba = sample_source(uv);
            return vec4(min(max(rgba.rgb - parameters.values.xxx, vec3(0.)), vec3(65504.)), 0.);
        }
        case 4u: {
            let direction = parameters.values.xy;
            let blurred = sample_source(uv).rgb * 0.375
                + (sample_source(uv + direction).rgb + sample_source(uv - direction).rgb) * 0.25
                + (sample_source(uv + direction * 2.).rgb + sample_source(uv - direction * 2.).rgb) * 0.0625;
            return vec4(blurred, 0.);
        }
        case 5u: {
            let rgba = sample_source(uv);
            let glow = sample_secondary(uv).rgb;
            return vec4(clamp(rgba.rgb + glow * parameters.values.x, vec3(-65504.), vec3(65504.)), rgba.a);
        }
        case 6u: {
            let rgba = sample_source(uv);
            var closest = parameters.palette[0].rgb;
            var difference = closest - rgba.rgb;
            var distance = dot(difference, difference);
            for (var index = 1u; index < parameters.options.y; index += 1u) {
                let candidate = parameters.palette[index].rgb;
                difference = candidate - rgba.rgb;
                let candidate_distance = dot(difference, difference);
                if candidate_distance < distance {
                    closest = candidate;
                    distance = candidate_distance;
                }
            }
            return vec4(closest, rgba.a);
        }
        case 7u: {
            let wave = sin(uv.y * 37.6991118 + parameters.values.y);
            return sample_source(uv + vec2(wave * parameters.values.x, 0.));
        }
        case 8u: {
            let target_uv = (raster.position.xy - parameters.destination.xy) / parameters.destination.zw;
            if any(target_uv < vec2(0.)) || any(target_uv >= vec2(1.)) {
                discard;
            }
            let value = sample_source(target_uv);
            let rgba = clamp(value, vec4(0.), vec4(1.));
            if parameters.options.y == 1u {
                return vec4(linear_to_srgb(rgba.rgb), rgba.a);
            }
            return rgba;
        }
        default: {
            return sample_source(uv);
        }
    }
}
