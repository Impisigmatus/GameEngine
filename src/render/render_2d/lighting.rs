use thiserror::Error;

use crate::{Aabb2, Mat4, PhysicalSize, Vec2};

const MASK_SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: 256,
    height: 144,
    depth_or_array_layers: 1,
};
const MAX_OCCLUDERS: usize = 96;
const VERTICES_PER_BOX: usize = 24;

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

#[derive(Clone, Copy, Debug, Error)]
#[error("invalid 2D light parameters")]
pub struct LightingError;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct LightUniform {
    ambient: [f32; 4],
    position: [f32; 4],
    color: [f32; 4],
    inverse_viewport: [f32; 4],
}

impl Lighting2d<'_> {
    fn uniform(self, viewport: PhysicalSize<u32>) -> Result<LightUniform, LightingError> {
        fn color_valid(color: [f32; 3]) -> bool {
            color.into_iter().all(|value| (0.0..=1.0).contains(&value))
        }
        let [r, g, b] = self.ambient.0;
        if !color_valid([r, g, b]) {
            return Err(LightingError);
        }
        let mut uniform = LightUniform {
            ambient: [r, g, b, 1.0],
            position: [0.0; 4],
            color: [0.0; 4],
            inverse_viewport: [
                1.0 / viewport.width as f32,
                1.0 / viewport.height as f32,
                0.0,
                0.0,
            ],
        };
        if let Some(point) = self.point {
            if !point.position.is_finite()
                || !color_valid(point.color)
                || !(0.0..=8.0).contains(&point.intensity)
                || !(0.001..=10_000.0).contains(&point.radius)
                || !(0.001..=10_000.0).contains(&point.height)
            {
                return Err(LightingError);
            }
            uniform.position = [
                point.position.x,
                point.position.y,
                point.radius,
                point.height,
            ];
            let [r, g, b] = point.color;
            uniform.color = [r, g, b, point.intensity];
        }
        Ok(uniform)
    }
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
    view: wgpu::TextureView,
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
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
        });
        let view = mask.create_view(&Default::default());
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
                        view_dimension: wgpu::TextureViewDimension::D2,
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
            size: (MAX_OCCLUDERS * VERTICES_PER_BOX * size_of::<[f32; 2]>()) as u64,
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
            view,
            shadow_vertices,
            pipeline,
        }
    }

    pub(crate) fn prepare(
        &self,
        queue: &wgpu::Queue,
        lighting: Lighting2d<'_>,
        projection: Mat4,
        viewport: PhysicalSize<u32>,
    ) -> Result<u32, LightingError> {
        let mut uniform = lighting.uniform(viewport)?;
        let vertices = if let Some(point) = lighting.point {
            // A light strictly inside solid geometry contributes only ambient.
            if lighting.occluders.iter().any(|bounds| {
                point.position.cmpgt(bounds.min()).all() && point.position.cmplt(bounds.max()).all()
            }) {
                uniform.color[3] = 0.0;
                Vec::new()
            } else {
                shadow_vertices(point, lighting.occluders, projection)
            }
        } else {
            Vec::new()
        };
        queue.write_buffer(&self.parameters, 0, bytemuck::bytes_of(&uniform));
        if !vertices.is_empty() {
            queue.write_buffer(&self.shadow_vertices, 0, bytemuck::cast_slice(&vertices));
        }
        Ok(vertices.len() as u32)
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
        vertices: u32,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("2D shadow mask pass"),
            timestamp_writes,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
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
            pass.set_pipeline(&self.pipeline);
            pass.set_vertex_buffer(0, self.shadow_vertices.slice(..));
            pass.draw(0..vertices, 0..1);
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
        assert!(light.uniform(PhysicalSize::new(1, 1)).is_err());
    }

    #[test]
    fn shadow_extrudes_behind_occluder_and_ignores_distant_boxes() {
        let near = Aabb2::new(Vec2::new(1.0, -0.5), Vec2::new(2.0, 0.5)).unwrap();
        let far = Aabb2::new(Vec2::splat(7.0), Vec2::splat(8.0)).unwrap();
        let vertices = shadow_vertices(point(), &[near, far], Mat4::IDENTITY);
        assert_eq!(vertices.len(), 18);
        assert!(vertices.iter().all(|p| p[0] >= 1.0));
        assert!(vertices.iter().any(|p| p[0] >= 6.0));
        let shadowed = |sample: Vec2| {
            vertices.as_chunks::<3>().0.iter().any(|triangle| {
                let [a, b, c] = [triangle[0], triangle[1], triangle[2]].map(Vec2::from_array);
                let sides = [
                    (b - a).perp_dot(sample - a),
                    (c - b).perp_dot(sample - b),
                    (a - c).perp_dot(sample - c),
                ];
                sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)
            })
        };
        assert!(shadowed(Vec2::new(3.0, 0.1)));
        assert!(!shadowed(Vec2::new(3.0, 2.0)));
        assert!(!shadowed(Vec2::new(1.5, 0.0)));
    }
}
