use std::path::Path;

use game_engine::{PrefabDocument, PrefabFile, SceneDocument, SceneFile};
use serde::Deserialize;
use serde_json::Value;

#[test]
fn old_fixtures_migrate_without_changing_the_runtime_contract() {
    let source = Path::new("integration/game/resources/scenes/level-one.json");
    let bytes = include_bytes!("../integration/game/resources/scenes/level-one.json");
    let scene = SceneFile::<Value>::from_json(source, bytes, "platformer/level-one").unwrap();
    assert_eq!(scene.document().version, 1);
    assert_eq!(
        scene.document().nodes.len(),
        SceneDocument::<Value>::from_json(bytes)
            .unwrap()
            .nodes
            .len()
    );
    let saved = scene.to_json().unwrap();
    assert!(SceneDocument::<Value>::from_json(&saved).is_err());
    let moved =
        SceneFile::<Value>::from_json(Path::new("moved.json"), &saved, scene.key()).unwrap();
    assert_eq!(moved.key(), scene.key());
    assert_eq!(saved, moved.to_json().unwrap());

    let source = Path::new("beacon.json");
    let bytes = include_bytes!("../integration/game/resources/prefabs/beacon.json");
    assert!(PrefabDocument::<Value>::from_json(bytes).is_ok());
    let prefab = PrefabFile::<Value>::from_json(source, bytes, "platformer/beacon").unwrap();
    let saved = prefab.to_json().unwrap();
    let loaded = PrefabFile::<Value>::from_json(source, &saved, prefab.key()).unwrap();
    assert_eq!(saved, loaded.to_json().unwrap());
}

#[test]
fn canonical_export_orders_nested_objects_and_preserves_numbers_and_arrays() {
    let source = Path::new("scene.json");
    let left = br#"{"version":2,"key":"scene","nodes":[{"id":"a","data":{"z":[2,1],"a":{"y":2,"x":184467440737095516161}}},{"id":"b","data":null}]}"#;
    let right = br#"{"key":"scene","version":2,"nodes":[{"data":{"a":{"x":184467440737095516161,"y":2},"z":[2,1]},"id":"a"},{"data":null,"id":"b"}]}"#;
    let read = |bytes| SceneFile::<Value>::from_json(source, bytes, "scene").unwrap();
    let output = read(left).to_json().unwrap();
    assert_eq!(output, read(right).to_json().unwrap());
    assert_eq!(output, read(&output).to_json().unwrap());
    assert_eq!(
        read(&output).document().nodes[0].data["z"],
        serde_json::json!([2, 1])
    );
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("184467440737095516161")
    );
}

#[test]
fn errors_identify_the_file_and_offending_field() {
    #[derive(Deserialize)]
    struct Shape {
        #[serde(rename = "size")]
        _size: [f32; 2],
    }

    let source = Path::new("broken.json");
    let parse_error = |bytes: &[u8]| {
        SceneFile::<Shape>::from_json(source, bytes, "scene")
            .err()
            .unwrap()
    };
    let error = parse_error(br#"{"version":1,"nodes":[{"id":"a","data":{"size":[1,"bad"]}}]}"#);
    assert_eq!(error.file, source);
    assert_eq!(error.field, "nodes[0].data.size[1]");
    assert_eq!(
        parse_error(br#"{"version":99,"nodes":[{"data":false}]}"#).field,
        "version"
    );
    let error = parse_error(br#"{"version":2,"key":"wrong","nodes":[]}"#);
    assert_eq!(error.field, "key");

    let parse_error = |bytes: &[u8]| {
        SceneFile::<Value>::from_json(source, bytes, "scene")
            .err()
            .unwrap()
    };
    let error =
        parse_error(br#"{"version":1,"nodes":[{"id":"a","data":null},{"id":"a","data":null}]}"#);
    assert_eq!(error.field, "nodes[1].id");
    let error = parse_error(br#"{"version":1,"nodes":[{"id":"a","parent":"gone","data":null}]}"#);
    assert_eq!(error.field, "nodes[0].parent");
    let error = parse_error(br#"{"version":1,"nodes":[{"id":"a","parent":"a","data":null}]}"#);
    assert_eq!(error.field, "nodes");
    let error = parse_error(br#"{"version":1,"nodes":[],"nodes":[]}"#);
    assert!(error.reason.contains("duplicate field"));
}

#[test]
fn legacy_untagged_values_and_typed_float_exports_remain_compatible() {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum GameData {
        Float(f64),
        Text(String),
    }
    let bytes = br#"{"version":1,"nodes":[{"id":"a","data":1.25}]}"#;
    let legacy = SceneDocument::<GameData>::from_json(bytes).unwrap();
    assert_eq!(legacy.nodes[0].data, GameData::Float(1.25));
    let path = Path::new("float.json");
    let typed = SceneFile::<GameData>::from_json(path, bytes, "test/float").unwrap();
    assert_eq!(typed.document().nodes[0].data, GameData::Float(1.25));

    let bytes = br#"{"version":1,"nodes":[{"id":"a","data":0.10000000000000018}]}"#;
    let typed = SceneFile::<f64>::from_json(path, bytes, "test/float").unwrap();
    let exported = typed.to_json().unwrap();
    assert!(
        std::str::from_utf8(&exported)
            .unwrap()
            .contains("0.10000000000000018")
    );
    let loaded = SceneFile::<f64>::from_json(path, &exported, "test/float").unwrap();
    assert_eq!(exported, loaded.to_json().unwrap());
}

#[test]
fn missing_and_duplicate_fields_are_reported_with_their_names() {
    let source = Path::new("invalid.json");
    let parse = |bytes: &[u8]| {
        SceneFile::<Value>::from_json(source, bytes, "scene")
            .err()
            .unwrap()
            .field
    };
    assert_eq!(parse(br#"{"version":2,"nodes":[]}"#), "key");
    assert_eq!(
        parse(br#"{"version":1,"nodes":[{"data":null}]}"#),
        "nodes[0].id"
    );
    assert_eq!(parse(br#"{"version":1,"nodes":[],"nodes":[]}"#), "nodes");

    let scene = SceneFile::<Value>::from_json(
        source,
        br#"{"version":1,"nodes":[{"id":"a","data":{"x":1,"x":2}}]}"#,
        "scene",
    )
    .unwrap();
    assert_eq!(scene.to_json().unwrap_err().field, "nodes[0].data");
}

#[test]
fn legacy_value_keeps_game_fields_that_resemble_serde_markers() {
    let source = Path::new("markers.json");
    for key in [
        "$serde_json::private::Number",
        "$serde_json::private::RawValue",
    ] {
        let bytes = format!(r#"{{"version":1,"nodes":[{{"id":"a","data":{{"{key}":"123"}}}}]}}"#);
        let document = SceneDocument::<Value>::from_json(bytes.as_bytes()).unwrap();
        assert_eq!(document.nodes[0].data[key], "123");
        let file = SceneFile::<Value>::from_json(source, bytes.as_bytes(), "test/markers").unwrap();
        let exported = file.to_json().unwrap();
        let round_trip = SceneFile::<Value>::from_json(source, &exported, file.key()).unwrap();
        assert_eq!(round_trip.document().nodes[0].data[key], "123");
    }
}
