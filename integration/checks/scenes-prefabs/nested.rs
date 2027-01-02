use std::{error::Error, path::Path};

use game_engine::{SceneError, SceneSource, Vec3, WorldTransform};
use serde::Deserialize;

#[derive(Deserialize)]
struct Data {
    color: Option<String>,
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let source = |key: &str, bytes: &[u8]| SceneSource::from_json(Path::new(key), bytes, key);
    let lamp = source(
        "buildings/lamp",
        br#"{"version":3,"key":"buildings/lamp","nodes":[{"id":"bulb","data":{"color":"white"}}]}"#,
    )?;
    let house = source(
        "buildings/house",
        br#"{
        "version":3,"key":"buildings/house",
        "nodes":[{"id":"porch","local":{"position":[0,1,0]},"data":{}}],
        "instances":[{"id":"light","prefab":"buildings/lamp","parent":"porch"}]
    }"#,
    )?;
    let village = source(
        "levels/village",
        br#"{
        "version":3,"key":"levels/village",
        "nodes":[
            {"id":"east","local":{"position":[5,0,0]},"data":{}},
            {"id":"west","local":{"position":[-5,0,0]},"data":{}}
        ],
        "instances":[
            {"id":"house-east","prefab":"buildings/house","parent":"east","overrides":[
                {"instances":["light"],"node":"bulb","data":{"color":"amber"}}
            ]},
            {"id":"house-west","prefab":"buildings/house","parent":"west","overrides":[
                {"instances":["light"],"node":"bulb","data":{"color":"blue"}}
            ]}
        ]
    }"#,
    )?;
    let saved = village.to_json()?;
    let village = source("levels/village", &saved)?;
    assert_eq!(saved, village.to_json()?);

    let scene = village.resolve::<Data>(&[lamp, house])?;
    let (world, instance) = scene.try_instantiate::<SceneError>(|components, data| {
        if let Some(color) = &data.color {
            components.insert(color.clone())?;
        }
        Ok(())
    })?;
    for (house, color, x) in [("house-east", "amber", 5.0), ("house-west", "blue", -5.0)] {
        let entity = instance.prefab_entity(&[house, "light"], "bulb").unwrap();
        assert_eq!(world.get::<String>(entity).unwrap(), color);
        let point = world
            .get::<WorldTransform>(entity)
            .unwrap()
            .0
            .transform_point3(Vec3::ZERO);
        assert_eq!(point, Vec3::new(x, 1.0, 0.0));
    }
    println!("Nested lights retain independent overrides and inherit their parent positions");
    Ok(())
}
