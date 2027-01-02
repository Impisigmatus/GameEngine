use std::{
    fs::{self, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use game_engine::{TiledCache, TiledCacheError, TiledDiff, TiledImportOptions, TiledWindow, Vec2};
use serde_json::json;

const ATLAS: &[u8] = include_bytes!("../integration/game/resources/maps/terrain.tsj");

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "gameengine-tiled-cache-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn export(output: &Path, source: &Path, revision: &str) {
    let width = 129;
    let height = 33;
    let mut solids = vec![0; width * height];
    solids[width + 31..=width + 32].fill(1);
    solids[32 * width + 128] = 2;
    let map = json!({
        "orientation":"orthogonal","width":width,"height":height,"tilewidth":16,"tileheight":16,
        "tilesets":[{"firstgid":1,"source":"within/terrain.tsj"}],
        "layers":[
            {"id":5,"name":"solids","type":"tilelayer","width":width,"height":height,"data":solids,
                "properties":[{"name":"solid","type":"bool","value":true},{"name":"casts_shadow","type":"bool","value":true}]},
            {"id":7,"name":"hidden","type":"tilelayer","width":width,"height":height,
                "visible":false,"data":vec![4; width * height]},
            {"id":8,"name":"objects","type":"objectgroup","objects":[
                {"id":101,"name":"point","point":true,"x":17,"y":21}
            ]}
        ]
    });
    TiledCache::export(
        source,
        "test/map",
        revision,
        &serde_json::to_vec(&map).unwrap(),
        ATLAS,
        TiledImportOptions {
            origin_px: Vec2::ZERO,
            pixels_per_unit: 16.0,
        },
        output,
    )
    .unwrap();
}

#[test]
fn export_is_reproducible_across_directories_and_chunks_preserve_edges() {
    let scratch = Scratch::new();
    let a = scratch.0.join("a");
    let b = scratch.0.join("b");
    export(&a, Path::new("one/map.tmj"), "r1");
    export(&b, Path::new("two/map.tmj"), "r1");
    assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
    let mut cache = TiledCache::open(&a, "test/map", "r1").unwrap();
    assert_eq!(cache.dimensions(), (129, 33));
    assert_eq!(cache.tile_layer_ids().collect::<Vec<_>>(), [5, 7]);
    assert!(!cache.layers()[1].visible);
    assert_eq!(cache.layers()[2].objects[0].id, 101);
    let left = cache.read_chunk(0, 0).unwrap();
    let right = cache.read_chunk(1, 0).unwrap();
    assert_eq!(left.cells()[63], 1);
    assert_eq!(right.cells()[32], 1);
    let corner = cache.read_chunk(4, 1).unwrap();
    assert_eq!(corner.dimensions(), (1, 1));
    assert_eq!(corner.cells(), [2, 4]);
    let window = TiledWindow::new(&mut cache, (1, 0), None).unwrap();
    assert_eq!(window.colliders.len(), 1);
    assert_eq!(window.colliders[0].min(), Vec2::new(31.0, -2.0));
    assert_eq!(window.colliders[0].max(), Vec2::new(33.0, -1.0));
    assert_eq!(window.colliders, window.shadow_occluders);
    let visible: Vec<_> = window
        .tilemap
        .visible(
            &game_engine::OrthographicCamera {
                position: Vec2::new(32.0, -1.5),
                height: 4.0,
            },
            game_engine::PhysicalSize::new(640, 480),
        )
        .collect();
    assert_eq!(visible.len(), 2);
}

#[test]
fn edits_survive_reopen_and_rollback_rejects_mismatched_revision() {
    let scratch = Scratch::new();
    let path = scratch.0.join("map.getile");
    export(&path, Path::new("map.tmj"), "r1");
    let mut cache = TiledCache::open(&path, "test/map", "r1").unwrap();
    let mut edits = TiledDiff::new(&cache);
    edits.set_cell(&mut cache, 5, 31, 1, 0).unwrap();
    edits.set_cell(&mut cache, 5, 40, 1, 1).unwrap();
    edits.set_cell(&mut cache, 5, 40, 1, 0).unwrap();
    let saved = edits.to_json().unwrap();
    drop(cache);
    let mut cache = TiledCache::open(&path, "test/map", "r1").unwrap();
    let edits = TiledDiff::from_json(&saved, &mut cache).unwrap();
    assert_eq!(edits.to_json().unwrap(), saved);
    let mut window = TiledWindow::new(&mut cache, (1, 0), Some(&edits)).unwrap();
    assert_eq!(window.colliders[0].min().x, 32.0);
    assert!(
        window
            .navigation
            .is_walkable(window.navigation.cell(31, 1).unwrap())
    );
    window.update(&mut cache, (2, 0), Some(&edits)).unwrap();
    assert_eq!(window.timing.chunks_read, 2);
    window.update(&mut cache, (1, 0), Some(&edits)).unwrap();
    assert_eq!(window.colliders[0].min().x, 32.0);

    export(&path, Path::new("map.tmj"), "r2");
    assert!(matches!(
        TiledCache::open(&path, "test/map", "r1"),
        Err(TiledCacheError::Revision)
    ));
    let mut cache = TiledCache::open(&path, "test/map", "r2").unwrap();
    assert!(matches!(
        TiledDiff::from_json(&saved, &mut cache),
        Err(TiledCacheError::Revision)
    ));
    assert!(window.update(&mut cache, (2, 0), None).is_err());
    assert_eq!(window.colliders[0].min().x, 32.0);
}

#[test]
fn damaged_chunk_is_rejected_without_replacing_the_window() {
    let scratch = Scratch::new();
    let path = scratch.0.join("map.getile");
    export(&path, Path::new("map.tmj"), "r1");
    let mut file = OpenOptions::new().write(true).open(&path).unwrap();
    file.seek(SeekFrom::End(-2)).unwrap();
    file.write_all(&[0xaa, 0xbb]).unwrap();
    drop(file);
    let mut cache = TiledCache::open(&path, "test/map", "r1").unwrap();
    let mut window = TiledWindow::new(&mut cache, (1, 0), None).unwrap();
    let before = window.tilemap.clone();
    assert!(window.update(&mut cache, (4, 1), None).is_err());
    assert_eq!(window.tilemap, before);
    assert!(cache.read_chunk(5, 0).is_err());
}

#[test]
fn grid_aligned_object_does_not_block_touching_neighbor_cells() {
    let scratch = Scratch::new();
    let path = scratch.0.join("map.getile");
    let source = json!({
        "orientation":"orthogonal","width":64,"height":33,"tilewidth":16,"tileheight":16,
        "tilesets":[{"firstgid":1,"source":"terrain.tsj"}],
        "layers":[{"id":1,"name":"objects","type":"objectgroup","objects":[{
            "id":1,"x":208,"y":16,"width":16,"height":16,
            "properties":[{"name":"solid","type":"bool","value":true}]
        }]}]
    });
    TiledCache::export(
        Path::new("map.tmj"),
        "grid",
        "r1",
        &serde_json::to_vec(&source).unwrap(),
        ATLAS,
        TiledImportOptions {
            origin_px: Vec2::new(512.0, 256.0),
            pixels_per_unit: 320.0,
        },
        &path,
    )
    .unwrap();
    let mut cache = TiledCache::open(&path, "grid", "r1").unwrap();
    let window = TiledWindow::new(&mut cache, (0, 0), None).unwrap();
    for x in 12..=14 {
        for y in 0..=2 {
            assert_eq!(
                window
                    .navigation
                    .is_walkable(window.navigation.cell(x, y).unwrap()),
                (x, y) != (13, 1)
            );
        }
    }
}

#[test]
fn window_rejects_another_cache_with_the_same_key_and_revision() {
    let scratch = Scratch::new();
    let original = scratch.0.join("original.getile");
    export(&original, Path::new("map.tmj"), "r1");
    let mut first = TiledCache::open(&original, "test/map", "r1").unwrap();
    let mut window = TiledWindow::new(&mut first, (0, 0), None).unwrap();

    let other = scratch.0.join("other.getile");
    let source = json!({
        "orientation":"orthogonal","width":32,"height":32,"tilewidth":16,"tileheight":16,
        "tilesets":[{"firstgid":1,"source":"terrain.tsj"}],"layers":[]
    });
    TiledCache::export(
        Path::new("map.tmj"),
        "test/map",
        "r1",
        &serde_json::to_vec(&source).unwrap(),
        ATLAS,
        TiledImportOptions::default(),
        &other,
    )
    .unwrap();
    let mut second = TiledCache::open(&other, "test/map", "r1").unwrap();
    let previous = window.tilemap.clone();
    assert!(window.update(&mut second, (0, 0), None).is_err());
    assert_eq!(window.tilemap, previous);
}
