use std::{cell::Cell, collections::HashMap, io::Cursor, ops::Range};

use wgpu::util::DeviceExt;

use crate::{
    Animator, AssetId, AssetStore, Entity, Mat4, ParticleSystem2d, PhysicalSize, RenderError,
    TextRun, Transform, UiDrawItem, UiDrawList, UiFrame, UiItem, UiPanel, UiRect, UiResponse, Vec2,
    World, logical_viewport,
};

use super::{
    atlas::{AtlasLayout, Rect, pad_image},
    feel::SpriteFlash2d,
    material::{
        MATERIAL_FORMAT, Material2dId, MaterialError2d, MaterialGpu, MaterialParameters2d,
        SpriteMaterial2d,
    },
    text,
    unicode_text::GlyphKey,
};

const ATLAS_EXTENT: u32 = 512;
const FULL_UV: [[f32; 2]; 2] = [[0.0, 0.0], [1.0, 1.0]];

#[derive(Clone, Copy)]
pub(crate) enum Overlay<'a> {
    Text(&'a [TextRun<'a>]),
    Ui(&'a UiFrame<'a>, UiResponse),
    DrawList(&'a UiDrawList<'a>),
}

impl Overlay<'_> {
    pub(crate) fn is_empty(self) -> bool {
        match self {
            Self::Text(text) => text.is_empty(),
            Self::Ui(frame, _) => frame.items.is_empty(),
            Self::DrawList(list) => list.items.is_empty(),
        }
    }
}

struct Texture {
    image: wgpu::Texture,
    group: wgpu::BindGroup,
}

struct AtlasPage {
    texture: Texture,
    layout: AtlasLayout,
}

enum Placement {
    Atlas { page: usize, rect: Rect },
    Dedicated(Texture),
}

const GLYPH_ATLAS_EXTENT: u32 = 1024;
const MAX_GLYPH_PAGES: usize = 8;

struct CachedGlyph {
    page: usize,
    rect: Rect,
    offset: Vec2,
}

struct CachedTexture {
    placement: Placement,
    revision: u64,
    warned_invalid_frame: Cell<bool>,
}

/// A normal map in the same pixel layout as the sprite's color texture.
/// RGB stores tangent-space XYZ with positive Y pointing toward the top.
#[derive(Clone, Copy, Debug)]
pub struct NormalMap2d(pub AssetId);

struct NormalTexture {
    revision: u64,
    warned_mismatch: Cell<bool>,
    image: wgpu::Texture,
    group: wgpu::BindGroup,
}

type MaterialBindings<'a> = (&'a wgpu::RenderPipeline, &'a wgpu::BindGroup);

type SpriteBindings<'a> = (
    &'a wgpu::BindGroup,
    &'a wgpu::BindGroup,
    Option<MaterialBindings<'a>>,
);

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
    tint: [f32; 4],
    world: [f32; 3],
    normal_uv: [f32; 2],
    tangent: [f32; 4],
    flash: [f32; 4],
    local_uv: [f32; 2],
}

pub(crate) struct SpriteRenderer {
    shader: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    layout: wgpu::BindGroupLayout,
    normal_layout: wgpu::BindGroupLayout,
    flat_normal: NormalTexture,
    normals: HashMap<AssetId, NormalTexture>,
    pub(crate) lighting: super::lighting::LightingGpu,
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    materials: MaterialGpu,
    material_pipeline_layout: wgpu::PipelineLayout,
    textures: HashMap<AssetId, CachedTexture>,
    pages: Vec<Option<AtlasPage>>,
    font: Option<Texture>,
    glyph_atlases: Vec<AtlasPage>,
    glyphs: HashMap<GlyphKey, Option<CachedGlyph>>,
}

pub(crate) struct SpriteDraws<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    draws: Vec<(SpriteBindings<'a>, Range<u32>)>,
    lighting: &'a wgpu::BindGroup,
}

impl SpriteDraws<'_> {
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let mut current_pipeline = None;
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.set_bind_group(2, self.lighting, &[]);
        for ((texture, normal, material), range) in &self.draws {
            let pipeline = material.map_or(self.pipeline, |(pipeline, _)| pipeline);
            if current_pipeline != Some(pipeline) {
                pass.set_pipeline(pipeline);
                current_pipeline = Some(pipeline);
            }
            if let Some((_, parameters)) = material {
                pass.set_bind_group(3, *parameters, &[]);
            }
            pass.set_bind_group(0, *texture, &[]);
            pass.set_bind_group(1, *normal, &[]);
            pass.draw(range.clone(), 0..1);
        }
    }
}

