use std::collections::HashSet;

use crate::Vec2;

/// An identifier for a connected controller. Do not persist it in settings.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GamepadId(pub(crate) usize);

/// Position-based controller buttons, independent of printed labels.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GamepadButton {
    South,
    East,
    North,
    West,
    LeftBumper,
    RightBumper,
    LeftThumb,
    RightThumb,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
    Select,
    Start,
    Mode,
}

/// Stick axes use [-1, 1], with positive Y upwards. Triggers use [0, 1].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GamepadAxis {
    LeftStickX,
    LeftStickY,
    RightStickX,
    RightStickY,
    LeftTrigger,
    RightTrigger,
}

impl GamepadAxis {
    const ALL: [Self; 6] = [
        Self::LeftStickX,
        Self::LeftStickY,
        Self::RightStickX,
        Self::RightStickY,
        Self::LeftTrigger,
        Self::RightTrigger,
    ];
}

/// A button or an axis direction with digital press and release thresholds.
/// Axis directions press at 0.55 and release below 0.40, after dead zones.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GamepadBinding {
    Button(GamepadButton),
    Axis { axis: GamepadAxis, positive: bool },
}

/// Radial stick and linear trigger dead zones. Values are clamped to [0, 0.95].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GamepadDeadZones {
    pub stick: f32,
    pub trigger: f32,
}

impl Default for GamepadDeadZones {
    fn default() -> Self {
        Self {
            stick: 0.20,
            trigger: 0.10,
        }
    }
}

impl GamepadDeadZones {
    pub(crate) fn sanitized(self) -> Self {
        let defaults = Self::default();
        Self {
            stick: finite_or(self.stick, defaults.stick).clamp(0.0, 0.95),
            trigger: finite_or(self.trigger, defaults.trigger).clamp(0.0, 0.95),
        }
    }

    fn normalize(self, raw: [f32; 6]) -> [f32; 6] {
        let sample = raw.map(|value| finite_or(value, 0.0).clamp(-1.0, 1.0));
        let stick = |x, y| {
            let input = Vec2::new(x, y);
            let scaled = (input.length().min(1.0) - self.stick).max(0.0) / (1.0 - self.stick);
            input.normalize_or_zero() * scaled
        };
        let trigger = |value: f32| (value - self.trigger).max(0.0) / (1.0 - self.trigger);
        let left = stick(sample[0], sample[1]);
        let right = stick(sample[2], sample[3]);
        [
            left.x,
            left.y,
            right.x,
            right.y,
            trigger(sample[4]),
            trigger(sample[5]),
        ]
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// Errors reported by a request to vibrate a gamepad.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GamepadError {
    #[error("gamepad support is unavailable or disabled")]
    Unavailable,
    #[error("gamepad output is inactive while the application is unfocused or paused")]
    Inactive,
    #[error("gamepad is disconnected")]
    Disconnected,
    #[error("gamepad does not support vibration")]
    Unsupported,
    #[error("expected vibration amplitudes in [0, 1] and a duration between zero and 60 seconds")]
    InvalidEffect,
    #[error("gamepad vibration failed: {0}")]
    Backend(String),
}

#[derive(Default)]
pub(crate) struct GamepadSample {
    pub(super) buttons: Vec<GamepadButton>,
    pub(super) axes: [f32; 6],
}

#[derive(Default)]
pub(super) struct GamepadState {
    axes: [f32; 6],
    raw: GamepadSample,
    pub(super) held: HashSet<GamepadBinding>,
    suppressed: HashSet<GamepadBinding>,
}

impl GamepadState {
    #[cfg(any(feature = "gamepad", test))]
    pub(super) fn set_sample(&mut self, raw: GamepadSample) {
        self.raw = raw;
    }

    pub(super) fn update(&mut self, zones: GamepadDeadZones, active: bool) {
        let axes = zones.normalize(self.raw.axes);
        let mut physical: HashSet<_> = self
            .raw
            .buttons
            .iter()
            .copied()
            .map(GamepadBinding::Button)
            .collect();
        for (axis, value) in GamepadAxis::ALL.into_iter().zip(axes) {
            for positive in [false, true] {
                let binding = GamepadBinding::Axis { axis, positive };
                let threshold =
                    if self.held.contains(&binding) || self.suppressed.contains(&binding) {
                        0.40
                    } else {
                        0.55
                    };
                if (if positive { value } else { -value }) >= threshold {
                    physical.insert(binding);
                }
            }
        }
        if active {
            self.suppressed.retain(|binding| physical.contains(binding));
            self.held = physical.difference(&self.suppressed).copied().collect();
            self.axes = axes;
        } else {
            self.held.clear();
            self.suppressed = physical;
            self.axes = [0.0; 6];
        }
    }

    pub(super) fn axis(&self, axis: GamepadAxis) -> f32 {
        self.axes[axis as usize]
    }
}

#[cfg(feature = "gamepad")]
mod backend;

pub(super) struct GamepadBackend {
    #[cfg(feature = "gamepad")]
    inner: Option<backend::Backend>,
}

impl GamepadBackend {
    pub(super) fn new(_enabled: bool) -> Self {
        Self {
            #[cfg(feature = "gamepad")]
            inner: _enabled.then(backend::Backend::new).flatten(),
        }
    }

    pub(super) fn poll(&mut self, _input: &mut super::input::InputState) -> bool {
        #[cfg(feature = "gamepad")]
        if let Some(backend) = &mut self.inner {
            return backend.poll(_input);
        }
        true
    }

    pub(super) fn stop(&mut self) {
        #[cfg(feature = "gamepad")]
        if let Some(backend) = &mut self.inner {
            backend.stop();
        }
    }

    pub(super) fn rumble(
        &mut self,
        _id: GamepadId,
        strong: f32,
        weak: f32,
        duration: std::time::Duration,
    ) -> Result<(), GamepadError> {
        if !(0.0..=1.0).contains(&strong)
            || !(0.0..=1.0).contains(&weak)
            || duration.is_zero()
            || duration > std::time::Duration::from_secs(60)
        {
            return Err(GamepadError::InvalidEffect);
        }
        #[cfg(feature = "gamepad")]
        if let Some(backend) = &mut self.inner {
            return backend.rumble(_id, strong, weak, duration);
        }
        Err(GamepadError::Unavailable)
    }
}
