use game_engine::{
    Context, InputButton, InputState, KeyCode, UiButton, UiColumn, UiEvent, UiFocus, UiFrame, UiId,
    UiItem, UiPanel, UiRect, UiResponse, UiState, Vec2, logical_viewport,
};

use super::{hud::centered_label, navigation};
use crate::settings::{GameSettings, PadSettings};

const FULLSCREEN: UiId = UiId(4);
const RESET: UiId = UiId(5);
const CLOSE: UiId = UiId(6);
const PAGE: UiId = UiId(7);
const STICK_ZONE: UiId = UiId(8);
const TRIGGER_ZONE: UiId = UiId(9);

#[derive(Default)]
pub(crate) struct SettingsUi {
    pub(crate) open: bool,
    pad: bool,
    capture: Option<usize>,
    status: &'static str,
    state: UiState,
    focus: UiFocus,
    pub(crate) response: UiResponse,
}

impl SettingsUi {
    pub(crate) fn blocks_input(&self, input: &InputState) -> bool {
        self.open
            || input.button(InputButton::Key(KeyCode::F3)).pressed
            || input.action(navigation::SETTINGS).pressed
    }

    fn change_screen(&mut self) {
        self.capture = None;
        self.status = "";
        self.state.cancel();
        self.focus.clear();
        self.response = UiResponse::default();
    }

    pub(crate) fn update(&mut self, ctx: &mut Context, settings: &mut GameSettings) -> bool {
        let input = ctx.input();
        let pressed = |key| input.button(InputButton::Key(key)).pressed;
        let f3 = pressed(KeyCode::F3);
        let select = input.action(navigation::SETTINGS).pressed;
        if f3 || select {
            self.open = !self.open;
            if self.open {
                self.pad = select;
            }
            self.change_screen();
            return false;
        }
        if pressed(KeyCode::F11) && self.capture.is_none() {
            settings.fullscreen = !settings.fullscreen;
            ctx.set_fullscreen(settings.fullscreen);
            return true;
        }
        if !self.open {
            return false;
        }
        if pressed(KeyCode::Escape) || input.action(navigation::BACK).pressed {
            if self.capture.is_none() {
                self.open = false;
            }
            self.change_screen();
            return false;
        }
        if let Some(slot) = self.capture {
            let name = if self.pad {
                let mut bindings = input
                    .pressed_gamepad_bindings()
                    .filter_map(PadSettings::name);
                bindings.next().filter(|_| bindings.next().is_none())
            } else {
                let mut keys = input.pressed_buttons().filter_map(|button| match button {
                    InputButton::Key(key) => GameSettings::key_name(key),
                    InputButton::Mouse(_) => None,
                });
                keys.next().filter(|_| keys.next().is_none())
            };
            let Some(name) = name else {
                return false;
            };
            let bindings = if self.pad {
                &mut settings.pad.bindings
            } else {
                &mut settings.keys
            };
            if bindings
                .iter()
                .enumerate()
                .any(|(index, id)| index != slot && id == name)
            {
                self.status = "CONTROL ALREADY ASSIGNED";
                return false;
            }
            bindings[slot] = name.into();
            settings.apply_controls(ctx);
            self.capture = None;
            self.status = "";
            return true;
        }

        let labels = self.labels(settings);
        let frame = Self::layout(input, &labels, self.pad);
        self.response = self.state.update(input, &frame);
        navigation::handle(&mut self.focus, input, &frame, &mut self.response);
        match self.response.event {
            Some(UiEvent::Clicked(UiId(slot @ 0..=3))) => {
                self.capture = Some(slot as usize);
                self.status = if self.pad {
                    "PRESS A CONTROL / EAST TO CANCEL"
                } else {
                    "PRESS A KEY / ESC TO CANCEL"
                };
            }
            Some(UiEvent::Clicked(FULLSCREEN)) => {
                settings.fullscreen = !settings.fullscreen;
                ctx.set_fullscreen(settings.fullscreen);
                return true;
            }
            Some(UiEvent::Clicked(RESET)) => {
                if self.pad {
                    settings.pad = PadSettings::default();
                } else {
                    settings.keys = GameSettings::default().keys;
                }
                settings.apply_controls(ctx);
                return true;
            }
            Some(UiEvent::Clicked(CLOSE)) => {
                self.open = false;
                self.change_screen();
            }
            Some(UiEvent::Clicked(PAGE)) => {
                self.pad = !self.pad;
                self.change_screen();
            }
            Some(UiEvent::Clicked(id @ (STICK_ZONE | TRIGGER_ZONE))) => {
                let zone = if id == STICK_ZONE {
                    &mut settings.pad.stick_dead_zone
                } else {
                    &mut settings.pad.trigger_dead_zone
                };
                let percent = (*zone * 100.0).round() as u32;
                *zone = if percent >= 50 {
                    0.0
                } else {
                    (percent + 5).min(50) as f32 / 100.0
                };
                settings.apply_controls(ctx);
                return true;
            }
            _ => {}
        }
        false
    }