impl SpriteRenderer {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/sprite.wgsl"));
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
        let normal_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sprite normal texture layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let flat_normal = create_normal_texture(device, &normal_layout, 1, 1, 0);
        upload_rect(
            queue,
            &flat_normal.image,
            Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            &[128, 128, 255, 255],
        );
        let lighting = super::lighting::LightingGpu::new(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprite pipeline layout"),
            bind_group_layouts: &[Some(&layout), Some(&normal_layout), Some(&lighting.layout)],
            immediate_size: 0,
        });
        let materials = MaterialGpu::new(device);
        let material_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("custom sprite material pipeline layout"),
                bind_group_layouts: &[
                    Some(&layout),
                    Some(&normal_layout),
                    Some(&lighting.layout),
                    Some(&materials.layout),
                ],
                immediate_size: 0,
            });
        Self {
            shader,
            sampler,
            layout,
            normal_layout,
            flat_normal,
            normals: HashMap::new(),
            lighting,
            pipeline_layout,
            pipelines: HashMap::new(),
            materials,
            material_pipeline_layout,
            textures: HashMap::new(),
            pages: Vec::new(),
            font: None,
            glyph_atlases: Vec::new(),
            glyphs: HashMap::new(),
        }
    }

    pub(crate) fn contains(&self, id: AssetId) -> bool {
        self.textures.contains_key(&id)
    }

    pub(crate) fn has_revision(&self, id: AssetId, revision: u64) -> bool {
        self.textures
            .get(&id)
            .is_some_and(|texture| texture.revision == revision)
    }

    pub(crate) fn unload(&mut self, id: AssetId) -> bool {
        let Some(texture) = self.textures.remove(&id) else {
            return false;
        };
        self.release(texture.placement);
        true
    }

    fn release(&mut self, placement: Placement) {
        if let Placement::Atlas { page, rect } = placement {
            let slot = &mut self.pages[page];
            let entry = slot.as_mut().expect("live placement has a page");
            entry.layout.release(rect);
            if entry.layout.is_empty() {
                *slot = None;
            }
        }
    }

    pub(crate) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: AssetId,
        revision: u64,
        bytes: &[u8],
    ) -> Result<(), RenderError> {
        let limit = device.limits().max_texture_dimension_2d;
        let decoded =
            decode_png(bytes, limit).map_err(|source| RenderError::SpriteImage { id, source })?;
        let (width, height) = decoded.dimensions();
        if let Some(texture) = self.textures.get_mut(&id)
            && let Placement::Atlas { page, rect } = texture.placement
            && rect.width == width + 2
            && rect.height == height + 2
        {
            upload_rect(
                queue,
                &self.pages[page].as_ref().unwrap().texture.image,
                rect,
                &pad_image(&decoded),
            );
            texture.revision = revision;
            texture.warned_invalid_frame.set(false);
            return Ok(());
        }
        let placement =
            if width <= ATLAS_EXTENT - 2 && height <= ATLAS_EXTENT - 2 && ATLAS_EXTENT <= limit {
                let existing = self.pages.iter_mut().enumerate().find_map(|(index, page)| {
                    let rect = page.as_mut()?.layout.allocate(width, height)?;
                    Some((index, rect))
                });
                let (page, rect) = existing.unwrap_or_else(|| {
                    let mut layout = AtlasLayout::new(ATLAS_EXTENT);
                    let rect = layout.allocate(width, height).expect("sprite fits page");
                    let texture =
                        self.create_texture(device, ATLAS_EXTENT, ATLAS_EXTENT, "sprite atlas");
                    let page = Some(AtlasPage { texture, layout });
                    if let Some(index) = self.pages.iter().position(Option::is_none) {
                        self.pages[index] = page;
                        (index, rect)
                    } else {
                        self.pages.push(page);
                        (self.pages.len() - 1, rect)
                    }
                });
                upload_rect(
                    queue,
                    &self.pages[page].as_ref().unwrap().texture.image,
                    rect,
                    &pad_image(&decoded),
                );
                Placement::Atlas { page, rect }
            } else {
                let texture =
                    self.create_texture(device, width, height, "dedicated sprite texture");
                upload_rect(
                    queue,
                    &texture.image,
                    Rect {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    },
                    decoded.as_raw(),
                );
                Placement::Dedicated(texture)
            };
        if let Some(previous) = self.textures.insert(
            id,
            CachedTexture {
                placement,
                revision,
                warned_invalid_frame: Cell::new(false),
            },
        ) {
            self.release(previous.placement);
        }
        Ok(())
    }

    pub(crate) fn ensure_font(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.font.is_none() {
            let texture =
                self.create_texture(device, text::FONT_WIDTH, text::FONT_HEIGHT, "bitmap font");
            upload_rect(
                queue,
                &texture.image,
                Rect {
                    x: 0,
                    y: 0,
                    width: text::FONT_WIDTH,
                    height: text::FONT_HEIGHT,
                },
                &text::bitmap(),
            );
            self.font = Some(texture);
        }
    }

    pub(crate) fn prepare_unicode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        overlay: Overlay<'_>,
        scale: f64,
    ) -> Result<(), RenderError> {
        let Overlay::DrawList(list) = overlay else {
            return Ok(());
        };
        let mut keys = Vec::new();
        for entry in &list.items {
            if let UiDrawItem::Unicode(run) = entry.item {
                run.layout(|glyph| keys.push(GlyphKey::new(glyph, run.font_size, scale)));
            }
        }
        // A long-running game may pass through many font sizes. Recycle the
        // cache on overflow, retaining room for all glyphs in this frame.
        if self.cache_glyphs(device, queue, &keys).is_err() {
            self.glyphs.clear();
            self.glyph_atlases.clear();
            self.cache_glyphs(device, queue, &keys)?;
        }
        Ok(())
    }

    fn cache_glyphs(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        keys: &[GlyphKey],
    ) -> Result<(), RenderError> {
        for &key in keys {
            if self.glyphs.contains_key(&key) {
                continue;
            }
            let Some((offset, bitmap)) = key.rasterize() else {
                self.glyphs.insert(key, None);
                continue;
            };
            let (width, height) = bitmap.dimensions();
            if width == 0 || height == 0 {
                self.glyphs.insert(key, None);
                continue;
            }
            let placement = self
                .glyph_atlases
                .iter_mut()
                .enumerate()
                .find_map(|(page, atlas)| {
                    atlas
                        .layout
                        .allocate(width, height)
                        .map(|rect| (page, rect))
                });
            let (page, rect) = if let Some(placement) = placement {
                placement
            } else {
                if self.glyph_atlases.len() == MAX_GLYPH_PAGES {
                    return Err(RenderError::TooManySprites);
                }
                let mut layout = AtlasLayout::new(GLYPH_ATLAS_EXTENT);
                let rect = layout
                    .allocate(width, height)
                    .ok_or(RenderError::TooManySprites)?;
                let texture = self.create_texture(
                    device,
                    GLYPH_ATLAS_EXTENT,
                    GLYPH_ATLAS_EXTENT,
                    "Unicode glyph atlas",
                );
                let page = self.glyph_atlases.len();
                self.glyph_atlases.push(AtlasPage { texture, layout });
                (page, rect)
            };
            upload_rect(
                queue,
                &self.glyph_atlases[page].texture.image,
                rect,
                &pad_image(&bitmap),
            );
            self.glyphs
                .insert(key, Some(CachedGlyph { page, rect, offset }));
        }
        Ok(())
    }

    fn create_texture(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        label: &str,
    ) -> Texture {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
        });
        let view = texture.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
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
        Texture {
            image: texture,
            group,
        }
    }

    pub(crate) fn load_normal_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        assets: &crate::AssetStore,
        id: AssetId,
    ) -> Result<(), RenderError> {
        let Some(revision) = assets.revision(id) else {
            return if self.normals.contains_key(&id) {
                Ok(())
            } else {
                Err(RenderError::MissingSpriteAsset(id))
            };
        };
        if self
            .normals
            .get(&id)
            .is_some_and(|texture| texture.revision == revision)
        {
            return Ok(());
        }
        let bytes = assets.get(id).expect("loaded asset has bytes");
        let pixels = decode_png(&bytes, device.limits().max_texture_dimension_2d)
            .map_err(|source| RenderError::SpriteImage { id, source })?;
        let (width, height) = pixels.dimensions();
        let texture = create_normal_texture(device, &self.normal_layout, width, height, revision);
        upload_rect(
            queue,
            &texture.image,
            Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            &pixels,
        );
        self.normals.insert(id, texture);
        Ok(())
    }

    pub(crate) fn unload_normal_map(&mut self, id: AssetId) -> bool {
        self.normals.remove(&id).is_some()
    }

    pub(crate) fn configure(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        self.pipelines.entry(format).or_insert_with(|| {
            create_sprite_pipeline(device, &self.pipeline_layout, &self.shader, format)
        });
    }

    pub(crate) fn create_material(
        &mut self,
        device: &wgpu::Device,
        assets: &AssetStore,
        source: AssetId,
        parameters: MaterialParameters2d,
    ) -> Result<Material2dId, MaterialError2d> {
        self.materials.create(
            device,
            &self.material_pipeline_layout,
            assets,
            source,
            parameters,
        )
    }

    pub(crate) fn set_material_input(
        &mut self,
        device: &wgpu::Device,
        id: Material2dId,
        input: Option<(crate::RenderTarget2dId, &wgpu::TextureView)>,
    ) -> Result<(), MaterialError2d> {
        self.materials.set_input(device, id, input)
    }

    pub(crate) fn detach_material_input(
        &mut self,
        device: &wgpu::Device,
        id: crate::RenderTarget2dId,
    ) {
        self.materials.detach_input(device, id);
    }

    pub(crate) fn samples_target(&self, world: &World, target: crate::RenderTarget2dId) -> bool {
        self.materials.has_input(target)
            && world.query::<SpriteMaterial2d>().any(|(entity, material)| {
                self.materials
                    .get(material.0)
                    .is_some_and(|material| material.input == Some(target))
                    && world.get::<Sprite>(entity).is_some()
                    && world.get::<Transform>(entity).is_some()
            })
    }

    pub(crate) fn set_material_parameters(
        &self,
        queue: &wgpu::Queue,
        id: Material2dId,
        parameters: MaterialParameters2d,
    ) -> Result<(), MaterialError2d> {
        self.materials.set_parameters(queue, id, parameters)
    }

    pub(crate) fn reload_material(
        &mut self,
        device: &wgpu::Device,
        assets: &AssetStore,
        id: Material2dId,
    ) -> Result<bool, MaterialError2d> {
        self.materials
            .reload(device, &self.material_pipeline_layout, assets, id)
    }

    pub(crate) fn remove_material(&mut self, id: Material2dId) -> bool {
        self.materials.remove(id)
    }

    pub(crate) fn prepare(
        &self,
        device: &wgpu::Device,
        scene: (
            &World,
            Option<(crate::TilemapDraw<'_>, &crate::OrthographicCamera)>,
        ),
        view_projection: Mat4,
        layers: (Overlay<'_>, Option<&ParticleSystem2d>, bool),
        output: (PhysicalSize<u32>, f64, wgpu::TextureFormat),
    ) -> Result<Option<SpriteDraws<'_>>, RenderError> {
        let (viewport, scale_factor, format) = output;
        let (world, tilemap) = scene;
        let (overlay, particles, lit) = layers;
        let mut quads = Vec::new();
        if let Some((tiles, camera)) = tilemap {
            if !tiles.map.matches(tiles.tileset) {
                return Err(crate::TilemapError::InvalidTileset.into());
            }
            quads.extend(tiles.map.visible(camera, viewport).filter_map(
                |(layer, center, cell)| {
                    let frame = tiles.tileset.frame(cell)?;
                    Some((
                        layer,
                        tiles.texture,
                        tiles.map.tile_size(),
                        Mat4::from_translation(center.extend(0.0)),
                        Some(frame),
                        None,
                        [0.0; 4],
                        None,
                    ))
                },
            ));
        }
        quads.extend(
            ordered_sprites(world)
                .into_iter()
                .map(|(entity, sprite, transform)| {
                    let matrix = world
                        .get::<crate::WorldTransform>(entity)
                        .map_or_else(|| transform.matrix(), |world| world.0);
                    let frame = world
                        .get::<Animator>(entity)
                        .map(Animator::frame)
                        .or_else(|| world.get::<crate::SpriteFrame>(entity).copied());
                    (
                        sprite.layer,
                        sprite.texture,
                        sprite.size,
                        matrix,
                        frame,
                        world.get::<NormalMap2d>(entity).map(|normal| normal.0),
                        world
                            .get::<SpriteFlash2d>(entity)
                            .map_or([0.0; 4], SpriteFlash2d::vertex_value),
                        world
                            .get::<SpriteMaterial2d>(entity)
                            .map(|material| material.0),
                    )
                }),
        );
        // Keep row-major map order and entity ID order for equal layers. Tiles
        // draw before entities on the same layer.
        quads.sort_by_key(|quad| quad.0);
        let mut vertices = Vec::new();
        let mut draws = Vec::new();
        let vertex_limit = (device.limits().max_buffer_size / size_of::<SpriteVertex>() as u64)
            .min(u64::from(u32::MAX)) as usize;
        for (_, texture_id, size, matrix, frame, normal, flash, material) in quads {
            let material = material
                .filter(|_| format == MATERIAL_FORMAT)
                .and_then(|id| self.materials.get(id))
                .map(|material| (&material.pipeline, &material.group));
            let texture = self
                .textures
                .get(&texture_id)
                .ok_or(RenderError::SpriteTextureNotUploaded(texture_id))?;
            let (group, uv, width, height) = match &texture.placement {
                Placement::Atlas { page, rect } => (
                    &self.pages[*page].as_ref().unwrap().texture.group,
                    rect.uv(ATLAS_EXTENT),
                    rect.width - 2,
                    rect.height - 2,
                ),
                Placement::Dedicated(texture) => (
                    &texture.group,
                    FULL_UV,
                    texture.image.width(),
                    texture.image.height(),
                ),
            };
            let frame = frame.and_then(|frame| {
                let bounds = frame.normalized_bounds(width, height);
                if bounds.is_none() && !texture.warned_invalid_frame.replace(true) {
                    tracing::warn!(asset = ?texture_id, "sprite frame outside texture; drawing the complete image");
                }
                bounds
            }).unwrap_or(FULL_UV);
            let normal = normal
                .filter(|_| lit)
                .and_then(|id| self.normals.get(&id).map(|normal| (id, normal)))
                .and_then(|(id, normal)| {
                    let actual = (normal.image.width(), normal.image.height());
                    if actual == (width, height) {
                        return Some(normal);
                    }
                    if !normal.warned_mismatch.replace(true) {
                        tracing::warn!(normal = ?id, sprite = ?texture_id, ?actual,
                            expected = ?(width, height), "normal map dimensions differ from sprite; using a flat normal");
                    }
                    None
                })
                .unwrap_or(&self.flat_normal);
            let mut quad = quad_vertices(
                size,
                view_projection * matrix,
                frame_uv(uv, frame),
                [1.0; 4],
            );
            if lit {
                light_quad(&mut quad, matrix, frame);
            }
            for vertex in &mut quad {
                if !lit && material.is_some() {
                    let [x, y, _] = vertex.world;
                    let world = matrix * glam::Vec4::new(x, y, 0.0, 1.0);
                    vertex.world = [world.x, world.y, 0.0];
                }
                vertex.flash = flash;
            }
            append_quad(
                &mut vertices,
                &mut draws,
                vertex_limit,
                (group, &normal.group, material),
                quad,
            )?;
        }
        if let (Some(font), Some(particles)) = (&self.font, particles) {
            for (position, size, color) in particles.quads() {
                append_quad(
                    &mut vertices,
                    &mut draws,
                    vertex_limit,
                    (&font.group, &self.flat_normal.group, None),
                    quad_vertices(
                        Vec2::splat(size),
                        view_projection * Mat4::from_translation(position.extend(0.0)),
                        text::WHITE_UV,
                        color,
                    ),
                )?;
            }
        }
        let dimensions = logical_viewport(viewport, scale_factor);
        if let Some(font) = &self.font
            && dimensions.cmpgt(Vec2::ZERO).all()
        {
            let mut append = |rect: UiRect, uv, color: [f32; 4], clip, texture| {
                let Some((rect, uv)) = clip_ui_quad(rect, uv, clip) else {
                    return Ok(());
                };
                if !color.iter().all(|value| value.is_finite()) {
                    return Ok(());
                }
                let center = rect.position + rect.size * 0.5;
                let translation = center / dimensions * Vec2::new(2.0, -2.0) + Vec2::new(-1.0, 1.0);
                let size = rect.size / dimensions * 2.0;
                if !translation.is_finite() || !size.is_finite() {
                    return Ok(());
                }
                append_quad(
                    &mut vertices,
                    &mut draws,
                    vertex_limit,
                    (texture, &self.flat_normal.group, None),
                    quad_vertices(
                        size,
                        Mat4::from_translation(translation.extend(0.0)),
                        uv,
                        color,
                    ),
                )
            };

            let mut append_bitmap = |rect, uv, color| append(rect, uv, color, None, &font.group);
            match overlay {
                Overlay::Text(text) => {
                    for &run in text {
                        append_text(run, &mut append_bitmap)?;
                    }
                }
                Overlay::Ui(frame, response) => {
                    for item in &frame.items {
                        match *item {
                            UiItem::Panel(UiPanel { rect, color }) => {
                                append_bitmap(rect, text::WHITE_UV, color)?;
                            }
                            UiItem::Text(run) => append_text(run, &mut append_bitmap)?,
                            UiItem::Button(button) => {
                                let color = if response.pressed == Some(button.id) {
                                    button.pressed
                                } else if response.hovered == Some(button.id) {
                                    button.hovered
                                } else {
                                    button.normal
                                };
                                append_bitmap(button.rect, text::WHITE_UV, color)?;
                                append_text(button.label, &mut append_bitmap)?;
                            }
                        }
                    }
                }
                Overlay::DrawList(list) => {
                    for entry in &list.items {
                        let clip = entry.clip;
                        match entry.item {
                            UiDrawItem::Panel(UiPanel { rect, color }) => {
                                append(rect, text::WHITE_UV, color, clip, &font.group)?;
                            }
                            UiDrawItem::Text(run) => append_text(run, &mut |rect, uv, color| {
                                append(rect, uv, color, clip, &font.group)
                            })?,
                            UiDrawItem::Unicode(run) => {
                                let mut result = Ok(());
                                run.layout(|glyph| {
                                    if result.is_err() {
                                        return;
                                    }
                                    let key = GlyphKey::new(glyph, run.font_size, scale_factor);
                                    if let Some(Some(cached)) = self.glyphs.get(&key) {
                                        let scale = key.logical_scale(run.font_size);
                                        let rect = UiRect {
                                            position: glyph.origin + cached.offset * scale,
                                            size: Vec2::new(
                                                (cached.rect.width - 2) as f32,
                                                (cached.rect.height - 2) as f32,
                                            ) * scale,
                                        };
                                        result = append(
                                            rect,
                                            cached.rect.uv(GLYPH_ATLAS_EXTENT),
                                            run.color,
                                            clip,
                                            &self.glyph_atlases[cached.page].texture.group,
                                        );
                                    }
                                });
                                result?;
                            }
                            UiDrawItem::NineSlice(slice) => {
                                let Some(texture) = self.textures.get(&slice.texture) else {
                                    return Err(RenderError::SpriteTextureNotUploaded(
                                        slice.texture,
                                    ));
                                };
                                let (group, uv) = match &texture.placement {
                                    Placement::Atlas { page, rect } => (
                                        &self.pages[*page].as_ref().unwrap().texture.group,
                                        rect.uv(ATLAS_EXTENT),
                                    ),
                                    Placement::Dedicated(texture) => (&texture.group, FULL_UV),
                                };
                                for part in slice.parts() {
                                    append(
                                        part.rect,
                                        frame_uv(uv, part.uv),
                                        [1.0; 4],
                                        clip,
                                        group,
                                    )?;
                                }
                            }
                        }
                    }
                }
            }
        }
        if vertices.is_empty() {
            return Ok(None);
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("frame sprite vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let pipeline = self
            .pipelines
            .get(&format)
            .expect("sprite target format is configured");
        Ok(Some(SpriteDraws {
            pipeline,
            buffer,
            draws,
            lighting: self.lighting.group(lit),
        }))
    }
}

pub(super) fn create_sprite_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    const ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x2,
        2 => Float32x4,
        3 => Float32x3,
        4 => Float32x2,
        5 => Float32x4,
        6 => Float32x4,
        7 => Float32x2,
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sprite pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<SpriteVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &ATTRIBUTES,
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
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
    })
}

