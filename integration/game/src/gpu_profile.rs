use std::{path::PathBuf, time::Duration};

use game_engine::{
    Aabb2, AmbientLight2d, AssetId, AssetStore, Camera2d, Context, Engine, Game, GpuFrameProfile,
    Lighting2d, NormalMap2d, ParticleBurst2d, ParticleSystem2d, PointLight2d, Renderer,
    RendererOptions, Sprite, Transform, UiFrame, UiResponse, Vec2, World,
};
use winit::window::Theme;

const WARMUP: usize = 60;
const SAMPLES: usize = 180;
const PARTICLES: usize = 512;
const SPRITES: usize = 16;

pub(crate) fn run(lights: bool, particles: bool) -> Result<(), Box<dyn std::error::Error>> {
    let count = if particles { PARTICLES } else { 0 };
    let mut system = ParticleSystem2d::new(count, 35);
    for index in 0..count / 64 {
        system.emit(
            Vec2::new(-0.7 + index as f32 * 0.2, 0.06),
            ParticleBurst2d {
                count: 64,
                lifetime: Duration::from_secs(2),
                velocity: Vec2::Y * 0.4,
                spread: Vec2::splat(1.0),
                acceleration: Vec2::ZERO,
                size: [0.08; 2],
                start_color: [1.0, 0.5, 0.2, 0.75],
                end_color: [1.0, 0.5, 0.2, 0.75],
            },
        );
    }
    system.update(Duration::from_millis(330));
    let mut assets = AssetStore::new(PathBuf::from("resources"));
    let texture = assets.load("textures/player-animation.png")?;
    let normal = assets.load("textures/player-animation-normal.png")?;
    let mut world = World::new();
    for index in 0..SPRITES {
        let entity = world.spawn();
        let tile = Vec2::new(
            (index % 8) as f32 * 0.22 - 0.77,
            (index / 8) as f32 * 0.30 - 0.15,
        );
        world.insert(
            entity,
            Transform {
                position: tile.extend(0.0),
                ..Transform::default()
            },
        )?;
        world.insert(
            entity,
            Sprite {
                texture,
                size: Vec2::new(0.20, 0.24),
                layer: 0,
            },
        )?;
        world.insert(entity, NormalMap2d(normal))?;
    }
    Engine::new()
        .with_title("GameEngine GPU profile")
        .with_theme(Theme::Dark)
        .with_size(1280, 720)
        .run(ProfileGame {
            renderer: None,
            lights,
            count,
            system,
            world,
            assets,
            texture,
            normal,
            samples: Vec::new(),
        })?;
    Ok(())
}

struct ProfileGame {
    renderer: Option<Renderer>,
    lights: bool,
    count: usize,
    system: ParticleSystem2d,
    world: World,
    assets: AssetStore,
    texture: AssetId,
    normal: AssetId,
    samples: Vec<GpuFrameProfile>,
}

impl Game for ProfileGame {
    fn start(&mut self, ctx: &mut Context) {
        let options = RendererOptions {
            gpu_profiling: true,
        };
        match pollster::block_on(Renderer::with_options(ctx.window(), options)) {
            Ok(mut renderer) if renderer.gpu_profiling_enabled() => {
                if let Err(error) = renderer
                    .load_sprite_texture(&self.assets, self.texture)
                    .and_then(|_| renderer.load_normal_map(&self.assets, self.normal))
                {
                    ctx.request_exit_with_error(error.into());
                    return;
                }
                let size = ctx.window().inner_size();
                println!(
                    "GPU_PROFILE adapter={:?} width={} height={} lights={} particles={} sprites={} warmup={} samples={}",
                    renderer.adapter_info(),
                    size.width,
                    size.height,
                    self.lights,
                    self.count,
                    SPRITES,
                    WARMUP,
                    SAMPLES,
                );
                self.renderer = Some(renderer);
            }
            Ok(renderer) => {
                println!(
                    "GPU_PROFILE unsupported adapter={:?}",
                    renderer.adapter_info()
                );
                ctx.request_exit();
            }
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        self.samples.extend(renderer.take_gpu_profiles());
        if self.samples.len() >= WARMUP + SAMPLES {
            for sample in &self.samples[WARMUP..WARMUP + SAMPLES] {
                println!(
                    "GPU_SAMPLE main_ns={} shadow_ns={}",
                    sample.main_pass.as_nanos(),
                    sample.shadow_mask.map_or(0, |time| time.as_nanos())
                );
            }
            ctx.request_exit();
            return;
        }

        let clear = [0.02, 0.03, 0.05, 1.0];
        let camera = Camera2d::default();
        let scene = (&self.world, None);
        let frame = UiFrame::default();
        let ui = (&frame, UiResponse::default());
        let result = if self.lights {
            let occluders = [
                Aabb2::new(Vec2::new(-0.4, -0.5), Vec2::new(-0.2, -0.1)).unwrap(),
                Aabb2::new(Vec2::new(0.3, -0.5), Vec2::new(0.5, 0.4)).unwrap(),
            ];
            renderer.render_tilemap_with_lighting(
                clear,
                scene,
                camera.projection(),
                &[],
                ui,
                (
                    &self.system,
                    Lighting2d {
                        ambient: AmbientLight2d([0.24, 0.27, 0.35]),
                        point: Some(PointLight2d {
                            position: Vec2::new(-0.3, 0.2),
                            color: [1.0, 0.9, 0.7],
                            intensity: 1.65,
                            radius: 1.5,
                            height: 0.45,
                        }),
                        occluders: &occluders,
                    },
                ),
            )
        } else {
            renderer.render_tilemap_with_particles(
                clear,
                scene,
                camera.projection(),
                &[],
                ui,
                &self.system,
            )
        };
        if let Err(error) = result {
            ctx.request_exit_with_error(error.into());
        }
    }
}
