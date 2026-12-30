#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

use std::{
    error::Error,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use embedded_assets::EmbeddedAssets;
use game_engine::{
    Aabb2, AmbientLight2d, AssetEvent, AssetId, AssetStore, Context, Engine, Entity, Frame2d, Game,
    InputButton, KeyCode, Material2dId, MultiLighting2d, OrthographicCamera, PhysicalSize,
    PixelPerfect2d, PointLight2d, PostEffect2d, RenderOptions2d, RenderTarget2dId, Renderer,
    RendererOptions, SceneTransition2d, Sprite, SpriteMaterial2d, TextRun, Transform,
    TransitionKind2d, UiFrame, UiItem, UiResponse, Vec2, World,
};

const VIRTUAL: PhysicalSize<u32> = PhysicalSize::new(320, 180);
const PALETTE: [[f32; 3]; 5] = [
    [0.02, 0.02, 0.05],
    [0.15, 0.08, 0.23],
    [0.23, 0.33, 0.62],
    [0.78, 0.19, 0.20],
    [0.95, 0.82, 0.46],
];

struct Drawing {
    renderer: Renderer,
    material: Material2dId,
    capture: Option<(RenderTarget2dId, PhysicalSize<u32>)>,
}

struct Demo {
    runtime: tokio::runtime::Runtime,
    _fixtures: EmbeddedAssets,
    textures: AssetStore,
    shaders: AssetStore,
    shader: AssetId,
    floor: AssetId,
    marker: AssetId,
    world: World,
    actor: Entity,
    camera: OrthographicCamera,
    drawing: Option<Drawing>,
    alternate: bool,
    transition: Option<(TransitionKind2d, f32)>,
    bloom: bool,
    palette: bool,
    distortion: bool,
    pixel: bool,
    second_light: bool,
    status: &'static str,
    error: Arc<Mutex<Option<String>>>,
}

fn frame<'a>(
    world: &'a World,
    camera: &'a OrthographicCamera,
    alternate: bool,
    points: &'a [PointLight2d],
    boxes: &'a [Aabb2],
) -> Frame2d<'a> {
    let clear = if alternate {
        [0.12, 0.02, 0.06, 1.0]
    } else {
        [0.01, 0.04, 0.08, 1.0]
    };
    let mut scene = Frame2d::new(world, camera, clear);
    scene.lighting = Some(MultiLighting2d {
        ambient: AmbientLight2d([0.24, 0.25, 0.31]),
        points,
        occluders: boxes,
    });
    scene
}

fn parameters(alternate: bool) -> [[f32; 4]; 4] {
    [
        if alternate {
            [2.4, 0.55, 1.8, 1.0]
        } else {
            [0.65, 2.4, 2.9, 1.0]
        },
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
    ]
}

fn lights(alternate: bool) -> [PointLight2d; 2] {
    let y = if alternate { -0.78 } else { 0.77 };
    [
        PointLight2d {
            position: Vec2::new(-1.26, y),
            color: [1.0, 0.22, 0.10],
            intensity: 3.2,
            radius: 2.6,
            height: 0.8,
        },
        PointLight2d {
            position: Vec2::new(1.25, -y),
            color: [0.18, 0.4, 1.0],
            intensity: 3.8,
            radius: 2.6,
            height: 0.8,
        },
    ]
}

fn occluder() -> Aabb2 {
    Aabb2::new(Vec2::new(-0.15, -0.31), Vec2::new(0.15, 0.31)).unwrap()
}

impl Demo {
    fn initialize(&mut self, ctx: &Context) -> Result<(), Box<dyn Error>> {
        let mut renderer = self.runtime.block_on(Renderer::with_options(
            ctx.window(),
            RendererOptions {
                gpu_profiling: true,
            },
        ))?;
        renderer.load_sprite_texture(&self.textures, self.floor)?;
        renderer.load_sprite_texture(&self.textures, self.marker)?;
        let material =
            renderer.create_material_2d(&self.shaders, self.shader, parameters(false))?;
        self.world
            .insert(self.actor, SpriteMaterial2d(material))
            .unwrap();
        self.drawing = Some(Drawing {
            renderer,
            material,
            capture: None,
        });
        Ok(())
    }

