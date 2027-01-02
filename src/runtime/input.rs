use std::collections::{BTreeMap, HashMap, HashSet};

use crate::{LogicalPosition, PhysicalPosition, PhysicalSize, Vec2};
use winit::event::MouseScrollDelta;

#[cfg(any(feature = "gamepad", test))]
use super::gamepad::GamepadSample;
use super::gamepad::{
    GamepadAxis, GamepadBinding, GamepadButton, GamepadDeadZones, GamepadId, GamepadState,
};

pub use winit::{
    event::MouseButton,
    keyboard::{KeyCode, ModifiersState},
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
    press_position: Option<PhysicalPosition<f64>>,
    press_modifiers: Option<ModifiersState>,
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
    gamepad_bindings: HashSet<GamepadBinding>,
    gamepad_count: usize,
    transitions: Transitions,
}

impl Action {
    fn held(&self) -> bool {
        self.held_count != 0 || self.gamepad_count != 0
    }

    fn count_gamepads(&self, gamepads: &BTreeMap<GamepadId, GamepadState>) -> usize {
        gamepads
            .values()
            .map(|pad| pad.held.intersection(&self.gamepad_bindings).count())
            .sum()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TextEditInput {
    Commit(String),
    Backspace,
    Delete,
    Left(bool),
    Right(bool),
    Home(bool),
    End(bool),
    SelectAll,
    Copy,
    Cut,
    Paste,
    Submit,
}

/// Input and window state for the current game callback.
///
/// Frame and fixed-update transitions are consumed independently. A press and a
/// release can both be reported if a complete click occurred between callbacks.
pub struct InputState {
    held: HashSet<InputButton>,
    buttons: HashMap<InputButton, Transitions>,
    actions: HashMap<String, Action>,
    gamepads: BTreeMap<GamepadId, GamepadState>,
    gamepad_transitions: HashMap<(GamepadId, GamepadBinding), Transitions>,
    gamepad_zones: GamepadDeadZones,
    gamepads_paused: bool,
    cursor: Option<PhysicalPosition<f64>>,
    left_press: Option<LogicalPosition<f64>>,
    left_release: Option<LogicalPosition<f64>>,
    size: PhysicalSize<u32>,
    scale_factor: f64,
    focused: bool,
    lost_focus: bool,
    fixed: bool,
    text: String,
    text_edits: Vec<TextEditInput>,
    wheel: Vec2,
    modifiers: ModifiersState,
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
            gamepads: BTreeMap::new(),
            gamepad_transitions: HashMap::new(),
            gamepad_zones: GamepadDeadZones::default(),
            gamepads_paused: false,
            cursor: None,
            left_press: None,
            left_release: None,
            size: PhysicalSize::new(0, 0),
            scale_factor: 1.0,
            focused: false,
            lost_focus: false,
            fixed: false,
            text: String::new(),
            text_edits: Vec::new(),
            wheel: Vec2::ZERO,
            modifiers: ModifiersState::empty(),
        }
    }

    /// Text entered in the current variable frame. Backspace is represented
    /// by U+0008. Fixed updates receive an empty string.
    pub fn text(&self) -> &str {
        if self.fixed { "" } else { &self.text }
    }

    pub(crate) fn push_text(&mut self, text: &str) {
        self.push_legacy_text(text);
        // Keep complete commits for the editor even when the legacy text
        // buffer has filled. The per-frame queue bounds the number of events.
        if !text.is_empty() && self.text_edits.len() < 512 {
            self.push_text_edit(TextEditInput::Commit(text.to_owned()));
        }
    }

    pub(crate) fn push_legacy_text(&mut self, text: &str) {
        for character in text.chars() {
            if self.text.len() + character.len_utf8() > 256 {
                break;
            }
            self.text.push(character);
        }
    }

    pub(crate) fn push_text_edit(&mut self, edit: TextEditInput) {
        if self.text_edits.len() < 512 {
            self.text_edits.push(edit);
        }
    }

    pub(crate) fn push_backspace(&mut self) {
        if self.text.len() < 256 {
            self.text.push('\u{8}');
        }
        self.push_text_edit(TextEditInput::Backspace);
    }

