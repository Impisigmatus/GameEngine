use std::collections::{HashMap, HashSet};

pub use winit::{
    dpi::{LogicalPosition, PhysicalPosition, PhysicalSize},
    event::MouseButton,
    keyboard::KeyCode,
};

/// A physical keyboard key or mouse button.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InputButton {
    Key(KeyCode),
    Mouse(MouseButton),
}

/// Current hold state and transitions since the last frame or simulation step.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ButtonState {
    /// At least one press occurred during this interval.
    pub pressed: bool,
    /// The button or action is currently down.
    pub held: bool,
    /// At least one release occurred during this interval.
    pub released: bool,
}

#[derive(Default)]
struct Transitions {
    frame: (bool, bool),
    fixed: (bool, bool),
}

impl Transitions {
    fn record(&mut self, held: bool) {
        if held {
            self.frame.0 = true;
            self.fixed.0 = true;
        } else {
            self.frame.1 = true;
            self.fixed.1 = true;
        }
    }

    fn state(&self, held: bool, fixed: bool) -> ButtonState {
        let (pressed, released) = if fixed { self.fixed } else { self.frame };
        ButtonState {
            pressed,
            held,
            released,
        }
    }
}

#[derive(Default)]
struct Action {
    bindings: HashSet<InputButton>,
    held_count: usize,
    transitions: Transitions,
}

/// Input and window state for the current game callback.
///
/// Frame and fixed-update transitions are consumed independently. A press and a
/// release can both be reported if a complete click occurred between callbacks.
pub struct InputState {
    held: HashSet<InputButton>,
    buttons: HashMap<InputButton, Transitions>,
    actions: HashMap<String, Action>,
    cursor: Option<PhysicalPosition<f64>>,
    left_press: Option<LogicalPosition<f64>>,
    left_release: Option<LogicalPosition<f64>>,
    size: PhysicalSize<u32>,
    scale_factor: f64,
    focused: bool,
    lost_focus: bool,
    fixed: bool,
    text: String,
}

impl InputState {
    pub(crate) fn new(bindings: Vec<(String, InputButton)>) -> Self {
        let mut actions = HashMap::<_, Action>::new();
        for (name, button) in bindings {
            actions.entry(name).or_default().bindings.insert(button);
        }
        Self {
            held: HashSet::new(),
            buttons: HashMap::new(),
            actions,
            cursor: None,
            left_press: None,
            left_release: None,
            size: PhysicalSize::new(0, 0),
            scale_factor: 1.0,
            focused: false,
            lost_focus: false,
            fixed: false,
            text: String::new(),
        }
    }

    /// Text entered in the current variable frame. Backspace is represented
    /// by U+0008. Fixed updates receive an empty string.
    pub fn text(&self) -> &str {
        if self.fixed { "" } else { &self.text }
    }

    pub(crate) fn push_text(&mut self, text: &str) {
        for character in text.chars() {
            if self.text.len() + character.len_utf8() > 256 {
                break;
            }
            self.text.push(character);
        }
    }

    /// Return the state of a physical key or mouse button.
    pub fn button(&self, button: InputButton) -> ButtonState {
        self.buttons
            .get(&button)
            .map_or_else(ButtonState::default, |transitions| {
                transitions.state(self.held.contains(&button), self.fixed)
            })
    }

    /// Return the state of an action. Unknown actions are up.
    pub fn action(&self, name: &str) -> ButtonState {
        self.actions
            .get(name)
            .map_or_else(ButtonState::default, |action| {
                action.transitions.state(action.held_count != 0, self.fixed)
            })
    }

