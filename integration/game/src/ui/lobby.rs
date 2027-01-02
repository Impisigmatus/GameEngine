use game_engine::{
    InputButton, InputState, KeyCode, UiButton, UiColumn, UiEvent, UiFocus, UiFrame, UiId, UiItem,
    UiPanel, UiRect, UiResponse, UiState, Vec2, logical_viewport,
};

use crate::{
    multiplayer::network::{
        LobbyView,
        protocol::{LobbyCommand, lobby_command::Action},
    },
    ui::{hud::centered_label, navigation},
};

const ROOMS_PER_PAGE: usize = 5;
const ROOM_WIDGET_BASE: u64 = 32;
const SAVE_CODE_LEN: usize = 32;

#[derive(Default)]
pub(crate) struct LobbyUi {
    view: Option<LobbyView>,
    page: usize,
    error: Option<String>,
    pointer: UiState,
    focus: UiFocus,
    restore_code: Option<String>,
    pub(crate) response: UiResponse,
}

enum Click {
    Command(LobbyCommand),
    Previous,
    Next,
    Quit,
    OpenRestore,
    SubmitRestore,
    CancelRestore,
}

struct Row {
    label: String,
    button: Option<(UiId, Click)>,
}

pub(crate) struct LobbyScreen(Vec<Row>);

impl LobbyUi {
    pub(crate) fn draw_focus(&self, frame: &mut UiFrame<'_>) {
        navigation::outline(&self.focus, frame);
    }

    pub(crate) fn membership(&self) -> u64 {
        self.view.as_ref().map_or(0, |view| view.membership)
    }

    pub(crate) fn save_code(&self) -> Option<&str> {
        self.view
            .as_ref()
            .map(|view| view.state.save_code.as_str())
            .filter(|code| !code.is_empty())
    }

    pub(crate) fn playing(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.state.playing)
    }

    pub(crate) fn refresh(&mut self, view: LobbyView) {
        if self.membership() != view.membership || self.playing() != view.state.playing {
            self.error = None;
            self.page = 0;
            self.restore_code = None;
            self.pointer.cancel();
            self.focus.clear();
        }
        let last = view.state.rooms.len().saturating_sub(1) / ROOMS_PER_PAGE;
        self.page = self.page.min(last);
        self.view = Some(view);
    }

    pub(crate) fn error(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
    }

    pub(crate) fn disconnected(&mut self) {
        self.view = None;
        self.restore_code = None;
        self.pointer.cancel();
        self.focus.clear();
        self.error("SERVER DISCONNECTED");
    }

    pub(crate) fn update(
        &mut self,
        input: &InputState,
        player: Option<u64>,
    ) -> (Option<LobbyCommand>, bool) {
        if let Some(code) = &mut self.restore_code {
            for character in input.text().chars() {
                if character == '\u{8}' {
                    code.pop();
                    self.error = None;
                } else if character.is_ascii_hexdigit() && code.len() < SAVE_CODE_LEN {
                    code.push(character.to_ascii_uppercase());
                    self.error = None;
                }
            }
            if input.button(InputButton::Key(KeyCode::Escape)).pressed
                || input.action(navigation::BACK).pressed
            {
                self.restore_code = None;
                self.error = None;
                self.pointer.cancel();
                self.response = UiResponse::default();
                return (None, false);
            }
            if input.button(InputButton::Key(KeyCode::Enter)).pressed {
                return (self.restore_command(), false);
            }
        }
        let screen = self.screen(player);
        let frame = screen.frame(input);
        self.response = self.pointer.update(input, &frame);
        navigation::handle(&mut self.focus, input, &frame, &mut self.response);
        let Some(UiEvent::Clicked(id)) = self.response.event else {
            return (None, false);
        };
        match screen
            .0
            .iter()
            .find_map(|row| row.button.as_ref().filter(|(button, _)| *button == id))
        {
            Some((_, Click::Command(command))) => {
                self.error = None;
                (Some(command.clone()), false)
            }
            Some((_, Click::Previous)) => {
                self.page = self.page.saturating_sub(1);
                (None, false)
            }
            Some((_, Click::Next)) => {
                self.page += 1;
                (None, false)
            }
            Some((_, Click::Quit)) => (None, true),
            Some((_, Click::OpenRestore)) => {
                self.restore_code = Some(String::new());
                self.error = None;
                self.pointer.cancel();
                (None, false)
            }
            Some((_, Click::SubmitRestore)) => (self.restore_command(), false),
            Some((_, Click::CancelRestore)) => {
                self.restore_code = None;
                self.error = None;
                self.pointer.cancel();
                (None, false)
            }
            None => (None, false),
        }
    }

    fn restore_command(&mut self) -> Option<LobbyCommand> {
        let save_code = self.restore_code.as_ref()?;
        if save_code.len() != SAVE_CODE_LEN {
            self.error("ENTER THE 32 CHARACTER SAVE CODE");
            return None;
        }
        self.error = None;
        Some(LobbyCommand {
            action: Action::Restore as i32,
            save_code: save_code.clone(),
            ..LobbyCommand::default()
        })
    }

    pub(crate) fn screen(&self, player: Option<u64>) -> LobbyScreen {
        let mut screen = LobbyScreen(Vec::new());
        if let Some(code) = &self.restore_code {
            screen.text("RESTORE SAVED GAME");
            screen.text(if code.is_empty() {
                "TYPE SAVE CODE"
            } else {
                code
            });
            screen.button(10, "RESTORE", Click::SubmitRestore);
            screen.button(11, "CANCEL", Click::CancelRestore);
        } else if let Some(view) = &self.view {
            let state = &view.state;
            if state.room_id == 0 {
                screen.text("MULTIPLAYER LOBBY");
                screen.command(1, "CREATE ROOM", Action::Create);
                screen.button(9, "RESTORE SAVE", Click::OpenRestore);
                screen.character(state.character);
                let first = self.page * ROOMS_PER_PAGE;
                if state.rooms.is_empty() {
                    screen.text("NO ROOMS YET");
                }
                for room in state.rooms.iter().skip(first).take(ROOMS_PER_PAGE) {
                    let status = if room.playing { "PLAYING" } else { "WAITING" };
                    screen.button(
                        ROOM_WIDGET_BASE.wrapping_add(room.id),
                        format!(
                            "JOIN ROOM {} / {} OF 16 / {status}",
                            room.id, room.player_count
                        ),
                        Click::Command(LobbyCommand {
                            action: Action::Join as i32,
                            room_id: room.id,
                            ..LobbyCommand::default()
                        }),
                    );
                }
                if self.page > 0 {
                    screen.button(6, "PREVIOUS ROOMS", Click::Previous);
                }
                if first + ROOMS_PER_PAGE < state.rooms.len() {
                    screen.button(7, "MORE ROOMS", Click::Next);
                }
            } else {
                screen.text(format!("ROOM {}", state.room_id));
                if let Some(code) = self.save_code() {
                    screen.text(format!("SAVE CODE {code}"));
                }
                screen.character(state.character);
                let ready = state
                    .members
                    .iter()
                    .any(|member| Some(member.player_id) == player && member.ready);
                screen.button(
                    3,
                    if ready { "CANCEL READY" } else { "READY" },
                    Click::Command(LobbyCommand {
                        action: Action::Ready as i32,
                        ready: !ready,
                        ..LobbyCommand::default()
                    }),
                );
                if Some(state.host_id) == player {
                    if state.members.iter().all(|member| member.ready) {
                        screen.command(4, "START GAME", Action::Start);
                    } else {
                        screen.text("WAITING FOR ALL PLAYERS TO BE READY");
                    }
                } else {
                    screen.text("WAITING FOR HOST TO START");
                }
                screen.command(5, "LEAVE ROOM", Action::Leave);
                let status: Vec<_> = state
                    .members
                    .iter()
                    .map(|member| {
                        let name = if Some(member.player_id) == player {
                            "YOU".into()
                        } else {
                            format!("PLAYER {}", member.player_id)
                        };
                        let host = if member.player_id == state.host_id {
                            " / HOST"
                        } else {
                            ""
                        };
                        let ready = if member.ready { "READY" } else { "WAITING" };
                        format!(
                            "{name}{host} / {} / {ready}",
                            character_name(member.character)
                        )
                    })
                    .collect();
                for status in status {
                    screen.text(status);
                }
            }
        } else {
            screen.text("MULTIPLAYER LOBBY");
            if self.error.is_none() {
                screen.text("CONNECTING");
            }
        }
        if let Some(error) = &self.error {
            screen.text(error.to_ascii_uppercase());
        }
        screen.button(8, "QUIT", Click::Quit);
        screen
    }
}

