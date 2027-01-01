//! Versioned scene documents and their runtime hierarchy.
use std::{
    any::TypeId,
    collections::{HashMap, VecDeque},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;

use crate::{Entity, Mat4, Transform, World};

mod json;
mod nested;
mod reload;
pub use json::{DocumentError, PrefabFile, SceneFile};
pub use nested::{ResolvedScene, SceneSource};
pub use reload::{
    SceneReload, SceneReloadError, SceneReloadEvent, SceneReloadFile, SceneReloadTiming,
};

/// Composed transform of a scene entity, including its ancestors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldTransform(pub Mat4);

#[derive(Clone, Copy)]
pub(crate) struct SceneParent(pub(crate) Entity);

/// One node in a scene or prefab. IDs are local to the document.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SceneNode<T> {
    pub id: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub local: Transform,
    pub data: T,
}

/// A versioned scene with game-defined component data.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SceneDocument<T> {
    pub version: u32,
    pub nodes: Vec<SceneNode<T>>,
}

/// A reusable hierarchy with IDs scoped to each instance.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PrefabDocument<T> {
    pub version: u32,
    pub nodes: Vec<SceneNode<T>>,
}

#[derive(Debug, Error)]
pub enum SceneError {
    #[error("invalid scene JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported scene version {0}")]
    Version(u32),
    #[error("empty or duplicate scene node ID: {0:?}")]
    NodeId(String),
    #[error("node {node:?} has unknown parent {parent:?}")]
    MissingParent { node: String, parent: String },
    #[error("scene hierarchy contains a cycle")]
    Cycle,
    #[error("node {0:?} has an invalid transform")]
    Transform(String),
    #[error("prefab attachment must be a live node in this scene")]
    Attachment,
    #[error("scene transforms belong to the hierarchy")]
    ReservedComponent,
}

/// Component writer scoped to the node currently being instantiated.
pub struct SceneNodeComponents<'a> {
    world: &'a mut World,
    entity: Entity,
}

impl SceneNodeComponents<'_> {
    /// Insert a game component. Transforms are owned by the scene.
    pub fn insert<T: 'static>(&mut self, value: T) -> Result<Option<T>, SceneError> {
        let kind = TypeId::of::<T>();
        if kind == TypeId::of::<Transform>()
            || kind == TypeId::of::<WorldTransform>()
            || kind == TypeId::of::<SceneParent>()
        {
            return Err(SceneError::ReservedComponent);
        }
        Ok(self
            .world
            .insert(self.entity, value)
            .expect("live scene node"))
    }
}

