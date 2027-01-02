use std::{error::Error, time::Duration};

use game_engine::{
    Aabb2, AmbientLight2d, AssetId, Entity, Frame2d, MultiLighting2d, OrthographicCamera,
    ParticleBurst2d, ParticleSystem2d, PointLight2d, Sprite, Transform, Vec2, Vec3, World,
};
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sprites,
    Lights,
    Particles,
    Mixed,
    MixedEffects,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Sprites, Self::Lights, Self::Particles, Self::Mixed];

    pub fn name(self) -> &'static str {
        match self {
            Self::Sprites => "sprites",
            Self::Lights => "lights",
            Self::Particles => "particles",
            Self::Mixed => "mixed",
            Self::MixedEffects => "mixed-effects",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Counts {
    pub sprites: usize,
    pub lights: usize,
    pub occluders: usize,
    pub particles: usize,
}

pub const STEP: Duration = Duration::from_nanos(16_666_667);
const COUNT: usize = 10_000;

pub struct Scene {
    world: World,
    camera: OrthographicCamera,
    transforms: Vec<(Entity, Vec3)>,
    lights: Vec<PointLight2d>,
    occluders: Vec<Aabb2>,
    particles: ParticleSystem2d,
}

impl Scene {
    pub fn new(kind: Kind, texture: AssetId) -> Result<Self, Box<dyn Error>> {
        let mut world = World::new();
        let sprites = if matches!(kind, Kind::Sprites | Kind::Mixed | Kind::MixedEffects) {
            COUNT
        } else {
            1
        };
        let mut transforms = Vec::with_capacity(sprites);
        for index in 0..sprites {
            let position = if sprites == 1 {
                Vec3::ZERO
            } else {
                Vec3::new(
                    (index % 100) as f32 * 0.031 - 1.535,
                    (index / 100) as f32 * 0.018 - 0.891,
                    0.0,
                )
            };
            let entity = world.spawn();
            world.insert(
                entity,
                Transform {
                    position,
                    ..Default::default()
                },
            )?;
            world.insert(
                entity,
                Sprite {
                    texture,
                    size: if sprites == 1 {
                        Vec2::new(3.55, 2.0)
                    } else {
                        Vec2::splat(0.026)
                    },
                    layer: 0,
                },
            )?;
            transforms.push((entity, position));
        }
        let mut lights = Vec::new();
        let mut occluders = Vec::new();
        if matches!(kind, Kind::Lights | Kind::Mixed | Kind::MixedEffects) {
            for position in [
                Vec2::new(-1.60, -0.85),
                Vec2::new(1.60, -0.85),
                Vec2::new(-1.60, 0.85),
                Vec2::new(1.60, 0.85),
            ] {
                lights.push(PointLight2d {
                    position,
                    color: [0.8, 0.9, 1.0],
                    intensity: 1.2,
                    radius: 4.0,
                    height: 0.3,
                });
            }
            for index in 0..96 {
                let center = Vec2::new(
                    (index % 12) as f32 * 0.24 - 1.32,
                    (index / 12) as f32 * 0.21 - 0.735,
                );
                let size = Vec2::new(0.04, 0.035);
                occluders.push(Aabb2::new(center - size, center + size).unwrap());
            }
        }
        let mut particles = ParticleSystem2d::new(0, 35);
        if matches!(kind, Kind::Particles | Kind::Mixed | Kind::MixedEffects) {
            particles = ParticleSystem2d::try_with_capacity(COUNT, 35)?;
            for (index, start) in (0..COUNT).step_by(64).enumerate() {
                let origin = Vec2::new(
                    (index % 16) as f32 * 0.19 - 1.425,
                    (index / 16) as f32 * 0.17 - 0.765,
                );
                particles.emit(
                    origin,
                    ParticleBurst2d {
                        count: (COUNT - start).min(64),
                        lifetime: Duration::from_secs(3600),
                        velocity: Vec2::ZERO,
                        spread: Vec2::splat(0.0002),
                        acceleration: Vec2::ZERO,
                        size: [0.025; 2],
                        start_color: [1.0, 0.64, 0.28, 0.08],
                        end_color: [1.0, 0.64, 0.28, 0.08],
                    },
                );
            }
        }
        Ok(Self {
            world,
            transforms,
            lights,
            occluders,
            particles,
            camera: OrthographicCamera {
                position: Vec2::ZERO,
                height: 2.0,
            },
        })
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }
    pub fn camera(&self) -> OrthographicCamera {
        self.camera
    }

    pub fn counts(&self) -> Counts {
        Counts {
            sprites: self.world.query::<Sprite>().count(),
            lights: self.lights.len(),
            occluders: self.occluders.len(),
            particles: self.particles.len(),
        }
    }

    pub fn update(&mut self, frame: u32) {
        self.write_transforms(frame, false);
        self.particles.update(STEP);
    }

    pub fn write_transforms(&mut self, frame: u32, interpolate: bool) {
        let shift = (frame % 120) as f32 * 0.00005;
        for &(entity, base) in &self.transforms {
            let previous = base + Vec3::X * shift;
            let current = previous + Vec3::X * 0.00005;
            let (previous, current) = std::hint::black_box((previous, current));
            self.world.get_mut::<Transform>(entity).unwrap().position = if interpolate {
                previous.lerp(current, 0.5)
            } else {
                current
            };
        }
    }

    pub fn frame(&self) -> Frame2d<'_> {
        let mut frame = Frame2d::new(&self.world, &self.camera, [0.025, 0.04, 0.07, 1.0]);
        frame.lighting = (!self.lights.is_empty()).then_some(MultiLighting2d {
            ambient: AmbientLight2d([0.25; 3]),
            points: &self.lights,
            occluders: &self.occluders,
        });
        frame.particles = (!self.particles.is_empty()).then_some(&self.particles);
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_scene_fills_the_lighting_budget_and_keeps_sprites_visible() {
        let (_dir, _assets, texture) = crate::asset().unwrap();
        let mut scene = Scene::new(Kind::Mixed, texture).unwrap();
        for light in &scene.lights {
            for bounds in &scene.occluders {
                let nearest = light.position.clamp(bounds.min(), bounds.max());
                let distance = nearest.distance(light.position);
                assert!(distance > 0.0 && distance < light.radius);
            }
        }
        let size = game_engine::PhysicalSize::new(1920, 1080);
        let projection = scene.camera.view_projection(size).unwrap();
        scene.update(119);
        for (entity, sprite) in scene.world.query::<Sprite>() {
            let position = scene.world.get::<Transform>(entity).unwrap().position;
            for corner in [
                position - (sprite.size / 2.0).extend(0.0),
                position + (sprite.size / 2.0).extend(0.0),
            ] {
                let clip = projection.transform_point3(corner);
                assert!(clip.x.abs() <= 1.0 && clip.y.abs() <= 1.0);
            }
        }
        assert_eq!(
            scene.counts(),
            Counts {
                sprites: 10_000,
                lights: 4,
                occluders: 96,
                particles: 10_000,
            }
        );
    }
}