    fn fail(&self, ctx: &mut Context, error: impl std::fmt::Display) {
        *self.error.lock().unwrap() = Some(error.to_string());
        ctx.request_exit();
    }

    fn switch_scene(
        &mut self,
        kind: TransitionKind2d,
        window: PhysicalSize<u32>,
    ) -> Result<(), Box<dyn Error>> {
        let Some(drawing) = &mut self.drawing else {
            return Ok(());
        };
        let size = if self.pixel { VIRTUAL } else { window };
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        if drawing.capture.is_none_or(|(_, previous)| previous != size) {
            let capture = drawing.renderer.create_render_target_2d(size)?;
            if let Some((old, _)) = drawing.capture.replace((capture, size)) {
                drawing.renderer.remove_render_target_2d(old);
            }
        }
        let capture = drawing.capture.expect("allocated transition capture").0;
        let lights = lights(self.alternate);
        let points = &lights[..if self.second_light { 2 } else { 1 }];
        let boxes = [occluder()];
        drawing.renderer.render_scene_to_target_2d(
            capture,
            frame(&self.world, &self.camera, self.alternate, points, &boxes),
        )?;
        self.alternate = !self.alternate;
        self.world
            .get_mut::<Transform>(self.actor)
            .unwrap()
            .position
            .y *= -1.0;
        drawing
            .renderer
            .set_material_parameters_2d(drawing.material, parameters(self.alternate))?;
        self.transition = Some((kind, 0.0));
        Ok(())
    }
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        if let Err(error) = self.initialize(ctx) {
            self.fail(ctx, error);
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        let pressed = |key| ctx.input().button(InputButton::Key(key)).pressed;
        if pressed(KeyCode::Escape) {
            ctx.request_exit();
            return;
        }
        self.bloom ^= pressed(KeyCode::KeyB);
        self.palette ^= pressed(KeyCode::KeyP);
        self.distortion ^= pressed(KeyCode::KeyD);
        self.pixel ^= pressed(KeyCode::KeyX);
        self.second_light ^= pressed(KeyCode::KeyL);
        if let Some((_, progress)) = &mut self.transition {
            *progress += ctx.frame_time().as_secs_f32() * 1.4;
            if *progress >= 1.0 {
                self.transition = None;
            }
        }
        let transition = if pressed(KeyCode::Tab) {
            Some(TransitionKind2d::Crossfade)
        } else if pressed(KeyCode::KeyW) {
            Some(TransitionKind2d::Wipe)
        } else {
            None
        };
        if let Some(kind) = transition
            && self.transition.is_none()
            && let Err(error) = self.switch_scene(kind, ctx.window().inner_size())
        {
            self.fail(ctx, error);
            return;
        }
        if let Some(drawing) = &mut self.drawing {
            for event in self.shaders.poll_events() {
                if matches!(event, AssetEvent::Reloaded { id } if id == self.shader) {
                    match drawing
                        .renderer
                        .reload_material_2d(&self.shaders, drawing.material)
                    {
                        Ok(true) => {
                            self.status = "SHADER RELOADED";
                            println!("{}", self.status);
                        }
                        Ok(false) => {}
                        Err(error) => {
                            self.status = "SHADER ERROR / PREVIOUS ACTIVE";
                            eprintln!("{}: {error}", self.status);
                        }
                    }
                }
            }
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(drawing) = &mut self.drawing else {
            return;
        };
        let mut effects = Vec::new();
        if self.bloom {
            effects.push(PostEffect2d::Bloom {
                threshold: 1.0,
                strength: 0.8,
            });
        }
        if self.distortion {
            effects.push(PostEffect2d::Distortion {
                offset: 0.025,
                phase: 1.0,
            });
        }
        if self.palette {
            effects.push(PostEffect2d::Palette(&PALETTE));
        }
        let lights = lights(self.alternate);
        let points = &lights[..if self.second_light { 2 } else { 1 }];
        let boxes = [occluder()];
        let label = format!(
            "B BLOOM {}  P PALETTE {}  D DISTORT {}  X PIXEL {}  L LIGHTS {}\nTAB CROSSFADE  W WIPE  ESC QUIT\n{}",
            u8::from(self.bloom),
            u8::from(self.palette),
            u8::from(self.distortion),
            u8::from(self.pixel),
            points.len(),
            self.status,
        );
        let ui = UiFrame {
            items: vec![UiItem::Text(TextRun {
                text: &label,
                position: Vec2::splat(14.0),
                scale: 1.4,
                color: [1.0; 4],
            })],
        };
        let mut scene = frame(&self.world, &self.camera, self.alternate, points, &boxes);
        scene.ui = Some((&ui, UiResponse::default()));
        let options = RenderOptions2d {
            effects: &effects,
            transition: self.transition.map(|(kind, progress)| SceneTransition2d {
                from: drawing.capture.expect("transition has a capture").0,
                progress,
                kind,
            }),
            pixel_perfect: self.pixel.then_some(PixelPerfect2d {
                virtual_size: VIRTUAL,
                clear_bars: [0.008, 0.008, 0.012, 1.0],
            }),
        };
        if let Err(error) = drawing.renderer.render_scene_2d(scene, options) {
            self.fail(ctx, error);
        }
    }
}

fn add_sprite(
    world: &mut World,
    texture: AssetId,
    position: Vec2,
    size: Vec2,
    layer: i32,
) -> Entity {
    let entity = world.spawn();
    world
        .insert(
            entity,
            Transform {
                position: position.extend(0.0),
                ..Transform::default()
            },
        )
        .unwrap();
    world
        .insert(
            entity,
            Sprite {
                texture,
                size,
                layer,
            },
        )
        .unwrap();
    entity
}

fn main() -> Result<(), Box<dyn Error>> {
    let fixtures = EmbeddedAssets::new(&[
        ("grid.png", include_bytes!("grid.png")),
        (
            "diamond.png",
            include_bytes!("../sprites-atlas/assets/diamond.png"),
        ),
        ("marker.wgsl", include_bytes!("marker.wgsl")),
    ])?;
    let shader_path = match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [] => fixtures.path().join("marker.wgsl"),
        [flag, path] if flag == "--shader" => PathBuf::from(path).canonicalize()?,
        _ => return Err("usage: materials-post [--shader path/to/shader.wgsl]".into()),
    };
    let mut shaders = AssetStore::new(
        shader_path
            .parent()
            .ok_or("missing shader directory")?
            .to_owned(),
    );
    let shader = shaders.load(shader_path.file_name().ok_or("missing shader filename")?)?;
    shaders.watch(shader)?;
    let mut textures = AssetStore::new(fixtures.path());
    let floor = textures.load("grid.png")?;
    let marker = textures.load("diamond.png")?;
    let mut world = World::new();
    add_sprite(&mut world, floor, Vec2::ZERO, Vec2::new(3.9, 2.16), -2);
    add_sprite(&mut world, floor, Vec2::ZERO, Vec2::new(0.3, 0.62), -1);
    let actor = add_sprite(
        &mut world,
        marker,
        Vec2::new(0.67, 0.40),
        Vec2::splat(0.44),
        0,
    );
    let error = Arc::new(Mutex::new(None));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Engine::new()
        .with_title("Materials and Post 2D")
        .with_size(700, 450)
        .run(Demo {
            runtime,
            _fixtures: fixtures,
            textures,
            shaders,
            shader,
            floor,
            marker,
            world,
            actor,
            camera: OrthographicCamera {
                position: Vec2::ZERO,
                height: 2.4,
            },
            drawing: None,
            alternate: false,
            transition: None,
            bloom: false,
            palette: false,
            distortion: false,
            pixel: false,
            second_light: true,
            status: "SHADER READY",
            error: Arc::clone(&error),
        })?;
    if let Some(error) = error.lock().unwrap().take() {
        return Err(error.into());
    }
    Ok(())
}
