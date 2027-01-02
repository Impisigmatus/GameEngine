use thiserror::Error;

use crate::{
    AssetId, AssetStore, Collider2d, RigidBody2d, SceneError, SceneNodeComponents, Sprite, Vec2,
};

/// A sprite using an asset previously loaded from the scene's asset store.
#[derive(Clone, Copy, Debug)]
pub struct SpriteNode2d {
    pub texture: AssetId,
    pub size: Vec2,
    pub layer: i32,
}

/// A 2D body and its validated axis-aligned collider.
#[derive(Clone, Copy, Debug)]
pub struct BodyNode2d {
    pub body: RigidBody2d,
    pub collider: Collider2d,
}

#[derive(Debug, Error)]
pub enum SceneBindingError {
    #[error("scene texture is unavailable: {0:?}")]
    MissingTexture(AssetId),
    #[error("scene sprite size must be finite and positive")]
    InvalidSize,
    #[error(transparent)]
    Scene(#[from] SceneError),
}

/// Bind standard 2D components after validating their asset references.
///
/// Texture registration with the renderer remains the caller's responsibility.
pub fn bind_2d_components(
    components: &mut SceneNodeComponents<'_>,
    assets: &AssetStore,
    sprite: Option<SpriteNode2d>,
    body: Option<BodyNode2d>,
) -> Result<(), SceneBindingError> {
    if let Some(sprite) = sprite {
        if assets.get(sprite.texture).is_none() {
            return Err(SceneBindingError::MissingTexture(sprite.texture));
        }
        if !sprite.size.is_finite() || sprite.size.min_element() <= 0.0 {
            return Err(SceneBindingError::InvalidSize);
        }
        components.insert(Sprite {
            texture: sprite.texture,
            size: sprite.size,
            layer: sprite.layer,
        })?;
    }
    if let Some(body) = body {
        components.insert(body.body)?;
        components.insert(body.collider)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Quat, SceneDocument, SceneNode, SceneSlot, Transform, Vec3, WorldTransform};

    use super::*;

    #[test]
    fn failed_binding_keeps_the_active_scene_and_parent_transform() {
        let mut store = AssetStore::new(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")));
        let texture = store
            .load("integration/game/resources/textures/diamond.png")
            .unwrap();
        let sprite = SpriteNode2d {
            texture,
            size: Vec2::ONE,
            layer: 0,
        };
        let document = SceneDocument {
            version: 1,
            nodes: vec![
                SceneNode {
                    id: "parent".into(),
                    parent: None,
                    local: Transform {
                        position: Vec3::X,
                        ..Transform::default()
                    },
                    data: None,
                },
                SceneNode {
                    id: "child".into(),
                    parent: Some("parent".into()),
                    local: Transform {
                        position: Vec3::Y,
                        rotation: Quat::IDENTITY,
                        ..Transform::default()
                    },
                    data: Some(sprite),
                },
            ],
        };
        let mut scenes = SceneSlot::default();
        let load = |store: &AssetStore| {
            document.try_instantiate(|components, sprite| {
                bind_2d_components(components, store, *sprite, None)
            })
        };
        scenes.try_switch(1, |_| load(&store)).unwrap();
        store.unload(texture);
        assert!(matches!(
            scenes.try_switch(2, |_| load(&store)),
            Err(SceneBindingError::MissingTexture(_))
        ));
        let (key, (world, scene)) = scenes.active().unwrap();
        let child = scene.entity("child").unwrap();
        assert_eq!(*key, 1);
        assert_eq!(scene.parent(child), scene.entity("parent"));
        assert_eq!(
            world
                .get::<WorldTransform>(child)
                .unwrap()
                .0
                .transform_point3(Vec3::ZERO),
            Vec3::X + Vec3::Y
        );
        assert!(world.get::<Sprite>(child).is_some());
    }
}
