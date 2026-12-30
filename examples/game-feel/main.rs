#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

use std::{
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use embedded_assets::EmbeddedAssets;
use game_engine::{
    AssetId, AssetStore, Camera2d, CameraShake2d, Context, DebugLine2d, Engine, Entity, Game,
    GamepadBinding, GamepadButton, HitStop, InputButton, KeyCode, Renderer, Sprite, SpriteFlash2d,
    TextRun, Trail2d, Transform, UiFrame, UiItem, UiResponse, Vec2, Vec3, World,
};
use serde::{Deserialize, Serialize};

const FLOOR: f32 = -0.42;
const REST: f32 = -0.25;
const JUMP_DURATION: Duration = Duration::from_millis(450);

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Settings {
    shake: bool,
    flash: bool,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shake: true,
            flash: true,
            extra: Default::default(),
        }
    }
}

impl Settings {
    fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let temporary = path.with_extension(format!("feel-{}.tmp", std::process::id()));
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(temporary);
            return Err(error);
        }
        Ok(())
    }
}

struct Demo {
    runtime: tokio::runtime::Runtime,
    renderer: Option<Renderer>,
    world: World,
    assets: AssetStore,
    texture: AssetId,
    player: Entity,
    pickup: Entity,
    camera: Camera2d,
    shake: CameraShake2d,
    hit_stop: HitStop,
    trail: Trail2d,
    jump_remaining: Duration,
    release_jump: bool,
    jump_buffered: bool,
    alternate: bool,
    status: &'static str,
    settings: Settings,
    settings_path: Option<PathBuf>,
}

impl Demo {
    fn flash(&mut self, color: [f32; 3]) {
        if self.settings.flash {
            self.world
                .insert(
                    self.player,
                    SpriteFlash2d::new(color, Duration::from_millis(220)),
                )
                .expect("player exists");
        }
    }

    fn reset_scene(&mut self) {
        self.alternate = !self.alternate;
        self.shake.clear();
        self.hit_stop.clear();
        self.trail.clear();
        self.jump_remaining = Duration::ZERO;
        self.release_jump = true;
        self.jump_buffered = false;
        self.world.remove::<SpriteFlash2d>(self.player);
        self.world
            .get_mut::<Transform>(self.player)
            .unwrap()
            .position
            .y = REST;
        self.world
            .insert(self.pickup, pickup_sprite(self.texture))
            .expect("pickup exists");
        self.status = "SCENE RESET";
    }
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        let result = self
            .runtime
            .block_on(Renderer::new(ctx.window()))
            .and_then(|mut renderer| {
                renderer.load_sprite_texture(&self.assets, self.texture)?;
                Ok(renderer)
            });
        match result {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        let jump = ctx.input().action("jump");
        if self.release_jump {
            self.release_jump = jump.held;
        } else {
            self.jump_buffered |= jump.pressed;
        }
        if self.hit_stop.consume_fixed_tick() {
            return;
        }
        if std::mem::take(&mut self.jump_buffered) && self.jump_remaining.is_zero() {
            self.jump_remaining = JUMP_DURATION;
            self.status = "JUMP";
        }
        if self.jump_remaining.is_zero() {
            return;
        }
        self.jump_remaining = self.jump_remaining.saturating_sub(ctx.delta_time());
        let t = 1.0 - self.jump_remaining.as_secs_f32() / JUMP_DURATION.as_secs_f32();
        let transform = self.world.get_mut::<Transform>(self.player).unwrap();
        transform.position.y = REST + 1.9 * t * (1.0 - t);
        self.trail.push(transform.position.truncate());
    }

