use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};

use serde::de::DeserializeOwned;
use thiserror::Error;

use super::{
    DocumentError, ResolvedScene, SceneInstance, SceneNodeComponents, SceneParent, SceneSlot,
    SceneSource, WorldTransform,
};
use crate::{Entity, World};

/// A JSON source and its stable key in the scene catalog.
pub struct SceneReloadFile {
    pub key: String,
    pub path: PathBuf,
}

#[derive(Debug, Error)]
pub enum SceneReloadError<E> {
    #[error(transparent)]
    Source(#[from] DocumentError),
    #[error("{path}: component binding failed at {instances:?}/{node}: {error}")]
    Binding {
        path: Arc<Path>,
        instances: Arc<[String]>,
        node: String,
        error: E,
    },
}

/// Costs from the worker and the frame that published the new world.
#[derive(Debug, Clone, Copy)]
pub struct SceneReloadTiming {
    pub read: Duration,
    pub prepare: Duration,
    pub max_frame_work: Duration,
    pub publish: Duration,
}

#[derive(Debug)]
pub enum SceneReloadEvent<E> {
    Unchanged,
    Building,
    Applied(SceneReloadTiming),
    Rejected(SceneReloadError<E>),
}

type Prepared<T> = Result<(ResolvedScene<T>, SceneReloadTiming), DocumentError>;

struct Latest<T> {
    revision: u64,
    result: Option<Prepared<T>>,
}

struct Build<T> {
    source: ResolvedScene<T>,
    timing: SceneReloadTiming,
    world: World,
    scene: SceneInstance,
    entities: Vec<Option<Entity>>,
    next: usize,
}

/// Polls a fixed JSON catalog on a worker and builds a replacement ECS world
/// in bounded slices on the calling thread. Owns the active scene slot.
pub struct SceneReload<T> {
    latest: Arc<Mutex<Latest<T>>>,
    stop: Arc<AtomicBool>,
    worker: Thread,
    revision: u64,
    pending: Option<Build<T>>,
    active: SceneSlot<u64, (World, SceneInstance)>,
}

impl<T> Drop for SceneReload<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.worker.unpark();
    }
}

