use crate::{
    InputButton, InputState, KeyCode, TextRun, UiButton, UiEvent, UiFrame, UiId, UiItem, UiRect,
    UiResponse, UiState, Vec2,
};

/// A mouse and keyboard cursor for a grid of inventory slots.
#[derive(Default)]
pub struct InventoryGrid {
    cursor: usize,
    pointer: UiState,
}

impl InventoryGrid {
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn cancel(&mut self) {
        self.pointer.cancel();
    }

    /// Return the activated slot and the pointer response for rendering.
    pub fn update(
        &mut self,
        input: &InputState,
        frame: &UiFrame<'_>,
        columns: usize,
        slots: usize,
    ) -> (Option<usize>, UiResponse) {
        let response = self.pointer.update(input, frame);
        if slots == 0 || columns == 0 || !input.is_focused() || input.lost_focus_this_frame() {
            return (None, response);
        }
        let pressed = |key| input.button(InputButton::Key(key)).pressed;
        self.cursor = self.cursor.min(slots - 1);
        let cursor = self.cursor;
        self.cursor = if pressed(KeyCode::ArrowLeft) {
            cursor.saturating_sub(1)
        } else if pressed(KeyCode::ArrowRight) {
            cursor.saturating_add(1).min(slots - 1)
        } else if pressed(KeyCode::ArrowUp) {
            cursor.checked_sub(columns).unwrap_or(cursor)
        } else if pressed(KeyCode::ArrowDown) {
            cursor
                .checked_add(columns)
                .filter(|next| *next < slots)
                .unwrap_or(cursor)
        } else {
            cursor
        };
        if let Some(UiEvent::Clicked(UiId(id))) = response.event
            && let Ok(index) = usize::try_from(id)
            && index < slots
        {
            self.cursor = index;
            return (Some(index), response);
        }
        (pressed(KeyCode::Enter).then_some(self.cursor), response)
    }

    /// Append slot buttons. Labels include the game-defined name and quantity.
    /// This grid uses IDs starting at zero in the supplied frame.
    pub fn draw<'a>(
        &self,
        frame: &mut UiFrame<'a>,
        bounds: UiRect,
        columns: usize,
        labels: &'a [String],
        selected: Option<usize>,
    ) {
        if columns == 0 || labels.is_empty() || !bounds.is_visible() {
            return;
        }
        let rows = labels.len().div_ceil(columns);
        let cell = bounds.size / Vec2::new(columns as f32, rows as f32);
        for (index, label) in labels.iter().enumerate() {
            let rect = UiRect {
                position: bounds.position
                    + cell * Vec2::new((index % columns) as f32, (index / columns) as f32),
                size: (cell - Vec2::splat(4.0)).max(Vec2::ZERO),
            };
            let scale = ((rect.size.x - 8.0) / (6.0 * label.chars().count().max(1) as f32))
                .min(rect.size.y / 9.0)
                .clamp(0.0, 2.0);
            let normal = if Some(index) == selected {
                [0.26, 0.19, 0.04, 1.0]
            } else if index == self.cursor {
                [0.07, 0.18, 0.28, 1.0]
            } else {
                [0.04, 0.09, 0.16, 1.0]
            };
            frame.items.push(UiItem::Button(UiButton {
                id: UiId(index as u64),
                rect,
                label: TextRun {
                    text: label,
                    position: rect.position + Vec2::new(4.0, (rect.size.y - 7.0 * scale) * 0.5),
                    scale,
                    color: [1.0; 4],
                },
                normal,
                hovered: [0.10, 0.24, 0.35, 1.0],
                pressed: [0.04, 0.11, 0.2, 1.0],
            }));
        }
    }
}
