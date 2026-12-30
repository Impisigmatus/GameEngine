use thiserror::Error;

use crate::{Aabb2, Mat4, PhysicalSize, Vec2};

/// Maximum number of point lights drawn in one 2D frame.
pub const MAX_POINT_LIGHTS_2D: usize = 4;

const MASK_SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: 256,
    height: 144,
    depth_or_array_layers: MAX_POINT_LIGHTS_2D as u32,
};
const MAX_OCCLUDERS: usize = 96;
const VERTICES_PER_BOX: usize = 24;
const SHADOW_LAYER_BYTES: u64 = (MAX_OCCLUDERS * VERTICES_PER_BOX * size_of::<[f32; 2]>()) as u64;

/// Ambient illumination as linear RGB multipliers in the range [0, 1].
#[derive(Clone, Copy, Debug)]
pub struct AmbientLight2d(pub [f32; 3]);

/// One point light above the scene plane. Color is linear RGB in [0, 1].
/// Intensity ranges from 0 to 8. Radius and height are between 0.001 and
/// 10,000 world units. A light inside an occluder contributes only ambient.
#[derive(Clone, Copy, Debug)]
pub struct PointLight2d {
    pub position: Vec2,
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius: f32,
    pub height: f32,
}

/// Optional world-space lighting for a frame. UI and particles remain unlit.
#[derive(Clone, Copy, Debug)]
pub struct Lighting2d<'a> {
    pub ambient: AmbientLight2d,
    pub point: Option<PointLight2d>,
    /// Axis-aligned shadow casters. Up to 96 within range affect the light.
    pub occluders: &'a [Aabb2],
}

/// World-space lighting with an independent shadow mask for each point light.
#[derive(Clone, Copy, Debug)]
pub struct MultiLighting2d<'a> {
    pub ambient: AmbientLight2d,
    /// Up to four lights, in accumulation order.
    pub points: &'a [PointLight2d],
    /// For each light, up to 96 axis-aligned casters within range are used.
    pub occluders: &'a [Aabb2],
}

impl<'a> From<&'a Lighting2d<'a>> for MultiLighting2d<'a> {
    fn from(lighting: &'a Lighting2d<'a>) -> Self {
        Self {
            ambient: lighting.ambient,
            points: lighting.point.as_slice(),
            occluders: lighting.occluders,
        }
    }
}