impl<T: DeserializeOwned + Send + 'static> SceneReload<T> {
    /// Start watching the scene and every listed prefab. Polling compares
    /// contents, so replacing a file with one of the same size is detected.
    pub fn new(
        scene: SceneReloadFile,
        prefabs: Vec<SceneReloadFile>,
        interval: Duration,
    ) -> io::Result<Self> {
        let latest = Arc::new(Mutex::new(Latest {
            revision: 0,
            result: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let files = std::iter::once(scene).chain(prefabs).collect::<Vec<_>>();
        let output = latest.clone();
        let stopped = stop.clone();
        let worker = thread::Builder::new()
            .name("scene-reload".into())
            .spawn(move || {
                let mut previous = None;
                while !stopped.load(Ordering::Relaxed) {
                    let started = Instant::now();
                    let snapshot: Vec<_> = files
                        .iter()
                        .map(|file| std::fs::read(&file.path).map_err(|error| error.to_string()))
                        .collect();
                    let read = started.elapsed();
                    if previous.as_ref() != Some(&snapshot) {
                        let discarded = {
                            let mut output = output.lock().unwrap();
                            output.revision += 1;
                            output.result.take()
                        };
                        drop(discarded);
                        let started = Instant::now();
                        let result = prepare(&files, &snapshot).map(|scene| {
                            (
                                scene,
                                SceneReloadTiming {
                                    read,
                                    prepare: started.elapsed(),
                                    max_frame_work: Duration::ZERO,
                                    publish: Duration::ZERO,
                                },
                            )
                        });
                        output.lock().unwrap().result = Some(result);
                        previous = Some(snapshot);
                    }
                    thread::park_timeout(interval.max(Duration::from_millis(1)));
                }
            })?;
        Ok(Self {
            latest,
            stop,
            worker: worker.thread().clone(),
            revision: 0,
            pending: None,
            active: SceneSlot::default(),
        })
    }

    pub fn active(&self) -> Option<&(World, SceneInstance)> {
        self.active.active().map(|(_, scene)| scene)
    }

    pub fn active_mut(&mut self) -> Option<&mut (World, SceneInstance)> {
        self.active.active_mut().map(|(_, scene)| scene)
    }

    /// Build for approximately `budget` on this frame. At least one node can
    /// progress per call. Callbacks and destructors can exceed the time budget.
    pub fn update<E: std::fmt::Display>(
        &mut self,
        budget: Duration,
        mut populate: impl FnMut(&mut SceneNodeComponents<'_>, &T) -> Result<(), E>,
    ) -> SceneReloadEvent<E> {
        let started = Instant::now();
        let (revision, result) = match self.latest.try_lock() {
            Ok(mut latest) => (latest.revision, latest.result.take()),
            Err(TryLockError::WouldBlock) => return SceneReloadEvent::Building,
            Err(TryLockError::Poisoned(error)) => panic!("{error}"),
        };
        if revision != self.revision {
            self.pending = None;
            self.revision = revision;
        }
        if let Some(result) = result {
            let (source, timing) = match result {
                Ok(prepared) => prepared,
                Err(error) => return SceneReloadEvent::Rejected(error.into()),
            };
            self.pending = Some(Build {
                entities: Vec::new(),
                source,
                timing,
                world: World::new(),
                scene: SceneInstance::default(),
                next: 0,
            });
        }
        let Some(build) = &mut self.pending else {
            return SceneReloadEvent::Unchanged;
        };
        // Initialize the indexed lookup in slices as well.
        while build.entities.len() < build.source.order.len() {
            build.entities.push(None);
            if started.elapsed() >= budget {
                build.record_frame(started);
                return SceneReloadEvent::Building;
            }
        }
        while let Some(&index) = build.source.order.get(build.next) {
            if let Err(error) = build.add_node(index, &mut populate) {
                let (instances, node) = &build.source.addresses[index];
                let error = SceneReloadError::Binding {
                    path: build.source.sources[index].clone(),
                    instances: instances.clone(),
                    node: node.clone(),
                    error,
                };
                self.pending = None;
                return match self.latest.try_lock() {
                    Ok(latest) if latest.revision == revision => SceneReloadEvent::Rejected(error),
                    _ => SceneReloadEvent::Building,
                };
            }
            build.next += 1;
            if started.elapsed() >= budget {
                build.record_frame(started);
                return SceneReloadEvent::Building;
            }
        }
        let Ok(latest) = self.latest.try_lock() else {
            build.record_frame(started);
            return SceneReloadEvent::Building;
        };
        if latest.revision != self.revision {
            return SceneReloadEvent::Building;
        }
        let published = Instant::now();
        let mut build = self.pending.take().unwrap();
        let old = std::mem::take(&mut self.active);
        let _ = self.active.try_switch(self.revision, |_| {
            Ok::<_, std::convert::Infallible>((build.world, build.scene))
        });
        drop(latest);
        drop(old);
        drop(build.source);
        drop(build.entities);
        build.timing.publish = published.elapsed();
        build.timing.max_frame_work = build.timing.max_frame_work.max(started.elapsed());
        SceneReloadEvent::Applied(build.timing)
    }
}

impl<T> Build<T> {
    fn record_frame(&mut self, started: Instant) {
        self.timing.max_frame_work = self.timing.max_frame_work.max(started.elapsed());
    }

    fn add_node<E>(
        &mut self,
        index: usize,
        populate: &mut impl FnMut(&mut SceneNodeComponents<'_>, &T) -> Result<(), E>,
    ) -> Result<(), E> {
        let node = &self.source.document.nodes[index];
        let (path, id) = &self.source.addresses[index];
        let entity = self.world.spawn();
        let parent = node.parent.as_ref().map(|id| {
            self.entities[id.parse::<usize>().expect("resolved parent index")]
                .expect("built parent")
        });
        let mut matrix = node.local.matrix();
        if let Some(parent) = parent {
            matrix = self.world.get::<WorldTransform>(parent).unwrap().0 * matrix;
            self.world.insert(entity, SceneParent(parent)).unwrap();
        }
        self.world.insert(entity, node.local).unwrap();
        self.world.insert(entity, WorldTransform(matrix)).unwrap();
        populate(
            &mut SceneNodeComponents {
                world: &mut self.world,
                entity,
            },
            &node.data,
        )?;
        self.entities[index] = Some(entity);
        self.scene.hierarchy.push((entity, parent));
        if path.is_empty() {
            self.scene.nodes.insert(id.clone(), entity);
        } else {
            self.scene
                .prefab_nodes
                .entry(path.clone())
                .or_default()
                .insert(id.clone(), entity);
        }
        Ok(())
    }
}

fn prepare<T: DeserializeOwned>(
    files: &[SceneReloadFile],
    snapshot: &[Result<Vec<u8>, String>],
) -> Result<ResolvedScene<T>, DocumentError> {
    let mut sources = files.iter().zip(snapshot).map(|(file, bytes)| {
        let bytes = bytes
            .as_ref()
            .map_err(|error| DocumentError::new(&file.path, "$", error))?;
        SceneSource::from_json(&file.path, bytes, &file.key)
    });
    let scene = sources.next().expect("root scene")?;
    scene.resolve(&sources.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn superseded_build_cannot_publish_or_report_a_binding_error() {
        for binding_fails in [false, true] {
            let source = SceneSource::from_json(
                Path::new("root.json"),
                br#"{"version":1,"nodes":[{"id":"root","data":1}]}"#,
                "root",
            )
            .unwrap()
            .resolve::<u8>(&[])
            .unwrap();
            let latest = Arc::new(Mutex::new(Latest {
                revision: 1,
                result: Some(Ok((
                    source,
                    SceneReloadTiming {
                        read: Duration::ZERO,
                        prepare: Duration::ZERO,
                        max_frame_work: Duration::ZERO,
                        publish: Duration::ZERO,
                    },
                ))),
            }));
            let mut active = SceneSlot::default();
            active
                .try_switch(0, |_| Ok::<_, ()>((World::new(), SceneInstance::default())))
                .unwrap();
            let mut reload = SceneReload {
                latest: latest.clone(),
                stop: Arc::default(),
                worker: thread::current(),
                revision: 0,
                pending: None,
                active,
            };
            let event = reload.update(Duration::from_secs(1), |_, _| {
                latest.lock().unwrap().revision = 2;
                if binding_fails {
                    Err("stale error")
                } else {
                    Ok(())
                }
            });
            assert!(matches!(event, SceneReloadEvent::Building));
            assert_eq!(reload.active.active().unwrap().0, &0);
            let event = reload.update(Duration::from_secs(1), |_, _| Ok::<_, &str>(()));
            assert!(matches!(event, SceneReloadEvent::Unchanged));
            assert!(reload.pending.is_none());
        }
    }
}
