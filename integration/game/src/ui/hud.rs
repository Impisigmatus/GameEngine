use game_engine::{
    InputButton, InputState, KeyCode, TextRun, UiButton, UiColumn, UiEvent, UiFocus, UiFrame, UiId,
    UiItem, UiPanel, UiRect, UiResponse, UiState, Vec2, logical_viewport,
};

use super::navigation;

const RESUME: UiId = UiId(1);
const QUIT: UiId = UiId(2);
const LEAVE_ROOM: UiId = UiId(3);
const CONNECT: UiId = UiId(4);
const PANEL_COLOR: [f32; 4] = [0.018, 0.035, 0.065, 0.93];

#[derive(Default)]
pub(crate) struct DemoUi {
    pub(crate) menu_open: bool,
    state: UiState,
    focus: UiFocus,
    response: UiResponse,
}

#[derive(Default)]
pub(crate) struct MenuUpdate {
    pub(crate) blocks_gameplay: bool,
    pub(crate) quit: bool,
    pub(crate) connect: bool,
    pub(crate) leave_room: bool,
}

impl DemoUi {
    pub(crate) fn update(&mut self, input: &InputState, online: bool) -> MenuUpdate {
        let was_open = self.menu_open;
        if input.button(InputButton::Key(KeyCode::Escape)).pressed
            || input.action(navigation::MENU).pressed
            || (self.menu_open && input.action(navigation::BACK).pressed)
        {
            self.menu_open = !self.menu_open;
            self.state.cancel();
            self.focus.clear();
        }
        let mut quit = false;
        let mut leave_room = false;
        let mut connect = false;
        self.response = UiResponse::default();
        if self.menu_open {
            let frame = menu(viewport(input), online, None);
            self.response = self.state.update(input, &frame);
            navigation::handle(&mut self.focus, input, &frame, &mut self.response);
            match self.response.event {
                Some(UiEvent::Clicked(RESUME)) => {
                    self.menu_open = false;
                    self.state.cancel();
                }
                Some(UiEvent::Clicked(QUIT)) => quit = true,
                Some(UiEvent::Clicked(CONNECT)) => {
                    self.state.cancel();
                    connect = true;
                }
                Some(UiEvent::Clicked(LEAVE_ROOM)) => {
                    self.menu_open = false;
                    self.state.cancel();
                    leave_room = true;
                }
                _ => {}
            }
        }
        MenuUpdate {
            blocks_gameplay: was_open || self.menu_open || self.response.captures_pointer,
            quit,
            connect,
            leave_room,
        }
    }

    pub(crate) fn frame<'a>(
        &self,
        input: &InputState,
        hud: &'a str,
        online: bool,
        save_code: Option<&'a str>,
    ) -> UiFrame<'a> {
        let viewport = viewport(input);
        let mut frame = UiFrame::default();
        let size = (viewport - Vec2::splat(16.0)).min(Vec2::new(440.0, 60.0));
        if size.cmpgt(Vec2::splat(12.0)).all() {
            let rect = UiRect {
                position: Vec2::splat(8.0),
                size,
            };
            let lines = hud.lines().count().max(1) as f32;
            let columns = hud.lines().map(str::len).max().unwrap_or(1).max(1) as f32;
            let scale = ((size.x - 12.0) / (columns * 6.0))
                .min((size.y - 12.0) / (lines * 8.0))
                .min(1.7);
            frame.items.push(UiItem::Panel(UiPanel {
                rect,
                color: PANEL_COLOR,
            }));
            frame.items.push(UiItem::Text(label(
                hud,
                rect.position + Vec2::splat(6.0),
                scale,
            )));
        }

        if self.menu_open {
            frame.items.extend(menu(viewport, online, save_code).items);
            navigation::outline(&self.focus, &mut frame);
        }
        frame
    }

    pub(crate) fn response(&self) -> UiResponse {
        self.response
    }
}

fn viewport(input: &InputState) -> Vec2 {
    logical_viewport(input.window_size(), input.scale_factor())
}

fn label(text: &str, position: Vec2, scale: f32) -> TextRun<'_> {
    TextRun {
        text,
        position,
        scale,
        color: [0.90, 0.94, 1.0, 1.0],
    }
}

pub(crate) fn centered_label(text: &str, rect: UiRect, max_scale: f32) -> TextRun<'_> {
    let dots = Vec2::new((text.len() * 6 - 1) as f32, 7.0);
    let scale = (rect.size / dots * 0.78).min_element().min(max_scale);
    label(
        text,
        rect.position + (rect.size - dots * scale) * 0.5,
        scale,
    )
}

fn menu(viewport: Vec2, online: bool, save_code: Option<&str>) -> UiFrame<'_> {
    let mut frame = UiFrame::default();
    let size = (viewport - Vec2::splat(16.0)).min(Vec2::new(280.0, 232.0));
    if !size.cmpgt(Vec2::ZERO).all() {
        return frame;
    }
    let rect = UiRect {
        position: (viewport - size) * 0.5,
        size,
    };
    let padding = (size.min_element() / 8.0).min(16.0);
    let column = UiColumn::new(rect, padding, (padding * 0.65).min(10.0), 4);
    frame.items.push(UiItem::Panel(UiPanel {
        rect: UiRect {
            position: Vec2::ZERO,
            size: viewport,
        },
        color: [0.005, 0.010, 0.020, 0.62],
    }));
    frame.items.push(UiItem::Panel(UiPanel {
        rect,
        color: PANEL_COLOR,
    }));
    if let Some(title) = column.row(0) {
        if let Some(code) = save_code {
            let half = UiRect {
                size: title.size * Vec2::new(1.0, 0.5),
                ..title
            };
            let bottom = UiRect {
                position: half.position + Vec2::Y * half.size.y,
                ..half
            };
            frame
                .items
                .push(UiItem::Text(centered_label("PRIVATE SAVE CODE", half, 1.5)));
            frame
                .items
                .push(UiItem::Text(centered_label(code, bottom, 1.5)));
        } else {
            frame
                .items
                .push(UiItem::Text(centered_label("GAME MENU", title, 2.4)));
        }
    }
    let buttons: &[(UiId, &str)] = if online {
        &[
            (RESUME, "RESUME"),
            (LEAVE_ROOM, "LEAVE ROOM"),
            (QUIT, "QUIT"),
        ]
    } else {
        &[(RESUME, "RESUME"), (CONNECT, "CONNECT"), (QUIT, "QUIT")]
    };
    for (index, &(id, text)) in buttons.iter().enumerate() {
        let row = index as u32 + 1;
        if let Some(rect) = column.row(row) {
            frame.items.push(UiItem::Button(UiButton {
                id,
                rect,
                label: centered_label(text, rect, 2.0),
                normal: [0.040, 0.090, 0.165, 1.0],
                hovered: [0.08, 0.19, 0.32, 1.0],
                pressed: [0.025, 0.065, 0.125, 1.0],
            }));
        }
    }
    frame
}