    pub(crate) fn text_edits(&self) -> impl Iterator<Item = &TextEditInput> {
        self.text_edits.iter().filter(|_| !self.fixed)
    }

    /// Accumulated scroll for the current variable frame in logical pixels.
    /// Positive vertical values scroll up. A wheel notch is 32 logical pixels.
    /// Fixed updates receive zero.
    pub fn wheel_delta_logical(&self) -> Vec2 {
        if self.fixed { Vec2::ZERO } else { self.wheel }
    }

    /// The latest reported keyboard modifier state.
    pub fn modifiers(&self) -> ModifiersState {
        self.modifiers
    }

    pub(crate) fn set_modifiers(&mut self, modifiers: ModifiersState) {
        self.modifiers = modifiers;
    }

    pub(crate) fn push_wheel(&mut self, delta: MouseScrollDelta) {
        let delta = match delta {
            MouseScrollDelta::LineDelta(x, y) => Vec2::new(x, y) * 32.0,
            MouseScrollDelta::PixelDelta(delta) => {
                let delta = delta.to_logical::<f64>(self.scale_factor);
                Vec2::new(delta.x as f32, delta.y as f32)
            }
        };
        let accumulated = self.wheel + delta;
        if accumulated.is_finite() {
            self.wheel = accumulated;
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
                action.transitions.state(action.held(), self.fixed)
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
        let entry = self.actions.entry(action.into()).or_default();
        entry.bindings = bindings;
        entry.held_count = held_count;
        entry.transitions = Transitions::default();
    }

    /// Connected controllers, in ID order.
    pub fn gamepads(&self) -> impl Iterator<Item = GamepadId> + '_ {
        self.gamepads.keys().copied()
    }

    /// Read the state of a controller button.
    pub fn gamepad_button(&self, id: GamepadId, button: GamepadButton) -> ButtonState {
        self.gamepad_binding(id, GamepadBinding::Button(button))
    }

    /// Read a button or a direction's digital transitions and current hold.
    pub fn gamepad_binding(&self, id: GamepadId, binding: GamepadBinding) -> ButtonState {
        let held = self
            .gamepads
            .get(&id)
            .is_some_and(|pad| pad.held.contains(&binding));
        self.gamepad_transitions.get(&(id, binding)).map_or(
            ButtonState {
                held,
                ..ButtonState::default()
            },
            |transitions| transitions.state(held, self.fixed),
        )
    }

    /// Read a dead-zone-adjusted axis. Missing or inactive devices read as zero.
    pub fn gamepad_axis(&self, id: GamepadId, axis: GamepadAxis) -> f32 {
        self.gamepads.get(&id).map_or(0.0, |pad| pad.axis(axis))
    }

