#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

use std::{error::Error, time::Duration};

use game_engine::{
    AssetId, AssetStore, CollisionFilter2d, Context, DebugLine2d, Engine, Entity, Game,
    InputButton, KeyCode, OrthographicCamera, Physics2d, PhysicsState2d, Renderer, RigidBody2d,
    SceneDocument, Sensor2d, Shape2d, ShapeCollider2d, Sprite, TextRun, Transform, TriggerEvent2d,
    UiFrame, UiItem, UiResponse, Vec2, World, WorldTransform,
};

const FLOOR: [Vec2; 4] = [
    Vec2::new(-0.25, -0.13),
    Vec2::new(0.25, -0.13),
    Vec2::new(0.25, 0.13),
    Vec2::new(-0.25, 0.13),
];
const PROBE_RADIUS: f32 = 0.08;
const SCENE: &[u8] = br#"{"version":1,"nodes":[
    {"id":"parent","local":{"position":[0.05,0,0],"rotation":[0,0,0.21643961,0.976296],"scale":[1.45,0.8,1]},"data":null},
    {"id":"sensor","parent":"parent","local":{"position":[0.09,0,0]},"data":null}
]}"#;

struct Demo {
    world: World,
    physics: PhysicsState2d,
    sensor: Entity,
    probe: Entity,
    filtered_probe: Entity,
    entered: u32,
    exited: u32,
    active: bool,
    assets: AssetStore,
    texture: AssetId,
    renderer: Option<Renderer>,
}

impl Demo {
    fn new(assets: AssetStore, texture: AssetId) -> Result<Self, Box<dyn Error>> {
        let (mut world, scene) = SceneDocument::<()>::from_json(SCENE)?.instantiate(|_, _| {})?;
        let sensor = scene.entity("sensor").unwrap();
        world.insert(
            sensor,
            Sprite {
                texture,
                size: FLOOR[2] * 2.0,
                layer: 0,
            },
        )?;
        world.insert(
            sensor,
            ShapeCollider2d::new(Shape2d::convex_polygon(&FLOOR).unwrap()),
        )?;
        world.insert(sensor, Sensor2d)?;
        world.insert(sensor, CollisionFilter2d { layer: 1, mask: 2 })?;

        let probe = add_probe(&mut world, Vec2::new(-0.78, 0.0), 2)?;
        let filtered_probe = add_probe(&mut world, Vec2::new(-0.78, 0.08), 4)?;
        Ok(Self {
            world,
            physics: PhysicsState2d::default(),
            sensor,
            probe,
            filtered_probe,
            entered: 0,
            exited: 0,
            active: false,
            assets,
            texture,
            renderer: None,
        })
    }

    fn step(&mut self, dt: Duration) {
        let config = Physics2d {
            gravity: Vec2::ZERO,
        };
        for event in self.physics.step(&config, &mut self.world, dt) {
            match *event {
                TriggerEvent2d::Entered { sensor, other } => {
                    assert_eq!((sensor, other), (self.sensor, self.probe));
                    self.active = true;
                    self.entered += 1;
                }
                TriggerEvent2d::Exited { sensor, other } => {
                    assert_eq!((sensor, other), (self.sensor, self.probe));
                    self.active = false;
                    self.exited += 1;
                }
            }
        }
        let position = self.world.get::<Transform>(self.probe).unwrap().position;
        if position.x > 0.86 {
            for probe in [self.probe, self.filtered_probe] {
                self.world.get_mut::<Transform>(probe).unwrap().position.x = -0.78;
            }
        }
    }

    fn check(&mut self) {
        let WorldTransform(matrix) = *self.world.get::<WorldTransform>(self.sensor).unwrap();
        let bounds = self
            .world
            .get::<ShapeCollider2d>(self.sensor)
            .unwrap()
            .bounds(matrix)
            .unwrap();
        let half = self.world.get::<Sprite>(self.sensor).unwrap().size * 0.5;
        let corners = [
            -half,
            Vec2::new(half.x, -half.y),
            half,
            Vec2::new(-half.x, half.y),
        ];
        let points = corners.map(|point| matrix.transform_point3(point.extend(0.0)).truncate());
        let min = points
            .into_iter()
            .fold(Vec2::splat(f32::INFINITY), Vec2::min);
        let max = points
            .into_iter()
            .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
        assert!(bounds.min().abs_diff_eq(min, 1e-6));
        assert!(bounds.max().abs_diff_eq(max, 1e-6));

        for _ in 0..180 {
            self.step(Duration::from_secs_f32(1.0 / 60.0));
        }
        assert_eq!((self.entered, self.exited), (1, 1));
        println!("Child sprite and polygon bounds agree. Only the matching layer triggered.");
    }
}

