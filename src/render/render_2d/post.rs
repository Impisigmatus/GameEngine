use bytemuck::{Pod, Zeroable};
use thiserror::Error;
use wgpu::util::DeviceExt;
use winit::dpi::PhysicalSize;

use super::target::{RenderTarget2dId, RenderTargetError, SCENE_FORMAT, Target2d};

const PALETTE_LIMIT: usize = 32;

#[derive(Clone, Copy, Debug)]
pub enum PostEffect2d<'a> {
    /// Extract colors brighter than threshold, blur them, and add the glow.
    Bloom { threshold: f32, strength: f32 },
    /// Replace each pixel with the nearest palette color in linear RGB.
    Palette(&'a [[f32; 3]]),
    /// Offset horizontal UVs by a sine wave. Offset is measured in UV units,
    /// phase in radians. Sampling clamps to the edges of the image.
    Distortion { offset: f32, phase: f32 },
}

#[derive(Clone, Copy, Debug)]
pub enum TransitionKind2d {
    Crossfade,
    /// Reveal the new scene from left to right.
    Wipe,
}

#[derive(Clone, Copy, Debug)]
pub struct SceneTransition2d {
    pub from: RenderTarget2dId,
    /// Normalized time, from the captured scene (0) to the current scene (1).
    pub progress: f32,
    pub kind: TransitionKind2d,
}

/// Present a virtual raster at an integer scale, centered in physical pixels.
/// A too-small window shows the center of the unscaled raster.
#[derive(Clone, Copy, Debug)]
pub struct PixelPerfect2d {
    pub virtual_size: PhysicalSize<u32>,
    /// Linear RGBA clear color outside the virtual raster.
    pub clear_bars: [f64; 4],
}

#[derive(Debug, Error)]
pub enum PostError {
    #[error(transparent)]
    Target(#[from] RenderTargetError),
    #[error("bloom threshold and strength must be finite and nonnegative")]
    InvalidBloom,
    #[error("palette must provide 1 to 32 linear RGB colors with components in [0, 1]")]
    InvalidPalette,
    #[error("distortion phase must be finite and offset must be in [-1, 1]")]
    InvalidDistortion,
    #[error("transition progress must be finite and in [0, 1]")]
    InvalidTransition,
    #[error("pixel-perfect clear color must have finite components in [0, 1]")]
    InvalidClearColor,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Parameters {
    options: [u32; 4],
    values: [f32; 4],
    destination: [f32; 4],
    palette: [[f32; 4]; PALETTE_LIMIT],
}

impl Parameters {
    fn new(mode: u32) -> Self {
        let mut result = Self::zeroed();
        result.options[0] = mode;
        result
    }
}

pub(crate) struct PostProcessor {
    shader: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    linear: wgpu::Sampler,
    nearest: wgpu::Sampler,
    pipeline: wgpu::RenderPipeline,
    present: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    surface_encode: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    scene: Option<Target2d>,
    scratch: Vec<Target2d>,
}

impl PostProcessor {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/post.wgsl"));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("2D post-process inputs"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("2D post-process layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = pipeline(device, &shader, &pipeline_layout, SCENE_FORMAT);
        let sampler = |filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("2D post-process sampler"),
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        Self {
            shader,
            layout,
            pipeline_layout,
            linear: sampler(wgpu::FilterMode::Linear),
            nearest: sampler(wgpu::FilterMode::Nearest),
            pipeline,
            present: None,
            surface_encode: None,
            scene: None,
            scratch: Vec::new(),
        }
    }

    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        size: PhysicalSize<u32>,
        surface_format: wgpu::TextureFormat,
    ) -> Result<(), PostError> {
        if self.scene.as_ref().is_none_or(|scene| scene.size != size) {
            self.scene = Some(Target2d::new(device, size, "2D scene color")?);
            self.scratch.clear();
        }
        if self
            .present
            .as_ref()
            .is_none_or(|(format, _)| *format != surface_format)
        {
            self.present = Some((
                surface_format,
                pipeline(device, &self.shader, &self.pipeline_layout, surface_format),
            ));
        }
        Ok(())
    }

