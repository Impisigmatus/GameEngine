use crate::{InputButton, InputState, KeyCode, MouseButton, UiId, UiPanel, UiRect, Vec2};

use super::layout::{UiDrawItem, UiDrawList};

/// One interactive control. The caller owns its value and applies events.
#[derive(Clone, Copy, Debug)]
pub struct UiWidget {
    pub id: UiId,
    pub rect: UiRect,
    pub clip: Option<UiRect>,
    pub kind: UiWidgetKind,
    /// Set for controls hosted by the active dialog.
    pub modal: bool,
}

impl UiWidget {
    fn hit_rect(self) -> Option<UiRect> {
        if let Some(clip) = self.clip {
            self.rect.intersection(clip)
        } else {
            self.rect.is_visible().then_some(self.rect)
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub enum UiWidgetKind {
    #[default]
    Button,
    Checkbox {
        checked: bool,
    },
    /// Value is normalized to [0, 1]. Step controls keyboard adjustments.
    Slider {
        value: f32,
        step: f32,
    },
    TextEdit,
}

/// While a modal is present, only its controls are eligible for keyboard or pointer input.
#[derive(Clone, Copy, Debug)]
pub struct UiModal {
    pub id: UiId,
    pub dismiss_on_escape: bool,
}

#[derive(Default)]
pub struct UiWidgets<'a> {
    pub items: &'a [UiWidget],
    pub modal: Option<UiModal>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiWidgetEvent {
    Clicked(UiId),
    Toggled(UiId, bool),
    Changed(UiId, f32),
    Dismissed(UiId),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct UiWidgetResponse {
    pub focused: Option<UiId>,
    pub hovered: Option<UiId>,
    pub pressed: Option<UiId>,
    pub event: Option<UiWidgetEvent>,
    pub captures_pointer: bool,
}

#[derive(Default)]
pub struct UiWidgetState {
    focused: Option<UiId>,
    capture: Option<UiId>,
    modal: Option<UiId>,
    restore_focus: Option<UiId>,
}

impl UiWidgetState {
    pub fn focused(&self) -> Option<UiId> {
        self.focused
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Update in the variable frame. An empty order uses insertion order.
    /// Controls outside an explicit order still accept pointer input.
    pub fn update(
        &mut self,
        input: &InputState,
        widgets: &UiWidgets<'_>,
        order: &[UiId],
    ) -> UiWidgetResponse {
        let had_capture = self.capture.is_some();
        let modal = widgets.modal.map(|modal| modal.id);
        if self.modal != modal {
            self.capture = None;
            self.focused = match (self.modal, modal) {
                (None, Some(_)) => {
                    self.restore_focus = self.focused;
                    None
                }
                (Some(_), None) => self.restore_focus.take(),
                _ => None,
            };
            self.modal = modal;
        }
        let eligible = || {
            widgets
                .items
                .iter()
                .copied()
                .filter(|widget| widget.modal == modal.is_some() && widget.hit_rect().is_some())
        };
        let widget = |id| eligible().find(|widget| widget.id == id);
        let hit = |position: crate::LogicalPosition<f64>| {
            let point = Vec2::new(position.x as f32, position.y as f32);
            eligible()
                .rev()
                .find(|widget| widget.hit_rect().is_some_and(|rect| rect.contains(point)))
        };

        if self.focused.is_some_and(|id| widget(id).is_none()) {
            self.focused = None;
        }
        if self.capture.is_some_and(|id| widget(id).is_none()) {
            self.capture = None;
        }
        if !input.is_focused() || input.lost_focus_this_frame() {
            self.capture = None;
            return UiWidgetResponse {
                captures_pointer: had_capture || modal.is_some(),
                ..Default::default()
            };
        }

        let key = |code| input.button(InputButton::Key(code)).pressed;
        let (press, release) = input.left_pointer_edges();
        let pressed_at = press.and_then(hit);
        let hovered = input.cursor_position_logical().and_then(hit);
        let left = input.button(InputButton::Mouse(MouseButton::Left));
        let capture_at_start = self.capture;
        if left.pressed && !left.released {
            self.capture = pressed_at.map(|widget| widget.id);
            if let Some(control) = pressed_at {
                self.focused = Some(control.id);
            }
        }
        let previous_focus = self.focused;
        if key(KeyCode::Tab) || self.focused.is_none() {
            let mut ids = Vec::new();
            if order.is_empty() {
                ids.extend(eligible().map(|widget| widget.id));
            } else {
                for &id in order {
                    if widget(id).is_some() && !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            self.focused = next_focus(&ids, self.focused, input.modifiers().shift_key());
        }

        let event = if let Some(modal) = widgets.modal.filter(|modal| modal.dismiss_on_escape)
            && key(KeyCode::Escape)
        {
            self.capture = None;
            Some(UiWidgetEvent::Dismissed(modal.id))
        } else if left.released || !left.held {
            self.capture = None;
            if left.released && !left.pressed {
                capture_at_start.and_then(widget).and_then(|control| {
                    let position = release?;
                    if matches!(control.kind, UiWidgetKind::Slider { .. }) {
                        slider_value(control, position.x)
                    } else if hit(position).is_some_and(|hit| hit.id == control.id) {
                        activate(control)
                    } else {
                        None
                    }
                })
            } else if !left.pressed && previous_focus == self.focused && !key(KeyCode::Tab) {
                self.focused
                    .and_then(widget)
                    .and_then(|control| key_event(control, key))
            } else {
                None
            }
        } else {
            self.capture.and_then(widget).and_then(|control| {
                let position = if left.pressed {
                    press
                } else {
                    input.cursor_position_logical()
                }?;
                slider_value(control, position.x)
            })
        };

        UiWidgetResponse {
            focused: self.focused,
            hovered: hovered.map(|widget| widget.id),
            pressed: self.capture,
            event,
            captures_pointer: had_capture
                || hovered.is_some()
                || pressed_at.is_some()
                || modal.is_some(),
        }
    }
}

fn next_focus(ids: &[UiId], current: Option<UiId>, backward: bool) -> Option<UiId> {
    let index = ids.iter().position(|&id| Some(id) == current);
    if backward {
        index
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| ids.get(index))
            .or_else(|| ids.last())
            .copied()
    } else {
        index
            .and_then(|index| ids.get(index + 1))
            .or_else(|| ids.first())
            .copied()
    }
}

fn activate(control: UiWidget) -> Option<UiWidgetEvent> {
    match control.kind {
        UiWidgetKind::Button | UiWidgetKind::TextEdit => Some(UiWidgetEvent::Clicked(control.id)),
        UiWidgetKind::Checkbox { checked } => Some(UiWidgetEvent::Toggled(control.id, !checked)),
        UiWidgetKind::Slider { .. } => None,
    }
}

fn slider_value(control: UiWidget, x: f64) -> Option<UiWidgetEvent> {
    let UiWidgetKind::Slider { value, .. } = control.kind else {
        return None;
    };
    let next = ((x as f32 - control.rect.position.x) / control.rect.size.x).clamp(0.0, 1.0);
    (next.is_finite() && next != value).then_some(UiWidgetEvent::Changed(control.id, next))
}

fn key_event(control: UiWidget, key: impl Fn(KeyCode) -> bool) -> Option<UiWidgetEvent> {
    match control.kind {
        UiWidgetKind::Slider { value, step }
            if value.is_finite() && step.is_finite() && step > 0.0 =>
        {
            let direction = i8::from(key(KeyCode::ArrowRight)) - i8::from(key(KeyCode::ArrowLeft));
            let next = (value + f32::from(direction) * step).clamp(0.0, 1.0);
            (direction != 0 && next != value).then_some(UiWidgetEvent::Changed(control.id, next))
        }
        UiWidgetKind::Button | UiWidgetKind::Checkbox { .. }
            if key(KeyCode::Enter) || key(KeyCode::Space) =>
        {
            activate(control)
        }
        _ => None,
    }
}

/// Linear RGBA colors for reusable controls.
#[derive(Clone, Copy, Debug)]
pub struct UiTheme {
    pub panel: [f32; 4],
    pub control: [f32; 4],
    pub hovered: [f32; 4],
    pub pressed: [f32; 4],
    pub accent: [f32; 4],
    pub text: [f32; 4],
    pub focus: [f32; 4],
    pub scrim: [f32; 4],
}

impl Default for UiTheme {
    fn default() -> Self {
        Self {
            panel: [0.026, 0.042, 0.074, 1.0],
            control: [0.065, 0.104, 0.16, 1.0],
            hovered: [0.11, 0.18, 0.28, 1.0],
            pressed: [0.035, 0.07, 0.13, 1.0],
            accent: [0.24, 0.67, 0.88, 1.0],
            text: [0.88, 0.93, 1.0, 1.0],
            focus: [0.36, 0.78, 0.96, 1.0],
            scrim: [0.0, 0.0, 0.0, 0.68],
        }
    }
}

impl UiTheme {
    /// Append the clipped control background and value indicator. Labels may
    /// be drawn separately using the theme's text color.
    pub fn draw_widget(
        self,
        list: &mut UiDrawList<'_>,
        widget: UiWidget,
        response: UiWidgetResponse,
    ) {
        if widget.hit_rect().is_none() {
            return;
        }
        let mut panel = |rect: UiRect, color| {
            if rect.is_visible() {
                list.push(UiDrawItem::Panel(UiPanel { rect, color }), widget.clip);
            }
        };
        let color = if response.pressed == Some(widget.id) {
            self.pressed
        } else if response.hovered == Some(widget.id) {
            self.hovered
        } else {
            self.control
        };
        let mut rect = widget.rect;
        if response.focused == Some(widget.id) {
            panel(rect, self.focus);
            let edge = (rect.size.min_element() / 4.0).min(2.0);
            rect.position += Vec2::splat(edge);
            rect.size -= Vec2::splat(2.0 * edge);
        }
        panel(rect, color);
        match widget.kind {
            UiWidgetKind::Checkbox { checked } => {
                let size = rect.size.min_element().min(20.0) * 0.7;
                let position = rect.position + Vec2::new(size * 0.4, (rect.size.y - size) / 2.0);
                panel(
                    UiRect {
                        position,
                        size: Vec2::splat(size),
                    },
                    self.accent,
                );
                if !checked {
                    panel(
                        UiRect {
                            position: position + Vec2::splat(size * 0.15),
                            size: Vec2::splat(size * 0.7),
                        },
                        color,
                    );
                }
            }
            UiWidgetKind::Slider { value, .. } if value.is_finite() => {
                let size = Vec2::new(rect.size.x * value.clamp(0.0, 1.0), rect.size.y.min(4.0));
                panel(
                    UiRect {
                        position: rect.position + Vec2::Y * (rect.size.y - size.y),
                        size,
                    },
                    self.accent,
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PhysicalPosition, PhysicalSize};

    fn input() -> InputState {
        let mut input = InputState::new(vec![]);
        input.set_size(PhysicalSize::new(200, 200));
        input.set_focus(true);
        input
    }

    fn control(id: u64) -> UiWidget {
        UiWidget {
            id: UiId(id),
            rect: UiRect {
                position: Vec2::ZERO,
                size: Vec2::splat(30.0),
            },
            clip: None,
            kind: UiWidgetKind::Button,
            modal: false,
        }
    }

    #[test]
    fn modal_traps_pointer_and_restores_focus() {
        let mut input = input();
        let mut state = UiWidgetState::default();
        let items = [
            control(1),
            UiWidget {
                modal: true,
                ..control(2)
            },
        ];
        let mut widgets = UiWidgets {
            items: &items,
            modal: None,
        };
        assert_eq!(state.update(&input, &widgets, &[]).focused, Some(UiId(1)));
        widgets.modal = Some(UiModal {
            id: UiId(3),
            dismiss_on_escape: true,
        });
        assert_eq!(state.update(&input, &widgets, &[]).focused, Some(UiId(2)));
        input.set_button(InputButton::Key(KeyCode::Escape), true);
        let response = state.update(&input, &widgets, &[]);
        assert!(response.captures_pointer);
        assert_eq!(response.event, Some(UiWidgetEvent::Dismissed(UiId(3))));
        widgets.modal = None;
        assert_eq!(state.update(&input, &widgets, &[]).focused, Some(UiId(1)));
    }

    #[test]
    fn clipping_applies_to_hit_testing_and_focus_order() {
        let mut input = input();
        input.set_cursor(Some(PhysicalPosition::new(15.0, 15.0)));
        let items = [
            control(1),
            UiWidget {
                clip: Some(UiRect {
                    position: Vec2::ZERO,
                    size: Vec2::splat(8.0),
                }),
                ..control(2)
            },
            UiWidget {
                clip: Some(UiRect {
                    position: Vec2::splat(60.0),
                    size: Vec2::ONE,
                }),
                ..control(3)
            },
        ];
        let widgets = UiWidgets {
            items: &items,
            modal: None,
        };
        let mut state = UiWidgetState::default();
        let order = [UiId(3), UiId(2), UiId(1)];
        let initial = state.update(&input, &widgets, &order);
        assert_eq!(initial.focused, Some(UiId(2)));
        assert_eq!(initial.hovered, Some(UiId(1)));
        input.set_button(InputButton::Key(KeyCode::Tab), true);
        assert_eq!(
            state.update(&input, &widgets, &order).focused,
            Some(UiId(1))
        );
    }
}