fn character_name(id: u32) -> &'static str {
    if id == 1 { "VIOLET" } else { "AMBER" }
}

impl LobbyScreen {
    fn text(&mut self, label: impl Into<String>) {
        self.0.push(Row {
            label: label.into(),
            button: None,
        });
    }

    fn button(&mut self, id: u64, label: impl Into<String>, click: Click) {
        self.0.push(Row {
            label: label.into(),
            button: Some((UiId(id), click)),
        });
    }

    fn command(&mut self, id: u64, label: &str, action: Action) {
        self.button(
            id,
            label,
            Click::Command(LobbyCommand {
                action: action as i32,
                ..LobbyCommand::default()
            }),
        );
    }

    fn character(&mut self, current: u32) {
        self.button(
            2,
            format!("CHARACTER {} / CLICK TO CHANGE", character_name(current)),
            Click::Command(LobbyCommand {
                action: Action::Select as i32,
                character: u32::from(current == 0),
                ..LobbyCommand::default()
            }),
        );
    }

    pub(crate) fn frame(&self, input: &InputState) -> UiFrame<'_> {
        let viewport = logical_viewport(input.window_size(), input.scale_factor());
        let size =
            (viewport - Vec2::splat(16.0)).min(Vec2::new(500.0, self.0.len() as f32 * 38.0 + 24.0));
        if !size.cmpgt(Vec2::ZERO).all() {
            return UiFrame::default();
        }
        let rect = UiRect {
            position: (viewport - size) * 0.5,
            size,
        };
        let column = UiColumn::new(rect, 12.0, 4.0, self.0.len() as u32);
        let mut frame = UiFrame {
            items: vec![UiItem::Panel(UiPanel {
                rect,
                color: [0.018, 0.035, 0.065, 0.97],
            })],
        };
        for (index, row) in self.0.iter().enumerate() {
            if let Some(rect) = column.row(index as u32) {
                let label = centered_label(&row.label, rect, 2.0);
                if let Some((id, _)) = &row.button {
                    frame.items.push(UiItem::Button(UiButton {
                        id: *id,
                        rect,
                        label,
                        normal: [0.040, 0.090, 0.165, 1.0],
                        hovered: [0.08, 0.19, 0.32, 1.0],
                        pressed: [0.025, 0.065, 0.125, 1.0],
                    }));
                } else {
                    frame.items.push(UiItem::Text(label));
                }
            }
        }
        frame
    }
}