    pub(crate) fn labels(&self, settings: &GameSettings) -> [String; 11] {
        let bindings = if self.pad {
            &settings.pad.bindings
        } else {
            &settings.keys
        };
        let binding = |index: usize, title: &str| format!("{title}: {}", bindings[index]);
        [
            binding(0, "MOVE LEFT"),
            binding(1, "MOVE RIGHT"),
            binding(2, "JUMP / MOVE UP"),
            binding(3, "CROUCH / MOVE DOWN"),
            format!(
                "FULLSCREEN: {}",
                if settings.fullscreen { "ON" } else { "OFF" }
            ),
            "RESET CONTROLS".into(),
            "CLOSE".into(),
            if self.pad {
                "KEYBOARD SETTINGS".into()
            } else {
                "GAMEPAD SETTINGS".into()
            },
            format!(
                "STICK DEAD ZONE: {:.0}%",
                settings.pad.stick_dead_zone * 100.0
            ),
            format!(
                "TRIGGER DEAD ZONE: {:.0}%",
                settings.pad.trigger_dead_zone * 100.0
            ),
            if self.status.is_empty() {
                if self.pad {
                    "GAMEPAD SETTINGS".into()
                } else {
                    "SETTINGS".into()
                }
            } else {
                self.status.into()
            },
        ]
    }

    pub(crate) fn frame<'a>(&self, input: &InputState, labels: &'a [String; 11]) -> UiFrame<'a> {
        let mut frame = Self::layout(input, labels, self.pad);
        navigation::outline(&self.focus, &mut frame);
        frame
    }

    fn layout<'a>(input: &InputState, labels: &'a [String; 11], pad: bool) -> UiFrame<'a> {
        let viewport = logical_viewport(input.window_size(), input.scale_factor());
        let count = if pad { 10 } else { 8 };
        let size = (viewport - Vec2::splat(16.0)).min(Vec2::new(400.0, (count + 1) as f32 * 40.0));
        let mut frame = UiFrame::default();
        if !size.cmpgt(Vec2::ZERO).all() {
            return frame;
        }
        let panel = UiRect {
            position: (viewport - size) * 0.5,
            size,
        };
        frame.items.push(UiItem::Panel(UiPanel {
            rect: panel,
            color: [0.018, 0.035, 0.065, 0.98],
        }));
        let padding = (size.min_element() / 32.0).min(10.0);
        let column = UiColumn::new(panel, padding, padding * 0.5, (count + 1) as u32);
        if let Some(rect) = column.row(0) {
            frame
                .items
                .push(UiItem::Text(centered_label(&labels[10], rect, 2.0)));
        }
        for (index, label) in labels[..count].iter().enumerate() {
            if let Some(rect) = column.row(index as u32 + 1) {
                frame.items.push(UiItem::Button(UiButton {
                    id: UiId(index as u64),
                    rect,
                    label: centered_label(label, rect, 2.0),
                    normal: [0.04, 0.09, 0.165, 1.0],
                    hovered: [0.08, 0.19, 0.32, 1.0],
                    pressed: [0.025, 0.065, 0.125, 1.0],
                }));
            }
        }
        frame
    }
}
