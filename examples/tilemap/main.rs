#[path = "../support/embedded_assets.rs"]
mod embedded_assets;

#[path = "../sprites-atlas/window.rs"]
mod window;

use game_engine::{
    AssetStore, Camera2d, SpriteFrame, TileLayer, TileSet, Tilemap, TilemapDraw, UiFrame,
    UiResponse, Vec2, World,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    window::run(
        "Tilemap",
        |renderer| {
            let directory = embedded_assets::EmbeddedAssets::new(&[(
                "terrain.png",
                include_bytes!("../sprites-atlas/assets/terrain.png"),
            )])?;
            let mut assets = AssetStore::new(directory.path());
            let texture = assets.load("terrain.png")?;
            renderer.load_sprite_texture(&assets, texture)?;
            let tiles = TileSet::new(
                (0..4)
                    .map(|i| SpriteFrame {
                        x: i * 16,
                        y: 0,
                        width: 16,
                        height: 16,
                    })
                    .collect(),
            )?;
            let map = Tilemap::new(
                Vec2::new(-0.75, 0.5),
                Vec2::splat(0.5),
                3,
                2,
                4,
                vec![
                    TileLayer {
                        order: 0,
                        cells: vec![1, 1, 1, 1, 1, 1],
                    },
                    TileLayer {
                        order: 1,
                        cells: vec![2, 0, 3, 0, 4, 0],
                    },
                ],
            )?;
            Ok((World::new(), map, tiles, texture))
        },
        |renderer, (world, map, tileset, texture), _| {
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
                Camera2d::default().projection(),
                &[],
                &UiFrame::default(),
                UiResponse::default(),
            )
        },
    )
}
