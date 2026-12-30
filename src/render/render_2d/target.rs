use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use thiserror::Error;
use winit::dpi::PhysicalSize;

pub(crate) const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
static NEXT_TARGET: AtomicU64 = AtomicU64::new(1);

/// An offscreen linear-color image owned by the renderer that created it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RenderTarget2dId(u64);

#[derive(Debug, Error)]
pub enum RenderTargetError {
    #[error("render target dimensions must be between 1 and {0} pixels")]
    InvalidSize(u32),
    #[error("render target identifier space is exhausted")]
    IdExhausted,
    #[error("render target does not belong to this renderer or was removed")]
    MissingTarget,
    #[error("a render pass cannot sample the target it writes to")]
    AliasedTarget,
}

pub(crate) struct Target2d {
    pub(crate) _texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) size: PhysicalSize<u32>,
}

impl Target2d {
    pub(crate) fn new(
        device: &wgpu::Device,
        size: PhysicalSize<u32>,
        label: &'static str,
    ) -> Result<Self, RenderTargetError> {
        let limit = device.limits().max_texture_dimension_2d;
        if size.width == 0 || size.height == 0 || size.width > limit || size.height > limit {
            return Err(RenderTargetError::InvalidSize(limit));
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Ok(Self {
            _texture: texture,
            view,
            size,
        })
    }
}

#[derive(Default)]
pub(crate) struct TargetStore {
    targets: HashMap<RenderTarget2dId, Target2d>,
}

impl TargetStore {
    pub(crate) fn create(
        &mut self,
        device: &wgpu::Device,
        size: PhysicalSize<u32>,
    ) -> Result<RenderTarget2dId, RenderTargetError> {
        let target = Target2d::new(device, size, "2D render target")?;
        let id = RenderTarget2dId(
            NEXT_TARGET
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .map_err(|_| RenderTargetError::IdExhausted)?,
        );
        self.targets.insert(id, target);
        Ok(id)
    }

    pub(crate) fn get(&self, id: RenderTarget2dId) -> Result<&Target2d, RenderTargetError> {
        self.targets
            .get(&id)
            .ok_or(RenderTargetError::MissingTarget)
    }

    pub(crate) fn remove(&mut self, id: RenderTarget2dId) -> bool {
        self.targets.remove(&id).is_some()
    }
}