fn clip_ui_quad(
    rect: UiRect,
    uv: [[f32; 2]; 2],
    clip: Option<UiRect>,
) -> Option<(UiRect, [[f32; 2]; 2])> {
    if !rect.is_visible() {
        return None;
    }
    let Some(clip) = clip else {
        return Some((rect, uv));
    };
    if !clip.is_visible() {
        return None;
    }
    let start = rect.position.max(clip.position);
    let end = (rect.position + rect.size).min(clip.position + clip.size);
    let clipped = UiRect {
        position: start,
        size: end - start,
    };
    if !clipped.is_visible() {
        return None;
    }
    let [minimum, maximum] = uv.map(Vec2::from_array);
    let extent = maximum - minimum;
    let map = |point: Vec2| (minimum + (point - rect.position) / rect.size * extent).to_array();
    Some((clipped, [map(start), map(end)]))
}

fn append_text(
    run: TextRun<'_>,
    append: &mut impl FnMut(UiRect, [[f32; 2]; 2], [f32; 4]) -> Result<(), RenderError>,
) -> Result<(), RenderError> {
    if !run.position.is_finite() || !run.scale.is_finite() || run.scale <= 0.0 {
        return Ok(());
    }
    let size = Vec2::new(5.0, 7.0) * run.scale;
    for (position, uv) in text::glyphs(run) {
        append(UiRect { position, size }, uv, run.color)?;
    }
    Ok(())
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

fn upload_rect(queue: &wgpu::Queue, texture: &wgpu::Texture, rect: Rect, pixels: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: rect.x,
                y: rect.y,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(rect.width * 4),
            rows_per_image: Some(rect.height),
        },
        extent(rect.width, rect.height),
    );
}