    fn update(&mut self, ctx: &mut Context) {
        let pressed = |action| ctx.input().action(action).pressed;
        if pressed("quit") {
            ctx.request_exit();
            return;
        }
        let toggle_shake = pressed("toggle-shake");
        let toggle_flash = pressed("toggle-flash");
        if toggle_shake {
            self.settings.shake = !self.settings.shake;
            if !self.settings.shake {
                self.shake.clear();
            }
        }
        if toggle_flash {
            self.settings.flash = !self.settings.flash;
            if !self.settings.flash {
                self.world.remove::<SpriteFlash2d>(self.player);
            }
        }
        if (toggle_shake || toggle_flash)
            && let Some(path) = &self.settings_path
            && let Err(error) = self.settings.save(path)
        {
            eprintln!("Could not save effects settings: {error}");
        }

        let dt = ctx.frame_time();
        self.shake.advance(dt);
        self.trail.advance(dt);
        if let Some(flash) = self.world.get_mut::<SpriteFlash2d>(self.player) {
            flash.advance(dt);
        }

        if pressed("scene") {
            self.reset_scene();
            return;
        }
        if pressed("hit") {
            self.hit_stop.trigger(6);
            if self.settings.shake {
                self.shake.trigger(0.055, Duration::from_millis(240));
            }
            self.flash([1.0, 0.34, 0.22]);
            self.status = "HIT";
        }
        if pressed("pickup") && self.world.remove::<Sprite>(self.pickup).is_some() {
            self.flash([0.3, 1.0, 0.48]);
            self.status = "PICKUP COLLECTED";
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let clear = if self.alternate {
            [0.07, 0.028, 0.07, 1.0]
        } else {
            [0.023, 0.041, 0.068, 1.0]
        };
        let mut lines = vec![DebugLine2d {
            start: Vec2::new(-1.0, FLOOR),
            end: Vec2::new(1.0, FLOOR),
            color: [0.35, 0.43, 0.58],
        }];
        let mut previous = None;
        for (position, opacity) in self.trail.samples() {
            if let Some(start) = previous {
                lines.push(DebugLine2d {
                    start,
                    end: position,
                    color: [0.35 * opacity, 0.7 * opacity, opacity],
                });
            }
            previous = Some(position);
        }
        let state = |enabled| if enabled { "ON" } else { "OFF" };
        let label = format!(
            "J HIT / SPACE JUMP / E PICKUP / TAB SCENE\nF1 SHAKE {} / F2 FLASH {} / ESC QUIT\n{}",
            state(self.settings.shake),
            state(self.settings.flash),
            self.status,
        );
        let ui = UiFrame {
            items: vec![UiItem::Text(TextRun {
                text: &label,
                position: Vec2::splat(18.0),
                scale: 1.6,
                color: [0.90, 0.94, 1.0, 1.0],
            })],
        };
        let projection = self.shake.projection(self.camera.projection());
        if let Err(error) = renderer.render_sprites_with_ui(
            clear,
            &self.world,
            &projection,
            &lines,
            &ui,
            UiResponse::default(),
        ) {
            ctx.request_exit_with_error(error.into());
        }
    }
}

fn pickup_sprite(texture: AssetId) -> Sprite {
    Sprite {
        texture,
        size: Vec2::splat(0.15),
        layer: 0,
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let settings_path = match args.next() {
        None => None,
        Some(arg) if arg == "--settings" => {
            Some(PathBuf::from(args.next().ok_or("expected settings file")?))
        }
        Some(_) => return Err("usage: game-feel [--settings <file>]".into()),
    };
    if args.next().is_some() {
        return Err("usage: game-feel [--settings <file>]".into());
    }
    let settings = settings_path
        .as_deref()
        .map(Settings::load)
        .transpose()?
        .unwrap_or_default();
    let files = EmbeddedAssets::new(&[(
        "diamond.png",
        include_bytes!("../sprites-atlas/assets/diamond.png"),
    )])?;
    let mut assets = AssetStore::new(files.path());
    let texture = assets.load("diamond.png")?;
    let mut world = World::new();
    let player = world.spawn();
    world.insert(
        player,
        Transform {
            position: Vec3::new(-0.2, REST, 0.0),
            ..Transform::default()
        },
    )?;
    world.insert(
        player,
        Sprite {
            texture,
            size: Vec2::splat(0.34),
            layer: 1,
        },
    )?;
    let pickup = world.spawn();
    world.insert(
        pickup,
        Transform {
            position: Vec3::new(0.4, FLOOR + 0.075, 0.0),
            ..Transform::default()
        },
    )?;
    world.insert(pickup, pickup_sprite(texture))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut engine = Engine::new().with_title("Game Feel 2D").with_size(700, 500);
    for (action, key, button) in [
        ("hit", KeyCode::KeyJ, GamepadButton::West),
        ("jump", KeyCode::Space, GamepadButton::South),
        ("pickup", KeyCode::KeyE, GamepadButton::East),
        ("scene", KeyCode::Tab, GamepadButton::North),
        ("toggle-shake", KeyCode::F1, GamepadButton::DPadLeft),
        ("toggle-flash", KeyCode::F2, GamepadButton::DPadRight),
        ("quit", KeyCode::Escape, GamepadButton::Start),
    ] {
        engine = engine
            .with_action_binding(action, InputButton::Key(key))
            .with_gamepad_binding(action, GamepadBinding::Button(button));
    }
    engine.run(Demo {
        runtime,
        renderer: None,
        world,
        assets,
        texture,
        player,
        pickup,
        camera: Camera2d::default(),
        shake: CameraShake2d::new(12),
        hit_stop: HitStop::default(),
        trail: Trail2d::new(32, Duration::from_millis(280)),
        jump_remaining: Duration::ZERO,
        release_jump: false,
        jump_buffered: false,
        alternate: false,
        status: "READY",
        settings,
        settings_path,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_get_defaults_and_keep_other_fields() {
        let mut settings: Settings = serde_json::from_str(r#"{"fullscreen":true}"#).unwrap();
        assert!(settings.shake && settings.flash);
        settings.flash = false;
        let restored: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(restored.shake && !restored.flash);
        assert_eq!(restored.extra["fullscreen"], true);
    }
}
