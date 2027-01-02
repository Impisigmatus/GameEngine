use game_engine::{PrefabDocument, SceneDocument, SceneNode};
use serde_json::Value;

fn assert_same_nodes(before: &[SceneNode<Value>], after: &[SceneNode<Value>]) {
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(after) {
        assert_eq!(before.id, after.id);
        assert_eq!(before.parent, after.parent);
        assert_eq!(before.local, after.local);
        assert_eq!(before.data, after.data);
    }
}

#[test]
fn shipped_v1_scenes_and_prefab_round_trip() {
    for input in [
        include_bytes!("../resources/scenes/level-one.json").as_slice(),
        include_bytes!("../resources/scenes/level-two.json").as_slice(),
    ] {
        let before = SceneDocument::<Value>::from_json(input).unwrap();
        let after = SceneDocument::<Value>::from_json(&before.to_json().unwrap()).unwrap();
        assert_eq!(before.version, after.version);
        assert_same_nodes(&before.nodes, &after.nodes);
    }
    let input = include_bytes!("../resources/prefabs/beacon.json");
    let before = PrefabDocument::<Value>::from_json(input).unwrap();
    let after = PrefabDocument::<Value>::from_json(&before.to_json().unwrap()).unwrap();
    assert_eq!(before.version, after.version);
    assert_same_nodes(&before.nodes, &after.nodes);
}
