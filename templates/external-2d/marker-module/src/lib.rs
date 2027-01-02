use std::time::Duration;

use game_engine::{
    AssetId, AssetStore, Entity, SceneDocument, SceneInstance, Schedule, SpriteNode2d, Transform,
    Vec2, World, bind_2d_components,
};
use serde::Deserialize;

type Error = Box<dyn std::error::Error>;

#[derive(Deserialize)]
struct MarkerSpec {
    texture: String,
    speed: f32,
}

struct MarkerMotion(f32);

/// Scene data built and updated by the marker module.
pub struct LoadedScene {
    world: World,
    instance: SceneInstance,
    marker: Entity,
    texture: AssetId,
}

impl LoadedScene {
    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    pub fn texture(&self) -> AssetId {
        self.texture
    }

    pub fn sync_transforms(&mut self) -> Result<(), game_engine::SceneError> {
        self.instance.update_transforms(&mut self.world)
    }
}

/// Loads marker scenes and applies position messages supplied by the host.
pub struct MarkerModule {
    _registered: (),
}

/// Install the marker system once, in the host's chosen schedule order.
pub fn register(schedule: &mut Schedule) -> MarkerModule {
    schedule.add_system(move_markers);
    MarkerModule { _registered: () }
}

impl MarkerModule {
    pub fn load(&self, assets: &mut AssetStore) -> Result<LoadedScene, Error> {
        let document = assets.load("marker.scene")?;
        let bytes = assets.get(document).ok_or("missing marker document")?;
        assets.unload(document);

        let scene = parse_scene(&bytes)?;
        let spec = &scene
            .nodes
            .iter()
            .find(|node| node.id == "marker")
            .ok_or("missing marker node")?
            .data;
        let texture = assets.load(&spec.texture)?;
        let (world, instance) = scene.try_instantiate::<Error>(|components, spec| {
            components.insert(MarkerMotion(spec.speed))?;
            bind_2d_components(
                components,
                assets,
                Some(SpriteNode2d {
                    texture,
                    size: Vec2::splat(0.25),
                    layer: 0,
                }),
                None,
            )?;
            Ok(())
        })?;
        let marker = instance.entity("marker").ok_or("missing marker entity")?;
        Ok(LoadedScene {
            world,
            instance,
            marker,
            texture,
        })
    }

    pub fn apply_position(&self, scene: &mut LoadedScene, position: Vec2) -> Result<(), Error> {
        if !position.is_finite() {
            return Err("non-finite marker position".into());
        }
        scene
            .world
            .get_mut::<Transform>(scene.marker)
            .ok_or("missing marker transform")?
            .position = position.extend(0.0);
        scene.sync_transforms()?;
        Ok(())
    }
}

fn parse_scene(bytes: &[u8]) -> Result<SceneDocument<MarkerSpec>, Error> {
    let scene = SceneDocument::<MarkerSpec>::from_json(bytes)?;
    if scene.nodes.iter().any(|node| !node.data.speed.is_finite()) {
        return Err("non-finite marker speed".into());
    }
    Ok(scene)
}

fn move_markers(world: &mut World, delta: Duration) {
    world.for_each_mut_with::<Transform, MarkerMotion>(|_, transform, speed| {
        let x = f64::from(transform.position.x) + delta.as_secs_f64() * f64::from(speed.0);
        transform.position.x = ((x + 0.6).rem_euclid(1.2) - 0.6) as f32;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_marker_moves_and_invalid_position_leaves_it_in_place() {
        let mut schedule = Schedule::new();
        let module = register(&mut schedule);
        // Cargo runs unit tests from the package directory of the current copy.
        let mut assets = AssetStore::new("../resources".into());
        let mut scene = module.load(&mut assets).unwrap();
        module
            .apply_position(&mut scene, Vec2::new(0.1, 0.2))
            .unwrap();

        schedule.run(scene.world_mut(), Duration::from_secs(1));
        scene.sync_transforms().unwrap();
        assert!(
            module
                .apply_position(&mut scene, Vec2::new(f32::NAN, 0.0))
                .is_err()
        );

        let position = scene
            .world()
            .get::<Transform>(scene.marker)
            .unwrap()
            .position;
        assert!((position.x - 0.4).abs() < 1e-6);
        assert_eq!(position.y, 0.2);
    }

    #[test]
    fn malformed_scene_is_rejected() {
        assert!(parse_scene(br#"{"version":1,"nodes":[{"id":"marker","data":{}}]}"#).is_err());
    }
}
