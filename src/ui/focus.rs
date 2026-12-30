use crate::{UiFrame, UiId, UiItem, UiPanel, UiRect, Vec2};

/// Navigation edges for one UI update. The caller maps keyboard or controller
/// actions to these edges and controls any repeat timing.
#[derive(Clone, Copy, Debug, Default)]
pub struct UiNavInput {
    pub previous: bool,
    pub next: bool,
    pub activate: bool,
}

/// Tracks button focus without changing pointer capture.
#[derive(Default)]
pub struct UiFocus {
    focused: Option<UiId>,
}

impl UiFocus {
    /// The currently focused button, if any.
    pub fn focused(&self) -> Option<UiId> {
        self.focused
    }

    /// Clear focus when replacing a menu or leaving its input context.
    pub fn clear(&mut self) {
        self.focused = None;
    }

    /// Navigate visible buttons in frame order, wrapping at either end.
    ///
    /// Call once per variable update while the window has focus. Pass default
    /// input on the first update to select an initial button. An activation is
    /// returned only when focus was already on an eligible button; if that
    /// button disappears, focus recovers without activating a replacement.
    pub fn update(&mut self, frame: &UiFrame<'_>, input: UiNavInput) -> Option<UiId> {
        self.navigate(
            frame.items.iter().filter_map(|item| match item {
                UiItem::Button(button) if button.rect.is_visible() => Some(button.id),
                _ => None,
            }),
            input,
        )
    }

    /// Navigate an explicit subset of visible buttons in the supplied order.
    /// Use unique IDs. IDs absent from the current frame are skipped.
    pub fn update_ordered(
        &mut self,
        frame: &UiFrame<'_>,
        order: &[UiId],
        input: UiNavInput,
    ) -> Option<UiId> {
        self.navigate(
            order.iter().copied().filter(|id| {
                frame.items.iter().any(|item| {
                    matches!(item, UiItem::Button(button) if button.id == *id && button.rect.is_visible())
                })
            }),
            input,
        )
    }

    fn navigate(
        &mut self,
        buttons: impl DoubleEndedIterator<Item = UiId> + Clone,
        input: UiNavInput,
    ) -> Option<UiId> {
        let current = self.focused;
        let first = buttons.clone().next();
        let backward = input.previous && !input.next;
        let has_focus = current.is_some_and(|id| buttons.clone().any(|button| button == id));
        if !has_focus {
            self.focused = if backward { buttons.last() } else { first };
            return None;
        }
        if backward {
            self.focused = buttons
                .clone()
                .take_while(|id| Some(*id) != current)
                .last()
                .or_else(|| buttons.last());
        } else if input.next && !input.previous {
            self.focused = buttons
                .skip_while(|id| Some(*id) != current)
                .nth(1)
                .or(first);
        }
        input.activate.then_some(self.focused).flatten()
    }

    /// Append an inset outline to the focused button. The outline is visual
    /// only and leaves mouse hit testing to [`super::UiState`].
    pub fn draw(&self, frame: &mut UiFrame<'_>, color: [f32; 4]) {
        let Some(rect) = frame.items.iter().find_map(|item| match item {
            UiItem::Button(button)
                if Some(button.id) == self.focused && button.rect.is_visible() =>
            {
                Some(button.rect)
            }
            _ => None,
        }) else {
            return;
        };
        let thickness = 2.0_f32.min(rect.size.min_element() / 4.0);
        let horizontal = Vec2::new(rect.size.x, thickness);
        let vertical = Vec2::new(thickness, rect.size.y - 2.0 * thickness);
        let left = rect.position + Vec2::new(0.0, thickness);
        for (position, size) in [
            (rect.position, horizontal),
            (
                rect.position + Vec2::new(0.0, rect.size.y - thickness),
                horizontal,
            ),
            (left, vertical),
            (left + Vec2::new(rect.size.x - thickness, 0.0), vertical),
        ] {
            frame.items.push(UiItem::Panel(UiPanel {
                rect: UiRect { position, size },
                color,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TextRun, UiButton};

    fn button(id: u64, size: Vec2) -> UiItem<'static> {
        UiItem::Button(UiButton {
            id: UiId(id),
            rect: UiRect {
                position: Vec2::ZERO,
                size,
            },
            label: TextRun {
                text: "",
                position: Vec2::ZERO,
                scale: 1.0,
                color: [1.0; 4],
            },
            normal: [0.0; 4],
            hovered: [0.0; 4],
            pressed: [0.0; 4],
        })
    }

    #[test]
    fn wraps_visible_buttons_and_recovers_without_activating_replacement() {
        let mut frame = UiFrame {
            items: vec![
                button(0, Vec2::ONE),
                button(1, Vec2::ZERO),
                button(2, Vec2::ONE),
            ],
        };
        let mut focus = UiFocus::default();
        assert_eq!(focus.update(&frame, UiNavInput::default()), None);
        let previous = UiNavInput {
            previous: true,
            activate: true,
            ..Default::default()
        };
        let next = UiNavInput {
            next: true,
            activate: true,
            ..Default::default()
        };
        assert_eq!(focus.update(&frame, previous), Some(UiId(2)));
        assert_eq!(focus.update(&frame, next), Some(UiId(0)));
        frame.items.remove(0);
        assert_eq!(focus.update(&frame, next), None);
        assert_eq!(focus.focused(), Some(UiId(2)));
        frame.items.clear();
        assert_eq!(focus.update(&frame, next), None);
        assert_eq!(focus.focused(), None);
    }

    #[test]
    fn respects_explicit_order_and_draws_without_adding_buttons() {
        let mut frame = UiFrame {
            items: (0..3).map(|id| button(id, Vec2::splat(8.0))).collect(),
        };
        let order = [UiId(9), UiId(2), UiId(0)];
        let mut focus = UiFocus::default();
        focus.update_ordered(&frame, &order, UiNavInput::default());
        assert_eq!(focus.focused(), Some(UiId(2)));
        focus.draw(&mut frame, [1.0; 4]);
        assert_eq!(frame.items.len(), 7);
        assert!(
            frame.items[3..]
                .iter()
                .all(|item| matches!(item, UiItem::Panel(_)))
        );
        let next = UiNavInput {
            next: true,
            activate: true,
            ..Default::default()
        };
        assert_eq!(focus.update_ordered(&frame, &order, next), Some(UiId(0)));
        focus.clear();
        assert_eq!(focus.focused(), None);
    }
}
