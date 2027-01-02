use game_engine::{
    Engine, GamepadBinding, GamepadButton, InputState, UiEvent, UiFocus, UiFrame, UiNavInput,
    UiResponse,
};

pub(crate) const MENU: &str = "pad-menu";
pub(crate) const SETTINGS: &str = "pad-settings";
pub(crate) const BACK: &str = "pad-back";
pub(crate) const LEVEL: &str = "pad-level";
pub(crate) const RESET: &str = "pad-reset";
const PREVIOUS: &str = "pad-previous";
const NEXT: &str = "pad-next";
const ACCEPT: &str = "pad-accept";

pub(crate) fn configure(engine: Engine) -> Engine {
    [
        (MENU, GamepadButton::Start),
        (SETTINGS, GamepadButton::Select),
        (BACK, GamepadButton::East),
        (LEVEL, GamepadButton::North),
        (RESET, GamepadButton::West),
        (PREVIOUS, GamepadButton::DPadUp),
        (NEXT, GamepadButton::DPadDown),
        (ACCEPT, GamepadButton::South),
    ]
    .into_iter()
    .fold(engine, |engine, (action, button)| {
        engine.with_gamepad_binding(action, GamepadBinding::Button(button))
    })
}

pub(crate) fn handle(
    focus: &mut UiFocus,
    input: &InputState,
    frame: &UiFrame<'_>,
    response: &mut UiResponse,
) {
    if !input.is_focused() || input.gamepads().next().is_none() {
        focus.clear();
        return;
    }
    let nav = UiNavInput {
        previous: input.action(PREVIOUS).pressed,
        next: input.action(NEXT).pressed,
        activate: input.action(ACCEPT).pressed,
    };
    if let Some(id) = focus.update(frame, nav)
        && response.event.is_none()
    {
        response.event = Some(UiEvent::Clicked(id));
    }
}

pub(crate) fn outline(focus: &UiFocus, frame: &mut UiFrame<'_>) {
    focus.draw(frame, [0.35, 0.75, 1.0, 1.0]);
}
