mod focus;
mod inventory;
pub(crate) mod layout;
mod minimap;
pub(crate) mod text_edit;
pub(crate) mod widgets;
pub use focus::{UiFocus, UiNavInput};
pub use inventory::InventoryGrid;
pub use minimap::{MinimapArea, MinimapMarker, MinimapView};

use crate::{InputButton, InputState, MouseButton, PhysicalSize, TextRun, Vec2};

/// Stable identifier for an interactive widget. IDs must be unique within a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UiId(pub u64);

/// Rectangle in logical pixels relative to the upper-left corner of a window.
#[derive(Clone, Copy, Debug)]
pub struct UiRect {
    pub position: Vec2,
    pub size: Vec2,
}

impl UiRect {
    pub(crate) fn is_visible(self) -> bool {
        self.position.is_finite()
            && self.size.is_finite()
            && self.size.cmpgt(Vec2::ZERO).all()
            && (self.position + self.size).is_finite()
    }

    /// Return the positive-area intersection in logical pixels.
    pub fn intersection(self, other: Self) -> Option<Self> {
        if !self.is_visible() || !other.is_visible() {
            return None;
        }
        let position = self.position.max(other.position);
        let end = (self.position + self.size).min(other.position + other.size);
        let result = Self {
            position,
            size: end - position,
        };
        result.is_visible().then_some(result)
    }

    /// Test the rectangle, excluding its right and bottom edges.
    pub fn contains(self, point: Vec2) -> bool {
        self.is_visible()
            && point.cmpge(self.position).all()
            && point.cmplt(self.position + self.size).all()
    }
}

/// A filled UI rectangle with a linear RGBA color.
#[derive(Clone, Copy, Debug)]
pub struct UiPanel {
    pub rect: UiRect,
    pub color: [f32; 4],
}

/// A button with a logical-pixel hit area and a text label.
#[derive(Clone, Copy, Debug)]
pub struct UiButton<'a> {
    pub id: UiId,
    pub rect: UiRect,
    pub label: TextRun<'a>,
    pub normal: [f32; 4],
    pub hovered: [f32; 4],
    pub pressed: [f32; 4],
}