    pub(crate) fn scene(&self) -> &Target2d {
        self.scene
            .as_ref()
            .expect("prepare 2D post-processor before rendering")
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        surface_size: PhysicalSize<u32>,
        effects: &[PostEffect2d<'_>],
        transition: Option<(&Target2d, SceneTransition2d)>,
        pixel_perfect: Option<PixelPerfect2d>,
    ) -> Result<(), PostError> {
        validate_post(effects, transition.map(|(_, config)| config), pixel_perfect)?;
        let size = self.scene().size;
        let scratch_needed = if effects
            .iter()
            .any(|effect| matches!(effect, PostEffect2d::Bloom { .. }))
        {
            3
        } else {
            effects
                .len()
                .saturating_add(usize::from(transition.is_some()))
                .min(2)
        };
        while self.scratch.len() < scratch_needed {
            self.scratch
                .push(Target2d::new(device, size, "2D post-process scratch")?);
        }
        let mut current = None;
        let mut source = &self.scene().view;
        if let Some((old, transition)) = transition {
            let mut params = Parameters::new(match transition.kind {
                TransitionKind2d::Crossfade => 1,
                TransitionKind2d::Wipe => 2,
            });
            params.values[0] = transition.progress;
            let destination = &self.scratch[0].view;
            self.effect(device, encoder, source, &old.view, destination, &params);
            current = Some(0);
            source = destination;
        }
        for effect in effects {
            let mut available = (0..scratch_needed).filter(|index| Some(*index) != current);
            let next = available
                .next()
                .expect("post-process output does not alias source");
            let destination = &self.scratch[next].view;
            match *effect {
                PostEffect2d::Bloom {
                    threshold,
                    strength,
                } => {
                    let second = available.next().expect("bloom needs two output buffers");
                    let intermediate = &self.scratch[second].view;
                    let mut params = Parameters::new(3);
                    params.values[0] = threshold;
                    self.effect(device, encoder, source, source, destination, &params);
                    params.options[0] = 4;
                    params.values = [1.0 / size.width as f32, 0.0, 0.0, 0.0];
                    self.effect(
                        device,
                        encoder,
                        destination,
                        destination,
                        intermediate,
                        &params,
                    );
                    params.values = [0.0, 1.0 / size.height as f32, 0.0, 0.0];
                    self.effect(
                        device,
                        encoder,
                        intermediate,
                        intermediate,
                        destination,
                        &params,
                    );
                    params.options[0] = 5;
                    params.values[0] = strength;
                    self.effect(device, encoder, source, destination, intermediate, &params);
                    current = Some(second);
                    source = intermediate;
                    continue;
                }
                PostEffect2d::Palette(colors) => {
                    let mut params = Parameters::new(6);
                    params.options[1] = colors.len() as u32;
                    for (dst, &[r, g, b]) in params.palette.iter_mut().zip(colors) {
                        *dst = [r, g, b, 0.0];
                    }
                    self.effect(device, encoder, source, source, destination, &params);
                }
                PostEffect2d::Distortion { offset, phase } => {
                    let mut params = Parameters::new(7);
                    params.values = [offset, phase, 0.0, 0.0];
                    self.effect(device, encoder, source, source, destination, &params);
                }
            }
            current = Some(next);
            source = destination;
        }

        let (format, pipeline) = self
            .present
            .as_ref()
            .expect("prepare surface pipeline first");
        let (origin, extent) = if let Some(pixel) = pixel_perfect {
            pixel_destination(surface_size, pixel.virtual_size)
        } else {
            ([0, 0], surface_size)
        };
        let params = presentation_parameters(*format, origin, extent);
        let encode_srgb = params.options[1] == 1;
        let [r, g, b, a] = pixel_perfect.map_or([0.0, 0.0, 0.0, 1.0], |pixel| pixel.clear_bars);
        let color = |channel| {
            if encode_srgb {
                linear_to_srgb(channel)
            } else {
                channel
            }
        };
        let sampler = if pixel_perfect.is_some() {
            &self.nearest
        } else {
            &self.linear
        };
        self.draw(
            device,
            encoder,
            (source, source, output),
            &params,
            pipeline,
            sampler,
            wgpu::Color {
                r: color(r),
                g: color(g),
                b: color(b),
                a,
            },
        );
        Ok(())
    }

    /// Transfer the fully composited linear image to a window attachment.
    /// The intermediate contains both world and overlays so their blending
    /// occurs before encoding display color.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_linear_surface(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        output: &wgpu::TextureView,
        size: PhysicalSize<u32>,
        format: wgpu::TextureFormat,
    ) {
        if self
            .surface_encode
            .as_ref()
            .is_none_or(|(current, _)| *current != format)
        {
            self.surface_encode = Some((
                format,
                pipeline(device, &self.shader, &self.pipeline_layout, format),
            ));
        }
        let (_, pipeline) = self
            .surface_encode
            .as_ref()
            .expect("prepared surface encoding pipeline");
        self.draw(
            device,
            encoder,
            (source, source, output),
            &presentation_parameters(format, [0, 0], size),
            pipeline,
            &self.nearest,
            wgpu::Color::TRANSPARENT,
        );
    }