#[derive(Clone, Copy, Debug, Error)]
#[error("invalid 2D light parameters")]
pub struct LightingError;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct PointUniform {
    position: [f32; 4],
    color: [f32; 4],
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct LightUniform {
    ambient: [f32; 4],
    inverse_viewport: [f32; 4],
    points: [PointUniform; MAX_POINT_LIGHTS_2D],
}

impl MultiLighting2d<'_> {
    fn uniform(self, viewport: PhysicalSize<u32>) -> Result<LightUniform, LightingError> {
        fn color_valid(color: [f32; 3]) -> bool {
            color.into_iter().all(|value| (0.0..=1.0).contains(&value))
        }
        let [r, g, b] = self.ambient.0;
        if !color_valid([r, g, b])
            || self.points.len() > MAX_POINT_LIGHTS_2D
            || viewport.width == 0
            || viewport.height == 0
        {
            return Err(LightingError);
        }
        let mut uniform = LightUniform {
            ambient: [r, g, b, 1.0],
            inverse_viewport: [
                1.0 / viewport.width as f32,
                1.0 / viewport.height as f32,
                self.points.len() as f32,
                0.0,
            ],
            points: [PointUniform {
                position: [0.0; 4],
                color: [0.0; 4],
            }; MAX_POINT_LIGHTS_2D],
        };
        for (slot, point) in uniform.points.iter_mut().zip(self.points) {
            if !point.position.is_finite()
                || !color_valid(point.color)
                || !(0.0..=8.0).contains(&point.intensity)
                || !(0.001..=10_000.0).contains(&point.radius)
                || !(0.001..=10_000.0).contains(&point.height)
            {
                return Err(LightingError);
            }
            slot.position = [
                point.position.x,
                point.position.y,
                point.radius,
                point.height,
            ];
            let [r, g, b] = point.color;
            slot.color = [r, g, b, point.intensity];
        }
        Ok(uniform)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PreparedShadows {
    counts: [u32; MAX_POINT_LIGHTS_2D],
    layers: usize,
}

/// Extrude the back-facing edges outside the radius. The occluder itself is
/// left lit so a solid tile can show its front surface.
fn shadow_vertices(point: PointLight2d, occluders: &[Aabb2], projection: Mat4) -> Vec<[f32; 2]> {
    let light = point.position;
    let mut vertices = Vec::new();
    let mut selected = 0;
    for &bounds in occluders {
        let min = bounds.min();
        let max = bounds.max();
        if (light - light.clamp(min, max)).length_squared() >= point.radius.powi(2) {
            continue;
        }
        if selected == MAX_OCCLUDERS {
            break;
        }
        selected += 1;

        let bottom_right = Vec2::new(max.x, min.y);
        let top_left = Vec2::new(min.x, max.y);
        let edges = [
            (min, bottom_right, light.y - min.y),
            (bottom_right, max, max.x - light.x),
            (max, top_left, max.y - light.y),
            (top_left, min, light.x - min.x),
        ];
        for (start, end, distance) in edges {
            if distance <= 0.0 {
                continue;
            }
            // The far edge lies outside the light disk even when the light
            // subtends a very wide angle at the segment's endpoints.
            let extrude = |corner: Vec2| corner + ((corner - light) / distance) * point.radius;
            let a = extrude(start);
            let b = extrude(end);
            let quad = [start, end, a, end, b, a].map(|p| {
                (projection * p.extend(0.0).extend(1.0))
                    .truncate()
                    .truncate()
            });
            if quad.iter().all(|p| p.is_finite()) {
                vertices.extend(quad.map(|p| p.to_array()));
            }
        }
    }
    vertices
}

pub(crate) struct LightingGpu {
    pub(crate) layout: wgpu::BindGroupLayout,
    disabled: wgpu::BindGroup,
    enabled: wgpu::BindGroup,
    parameters: wgpu::Buffer,
    layers: [wgpu::TextureView; MAX_POINT_LIGHTS_2D],
    shadow_vertices: wgpu::Buffer,
    pipeline: wgpu::RenderPipeline,
}

impl LightingGpu {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let mask = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("2D shadow mask"),
            size: MASK_SIZE,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        let view = mask.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
            ..Default::default()
        });
        let layers = std::array::from_fn(|layer| {
            mask.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                usage: Some(wgpu::TextureUsages::RENDER_ATTACHMENT),
                base_array_layer: layer as u32,
                array_layer_count: Some(1),
                ..Default::default()
            })
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("2D light layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<LightUniform>() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<LightUniform>() as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        let parameters = buffer(
            "2D light uniform",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let zero = buffer("unlit uniform", wgpu::BufferUsages::UNIFORM);
        let bind = |uniform: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("2D light bindings"),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                ],
            })
        };
        let disabled = bind(&zero);
        let enabled = bind(&parameters);
        let shadow_vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("2D shadow vertices"),
            size: SHADOW_LAYER_BYTES * MAX_POINT_LIGHTS_2D as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/shadow.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("2D shadow pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<[f32; 2]>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::R8Unorm.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            layout,
            disabled,
            enabled,
            parameters,
            layers,
            shadow_vertices,
            pipeline,
        }
    }

    pub(crate) fn prepare<'a>(
        &self,
        queue: &wgpu::Queue,
        lighting: impl Into<MultiLighting2d<'a>>,
        projection: Mat4,
        viewport: PhysicalSize<u32>,
    ) -> Result<PreparedShadows, LightingError> {
        let lighting = lighting.into();
        let mut uniform = lighting.uniform(viewport)?;
        let mut counts = [0; MAX_POINT_LIGHTS_2D];
        for (layer, point) in lighting.points.iter().copied().enumerate() {
            if lighting.occluders.iter().any(|bounds| {
                point.position.cmpgt(bounds.min()).all() && point.position.cmplt(bounds.max()).all()
            }) {
                // A light strictly inside solid geometry contributes only ambient.
                uniform.points[layer].color[3] = 0.0;
            } else if point.intensity != 0.0 {
                let vertices = shadow_vertices(point, lighting.occluders, projection);
                counts[layer] = vertices.len() as u32;
                if !vertices.is_empty() {
                    queue.write_buffer(
                        &self.shadow_vertices,
                        SHADOW_LAYER_BYTES * layer as u64,
                        bytemuck::cast_slice(&vertices),
                    );
                }
            }
        }
        queue.write_buffer(&self.parameters, 0, bytemuck::bytes_of(&uniform));
        Ok(PreparedShadows {
            counts,
            layers: lighting.points.len().max(1),
        })
    }

    pub(crate) fn group(&self, enabled: bool) -> &wgpu::BindGroup {
        if enabled {
            &self.enabled
        } else {
            &self.disabled
        }
    }

    pub(crate) fn draw_mask(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        shadows: PreparedShadows,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        for (layer, &vertices) in shadows.counts[..shadows.layers].iter().enumerate() {
            let timestamp_writes = timestamp_writes.clone().and_then(|mut writes| {
                if layer != 0 {
                    writes.beginning_of_pass_write_index = None;
                }
                if layer + 1 != shadows.layers {
                    writes.end_of_pass_write_index = None;
                }
                (writes.beginning_of_pass_write_index.is_some()
                    || writes.end_of_pass_write_index.is_some())
                .then_some(writes)
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("2D shadow mask pass"),
                timestamp_writes,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.layers[layer],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if vertices != 0 {
                let start = SHADOW_LAYER_BYTES * layer as u64;
                let end = start + SHADOW_LAYER_BYTES;
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, self.shadow_vertices.slice(start..end));
                pass.draw(0..vertices, 0..1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point() -> PointLight2d {
        PointLight2d {
            position: Vec2::ZERO,
            color: [1.0; 3],
            intensity: 1.0,
            radius: 4.0,
            height: 1.0,
        }
    }

    #[test]
    fn rejects_invalid_light_values() {
        let light = Lighting2d {
            ambient: AmbientLight2d([0.3; 3]),
            point: Some(PointLight2d {
                radius: f32::NAN,
                ..point()
            }),
            occluders: &[],
        };
        assert!(
            MultiLighting2d::from(&light)
                .uniform(PhysicalSize::new(1, 1))
                .is_err()
        );
    }

    fn shadowed(vertices: &[[f32; 2]], sample: Vec2) -> bool {
        vertices.as_chunks::<3>().0.iter().any(|triangle| {
            let [a, b, c] = triangle.map(Vec2::from_array);
            let sides = [
                (b - a).perp_dot(sample - a),
                (c - b).perp_dot(sample - b),
                (a - c).perp_dot(sample - c),
            ];
            sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)
        })
    }

    #[test]
    fn each_light_resolves_its_own_shadow_and_parameters() {
        let points = [
            PointLight2d {
                position: Vec2::NEG_X,
                color: [1.0, 0.0, 0.0],
                ..point()
            },
            PointLight2d {
                position: Vec2::X,
                color: [0.0, 0.0, 1.0],
                ..point()
            },
        ];
        let occluders = [Aabb2::new(Vec2::splat(-0.2), Vec2::splat(0.2)).unwrap()];
        let lighting = MultiLighting2d {
            ambient: AmbientLight2d([0.3; 3]),
            points: &points,
            occluders: &occluders,
        };
        let viewport = PhysicalSize::new(8, 4);
        let uniforms = lighting.uniform(viewport).unwrap();
        assert_eq!(uniforms.inverse_viewport, [0.125, 0.25, 2.0, 0.0]);
        assert_eq!(uniforms.points[0].color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(uniforms.points[1].color, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(uniforms.points[2].color, [0.0; 4]);

        let masks = points.map(|light| shadow_vertices(light, &occluders, Mat4::IDENTITY));
        assert!(shadowed(&masks[0], Vec2::X * 0.8));
        assert!(!shadowed(&masks[1], Vec2::X * 0.8));
        assert!(!shadowed(&masks[0], Vec2::NEG_X * 0.8));
        assert!(shadowed(&masks[1], Vec2::NEG_X * 0.8));

        let too_many = [point(); MAX_POINT_LIGHTS_2D + 1];
        assert!(
            MultiLighting2d {
                points: &too_many,
                ..lighting
            }
            .uniform(viewport)
            .is_err()
        );
    }

    #[test]
    fn shadow_extrudes_behind_occluder_and_ignores_distant_boxes() {
        let near = Aabb2::new(Vec2::new(1.0, -0.5), Vec2::new(2.0, 0.5)).unwrap();
        let far = Aabb2::new(Vec2::splat(7.0), Vec2::splat(8.0)).unwrap();
        let vertices = shadow_vertices(point(), &[near, far], Mat4::IDENTITY);
        assert_eq!(vertices.len(), 18);
        assert!(vertices.iter().all(|p| p[0] >= 1.0));
        assert!(vertices.iter().any(|p| p[0] >= 6.0));
        assert!(shadowed(&vertices, Vec2::new(3.0, 0.1)));
        assert!(!shadowed(&vertices, Vec2::new(3.0, 2.0)));
        assert!(!shadowed(&vertices, Vec2::new(1.5, 0.0)));
    }
}
