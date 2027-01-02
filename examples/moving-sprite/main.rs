#[path = "../../integration/support/embedded_assets.rs"]
mod embedded_assets;
mod window;

use game_engine::{AssetStore, Camera2d, Sprite, Transform, Vec2, World};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "Moving sprite",
        |renderer| {
            let files = embedded_assets::EmbeddedAssets::new(&[(
                "diamond.png",
                include_bytes!("diamond.png"),
            )])?;
            let mut assets = AssetStore::new(files.path());
            let texture = assets.load("diamond.png")?;
            renderer.load_sprite_texture(&assets, texture)?;

            let mut world = World::new();
            let player = world.spawn();
            world.insert(player, Transform::default())?;
            world.insert(
                player,
                Sprite {
                    texture,
                    size: Vec2::splat(0.3),
                    layer: 0,
                },
            )?;
            Ok((world, player))
        },
        |(world, player), ctx| {
            let left = ctx.input().action("left").held;
            let right = ctx.input().action("right").held;
            let axis = f32::from(right) - f32::from(left);
            let player = world
                .get_mut::<Transform>(*player)
                .expect("player transform");
            let size = ctx.window().inner_size();
            let width = Camera2d::default().projection().height * size.width as f32
                / size.height.max(1) as f32;
            let limit = (width * 0.5 - 0.15).max(0.0);
            player.position.x = (player.position.x + axis * ctx.fixed_timestep().as_secs_f32())
                .clamp(-limit, limit);
        },
        |renderer, (world, _), _| {
            renderer.render_sprites(
                [0.03, 0.04, 0.06, 1.0],
                world,
                Camera2d::default().projection(),
            )
        },
    )
}