    fn effect(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        secondary: &wgpu::TextureView,
        destination: &wgpu::TextureView,
        params: &Parameters,
    ) {
        self.draw(
            device,
            encoder,
            (source, secondary, destination),
            params,
            &self.pipeline,
            &self.linear,
            wgpu::Color::TRANSPARENT,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        views: (&wgpu::TextureView, &wgpu::TextureView, &wgpu::TextureView),
        params: &Parameters,
        pipeline: &wgpu::RenderPipeline,
        sampler: &wgpu::Sampler,
        clear: wgpu::Color,
    ) {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("2D post-process uniforms"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let inputs = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("2D post-process inputs"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(views.0),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(views.1),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("2D post-process pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: views.2,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &inputs, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn presentation_parameters(
    format: wgpu::TextureFormat,
    origin: [i32; 2],
    extent: PhysicalSize<u32>,
) -> Parameters {
    let mut params = Parameters::new(8);
    params.options[1] = u32::from(format != SCENE_FORMAT && !format.has_srgb_suffix());
    params.destination = [
        origin[0] as f32,
        origin[1] as f32,
        extent.width as f32,
        extent.height as f32,
    ];
    params
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("2D post-process pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fragment_main"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn validate_post(
    effects: &[PostEffect2d<'_>],
    transition: Option<SceneTransition2d>,
    pixel_perfect: Option<PixelPerfect2d>,
) -> Result<(), PostError> {
    let unit = 0.0..=1.0;
    for effect in effects {
        match *effect {
            PostEffect2d::Bloom {
                threshold,
                strength,
            } if !threshold.is_finite()
                || threshold < 0.0
                || !strength.is_finite()
                || strength < 0.0 =>
            {
                return Err(PostError::InvalidBloom);
            }
            PostEffect2d::Palette(colors)
                if !(1..=PALETTE_LIMIT).contains(&colors.len())
                    || colors.iter().flatten().any(|value| !unit.contains(value)) =>
            {
                return Err(PostError::InvalidPalette);
            }
            PostEffect2d::Distortion { offset, phase }
                if !(-1.0..=1.0).contains(&offset) || !phase.is_finite() =>
            {
                return Err(PostError::InvalidDistortion);
            }
            _ => {}
        }
    }
    if transition.is_some_and(|transition| !unit.contains(&transition.progress)) {
        return Err(PostError::InvalidTransition);
    }
    if pixel_perfect.is_some_and(|pixel| {
        pixel
            .clear_bars
            .into_iter()
            .any(|value| !(0.0..=1.0).contains(&value))
    }) {
        return Err(PostError::InvalidClearColor);
    }
    Ok(())
}

pub(crate) fn pixel_destination(
    surface: PhysicalSize<u32>,
    virtual_size: PhysicalSize<u32>,
) -> ([i32; 2], PhysicalSize<u32>) {
    let scale = (surface.width / virtual_size.width)
        .min(surface.height / virtual_size.height)
        .max(1);
    let extent = PhysicalSize::new(virtual_size.width * scale, virtual_size.height * scale);
    let center = |physical, raster| (i64::from(physical) - i64::from(raster)).div_euclid(2) as i32;
    (
        [
            center(surface.width, extent.width),
            center(surface.height, extent.height),
        ],
        extent,
    )
}

fn linear_to_srgb(value: f64) -> f64 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_viewport_letterboxes_and_crops_at_one_to_one() {
        let size = PhysicalSize::new(320, 180);
        assert_eq!(
            pixel_destination(PhysicalSize::new(1010, 800), size),
            ([25, 130], PhysicalSize::new(960, 540))
        );
        assert_eq!(
            pixel_destination(PhysicalSize::new(279, 181), size),
            ([-21, 0], size)
        );
    }

    #[test]
    fn effects_reject_invalid_values_before_encoding_gpu_passes() {
        assert!(matches!(
            validate_post(&[PostEffect2d::Palette(&[])], None, None),
            Err(PostError::InvalidPalette)
        ));
        assert!(matches!(
            validate_post(
                &[PostEffect2d::Distortion {
                    offset: 0.0,
                    phase: f32::NAN
                }],
                None,
                None
            ),
            Err(PostError::InvalidDistortion)
        ));
        assert!(
            validate_post(
                &[PostEffect2d::Bloom {
                    threshold: 1.5,
                    strength: 0.4
                }],
                None,
                None
            )
            .is_ok()
        );
    }
    #[tokio::test]
    #[ignore = "requires a headless GPU adapter"]
    async fn gpu_post_preserves_hdr_and_applies_effects_before_integer_presentation() {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .unwrap();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let mut processor = PostProcessor::new(&device);
        let virtual_size = PhysicalSize::new(2, 1);
        let surface_size = PhysicalSize::new(6, 4);
        let surface_format = wgpu::TextureFormat::Rgba8UnormSrgb;
        processor
            .prepare(&device, virtual_size, surface_format)
            .unwrap();

        let mut targets = super::super::target::TargetStore::default();
        let old = targets.create(&device, virtual_size).unwrap();
        let extent = wgpu::Extent3d {
            width: surface_size.width,
            height: surface_size.height,
            depth_or_array_layers: 1,
        };
        let output = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            format: surface_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let result = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT * surface_size.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let previous = targets.get(old).unwrap();
        for (view, red) in [(&previous.view, 0.0), (&processor.scene().view, 2.0)] {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: red,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        let transition = SceneTransition2d {
            from: old,
            progress: 0.375,
            kind: TransitionKind2d::Crossfade,
        };
        let effects = [
            PostEffect2d::Bloom {
                threshold: 0.5,
                strength: 0.5,
            },
            PostEffect2d::Palette(&[[0.25, 0.0, 0.0], [0.75, 0.0, 0.0]]),
            PostEffect2d::Distortion {
                offset: 0.2,
                phase: 0.0,
            },
        ];
        processor
            .encode(
                &device,
                &mut encoder,
                &output.create_view(&Default::default()),
                surface_size,
                &effects,
                Some((previous, transition)),
                Some(PixelPerfect2d {
                    virtual_size,
                    clear_bars: [0.0, 0.0, 0.0, 1.0],
                }),
            )
            .unwrap();
        encoder.copy_texture_to_buffer(
            output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &result,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: None,
                },
            },
            extent,
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        result.map_async(wgpu::MapMode::Read, .., move |status| {
            sender.send(status).unwrap()
        });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let bytes = result.get_mapped_range(..).unwrap();
        for row in 0..surface_size.height {
            let start = (row * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) as usize;
            for pixel in bytes[start..start + surface_size.width as usize * 4]
                .as_chunks::<4>()
                .0
            {
                let red = if row < 3 { 225 } else { 0 };
                assert!(pixel[0].abs_diff(red) <= 1, "row {row}: {pixel:?}");
                assert_eq!(&pixel[1..], &[0, 0, 255]);
            }
        }
        drop(bytes);
        result.unmap();
    }
}
