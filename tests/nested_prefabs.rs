use std::path::Path;

use game_engine::{
    DocumentError, SceneError, SceneFile, SceneSlot, SceneSource, Vec3, WorldTransform,
};
use serde::Deserialize;
use serde_json::{Value, json};

fn source(key: &str, body: Value) -> SceneSource {
    SceneSource::from_json(Path::new(key), &serde_json::to_vec(&body).unwrap(), key).unwrap()
}

fn error<T>(result: Result<T, DocumentError>) -> DocumentError {
    result.err().expect("expected an invalid prefab")
}

#[test]
fn nested_instances_are_independent_and_lookup_preserves_boundaries() {
    let light = source(
        "light",
        json!({
            "version":3,"key":"light","nodes":[
                {"id":"bulb","local":{"position":[0,1,0]},"data":{"brightness":1}},
                {"id":"frame","data":{}}
            ]
        }),
    );
    let house = source(
        "house",
        json!({
            "version":3,"key":"house","nodes":[{"id":"porch","data":{}}],
            "instances":[{"id":"b/c","prefab":"light","parent":"porch",
                "overrides":[{"node":"bulb","data":{"brightness":2}}]}]
        }),
    );
    let alternate = source(
        "alternate",
        json!({
            "version":3,"key":"alternate","nodes":[],
            "instances":[{"id":"c","prefab":"light"}]
        }),
    );
    let map = source(
        "map",
        json!({
            "version":3,"key":"map","nodes":[{"id":"spawn","local":{"position":[4,0,0]},"data":{}}],
            "instances":[
                {"id":"a","prefab":"house","parent":"spawn","overrides":[
                    {"instances":["b/c"],"node":"bulb","local":{"position":[0,2,0]},"data":{"brightness":3}}
                ]},
                {"id":"clone","prefab":"house"},
                {"id":"a/b","prefab":"alternate"}
            ]
        }),
    );
    let scene = map.resolve::<Value>(&[light, house, alternate]).unwrap();
    let (mut world, mut instance) = scene
        .try_instantiate::<SceneError>(|components, data| {
            if let Some(value) = data.get("brightness").and_then(Value::as_u64) {
                components.insert(value)?;
            }
            Ok(())
        })
        .unwrap();
    let light = instance.prefab_entity(&["a", "b/c"], "bulb").unwrap();
    let second = instance.prefab_entity(&["clone", "b/c"], "bulb").unwrap();
    let third = instance.prefab_entity(&["a/b", "c"], "bulb").unwrap();
    assert_eq!(world.get::<u64>(light), Some(&3));
    assert_eq!(world.get::<u64>(second), Some(&2));
    assert_eq!(world.get::<u64>(third), Some(&1));
    let position = world
        .get::<WorldTransform>(light)
        .unwrap()
        .0
        .transform_point3(Vec3::ZERO);
    assert_eq!(position, Vec3::new(4.0, 2.0, 0.0));
    let porch = instance.prefab_entity(&["a"], "porch").unwrap();
    let frame = instance.prefab_entity(&["a", "b/c"], "frame").unwrap();
    assert_eq!(instance.parent(frame), Some(porch));
    assert_eq!(instance.parent(porch), instance.entity("spawn"));
    assert!(world.despawn(light));
    instance.prune_despawned(&world);
    assert_eq!(instance.prefab_entity(&["a", "b/c"], "bulb"), None);
    assert_eq!(
        instance.prefab_entity(&["clone", "b/c"], "bulb"),
        Some(second)
    );
}