fn append_quad<'a>(
    vertices: &mut Vec<SpriteVertex>,
    draws: &mut Vec<(SpriteBindings<'a>, Range<u32>)>,
    vertex_limit: usize,
    group: SpriteBindings<'a>,
    quad: [SpriteVertex; 6],
) -> Result<(), RenderError> {
    if vertices.len().saturating_add(quad.len()) > vertex_limit {
        return Err(RenderError::TooManySprites);
    }
    let start = vertices.len() as u32;
    vertices.extend(quad);
    append_draw(draws, group, start..vertices.len() as u32);
    Ok(())
}

fn append_draw<K: PartialEq>(draws: &mut Vec<(K, Range<u32>)>, key: K, range: Range<u32>) {
    if let Some((previous, accumulated)) = draws.last_mut()
        && *previous == key
    {
        accumulated.end = range.end;
    } else {
        draws.push((key, range));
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

fn frame_uv(texture: [[f32; 2]; 2], frame: [[f32; 2]; 2]) -> [[f32; 2]; 2] {
    frame.map(|[u, v]| {
        [
            texture[0][0] + (texture[1][0] - texture[0][0]) * u,
            texture[0][1] + (texture[1][1] - texture[0][1]) * v,
        ]
    })
}

fn quad_vertices(size: Vec2, matrix: Mat4, uv: [[f32; 2]; 2], tint: [f32; 4]) -> [SpriteVertex; 6] {
    let half = size * 0.5;
    let [[u0, v0], [u1, v1]] = uv;
    let top_left = ([-half.x, half.y], [u0, v0]);
    let bottom_left = ([-half.x, -half.y], [u0, v1]);
    let top_right = ([half.x, half.y], [u1, v0]);
    let bottom_right = ([half.x, -half.y], [u1, v1]);
    [
        (top_left, [0.0, 0.0]),
        (bottom_left, [0.0, 1.0]),
        (top_right, [1.0, 0.0]),
        (top_right, [1.0, 0.0]),
        (bottom_left, [0.0, 1.0]),
        (bottom_right, [1.0, 1.0]),
    ]
    .map(|(([x, y], uv), local_uv)| SpriteVertex {
        position: (matrix * glam::Vec4::new(x, y, 0.0, 1.0)).to_array(),
        uv,
        tint,
        world: [x, y, 0.0],
        normal_uv: [0.0; 2],
        tangent: [1.0, 0.0, 0.0, 1.0],
        flash: [0.0; 4],
        local_uv,
    })
}

fn create_normal_texture(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    width: u32,
    height: u32,
    revision: u64,
) -> NormalTexture {
    let image = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("linear sprite normal texture"),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
    });
    let view = image.create_view(&Default::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sprite normal texture binding"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    NormalTexture {
        warned_mismatch: Cell::new(false),
        image,
        group,
        revision,
    }
}

