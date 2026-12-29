use game_engine::{
    AssetId, AssetStore, BodyNode2d, Collider2d, Entity, PrefabDocument, RigidBody2d,
    SceneDocument, SceneInstance, SceneNodeComponents, SpriteNode2d, Transform, Vec2, World,
    bind_2d_components,
};
use serde::Deserialize;

pub(crate) const LEVELS: [(&str, &str); 2] = [
    ("scenes/level-one.json", "LEVEL ONE"),
    ("scenes/level-two.json", "LEVEL TWO"),
];

#[derive(Deserialize)]
struct NodeData {
    size: Option<[f32; 2]>,
    #[serde(default)]
    layer: i32,
    body: Option<Body>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Body {
    Static,
    Dynamic,
}

pub(crate) struct LocalScene {
    pub(crate) world: World,
    pub(crate) instance: SceneInstance,
    pub(crate) player: Entity,
    pub(crate) spawn: Transform,
}

impl LocalScene {
    pub(crate) fn load(
        store: &mut AssetStore,
        texture: AssetId,
        level: usize,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let scene = SceneDocument::<NodeData>::from_json(&read(store, LEVELS[level].0)?)?;
        let prefab = PrefabDocument::<NodeData>::from_json(&read(store, "prefabs/beacon.json")?)?;
        let player = scene
            .nodes
            .iter()
            .find(|node| node.id == "player" && node.data.body == Some(Body::Dynamic))
            .ok_or("level needs a dynamic player")?;
        let spawn = player.local;

        for node in &scene.nodes {
            node.data.validate()?;
            if node.parent.is_some() && node.data.body.is_some() {
                return Err("physics bodies must be scene roots".into());
            }
        }
        for node in &prefab.nodes {
            node.data.validate()?;
            if node.data.body.is_some() {
                return Err("the beacon prefab cannot contain physics bodies".into());
            }
        }

        let bind = |components: &mut SceneNodeComponents<'_>, data: &NodeData| {
            let size = data.size.map(Vec2::from_array);
            let sprite = size.map(|size| SpriteNode2d {
                texture,
                size,
                layer: data.layer,
            });
            let body = data.body.zip(size).map(|(body, size)| BodyNode2d {
                body: match body {
                    Body::Static => RigidBody2d::static_body(),
                    Body::Dynamic => RigidBody2d::dynamic(),
                },
                collider: Collider2d::new(size * 0.5).expect("validated collider size"),
            });
            bind_2d_components(components, store, sprite, body)
        };

        let (mut world, mut instance) = scene.try_instantiate(bind)?;
        for anchor in ["beacon-left", "beacon-right"] {
            let parent = instance.entity(anchor).ok_or("missing beacon anchor")?;
            instance.instantiate_prefab(
                &mut world,
                &prefab,
                Some(parent),
                |components, data| {
                    bind(components, data)
                        .expect("scene checked the shared texture and prefab sizes");
                },
            )?;
        }
        let player = instance.entity("player").expect("validated player");
        Ok(Self {
            world,
            instance,
            player,
            spawn,
        })
    }
}

impl NodeData {
    fn validate(&self) -> Result<(), &'static str> {
        if let Some(size) = self.size.map(Vec2::from_array) {
            if !size.is_finite() || size.min_element() <= 0.0 {
                return Err("invalid sprite size");
            }
            if self.body.is_some() && Collider2d::new(size * 0.5).is_none() {
                return Err("invalid collider size");
            }
        } else if self.body.is_some() {
            return Err("physics body needs a size");
        }
        Ok(())
    }
}

fn read(
    store: &mut AssetStore,
    path: &str,
) -> Result<std::sync::Arc<[u8]>, Box<dyn std::error::Error>> {
    let asset = store.load(path)?;
    let bytes = store.get(asset).ok_or("scene asset disappeared")?;
    store.unload(asset);
    Ok(bytes)
}
