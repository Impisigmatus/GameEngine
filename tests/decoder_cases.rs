#[path = "../integration/support/decoder_cases.rs"]
mod support;

use game_engine::{SceneError, SceneSource, TiledImportOptions, TiledMap};
use std::path::Path;

#[test]
fn decoder_scene_cases() {
    let path = Path::new("level.json");
    let v1 = include_bytes!("../integration/game/resources/scenes/level-one.json");
    let v2 = br#"{"version":2,"key":"scene","nodes":[{"id":"root","data":null}]}"#;
    let v3 = br#"{"version":3,"key":"scene","nodes":[{"id":"root","data":null}],"instances":[{"id":"storage","prefab":"prefab"}]}"#;
    let invalid =
        br#"{"version":3,"key":"scene","nodes":[{"id":"root","parent":"root","data":null}]}"#;
    let prefab = SceneSource::from_json(path, br#"{"version":1,"nodes":[]}"#, "prefab").unwrap();
    let resolve = |bytes: &[u8]| {
        SceneSource::from_json(path, bytes, "scene")?
            .resolve::<serde_json::Value>(std::slice::from_ref(&prefab))
    };
    for valid in [v1.as_slice(), v2, v3] {
        assert!(resolve(valid).is_ok());
    }
    assert!(resolve(invalid).is_err());
    support::exercise(&[v1, v2, v3, invalid], 256 * 1024, |_, bytes| {
        if let Ok(scene) = resolve(bytes) {
            assert!(scene.try_instantiate::<SceneError>(|_, _| Ok(())).is_ok());
        }
    });
}

#[test]
fn decoder_tiled_cases() {
    let path = Path::new("level.tmj");
    let tmj = include_bytes!("../integration/game/resources/maps/level-one.tmj");
    let tsj = include_bytes!("../integration/game/resources/maps/terrain.tsj");
    let invalid = br#"{"orientation":"orthogonal","infinite":true}"#;
    let decode =
        |tmj: &[u8], tsj: &[u8]| TiledMap::from_json(path, tmj, tsj, TiledImportOptions::default());
    assert!(decode(tmj, tsj).is_ok());
    assert!(decode(invalid, tsj).is_err());
    assert!(decode(tmj, b"{}").is_err());
    // Mutate both files inside one budget, retaining the other file as context.
    support::exercise(&[tmj, tsj, invalid], 256 * 1024, |seed, bytes| {
        let result = if seed == 1 {
            decode(tmj, bytes)
        } else {
            decode(bytes, tsj)
        };
        if let Ok(map) = result {
            assert!(map.tilemap.bounds().is_some());
            assert!(map.image_size.0 > 0 && map.image_size.1 > 0);
        }
    });
}
