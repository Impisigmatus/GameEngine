use game_engine::{PrefabDocument, SceneDocument, Vec3, WorldTransform};

const SCENE: &[u8] = br#"{
  "version": 1,
  "nodes": [{"id": "root", "local": {"position": [2, 0, 0]}, "data": null}]
}"#;

const PREFAB: &[u8] = br#"{
  "version": 1,
  "nodes": [{"id": "marker", "local": {"position": [0, 1, 0]}, "data": null}]
}"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scene = SceneDocument::<()>::from_json(SCENE)?;
    let prefab = PrefabDocument::<()>::from_json(PREFAB)?;
    let (mut world, mut instance) = scene.instantiate(|_, _| {})?;
    let root = instance.entity("root").expect("root node");
    let nodes = instance.instantiate_prefab(&mut world, &prefab, Some(root), |_, _| {})?;
    let matrix = world
        .get::<WorldTransform>(nodes["marker"])
        .expect("marker matrix")
        .0;
    assert_eq!(
        matrix.transform_point3(Vec3::ZERO),
        Vec3::new(2.0, 1.0, 0.0)
    );
    println!("The attached prefab inherited its parent's position");
    Ok(())
}
