use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use futures_util::FutureExt;
use thiserror::Error;
use wgpu::util::DeviceExt;

use crate::{AssetId, AssetStore};

use super::sprite::create_sprite_pipeline;

pub(crate) const MATERIAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SPRITE_SHADER: &str = include_str!("shaders/sprite.wgsl");
const DEFAULT_FRAGMENT: &str = "return sprite_color(input);";
const MATERIAL_FRAGMENT: &str = "return material_color(sprite_color(input), input.uv, input.local_uv, input.world.xy, material_parameters);";
const MATERIAL_BINDINGS: &str =
    "\n@group(3) @binding(0) var<uniform> material_parameters: array<vec4<f32>, 4>;\n";
static NEXT_MATERIAL: AtomicU64 = AtomicU64::new(0);

/// Identifies a material owned by a renderer.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Material2dId(u64);

/// Optional ECS component for sprites drawn through the scene 2D renderer.
/// Sprites use the standard material when this handle has been removed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpriteMaterial2d(pub Material2dId);

/// Four application-defined uniform vectors passed to a material shader.
pub type MaterialParameters2d = [[f32; 4]; 4];

#[derive(Debug, Error)]
pub enum MaterialError2d {
    #[error("material shader asset {0:?} is not loaded")]
    MissingAsset(AssetId),
    #[error("material {0:?} is not registered with this renderer")]
    UnknownMaterial(Material2dId),
    #[error("material shader is not valid UTF-8")]
    InvalidSource(#[from] std::str::Utf8Error),
    #[error("material parameters must be finite")]
    InvalidParameters,
    #[error("material shader validation failed: {0}")]
    InvalidShader(String),
    #[error("material validation did not complete synchronously on this backend")]
    ValidationPending,
    #[error("material IDs are exhausted")]
    IdExhausted,
}

pub(super) struct MaterialGpu {
    pub(super) layout: wgpu::BindGroupLayout,
    materials: HashMap<Material2dId, Material>,
}

pub(super) struct Material {
    source: AssetId,
    revision: u64,
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) group: wgpu::BindGroup,
    parameters: wgpu::Buffer,
}

impl MaterialGpu {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sprite material layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(
                        size_of::<MaterialParameters2d>() as u64
                    ),
                },
                count: None,
            }],
        });
        Self {
            layout,
            materials: HashMap::new(),
        }
    }

    pub(super) fn create(
        &mut self,
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        assets: &AssetStore,
        source: AssetId,
        values: MaterialParameters2d,
    ) -> Result<Material2dId, MaterialError2d> {
        validate_parameters(&values)?;
        let revision = assets
            .revision(source)
            .ok_or(MaterialError2d::MissingAsset(source))?;
        let pipeline = compile(device, pipeline_layout, assets, source)?;
        let id = NEXT_MATERIAL
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map(Material2dId)
            .map_err(|_| MaterialError2d::IdExhausted)?;
        let parameters = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sprite material parameters"),
            contents: bytemuck::bytes_of(&values),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sprite material bind group"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: parameters.as_entire_binding(),
            }],
        });
        self.materials.insert(
            id,
            Material {
                source,
                revision,
                pipeline,
                group,
                parameters,
            },
        );
        Ok(id)
    }

    pub(super) fn set_parameters(
        &self,
        queue: &wgpu::Queue,
        id: Material2dId,
        values: MaterialParameters2d,
    ) -> Result<(), MaterialError2d> {
        validate_parameters(&values)?;
        let material = self.get(id).ok_or(MaterialError2d::UnknownMaterial(id))?;
        queue.write_buffer(&material.parameters, 0, bytemuck::bytes_of(&values));
        Ok(())
    }

    pub(super) fn reload(
        &mut self,
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        assets: &AssetStore,
        id: Material2dId,
    ) -> Result<bool, MaterialError2d> {
        let material = self
            .materials
            .get_mut(&id)
            .ok_or(MaterialError2d::UnknownMaterial(id))?;
        let source = material.source;
        let revision = assets
            .revision(source)
            .ok_or(MaterialError2d::MissingAsset(source))?;
        if revision == material.revision {
            return Ok(false);
        }
        let pipeline = compile(device, pipeline_layout, assets, source)?;
        material.pipeline = pipeline;
        material.revision = revision;
        Ok(true)
    }

    pub(super) fn get(&self, id: Material2dId) -> Option<&Material> {
        self.materials.get(&id)
    }

    pub(super) fn remove(&mut self, id: Material2dId) -> bool {
        self.materials.remove(&id).is_some()
    }
}

fn validate_parameters(values: &MaterialParameters2d) -> Result<(), MaterialError2d> {
    if values.iter().flatten().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(MaterialError2d::InvalidParameters)
    }
}

fn compile(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    assets: &AssetStore,
    source: AssetId,
) -> Result<wgpu::RenderPipeline, MaterialError2d> {
    let source = assets
        .get(source)
        .ok_or(MaterialError2d::MissingAsset(source))?;
    let source = std::str::from_utf8(&source)?;
    let mut shader = SPRITE_SHADER.replacen(DEFAULT_FRAGMENT, MATERIAL_FRAGMENT, 1);
    shader.push_str(MATERIAL_BINDINGS);
    shader.push_str(source);

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("custom sprite material"),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let pipeline = create_sprite_pipeline(device, layout, &shader, MATERIAL_FORMAT);
    // Native wgpu resolves the validation scope when it is popped.
    let error = scope
        .pop()
        .now_or_never()
        .ok_or(MaterialError2d::ValidationPending)?;
    if let Some(error) = error {
        return Err(MaterialError2d::InvalidShader(error.to_string()));
    }
    Ok(pipeline)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_parameters_reject_nonfinite_inputs() {
        let mut values = [[0.0; 4]; 4];
        assert!(validate_parameters(&values).is_ok());
        values[2][1] = f32::NAN;
        assert!(matches!(
            validate_parameters(&values),
            Err(MaterialError2d::InvalidParameters)
        ));
    }

    #[test]
    fn sprite_shader_exposes_one_material_insertion_point() {
        assert_eq!(SPRITE_SHADER.matches(DEFAULT_FRAGMENT).count(), 1);
    }
}