fn light_quad(quad: &mut [SpriteVertex; 6], model: Mat4, normal_uv: [[f32; 2]; 2]) {
    let [[u0, v0], [u1, v1]] = normal_uv;
    let x = model
        .x_axis
        .truncate()
        .truncate()
        .try_normalize()
        .unwrap_or(Vec2::X);
    let y = model.y_axis.truncate().truncate();
    let y = (y - x * y.dot(x))
        .try_normalize()
        .unwrap_or_else(|| x.perp());
    let tangent = [x.x, x.y, y.x, y.y];
    let uv = [[u0, v0], [u0, v1], [u1, v0], [u1, v0], [u0, v1], [u1, v1]];
    for (vertex, normal_uv) in quad.iter_mut().zip(uv) {
        let [x, y, _] = vertex.world;
        let world = model * glam::Vec4::new(x, y, 0.0, 1.0);
        vertex.world = [world.x, world.y, 1.0];
        vertex.normal_uv = normal_uv;
        vertex.tangent = tangent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AssetStore;

    const PNG: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/integration/game/resources/textures/diamond.png"
    ));

    #[test]
    fn clipping_keeps_texture_coordinates_aligned() {
        let target = UiRect {
            position: Vec2::new(4.0, 8.0),
            size: Vec2::new(8.0, 4.0),
        };
        let clip = UiRect {
            position: Vec2::new(6.0, 9.0),
            size: Vec2::new(4.0, 2.0),
        };
        let (cropped, uv) = clip_ui_quad(target, [[0.25, 0.25], [0.75, 0.75]], Some(clip)).unwrap();
        assert_eq!(cropped.position, clip.position);
        assert_eq!(cropped.size, clip.size);
        assert_eq!(uv, [[0.375, 0.375], [0.625, 0.625]]);
        assert!(
            clip_ui_quad(
                target,
                uv,
                Some(UiRect {
                    position: Vec2::ZERO,
                    size: Vec2::ONE
                })
            )
            .is_none()
        );
    }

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
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("integration/game/resources"),
        );
        let texture = assets.load("textures/diamond.png").unwrap();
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
    fn only_consecutive_textures_batch() {
        let mut draws = Vec::new();
        for (index, key) in ['a', 'a', 'b', 'a'].into_iter().enumerate() {
            let start = index as u32 * 6;
            append_draw(&mut draws, key, start..start + 6);
        }
        assert_eq!(draws, [('a', 0..12), ('b', 12..18), ('a', 18..24)]);
    }

    #[test]
    fn animation_frame_maps_inside_atlas_and_standalone_textures() {
        let source = crate::SpriteFrame {
            x: 8,
            y: 4,
            width: 8,
            height: 4,
        };
        let frame = source.normalized_bounds(32, 16).unwrap();
        assert_eq!(frame_uv(FULL_UV, frame), [[0.25, 0.25], [0.5, 0.5]]);
        assert_eq!(
            frame_uv([[0.125, 0.25], [0.375, 0.375]], frame),
            [[0.1875, 0.28125], [0.25, 0.3125]]
        );
        assert!(source.normalized_bounds(15, 16).is_none());
        assert!(
            crate::SpriteFrame {
                x: u32::MAX,
                ..source
            }
            .normalized_bounds(32, 16)
            .is_none()
        );
    }

    #[test]
    fn normals_use_frame_uv_and_rotate_with_the_sprite() {
        let model = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let frame = [[0.25, 0.5], [0.5, 0.75]];
        let atlas = [[0.125, 0.125], [0.25, 0.25]];
        let mut quad = quad_vertices(Vec2::ONE, model, frame_uv(atlas, frame), [1.0; 4]);
        light_quad(&mut quad, model, frame);
        assert_eq!(quad[0].normal_uv, frame[0]);
        assert_ne!(quad[0].normal_uv, quad[0].uv);
        assert!((Vec2::from_slice(&quad[0].tangent) - Vec2::Y).length() < 1e-6);
        assert!((Vec2::from_slice(&quad[0].tangent[2..]) + Vec2::X).length() < 1e-6);
        assert_eq!(quad[0].world[2], 1.0);
    }

    #[test]
    fn quad_is_centered_and_maps_texture_top_to_positive_y() {
        let quad = quad_vertices(Vec2::new(4.0, 2.0), Mat4::IDENTITY, FULL_UV, [1.0; 4]);
        assert_eq!(quad[0].position, [-2.0, 1.0, 0.0, 1.0]);
        assert_eq!(quad[0].uv, [0.0, 0.0]);
        assert_eq!(quad[5].position, [2.0, -1.0, 0.0, 1.0]);
        assert_eq!(quad[5].uv, [1.0, 1.0]);
        let moved = quad_vertices(
            Vec2::new(4.0, 2.0),
            Mat4::from_translation(crate::Vec3::X),
            FULL_UV,
            [1.0; 4],
        );
        assert_eq!(moved[0].position, [-1.0, 1.0, 0.0, 1.0]);
    }
}
