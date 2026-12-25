use std::{collections::HashMap, io::Cursor, ops::Range};

use wgpu::util::DeviceExt;

use crate::{AssetId, Entity, Mat4, RenderError, Transform, Vec2, World};

/// A textured quad centered on its transform, with a size in world units.
#[derive(Clone, Copy, Debug)]
pub struct Sprite {
    pub texture: AssetId,
    pub size: Vec2,
    /// Lower layers draw first. Ties draw in ascending entity ID order.
    pub layer: i32,
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct SpriteVertex {
    position: [f32; 4],
    uv: [f32; 2],
}

pub(crate) struct SpriteRenderer {
    shader: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    pipeline: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    textures: HashMap<AssetId, wgpu::BindGroup>,
}

pub(crate) struct SpriteDraws<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    draws: Vec<(&'a wgpu::BindGroup, Range<u32>)>,
}

impl SpriteDraws<'_> {
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(self.pipeline);
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        for (texture, range) in &self.draws {
            pass.set_bind_group(0, *texture, &[]);
            pass.draw(range.clone(), 0..1);
        }
    }
}

impl SpriteRenderer {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("sprite.wgsl"));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nearest sprite sampler"),
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sprite texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprite pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        Self {
            shader,
            sampler,
            layout,
            pipeline_layout,
            pipeline: None,
            textures: HashMap::new(),
        }
    }

    pub(crate) fn contains(&self, id: AssetId) -> bool {
        self.textures.contains_key(&id)
    }

    pub(crate) fn unload(&mut self, id: AssetId) -> bool {
        self.textures.remove(&id).is_some()
    }

    pub(crate) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: AssetId,
        bytes: &[u8],
    ) -> Result<(), RenderError> {
        let limit = device.limits().max_texture_dimension_2d;
        let decoded =
            decode_png(bytes, limit).map_err(|source| RenderError::SpriteImage { id, source })?;
        let (width, height) = decoded.dimensions();
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sprite texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
        });
        queue.write_texture(
            texture.as_image_copy(),
            decoded.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            size,
        );
        let view = texture.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sprite texture bind group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.textures.insert(id, group);
        Ok(())
    }

    pub(crate) fn configure(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        if self
            .pipeline
            .as_ref()
            .is_some_and(|(previous, _)| *previous == format)
        {
            return;
        }
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sprite pipeline"),
            layout: Some(&self.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vertex_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<SpriteVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some("fragment_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        self.pipeline = Some((format, pipeline));
    }

    pub(crate) fn prepare(
        &self,
        device: &wgpu::Device,
        world: &World,
        view_projection: Mat4,
    ) -> Result<Option<SpriteDraws<'_>>, RenderError> {
        let sprites = ordered_sprites(world);
        if sprites.is_empty() {
            return Ok(None);
        }
        let vertex_count = sprites
            .len()
            .checked_mul(6)
            .filter(|&count| u32::try_from(count).is_ok())
            .filter(|&count| {
                count as u64 * size_of::<SpriteVertex>() as u64 <= device.limits().max_buffer_size
            })
            .ok_or(RenderError::TooManySprites)?;
        let mut vertices = Vec::with_capacity(vertex_count);
        let mut draws = Vec::with_capacity(sprites.len());
        for (_, sprite, transform) in sprites {
            let texture = self
                .textures
                .get(&sprite.texture)
                .ok_or(RenderError::SpriteTextureNotUploaded(sprite.texture))?;
            let start = vertices.len() as u32;
            vertices.extend(quad_vertices(
                sprite.size,
                view_projection * transform.matrix(),
            ));
            draws.push((texture, start..start + 6));
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("frame sprite vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let (_, pipeline) = self.pipeline.as_ref().expect("surface is configured");
        Ok(Some(SpriteDraws {
            pipeline,
            buffer,
            draws,
        }))
    }
}

fn decode_png(bytes: &[u8], limit: u32) -> image::ImageResult<image::RgbaImage> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(limit);
    limits.max_image_height = Some(limit);
    reader.limits(limits);
    reader.decode().map(image::DynamicImage::into_rgba8)
}

fn ordered_sprites(world: &World) -> Vec<(Entity, &Sprite, &Transform)> {
    let mut sprites: Vec<_> = world
        .query::<Sprite>()
        .filter_map(|(id, sprite)| Some((id, sprite, world.get::<Transform>(id)?)))
        .collect();
    sprites.sort_unstable_by_key(|(id, sprite, _)| (sprite.layer, *id));
    sprites
}

fn quad_vertices(size: Vec2, matrix: Mat4) -> [SpriteVertex; 6] {
    let half = size * 0.5;
    let top_left = ([-half.x, half.y], [0.0, 0.0]);
    let bottom_left = ([-half.x, -half.y], [0.0, 1.0]);
    let top_right = ([half.x, half.y], [1.0, 0.0]);
    let bottom_right = ([half.x, -half.y], [1.0, 1.0]);
    [
        top_left,
        bottom_left,
        top_right,
        top_right,
        bottom_left,
        bottom_right,
    ]
    .map(|([x, y], uv)| SpriteVertex {
        position: (matrix * glam::Vec4::new(x, y, 0.0, 1.0)).to_array(),
        uv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AssetStore;

    const PNG: &[u8] = include_bytes!("../examples/game/resources/diamond.png");

    #[test]
    fn png_decodes_opaque_translucent_and_transparent_pixels() {
        let decoded = decode_png(PNG, 32).unwrap();
        assert_eq!(decoded.dimensions(), (32, 32));
        assert_eq!(decoded.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(decoded.get_pixel(15, 2).0, [54, 209, 255, 128]);
        assert_eq!(decoded.get_pixel(15, 15).0, [255, 188, 74, 255]);
        assert!(decode_png(PNG, 16).is_err());
        assert!(decode_png(b"not a PNG", 32).is_err());
    }

    #[test]
    fn sprites_sort_by_layer_then_entity_and_require_transform() {
        let mut assets = AssetStore::new(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/game/resources"),
        );
        let texture = assets.load("diamond.png").unwrap();
        let mut world = World::new();
        let first = world.spawn();
        let second = world.spawn();
        let beneath = world.spawn();
        let incomplete = world.spawn();
        for (id, layer) in [(second, 3), (first, 3), (beneath, -1), (incomplete, 0)] {
            world
                .insert(
                    id,
                    Sprite {
                        texture,
                        size: Vec2::ONE,
                        layer,
                    },
                )
                .unwrap();
            if id != incomplete {
                world.insert(id, Transform::default()).unwrap();
            }
        }
        let order: Vec<_> = ordered_sprites(&world)
            .into_iter()
            .map(|(id, _, _)| id)
            .collect();
        assert_eq!(order, [beneath, first, second]);
    }

    #[test]
    fn quad_is_centered_and_maps_texture_top_to_positive_y() {
        let quad = quad_vertices(Vec2::new(4.0, 2.0), Mat4::IDENTITY);
        assert_eq!(quad[0].position, [-2.0, 1.0, 0.0, 1.0]);
        assert_eq!(quad[0].uv, [0.0, 0.0]);
        assert_eq!(quad[5].position, [2.0, -1.0, 0.0, 1.0]);
        assert_eq!(quad[5].uv, [1.0, 1.0]);
        let moved = quad_vertices(Vec2::new(4.0, 2.0), Mat4::from_translation(crate::Vec3::X));
        assert_eq!(moved[0].position, [-1.0, 1.0, 0.0, 1.0]);
    }
}
