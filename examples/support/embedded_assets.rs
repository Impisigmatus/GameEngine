use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// Stage embedded fixtures for APIs that load files through an AssetStore.
pub(crate) struct EmbeddedAssets(PathBuf);

impl EmbeddedAssets {
    pub(crate) fn new(files: &[(&str, &[u8])]) -> io::Result<Self> {
        let directory = loop {
            let suffix = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "game-engine-example-{}-{suffix}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => break Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
        };
        for (name, bytes) in files {
            fs::write(directory.0.join(name), bytes)?;
        }
        Ok(directory)
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.0.clone()
    }
}

impl Drop for EmbeddedAssets {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
