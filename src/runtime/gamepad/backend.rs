use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use gilrs::{
    Axis, Button, EventType, Gamepad, Gilrs, GilrsBuilder,
    ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Repeat, Replay, Ticks},
};

use crate::InputState;

use super::{GamepadButton, GamepadError, GamepadId, GamepadSample};

pub(super) struct Backend {
    gilrs: Gilrs,
    effects: HashMap<GamepadId, (Instant, Effect)>,
}

impl Backend {
    pub(super) fn new() -> Option<Self> {
        // Use the device mappings but apply custom dead zones in the input layer.
        match GilrsBuilder::new().with_default_filters(false).build() {
            Ok(gilrs) => Some(Self {
                gilrs,
                effects: HashMap::new(),
            }),
            Err(error) => {
                tracing::warn!(%error, "gamepad support unavailable");
                None
            }
        }
    }

    pub(super) fn poll(&mut self, input: &mut InputState) -> bool {
        let now = Instant::now();
        self.effects.retain(|_, (until, effect)| {
            if now < *until {
                true
            } else {
                let _ = effect.stop();
                false
            }
        });

        let mut connecting = HashSet::new();
        for (id, pad) in self.gilrs.gamepads() {
            let id = GamepadId(id.into());
            if !input.has_gamepad(id) {
                connecting.insert(id);
                input.publish_gamepad(id, sample(&pad), false);
            }
        }
        let mut drained = false;
        for _ in 0..256 {
            let Some(event) = self.gilrs.next_event() else {
                drained = true;
                break;
            };
            let id = GamepadId(event.id.into());
            match event.event {
                EventType::Disconnected => {
                    input.remove_gamepad(id);
                    if let Some((_, effect)) = self.effects.remove(&id) {
                        let _ = effect.stop();
                    }
                }
                _ => {
                    if matches!(event.event, EventType::Connected) {
                        connecting.insert(id);
                    }
                    if let Some(pad) = self.gilrs.connected_gamepad(event.id) {
                        input.publish_gamepad(id, sample(&pad), !connecting.contains(&id));
                    }
                }
            }
        }
        self.gilrs.inc();
        drained
    }

    pub(super) fn stop(&mut self) {
        for (_, (_, effect)) in self.effects.drain() {
            let _ = effect.stop();
        }
    }

    pub(super) fn rumble(
        &mut self,
        id: GamepadId,
        strong: f32,
        weak: f32,
        duration: Duration,
    ) -> Result<(), GamepadError> {
        let (backend_id, pad) = self
            .gilrs
            .gamepads()
            .find(|(candidate, _)| usize::from(*candidate) == id.0)
            .ok_or(GamepadError::Disconnected)?;
        if !pad.is_ff_supported() {
            return Err(GamepadError::Unsupported);
        }
        if let Some((_, effect)) = self.effects.remove(&id) {
            effect
                .stop()
                .map_err(|error| GamepadError::Backend(error.to_string()))?;
        }
        if strong == 0.0 && weak == 0.0 {
            return Ok(());
        }
        let ticks = Ticks::from_ms(duration.as_millis().max(1) as u32);
        let scale = |amplitude| (amplitude * f32::from(u16::MAX)) as u16;
        let mut builder = EffectBuilder::new();
        for kind in [
            BaseEffectType::Strong {
                magnitude: scale(strong),
            },
            BaseEffectType::Weak {
                magnitude: scale(weak),
            },
        ] {
            builder.add_effect(BaseEffect {
                kind,
                scheduling: Replay {
                    play_for: ticks,
                    ..Replay::default()
                },
                ..BaseEffect::default()
            });
        }
        let effect = builder
            .gamepads(&[backend_id])
            .repeat(Repeat::For(ticks))
            .finish(&mut self.gilrs)
            .map_err(|error| GamepadError::Backend(error.to_string()))?;
        effect
            .play()
            .map_err(|error| GamepadError::Backend(error.to_string()))?;
        self.effects.insert(id, (Instant::now() + duration, effect));
        Ok(())
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.stop();
    }
}

fn sample(pad: &Gamepad<'_>) -> GamepadSample {
    let mappings = [
        (Button::South, GamepadButton::South),
        (Button::East, GamepadButton::East),
        (Button::North, GamepadButton::North),
        (Button::West, GamepadButton::West),
        (Button::LeftTrigger, GamepadButton::LeftBumper),
        (Button::RightTrigger, GamepadButton::RightBumper),
        (Button::LeftThumb, GamepadButton::LeftThumb),
        (Button::RightThumb, GamepadButton::RightThumb),
        (Button::Select, GamepadButton::Select),
        (Button::Start, GamepadButton::Start),
        (Button::Mode, GamepadButton::Mode),
        (Button::DPadUp, GamepadButton::DPadUp),
        (Button::DPadDown, GamepadButton::DPadDown),
        (Button::DPadLeft, GamepadButton::DPadLeft),
        (Button::DPadRight, GamepadButton::DPadRight),
    ];
    let mut buttons = mappings
        .into_iter()
        .filter_map(|(button, mapped)| pad.is_pressed(button).then_some(mapped))
        .collect::<Vec<_>>();
    for (axis, positive, negative) in [
        (
            Axis::DPadX,
            GamepadButton::DPadRight,
            GamepadButton::DPadLeft,
        ),
        (Axis::DPadY, GamepadButton::DPadUp, GamepadButton::DPadDown),
    ] {
        let value = pad.value(axis);
        if value > 0.5 {
            buttons.push(positive);
        } else if value < -0.5 {
            buttons.push(negative);
        }
    }
    let trigger = |button, axis| {
        pad.button_data(button)
            .map(|data| data.value())
            .unwrap_or_else(|| {
                pad.axis_data(axis)
                    .map_or(0.0, |data| (data.value() + 1.0) * 0.5)
            })
    };
    GamepadSample {
        buttons,
        axes: [
            pad.value(Axis::LeftStickX),
            pad.value(Axis::LeftStickY),
            pad.value(Axis::RightStickX),
            pad.value(Axis::RightStickY),
            trigger(Button::LeftTrigger2, Axis::LeftZ),
            trigger(Button::RightTrigger2, Axis::RightZ),
        ],
    }
}
