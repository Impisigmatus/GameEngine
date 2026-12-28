use std::{
    any::{Any, TypeId},
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use crate::{Transform, Vec3};

static NEXT_ENTITY: AtomicU64 = AtomicU64::new(0);

/// An identifier that is unique across worlds and never reused.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Entity(u64);

/// Failure to operate on an entity that is not alive in this world.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("entity {0:?} is not alive in this world")]
pub struct EntityError(pub Entity);

trait Storage {
    fn component_name(&self, entity: Entity) -> Option<&'static str>;
    fn take_entity(&mut self, entity: Entity) -> Option<Box<dyn Any>>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: 'static> Storage for HashMap<Entity, T> {
    fn component_name(&self, entity: Entity) -> Option<&'static str> {
        self.contains_key(&entity).then(std::any::type_name::<T>)
    }

    fn take_entity(&mut self, entity: Entity) -> Option<Box<dyn Any>> {
        self.remove(&entity)
            .map(|component| Box::new(component) as Box<dyn Any>)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// A collection of live entities and their components.
#[derive(Default)]
pub struct World {
    entities: HashSet<Entity>,
    components: HashMap<TypeId, Box<dyn Storage>>,
}

impl World {
    /// Create an empty world.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an entity with no components.
    ///
    /// Panics if the process has exhausted its entity identifiers.
    pub fn spawn(&mut self) -> Entity {
        let id = NEXT_ENTITY
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("entity identifiers exhausted");
        let entity = Entity(id);
        self.entities.insert(entity);
        entity
    }

    /// Remove an entity and all of its components. Returns whether it was alive.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.entities.remove(&entity) {
            return false;
        }
        // Remove every component before running user-defined destructors.
        let removed: Vec<_> = self
            .components
            .values_mut()
            .filter_map(|storage| storage.take_entity(entity))
            .collect();
        drop(removed);
        true
    }

    /// Return whether the entity is alive in this world.
    pub fn contains(&self, entity: Entity) -> bool {
        self.entities.contains(&entity)
    }

    /// Iterate over live entities in unspecified order.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities.iter().copied()
    }

    /// Iterate over the installed component type names for an entity.
    pub fn component_names(&self, entity: Entity) -> impl Iterator<Item = &'static str> + '_ {
        self.components
            .values()
            .filter_map(move |storage| storage.component_name(entity))
    }

    /// Insert a component on a live entity, returning its previous value if present.
    pub fn insert<T: 'static>(
        &mut self,
        entity: Entity,
        component: T,
    ) -> Result<Option<T>, EntityError> {
        if !self.contains(entity) {
            return Err(EntityError(entity));
        }
        let storage = match self.components.entry(TypeId::of::<T>()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(Box::new(HashMap::<Entity, T>::new())),
        };
        let storage = storage
            .as_any_mut()
            .downcast_mut::<HashMap<Entity, T>>()
            .expect("component storage must match its type key");
        Ok(storage.insert(entity, component))
    }

    /// Remove a component and return its value if present.
    pub fn remove<T: 'static>(&mut self, entity: Entity) -> Option<T> {
        self.storage_mut::<T>()?.remove(&entity)
    }

    /// Read a component if present.
    pub fn get<T: 'static>(&self, entity: Entity) -> Option<&T> {
        self.storage::<T>()?.get(&entity)
    }

    /// Mutably borrow a component if present.
    pub fn get_mut<T: 'static>(&mut self, entity: Entity) -> Option<&mut T> {
        self.storage_mut::<T>()?.get_mut(&entity)
    }

    /// Iterate over entities with this component. Iteration order is unspecified.
    pub fn query<T: 'static>(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.storage::<T>()
            .into_iter()
            .flatten()
            .map(|(&entity, component)| (entity, component))
    }

    /// Mutably iterate over entities with this component. Iteration order is unspecified.
    pub fn query_mut<T: 'static>(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        self.storage_mut::<T>()
            .into_iter()
            .flatten()
            .map(|(&entity, component)| (entity, component))
    }

    /// Visit entities with both components. Iteration order is unspecified.
    ///
    /// Panics when both component types are the same.
    pub fn for_each_mut_with<T: 'static, U: 'static>(
        &mut self,
        mut visit: impl FnMut(Entity, &mut T, &U),
    ) {
        let types = [TypeId::of::<T>(), TypeId::of::<U>()];
        assert_ne!(
            types[0], types[1],
            "the query needs distinct component types"
        );
        let [Some(writable), Some(readable)] =
            self.components.get_disjoint_mut([&types[0], &types[1]])
        else {
            return;
        };
        let writable = writable
            .as_any_mut()
            .downcast_mut::<HashMap<Entity, T>>()
            .expect("component storage must match its type key");
        let readable = readable
            .as_any()
            .downcast_ref::<HashMap<Entity, U>>()
            .expect("component storage must match its type key");
        for (&entity, component) in writable {
            if let Some(other) = readable.get(&entity) {
                visit(entity, component, other);
            }
        }
    }

    fn storage<T: 'static>(&self) -> Option<&HashMap<Entity, T>> {
        self.components
            .get(&TypeId::of::<T>())?
            .as_any()
            .downcast_ref()
    }

    fn storage_mut<T: 'static>(&mut self) -> Option<&mut HashMap<Entity, T>> {
        self.components
            .get_mut(&TypeId::of::<T>())?
            .as_any_mut()
            .downcast_mut()
    }
}

