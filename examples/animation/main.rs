#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

#[path = "../sprites-atlas/window.rs"]
mod window;

use game_engine::{
    AnimationClip, AnimationPlayback, Animator, AssetStore, Camera2d, Sprite, SpriteFrame,
    Transform, Vec2, World,
};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "Sprite animation",
        |renderer| {
            let directory = embedded_assets::EmbeddedAssets::new(&[(
                "terrain.png",
                include_bytes!("../sprites-atlas/assets/terrain.png"),
            )])?;
            let mut assets = AssetStore::new(directory.path());
            let texture = assets.load("terrain.png")?;
            renderer.load_sprite_texture(&assets, texture)?;
            let clip = AnimationClip::new(
                AnimationPlayback::Loop,
                (0..4).map(|i| {
                    (
                        SpriteFrame {
                            x: i * 16,
                            y: 0,
                            width: 16,
                            height: 16,
                        },
                        Duration::from_millis(300),
                    )
                }),
            )?;
            let mut world = World::new();
            let entity = world.spawn();
            world.insert(entity, Transform::default())?;
            world.insert(
                entity,
                Sprite {
                    texture,
                    size: Vec2::splat(0.8),
                    layer: 0,
                },
            )?;
            world.insert(entity, Animator::new(clip))?;
            Ok((world, entity))
        },
        |renderer, (world, entity), ctx| {
            world
                .get_mut::<Animator>(*entity)
                .unwrap()
                .advance(ctx.frame_time());
            renderer.render_sprites(
                [0.03, 0.04, 0.06, 1.0],
                world,
                Camera2d::default().projection(),
            )
        },
    )
}
