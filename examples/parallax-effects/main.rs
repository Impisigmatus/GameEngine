#[path = "../support/parallax_effects.rs"]
mod effects;
#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

use std::error::Error;

use effects::Effects;
use game_engine::{
    AmbientLight2d, AssetStore, Context, Engine, Frame2d, FrameStatus, Game, InputButton, KeyCode,
    MouseButton, MultiLighting2d, NormalMap2d, OrthographicCamera, PointLight2d, Quat, Renderer,
    Sprite, Transform, Vec2, Vec3, World,
};

struct Demo {
    runtime: tokio::runtime::Runtime,
    world: World,
    camera: OrthographicCamera,
    drawing: Option<(Renderer, Effects)>,
    elapsed: f32,
    remaining: Option<u32>,
}

impl Demo {
    fn initialize(&mut self, ctx: &Context) -> Result<(), Box<dyn Error>> {
        let mut renderer = self.runtime.block_on(Renderer::new(ctx.window()))?;
        let effects = Effects::new(&mut renderer, &mut self.world)?;
        let directory = embedded_assets::EmbeddedAssets::new(&[
            ("marker.png", include_bytes!("assets/white.png")),
            ("normal.png", include_bytes!("assets/normal.png")),
        ])?;
        let mut assets = AssetStore::new(directory.path());
        let texture = assets.load("marker.png")?;
        let normal = assets.load("normal.png")?;
        renderer.load_sprite_texture(&assets, texture)?;
        renderer.load_normal_map(&assets, normal)?;
        for (x, flip, angle) in [(-0.75, 1.0, 0.0), (0.0, 1.0, 0.55), (0.75, -1.0, 0.0)] {
            let entity = self.world.spawn();
            self.world.insert(
                entity,
                Sprite {
                    texture,
                    size: Vec2::splat(0.35),
                    layer: 0,
                },
            )?;
            self.world.insert(entity, NormalMap2d(normal))?;
            self.world.insert(
                entity,
                Transform {
                    position: Vec3::new(x, 0.22, 0.0),
                    rotation: Quat::from_rotation_z(angle),
                    scale: Vec3::new(flip, 1.0, 1.0),
                },
            )?;
        }
        self.drawing = Some((renderer, effects));
        Ok(())
    }

    fn draw(&mut self, ctx: &Context) -> Result<FrameStatus, Box<dyn Error>> {
        let Some((renderer, effects)) = &mut self.drawing else {
            return Ok(FrameStatus::Skipped);
        };
        let size = ctx.window().inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(FrameStatus::Skipped);
        }
        effects.prepare(
            renderer,
            &mut self.world,
            &self.camera,
            size,
            self.elapsed * 2.0,
        )?;
        for (target, frame) in effects.inputs(&self.camera) {
            renderer.render_scene_to_target_2d(target, frame)?;
        }
        effects.inputs_drawn();
        let light = PointLight2d {
            position: Vec2::new(1.0, 0.7),
            color: [1.0, 0.80, 0.58],
            height: 0.45,
            radius: 3.2,
            intensity: 1.45,
        };
        let mut frame = Frame2d::new(&self.world, &self.camera, [0.02, 0.02, 0.05, 1.0]);
        frame.lighting = Some(MultiLighting2d {
            ambient: AmbientLight2d([0.24, 0.30, 0.41]),
            points: std::slice::from_ref(&light),
            occluders: &[],
        });
        Ok(renderer.render_scene_2d(frame, Default::default())?)
    }

    fn fail(ctx: &mut Context, error: Box<dyn Error>) {
        ctx.request_exit_with_error(game_engine::RenderError::Gpu(error.to_string()).into());
    }
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        if let Err(error) = self.initialize(ctx) {
            Self::fail(ctx, error);
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        self.elapsed += ctx.frame_time().as_secs_f32();
        let held = |key| i32::from(ctx.input().button(InputButton::Key(key)).held) as f32;
        self.camera.position.x = (self.camera.position.x
            + (held(KeyCode::ArrowRight) - held(KeyCode::ArrowLeft))
                * ctx.frame_time().as_secs_f32())
        .clamp(-0.9, 0.9);
        if let Some((_, effects)) = &mut self.drawing {
            if ctx.input().button(InputButton::Key(KeyCode::KeyR)).pressed {
                effects.mark(None);
            }
            if let Some(cursor) = ctx.input().mouse_press_position_physical(MouseButton::Left) {
                let size = ctx.window().inner_size();
                if size.width != 0 && size.height != 0 {
                    effects.mark(Some(Vec2::new(
                        cursor.x as f32 / size.width as f32,
                        cursor.y as f32 / size.height as f32,
                    )));
                }
            }
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        match self.draw(ctx) {
            Ok(FrameStatus::Presented) => {
                if let Some(remaining) = &mut self.remaining {
                    *remaining -= 1;
                    if *remaining == 0 {
                        ctx.request_exit();
                    }
                }
            }
            Ok(_) => {}
            Err(error) => Self::fail(ctx, error),
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let remaining = match args.as_slice() {
        [] => None,
        [flag, frames] if flag == "--frames" => Some(
            frames
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("expected a positive frame count")?,
        ),
        _ => return Err("usage: parallax-effects [--frames N]".into()),
    };
    Engine::new()
        .with_title("Parallax effects | Arrows: camera | Click: snow | R: clear")
        .with_size(640, 360)
        .run(Demo {
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
            world: World::new(),
            camera: OrthographicCamera {
                position: Vec2::ZERO,
                height: 2.0,
            },
            drawing: None,
            elapsed: 0.0,
            remaining,
        })?;
    Ok(())
}