/// Items draw in insertion order. Later buttons receive clicks first.
#[derive(Clone, Copy, Debug)]
pub enum UiItem<'a> {
    Panel(UiPanel),
    Text(TextRun<'a>),
    Button(UiButton<'a>),
}

#[derive(Default)]
pub struct UiFrame<'a> {
    pub items: Vec<UiItem<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiEvent {
    Clicked(UiId),
}

/// Pointer state and optional activation produced by a UI update.
#[derive(Clone, Copy, Debug, Default)]
pub struct UiResponse {
    pub hovered: Option<UiId>,
    pub pressed: Option<UiId>,
    pub event: Option<UiEvent>,
    /// The pointer belongs to the UI for this frame, including a capture release.
    pub captures_pointer: bool,
}

#[derive(Default)]
pub struct UiState {
    capture: Option<UiId>,
}

impl UiState {
    /// Clear pointer capture when removing or replacing the UI.
    pub fn cancel(&mut self) {
        self.capture = None;
    }

    /// Update once per variable frame. A press and a release in the same frame
    /// are ignored for activation because their order may be ambiguous.
    pub fn update(&mut self, input: &InputState, frame: &UiFrame<'_>) -> UiResponse {
        let had_capture = self.capture.is_some();
        if !input.is_focused() || input.lost_focus_this_frame() {
            self.cancel();
            return UiResponse {
                captures_pointer: had_capture,
                ..Default::default()
            };
        }

        let buttons = || {
            frame.items.iter().filter_map(|item| match item {
                UiItem::Button(button) if button.rect.is_visible() => Some(button),
                _ => None,
            })
        };
        let top_button = |position: crate::LogicalPosition<f64>| {
            let point = Vec2::new(position.x as f32, position.y as f32);
            buttons()
                .rev()
                .find(|button| button.rect.contains(point))
                .map(|button| button.id)
        };
        let hovered = input.cursor_position_logical().and_then(top_button);
        let (press, release) = input.left_pointer_edges();
        let pressed_at = press.and_then(top_button);
        if self
            .capture
            .is_some_and(|id| !buttons().any(|button| button.id == id))
        {
            self.cancel();
        }

        let left = input.button(InputButton::Mouse(MouseButton::Left));
        let event = if left.released || !left.held {
            let captured = self.capture.take();
            // Multiple edges make the final cursor position ambiguous.
            if left.released && !left.pressed {
                captured
                    .filter(|id| {
                        release.is_some_and(|position| {
                            let point = Vec2::new(position.x as f32, position.y as f32);
                            buttons().any(|button| button.id == *id && button.rect.contains(point))
                        })
                    })
                    .map(UiEvent::Clicked)
            } else {
                None
            }
        } else {
            if left.pressed {
                self.capture = pressed_at;
            }
            None
        };
        UiResponse {
            hovered,
            pressed: self.capture.filter(|id| Some(*id) == hovered),
            event,
            captures_pointer: had_capture || hovered.is_some() || pressed_at.is_some(),
        }
    }
}

/// Convert physical dimensions to the coordinate space used by the UI.
pub fn logical_viewport(size: PhysicalSize<u32>, scale: f64) -> Vec2 {
    if !scale.is_finite() || scale <= 0.0 {
        return Vec2::ZERO;
    }
    let logical = size.to_logical::<f64>(scale);
    let dimensions = Vec2::new(logical.width as f32, logical.height as f32);
    if dimensions.is_finite() {
        dimensions
    } else {
        Vec2::ZERO
    }
}

/// Equal-height rows with padding around the column and gaps between rows.
#[derive(Clone, Copy, Debug)]
pub struct UiColumn {
    rect: UiRect,
    padding: f32,
    gap: f32,
    rows: u32,
}

impl UiColumn {
    pub fn new(rect: UiRect, padding: f32, gap: f32, rows: u32) -> Self {
        Self {
            rect,
            padding,
            gap,
            rows,
        }
    }

    pub fn row(self, index: u32) -> Option<UiRect> {
        if index >= self.rows
            || !self.rect.is_visible()
            || !self.padding.is_finite()
            || self.padding < 0.0
            || !self.gap.is_finite()
            || self.gap < 0.0
        {
            return None;
        }
        let inner = self.rect.size - Vec2::splat(2.0 * self.padding);
        let height = (inner.y - self.gap * (self.rows - 1) as f32) / self.rows as f32;
        let rect = UiRect {
            position: self.rect.position
                + Vec2::splat(self.padding)
                + Vec2::Y * index as f32 * (height + self.gap),
            size: Vec2::new(inner.x, height),
        };
        rect.is_visible().then_some(rect)
    }
}

#[cfg(test)]
mod tests {
    use crate::PhysicalPosition;

    use super::*;

    const FIRST: UiId = UiId(1);
    const TOP: UiId = UiId(2);
    const LEFT: InputButton = InputButton::Mouse(MouseButton::Left);

    fn frame() -> UiFrame<'static> {
        let button = |id| {
            UiItem::Button(UiButton {
                id,
                rect: UiRect {
                    position: Vec2::splat(10.0),
                    size: Vec2::splat(20.0),
                },
                label: TextRun {
                    text: "OK",
                    position: Vec2::splat(12.0),
                    scale: 1.0,
                    color: [1.0; 4],
                },
                normal: [0.0; 4],
                hovered: [0.0; 4],
                pressed: [0.0; 4],
            })
        };
        UiFrame {
            items: vec![button(FIRST), button(TOP)],
        }
    }

    fn input() -> InputState {
        let mut input = InputState::new(vec![]);
        input.set_scale_factor(2.0);
        input.set_size(PhysicalSize::new(200, 300));
        input.set_focus(true);
        move_to(&mut input, 20.0);
        input
    }

    fn move_to(input: &mut InputState, x: f64) {
        input.set_cursor(Some(PhysicalPosition::new(x * 2.0, 40.0)));
    }

    #[test]
    fn layout_is_logical_and_reflows_after_resize() {
        let size = logical_viewport(PhysicalSize::new(200, 300), 2.0);
        assert_eq!(size, Vec2::new(100.0, 150.0));
        let build = |size| {
            UiColumn::new(
                UiRect {
                    position: Vec2::ZERO,
                    size,
                },
                10.0,
                10.0,
                2,
            )
        };
        let wide = build(size);
        let row = wide.row(1).unwrap();
        assert_eq!(row.position, Vec2::new(10.0, 80.0));
        assert_eq!(row.size, Vec2::new(80.0, 60.0));
        assert!(!row.contains(row.position + row.size));
        assert!(wide.row(2).is_none());
        let narrow = build(Vec2::new(60.0, 90.0)).row(1).unwrap();
        assert_eq!(narrow.size, Vec2::new(40.0, 30.0));
        assert!(build(Vec2::splat(15.0)).row(0).is_none());
    }

    #[test]
    fn top_button_captures_pointer_and_confirms_only_on_release_inside() {
        let frame = frame();
        let mut input = input();
        let mut state = UiState::default();
        input.set_button(LEFT, true);
        let pressed = state.update(&input, &frame);
        assert_eq!(pressed.pressed, Some(TOP));
        assert!(pressed.captures_pointer);
        assert_eq!(pressed.event, None);
        input.finish_frame();

        move_to(&mut input, 32.0);
        let outside = state.update(&input, &frame);
        assert!(outside.captures_pointer);
        assert_eq!(outside.pressed, None);

        move_to(&mut input, 20.0);
        input.set_button(LEFT, false);
        let released = state.update(&input, &frame);
        assert_eq!(released.event, Some(UiEvent::Clicked(TOP)));
        assert!(released.captures_pointer);

        input.finish_frame();
        input.set_button(LEFT, true);
        state.update(&input, &frame);
        input.finish_frame();
        move_to(&mut input, 32.0);
        input.set_button(LEFT, false);
        let released = state.update(&input, &frame);
        assert_eq!(released.event, None);
        assert!(released.captures_pointer);
    }

    #[test]
    fn focus_reset_removal_and_aggregated_click_cancel_activation() {
        let frame = frame();
        let mut input = input();
        let mut state = UiState::default();
        input.set_button(LEFT, true);
        input.set_button(LEFT, false);
        let short = state.update(&input, &frame);
        assert!(short.captures_pointer);
        assert_eq!(short.event, None);

        input.finish_frame();
        input.set_button(LEFT, true);
        state.update(&input, &frame);
        input.finish_frame();
        input.set_focus(false);
        input.set_focus(true);
        let refocused = state.update(&input, &frame);
        assert_eq!(refocused.event, None);
        assert!(refocused.captures_pointer);

        input.finish_frame();
        input.set_button(LEFT, true);
        state.update(&input, &frame);
        input.finish_frame();
        assert!(state.update(&input, &UiFrame::default()).captures_pointer);
        input.set_button(LEFT, false);
        assert_eq!(state.update(&input, &frame).event, None);
    }

    #[test]
    fn cursor_motion_after_a_button_edge_does_not_change_its_target() {
        let frame = frame();
        let mut input = input();
        let mut state = UiState::default();

        move_to(&mut input, 32.0);
        input.set_button(LEFT, true);
        move_to(&mut input, 20.0);
        let response = state.update(&input, &frame);
        assert_eq!(response.hovered, Some(TOP));
        assert_eq!(response.pressed, None);
        input.finish_frame();
        input.set_button(LEFT, false);
        assert_eq!(state.update(&input, &frame).event, None);

        input.finish_frame();
        input.set_button(LEFT, true);
        state.update(&input, &frame);
        input.finish_frame();
        move_to(&mut input, 32.0);
        input.set_button(LEFT, false);
        move_to(&mut input, 20.0);
        assert_eq!(state.update(&input, &frame).event, None);
    }
}
