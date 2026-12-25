use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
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

/// Failure to resolve or read an asset file.
#[derive(Debug, Error)]
pub enum AssetError {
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
}

/// A synchronous cache of file contents keyed by canonical path.
pub struct AssetStore {
    root: PathBuf,
    by_path: HashMap<PathBuf, AssetId>,
    by_id: HashMap<AssetId, Asset>,
}

impl AssetStore {
    /// Set the root for relative asset paths. A relative root uses the working
    /// directory at load time. Absolute asset paths bypass the root.
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            by_path: HashMap::new(),
            by_id: HashMap::new(),
        }
    }

    /// Resolve a file path and load its contents if they are absent from the cache.
    ///
    /// The path must still resolve for a cache hit. Use `get` with an existing
    /// ID to retrieve cached bytes regardless of changes to the filesystem.
    pub fn load(&mut self, path: impl AsRef<Path>) -> Result<AssetId, AssetError> {
        let path = self.root.join(path);
        let canonical =
            fs::canonicalize(&path).map_err(|source| AssetError::Resolve { path, source })?;
        if let Some(&id) = self.by_path.get(&canonical) {
            return Ok(id);
        }

        let bytes = fs::read(&canonical).map_err(|source| AssetError::Read {
            path: canonical.clone(),
            source,
        })?;
        let id = AssetId(next_asset_id());
        self.by_path.insert(canonical.clone(), id);
        self.by_id.insert(
            id,
            Asset {
                path: canonical,
                bytes: Arc::from(bytes),
            },
        );
        Ok(id)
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