type System = Box<dyn FnMut(&mut World, Duration)>;

/// Systems that run sequentially in registration order.
#[derive(Default)]
pub struct Schedule {
    systems: Vec<System>,
}

impl Schedule {
    /// Create an empty schedule.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a system to run after the systems already registered.
    pub fn add_system(&mut self, system: impl FnMut(&mut World, Duration) + 'static) {
        self.systems.push(Box::new(system));
    }

    /// Run one step. Each system observes the preceding systems' changes.
    pub fn run(&mut self, world: &mut World, delta: Duration) {
        for system in &mut self.systems {
            system(world, delta);
        }
    }
}

/// Linear velocity in world units per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Velocity(pub Vec3);

/// Move entities that have both a transform and velocity.
pub fn movement_system(world: &mut World, delta: Duration) {
    let seconds = delta.as_secs_f32();
    world.for_each_mut_with(|_, transform: &mut Transform, velocity: &Velocity| {
        transform.position += velocity.0 * seconds;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn despawn_removes_components_and_ids_are_not_reused_or_shared() {
        let mut world = World::new();
        let entity = world.spawn();
        let foreign = World::new().spawn();
        assert_ne!(entity, foreign);
        assert!(world.contains(entity));
        assert_eq!(world.insert(foreign, true), Err(EntityError(foreign)));
        world.insert(entity, true).unwrap();
        world.insert(entity, 5u32).unwrap();
        assert!(world.despawn(entity));
        assert!(!world.despawn(entity));
        assert!(!world.contains(entity));
        assert!(world.get::<u32>(entity).is_none());
        assert_eq!(world.query::<bool>().count(), 0);
        assert_ne!(entity, world.spawn());
        assert_eq!(world.insert(entity, true), Err(EntityError(entity)));
    }

    #[test]
    fn panicking_component_destructor_leaves_no_components_on_the_dead_entity() {
        use std::{cell::Cell, rc::Rc};

        struct PanicOnDrop<const N: usize>(Rc<Cell<bool>>);

        impl<const N: usize> Drop for PanicOnDrop<N> {
            fn drop(&mut self) {
                assert!(self.0.replace(true), "first component destructor panicked");
            }
        }

        let mut world = World::new();
        let entity = world.spawn();
        let dropped = Rc::new(Cell::new(false));
        world
            .insert(entity, PanicOnDrop::<0>(dropped.clone()))
            .unwrap();
        world.insert(entity, PanicOnDrop::<1>(dropped)).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            world.despawn(entity);
        }));
        assert!(result.is_err());
        assert!(!world.contains(entity));
        assert_eq!(world.query::<PanicOnDrop<0>>().count(), 0);
        assert_eq!(world.query::<PanicOnDrop<1>>().count(), 0);
    }

    #[test]
    fn components_can_be_replaced_mutated_and_removed() {
        let mut world = World::new();
        let entity = world.spawn();
        assert_eq!(world.insert(entity, 5u32), Ok(None));
        assert_eq!(world.insert(entity, 8u32), Ok(Some(5)));
        *world.get_mut::<u32>(entity).unwrap() += 1;
        assert_eq!(world.remove::<u32>(entity), Some(9));
        assert_eq!(world.remove::<u32>(entity), None);
    }

    #[test]
    fn queries_visit_only_matching_components() {
        let mut world = World::new();
        let matched = world.spawn();
        let unmatched = world.spawn();
        assert_eq!(world.query::<bool>().count(), 0);
        world.insert(matched, 5u32).unwrap();
        world.insert(matched, 3i32).unwrap();
        world.insert(unmatched, 9u32).unwrap();
        for (_, value) in world.query_mut::<u32>() {
            *value += 1;
        }
        world.for_each_mut_with(|entity, value: &mut u32, other: &i32| {
            assert_eq!(entity, matched);
            *value += other.unsigned_abs();
        });
        assert_eq!(world.get::<u32>(matched), Some(&9));
        assert_eq!(world.get::<u32>(unmatched), Some(&10));
    }

    #[test]
    #[should_panic(expected = "the query needs distinct component types")]
    fn paired_query_rejects_the_same_type() {
        World::new().for_each_mut_with(|_, _: &mut u32, _: &u32| {});
    }

    #[test]
    fn fixed_steps_run_systems_in_order_and_move_entities_with_velocity() {
        let mut world = World::new();
        let moving = world.spawn();
        let stationary = world.spawn();
        let no_transform = world.spawn();
        world.insert(moving, Transform::default()).unwrap();
        world.insert(stationary, Transform::default()).unwrap();
        world.insert(no_transform, Velocity(Vec3::Y)).unwrap();
        let mut schedule = Schedule::new();
        let mut speed = 0.0;
        schedule.add_system(move |world, _| {
            speed += 2.0;
            world.insert(moving, Velocity(Vec3::X * speed)).unwrap();
        });
        schedule.add_system(movement_system);

        schedule.run(&mut world, Duration::from_millis(250));
        assert_eq!(
            world.get::<Transform>(moving).unwrap().position,
            Vec3::X * 0.5
        );
        schedule.run(&mut world, Duration::from_millis(250));
        assert_eq!(
            world.get::<Transform>(moving).unwrap().position,
            Vec3::X * 1.5
        );
        assert_eq!(
            world.get::<Transform>(stationary).unwrap().position,
            Vec3::ZERO
        );
        assert!(world.get::<Transform>(no_transform).is_none());
    }
}
