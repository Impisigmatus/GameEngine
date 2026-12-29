use game_engine::{
    Context, InputButton, InputState, KeyCode, UiButton, UiColumn, UiEvent, UiFrame, UiId, UiItem,
    UiPanel, UiRect, UiResponse, UiState, Vec2, logical_viewport,
};

use super::hud::centered_label;
use crate::settings::GameSettings;

const FULLSCREEN: UiId = UiId(4);
const RESET: UiId = UiId(5);
const CLOSE: UiId = UiId(6);

#[derive(Default)]
pub(crate) struct SettingsUi {
    pub(crate) open: bool,
    capture: Option<usize>,
    release: Option<InputButton>,
    status: &'static str,
    state: UiState,
    pub(crate) response: UiResponse,
}

impl SettingsUi {
    pub(crate) fn blocks_input(&self, input: &InputState) -> bool {
        self.open
            || self.release.is_some_and(|button| input.button(button).held)
            || input.button(InputButton::Key(KeyCode::F3)).pressed
    }

    pub(crate) fn update(&mut self, ctx: &mut Context, settings: &mut GameSettings) -> bool {
        let input = ctx.input();
        if self
            .release
            .is_some_and(|button| !input.button(button).held)
        {
            self.release = None;
        }
        let pressed = |key| input.button(InputButton::Key(key)).pressed;
        if pressed(KeyCode::F3) {
            self.open = !self.open;
            self.capture = None;
            self.state.cancel();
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
        if pressed(KeyCode::Escape) {
            if self.capture.take().is_some() {
                self.status = "";
            } else {
                self.open = false;
            }
            self.state.cancel();
            return false;
        }
        if let Some(slot) = self.capture {
            let mut keys = input.pressed_buttons().filter_map(|button| match button {
                InputButton::Key(key) => Some(key),
                _ => None,
            });
            let key = keys.next().filter(|_| keys.next().is_none());
            drop(keys);
            if let Some(key) = key {
                let Some(name) = GameSettings::key_name(key) else {
                    self.status = "USE ARROWS / WASD / IJKL";
                    return false;
                };
                if settings
                    .keys
                    .iter()
                    .enumerate()
                    .any(|(index, id)| index != slot && id == name)
                {
                    self.status = "KEY ALREADY ASSIGNED";
                    return false;
                }
                settings.keys[slot] = name.into();
                settings.apply_controls(ctx);
                self.capture = None;
                self.release = Some(InputButton::Key(key));
                self.status = "";
                return true;
            }
            return false;
        }
        let labels = self.labels(settings);
        self.response = self.state.update(input, &Self::frame(input, &labels));
        match self.response.event {
            Some(UiEvent::Clicked(UiId(slot @ 0..=3))) => {
                self.capture = Some(slot as usize);
                self.status = "PRESS A KEY / ESC TO CANCEL";
            }
            Some(UiEvent::Clicked(FULLSCREEN)) => {
                settings.fullscreen = !settings.fullscreen;
                ctx.set_fullscreen(settings.fullscreen);
                return true;
            }
            Some(UiEvent::Clicked(RESET)) => {
                settings.keys = GameSettings::default().keys;
                settings.apply_controls(ctx);
                return true;
            }
            Some(UiEvent::Clicked(CLOSE)) => self.open = false,
            _ => {}
        }
        false
    }

    pub(crate) fn labels(&self, settings: &GameSettings) -> [String; 8] {
        let binding = |index: usize, title: &str| format!("{title}: {}", settings.keys[index]);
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
            if self.status.is_empty() {
                "SETTINGS".into()
            } else {
                self.status.into()
            },
        ]
    }

    pub(crate) fn frame<'a>(input: &InputState, labels: &'a [String; 8]) -> UiFrame<'a> {
        let viewport = logical_viewport(input.window_size(), input.scale_factor());
        let size = (viewport - Vec2::splat(16.0)).min(Vec2::new(340.0, 340.0));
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
        let column = UiColumn::new(panel, padding, padding * 0.5, 8);
        if let Some(rect) = column.row(0) {
            frame
                .items
                .push(UiItem::Text(centered_label(&labels[7], rect, 2.0)));
        }
        for (index, label) in labels[..7].iter().enumerate() {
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
