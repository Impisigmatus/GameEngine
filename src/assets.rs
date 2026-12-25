use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use thiserror::Error;

static NEXT_ASSET_ID: AtomicU64 = AtomicU64::new(1);

fn next_asset_id() -> u64 {
    NEXT_ASSET_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("asset ID space exhausted")
}

/// Identifies a cached asset. IDs are unique across stores for the current process.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct AssetId(u64);

/// Identifies an asynchronous load until its completion event.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct AssetRequestId(u64);

/// Completion of a background load or refresh.
#[derive(Debug)]
pub enum AssetEvent {
    Loaded {
        request: AssetRequestId,
        id: AssetId,
    },
    LoadFailed {
        request: AssetRequestId,
        error: AssetError,
    },
    Reloaded {
        id: AssetId,
    },
    ReloadFailed {
        id: AssetId,
        error: AssetError,
    },
}

const QUEUE_LIMIT: usize = 32;
const WATCH_INTERVAL: Duration = Duration::from_millis(250);

enum Job {
    Resolve(AssetRequestId, PathBuf),
    Read(AssetRequestId, PathBuf),
    Refresh(AssetId, PathBuf),
}

enum Completion {
    Resolved(AssetRequestId, Result<PathBuf, AssetError>),
    Read(AssetRequestId, PathBuf, Result<Arc<[u8]>, AssetError>),
    Refresh(AssetId, Result<Arc<[u8]>, AssetError>),
}

struct Worker {
    jobs: mpsc::SyncSender<Job>,
    completions: mpsc::Receiver<Completion>,
}

fn read_asset(path: &Path) -> Result<Arc<[u8]>, AssetError> {
    fs::read(path)
        .map(Arc::from)
        .map_err(|source| AssetError::Read {
            path: path.to_owned(),
            source,
        })
}

fn clone_io_error(error: &io::Error) -> io::Error {
    error.raw_os_error().map_or_else(
        || io::Error::new(error.kind(), error.to_string()),
        io::Error::from_raw_os_error,
    )
}

fn resolve_asset(path: PathBuf) -> Result<PathBuf, AssetError> {
    fs::canonicalize(&path).map_err(|source| AssetError::Resolve { path, source })
}