fn add_probe(world: &mut World, position: Vec2, layer: u32) -> Result<Entity, Box<dyn Error>> {
    let probe = world.spawn();
    world.insert(
        probe,
        Transform {
            position: position.extend(0.0),
            ..Transform::default()
        },
    )?;
    world.insert(
        probe,
        ShapeCollider2d::new(Shape2d::circle(PROBE_RADIUS).unwrap()),
    )?;
    world.insert(probe, CollisionFilter2d { layer, mask: 1 })?;
    let mut body = RigidBody2d::dynamic();
    body.velocity = Vec2::new(0.48, 0.0);
    world.insert(probe, body)?;
    Ok(probe)
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Tokio runtime");
        let renderer = runtime
            .block_on(Renderer::new(ctx.window()))
            .and_then(|mut renderer| {
                renderer.load_sprite_texture(&self.assets, self.texture)?;
                Ok(renderer)
            });
        match renderer {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        if ctx
            .input()
            .button(InputButton::Key(KeyCode::Escape))
            .pressed
        {
            ctx.request_exit();
        } else {
            self.step(ctx.delta_time());
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let WorldTransform(matrix) = *self.world.get::<WorldTransform>(self.sensor).unwrap();
        let outline = FLOOR.map(|point| matrix.transform_point3(point.extend(0.0)).truncate());
        let color = if self.active {
            [0.2, 1.0, 0.4]
        } else {
            [1.0, 0.8, 0.3]
        };
        let mut lines = Vec::new();
        add_outline(&mut lines, &outline, color);
        for (entity, body) in self.world.query::<RigidBody2d>() {
            if body.velocity == Vec2::ZERO {
                continue;
            }
            let center = self
                .world
                .get::<Transform>(entity)
                .unwrap()
                .position
                .truncate();
            let outline = std::array::from_fn::<_, 32, _>(|index| {
                let angle = index as f32 * std::f32::consts::TAU / 32.0;
                center + Vec2::from_angle(angle) * PROBE_RADIUS
            });
            let color = if entity == self.probe {
                [0.3, 0.8, 1.0]
            } else {
                [0.6, 0.6, 0.7]
            };
            add_outline(&mut lines, &outline, color);
        }
        let message = format!(
            "PHYSICS SHAPES / ESC QUIT\nBLUE TRIGGERS / GRAY FILTERED\nENTER {} / EXIT {}",
            self.entered, self.exited
        );
        let ui = UiFrame {
            items: vec![UiItem::Text(TextRun {
                text: &message,
                position: Vec2::splat(18.0),
                scale: 1.5,
                color: [0.93, 0.95, 0.98, 1.0],
            })],
        };
        let camera = OrthographicCamera {
            position: Vec2::ZERO,
            height: 1.3,
        };
        if let Err(error) = renderer.render_sprites_with_ui(
            [0.03, 0.04, 0.06, 1.0],
            &self.world,
            &camera,
            &lines,
            &ui,
            UiResponse::default(),
        ) {
            ctx.request_exit_with_error(error.into());
        }
    }
}

fn add_outline(lines: &mut Vec<DebugLine2d>, vertices: &[Vec2], color: [f32; 3]) {
    for index in 0..vertices.len() {
        lines.push(DebugLine2d {
            start: vertices[index],
            end: vertices[(index + 1) % vertices.len()],
            color,
        });
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let directory = embedded_assets::EmbeddedAssets::new(&[(
        "terrain.png",
        include_bytes!("../sprites-atlas/assets/terrain.png"),
    )])?;
    let mut assets = AssetStore::new(directory.path());
    let texture = assets.load("terrain.png")?;
    let mut demo = Demo::new(assets, texture)?;
    if std::env::args().nth(1).as_deref() == Some("--check") {
        demo.check();
    } else {
        Engine::new()
            .with_title("Physics Shapes")
            .with_size(780, 500)
            .run(demo)?;
    }
    Ok(())
}
