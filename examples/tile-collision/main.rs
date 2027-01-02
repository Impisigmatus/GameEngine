#[path = "../../integration/support/embedded_assets.rs"]
mod embedded_assets;
#[path = "../moving-sprite/window.rs"]
mod window;

use game_engine::{
    AssetStore, Camera2d, Collider2d, Physics2d, RigidBody2d, Sprite, SpriteFrame, TileLayer,
    TileSet, Tilemap, TilemapDraw, Transform, UiFrame, UiResponse, Vec2, Vec3, World,
};
use std::time::Duration;

const TILE: f32 = 0.30;
const WALL_X: f32 = 0.60;
const PLAYER_HALF: f32 = 0.12;
const PHYSICS: Physics2d = Physics2d {
    gravity: Vec2::ZERO,
};

fn spawn_scene() -> Result<(World, game_engine::Entity), Box<dyn std::error::Error>> {
    let mut world = World::new();
    for row in 0..3 {
        let wall = world.spawn();
        world.insert(
            wall,
            Transform {
                position: Vec3::new(WALL_X, (1 - row) as f32 * TILE, 0.0),
                ..Transform::default()
            },
        )?;
        world.insert(
            wall,
            Collider2d::new(Vec2::splat(TILE * 0.5)).ok_or("invalid wall bounds")?,
        )?;
        world.insert(wall, RigidBody2d::static_body())?;
    }
    let player = world.spawn();
    world.insert(
        player,
        Transform {
            position: Vec3::new(-0.65, 0.0, 0.0),
            ..Transform::default()
        },
    )?;
    world.insert(player, RigidBody2d::dynamic())?;
    world.insert(
        player,
        Collider2d::new(Vec2::splat(PLAYER_HALF)).ok_or("invalid player bounds")?,
    )?;
    Ok((world, player))
}

fn move_player(world: &mut World, player: game_engine::Entity, axis: f32, timestep: Duration) {
    world
        .get_mut::<RigidBody2d>(player)
        .expect("player body")
        .velocity
        .x = axis;
    PHYSICS.step(world, timestep);
    let player = world
        .get_mut::<Transform>(player)
        .expect("player transform");
    player.position.x = player.position.x.max(-0.75);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("--verify") {
        let (mut world, player) = spawn_scene()?;
        let timestep = Duration::from_secs_f32(1.0 / 60.0);
        for _ in 0..120 {
            move_player(&mut world, player, 1.0, timestep);
        }
        let stopped = world
            .get::<Transform>(player)
            .expect("player transform")
            .position
            .x;
        assert!((stopped - (WALL_X - TILE * 0.5 - PLAYER_HALF)).abs() < 0.001);
        move_player(&mut world, player, -1.0, timestep);
        assert!(
            world
                .get::<Transform>(player)
                .expect("player transform")
                .position
                .x
                < stopped
        );
        println!("Blocked by the wall for two seconds; moved away after reversing.");
        return Ok(());
    }

    window::run(
        "Tile collision",
        |renderer| {
            let (mut world, player) = spawn_scene()?;
            let files = embedded_assets::EmbeddedAssets::new(&[
                ("terrain.png", include_bytes!("terrain.png")),
                (
                    "diamond.png",
                    include_bytes!("../moving-sprite/diamond.png"),
                ),
            ])?;
            let mut assets = AssetStore::new(files.path());
            let terrain = assets.load("terrain.png")?;
            let diamond = assets.load("diamond.png")?;
            renderer.load_sprite_texture(&assets, terrain)?;
            renderer.load_sprite_texture(&assets, diamond)?;
            world.insert(
                player,
                Sprite {
                    texture: diamond,
                    size: Vec2::splat(2.0 * PLAYER_HALF),
                    layer: 1,
                },
            )?;
            let map = Tilemap::new(
                Vec2::new(WALL_X - TILE * 0.5, 1.5 * TILE),
                Vec2::splat(TILE),
                1,
                3,
                1,
                vec![TileLayer {
                    order: 0,
                    cells: vec![1; 3],
                }],
            )?;
            let tiles = TileSet::new(vec![SpriteFrame {
                x: 0,
                y: 0,
                width: 16,
                height: 16,
            }])?;
            Ok((world, player, map, tiles, terrain))
        },
        |(world, player, ..), ctx| {
            let axis = f32::from(ctx.input().action("right").held)
                - f32::from(ctx.input().action("left").held);
            move_player(world, *player, axis, ctx.fixed_timestep());
        },
        |renderer, (world, _, map, tileset, texture), ctx| {
            let size = ctx.window().inner_size();
            let aspect = size.width.max(1) as f32 / size.height.max(1) as f32;
            let mut camera = *Camera2d::default().projection();
            camera.height = camera.height.max(2.0 / aspect);
            renderer.render_tilemap_with_ui(
                [0.03, 0.04, 0.06, 1.0],
                (
                    world,
                    Some(TilemapDraw {
                        map,
                        tileset,
                        texture: *texture,
                    }),
                ),
                &camera,
                &[],
                &UiFrame::default(),
                UiResponse::default(),
            )
        },
    )
}
