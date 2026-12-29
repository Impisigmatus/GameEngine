use std::{
    fs, io,
    path::{Path, PathBuf},
};

use game_engine::{Context, InputButton, KeyCode};
use serde::{Deserialize, Serialize};

use crate::game::{MOVE_DOWN, MOVE_LEFT, MOVE_RIGHT, MOVE_UP};

pub(crate) const ACTIONS: [&str; 4] = [MOVE_LEFT, MOVE_RIGHT, MOVE_UP, MOVE_DOWN];
const KEYS: &[(&str, KeyCode)] = &[
    ("LEFT", KeyCode::ArrowLeft),
    ("RIGHT", KeyCode::ArrowRight),
    ("UP", KeyCode::ArrowUp),
    ("DOWN", KeyCode::ArrowDown),
    ("A", KeyCode::KeyA),
    ("D", KeyCode::KeyD),
    ("W", KeyCode::KeyW),
    ("S", KeyCode::KeyS),
    ("J", KeyCode::KeyJ),
    ("L", KeyCode::KeyL),
    ("I", KeyCode::KeyI),
    ("K", KeyCode::KeyK),
];

#[derive(Deserialize, Serialize)]
pub(crate) struct GameSettings {
    version: u32,
    pub(crate) keys: [String; 4],
    pub(crate) fullscreen: bool,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            version: 1,
            keys: ["LEFT", "RIGHT", "UP", "DOWN"].map(str::to_owned),
            fullscreen: false,
        }
    }
}

impl GameSettings {
    pub(crate) fn default_path() -> PathBuf {
        std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("GameEngine")
            .join("platformer-settings.json")
    }

    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let settings: Self = serde_json::from_slice(&bytes)?;
        if settings.version != 1
            || settings.keys.iter().enumerate().any(|(index, key)| {
                Self::key_code(key).is_none() || settings.keys[..index].contains(key)
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid version or controls",
            ));
        }
        Ok(settings)
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(temporary);
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn key_code(name: &str) -> Option<KeyCode> {
        KEYS.iter()
            .find_map(|&(id, code)| (id == name).then_some(code))
    }

    pub(crate) fn key_name(code: KeyCode) -> Option<&'static str> {
        KEYS.iter()
            .find_map(|&(id, key)| (key == code).then_some(id))
    }

    pub(crate) fn apply_controls(&self, ctx: &mut Context) {
        for (action, id) in ACTIONS.into_iter().zip(&self.keys) {
            ctx.input_mut().replace_action_bindings(
                action,
                [InputButton::Key(Self::key_code(id).expect("validated key"))],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_settings_round_trip_and_reject_conflicts() {
        let directory =
            std::env::temp_dir().join(format!("platformer-test-settings-{}", std::process::id()));
        let path = directory.join("settings.json");
        let mut settings = GameSettings::load(&path).unwrap();
        assert_eq!(settings.keys[0], "LEFT");
        settings.fullscreen = true;
        settings.keys[0] = "A".into();
        settings.save(&path).unwrap();
        let reloaded = GameSettings::load(&path).unwrap();
        assert!(reloaded.fullscreen);
        assert_eq!(reloaded.keys, settings.keys);
        settings.keys[1] = "A".into();
        settings.save(&path).unwrap();
        assert_eq!(
            GameSettings::load(&path).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
