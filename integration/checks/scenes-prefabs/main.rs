mod benchmark;
mod nested;
mod reload;

use std::path::Path;

use game_engine::{PrefabFile, SceneFile, Vec3, WorldTransform};

const SCENE: &[u8] = br#"{
  "version": 1,
  "nodes": [{"id": "root", "local": {"position": [2, 0, 0]}, "data": null}]
}"#;

const PREFAB: &[u8] = br#"{
  "version": 1,
  "nodes": [{"id": "marker", "local": {"position": [0, 1, 0]}, "data": null}]
}"#;

#[test]
#[ignore = "interactive file watcher"]
fn watch_reload() -> Result<(), Box<dyn std::error::Error>> {
    reload::run()
}

#[test]
#[ignore = "release benchmark"]
fn benchmark_reload() -> Result<(), Box<dyn std::error::Error>> {
    reload::benchmark()
}

#[test]
#[ignore = "release benchmark"]
fn benchmark_scene() -> Result<(), Box<dyn std::error::Error>> {
    benchmark::run()
}

#[test]
fn check_prefabs() -> Result<(), Box<dyn std::error::Error>> {
    let scene = SceneFile::<()>::from_json(Path::new("scene-v1.json"), SCENE, "example/level")?;
    let prefab =
        PrefabFile::<()>::from_json(Path::new("prefab-v1.json"), PREFAB, "example/marker")?;
    let scene_json = scene.to_json()?;
    let prefab_json = prefab.to_json()?;
    let scene = SceneFile::<()>::from_json(Path::new("scene-v2.json"), &scene_json, scene.key())?;
    let prefab =
        PrefabFile::<()>::from_json(Path::new("prefab-v2.json"), &prefab_json, prefab.key())?;
    assert_eq!(scene_json, scene.to_json()?);
    assert_eq!(prefab_json, prefab.to_json()?);
    let (mut world, mut instance) = scene.document().instantiate(|_, _| {})?;
    let root = instance.entity("root").expect("root node");
    let nodes =
        instance.instantiate_prefab(&mut world, prefab.document(), Some(root), |_, _| {})?;
    let matrix = world
        .get::<WorldTransform>(nodes["marker"])
        .expect("marker matrix")
        .0;
    assert_eq!(
        matrix.transform_point3(Vec3::ZERO),
        Vec3::new(2.0, 1.0, 0.0)
    );
    println!("The attached prefab inherited its parent's position");
    nested::run()?;
    Ok(())
}
