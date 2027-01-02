use std::path::Path;

use game_engine::{Aabb2, TiledImportOptions, TiledMap, TiledProperty, TiledShape, Vec2};
use serde::Deserialize;
use serde_json::json;

const ATLAS: &[u8] = include_bytes!("../integration/game/resources/maps/terrain.tsj");

#[derive(Deserialize)]
struct Export {
    levels: Vec<Level>,
}

#[derive(Deserialize)]
struct Level {
    background: Vec<u8>,
    solids: Vec<u8>,
    exit: Bounds,
    checkpoint: Bounds,
    platform: Bounds,
    slope: [[f32; 2]; 2],
    spawns: Vec<[f32; 2]>,
}

#[derive(Deserialize)]
struct Bounds {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

#[test]
fn platformer_maps_match_the_network_export_and_tile_collision_coverage() {
    let exported: Export = serde_json::from_slice(include_bytes!(
        "../examples/server/levels/platformer.v1.json"
    ))
    .unwrap();
    let maps = [
        include_bytes!("../integration/game/resources/maps/level-one.tmj").as_slice(),
        include_bytes!("../integration/game/resources/maps/level-two.tmj").as_slice(),
    ];
    assert_eq!(exported.levels.len(), maps.len());
    for (tmj, expected) in maps.into_iter().zip(exported.levels) {
        let map = TiledMap::from_json(
            Path::new("maps/level.tmj"),
            tmj,
            ATLAS,
            TiledImportOptions {
                origin_px: Vec2::new(512.0, 256.0),
                pixels_per_unit: 320.0,
            },
        )
        .unwrap();
        assert_eq!(
            map.layers[0].cells.as_deref(),
            Some(expected.background.as_slice())
        );
        assert_eq!(
            map.layers[1].cells.as_deref(),
            Some(expected.solids.as_slice())
        );
        assert_eq!(map.colliders, map.shadow_occluders);
        for (index, &tile) in expected.solids.iter().enumerate() {
            let center = Vec2::new(
                (index % 64) as f32 + 0.5 - 32.0,
                16.0 - (index / 64) as f32 - 0.5,
            ) / 20.0;
            let cell =
                Aabb2::new(center - Vec2::splat(0.024), center + Vec2::splat(0.024)).unwrap();
            assert_eq!(
                map.colliders
                    .iter()
                    .filter(|bounds| bounds.overlaps(cell))
                    .count(),
                usize::from(tile != 0)
            );
        }
        let object = |name: &str| {
            map.layers[2]
                .objects
                .iter()
                .find(|object| object.name == name)
                .unwrap()
                .shape
        };
        for (name, expected) in [
            ("Exit", expected.exit),
            ("Checkpoint", expected.checkpoint),
            ("MovingPlatform", expected.platform),
        ] {
            let TiledShape::Rectangle(bounds) = object(name) else {
                panic!("expected rectangle")
            };
            assert!(
                bounds
                    .min()
                    .abs_diff_eq(Vec2::new(expected.min_x, expected.min_y), 1e-6)
            );
            assert!(
                bounds
                    .max()
                    .abs_diff_eq(Vec2::new(expected.max_x, expected.max_y), 1e-6)
            );
        }
        let TiledShape::Segment(slope) = object("Slope") else {
            panic!("expected slope")
        };
        for (actual, expected) in slope.into_iter().zip(expected.slope) {
            assert!(actual.abs_diff_eq(Vec2::from_array(expected), 1e-6));
        }
        for (index, expected) in expected.spawns.into_iter().enumerate() {
            let TiledShape::Point(point) = object(&format!("Spawn{index:02}")) else {
                panic!("expected point")
            };
            assert!(point.abs_diff_eq(Vec2::from_array(expected), 1e-6));
        }
    }
}

fn sample() -> serde_json::Value {
    json!({
        "orientation":"orthogonal","width":3,"height":2,"tilewidth":16,"tileheight":16,
        "tilesets":[{"firstgid":1,"source":"atlas/terrain.tsj"}],
        "properties":[{"name":"label","type":"string","value":"demo"}],
        "layers":[
            {"id":1,"name":"walls","type":"tilelayer","width":3,"height":2,"data":[1,1,0,1,1,1],
                "visible":false,"properties":[{"name":"solid","type":"bool","value":true}]},
            {"id":2,"name":"geometry","type":"objectgroup","objects":[
                {"id":7,"name":"shadow","x":32,"y":0,"width":16,"height":16,
                    "properties":[{"name":"casts_shadow","type":"bool","value":true}]},
                {"id":8,"name":"ramp","x":32,"y":16,"polyline":[{"x":16,"y":-16},{"x":0,"y":0}],
                    "properties":[{"name":"solid","type":"bool","value":true}]}
            ]}
        ]
    })
}

fn import(map: serde_json::Value) -> Result<TiledMap, game_engine::DocumentError> {
    TiledMap::from_json(
        Path::new("map/preview.tmj"),
        &serde_json::to_vec(&map).unwrap(),
        ATLAS,
        TiledImportOptions {
            origin_px: Vec2::splat(16.0),
            pixels_per_unit: 16.0,
        },
    )
}

#[test]
fn rectangular_collision_and_shadow_roles_are_independent() {
    let map = import(sample()).unwrap();
    let bounds = |min, max| Aabb2::new(Vec2::from_array(min), Vec2::from_array(max)).unwrap();
    assert_eq!(
        map.colliders,
        [
            bounds([-1.0, -1.0], [2.0, 0.0]),
            bounds([-1.0, 0.0], [1.0, 1.0])
        ]
    );
    assert_eq!(map.shadow_occluders, [bounds([1.0, 0.0], [2.0, 1.0])]);
    assert_eq!(map.slopes, [[Vec2::new(1.0, 0.0), Vec2::new(2.0, 1.0)]]);
    assert_eq!(
        map.properties["label"],
        TiledProperty::String("demo".into())
    );
    assert!(!map.layers[0].visible);
    assert_eq!(
        map.image_path,
        Path::new("map/atlas/../textures/terrain.png")
    );
}

#[test]
fn unsupported_object_and_tile_report_exact_location() {
    let mut map = sample();
    map["layers"][1]["objects"][0]["rotation"] = json!(15);
    let error = import(map).unwrap_err();
    assert_eq!(error.file, Path::new("map/preview.tmj"));
    assert!(
        error
            .field
            .contains(r#"layers[1].objects[0] (id 7, name "shadow")"#)
    );

    for bit in [0x1000_0000u32, 0x2000_0000, 0x4000_0000, 0x8000_0000] {
        let mut map = sample();
        map["layers"][0]["data"][0] = json!(bit | 1);
        assert_eq!(import(map).unwrap_err().field, "layers[0].data[0]");
    }
}

#[test]
fn atlas_color_key_reports_the_tileset_file() {
    let mut atlas: serde_json::Value = serde_json::from_slice(ATLAS).unwrap();
    atlas["transparentcolor"] = json!("#ff00ff");
    let error = TiledMap::from_json(
        Path::new("map/preview.tmj"),
        &serde_json::to_vec(&sample()).unwrap(),
        &serde_json::to_vec(&atlas).unwrap(),
        TiledImportOptions::default(),
    )
    .unwrap_err();
    assert_eq!(error.file, Path::new("map/atlas/terrain.tsj"));
    assert_eq!(error.field, "transparentcolor");
}
