use std::{
    fs, io,
    path::{Path, PathBuf},
};

use game_engine::{
    Context, GamepadAxis, GamepadBinding, GamepadButton, GamepadDeadZones, InputButton, KeyCode,
};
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

const PAD_BUTTONS: &[(&str, GamepadButton)] = &[
    ("SOUTH", GamepadButton::South),
    ("LEFT BUMPER", GamepadButton::LeftBumper),
    ("RIGHT BUMPER", GamepadButton::RightBumper),
    ("LEFT THUMB", GamepadButton::LeftThumb),
    ("RIGHT THUMB", GamepadButton::RightThumb),
    ("DPAD LEFT", GamepadButton::DPadLeft),
    ("DPAD RIGHT", GamepadButton::DPadRight),
    ("DPAD UP", GamepadButton::DPadUp),
    ("DPAD DOWN", GamepadButton::DPadDown),
];

const PAD_AXES: &[(&str, GamepadAxis, bool)] = &[
    ("LEFT STICK LEFT", GamepadAxis::LeftStickX, false),
    ("LEFT STICK RIGHT", GamepadAxis::LeftStickX, true),
    ("LEFT STICK UP", GamepadAxis::LeftStickY, true),
    ("LEFT STICK DOWN", GamepadAxis::LeftStickY, false),
    ("RIGHT STICK LEFT", GamepadAxis::RightStickX, false),
    ("RIGHT STICK RIGHT", GamepadAxis::RightStickX, true),
    ("RIGHT STICK UP", GamepadAxis::RightStickY, true),
    ("RIGHT STICK DOWN", GamepadAxis::RightStickY, false),
    ("LEFT TRIGGER", GamepadAxis::LeftTrigger, true),
    ("RIGHT TRIGGER", GamepadAxis::RightTrigger, true),
];

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct PadSettings {
    pub(crate) bindings: [String; 4],
    pub(crate) stick_dead_zone: f32,
    pub(crate) trigger_dead_zone: f32,
}

impl Default for PadSettings {
    fn default() -> Self {
        Self {
            bindings: [
                "LEFT STICK LEFT",
                "LEFT STICK RIGHT",
                "SOUTH",
                "LEFT TRIGGER",
            ]
            .map(str::to_owned),
            stick_dead_zone: 0.20,
            trigger_dead_zone: 0.10,
        }
    }
}

impl PadSettings {
    pub(crate) fn binding(name: &str) -> Option<GamepadBinding> {
        PAD_BUTTONS
            .iter()
            .find_map(|&(id, button)| (id == name).then_some(GamepadBinding::Button(button)))
            .or_else(|| {
                PAD_AXES.iter().find_map(|&(id, axis, positive)| {
                    (id == name).then_some(GamepadBinding::Axis { axis, positive })
                })
            })
    }

    pub(crate) fn name(binding: GamepadBinding) -> Option<&'static str> {
        PAD_BUTTONS
            .iter()
            .map(|&(name, button)| (name, GamepadBinding::Button(button)))
            .chain(
                PAD_AXES
                    .iter()
                    .map(|&(name, axis, positive)| (name, GamepadBinding::Axis { axis, positive })),
            )
            .find_map(|(name, candidate)| (candidate == binding).then_some(name))
    }

    fn valid(&self) -> bool {
        (0.0..=0.90).contains(&self.stick_dead_zone)
            && (0.0..=0.90).contains(&self.trigger_dead_zone)
            && self.bindings.iter().enumerate().all(|(index, name)| {
                Self::binding(name).is_some() && !self.bindings[..index].contains(name)
            })
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct GameSettings {
    version: u32,
    pub(crate) keys: [String; 4],
    pub(crate) fullscreen: bool,
    #[serde(default)]
    pub(crate) pad: PadSettings,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            version: 2,
            keys: ["LEFT", "RIGHT", "UP", "DOWN"].map(str::to_owned),
            fullscreen: false,
            pad: PadSettings::default(),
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
        let mut settings: Self = serde_json::from_slice(&bytes)?;
        if settings.version == 1 {
            settings.version = 2;
            settings.pad = PadSettings::default();
        }
        if settings.version != 2
            || !settings.pad.valid()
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
        ctx.input_mut().set_gamepad_dead_zones(GamepadDeadZones {
            stick: self.pad.stick_dead_zone,
            trigger: self.pad.trigger_dead_zone,
        });
        for ((action, id), binding) in ACTIONS.into_iter().zip(&self.keys).zip(&self.pad.bindings) {
            ctx.input_mut().replace_action_bindings(
                action,
                [InputButton::Key(Self::key_code(id).expect("validated key"))],
            );
            ctx.input_mut().replace_gamepad_bindings(
                action,
                [PadSettings::binding(binding).expect("validated gamepad binding")],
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
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            &path,
            br#"{"version":1,"keys":["LEFT","RIGHT","UP","DOWN"],"fullscreen":true}"#,
        )
        .unwrap();
        let mut settings = GameSettings::load(&path).unwrap();
        assert_eq!(settings.version, 2);
        assert_eq!(settings.pad.bindings, PadSettings::default().bindings);
        settings.pad.bindings[2] = "DPAD UP".into();
        settings.pad.stick_dead_zone = 0.35;
        assert_eq!(settings.keys[0], "LEFT");
        assert!(settings.fullscreen);
        settings.keys[0] = "A".into();
        settings.save(&path).unwrap();
        let reloaded = GameSettings::load(&path).unwrap();
        assert!(reloaded.fullscreen);
        assert_eq!(reloaded.keys, settings.keys);
        assert_eq!(reloaded.pad.bindings, settings.pad.bindings);
        assert_eq!(reloaded.pad.stick_dead_zone, 0.35);
        settings.keys[1] = "A".into();
        settings.save(&path).unwrap();
        assert_eq!(
            GameSettings::load(&path).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