#[test]
fn export_preserves_source_data_without_flattening() {
    let bytes = br#"{"version":3,"key":"map","nodes":[{"id":"root","data":{"z":null,"a":184467440737095516161}}],"instances":[{"id":"child","prefab":"item","overrides":[{"node":"root","data":{"z":null}}]}]}"#;
    let scene = SceneSource::from_json(Path::new("source.json"), bytes, "map").unwrap();
    let output = scene.to_json().unwrap();
    let moved = SceneSource::from_json(Path::new("moved.json"), &output, "map").unwrap();
    assert_eq!(moved.key(), "map");
    assert_eq!(moved.to_json().unwrap(), output);
    let text = std::str::from_utf8(&output).unwrap();
    assert!(text.contains(r#""a":184467440737095516161"#));
    assert!(text.contains(r#""data":{"z":null}"#));
    assert!(SceneFile::<Value>::from_json(Path::new("source.json"), &output, "map").is_err());

    let v2 = br#"{"version":2,"key":"map","nodes":[],"instances":false}"#;
    let migrated = SceneSource::from_json(Path::new("old.json"), v2, "map").unwrap();
    assert!(migrated.resolve::<Value>(&[]).is_ok());
}

#[test]
fn cycle_or_unknown_reference_preserves_the_active_scene() {
    let first = source(
        "a",
        json!({"version":3,"key":"a","nodes":[],"instances":[{"id":"b","prefab":"b"}]}),
    );
    let second = source(
        "b",
        json!({"version":3,"key":"b","nodes":[],"instances":[{"id":"a","prefab":"a"}]}),
    );
    let map = source(
        "map",
        json!({"version":3,"key":"map","nodes":[],"instances":[{"id":"first","prefab":"a"}]}),
    );
    let mut slot = SceneSlot::default();
    slot.try_switch("current", |_| Ok::<_, DocumentError>(1))
        .unwrap();
    let failure =
        error(slot.try_switch("new", |_| map.resolve::<Value>(&[first, second]).map(|_| 2)));
    assert_eq!(failure.file, Path::new("b"));
    assert_eq!(failure.field, "instances[0].prefab");
    assert!(failure.reason.contains("a → b → a"));
    assert_eq!(slot.active(), Some((&"current", &1)));
    assert!(
        error(map.resolve::<Value>(&[]))
            .reason
            .contains("unknown prefab")
    );

    let direct = source(
        "self",
        json!({"version":3,"key":"self","nodes":[],"instances":[{"id":"self","prefab":"self"}]}),
    );
    assert!(
        error(direct.resolve::<Value>(&[]))
            .reason
            .contains("self → self")
    );
}

#[test]
fn overrides_validate_property_and_type_and_reject_duplicate_writes() {
    #[derive(Deserialize)]
    struct Data {
        #[serde(rename = "speed")]
        _speed: u32,
    }
    let item = || {
        source(
            "item",
            json!({"version":3,"key":"item","nodes":[{"id":"node","data":{"speed":1}}]}),
        )
    };
    let root = |overrides| {
        source(
            "root",
            json!({"version":3,"key":"root","nodes":[],"instances":[
                {"id":"i","prefab":"item","overrides":overrides}
            ]}),
        )
    };
    assert!(
        error(root(json!([{"node":"absent","data":{"speed":2}}])).resolve::<Data>(&[item()]))
            .reason
            .contains("unknown override target")
    );
    assert!(
        error(root(json!([{"node":"node","data":{"other":2}}])).resolve::<Data>(&[item()]))
            .reason
            .contains("unknown data property")
    );
    let invalid_type =
        error(root(json!([{"node":"node","data":{"speed":"bad"}}])).resolve::<Data>(&[item()]));
    assert_eq!(invalid_type.file, Path::new("root"));
    assert_eq!(
        invalid_type.field,
        r#"instances[0].overrides[0].data["speed"]"#
    );
    let invalid_rotation = error(
        root(json!([{"node":"node","local":{"rotation":[0,0,0,0]}}])).resolve::<Data>(&[item()]),
    );
    assert_eq!(invalid_rotation.file, Path::new("root"));
    assert_eq!(
        invalid_rotation.field,
        "instances[0].overrides[0].local.rotation"
    );
    assert!(
        error(
            root(json!([{"node":"node","data":{"speed":2}},{"node":"node","data":{"speed":3}}]))
                .resolve::<Data>(&[item()])
        )
        .reason
        .contains("duplicate override")
    );
}

#[test]
fn bounds_depth_even_for_an_acyclic_catalog() {
    let make = |index: usize| {
        let key = format!("node-{index}");
        source(
            &key,
            json!({"version":3,"key":key,"nodes":[],"instances":[{"id":"next","prefab":format!("node-{}",index+1)}]}),
        )
    };
    let root = make(0);
    let catalog: Vec<_> = (1..=34).map(make).collect();
    assert!(
        error(root.resolve::<Value>(&catalog))
            .reason
            .contains("limit exceeded")
    );
}

#[test]
fn rejects_amplified_payload_before_type_decoding() {
    let large = source(
        "large",
        json!({
            "version":3,"key":"large","nodes":[{"id":"payload","data":"x".repeat(1024 * 1024)}]
        }),
    );
    let instances: Vec<_> = (0..33)
        .map(|index| json!({"id":index.to_string(),"prefab":"large"}))
        .collect();
    let root = source(
        "root",
        json!({"version":3,"key":"root","nodes":[],"instances":instances}),
    );
    // This would fail type decoding on the first string if expansion started instantiation.
    let failure = error(root.resolve::<u16>(&[large]));
    assert!(failure.reason.contains("data byte limit"));
}
