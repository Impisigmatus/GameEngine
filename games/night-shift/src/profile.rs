use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Profile {
    pub quality: Quality,
    pub checkpoint: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Quality {
    #[default]
    Minimum,
    Maximum,
}

impl Profile {
    pub fn path() -> io::Result<PathBuf> {
        let directory = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_DATA_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
                })
        };
        directory
            .map(|path| path.join("gameengine-night-shift/profile.txt"))
            .ok_or_else(|| io::Error::other("user data directory is unavailable"))
    }

    pub fn read() -> io::Result<Self> {
        Self::read_from(&Self::path()?)
    }

    fn read_from(path: &Path) -> io::Result<Self> {
        let data = match std::fs::read_to_string(path) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        match data.split_whitespace().collect::<Vec<_>>().as_slice() {
            [
                "1",
                quality @ ("minimum" | "maximum"),
                checkpoint @ ("train" | "journal"),
            ] => Ok(Self {
                quality: if *quality == "maximum" {
                    Quality::Maximum
                } else {
                    Quality::Minimum
                },
                checkpoint: *checkpoint == "journal",
            }),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Night Shift profile",
            )),
        }
    }

    pub fn write(&self) -> io::Result<()> {
        self.write_to(&Self::path()?)
    }

    fn write_to(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path.parent().expect("profile directory"))?;
        let temp = path.with_extension("tmp");
        let quality = if self.quality == Quality::Maximum {
            "maximum"
        } else {
            "minimum"
        };
        let checkpoint = if self.checkpoint { "journal" } else { "train" };
        std::fs::write(&temp, format!("1 {quality} {checkpoint}\n"))?;
        std::fs::rename(temp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_and_graphics_are_loaded_by_a_new_game_session() {
        let root = std::env::temp_dir().join(format!("night-shift-profile-{}", std::process::id()));
        let path = root.join("profile.txt");
        let run = || -> io::Result<()> {
            let initial = Profile::read_from(&path)?;
            assert!(initial.quality == Quality::Minimum && !initial.checkpoint);
            Profile {
                quality: Quality::Maximum,
                checkpoint: true,
            }
            .write_to(&path)?;
            let resumed = Profile::read_from(&path)?;
            assert!(resumed.quality == Quality::Maximum && resumed.checkpoint);
            Profile {
                quality: Quality::Minimum,
                checkpoint: false,
            }
            .write_to(&path)?;
            let restarted = Profile::read_from(&path)?;
            assert!(restarted.quality == Quality::Minimum && !restarted.checkpoint);
            Ok(())
        };
        let result = run();
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir(root);
        result.unwrap();
    }
}