    /// Controller sources pressed during the current update, deduplicated across devices.
    pub fn pressed_gamepad_bindings(&self) -> impl Iterator<Item = GamepadBinding> + '_ {
        let mut seen = HashSet::new();
        self.gamepad_transitions
            .keys()
            .filter_map(move |&(id, binding)| {
                (self.gamepad_binding(id, binding).pressed && seen.insert(binding))
                    .then_some(binding)
            })
    }

    /// Replace the controller bindings for an action, preserving keyboard and mouse bindings.
    /// The new mapping does not synthesize press or release edges.
    pub fn replace_gamepad_bindings(
        &mut self,
        action: impl Into<String>,
        bindings: impl IntoIterator<Item = GamepadBinding>,
    ) {
        let entry = self.actions.entry(action.into()).or_default();
        entry.gamepad_bindings = bindings.into_iter().collect();
        entry.gamepad_count = entry.count_gamepads(&self.gamepads);
        entry.transitions = Transitions::default();
    }

    /// Set controller dead zones. Held controller actions are released, then
    /// controls must return below their release thresholds before pressing again.
    pub fn set_gamepad_dead_zones(&mut self, zones: GamepadDeadZones) {
        let zones = zones.sanitized();
        if self.gamepad_zones != zones {
            self.gamepad_zones = zones;
            self.release_gamepads();
        }
    }

    pub(super) fn add_gamepad_binding(&mut self, action: String, binding: GamepadBinding) {
        self.actions
            .entry(action)
            .or_default()
            .gamepad_bindings
            .insert(binding);
    }

    pub(super) fn gamepad_active(&self) -> bool {
        self.focused && !self.gamepads_paused
    }

    #[cfg(feature = "gamepad")]
    pub(super) fn has_gamepad(&self, id: GamepadId) -> bool {
        self.gamepads.contains_key(&id)
    }

    #[cfg(any(feature = "gamepad", test))]
    pub(super) fn publish_gamepad(&mut self, id: GamepadId, sample: GamepadSample, activate: bool) {
        let is_existing = self.gamepads.contains_key(&id);
        let pad = self.gamepads.entry(id).or_default();
        let before = pad.held.clone();
        pad.set_sample(sample);
        pad.update(
            self.gamepad_zones,
            self.focused && !self.gamepads_paused && is_existing && activate,
        );
        for binding in before.symmetric_difference(&pad.held).copied() {
            self.gamepad_transitions
                .entry((id, binding))
                .or_default()
                .record(pad.held.contains(&binding));
        }
        if before != pad.held {
            self.update_gamepad_actions();
        }
    }

    #[cfg(any(feature = "gamepad", test))]
    pub(super) fn remove_gamepad(&mut self, id: GamepadId) {
        if let Some(pad) = self.gamepads.remove(&id) {
            for binding in pad.held {
                self.gamepad_transitions
                    .entry((id, binding))
                    .or_default()
                    .record(false);
            }
            self.update_gamepad_actions();
        }
    }

    pub(super) fn set_gamepads_paused(&mut self, paused: bool) {
        if paused && !self.gamepads_paused {
            self.release_gamepads();
        }
        self.gamepads_paused = paused;
    }

    pub(super) fn finish_gamepad_poll(&mut self, drained: bool) {
        if self.focused && drained {
            self.set_gamepads_paused(false);
        }
    }

    fn release_gamepads(&mut self) {
        for (&id, pad) in &mut self.gamepads {
            for binding in &pad.held {
                let transition = self.gamepad_transitions.entry((id, *binding)).or_default();
                transition.frame.0 = false;
                transition.fixed.0 = false;
                transition.record(false);
            }
            pad.update(self.gamepad_zones, false);
        }
        self.update_gamepad_actions();
    }

    fn update_gamepad_actions(&mut self) {
        for action in self
            .actions
            .values_mut()
            .filter(|action| !action.gamepad_bindings.is_empty())
        {
            let was_held = action.held();
            action.gamepad_count = action.count_gamepads(&self.gamepads);
            let held = action.held();
            if was_held != held {
                action.transitions.record(held);
            }
        }
    }

    /// Position relative to the window in physical pixels, if the cursor is inside.
    pub fn cursor_position_physical(&self) -> Option<PhysicalPosition<f64>> {
        self.cursor
    }

    /// Physical cursor position when this mouse button was last pressed in the
    /// active callback interval. Frame and fixed edges are independent.
    pub fn mouse_press_position_physical(
        &self,
        button: MouseButton,
    ) -> Option<PhysicalPosition<f64>> {
        let edges = self.buttons.get(&InputButton::Mouse(button))?;
        if edges.state(false, self.fixed).pressed {
            edges.press_position
        } else {
            None
        }
    }

    /// Modifier snapshot taken when the button was pressed in this interval.
    pub fn mouse_press_modifiers(&self, button: MouseButton) -> Option<ModifiersState> {
        let edges = self.buttons.get(&InputButton::Mouse(button))?;
        edges
            .state(false, self.fixed)
            .pressed
            .then_some(edges.press_modifiers)
            .flatten()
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
            self.gamepads_paused = true;
            self.lost_focus |= self.focused;
            self.reset_buttons();
            self.release_gamepads();
            self.text.clear();
            self.text_edits.clear();
            self.wheel = Vec2::ZERO;
            self.modifiers = ModifiersState::empty();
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
        let edges = self.buttons.entry(button).or_default();
        edges.record(down);
        if down && matches!(button, InputButton::Mouse(_)) {
            edges.press_position = self.cursor;
            edges.press_modifiers = Some(self.modifiers);
        }
        for action in self
            .actions
            .values_mut()
            .filter(|action| action.bindings.contains(&button))
        {
            let was_held = action.held();
            if down {
                action.held_count += 1;
            } else {
                action.held_count -= 1;
            }
            if was_held != action.held() {
                action.transitions.record(down);
            }
        }
    }

    fn transitions(&mut self) -> impl Iterator<Item = &mut Transitions> {
        self.buttons
            .values_mut()
            .chain(self.gamepad_transitions.values_mut())
            .chain(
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
        self.text_edits.clear();
        self.wheel = Vec2::ZERO;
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
        self.gamepad_transitions.retain(|_, transitions| {
            transitions.frame != (false, false) || transitions.fixed != (false, false)
        });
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
    fn gamepad_bindings_combine_sources_and_release_on_disconnect() {
        let binding = GamepadBinding::Button(GamepadButton::South);
        let first = GamepadId(0);
        let second = GamepadId(1);
        let mut input = InputState::new(vec![("jump".into(), KEY)]);
        input.replace_gamepad_bindings("jump", [binding]);
        input.set_focus(true);
        for id in [first, second] {
            input.publish_gamepad(id, GamepadSample::default(), true);
            input.publish_gamepad(
                id,
                GamepadSample {
                    buttons: vec![GamepadButton::South],
                    ..GamepadSample::default()
                },
                true,
            );
        }
        assert_eq!(input.gamepads().collect::<Vec<_>>(), vec![first, second]);
        assert_eq!(
            input.pressed_gamepad_bindings().collect::<Vec<_>>(),
            vec![binding]
        );
        assert!(input.action("jump").pressed);
        input.finish_frame();
        input.set_fixed(true);
        assert!(input.action("jump").pressed);
        input.finish_fixed();
        input.remove_gamepad(first);
        assert!(input.gamepad_button(first, GamepadButton::South).released);
        assert!(input.action("jump").held);
        assert!(!input.action("jump").released);
        input.set_button(KEY, true);
        input.remove_gamepad(second);
        assert!(input.action("jump").held);
        input.set_button(KEY, false);
        assert!(input.action("jump").released);
    }

    #[test]
    fn focus_resume_discards_queued_gamepad_presses_until_the_poll_drains() {
        let id = GamepadId(0);
        let mut input = InputState::new(Vec::new());
        input.set_focus(true);
        input.publish_gamepad(id, GamepadSample::default(), true);
        let sample = || GamepadSample {
            buttons: vec![GamepadButton::South],
            ..GamepadSample::default()
        };
        input.set_focus(false);
        input.finish_gamepad_poll(true);
        input.set_focus(true);
        input.finish_gamepad_poll(false);
        assert!(!input.gamepad_active());
        input.publish_gamepad(id, sample(), true);
        input.finish_gamepad_poll(true);
        input.publish_gamepad(id, sample(), true);
        assert!(!input.gamepad_button(id, GamepadButton::South).pressed);
        input.publish_gamepad(id, GamepadSample::default(), true);
        input.publish_gamepad(id, sample(), true);
        assert!(input.gamepad_button(id, GamepadButton::South).pressed);
    }

    #[test]
    fn gamepad_deadzones_and_focus_require_release_before_new_press() {
        let id = GamepadId(0);
        let binding = GamepadBinding::Axis {
            axis: GamepadAxis::LeftStickX,
            positive: true,
        };
        let trigger = GamepadAxis::LeftTrigger;
        let sample = |x, y, trigger| GamepadSample {
            buttons: vec![],
            axes: [x, y, 0.0, 0.0, trigger, 0.0],
        };
        let mut input = InputState::new(Vec::new());
        input.set_focus(true);
        input.replace_gamepad_bindings("right", [binding]);
        input.publish_gamepad(id, sample(1.0, 0.0, 1.0), false);
        assert!(!input.action("right").held);
        input.publish_gamepad(id, sample(0.1, 0.1, 0.05), true);
        assert_eq!(input.gamepad_axis(id, GamepadAxis::LeftStickX), 0.0);
        assert_eq!(input.gamepad_axis(id, trigger), 0.0);
        input.publish_gamepad(id, sample(0.7, 0.0, 0.5), true);
        assert!(input.action("right").pressed);
        input.finish_frame();
        input.publish_gamepad(id, sample(0.56, 0.0, 0.5), true);
        assert!(input.action("right").held);
        assert!(!input.action("right").released);
        input.set_focus(false);
        assert!(input.action("right").released);
        input.finish_frame();
        input.set_focus(true);
        input.finish_gamepad_poll(true);
        input.publish_gamepad(id, sample(1.0, 0.0, 1.0), true);
        assert!(!input.action("right").pressed);
        assert!(!input.action("right").held);
        input.publish_gamepad(id, sample(0.0, 0.0, 0.0), true);
        input.publish_gamepad(id, sample(1.0, 1.0, 1.0), true);
        assert!(input.action("right").pressed);
        assert!(
            (input.gamepad_axis(id, GamepadAxis::LeftStickX) - std::f32::consts::FRAC_1_SQRT_2)
                .abs()
                < 1e-6
        );
        assert_eq!(input.gamepad_axis(id, trigger), 1.0);
    }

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
    fn mouse_press_coordinates_survive_cursor_motion_and_frame_consumption() {
        let mut input = InputState::new(vec![]);
        let button = InputButton::Mouse(MouseButton::Right);
        let point = PhysicalPosition::new(13.0, 29.0);
        input.set_cursor(Some(point));
        input.set_button(button, true);
        input.set_button(button, false);
        input.set_cursor(Some(PhysicalPosition::new(42.0, 51.0)));
        assert_eq!(
            input.mouse_press_position_physical(MouseButton::Right),
            Some(point)
        );
        input.finish_frame();
        assert_eq!(
            input.mouse_press_position_physical(MouseButton::Right),
            None
        );
        input.set_fixed(true);
        assert_eq!(
            input.mouse_press_position_physical(MouseButton::Right),
            Some(point)
        );
        input.finish_fixed();
        assert_eq!(
            input.mouse_press_position_physical(MouseButton::Right),
            None
        );
        input.set_button(button, true);
        input.set_focus(false);
        assert_eq!(
            input.mouse_press_position_physical(MouseButton::Right),
            None
        );
    }

    #[test]
    fn mouse_press_keeps_modifiers_after_they_are_released() {
        let mut input = InputState::new(vec![]);
        let button = MouseButton::Right;
        input.set_modifiers(ModifiersState::CONTROL | ModifiersState::SHIFT);
        input.set_button(InputButton::Mouse(button), true);
        input.set_modifiers(ModifiersState::empty());
        assert_eq!(
            input.mouse_press_modifiers(button),
            Some(ModifiersState::CONTROL | ModifiersState::SHIFT)
        );
        input.finish_frame();
        assert_eq!(input.mouse_press_modifiers(button), None);
        input.set_fixed(true);
        assert!(input.mouse_press_modifiers(button).unwrap().control_key());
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
    fn wheel_and_text_are_frame_local_and_cleared_on_focus_loss() {
        let mut input = InputState::new(vec![]);
        input.set_focus(true);
        input.set_scale_factor(2.0);
        input.push_wheel(MouseScrollDelta::LineDelta(0.0, 1.0));
        input.push_wheel(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
            8.0, -16.0,
        )));
        input.push_text("Я");
        input.push_backspace();
        assert_eq!(input.wheel_delta_logical(), Vec2::new(4.0, 24.0));
        assert_eq!(input.text(), "Я\u{8}");
        assert_eq!(input.text_edits().count(), 2);
        input.set_fixed(true);
        assert_eq!(input.wheel_delta_logical(), Vec2::ZERO);
        assert_eq!(input.text_edits().count(), 0);
        input.set_fixed(false);
        input.finish_frame();
        assert_eq!(input.wheel_delta_logical(), Vec2::ZERO);
        assert_eq!(input.text_edits().count(), 0);

        input.push_text("x");
        input.push_wheel(MouseScrollDelta::LineDelta(0.0, 1.0));
        input.set_modifiers(ModifiersState::SHIFT);
        input.set_focus(false);
        assert!(input.text().is_empty());
        assert_eq!(input.text_edits().count(), 0);
        assert_eq!(input.wheel_delta_logical(), Vec2::ZERO);
        assert_eq!(input.modifiers(), ModifiersState::empty());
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
