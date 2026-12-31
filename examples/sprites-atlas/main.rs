#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

mod window;

use game_engine::{AssetStore, Camera2d, Sprite, Transform, Vec2, Vec3, World};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "Sprites and atlas",
        |renderer| {
            let directory = embedded_assets::EmbeddedAssets::new(&[
                ("diamond.png", include_bytes!("assets/diamond.png")),
                ("terrain.png", include_bytes!("assets/terrain.png")),
            ])?;
            let mut assets = AssetStore::new(directory.path());
            let diamond = assets.load("diamond.png")?;
            let terrain = assets.load("terrain.png")?;
            // Loading fills the asset store. Upload each image before drawing it.
            for id in [diamond, terrain] {
                renderer.load_sprite_texture(&assets, id)?;
            }
            let mut world = World::new();
            for (index, texture) in [diamond, terrain, diamond].into_iter().enumerate() {
                let entity = world.spawn();
                world.insert(
                    entity,
                    Transform {
                        position: Vec3::new((index as f32 - 1.0) * 0.3, 0.0, 0.0),
                        ..Transform::default()
                    },
                )?;
                world.insert(
                    entity,
                    Sprite {
                        texture,
                        size: Vec2::splat(0.5),
                        layer: index as i32,
                    },
                )?;
            }
            Ok(world)
        },
        |renderer, world, _| {
            renderer.render_sprites(
                [0.03, 0.04, 0.06, 1.0],
                world,
                Camera2d::default().projection(),
            )
        },
    )
}