impl Worker {
    fn start() -> io::Result<Self> {
        let (jobs, queued) = mpsc::sync_channel(QUEUE_LIMIT);
        let (finished, completions) = mpsc::sync_channel(QUEUE_LIMIT);
        thread::Builder::new()
            .name("asset-loader".into())
            .spawn(move || {
                while let Ok(job) = queued.recv() {
                    let completion = match job {
                        Job::Resolve(request, path) => {
                            Completion::Resolved(request, resolve_asset(path))
                        }
                        Job::Read(ticket, path) => {
                            let result = read_asset(&path);
                            Completion::Read(ticket, path, result)
                        }
                        Job::Refresh(id, path) => Completion::Refresh(id, read_asset(&path)),
                    };
                    if finished.send(completion).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { jobs, completions })
    }
}

#[derive(Default)]
struct PendingRead {
    requests: Vec<AssetRequestId>,
    queued: bool,
}

struct Watch {
    next: Instant,
    pending: bool,
    failed: bool,
}

/// Failure to resolve or read an asset file.
#[derive(Debug, Error)]
pub enum AssetError {
    #[error("could not start asset loader")]
    StartWorker(#[source] io::Error),
    #[error("the asset loader is busy")]
    Busy,
    #[error("the asset loader stopped")]
    WorkerStopped,
    #[error("asset {0:?} was evicted while loading")]
    Evicted(PathBuf),
    #[error("asset {0:?} is missing")]
    Missing(AssetId),
    #[error("failed to resolve asset path {path:?}")]
    Resolve {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to read asset file {path:?}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

struct Asset {
    path: PathBuf,
    bytes: Arc<[u8]>,
    revision: u64,
}

/// A cache of file contents keyed by canonical path.
pub struct AssetStore {
    root: PathBuf,
    by_path: HashMap<PathBuf, AssetId>,
    by_id: HashMap<AssetId, Asset>,
    worker: Option<Worker>,
    pending: HashMap<PathBuf, AssetRequestId>,
    watches: HashMap<AssetId, Watch>,
    reads: HashMap<PathBuf, PendingRead>,
    evicted_after: HashMap<PathBuf, u64>,
    events: Vec<AssetEvent>,
}

impl AssetStore {
    /// Set the root for relative asset paths. A relative root uses the working
    /// directory at load time. Absolute asset paths bypass the root.
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            by_path: HashMap::new(),
            by_id: HashMap::new(),
            worker: None,
            pending: HashMap::new(),
            watches: HashMap::new(),
            reads: HashMap::new(),
            evicted_after: HashMap::new(),
            events: Vec::new(),
        }
    }

    /// Resolve a file path and load its contents if they are absent from the cache.
    ///
    /// The path must still resolve for a cache hit. Use `get` with an existing
    /// ID to retrieve cached bytes regardless of changes to the filesystem.
    pub fn load(&mut self, path: impl AsRef<Path>) -> Result<AssetId, AssetError> {
        let path = self.root.join(path);
        let canonical = resolve_asset(path)?;
        if let Some(&id) = self.by_path.get(&canonical) {
            return Ok(id);
        }

        let bytes = read_asset(&canonical)?;
        Ok(self.cache(canonical, bytes))
    }

    fn cache(&mut self, path: PathBuf, bytes: Arc<[u8]>) -> AssetId {
        if let Some(&id) = self.by_path.get(&path) {
            return id;
        }
        let id = AssetId(next_asset_id());
        self.by_path.insert(path.clone(), id);
        self.by_id.insert(
            id,
            Asset {
                path,
                bytes,
                revision: 0,
            },
        );
        id
    }

    /// Enqueue a file load. Identical pending paths share a request ID.
    /// Call `poll_events` from the owner thread to receive the result.
    pub fn request_load(&mut self, path: impl AsRef<Path>) -> Result<AssetRequestId, AssetError> {
        let path = self.root.join(path);
        if let Some(&request) = self.pending.get(&path) {
            return Ok(request);
        }
        if self.pending.len() + self.events.len() >= QUEUE_LIMIT {
            return Err(AssetError::Busy);
        }
        self.start_worker()?;
        let request = AssetRequestId(next_asset_id());
        self.worker
            .as_ref()
            .unwrap()
            .jobs
            .try_send(Job::Resolve(request, path.clone()))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => AssetError::Busy,
                mpsc::TrySendError::Disconnected(_) => AssetError::WorkerStopped,
            })?;
        self.pending.insert(path, request);
        Ok(request)
    }

    fn start_worker(&mut self) -> Result<(), AssetError> {
        if self.worker.is_none() {
            self.worker = Some(Worker::start().map_err(AssetError::StartWorker)?);
        }
        Ok(())
    }

    /// Periodically reload this file in the background while polling events.
    /// A failed read leaves the last successful bytes cached.
    pub fn watch(&mut self, id: AssetId) -> Result<(), AssetError> {
        if !self.by_id.contains_key(&id) {
            return Err(AssetError::Missing(id));
        }
        self.start_worker()?;
        self.watches.entry(id).or_insert_with(|| Watch {
            next: Instant::now() + WATCH_INTERVAL,
            pending: false,
            failed: false,
        });
        Ok(())
    }

    /// The current revision of cached bytes. Revisions start at zero.
    pub fn revision(&self, id: AssetId) -> Option<u64> {
        self.by_id.get(&id).map(|asset| asset.revision)
    }

    /// Publish completed I/O and schedule due watches without waiting for disk I/O.
    pub fn poll_events(&mut self) -> Vec<AssetEvent> {
        let mut events = std::mem::take(&mut self.events);
        for _ in 0..QUEUE_LIMIT {
            let Some(completion) = self
                .worker
                .as_ref()
                .and_then(|worker| worker.completions.try_recv().ok())
            else {
                break;
            };
            self.publish(completion, &mut events);
        }

        if let Some(worker) = &self.worker {
            for (path, read) in self.reads.iter_mut().filter(|(_, read)| !read.queued) {
                if worker
                    .jobs
                    .try_send(Job::Read(read.requests[0], path.clone()))
                    .is_err()
                {
                    break;
                }
                read.queued = true;
            }
            let now = Instant::now();
            let mut due: Vec<_> = self
                .watches
                .iter_mut()
                .filter(|(_, watch)| !watch.pending && watch.next <= now)
                .collect();
            due.sort_unstable_by_key(|(_, watch)| watch.next);
            for (&id, watch) in due {
                let path = self.by_id[&id].path.clone();
                if worker.jobs.try_send(Job::Refresh(id, path)).is_err() {
                    break;
                }
                watch.next = now + WATCH_INTERVAL;
                watch.pending = true;
            }
        }
        events
    }

    fn publish(&mut self, completion: Completion, events: &mut Vec<AssetEvent>) {
        match completion {
            Completion::Resolved(request, result) => match result {
                Ok(path) => {
                    if self
                        .evicted_after
                        .get(&path)
                        .is_some_and(|&fence| request.0 < fence)
                    {
                        self.finish_load(request);
                        events.push(AssetEvent::LoadFailed {
                            request,
                            error: AssetError::Evicted(path),
                        });
                    } else if let Some(&id) = self.by_path.get(&path) {
                        self.finish_load(request);
                        events.push(AssetEvent::Loaded { request, id });
                    } else {
                        self.reads.entry(path).or_default().requests.push(request);
                    }
                }
                Err(error) => {
                    self.finish_load(request);
                    events.push(AssetEvent::LoadFailed { request, error });
                }
            },
            Completion::Read(ticket, path, result) => {
                if !self
                    .reads
                    .get(&path)
                    .is_some_and(|read| read.requests[0] == ticket)
                {
                    return;
                }
                let Some(read) = self.reads.remove(&path) else {
                    return;
                };
                match result {
                    Ok(bytes) => {
                        let id = self.cache(path, bytes);
                        for request in read.requests {
                            self.finish_load(request);
                            events.push(AssetEvent::Loaded { request, id });
                        }
                    }
                    Err(error) => {
                        let AssetError::Read { path, source } = error else {
                            unreachable!()
                        };
                        for request in read.requests {
                            self.finish_load(request);
                            let error = AssetError::Read {
                                path: path.clone(),
                                source: clone_io_error(&source),
                            };
                            events.push(AssetEvent::LoadFailed { request, error });
                        }
                    }
                }
            }
            Completion::Refresh(id, result) => {
                let Some(watch) = self.watches.get_mut(&id) else {
                    return;
                };
                watch.pending = false;
                match result {
                    Ok(bytes) => {
                        watch.failed = false;
                        let asset = self.by_id.get_mut(&id).expect("watched asset is live");
                        if asset.bytes != bytes {
                            asset.bytes = bytes;
                            asset.revision = asset
                                .revision
                                .checked_add(1)
                                .expect("asset revision overflow");
                            events.push(AssetEvent::Reloaded { id });
                        }
                    }
                    Err(error) if !watch.failed => {
                        watch.failed = true;
                        events.push(AssetEvent::ReloadFailed { id, error });
                    }
                    Err(_) => {}
                }
            }
        }
    }

    fn finish_load(&mut self, request: AssetRequestId) {
        self.pending.retain(|_, pending| *pending != request);
        self.prune_evictions();
    }

    fn prune_evictions(&mut self) {
        let earliest = self
            .pending
            .values()
            .map(|request| request.0)
            .min()
            .unwrap_or(u64::MAX);
        self.evicted_after.retain(|_, fence| earliest < *fence);
    }

    /// Share the cached bytes for a live ID from this store.
    pub fn get(&self, id: AssetId) -> Option<Arc<[u8]>> {
        self.by_id.get(&id).map(|asset| Arc::clone(&asset.bytes))
    }

    /// Evict an asset. Previously returned byte references remain valid.
    pub fn unload(&mut self, id: AssetId) -> bool {
        let Some(asset) = self.by_id.remove(&id) else {
            return false;
        };
        self.by_path.remove(&asset.path);
        self.watches.remove(&id);
        if !self.pending.is_empty() {
            self.evicted_after
                .insert(asset.path.clone(), next_asset_id());
            if let Some(read) = self.reads.remove(&asset.path) {
                for request in read.requests {
                    self.finish_load(request);
                    self.events.push(AssetEvent::LoadFailed {
                        request,
                        error: AssetError::Evicted(asset.path.clone()),
                    });
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            loop {
                let path = std::env::temp_dir().join(format!(
                    "game-engine-assets-{}-{}",
                    std::process::id(),
                    next_asset_id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("could not create test directory: {error}"),
                }
            }
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn wait_for(
        store: &mut AssetStore,
        mut matches: impl FnMut(&AssetEvent) -> bool,
    ) -> AssetEvent {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(event) = store.poll_events().into_iter().find(|event| matches(event)) {
                return event;
            }
            assert!(Instant::now() < until, "asset event did not arrive");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn background_loads_report_errors_and_share_the_canonical_cache() {
        let root = TestDir::new();
        let file = root.0.join("message.txt");
        fs::create_dir(root.0.join("sub")).unwrap();
        let mut store = AssetStore::new(root.0.clone());
        let request = store.request_load("message.txt").unwrap();
        assert_eq!(store.request_load("message.txt").unwrap(), request);
        wait_for(&mut store, |event| {
            matches!(event, AssetEvent::LoadFailed {
            request: failed, error: AssetError::Resolve { .. },
        } if *failed == request)
        });

        fs::write(&file, b"ready").unwrap();
        let request = store.request_load("message.txt").unwrap();
        let AssetEvent::Loaded { id, .. } = wait_for(&mut store, |event| {
            matches!(event,
            AssetEvent::Loaded { request: loaded, .. } if *loaded == request)
        }) else {
            unreachable!()
        };
        let original = store.get(id).unwrap();
        fs::write(&file, b"replaced").unwrap();
        let alias = store.request_load("sub/../message.txt").unwrap();
        wait_for(&mut store, |event| {
            matches!(event,
            AssetEvent::Loaded { request, id: loaded } if *request == alias && *loaded == id)
        });
        assert!(Arc::ptr_eq(&original, &store.get(id).unwrap()));
    }

    #[test]
    fn async_request_started_before_eviction_does_not_restore_the_file() {
        let root = TestDir::new();
        let file = root.0.join("message.txt");
        fs::create_dir(root.0.join("sub")).unwrap();
        fs::write(&file, b"old").unwrap();
        let mut store = AssetStore::new(root.0.clone());
        let unloaded_request = store.request_load("sub/../message.txt").unwrap();
        let old_id = store.load("message.txt").unwrap();
        assert!(store.unload(old_id));
        wait_for(&mut store, |event| {
            matches!(event, AssetEvent::LoadFailed {
            request, error: AssetError::Evicted(_),
        } if *request == unloaded_request)
        });
        assert!(store.by_id.is_empty());

        fs::write(&file, b"new").unwrap();
        let request = store.request_load("message.txt").unwrap();
        let event = wait_for(&mut store, |event| {
            matches!(event,
            AssetEvent::Loaded {request: loaded, ..} if *loaded == request)
        });
        let AssetEvent::Loaded { id, .. } = event else {
            unreachable!()
        };
        assert_ne!(id, old_id);
        assert_eq!(&*store.get(id).unwrap(), b"new");
    }

    #[test]
    fn watcher_survives_file_replacement_and_ignores_unloaded_results() {
        let root = TestDir::new();
        let file = root.0.join("message.txt");
        let replacement = root.0.join("new.txt");
        fs::write(&file, b"first").unwrap();
        let mut store = AssetStore::new(root.0.clone());
        let id = store.load("message.txt").unwrap();
        store.watch(id).unwrap();
        let original = store.get(id).unwrap();

        fs::remove_file(&file).unwrap();
        wait_for(
            &mut store,
            |event| matches!(event, AssetEvent::ReloadFailed { id: failed, .. } if *failed == id),
        );
        assert!(Arc::ptr_eq(&original, &store.get(id).unwrap()));
        assert_eq!(store.revision(id), Some(0));

        fs::write(&replacement, b"second").unwrap();
        fs::rename(&replacement, &file).unwrap();
        wait_for(
            &mut store,
            |event| matches!(event, AssetEvent::Reloaded { id: changed } if *changed == id),
        );
        assert_eq!(store.revision(id), Some(1));
        assert_eq!(&*store.get(id).unwrap(), b"second");
        assert_eq!(&*original, b"first");

        fs::write(&file, b"third").unwrap();
        store.watches.get_mut(&id).unwrap().next = Instant::now();
        store.poll_events();
        assert!(store.watches[&id].pending);
        assert!(store.unload(id));
        let result = store
            .worker
            .as_ref()
            .unwrap()
            .completions
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert!(matches!(result, Completion::Refresh(changed, Ok(_)) if changed == id));
        let mut events = Vec::new();
        store.publish(result, &mut events);
        assert!(events.is_empty());
        // A refresh completion already in flight is discarded after eviction.
        assert!(!store.watches.contains_key(&id));
        assert!(store.get(id).is_none());
        let new_id = store.load("message.txt").unwrap();
        assert_ne!(new_id, id);
        assert_eq!(&*store.get(new_id).unwrap(), b"third");
    }

    #[test]
    fn canonical_paths_share_cached_bytes() {
        let root = TestDir::new();
        let file = root.0.join("message.txt");
        fs::create_dir(root.0.join("sub")).unwrap();
        fs::write(&file, b"ready").unwrap();
        let mut store = AssetStore::new(root.0.clone());
        let id = store.load("message.txt").unwrap();
        let bytes = store.get(id).unwrap();
        fs::write(&file, b"changed").unwrap();

        assert_eq!(store.load("sub/../message.txt").unwrap(), id);
        assert_eq!(store.load(&file).unwrap(), id);
        assert!(Arc::ptr_eq(&bytes, &store.get(id).unwrap()));
        assert_eq!(&*bytes, b"ready");

        fs::remove_file(file).unwrap();
        assert_eq!(&*store.get(id).unwrap(), b"ready");
    }

    #[test]
    fn failed_load_can_be_retried() {
        let root = TestDir::new();
        let mut store = AssetStore::new(root.0.clone());
        let file = root.0.join("message.txt");
        assert!(
            matches!(store.load("message.txt"), Err(AssetError::Resolve { path, .. }) if path == file)
        );

        fs::create_dir(&file).unwrap();
        assert!(
            matches!(store.load("message.txt"), Err(AssetError::Read { path, .. }) if path == fs::canonicalize(&file).unwrap())
        );
        fs::remove_dir(&file).unwrap();

        fs::write(file, b"ready").unwrap();
        let id = store.load("message.txt").unwrap();
        assert_eq!(&*store.get(id).unwrap(), b"ready");
    }

    #[test]
    fn unload_evicts_the_id_and_path_but_preserves_shared_bytes() {
        let root = TestDir::new();
        let file = root.0.join("message.txt");
        fs::write(&file, b"old").unwrap();
        let mut store = AssetStore::new(root.0.clone());
        let mut other_store = AssetStore::new(root.0.clone());
        let old_id = store.load("message.txt").unwrap();
        let old_bytes = store.get(old_id).unwrap();
        let other_id = other_store.load("message.txt").unwrap();

        assert_ne!(other_id, old_id);
        assert!(other_store.get(old_id).is_none());
        assert!(!store.unload(other_id));
        assert!(store.unload(old_id));
        assert!(!store.unload(old_id));
        assert!(store.get(old_id).is_none());

        fs::write(file, b"new").unwrap();
        let new_id = store.load("message.txt").unwrap();
        assert_ne!(new_id, old_id);
        assert_eq!(&*store.get(new_id).unwrap(), b"new");
        assert_eq!(&*old_bytes, b"old");
    }
}
