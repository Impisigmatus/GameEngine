use super::gpu_timer::{GpuFrameProfile, GpuTimer};
use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use thiserror::Error;
use wgpu::{CurrentSurfaceTexture, util::DeviceExt};
use winit::{dpi::PhysicalSize, window::Window};

use crate::{
    AssetId, AssetStore, Lighting2d, LightingError, Mat4, OrthographicCamera, ParticleSystem2d,
    TextRun, UiDrawList, UiFrame, UiResponse, Vec2, World,
};

use super::render_2d::{
    lighting::{MultiLighting2d, PreparedShadows},
    material::{Material2dId, MaterialError2d, MaterialInputError2d, MaterialParameters2d},
    post::{
        PixelPerfect2d, PostEffect2d, PostError, PostProcessor, SceneTransition2d,
        pixel_destination,
    },
    sprite::{Overlay, SpriteDraws, SpriteRenderer},
    target::{RenderTarget2dId, RenderTargetError, SCENE_FORMAT, Target2d, TargetStore},
};

const TRANSFORM_SIZE: u64 = size_of::<[f32; 16]>() as u64;

/// A colored vertex. Position is in mesh-local coordinates and color is linear RGB.
/// With `Renderer::render`, positions are interpreted directly in clip space.
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Vertex {
    pub position: [f32; 2],
    pub color: [f32; 3],
}

/// A world-space line used to visualize collision geometry or rays.
#[derive(Clone, Copy, Debug)]
pub struct DebugLine2d {
    pub start: Vec2,
    pub end: Vec2,
    pub color: [f32; 3],
}

/// GPU buffers for an indexed triangle list, tied to the renderer that created them.
pub struct Mesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    device: wgpu::Device,
}

/// Result of attempting to draw one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameStatus {
    Presented,
    Skipped,
}

/// Requested method for presenting a window frame.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum PresentMode {
    /// Queue frames in order and synchronize presentation to the display.
    #[default]
    Fifo,
    /// Use the newest queued frame at the next refresh when supported.
    Mailbox,
    /// Present without waiting for the next refresh when supported.
    Immediate,
}

impl PresentMode {
    fn select(self, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
        let requested = match self {
            Self::Fifo => wgpu::PresentMode::Fifo,
            Self::Mailbox => wgpu::PresentMode::Mailbox,
            Self::Immediate => wgpu::PresentMode::Immediate,
        };
        if supported.contains(&requested) {
            requested
        } else {
            wgpu::PresentMode::Fifo
        }
    }
}

