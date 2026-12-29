use game_engine::{Camera2d, PhysicalSize, TileLayer, Tilemap, Vec2};

fn loaded_map(active_chunk: usize) -> Tilemap {
    let mut cells = vec![0; 8];
    cells[active_chunk * 2..active_chunk * 2 + 2].fill(1);
    Tilemap::new(
        Vec2::new(-1.0, 0.25),
        Vec2::splat(0.5),
        4,
        2,
        1,
        vec![TileLayer { order: 0, cells }],
    )
    .unwrap()
}

fn main() {
    let camera = Camera2d::default();
    let viewport = PhysicalSize::new(800, 600);
    for chunk in [0, 1] {
        let map = loaded_map(chunk);
        let cells: Vec<_> = map.visible(camera.projection(), viewport).collect();
        assert_eq!(cells.len(), 2);
        assert!(
            cells
                .iter()
                .all(|(_, pos, _)| (pos.x > 0.0) == (chunk == 1))
        );
        println!("Chunk {chunk}: {cells:?}");
    }
}
