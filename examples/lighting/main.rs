#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

#[path = "../sprites-atlas/window.rs"]
mod window;

use game_engine::{
    Aabb2, AmbientLight2d, AssetStore, Camera2d, Lighting2d, ParticleSystem2d, PointLight2d,
    Sprite, Transform, UiFrame, UiResponse, Vec2, World,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "2D lighting",
        |renderer| {
            let directory = embedded_assets::EmbeddedAssets::new(&[(
                "diamond.png",
                include_bytes!("../sprites-atlas/assets/diamond.png"),
            )])?;
            let mut assets = AssetStore::new(directory.path());
            let texture = assets.load("diamond.png")?;
            renderer.load_sprite_texture(&assets, texture)?;
            let mut world = World::new();
            let entity = world.spawn();
            world.insert(entity, Transform::default())?;
            world.insert(
                entity,
                Sprite {
                    texture,
                    size: Vec2::splat(1.0),
                    layer: 0,
                },
            )?;
            Ok((world, ParticleSystem2d::new(0, 0)))
        },
        |renderer, (world, particles), _| {
            let occluders = [Aabb2::new(Vec2::new(-0.2, -0.07), Vec2::new(0.2, 0.07)).unwrap()];
            let light = Lighting2d {
                ambient: AmbientLight2d([0.25; 3]),
                point: Some(PointLight2d {
                    position: Vec2::new(-0.3, 0.4),
                    color: [1.0, 0.85, 0.5],
                    intensity: 1.5,
                    radius: 1.2,
                    height: 0.2,
                }),
                occluders: &occluders,
            };
            renderer.render_tilemap_with_lighting(
                [0.03, 0.04, 0.06, 1.0],
                (world, None),
                Camera2d::default().projection(),
                &[],
                (&UiFrame::default(), UiResponse::default()),
                (particles, light),
            )
        },
    )
}
