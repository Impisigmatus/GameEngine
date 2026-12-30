use std::net::SocketAddr;

use game_engine::{
    InputButton, InputState, KeyCode, UiButton, UiColumn, UiEvent, UiFocus, UiFrame, UiId, UiItem,
    UiPanel, UiRect, UiResponse, UiState, Vec2, logical_viewport,
};

use super::{hud::centered_label, navigation};

const CONNECT: UiId = UiId(10);
const CANCEL: UiId = UiId(11);
const MAX_ADDRESS_LEN: usize = 64;

pub(crate) struct ConnectUi {
    address: String,
    reconnect: bool,
    error: Option<&'static str>,
    state: UiState,
    focus: UiFocus,
    pub(crate) response: UiResponse,
}

pub(crate) enum ConnectAction {
    Connect(SocketAddr),
    Reconnect,
    Cancel,
}

impl Default for ConnectUi {
    fn default() -> Self {
        Self {
            address: "127.0.0.1:7777".into(),
            reconnect: false,
            error: None,
            state: UiState::default(),
            focus: UiFocus::default(),
            response: UiResponse::default(),
        }
    }
}

impl ConnectUi {
    pub(crate) fn reconnect() -> Self {
        Self {
            reconnect: true,
            ..Self::default()
        }
    }

    pub(crate) fn failed(&mut self, message: &'static str) {
        self.error = Some(message);
        self.state.cancel();
        self.response = UiResponse::default();
    }

    fn edit_address(&mut self, text: &str) {
        for c in text.chars() {
            if c == '\u{8}' {
                self.address.pop();
                self.error = None;
            } else if (c.is_ascii_hexdigit() || matches!(c, ':' | '.' | '[' | ']' | '%'))
                && self.address.len() < MAX_ADDRESS_LEN
            {
                self.address.push(c);
                self.error = None;
            }
        }
    }

    pub(crate) fn update(&mut self, input: &InputState, connecting: bool) -> Option<ConnectAction> {
        if !connecting && !self.reconnect {
            self.edit_address(input.text());
        }
        let mut state = std::mem::take(&mut self.state);
        let mut focus = std::mem::take(&mut self.focus);
        let frame = self.frame(input, connecting);
        let mut response = state.update(input, &frame);
        navigation::handle(&mut focus, input, &frame, &mut response);
        self.focus = focus;
        self.state = state;
        self.response = response;

        let pressed = |key| input.button(InputButton::Key(key)).pressed;
        if pressed(KeyCode::Escape)
            || input.action(navigation::BACK).pressed
            || response.event == Some(UiEvent::Clicked(CANCEL))
        {
            return Some(ConnectAction::Cancel);
        }
        if !connecting
            && (pressed(KeyCode::Enter) || response.event == Some(UiEvent::Clicked(CONNECT)))
        {
            if self.reconnect {
                self.error = None;
                self.state.cancel();
                return Some(ConnectAction::Reconnect);
            }
            match self.address.parse() {
                Ok(address) => {
                    self.error = None;
                    self.state.cancel();
                    return Some(ConnectAction::Connect(address));
                }
                Err(_) => self.failed("INVALID ADDRESS. USE IP:PORT"),
            }
        }
        None
    }

    pub(crate) fn frame(&self, input: &InputState, connecting: bool) -> UiFrame<'_> {
        let viewport = logical_viewport(input.window_size(), input.scale_factor());
        let size = (viewport - Vec2::splat(16.0)).min(Vec2::new(480.0, 256.0));
        let mut frame = UiFrame::default();
        if !size.cmpgt(Vec2::ZERO).all() {
            return frame;
        }
        let panel = UiRect {
            position: (viewport - size) * 0.5,
            size,
        };
        let padding = (size.min_element() / 8.0).min(16.0);
        let column = UiColumn::new(panel, padding, (padding * 0.65).min(10.0), 5);
        for (rect, color) in [
            (
                UiRect {
                    position: Vec2::ZERO,
                    size: viewport,
                },
                [0.005, 0.010, 0.020, 0.62],
            ),
            (panel, [0.018, 0.035, 0.065, 0.96]),
        ] {
            frame.items.push(UiItem::Panel(UiPanel { rect, color }));
        }
        for (row, label) in [
            (
                0,
                if self.reconnect {
                    "CONNECTION LOST"
                } else {
                    "SERVER ADDRESS"
                },
            ),
            (
                1,
                if self.reconnect {
                    "RETURN TO THE SAME ROOM"
                } else if self.address.is_empty() {
                    "IP:PORT"
                } else {
                    &self.address
                },
            ),
            (
                2,
                if connecting {
                    "CONNECTING..."
                } else {
                    self.error.unwrap_or(if self.reconnect {
                        "CHOOSE RECONNECT OR CANCEL"
                    } else {
                        "ENTER AN IP ADDRESS AND PORT"
                    })
                },
            ),
        ] {
            if let Some(rect) = column.row(row) {
                if row == 1 {
                    frame.items.push(UiItem::Panel(UiPanel {
                        rect,
                        color: [0.040, 0.090, 0.165, 1.0],
                    }));
                }
                frame
                    .items
                    .push(UiItem::Text(centered_label(label, rect, 2.0)));
            }
        }
        for (row, id, label) in [
            (
                3,
                CONNECT,
                if self.reconnect {
                    "RECONNECT"
                } else {
                    "CONNECT"
                },
            ),
            (4, CANCEL, "CANCEL"),
        ] {
            if (id == CANCEL || !connecting)
                && let Some(rect) = column.row(row)
            {
                frame.items.push(UiItem::Button(UiButton {
                    id,
                    rect,
                    label: centered_label(label, rect, 2.0),
                    normal: [0.040, 0.090, 0.165, 1.0],
                    hovered: [0.08, 0.19, 0.32, 1.0],
                    pressed: [0.025, 0.065, 0.125, 1.0],
                }));
            }
        }
        navigation::outline(&self.focus, &mut frame);
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_edits_keep_order_and_support_ipv6() {
        let mut ui = ConnectUi::default();
        ui.edit_address(&"\u{8}".repeat(ui.address.len()));
        ui.edit_address("[::2\u{8}1]:7777");
        assert_eq!(
            ui.address.parse::<SocketAddr>().unwrap(),
            "[::1]:7777".parse().unwrap()
        );
        ui.edit_address(&"1".repeat(MAX_ADDRESS_LEN));
        assert_eq!(ui.address.len(), MAX_ADDRESS_LEN);
        assert!(ui.address.parse::<SocketAddr>().is_err());
    }
}