/// Errors initializing the renderer, preparing geometry, or drawing a frame.
#[derive(Debug, Error)]
pub enum RenderError {
    #[error(transparent)]
    Lighting(#[from] LightingError),
    #[error(transparent)]
    Asset(#[from] crate::AssetError),
    #[error(transparent)]
    Tilemap(#[from] crate::TilemapError),
    #[error("sprite asset {0:?} is missing from the asset store")]
    MissingSpriteAsset(AssetId),
    #[error("sprite texture {0:?} has not been uploaded")]
    SpriteTextureNotUploaded(AssetId),
    #[error("failed to decode PNG sprite asset {id:?}: {source}")]
    SpriteImage {
        id: AssetId,
        #[source]
        source: image::ImageError,
    },
    #[error("sprite vertices exceed the GPU buffer limit")]
    TooManySprites,
    #[error("debug line vertices exceed the GPU buffer limit")]
    TooManyDebugLines,
    #[error("invalid orthographic camera")]
    InvalidCamera,
    #[error("failed to create the GPU surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("failed to select a compatible GPU adapter: {0}")]
    RequestAdapter(#[from] wgpu::RequestAdapterError),
    #[error("failed to create the GPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("the GPU adapter and window surface have no compatible configuration")]
    IncompatibleSurface,
    #[error("the window surface is larger than the GPU texture limit of {0} pixels")]
    SurfaceTooLarge(u32),
    #[error("invalid triangle mesh: {0}")]
    InvalidMesh(&'static str),
    #[error("the mesh was created on a different GPU device")]
    ForeignMesh,
    #[error("GPU error: {0}")]
    Gpu(String),
    #[error("the GPU rejected the surface frame")]
    InvalidSurfaceFrame,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SurfaceRecovery {
    Reconfigure,
    Recreate,
}

enum FrameAction<T> {
    Present(T, Option<SurfaceRecovery>),
    Retry(SurfaceRecovery),
    Skip,
    Invalid,
}

impl From<CurrentSurfaceTexture> for FrameAction<wgpu::SurfaceTexture> {
    fn from(texture: CurrentSurfaceTexture) -> Self {
        match texture {
            CurrentSurfaceTexture::Success(frame) => Self::Present(frame, None),
            CurrentSurfaceTexture::Suboptimal(frame) => {
                Self::Present(frame, Some(SurfaceRecovery::Reconfigure))
            }
            CurrentSurfaceTexture::Outdated => Self::Retry(SurfaceRecovery::Reconfigure),
            CurrentSurfaceTexture::Lost => Self::Retry(SurfaceRecovery::Recreate),
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => Self::Skip,
            CurrentSurfaceTexture::Validation => Self::Invalid,
        }
    }
}

/// Drive one acquisition cycle, spending at most one recovery per redraw.
fn acquire_frame<T>(
    pending: &mut Option<SurfaceRecovery>,
    mut acquire: impl FnMut(Option<SurfaceRecovery>) -> Result<FrameAction<T>, RenderError>,
) -> Result<Option<T>, RenderError> {
    let mut recovered = false;
    loop {
        let recovery = pending.take();
        recovered |= recovery.is_some();
        match acquire(recovery)? {
            FrameAction::Present(frame, recovery) => {
                *pending = recovery;
                return Ok(Some(frame));
            }
            FrameAction::Retry(recovery) => {
                *pending = Some(recovery);
                if recovered {
                    return Ok(None);
                }
            }
            FrameAction::Skip => return Ok(None),
            FrameAction::Invalid => return Err(RenderError::InvalidSurfaceFrame),
        }
    }
}

/// Optional renderer features. Unsupported profiling leaves rendering enabled.
#[derive(Clone, Copy, Debug, Default)]
pub struct RendererOptions {
    pub gpu_profiling: bool,
}

/// Inputs for rendering one 2D world and its optional overlays.
pub struct Frame2d<'a> {
    pub clear: [f64; 4],
    pub world: &'a World,
    pub camera: &'a OrthographicCamera,
    pub tilemap: Option<crate::TilemapDraw<'a>>,
    pub lighting: Option<MultiLighting2d<'a>>,
    pub particles: Option<&'a ParticleSystem2d>,
    pub debug_lines: &'a [DebugLine2d],
    pub ui: Option<(&'a UiFrame<'a>, UiResponse)>,
}

impl<'a> Frame2d<'a> {
    pub fn new(world: &'a World, camera: &'a OrthographicCamera, clear: [f64; 4]) -> Self {
        Self {
            clear,
            world,
            camera,
            tilemap: None,
            lighting: None,
            particles: None,
            debug_lines: &[],
            ui: None,
        }
    }
}

/// Effects applied to a world frame before its debug and UI overlays.
#[derive(Default)]
pub struct RenderOptions2d<'a> {
    pub effects: &'a [PostEffect2d<'a>],
    pub transition: Option<SceneTransition2d>,
    pub pixel_perfect: Option<PixelPerfect2d>,
}

/// Wall-clock timings of an explicitly synchronized 2D frame.
#[derive(Clone, Copy, Debug)]
pub struct SceneFrameProfile {
    /// Validation, configuration and surface acquisition before encoding.
    pub surface: Duration,
    /// Renderer preparation, encoding and submission.
    pub cpu: Duration,
    /// Time after submission until the GPU completes the frame.
    pub gpu_wait: Duration,
}

#[derive(Debug, Error)]
pub enum SceneRenderError2d {
    #[error(transparent)]
    Render(#[from] RenderError),
    #[error(transparent)]
    Target(#[from] RenderTargetError),
    #[error(transparent)]
    Post(#[from] PostError),
}

/// Draws colored, indexed triangles into one desktop window.
pub struct Renderer {
    timer: Mutex<Option<GpuTimer>>,
    window: Arc<Window>,
    sprites: SpriteRenderer,
    targets: TargetStore,
    post: Option<PostProcessor>,
    linear_overlay: Option<Target2d>,
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    gpu_error: Arc<Mutex<Option<String>>>,
    shader: wgpu::ShaderModule,
    transform_buffer: wgpu::Buffer,
    transform_bind_group: wgpu::BindGroup,
    pipeline_layout: wgpu::PipelineLayout,
    configuration: Option<wgpu::SurfaceConfiguration>,
    requested_present_mode: PresentMode,
    requested_frame_latency: Option<NonZeroU32>,
    pending_recovery: Option<SurfaceRecovery>,
    #[cfg(test)]
    simulate_surface_loss: bool,
    #[cfg(test)]
    surface_recreations: usize,
    pipeline: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    line_pipeline: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
}

impl Renderer {
    /// Select a GPU and prepare rendering for the given window.
    pub async fn new(window: Arc<Window>) -> Result<Self, RenderError> {
        Self::with_options(window, RendererOptions::default()).await
    }

    pub async fn with_options(
        window: Arc<Window>,
        options: RendererOptions,
    ) -> Result<Self, RenderError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(
                Box::new(Arc::clone(&window)),
            ));
        let surface = instance.create_surface(Arc::clone(&window))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await?;
        let timestamp_queries =
            options.gpu_profiling && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("GameEngine device"),
                required_features: if timestamp_queries {
                    wgpu::Features::TIMESTAMP_QUERY
                } else {
                    wgpu::Features::empty()
                },
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await?;

        let gpu_error = Arc::new(Mutex::new(None));
        let uncaptured_error = Arc::clone(&gpu_error);
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            uncaptured_error
                .lock()
                .unwrap()
                .get_or_insert_with(|| error.to_string());
        }));
        let device_error = Arc::clone(&gpu_error);
        device.set_device_lost_callback(move |reason, message| {
            device_error
                .lock()
                .unwrap()
                .get_or_insert_with(|| format!("device lost ({reason:?}): {message}"));
        });

        tracing::debug!(adapter = ?adapter.get_info(), "created GPU device");
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/mesh.wgsl"));
        let transform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("model-view-projection uniform"),
            size: TRANSFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let transform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("transform bind group layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(TRANSFORM_SIZE),
                },
                count: None,
            }],
        });
        let transform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("transform bind group"),
            layout: &transform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: transform_buffer.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("colored triangle pipeline layout"),
            bind_group_layouts: &[Some(&transform_layout)],
            immediate_size: 0,
        });
        let renderer = Self {
            timer: Mutex::new(timestamp_queries.then(|| GpuTimer::new(&device))),
            window,
            sprites: SpriteRenderer::new(&device, &queue),
            targets: TargetStore::default(),
            post: None,
            linear_overlay: None,
            instance,
            surface,
            adapter,
            device,
            queue,
            gpu_error,
            shader,
            transform_buffer,
            transform_bind_group,
            pipeline_layout,
            configuration: None,
            requested_present_mode: PresentMode::default(),
            requested_frame_latency: None,
            pending_recovery: None,
            #[cfg(test)]
            simulate_surface_loss: false,
            #[cfg(test)]
            surface_recreations: 0,
            pipeline: None,
            line_pipeline: None,
        };
        renderer.check_gpu()?;
        Ok(renderer)
    }

    /// Request a presentation mode for the next rendered frame.
    /// Unsupported requests fall back to FIFO.
    pub fn set_present_mode(&mut self, mode: PresentMode) {
        if self.requested_present_mode != mode {
            self.requested_present_mode = mode;
            self.configuration = None;
        }
    }

    /// Override the surface's desired maximum frame latency on the next frame.
    /// The backend may adjust the request. Pass `None` to restore its default.
    pub fn set_maximum_frame_latency(&mut self, latency: Option<NonZeroU32>) {
        if self.requested_frame_latency != latency {
            self.requested_frame_latency = latency;
            self.configuration = None;
        }
    }

    /// The requested mode, even when the surface uses the FIFO fallback.
    pub fn present_mode(&self) -> PresentMode {
        self.requested_present_mode
    }

    /// Mode of the current configured surface, if configured.
    pub fn active_present_mode(&self) -> Option<PresentMode> {
        self.configuration
            .as_ref()
            .map(|config| match config.present_mode {
                wgpu::PresentMode::Immediate => PresentMode::Immediate,
                wgpu::PresentMode::Mailbox => PresentMode::Mailbox,
                _ => PresentMode::Fifo,
            })
    }

    pub fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.adapter.get_info()
    }

    pub fn gpu_profiling_enabled(&self) -> bool {
        self.timer.lock().expect("GPU timer lock").is_some()
    }

    /// Take completed samples without waiting for the GPU.
    pub fn take_gpu_profiles(&mut self) -> Vec<GpuFrameProfile> {
        let Some(timer) = self.timer.get_mut().expect("GPU timer lock") else {
            return Vec::new();
        };
        let _ = self.device.poll(wgpu::PollType::Poll);
        timer.samples(self.queue.get_timestamp_period())
    }

    /// Upload vertices and indices for an indexed triangle list.
    pub fn create_mesh(&self, vertices: &[Vertex], indices: &[u16]) -> Result<Mesh, RenderError> {
        self.check_gpu()?;
        let index_count = validate_mesh(vertices.len(), indices)?;
        let limit = self.device.limits().max_buffer_size;
        for size in [
            std::mem::size_of_val(vertices),
            std::mem::size_of_val(indices),
        ] {
            if (size as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT) > limit {
                return Err(RenderError::InvalidMesh(
                    "buffer exceeds the GPU size limit",
                ));
            }
        }

        let vertex_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh vertices"),
                contents: bytemuck::cast_slice(vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let index_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh indices"),
                contents: bytemuck::cast_slice(indices),
                usage: wgpu::BufferUsages::INDEX,
            });
        self.check_gpu()?;
        Ok(Mesh {
            vertex_buffer,
            index_buffer,
            index_count,
            device: self.device.clone(),
        })
    }

    /// Clear the window with linear RGBA values and optionally draw an indexed mesh.
    ///
    /// Call from a redraw callback. A zero-sized window or a temporarily
    /// unavailable surface can skip the frame.
    pub fn render(
        &mut self,
        clear: [f64; 4],
        mesh: Option<&Mesh>,
    ) -> Result<FrameStatus, RenderError> {
        self.render_transformed(clear, mesh, Mat4::IDENTITY)
    }

    /// Clear the window and optionally draw a mesh transformed by a column-major
    /// model-view-projection matrix (`projection * view * model`).
    ///
    /// Mesh vertices start on the local Z = 0 plane. Call from a redraw callback.
    pub fn render_transformed(
        &mut self,
        clear: [f64; 4],
        mesh: Option<&Mesh>,
        model_view_projection: Mat4,
    ) -> Result<FrameStatus, RenderError> {
        self.check_gpu()?;
        if mesh.is_some_and(|mesh| mesh.device != self.device) {
            return Err(RenderError::ForeignMesh);
        }

        self.draw_frame(|renderer, frame, _| {
            if mesh.is_some() {
                renderer.queue.write_buffer(
                    &renderer.transform_buffer,
                    0,
                    bytemuck::bytes_of(&model_view_projection.to_cols_array()),
                );
            }
            renderer.present(frame, clear, None, |pass| {
                if let Some(mesh) = mesh {
                    let (_, pipeline) = renderer.pipeline.as_ref().expect("surface is configured");
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &renderer.transform_bind_group, &[]);
                    pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }
            })
        })
    }

    /// Upload a PNG from the asset store. An already uploaded revision is reused.
    pub fn load_sprite_texture(
        &mut self,
        assets: &AssetStore,
        id: AssetId,
    ) -> Result<(), RenderError> {
        self.check_gpu()?;
        let Some(revision) = assets.revision(id) else {
            return if self.sprites.contains(id) {
                Ok(())
            } else {
                Err(RenderError::MissingSpriteAsset(id))
            };
        };
        if self.sprites.has_revision(id, revision) {
            return Ok(());
        }
        let bytes = assets.get(id).expect("loaded asset has bytes");
        self.sprites
            .upload(&self.device, &self.queue, id, revision, &bytes)?;
        self.check_gpu()
    }

    /// Release a GPU texture without changing the source asset store.
    pub fn unload_sprite_texture(&mut self, id: AssetId) -> bool {
        self.sprites.unload(id)
    }

    /// Upload a sprite normal map as linear PNG data. A loaded revision is reused.
    /// The map is sampled only when its dimensions match the sprite's color texture.
    pub fn load_normal_map(&mut self, assets: &AssetStore, id: AssetId) -> Result<(), RenderError> {
        self.check_gpu()?;
        self.sprites
            .load_normal_map(&self.device, &self.queue, assets, id)?;
        self.check_gpu()
    }

    /// Release a GPU normal map without changing the source asset store.
    pub fn unload_normal_map(&mut self, id: AssetId) -> bool {
        self.sprites.unload_normal_map(id)
    }

    /// Clear the window and draw entities with a sprite and a transform.
    ///
    /// Textures must be uploaded first. Lower layers draw first, with ties
    /// resolved in ascending entity ID order.
    pub fn render_sprites(
        &mut self,
        clear: [f64; 4],
        world: &World,
        camera: &OrthographicCamera,
    ) -> Result<FrameStatus, RenderError> {
        self.render_sprites_with_text(clear, world, camera, &[])
    }

    /// Draw sprites in world space followed by text in logical window pixels.
    pub fn render_sprites_with_text(
        &mut self,
        clear: [f64; 4],
        world: &World,
        camera: &OrthographicCamera,
        text: &[TextRun<'_>],
    ) -> Result<FrameStatus, RenderError> {
        self.render_sprites_with_debug(clear, world, camera, &[], text)
    }

    /// Draw sprites, world-space debug lines, and screen-space text in that order.
    pub fn render_sprites_with_debug(
        &mut self,
        clear: [f64; 4],
        world: &World,
        camera: &OrthographicCamera,
        lines: &[DebugLine2d],
        text: &[TextRun<'_>],
    ) -> Result<FrameStatus, RenderError> {
        self.draw_scene(
            clear,
            (world, None),
            camera,
            lines,
            Overlay::Text(text),
            (None, None),
        )
    }

    /// Draw sprites and debug lines followed by UI in logical pixels.
    pub fn render_sprites_with_ui(
        &mut self,
        clear: [f64; 4],
        world: &World,
        camera: &OrthographicCamera,
        lines: &[DebugLine2d],
        ui: &UiFrame<'_>,
        response: UiResponse,
    ) -> Result<FrameStatus, RenderError> {
        self.render_tilemap_with_ui(clear, (world, None), camera, lines, ui, response)
    }

    /// Draw world sprites and lines followed by a clipped widget draw list.
    pub fn render_sprites_with_widgets(
        &mut self,
        clear: [f64; 4],
        world: &World,
        camera: &OrthographicCamera,
        lines: &[DebugLine2d],
        ui: &UiDrawList<'_>,
    ) -> Result<FrameStatus, RenderError> {
        self.draw_scene(
            clear,
            (world, None),
            camera,
            lines,
            Overlay::DrawList(ui),
            (None, None),
        )
    }

    /// Draw a tilemap and sprites in layer order, then debug lines and UI.
    pub fn render_tilemap_with_ui(
        &mut self,
        clear: [f64; 4],
        scene: (&World, Option<crate::TilemapDraw<'_>>),
        camera: &OrthographicCamera,
        lines: &[DebugLine2d],
        ui: &UiFrame<'_>,
        response: UiResponse,
    ) -> Result<FrameStatus, RenderError> {
        self.draw_scene(
            clear,
            scene,
            camera,
            lines,
            Overlay::Ui(ui, response),
            (None, None),
        )
    }

    /// Draw a tilemap, sprites, and world-space particles, followed by debug lines and UI.
    pub fn render_tilemap_with_particles(
        &mut self,
        clear: [f64; 4],
        scene: (&World, Option<crate::TilemapDraw<'_>>),
        camera: &OrthographicCamera,
        lines: &[DebugLine2d],
        ui: (&UiFrame<'_>, UiResponse),
        particles: &ParticleSystem2d,
    ) -> Result<FrameStatus, RenderError> {
        self.draw_scene(
            clear,
            scene,
            camera,
            lines,
            Overlay::Ui(ui.0, ui.1),
            ((!particles.is_empty()).then_some(particles), None),
        )
    }

    /// Draw a lit tilemap and sprites, then unlit particles, lines, and UI.
    pub fn render_tilemap_with_lighting(
        &mut self,
        clear: [f64; 4],
        scene: (&World, Option<crate::TilemapDraw<'_>>),
        camera: &OrthographicCamera,
        lines: &[DebugLine2d],
        ui: (&UiFrame<'_>, UiResponse),
        effects: (&ParticleSystem2d, Lighting2d<'_>),
    ) -> Result<FrameStatus, RenderError> {
        self.draw_scene(
            clear,
            scene,
            camera,
            lines,
            Overlay::Ui(ui.0, ui.1),
            (
                (!effects.0.is_empty()).then_some(effects.0),
                Some(effects.1),
            ),
        )
    }

    /// Compile and register a WGSL sprite material for opt-in 2D passes.
    pub fn create_material_2d(
        &mut self,
        assets: &AssetStore,
        source: AssetId,
        parameters: MaterialParameters2d,
    ) -> Result<Material2dId, MaterialError2d> {
        self.sprites
            .create_material(&self.device, assets, source, parameters)
    }

    pub fn set_material_parameters_2d(
        &mut self,
        id: Material2dId,
        parameters: MaterialParameters2d,
    ) -> Result<(), MaterialError2d> {
        self.sprites
            .set_material_parameters(&self.queue, id, parameters)
    }

    /// Bind an offscreen linear texture read by `material_sample_input` in WGSL.
    /// Passing `None` supplies a transparent black pixel.
    pub fn set_material_input_2d(
        &mut self,
        material: Material2dId,
        input: Option<RenderTarget2dId>,
    ) -> Result<(), MaterialInputError2d> {
        let input = input
            .map(|id| self.targets.get(id).map(|target| (id, &target.view)))
            .transpose()?;
        self.sprites
            .set_material_input(&self.device, material, input)?;
        Ok(())
    }

    /// Replace the shader only after successful validation of the new asset revision.
    pub fn reload_material_2d(
        &mut self,
        assets: &AssetStore,
        id: Material2dId,
    ) -> Result<bool, MaterialError2d> {
        self.sprites.reload_material(&self.device, assets, id)
    }

    pub fn remove_material_2d(&mut self, id: Material2dId) -> bool {
        self.sprites.remove_material(id)
    }

    /// Allocate a fixed-size, linear RGBA render target owned by this renderer.
    pub fn create_render_target_2d(
        &mut self,
        size: PhysicalSize<u32>,
    ) -> Result<RenderTarget2dId, RenderTargetError> {
        self.targets.create(&self.device, size)
    }

    pub fn remove_render_target_2d(&mut self, id: RenderTarget2dId) -> bool {
        self.sprites.detach_material_input(&self.device, id);
        self.targets.remove(id)
    }

    /// Draw the world and particles into a fixed-size target for later composition.
    /// Debug lines and UI are window overlays and are omitted from this capture.
    pub fn render_scene_to_target_2d(
        &mut self,
        id: RenderTarget2dId,
        frame: Frame2d<'_>,
    ) -> Result<(), SceneRenderError2d> {
        self.check_gpu()?;
        let target = self.targets.get(id)?;
        if self.sprites.samples_target(frame.world, id) {
            return Err(RenderTargetError::AliasedTarget.into());
        }
        let size = target.size;
        let projection = frame
            .camera
            .view_projection(size)
            .ok_or(RenderError::InvalidCamera)?;
        self.sprites.configure(&self.device, SCENE_FORMAT);
        if frame.particles.is_some() {
            self.sprites.ensure_font(&self.device, &self.queue);
        }
        let (draws, shadows) = self.prepare_world_2d(&frame, size, projection)?;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.encode_world_2d(
            &mut encoder,
            &target.view,
            frame.clear,
            draws.as_ref(),
            shadows,
            None,
        );
        self.queue.submit([encoder.finish()]);
        self.check_gpu()?;
        Ok(())
    }

    /// Render a linear scene, composite its effects, then draw window overlays.
    pub fn render_scene_2d(
        &mut self,
        frame: Frame2d<'_>,
        options: RenderOptions2d<'_>,
    ) -> Result<FrameStatus, SceneRenderError2d> {
        let overlay = frame.ui.map_or(Overlay::Text(&[]), |(ui, response)| {
            Overlay::Ui(ui, response)
        });
        self.draw_frame(|renderer, surface_frame, window_size| {
            renderer.present_scene_2d(surface_frame, window_size, frame, options, overlay, None)
        })
    }

    /// Measure this native frame with a bounded wait for its GPU submission
    /// before presentation. Use the asynchronous renderer for display pacing.
    /// Returns `None` if no surface frame was acquired.
    pub fn render_scene_2d_profiled(
        &mut self,
        frame: Frame2d<'_>,
        options: RenderOptions2d<'_>,
    ) -> Result<Option<SceneFrameProfile>, SceneRenderError2d> {
        self.render_scene_2d_profiled_with_targets(frame, options, [])
    }

    /// Profile the scene and an ordered sequence of offscreen passes as one
    /// frame. Offscreen passes start after acquisition so their GPU work is
    /// included in the measured interval even if acquiring the surface stalls.
    pub fn render_scene_2d_profiled_with_targets<'a>(
        &mut self,
        frame: Frame2d<'_>,
        options: RenderOptions2d<'_>,
        inputs: impl IntoIterator<Item = (RenderTarget2dId, Frame2d<'a>)>,
    ) -> Result<Option<SceneFrameProfile>, SceneRenderError2d> {
        let started = Instant::now();
        let mut profile = None;
        let overlay = frame.ui.map_or(Overlay::Text(&[]), |(ui, response)| {
            Overlay::Ui(ui, response)
        });
        self.draw_frame(|renderer, surface_frame, window_size| {
            let acquired = Instant::now();
            let sample = profile.insert(SceneFrameProfile {
                surface: acquired.duration_since(started),
                cpu: Duration::ZERO,
                gpu_wait: Duration::ZERO,
            });
            for (target, input) in inputs {
                renderer.render_scene_to_target_2d(target, input)?;
            }
            renderer.present_scene_2d(
                surface_frame,
                window_size,
                frame,
                options,
                overlay,
                Some((acquired, sample)),
            )
        })?;
        Ok(profile)
    }

    /// Composite a scene and then draw the supplied widget list in logical pixels.
    /// The widget list takes the place of the legacy UI overlay in the frame.
    pub fn render_scene_with_widgets_2d(
        &mut self,
        frame: Frame2d<'_>,
        options: RenderOptions2d<'_>,
        ui: &UiDrawList<'_>,
    ) -> Result<FrameStatus, SceneRenderError2d> {
        self.draw_frame(|renderer, surface_frame, window_size| {
            renderer.present_scene_2d(
                surface_frame,
                window_size,
                frame,
                options,
                Overlay::DrawList(ui),
                None,
            )
        })
    }

    fn present_scene_2d(
        &mut self,
        surface_frame: wgpu::SurfaceTexture,
        window_size: PhysicalSize<u32>,
        frame: Frame2d<'_>,
        options: RenderOptions2d<'_>,
        overlay: Overlay<'_>,
        profile: Option<(Instant, &mut SceneFrameProfile)>,
    ) -> Result<(), SceneRenderError2d> {
        let format = surface_frame.texture.format();
        let overlay_format = if format.has_srgb_suffix() {
            format
        } else {
            SCENE_FORMAT
        };
        if !format.has_srgb_suffix() {
            if self
                .linear_overlay
                .as_ref()
                .is_none_or(|target| target.size != window_size)
            {
                self.linear_overlay = Some(Target2d::new(
                    &self.device,
                    window_size,
                    "2D linear window composite",
                )?);
            }
        } else {
            self.linear_overlay = None;
        }
        let size = options
            .pixel_perfect
            .map_or(window_size, |mode| mode.virtual_size);
        let post = self
            .post
            .get_or_insert_with(|| PostProcessor::new(&self.device));
        post.prepare(&self.device, size, overlay_format)?;
        let projection = frame
            .camera
            .view_projection(size)
            .ok_or(RenderError::InvalidCamera)?;
        self.sprites.configure(&self.device, SCENE_FORMAT);
        self.sprites.configure(&self.device, overlay_format);
        if !overlay.is_empty() || frame.particles.is_some() {
            self.sprites.ensure_font(&self.device, &self.queue);
        }
        self.sprites.prepare_unicode(
            &self.device,
            &self.queue,
            overlay,
            self.window.scale_factor(),
        )?;
        let debug = if frame.debug_lines.is_empty() {
            None
        } else {
            let overlay_projection = options.pixel_perfect.map_or(projection, |mode| {
                pixel_debug_projection(projection, mode, window_size)
            });
            Some(self.prepare_debug_lines(frame.debug_lines, overlay_format, overlay_projection)?)
        };

        let (draws, shadows) = self.prepare_world_2d(&frame, size, projection)?;
        let target = &self
            .post
            .as_ref()
            .expect("prepared post processor")
            .scene()
            .view;
        let surface_view = surface_frame.texture.create_view(&Default::default());
        let overlay_view = self
            .linear_overlay
            .as_ref()
            .map_or(&surface_view, |target| &target.view);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut timer = self.timer.lock().expect("GPU timer lock");
        let probe = timer.as_ref().and_then(GpuTimer::available_slot);
        let active_timer = timer.as_ref().filter(|_| probe.is_some());
        self.encode_world_2d(
            &mut encoder,
            target,
            frame.clear,
            draws.as_ref(),
            shadows,
            active_timer,
        );
        drop(draws);
        let transition = options
            .transition
            .map(|transition| {
                self.targets
                    .get(transition.from)
                    .map(|target| (target, transition))
            })
            .transpose()?;
        self.post
            .as_mut()
            .expect("prepared post processor")
            .encode(
                &self.device,
                &mut encoder,
                overlay_view,
                window_size,
                options.effects,
                transition,
                options.pixel_perfect,
            )?;
        let overlay = if !overlay.is_empty() {
            self.sprites.prepare(
                &self.device,
                (&World::new(), None),
                Mat4::IDENTITY,
                (overlay, None, false),
                (window_size, self.window.scale_factor(), overlay_format),
            )?
        } else {
            None
        };
        if debug.is_some() || overlay.is_some() {
            let mut pass = color_pass(&mut encoder, overlay_view, wgpu::LoadOp::Load, None);
            if let Some((buffer, count)) = &debug {
                if let Some(mode) = options.pixel_perfect {
                    let ([x, y], extent) = pixel_destination(window_size, mode.virtual_size);
                    pass.set_scissor_rect(
                        x.max(0) as u32,
                        y.max(0) as u32,
                        extent.width.min(window_size.width),
                        extent.height.min(window_size.height),
                    );
                }
                let (_, pipeline) = self.line_pipeline.as_ref().expect("lines configured");
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.transform_bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..*count, 0..1);
                pass.set_scissor_rect(0, 0, window_size.width, window_size.height);
            }
            if let Some(overlay) = &overlay {
                overlay.draw(&mut pass);
            }
        }
        if self.linear_overlay.is_some() {
            self.post
                .as_mut()
                .expect("prepared post processor")
                .encode_linear_surface(
                    &self.device,
                    &mut encoder,
                    overlay_view,
                    &surface_view,
                    window_size,
                    format,
                );
        }
        if let (Some(probe), Some(timer)) = (probe, timer.as_ref()) {
            timer.resolve(&mut encoder, probe, shadows.is_some());
        }
        let submission = self.queue.submit([encoder.finish()]);
        let submitted = profile.as_ref().map(|_| Instant::now());
        if let (Some(probe), Some(timer)) = (probe, timer.as_mut()) {
            timer.map(probe, shadows.is_some());
        }
        drop(timer);
        if let (Some((acquired, sample)), Some(submitted)) = (profile, submitted) {
            let submission = submission.ok_or_else(|| {
                RenderError::Gpu("frame profiling submission was rejected".to_owned())
            })?;
            sample.cpu = submitted.duration_since(acquired);
            self.device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(2)),
                })
                .map_err(|error| RenderError::Gpu(format!("frame profiling wait: {error}")))?;
            sample.gpu_wait = submitted.elapsed();
        }
        self.check_gpu()?;
        self.window.pre_present_notify();
        self.queue.present(surface_frame);
        self.check_gpu()?;
        Ok(())
    }

    fn prepare_world_2d(
        &self,
        frame: &Frame2d<'_>,
        size: PhysicalSize<u32>,
        projection: Mat4,
    ) -> Result<(Option<SpriteDraws<'_>>, Option<PreparedShadows>), RenderError> {
        let shadows = frame
            .lighting
            .map(|lighting| {
                self.sprites
                    .lighting
                    .prepare(&self.queue, lighting, projection, size)
            })
            .transpose()?;
        let draws = self.sprites.prepare(
            &self.device,
            (
                frame.world,
                frame.tilemap.map(|tiles| (tiles, frame.camera)),
            ),
            projection,
            (Overlay::Text(&[]), frame.particles, shadows.is_some()),
            (size, 1.0, SCENE_FORMAT),
        )?;
        Ok((draws, shadows))
    }

    fn encode_world_2d(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        [r, g, b, a]: [f64; 4],
        draws: Option<&SpriteDraws<'_>>,
        shadows: Option<PreparedShadows>,
        timer: Option<&GpuTimer>,
    ) {
        if let Some(shadows) = shadows {
            self.sprites
                .lighting
                .draw_mask(encoder, shadows, timer.map(|timer| timer.writes(2)));
        }
        let mut pass = color_pass(
            encoder,
            target,
            wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
            timer.map(|timer| timer.writes(0)),
        );
        if let Some(draws) = draws {
            draws.draw(&mut pass);
        }
    }

    fn draw_scene(
        &mut self,
        clear: [f64; 4],
        scene: (&World, Option<crate::TilemapDraw<'_>>),
        camera: &OrthographicCamera,
        lines: &[DebugLine2d],
        overlay: Overlay<'_>,
        effects: (Option<&ParticleSystem2d>, Option<Lighting2d<'_>>),
    ) -> Result<FrameStatus, RenderError> {
        let (particles, lighting) = effects;
        self.draw_frame(|renderer, frame, size| {
            let view_projection = camera
                .view_projection(size)
                .ok_or(RenderError::InvalidCamera)?;
            let config = renderer
                .configuration
                .as_ref()
                .expect("surface is configured");
            let format = config.format;
            renderer.sprites.configure(&renderer.device, format);
            let debug = if lines.is_empty() {
                None
            } else {
                Some(renderer.prepare_debug_lines(lines, format, view_projection)?)
            };
            if !overlay.is_empty() || particles.is_some() {
                renderer
                    .sprites
                    .ensure_font(&renderer.device, &renderer.queue);
            }
            renderer.sprites.prepare_unicode(
                &renderer.device,
                &renderer.queue,
                overlay,
                renderer.window.scale_factor(),
            )?;
            let shadows = lighting
                .map(|lighting| {
                    renderer.sprites.lighting.prepare(
                        &renderer.queue,
                        &lighting,
                        view_projection,
                        size,
                    )
                })
                .transpose()?;
            let draws = renderer.sprites.prepare(
                &renderer.device,
                (scene.0, scene.1.as_ref().map(|tiles| (*tiles, camera))),
                view_projection,
                (
                    if debug.is_some() {
                        Overlay::Text(&[])
                    } else {
                        overlay
                    },
                    particles,
                    shadows.is_some(),
                ),
                (size, renderer.window.scale_factor(), format),
            )?;
            let overlay = if debug.is_some() && !overlay.is_empty() {
                renderer.sprites.prepare(
                    &renderer.device,
                    (&World::new(), None),
                    view_projection,
                    (overlay, None, false),
                    (size, renderer.window.scale_factor(), format),
                )?
            } else {
                None
            };
            renderer.present(frame, clear, shadows, |pass| {
                if let Some(draws) = &draws {
                    draws.draw(pass);
                }
                if let Some((buffer, count)) = &debug {
                    let (_, pipeline) = renderer.line_pipeline.as_ref().expect("lines configured");
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &renderer.transform_bind_group, &[]);
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..*count, 0..1);
                }
                if let Some(overlay) = &overlay {
                    overlay.draw(pass);
                }
            })
        })
    }

    fn prepare_debug_lines(
        &mut self,
        lines: &[DebugLine2d],
        format: wgpu::TextureFormat,
        view_projection: Mat4,
    ) -> Result<(wgpu::Buffer, u32), RenderError> {
        let count = lines
            .len()
            .checked_mul(2)
            .and_then(|count| u32::try_from(count).ok())
            .filter(|&count| {
                u64::from(count) * size_of::<Vertex>() as u64
                    <= self.device.limits().max_buffer_size
            })
            .ok_or(RenderError::TooManyDebugLines)?;
        if self
            .line_pipeline
            .as_ref()
            .is_none_or(|(previous, _)| *previous != format)
        {
            self.line_pipeline = Some((
                format,
                self.create_pipeline(format, wgpu::PrimitiveTopology::LineList),
            ));
        }
        let vertices: Vec<_> = lines
            .iter()
            .flat_map(|line| {
                [line.start, line.end].map(|point| Vertex {
                    position: point.to_array(),
                    color: line.color,
                })
            })
            .collect();
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("debug line vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
        self.queue.write_buffer(
            &self.transform_buffer,
            0,
            bytemuck::cast_slice(&view_projection.to_cols_array()),
        );
        Ok((buffer, count))
    }

    fn draw_frame<E: From<RenderError>>(
        &mut self,
        draw: impl FnOnce(&mut Self, wgpu::SurfaceTexture, PhysicalSize<u32>) -> Result<(), E>,
    ) -> Result<FrameStatus, E> {
        self.check_gpu()?;
        let limit = self.device.limits().max_texture_dimension_2d;
        let size = self.window.inner_size();
        if !validate_surface_size(size, limit)? {
            self.configuration = None;
            return Ok(FrameStatus::Skipped);
        }

        let mut pending = self.pending_recovery.take();
        let acquired = acquire_frame(&mut pending, |recovery| {
            if let Some(recovery) = recovery {
                if recovery == SurfaceRecovery::Recreate {
                    self.surface = self.instance.create_surface(Arc::clone(&self.window))?;
                    #[cfg(test)]
                    {
                        self.surface_recreations += 1;
                    }
                }
                self.configuration = None;
            }
            self.configure(size)?;
            #[cfg(test)]
            if std::mem::take(&mut self.simulate_surface_loss) {
                return Ok(FrameAction::from(CurrentSurfaceTexture::Lost));
            }
            Ok(FrameAction::from(self.surface.get_current_texture()))
        });
        self.pending_recovery = pending;
        match acquired {
            Ok(Some(frame)) => {
                draw(self, frame, size)?;
                Ok(FrameStatus::Presented)
            }
            Ok(None) => {
                self.check_gpu()?;
                Ok(FrameStatus::Skipped)
            }
            Err(RenderError::InvalidSurfaceFrame) => {
                self.check_gpu()?;
                Err(RenderError::InvalidSurfaceFrame.into())
            }
            Err(error) => Err(error.into()),
        }
    }

    fn check_gpu(&self) -> Result<(), RenderError> {
        if let Some(error) = self.gpu_error.lock().unwrap().as_ref() {
            return Err(RenderError::Gpu(error.clone()));
        }
        Ok(())
    }

    fn configure(&mut self, size: PhysicalSize<u32>) -> Result<(), RenderError> {
        if self
            .configuration
            .as_ref()
            .is_some_and(|config| config.width == size.width && config.height == size.height)
        {
            return Ok(());
        }
        let caps = self.surface.get_capabilities(&self.adapter);
        let format = surface_format(&caps.formats).ok_or(RenderError::IncompatibleSurface)?;
        let mut config = self
            .surface
            .get_default_config(&self.adapter, size.width, size.height)
            .ok_or(RenderError::IncompatibleSurface)?;
        config.format = format;
        config.present_mode = self.requested_present_mode.select(&caps.present_modes);
        if let Some(latency) = self.requested_frame_latency {
            config.desired_maximum_frame_latency = latency.get();
        }
        self.surface.configure(&self.device, &config);
        if self
            .pipeline
            .as_ref()
            .is_none_or(|(previous, _)| *previous != format)
        {
            self.pipeline = Some((
                format,
                self.create_pipeline(format, wgpu::PrimitiveTopology::TriangleList),
            ));
        }
        self.check_gpu()?;
        self.configuration = Some(config);
        Ok(())
    }

    fn create_pipeline(
        &self,
        format: wgpu::TextureFormat,
        topology: wgpu::PrimitiveTopology,
    ) -> wgpu::RenderPipeline {
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("colored geometry pipeline"),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vertex_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fragment_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    fn present(
        &self,
        frame: wgpu::SurfaceTexture,
        [r, g, b, a]: [f64; 4],
        shadows: Option<PreparedShadows>,
        draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) -> Result<(), RenderError> {
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("game frame"),
            });
        let mut timer = self.timer.lock().expect("GPU timer lock");
        let probe = timer.as_ref().and_then(GpuTimer::available_slot);
        let writes = |first| {
            timer
                .as_ref()
                .filter(|_| probe.is_some())
                .map(|timer| timer.writes(first))
        };
        if let Some(vertices) = shadows {
            self.sprites
                .lighting
                .draw_mask(&mut encoder, vertices, writes(2));
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("game render pass"),
                timestamp_writes: writes(0),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            draw(&mut pass);
        }
        if let (Some(probe), Some(timer)) = (probe, timer.as_ref()) {
            timer.resolve(&mut encoder, probe, shadows.is_some());
        }
        self.queue.submit([encoder.finish()]);
        if let (Some(probe), Some(timer)) = (probe, timer.as_mut()) {
            timer.map(probe, shadows.is_some());
        }
        self.check_gpu()?;
        self.window.pre_present_notify();
        self.queue.present(frame);
        self.check_gpu()
    }
}

fn pixel_debug_projection(
    projection: Mat4,
    mode: PixelPerfect2d,
    window: PhysicalSize<u32>,
) -> Mat4 {
    let ([x, y], extent) = pixel_destination(window, mode.virtual_size);
    let extent = Vec2::new(extent.width as f32, extent.height as f32);
    let window = Vec2::new(window.width as f32, window.height as f32);
    let scale = extent / window;
    let offset = (Vec2::new(x as f32, y as f32) * 2.0 + extent) / window - Vec2::ONE;
    Mat4::from_scale_rotation_translation(
        scale.extend(1.0),
        crate::Quat::IDENTITY,
        Vec2::new(offset.x, -offset.y).extend(0.0),
    ) * projection
}

fn color_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("2D color pass"),
        timestamp_writes,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

fn validate_surface_size(size: PhysicalSize<u32>, limit: u32) -> Result<bool, RenderError> {
    if size.width == 0 || size.height == 0 {
        return Ok(false);
    }
    if size.width > limit || size.height > limit {
        return Err(RenderError::SurfaceTooLarge(limit));
    }
    Ok(true)
}

fn surface_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::has_srgb_suffix)
        .or_else(|| formats.first().copied())
}

fn validate_mesh(vertex_count: usize, indices: &[u16]) -> Result<u32, RenderError> {
    if indices.is_empty() || !indices.len().is_multiple_of(3) {
        return Err(RenderError::InvalidMesh(
            "indices must describe complete triangles",
        ));
    }
    if indices
        .iter()
        .any(|&index| usize::from(index) >= vertex_count)
    {
        return Err(RenderError::InvalidMesh(
            "index is outside the vertex buffer",
        ));
    }
    u32::try_from(indices.len()).map_err(|_| RenderError::InvalidMesh("too many indices"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meshes_require_complete_triangles_and_valid_indices() {
        assert_eq!(validate_mesh(3, &[0, 1, 2]).unwrap(), 3);
        assert!(validate_mesh(3, &[]).is_err());
        assert!(validate_mesh(3, &[0, 1]).is_err());
        assert!(validate_mesh(3, &[0, 1, 3]).is_err());
    }

    #[test]
    fn zero_sized_surfaces_skip_frames() {
        assert!(!validate_surface_size(PhysicalSize::new(0, 720), 4096).unwrap());
        assert!(!validate_surface_size(PhysicalSize::new(1280, 0), 4096).unwrap());
        assert!(validate_surface_size(PhysicalSize::new(1280, 720), 4096).unwrap());
        assert!(matches!(
            validate_surface_size(PhysicalSize::new(4097, 720), 4096),
            Err(RenderError::SurfaceTooLarge(4096))
        ));
    }

    #[test]
    fn surface_errors_distinguish_retries_skips_and_invalid_frames() {
        use CurrentSurfaceTexture::{Lost, Occluded, Outdated, Timeout, Validation};

        assert!(matches!(
            FrameAction::from(Outdated),
            FrameAction::Retry(SurfaceRecovery::Reconfigure)
        ));
        assert!(matches!(
            FrameAction::from(Lost),
            FrameAction::Retry(SurfaceRecovery::Recreate)
        ));
        assert!(matches!(FrameAction::from(Timeout), FrameAction::Skip));
        assert!(matches!(FrameAction::from(Occluded), FrameAction::Skip));
        assert!(matches!(
            FrameAction::from(Validation),
            FrameAction::Invalid
        ));
    }

    #[test]
    fn lost_surface_recovers_then_presents() {
        let mut pending = None;
        let mut steps = [
            (None, FrameAction::Retry(SurfaceRecovery::Recreate)),
            (
                Some(SurfaceRecovery::Recreate),
                FrameAction::Present(7, None),
            ),
        ]
        .into_iter();
        let frame = acquire_frame(&mut pending, |requested| {
            let (expected, result) = steps.next().unwrap();
            assert_eq!(requested, expected);
            Ok(result)
        })
        .unwrap();
        assert_eq!(frame, Some(7));
        assert_eq!(pending, None);
        assert!(steps.next().is_none());
    }

    #[test]
    fn repeated_loss_retries_next_redraw_and_suboptimal_queues_reconfigure() {
        let mut pending = None;
        let mut steps = [None, Some(SurfaceRecovery::Recreate)].into_iter();
        assert_eq!(
            acquire_frame(&mut pending, |requested| {
                assert_eq!(requested, steps.next().unwrap());
                Ok(FrameAction::<()>::Retry(SurfaceRecovery::Recreate))
            })
            .unwrap(),
            None
        );
        assert_eq!(pending, Some(SurfaceRecovery::Recreate));
        assert_eq!(
            acquire_frame(&mut pending, |requested| {
                assert_eq!(requested, Some(SurfaceRecovery::Recreate));
                Ok(FrameAction::Present((), Some(SurfaceRecovery::Reconfigure)))
            })
            .unwrap(),
            Some(())
        );
        assert_eq!(pending, Some(SurfaceRecovery::Reconfigure));
        assert_eq!(
            acquire_frame(&mut pending, |requested| {
                assert_eq!(requested, Some(SurfaceRecovery::Reconfigure));
                Ok(FrameAction::<()>::Skip)
            })
            .unwrap(),
            None
        );
        assert_eq!(pending, None);
    }

    #[test]
    fn surface_format_prefers_srgb_with_a_supported_fallback() {
        use wgpu::TextureFormat::{Bgra8Unorm, Rgba8UnormSrgb};

        assert_eq!(
            surface_format(&[Bgra8Unorm, Rgba8UnormSrgb]),
            Some(Rgba8UnormSrgb)
        );
        assert_eq!(surface_format(&[Bgra8Unorm]), Some(Bgra8Unorm));
        assert_eq!(surface_format(&[]), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires an X11 display and a compatible graphics adapter"]
    fn injected_surface_loss_recovers_real_x11_window() {
        use winit::{
            application::ApplicationHandler,
            event::WindowEvent,
            event_loop::{ActiveEventLoop, EventLoop},
            platform::x11::EventLoopBuilderExtX11,
            window::WindowId,
        };

        #[derive(Default)]
        struct Smoke {
            renderer: Option<Renderer>,
            presentations: usize,
            attempts: usize,
        }

        impl ApplicationHandler for Smoke {
            fn resumed(&mut self, events: &ActiveEventLoop) {
                let attributes = Window::default_attributes()
                    .with_title("Surface recovery")
                    .with_inner_size(PhysicalSize::new(320, 180));
                let window = Arc::new(events.create_window(attributes).unwrap());
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                self.renderer = Some(runtime.block_on(Renderer::new(window.clone())).unwrap());
                window.request_redraw();
            }

            fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
                if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
                    events.exit();
                    return;
                }
                if !matches!(event, WindowEvent::RedrawRequested) {
                    return;
                }
                self.attempts += 1;
                assert!(self.attempts <= 60, "surface never resumed presentation");
                let renderer = self.renderer.as_mut().unwrap();
                let color = if self.presentations == 0 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0, 1.0, 0.0, 1.0]
                };
                if renderer.render(color, None).unwrap() == FrameStatus::Presented {
                    self.presentations += 1;
                    if self.presentations == 1 {
                        assert_eq!(renderer.active_present_mode(), Some(PresentMode::Fifo));
                        renderer.set_present_mode(PresentMode::Mailbox);
                        assert_eq!(renderer.present_mode(), PresentMode::Mailbox);
                    } else if self.presentations == 2 {
                        let caps = renderer.surface.get_capabilities(&renderer.adapter);
                        assert_eq!(
                            renderer.configuration.as_ref().unwrap().present_mode,
                            PresentMode::Mailbox.select(&caps.present_modes)
                        );
                        renderer.simulate_surface_loss = true;
                    } else {
                        assert!(!renderer.simulate_surface_loss);
                        assert_eq!(renderer.surface_recreations, 1);
                        let caps = renderer.surface.get_capabilities(&renderer.adapter);
                        assert_eq!(
                            renderer.configuration.as_ref().unwrap().present_mode,
                            PresentMode::Mailbox.select(&caps.present_modes)
                        );
                    }
                    if self.presentations == 4 {
                        events.exit();
                        return;
                    }
                }
                renderer.window.request_redraw();
            }
        }

        let events = EventLoop::builder()
            .with_x11()
            .with_any_thread(true)
            .build()
            .unwrap();
        let mut smoke = Smoke::default();
        events.run_app(&mut smoke).unwrap();
        assert_eq!(smoke.presentations, 4);
    }

    #[test]
    fn presentation_mode_uses_supported_request_or_fifo() {
        let caps = [wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox];
        assert_eq!(
            PresentMode::default().select(&caps),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            PresentMode::Mailbox.select(&caps),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            PresentMode::Immediate.select(&caps),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            PresentMode::Immediate.select(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Immediate]),
            wgpu::PresentMode::Immediate
        );
    }
}