    /// Physical buttons pressed during the current update.
    pub fn pressed_buttons(&self) -> impl Iterator<Item = InputButton> + '_ {
        self.buttons
            .keys()
            .copied()
            .filter(|button| self.button(*button).pressed)
    }

    /// Replace an action's bindings without synthesizing press or release edges.
    pub fn replace_action_bindings(
        &mut self,
        action: impl Into<String>,
        buttons: impl IntoIterator<Item = InputButton>,
    ) {
        let bindings: HashSet<_> = buttons.into_iter().collect();
        let held_count = self.held.intersection(&bindings).count();
        self.actions.insert(
            action.into(),
            Action {
                bindings,
                held_count,
                transitions: Transitions::default(),
            },
        );
    }

    /// Position relative to the window in physical pixels, if the cursor is inside.
    pub fn cursor_position_physical(&self) -> Option<PhysicalPosition<f64>> {
        self.cursor
    }

    /// Position relative to the window in logical pixels at the current scale.
    pub fn cursor_position_logical(&self) -> Option<LogicalPosition<f64>> {
        self.cursor.map(|p| p.to_logical(self.scale_factor))
    }

    /// Latest reported client-area size in physical pixels.
    pub fn window_size(&self) -> PhysicalSize<u32> {
        self.size
    }

    /// Current ratio of physical pixels to logical pixels.
    pub fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    /// Whether the window currently has focus.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub(crate) fn left_pointer_edges(
        &self,
    ) -> (Option<LogicalPosition<f64>>, Option<LogicalPosition<f64>>) {
        (self.left_press, self.left_release)
    }

    pub(crate) fn lost_focus_this_frame(&self) -> bool {
        self.lost_focus
    }

    pub(crate) fn set_cursor(&mut self, position: Option<PhysicalPosition<f64>>) {
        self.cursor = position;
    }

    pub(crate) fn set_size(&mut self, size: PhysicalSize<u32>) {
        self.size = size;
    }

    pub(crate) fn set_scale_factor(&mut self, scale_factor: f64) {
        self.scale_factor = scale_factor;
    }

    pub(crate) fn set_focus(&mut self, focused: bool) {
        if !focused {
            self.lost_focus |= self.focused;
            self.reset_buttons();
            self.text.clear();
        }
        self.focused = focused;
    }

    pub(crate) fn set_button(&mut self, button: InputButton, down: bool) {
        let changed = if down {
            self.held.insert(button)
        } else {
            self.held.remove(&button)
        };
        if !changed {
            return;
        }
        if button == InputButton::Mouse(MouseButton::Left) {
            let position = self.cursor_position_logical();
            if down {
                self.left_press = position;
            } else {
                self.left_release = position;
            }
        }
        self.buttons.entry(button).or_default().record(down);
        for action in self
            .actions
            .values_mut()
            .filter(|action| action.bindings.contains(&button))
        {
            let was_held = action.held_count != 0;
            if down {
                action.held_count += 1;
            } else {
                action.held_count -= 1;
            }
            if was_held != (action.held_count != 0) {
                action.transitions.record(down);
            }
        }
    }

    fn transitions(&mut self) -> impl Iterator<Item = &mut Transitions> {
        self.buttons.values_mut().chain(
            self.actions
                .values_mut()
                .map(|action| &mut action.transitions),
        )
    }

    pub(crate) fn set_fixed(&mut self, fixed: bool) {
        self.fixed = fixed;
    }

    pub(crate) fn finish_frame(&mut self) {
        self.text.clear();
        self.lost_focus = false;
        self.left_press = None;
        self.left_release = None;
        for transitions in self.transitions() {
            transitions.frame = (false, false);
        }
        self.prune_buttons();
    }

    pub(crate) fn finish_fixed(&mut self) {
        for transitions in self.transitions() {
            transitions.fixed = (false, false);
        }
        self.prune_buttons();
    }

    fn prune_buttons(&mut self) {
        self.buttons.retain(|button, transitions| {
            self.held.contains(button)
                || transitions.frame != (false, false)
                || transitions.fixed != (false, false)
        });
    }

    pub(crate) fn discard_presses(&mut self) {
        for transitions in self.transitions() {
            transitions.frame.0 = false;
            transitions.fixed.0 = false;
        }
        self.prune_buttons();
    }

    fn reset_buttons(&mut self) {
        // Preserve releases so each timeline can stop actions it observed.
        self.discard_presses();
        let held: Vec<_> = self.held.iter().copied().collect();
        for button in held {
            self.set_button(button, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: InputButton = InputButton::Key(KeyCode::Space);
    const MOUSE: InputButton = InputButton::Mouse(MouseButton::Left);

    #[test]
    fn changing_bindings_tracks_held_keys_without_creating_edges() {
        let mut input = InputState::new(vec![("move".into(), MOUSE)]);
        input.set_button(KEY, true);
        input.set_button(MOUSE, true);
        input.replace_action_bindings("move", [KEY, KEY]);
        for fixed in [false, true] {
            input.set_fixed(fixed);
            assert!(input.action("move").held);
            assert!(!input.action("move").pressed);
            assert!(!input.action("move").released);
        }
        input.set_button(MOUSE, false);
        assert!(input.action("move").held);
        input.set_focus(false);
        assert!(!input.action("move").held);
        assert!(input.action("move").released);
    }

    #[test]
    fn short_click_preserves_both_edges_and_ignores_duplicate_events() {
        let mut input = InputState::new(vec![]);
        input.set_button(KEY, true);
        assert!(input.button(KEY).held);
        input.finish_frame();
        input.set_button(KEY, true);
        assert!(!input.button(KEY).pressed);
        input.set_button(KEY, false);
        input.set_button(KEY, true);
        input.set_button(KEY, false);
        assert_eq!(
            input.button(KEY),
            ButtonState {
                pressed: true,
                held: false,
                released: true
            }
        );
        input.finish_frame();
        input.set_button(KEY, false);
        assert_eq!(input.button(KEY), ButtonState::default());
    }

    #[test]
    fn action_uses_first_press_and_last_release() {
        let mut input = InputState::new(vec![
            ("fire".into(), KEY),
            ("fire".into(), MOUSE),
            ("fire".into(), KEY),
        ]);
        input.set_button(KEY, true);
        assert!(input.action("fire").pressed);
        input.finish_frame();
        input.set_button(MOUSE, true);
        input.set_button(KEY, false);
        assert_eq!(
            input.action("fire"),
            ButtonState {
                pressed: false,
                held: true,
                released: false
            }
        );
        input.set_button(MOUSE, false);
        assert!(input.action("fire").released);
        assert_eq!(input.action("unknown"), ButtonState::default());
    }

    #[test]
    fn fixed_updates_consume_edges_independently_of_frames() {
        let mut input = InputState::new(vec![]);
        input.set_button(KEY, true);
        input.finish_frame();
        assert!(!input.button(KEY).pressed);
        input.set_fixed(true);
        assert!(input.button(KEY).pressed);
        input.finish_fixed();
        assert!(input.button(KEY).held);
        assert!(!input.button(KEY).pressed);
        input.set_button(KEY, false);
        input.finish_fixed();
        input.set_fixed(false);
        assert!(input.button(KEY).released);
    }

    #[test]
    fn focus_reset_releases_held_buttons_and_cancels_stale_presses() {
        let mut input = InputState::new(vec![("fire".into(), KEY), ("fire".into(), MOUSE)]);
        input.set_focus(true);
        input.set_button(KEY, true);
        input.set_button(MOUSE, true);
        input.set_focus(false);
        input.set_focus(false);
        for fixed in [false, true] {
            input.set_fixed(fixed);
            assert_eq!(
                input.action("fire"),
                ButtonState {
                    pressed: false,
                    held: false,
                    released: true
                }
            );
            assert!(input.button(KEY).released);
            assert!(input.button(MOUSE).released);
        }
        input.set_focus(true);
        assert!(!input.action("fire").held);
    }

    #[test]
    fn converts_physical_cursor_position_at_current_scale_and_tracks_resize() {
        let mut input = InputState::new(vec![]);
        assert_eq!(input.cursor_position_logical(), None);
        input.set_cursor(Some(PhysicalPosition::new(30.0, 45.0)));
        input.set_scale_factor(1.5);
        assert_eq!(
            input.cursor_position_logical(),
            Some(LogicalPosition::new(20.0, 30.0))
        );
        assert_eq!(
            input.cursor_position_physical(),
            Some(PhysicalPosition::new(30.0, 45.0))
        );
        input.set_size(PhysicalSize::new(800, 600));
        assert_eq!(input.window_size(), PhysicalSize::new(800, 600));
        input.set_cursor(None);
        assert_eq!(input.cursor_position_logical(), None);
    }
}