impl<T> SceneDocument<T> {
    pub fn from_json(bytes: &[u8]) -> Result<Self, SceneError>
    where
        T: DeserializeOwned,
    {
        let document: Self = serde_json::from_slice(bytes)?;
        validate(document.version, &document.nodes)?;
        Ok(document)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, SceneError>
    where
        T: Serialize,
    {
        validate(self.version, &self.nodes)?;
        Ok(serde_json::to_vec_pretty(self)?)
    }
}

impl<T> SceneDocument<T> {
    /// Build a separate world so the caller can replace an active scene on success.
    /// The callback can only add game components to the new node.
    pub fn instantiate(
        &self,
        populate: impl FnMut(&mut SceneNodeComponents<'_>, &T),
    ) -> Result<(World, SceneInstance), SceneError> {
        let mut populate = populate;
        self.try_instantiate(|components, data| {
            populate(components, data);
            Ok(())
        })
    }

    /// Build a separate scene and discard it if component binding fails.
    pub fn try_instantiate<E: From<SceneError>>(
        &self,
        populate: impl FnMut(&mut SceneNodeComponents<'_>, &T) -> Result<(), E>,
    ) -> Result<(World, SceneInstance), E> {
        let mut world = World::new();
        let mut scene = SceneInstance::default();
        scene.nodes = scene.append(&mut world, self.version, &self.nodes, None, populate)?;
        scene.update_transforms(&mut world)?;
        Ok((world, scene))
    }
}

impl<T> PrefabDocument<T> {
    pub fn from_json(bytes: &[u8]) -> Result<Self, SceneError>
    where
        T: DeserializeOwned,
    {
        let document: Self = serde_json::from_slice(bytes)?;
        validate(document.version, &document.nodes)?;
        Ok(document)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, SceneError>
    where
        T: Serialize,
    {
        validate(self.version, &self.nodes)?;
        Ok(serde_json::to_vec_pretty(self)?)
    }
}

/// An active scene key and the state prepared for that key.
pub struct SceneSlot<K, T> {
    active: Option<(K, T)>,
}

impl<K, T> Default for SceneSlot<K, T> {
    fn default() -> Self {
        Self { active: None }
    }
}

impl<K, T> SceneSlot<K, T> {
    pub fn active(&self) -> Option<(&K, &T)> {
        self.active.as_ref().map(|(key, content)| (key, content))
    }

    pub fn active_mut(&mut self) -> Option<(&K, &mut T)> {
        self.active.as_mut().map(|(key, content)| (&*key, content))
    }

    /// Replace the active scene only after the new scene has loaded successfully.
    pub fn try_switch<E>(
        &mut self,
        key: K,
        load: impl FnOnce(&K) -> Result<T, E>,
    ) -> Result<&mut T, E> {
        let content = load(&key)?;
        Ok(&mut self.active.insert((key, content)).1)
    }
}

/// Runtime lookup and parent relationships for a scene and its prefab instances.
#[derive(Default)]
pub struct SceneInstance {
    nodes: HashMap<String, Entity>,
    prefab_nodes: HashMap<std::sync::Arc<[String]>, HashMap<String, Entity>>,
    hierarchy: Vec<(Entity, Option<Entity>)>,
}

impl SceneInstance {
    pub fn entity(&self, id: &str) -> Option<Entity> {
        self.nodes.get(id).copied()
    }

    /// Find a node in a resolved prefab by its instance path and local ID.
    pub fn prefab_entity(&self, instances: &[&str], node: &str) -> Option<Entity> {
        let path: Vec<_> = instances.iter().map(|id| (*id).to_owned()).collect();
        self.prefab_nodes.get(path.as_slice())?.get(node).copied()
    }

    pub fn parent(&self, entity: Entity) -> Option<Entity> {
        self.hierarchy.iter().find(|node| node.0 == entity)?.1
    }

    pub fn children(&self, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
        self.hierarchy
            .iter()
            .filter_map(move |&(child, parent)| (parent == Some(entity)).then_some(child))
    }

    /// Forget entities removed from the world and detach surviving children
    /// of removed parents. Surviving nodes keep their local transforms.
    /// Call [Self::update_transforms] to publish the detached world matrices.
    pub fn prune_despawned(&mut self, world: &World) {
        self.nodes.retain(|_, entity| world.contains(*entity));
        self.prefab_nodes.retain(|_, nodes| {
            nodes.retain(|_, entity| world.contains(*entity));
            !nodes.is_empty()
        });
        self.hierarchy.retain(|(entity, _)| world.contains(*entity));
        for (_, parent) in &mut self.hierarchy {
            if parent.is_some_and(|entity| !world.contains(entity)) {
                *parent = None;
            }
        }
    }

    /// Spawn a fresh instance and return its independent document ID mapping.
    /// The callback can only add game components to the new node.
    pub fn instantiate_prefab<T>(
        &mut self,
        world: &mut World,
        prefab: &PrefabDocument<T>,
        parent: Option<Entity>,
        populate: impl FnMut(&mut SceneNodeComponents<'_>, &T),
    ) -> Result<HashMap<String, Entity>, SceneError> {
        if let Some(parent) = parent
            && (!world.contains(parent) || !self.hierarchy.iter().any(|node| node.0 == parent))
        {
            return Err(SceneError::Attachment);
        }

        let mut populate = populate;
        let nodes = self.append(
            world,
            prefab.version,
            &prefab.nodes,
            parent,
            |components, data| {
                populate(components, data);
                Ok::<_, SceneError>(())
            },
        )?;
        self.update_transforms(world)?;
        Ok(nodes)
    }

    /// Recompose world matrices after editing local transforms.
    /// A missing parent matrix detaches its descendants for this update.
    /// On invalid composition, leave the last published matrices in place.
    pub fn update_transforms(&self, world: &mut World) -> Result<(), SceneError> {
        let matrices = self.composed_matrices(world)?;
        for &(entity, parent) in &self.hierarchy {
            if let Some(&matrix) = matrices.get(&entity) {
                world
                    .insert(entity, WorldTransform(matrix))
                    .expect("live scene node");
                if let Some(parent) = parent.filter(|parent| matrices.contains_key(parent)) {
                    world
                        .insert(entity, SceneParent(parent))
                        .expect("live scene node");
                } else {
                    world.remove::<SceneParent>(entity);
                }
            } else {
                world.remove::<WorldTransform>(entity);
                world.remove::<SceneParent>(entity);
            }
        }
        Ok(())
    }

    fn composed_matrices(&self, world: &World) -> Result<HashMap<Entity, Mat4>, SceneError> {
        let mut matrices = HashMap::new();
        for &(entity, parent) in &self.hierarchy {
            let Some(local) = world.get::<Transform>(entity).map(Transform::matrix) else {
                continue;
            };
            let matrix = parent
                .and_then(|parent| matrices.get(&parent).copied())
                .map_or(local, |parent: Mat4| parent * local);
            if !matrix.is_finite() {
                return Err(SceneError::Transform(format!("{entity:?}")));
            }
            matrices.insert(entity, matrix);
        }
        Ok(matrices)
    }

    fn append<T, E: From<SceneError>>(
        &mut self,
        world: &mut World,
        version: u32,
        nodes: &[SceneNode<T>],
        parent: Option<Entity>,
        populate: impl FnMut(&mut SceneNodeComponents<'_>, &T) -> Result<(), E>,
    ) -> Result<HashMap<String, Entity>, E> {
        let order = validate(version, nodes)?;
        if let Some(parent) = parent {
            let parent_matrix = self
                .composed_matrices(world)?
                .get(&parent)
                .copied()
                .ok_or(SceneError::Attachment)?;
            validate_composition(nodes, &order, parent_matrix)?;
        } else {
            self.composed_matrices(world)?;
        }
        let mut populate = populate;
        let mut mapping = HashMap::new();
        for index in order {
            let node = &nodes[index];
            let entity = world.spawn();
            world.insert(entity, node.local).expect("new scene node");
            populate(&mut SceneNodeComponents { world, entity }, &node.data)?;
            let parent = node.parent.as_ref().map(|id| mapping[id]).or(parent);
            mapping.insert(node.id.clone(), entity);
            self.hierarchy.push((entity, parent));
        }
        Ok(mapping)
    }
}

fn validate<T>(version: u32, nodes: &[SceneNode<T>]) -> Result<Vec<usize>, SceneError> {
    validate_indexed(version, nodes).map_err(|(_, error)| error)
}

fn validate_indexed<T>(
    version: u32,
    nodes: &[SceneNode<T>],
) -> Result<Vec<usize>, (Option<usize>, SceneError)> {
    if version != 1 {
        return Err((None, SceneError::Version(version)));
    }
    let mut ids = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.id.trim().is_empty() || ids.insert(node.id.as_str(), index).is_some() {
            return Err((Some(index), SceneError::NodeId(node.id.clone())));
        }
        let transform = node.local;
        if !transform.position.is_finite()
            || !transform.scale.is_finite()
            || !transform.rotation.is_finite()
            || !transform.rotation.is_normalized()
            || !transform.matrix().is_finite()
        {
            return Err((Some(index), SceneError::Transform(node.id.clone())));
        }
    }

    let mut children = vec![Vec::new(); nodes.len()];
    let mut ready = VecDeque::new();
    for (index, node) in nodes.iter().enumerate() {
        match node.parent.as_deref() {
            None => ready.push_back(index),
            Some(parent) => {
                let parent = *ids.get(parent).ok_or_else(|| {
                    (
                        Some(index),
                        SceneError::MissingParent {
                            node: node.id.clone(),
                            parent: parent.to_owned(),
                        },
                    )
                })?;
                children[parent].push(index);
            }
        }
    }
    let mut order = Vec::with_capacity(nodes.len());
    while let Some(index) = ready.pop_front() {
        order.push(index);
        ready.extend(children[index].iter().copied());
    }
    if order.len() != nodes.len() {
        return Err((None, SceneError::Cycle));
    }
    validate_composition_indexed(nodes, &order, Mat4::IDENTITY)
        .map_err(|(index, error)| (Some(index), error))?;
    Ok(order)
}

fn validate_composition<T>(
    nodes: &[SceneNode<T>],
    order: &[usize],
    root: Mat4,
) -> Result<(), SceneError> {
    validate_composition_indexed(nodes, order, root).map_err(|(_, error)| error)
}

fn validate_composition_indexed<T>(
    nodes: &[SceneNode<T>],
    order: &[usize],
    root: Mat4,
) -> Result<(), (usize, SceneError)> {
    let mut matrices = HashMap::new();
    for &index in order {
        let node = &nodes[index];
        let parent = node.parent.as_deref().map_or(root, |id| matrices[id]);
        let matrix = parent * node.local.matrix();
        if !matrix.is_finite() {
            return Err((index, SceneError::Transform(node.id.clone())));
        }
        matrices.insert(node.id.as_str(), matrix);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Quat, Vec3};

    #[test]
    fn scene_round_trip_preserves_data_and_composes_parent_before_child() {
        let scene = SceneDocument {
            version: 1,
            nodes: vec![
                SceneNode {
                    id: "child".into(),
                    parent: Some("root".into()),
                    local: Transform {
                        position: Vec3::X,
                        rotation: Quat::from_rotation_z(0.7),
                        ..Transform::default()
                    },
                    data: 2u8,
                },
                SceneNode {
                    id: "root".into(),
                    parent: None,
                    local: Transform {
                        position: Vec3::Y,
                        scale: Vec3::new(2.0, 3.0, 1.0),
                        ..Transform::default()
                    },
                    data: 1u8,
                },
            ],
        };
        let expected = scene.nodes[1].local.matrix() * scene.nodes[0].local.matrix();
        let parsed = SceneDocument::<u8>::from_json(&scene.to_json().unwrap()).unwrap();
        let (world, instance) = parsed
            .instantiate(|components, &data| {
                components.insert(data).unwrap();
            })
            .unwrap();
        let child = instance.entity("child").unwrap();
        let root = instance.entity("root").unwrap();
        assert_eq!(instance.parent(child), Some(root));
        assert_eq!(instance.children(root).collect::<Vec<_>>(), vec![child]);
        assert_eq!(world.get::<u8>(child), Some(&2));
        assert_eq!(
            world.get::<WorldTransform>(child),
            Some(&WorldTransform(expected))
        );
    }

    #[test]
    fn pruning_despawned_nodes_preserves_live_children() {
        let document = SceneDocument::<u8>::from_json(
            br#"{"version":1,"nodes":[
                {"id":"root","local":{"position":[4,0,0]},"data":0},
                {"id":"child","parent":"root","local":{"position":[1,0,0]},"data":0}
            ]}"#,
        )
        .unwrap();
        let prefab =
            PrefabDocument::<u8>::from_json(br#"{"version":1,"nodes":[{"id":"prop","data":0}]}"#)
                .unwrap();
        let (mut world, mut scene) = document.instantiate(|_, _| {}).unwrap();
        let root = scene.entity("root").unwrap();
        let child = scene.entity("child").unwrap();
        for _ in 0..8 {
            let prop = scene
                .instantiate_prefab(&mut world, &prefab, Some(child), |_, _| {})
                .unwrap()["prop"];
            assert!(world.despawn(prop));
            scene.prune_despawned(&world);
            assert_eq!(scene.hierarchy.len(), 2);
            assert_eq!(scene.children(child).count(), 0);
        }

        assert!(world.despawn(root));
        scene.prune_despawned(&world);
        scene.update_transforms(&mut world).unwrap();
        assert_eq!(scene.entity("root"), None);
        assert_eq!(scene.parent(child), None);
        assert_eq!(scene.children(root).count(), 0);
        assert_eq!(scene.entity("child"), Some(child));
        assert_eq!(
            world.get::<WorldTransform>(child),
            Some(&WorldTransform(Mat4::from_translation(Vec3::X)))
        );
    }

    #[test]
    fn malformed_documents_are_rejected() {
        for input in [
            r#"{"version":2,"nodes":[]}"#,
            r#"{"version":1,"nodes":[{"id":"a","data":0},{"id":"a","data":1}]}"#,
            r#"{"version":1,"nodes":[{"id":"a","parent":"absent","data":0}]}"#,
            r#"{"version":1,"nodes":[{"id":"a","parent":"a","data":0}]}"#,
            r#"{"version":1,"nodes":[{"id":"a","parent":"b","data":0},{"id":"b","parent":"a","data":0}]}"#,
            r#"{"version":1,"nodes":[{"id":"a","local":{"rotation":[0,0,0,0]},"data":0}]}"#,
        ] {
            assert!(SceneDocument::<u8>::from_json(input.as_bytes()).is_err());
        }
    }

    #[test]
    fn composed_overflow_is_rejected_before_publication() {
        let overflow = br#"{"version":1,"nodes":[
            {"id":"a","local":{"scale":[1e20,1,1]},"data":0},
            {"id":"b","parent":"a","local":{"scale":[1e20,1,1]},"data":0}]}"#;
        assert!(
            matches!(SceneDocument::<u8>::from_json(overflow), Err(SceneError::Transform(id)) if id == "b")
        );

        let scene = SceneDocument::<u8>::from_json(
            br#"{"version":1,"nodes":[
            {"id":"a","local":{"scale":[1e20,1,1]},"data":0},
            {"id":"b","parent":"a","data":0}]}"#,
        )
        .unwrap();
        let prefab = PrefabDocument::<u8>::from_json(
            br#"{"version":1,"nodes":[
            {"id":"root","local":{"scale":[1e20,1,1]},"data":0}]}"#,
        )
        .unwrap();
        let (mut world, scene) = scene.instantiate(|_, _| {}).unwrap();
        let anchor = scene.entity("a").unwrap();
        let child = scene.entity("b").unwrap();
        let before = *world.get::<WorldTransform>(child).unwrap();
        let mut scene = scene;
        assert!(
            scene
                .instantiate_prefab(&mut world, &prefab, Some(anchor), |_, _| panic!(
                    "overflowing prefab must not populate"
                ))
                .is_err()
        );
        assert_eq!(world.query::<Transform>().count(), 2);

        world.get_mut::<Transform>(child).unwrap().scale.x = 1e20;
        assert!(scene.update_transforms(&mut world).is_err());
        assert_eq!(world.get::<WorldTransform>(child), Some(&before));
    }

    #[test]
    fn prefab_instances_remap_nodes_and_validate_before_mutation() {
        let scene =
            SceneDocument::<u8>::from_json(br#"{"version":1,"nodes":[{"id":"anchor","data":0}]}"#)
                .unwrap();
        let prefab = PrefabDocument::<u8>::from_json(br#"{"version":1,"nodes":[{"id":"root","data":1},{"id":"child","parent":"root","data":2}]}"#).unwrap();
        let (mut world, mut scene) = scene.instantiate(|_, _| {}).unwrap();
        let anchor = scene.entity("anchor").unwrap();
        let first = scene
            .instantiate_prefab(&mut world, &prefab, Some(anchor), |components, _| {
                assert!(matches!(
                    components.insert(Transform::default()),
                    Err(SceneError::ReservedComponent)
                ));
                assert!(matches!(
                    components.insert(WorldTransform(Mat4::IDENTITY)),
                    Err(SceneError::ReservedComponent)
                ));
            })
            .unwrap();
        let second = scene
            .instantiate_prefab(&mut world, &prefab, Some(anchor), |_, _| {})
            .unwrap();
        assert_ne!(first["root"], second["root"]);
        assert_eq!(scene.parent(first["child"]), Some(first["root"]));
        assert_eq!(scene.parent(second["child"]), Some(second["root"]));
        assert_eq!(scene.children(anchor).count(), 2);

        let invalid = PrefabDocument {
            version: 2,
            nodes: prefab.nodes,
        };
        let before = world.query::<Transform>().count();
        assert!(
            scene
                .instantiate_prefab(&mut world, &invalid, Some(anchor), |_, _| panic!(
                    "invalid prefab must not populate"
                ))
                .is_err()
        );
        assert_eq!(world.query::<Transform>().count(), before);
        assert_eq!(scene.children(anchor).count(), 2);
    }
}
