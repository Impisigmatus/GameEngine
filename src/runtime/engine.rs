use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use thiserror::Error;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    error::{EventLoopError, OsError},
    event::{Ime, KeyEvent, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey},
    window::{Theme, Window, WindowId},
};

use crate::{GamepadBinding, GamepadError, GamepadId, InputButton, InputState, RenderError};

use super::{gamepad::GamepadBackend, input::TextEditInput, timing::Timing};

const WINDOW_STATE_INTERVAL: Duration = Duration::from_millis(250);
const DEFAULT_FPS_LIMIT: Option<NonZeroU32> = NonZeroU32::new(60);
const DEFAULT_FIXED_TIMESTEP: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// Errors returned when starting or running the engine.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("window width and height must be greater than zero")]
    InvalidWindowSize,
    #[error("fixed timestep must be greater than zero")]
    InvalidFixedTimestep,
    #[error("maximum fixed steps per frame must be greater than zero")]
    InvalidMaxFixedSteps,
    #[error("failed to create the event loop")]
    CreateEventLoop(#[source] EventLoopError),
    #[error("failed to create the window")]
    CreateWindow(#[source] OsError),
    #[error("failed to run the event loop")]
    RunEventLoop(#[source] EventLoopError),
    #[error(transparent)]
    Render(#[from] RenderError),
}

/// Game logic driven by the engine's event loop.
pub trait Game {
    /// Called once after the window is created.
    fn start(&mut self, _ctx: &mut Context) {}

    /// Called once per frame after any fixed updates.
    fn update(&mut self, _ctx: &mut Context) {}

    /// Called for each simulation step, up to the configured per-frame limit.
    fn fixed_update(&mut self, _ctx: &mut Context) {}

    /// Called after the frame update to draw and present a frame.
    fn render(&mut self, _ctx: &mut Context) {}

    /// Called once when the event loop ends after a successful start.
    fn shutdown(&mut self, _ctx: &mut Context) {}
}

/// CPU wall-clock timings for the last completed frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameProfile {
    /// Time between frame starts, zero after a pause.
    pub interval: Duration,
    /// Total time spent in fixed updates and their input bookkeeping.
    pub fixed: Duration,
    /// Time spent in the variable update callback.
    pub update: Duration,
    /// Time spent in the render callback, including CPU-side waits.
    pub render: Duration,
}

/// Input, timing and lifecycle controls available to game callbacks.
pub struct Context {
    input: InputState,
    gamepad_backend: GamepadBackend,
    window: Option<Arc<Window>>,
    fixed_timestep: Duration,
    fps_limit: Option<NonZeroU32>,
    interpolation_alpha: f32,
    frame_time: Duration,
    frame_profile: FrameProfile,
    in_fixed_update: bool,
    #[cfg(feature = "diagnostics")]
    simulation: SimulationControl,
    exit_requested: bool,
    exit_error: Option<EngineError>,
}

#[cfg(feature = "diagnostics")]
#[derive(Default)]
struct SimulationControl {
    paused: bool,
    pause_requested: bool,
    step_requested: bool,
    show_current: bool,
}

impl Context {
    /// Input state for the current callback.
    pub fn input(&self) -> &InputState {
        &self.input
    }
    /// Update the input action map from a game callback.
    pub fn input_mut(&mut self) -> &mut InputState {
        &mut self.input
    }

    /// Play a controller vibration for at most 60 seconds. Amplitudes range from
    /// zero to one. A new effect replaces the current effect for this device.
    pub fn rumble(
        &mut self,
        id: GamepadId,
        strong: f32,
        weak: f32,
        duration: Duration,
    ) -> Result<(), GamepadError> {
        if !self.input.gamepad_active() {
            return Err(GamepadError::Inactive);
        }
        self.gamepad_backend.rumble(id, strong, weak, duration)
    }

    /// Toggle borderless fullscreen on the current monitor.
    pub fn set_fullscreen(&self, enabled: bool) {
        let window = self.window();
        window.set_fullscreen(
            enabled.then(|| winit::window::Fullscreen::Borderless(window.current_monitor())),
        );
    }

    /// Enable native input method events while a text editor has focus.
    /// Input records committed text and does not insert provisional composition.
    pub fn set_ime_allowed(&self, allowed: bool) {
        self.window().set_ime_allowed(allowed);
    }

    /// Window for presenting frames, available in every game callback.
    pub fn window(&self) -> Arc<Window> {
        Arc::clone(
            self.window
                .as_ref()
                .expect("game callbacks require a window"),
        )
    }

    /// Duration of the current simulation step or variable frame.
    pub fn delta_time(&self) -> Duration {
        if self.in_fixed_update {
            return self.fixed_timestep;
        }
        #[cfg(feature = "diagnostics")]
        if self.simulation.paused {
            return Duration::ZERO;
        }
        self.frame_time
    }

    /// Request a local fixed-simulation pause or resume for the next drawable frame.
    /// Input, variable updates and rendering continue while the window is active.
    #[cfg(feature = "diagnostics")]
    pub fn set_simulation_paused(&mut self, paused: bool) {
        self.simulation.pause_requested = paused;
        if !paused {
            self.simulation.step_requested = false;
        }
    }

    /// Whether the current frame's fixed simulation is paused.
    #[cfg(feature = "diagnostics")]
    pub fn simulation_paused(&self) -> bool {
        self.simulation.paused
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn can_edit_simulation(&self) -> bool {
        self.simulation.paused && !self.in_fixed_update
    }

    /// Queue one fixed update on the next drawable frame. Repeated requests
    /// coalesce, and a pending resume cancels the request.
    #[cfg(feature = "diagnostics")]
    pub fn request_fixed_step(&mut self) -> bool {
        if !self.simulation.paused || !self.simulation.pause_requested {
            return false;
        }
        self.simulation.step_requested = true;
        true
    }

    /// Configured duration of a simulation step.
    pub fn fixed_timestep(&self) -> Duration {
        self.fixed_timestep
    }

    /// Current application frame limit. `None` lets the graphics backend pace frames.
    pub fn fps_limit(&self) -> Option<NonZeroU32> {
        self.fps_limit
    }

    /// Set the frame limit without changing the fixed simulation step.
    pub fn set_fps_limit(&mut self, limit: Option<NonZeroU32>) {
        self.fps_limit = limit;
    }

    /// Fraction of a fixed step accumulated for interpolation, in `[0, 1)`.
    /// Interpolate previous and current simulation states for drawing only.
    pub fn interpolation_alpha(&self) -> f32 {
        self.interpolation_alpha
    }

    /// Time between the last two frames, zero on the first frame after a pause.
    pub fn frame_time(&self) -> Duration {
        self.frame_time
    }

    /// Profiling sample from the previous completed frame.
    pub fn frame_profile(&self) -> FrameProfile {
        self.frame_profile
    }

    /// Instantaneous frames per second, or zero before two frames have elapsed.
    pub fn fps(&self) -> f64 {
        if self.frame_time.is_zero() {
            0.0
        } else {
            1.0 / self.frame_time.as_secs_f64()
        }
    }

    /// Request an exit after the current callback and return the error from the engine.
    pub fn request_exit_with_error(&mut self, error: EngineError) {
        self.exit_error.get_or_insert(error);
        self.request_exit();
    }

    /// Request a normal exit after the current callback returns.
    pub fn request_exit(&mut self) {
        self.exit_requested = true;
    }
}

/// Configures and runs a single-window desktop game.
///
/// The loop pauses on suspension, a zero-sized window, or platform-reported
/// occlusion. Winit does not report occlusion on Wayland or Windows, or
/// after an X11 unmap, so
/// minimizing or covering the window there may leave the loop running.
pub struct Engine {
    bindings: Vec<(String, InputButton)>,
    gamepad_enabled: bool,
    gamepad_bindings: Vec<(String, GamepadBinding)>,
    title: String,
    theme: Option<Theme>,
    width: u32,
    height: u32,
    fixed_timestep: Duration,
    max_fixed_steps: u32,
    fps_limit: Option<NonZeroU32>,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            bindings: Vec::new(),
            gamepad_enabled: false,
            gamepad_bindings: Vec::new(),
            title: "GameEngine".into(),
            theme: None,
            width: 1280,
            height: 720,
            fixed_timestep: DEFAULT_FIXED_TIMESTEP,
            fps_limit: DEFAULT_FPS_LIMIT,
            max_fixed_steps: 5,
        }
    }
}

impl Engine {
    /// Build an engine with the default window and timing settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the window title.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// Prefer a specific theme for window decorations.
    pub fn with_theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    /// Set the initial window dimensions in logical pixels.
    pub fn with_size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Set the duration of a simulation step.
    pub fn with_fixed_timestep(mut self, timestep: Duration) -> Self {
        self.fixed_timestep = timestep;
        self
    }

    /// Set a frame limit, independent of the simulation step. Defaults to 60 FPS.
    pub fn with_fps_limit(mut self, limit: Option<NonZeroU32>) -> Self {
        self.fps_limit = limit;
        self
    }

    /// Set the maximum number of simulation steps per frame.
    pub fn with_max_fixed_steps(mut self, max_steps: u32) -> Self {
        self.max_fixed_steps = max_steps;
        self
    }

    /// Bind a physical button to a named action. Multiple buttons can hold one action.
    pub fn with_action_binding(mut self, action: impl Into<String>, button: InputButton) -> Self {
        self.bindings.push((action.into(), button));
        self
    }

    /// Enable native controller polling when compiled with the `gamepad` feature.
    pub fn with_gamepad_enabled(mut self, enabled: bool) -> Self {
        self.gamepad_enabled = enabled;
        self
    }

    /// Add a controller binding without removing physical button bindings.
    /// Calling this also opts into controller polling.
    pub fn with_gamepad_binding(
        mut self,
        action: impl Into<String>,
        binding: GamepadBinding,
    ) -> Self {
        self.gamepad_bindings.push((action.into(), binding));
        self.gamepad_enabled = true;
        self
    }

    /// Run the desktop event loop. Call this from the application's main thread.
    pub fn run(self, game: impl Game) -> Result<(), EngineError> {
        if self.width == 0 || self.height == 0 {
            return Err(EngineError::InvalidWindowSize);
        }
        if self.fixed_timestep.is_zero() {
            return Err(EngineError::InvalidFixedTimestep);
        }
        if self.max_fixed_steps == 0 {
            return Err(EngineError::InvalidMaxFixedSteps);
        }

        let event_loop = EventLoop::new().map_err(EngineError::CreateEventLoop)?;
        let mut app = Application::new(self, game);
        let result = event_loop.run_app(&mut app);
        app.context.input.set_gamepads_paused(true);
        app.context.gamepad_backend.stop();
        if app.context.window.is_some() {
            app.game.shutdown(&mut app.context);
        }
        tracing::debug!("game loop exited");
        if let Some(error) = app.error.or(app.context.exit_error) {
            return Err(error);
        }
        result.map_err(EngineError::RunEventLoop)
    }
}

struct Application<G> {
    config: Engine,
    game: G,
    context: Context,
    timing: Timing,
    suspended: bool,
    ime_composing: bool,
    occluded: bool,
    zero_size: bool,
    minimized: bool,
    hidden: bool,
    next_window_probe: Option<Instant>,
    last_frame: Option<Instant>,
    error: Option<EngineError>,
}

impl<G: Game> Application<G> {
    fn new(mut config: Engine, game: G) -> Self {
        let mut input = InputState::new(std::mem::take(&mut config.bindings));
        for (name, binding) in std::mem::take(&mut config.gamepad_bindings) {
            input.add_gamepad_binding(name, binding);
        }
        input.set_gamepads_paused(true);
        Self {
            timing: Timing::new(config.fixed_timestep, config.max_fixed_steps),
            context: Context {
                input,
                gamepad_backend: GamepadBackend::new(config.gamepad_enabled),
                window: None,
                fixed_timestep: config.fixed_timestep,
                fps_limit: config.fps_limit,
                interpolation_alpha: 0.0,
                frame_time: Duration::ZERO,
                frame_profile: FrameProfile::default(),
                in_fixed_update: false,
                #[cfg(feature = "diagnostics")]
                simulation: SimulationControl::default(),
                exit_requested: false,
                exit_error: None,
            },
            config,
            game,
            suspended: true,
            ime_composing: false,
            occluded: false,
            zero_size: false,
            minimized: false,
            hidden: false,
            next_window_probe: None,
            last_frame: None,
            error: None,
        }
    }

    fn paused(&self) -> bool {
        self.suspended || self.occluded || self.zero_size || self.minimized || self.hidden
    }

    fn refresh_window_state(&mut self, now: Instant) {
        if self.suspended {
            return;
        }
        if let Some(window) = &self.context.window {
            self.observe_window_state(window.is_minimized(), window.is_visible(), now);
        }
    }

    fn observe_window_state(
        &mut self,
        minimized: Option<bool>,
        visible: Option<bool>,
        now: Instant,
    ) {
        self.minimized = minimized == Some(true);
        self.hidden = visible == Some(false);
        self.next_window_probe =
            (minimized.is_some() || visible.is_some()).then_some(now + WINDOW_STATE_INTERVAL);
    }

    fn update_pause(&mut self, was_paused: bool) {
        if was_paused != self.paused() {
            if self.paused() {
                self.context.input.set_gamepads_paused(true);
                self.context.gamepad_backend.stop();
            }
            self.timing.reset();
            self.context.input.discard_presses();
            self.context.frame_time = Duration::ZERO;
            self.context.frame_profile = FrameProfile::default();
            self.last_frame = None;
            self.context.interpolation_alpha = 0.0;
            tracing::debug!(
                paused = self.paused(),
                suspended = self.suspended,
                occluded = self.occluded,
                zero_size = self.zero_size,
                minimized = self.minimized,
                hidden = self.hidden,
                "changed game loop pause state"
            );
        }
    }

    fn frame_deadline(&self) -> Option<Instant> {
        let start = self.last_frame?;
        let limit = self.context.fps_limit?;
        let nanos = 1_000_000_000_u64.div_ceil(u64::from(limit.get()));
        Some(start + Duration::from_nanos(nanos))
    }

    fn frame_is_due(&self, now: Instant) -> bool {
        self.frame_deadline().is_none_or(|deadline| deadline <= now)
    }

    fn redraw(&mut self) {
        // Poll while still marked paused on the first frame back, so queued
        // physical presses during a pause cannot trigger game actions.
        let drained = self.context.gamepad_backend.poll(&mut self.context.input);
        self.context.input.finish_gamepad_poll(drained);
        self.run_frame(Instant::now());
    }

    #[cfg(feature = "diagnostics")]
    fn advance_simulation(&mut self, now: Instant) -> (Duration, u32) {
        let simulation = &mut self.context.simulation;
        let changed = simulation.paused != simulation.pause_requested;
        simulation.paused = simulation.pause_requested;
        if simulation.paused || changed {
            simulation.show_current = true;
            self.context.input.finish_fixed();
            let step = simulation.paused && std::mem::take(&mut simulation.step_requested);
            return (self.timing.skip_simulation(now), u32::from(step));
        }
        let result = self.timing.advance(now);
        if result.1 > 0 {
            simulation.show_current = false;
        }
        result
    }

    fn run_frame(&mut self, now: Instant) {
        #[cfg(feature = "diagnostics")]
        let (elapsed, fixed_steps) = self.advance_simulation(now);
        #[cfg(not(feature = "diagnostics"))]
        let (elapsed, fixed_steps) = self.timing.advance(now);
        if elapsed.is_zero() {
            tracing::debug!(fixed_steps, "first frame after clock reset");
        }
        self.last_frame = Some(now);
        self.context.interpolation_alpha = self.timing.interpolation_alpha();
        #[cfg(feature = "diagnostics")]
        if self.context.simulation.show_current {
            self.context.interpolation_alpha = 1.0_f32.next_down();
        }
        self.context.frame_time = elapsed;

        let fixed_start = Instant::now();
        self.context.in_fixed_update = true;
        self.context.input.set_fixed(true);
        for _ in 0..fixed_steps {
            self.game.fixed_update(&mut self.context);
            self.context.input.finish_fixed();
            if self.context.exit_requested {
                break;
            }
        }
        self.context.in_fixed_update = false;
        self.context.input.set_fixed(false);
        let update_start = Instant::now();
        if !self.context.exit_requested {
            self.game.update(&mut self.context);
        }
        let render_start = Instant::now();
        if !self.context.exit_requested {
            self.game.render(&mut self.context);
        }
        self.context.frame_profile = FrameProfile {
            interval: elapsed,
            fixed: update_start.duration_since(fixed_start),
            update: render_start.duration_since(update_start),
            render: render_start.elapsed(),
        };
        self.context.input.finish_frame();
    }
}

fn text_key(event: &KeyEvent, modifiers: ModifiersState) -> Option<TextEditInput> {
    let extend = modifiers.shift_key();
    let command = (modifiers.control_key() || modifiers.super_key()) && !modifiers.alt_key();
    if command && let Key::Character(character) = &event.logical_key {
        let shortcut = if character.is_ascii() {
            match character.as_str().as_bytes() {
                [key] => key.to_ascii_lowercase(),
                _ => 0,
            }
        } else {
            // Keyboard shortcuts remain available with a non-Latin layout.
            match event.physical_key {
                PhysicalKey::Code(KeyCode::KeyA) => b'a',
                PhysicalKey::Code(KeyCode::KeyC) => b'c',
                PhysicalKey::Code(KeyCode::KeyV) => b'v',
                PhysicalKey::Code(KeyCode::KeyX) => b'x',
                _ => 0,
            }
        };
        return match shortcut {
            b'a' => Some(TextEditInput::SelectAll),
            b'c' => Some(TextEditInput::Copy),
            b'x' => Some(TextEditInput::Cut),
            b'v' => Some(TextEditInput::Paste),
            _ => None,
        };
    }
    match event.logical_key {
        Key::Named(NamedKey::Backspace) => Some(TextEditInput::Backspace),
        Key::Named(NamedKey::Delete) => Some(TextEditInput::Delete),
        Key::Named(NamedKey::ArrowLeft) => Some(TextEditInput::Left(extend)),
        Key::Named(NamedKey::ArrowRight) => Some(TextEditInput::Right(extend)),
        Key::Named(NamedKey::Home) => Some(TextEditInput::Home(extend)),
        Key::Named(NamedKey::End) => Some(TextEditInput::End(extend)),
        Key::Named(NamedKey::Enter) => Some(TextEditInput::Submit),
        _ => None,
    }
}

impl<G: Game> ApplicationHandler for Application<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let was_paused = self.paused();
        self.suspended = false;
        if let Some(window) = &self.context.window {
            self.context.input.set_focus(window.has_focus());
        } else {
            let attributes = Window::default_attributes()
                .with_title(&self.config.title)
                .with_theme(self.config.theme)
                .with_inner_size(LogicalSize::new(self.config.width, self.config.height));
            match event_loop.create_window(attributes) {
                Ok(window) => {
                    let size = window.inner_size();
                    self.zero_size = size.width == 0 || size.height == 0;
                    self.context.input.set_size(size);
                    self.context.input.set_scale_factor(window.scale_factor());
                    self.context.input.set_focus(window.has_focus());
                    self.context.window = Some(Arc::new(window));
                    tracing::debug!("game window created");
                    self.game.start(&mut self.context);
                }
                Err(error) => {
                    self.error = Some(EngineError::CreateWindow(error));
                    event_loop.exit();
                    return;
                }
            }
        }
        self.refresh_window_state(Instant::now());
        self.update_pause(was_paused);
        if self.context.exit_requested {
            event_loop.exit();
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        let was_paused = self.paused();
        self.suspended = true;
        self.next_window_probe = None;
        self.ime_composing = false;
        self.context.input.set_focus(false);
        self.context.input.set_cursor(None);
        self.update_pause(was_paused);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if !self
            .context
            .window
            .as_ref()
            .is_some_and(|window| window.id() == window_id)
            || event_loop.exiting()
        {
            return;
        }

        let was_paused = self.paused();
        if matches!(event, WindowEvent::Focused(_) | WindowEvent::Resized(_)) {
            self.refresh_window_state(Instant::now());
        }
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::RedrawRequested if !was_paused && self.frame_is_due(Instant::now()) => {
                self.redraw();
            }
            WindowEvent::Resized(size) => {
                self.zero_size = size.width == 0 || size.height == 0;
                self.context.input.set_size(size);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.context.input.set_scale_factor(scale_factor);
            }
            WindowEvent::Focused(focused) => {
                self.context.input.set_focus(focused);
                if !focused {
                    self.ime_composing = false;
                    self.context.gamepad_backend.stop();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.context.input.set_cursor(Some(position));
            }
            WindowEvent::CursorLeft { .. } => self.context.input.set_cursor(None),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if !self.suspended => {
                if event.state.is_pressed() && !self.ime_composing {
                    let input = &mut self.context.input;
                    match text_key(&event, input.modifiers()) {
                        Some(TextEditInput::Backspace) => input.push_backspace(),
                        Some(edit) => {
                            if let Some(text) = &event.text {
                                input.push_legacy_text(text);
                            }
                            input.push_text_edit(edit);
                        }
                        None => {
                            if let Some(text) = &event.text {
                                input.push_text(text);
                            }
                        }
                    }
                }
                if !event.repeat
                    && let PhysicalKey::Code(key) = event.physical_key
                {
                    self.context
                        .input
                        .set_button(InputButton::Key(key), event.state.is_pressed());
                }
            }
            WindowEvent::ModifiersChanged(modifiers) if !self.suspended => {
                self.context.input.set_modifiers(modifiers.state());
            }
            WindowEvent::MouseWheel { delta, .. } if !self.suspended => {
                self.context.input.push_wheel(delta);
            }
            WindowEvent::Ime(event) if !self.suspended && self.context.input.is_focused() => {
                match event {
                    Ime::Preedit(text, _) => self.ime_composing = !text.is_empty(),
                    Ime::Commit(text) => {
                        self.ime_composing = false;
                        self.context.input.push_text(&text);
                    }
                    Ime::Enabled | Ime::Disabled => self.ime_composing = false,
                }
            }
            WindowEvent::MouseInput { state, button, .. } if !self.suspended => {
                self.context
                    .input
                    .set_button(InputButton::Mouse(button), state.is_pressed());
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded && self.hidden && !self.suspended {
                    // X11 may publish visibility just after this callback.
                    self.next_window_probe = Some(Instant::now());
                }
            }
            _ => {}
        }
        self.update_pause(was_paused);
        if self.context.exit_requested {
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if event_loop.exiting() {
            return;
        }
        let now = Instant::now();
        if self.next_window_probe.is_some_and(|probe| probe <= now) {
            let was_paused = self.paused();
            self.refresh_window_state(now);
            self.update_pause(was_paused);
        }
        let mut wake = self.next_window_probe;
        if let Some(window) = &self.context.window
            && !self.paused()
        {
            let next_frame = self.frame_deadline().unwrap_or(now);
            if next_frame <= now {
                window.request_redraw();
            } else {
                wake = Some(wake.map_or(next_frame, |probe| probe.min(next_frame)));
            }
        }
        event_loop.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EmptyGame;
    impl Game for EmptyGame {}

    #[cfg(feature = "diagnostics")]
    #[test]
    fn simulation_pause_steps_once_and_drops_fixed_edges_without_stopping_frames() {
        #[derive(Default)]
        struct Recorder {
            ticks: Vec<(Duration, bool)>,
            updates: Vec<Duration>,
            renders: u32,
        }
        impl Game for Recorder {
            fn fixed_update(&mut self, ctx: &mut Context) {
                self.ticks
                    .push((ctx.delta_time(), ctx.input().action("jump").pressed));
            }
            fn update(&mut self, ctx: &mut Context) {
                self.updates.push(ctx.delta_time());
            }
            fn render(&mut self, _: &mut Context) {
                self.renders += 1;
            }
        }

        let step = Duration::from_millis(10);
        let button = InputButton::Key(KeyCode::Space);
        let config = Engine::new()
            .with_fixed_timestep(step)
            .with_action_binding("jump", button);
        let mut app = Application::new(config, Recorder::default());
        let start = Instant::now();
        let late = start + Duration::from_secs(30);
        app.run_frame(start);
        assert!(!app.context.request_fixed_step());
        app.context.set_simulation_paused(true);
        app.run_frame(start + step);
        app.context.input.set_button(button, true);
        app.run_frame(late);
        assert!(app.game.ticks.is_empty());
        assert_eq!(app.game.updates[2], Duration::ZERO);
        assert_eq!(app.context.frame_time(), late - (start + step));
        assert!(app.context.request_fixed_step());
        assert!(app.context.request_fixed_step());
        app.run_frame(late + step);
        assert_eq!(app.game.ticks, [(step, false)]);
        assert_eq!(app.context.interpolation_alpha(), 1.0_f32.next_down());
        app.run_frame(late + 2 * step);
        assert_eq!(app.game.ticks.len(), 1);
        assert_eq!(app.game.renders, 5);
        assert!(app.context.request_fixed_step());
        app.context.set_simulation_paused(false);
        app.run_frame(late + 3 * step);
        assert_eq!(app.game.ticks.len(), 1);
        app.run_frame(late + 4 * step);
        assert_eq!(app.game.ticks, [(step, false), (step, false)]);
    }

    #[cfg(feature = "diagnostics")]
    #[test]
    fn console_edit_policy_requires_an_existing_writable_field_between_paused_ticks() {
        use crate::{ConsoleMode, DebugConsole, FieldInspector, InspectorError, World};

        let mut app = Application::new(Engine::new(), EmptyGame);
        let mut world = World::new();
        let entity = world.spawn();
        world.insert(entity, 1.0_f32).unwrap();
        let mut fields = FieldInspector::default();
        let write: fn(&mut f32, f32) = |value, next| *value = next;
        fields
            .register_f32("speed", |value: &f32| *value, Some(write))
            .unwrap();
        assert_eq!(
            fields.register_f32("speed", |value: &f32| *value, None),
            Err(InspectorError::DuplicateField)
        );
        fields
            .register_f32("x", |value: &f32| *value, None)
            .unwrap();

        let mut console = DebugConsole::new(ConsoleMode::Local, fields);
        console.execute("set speed 2", &mut app.context, &mut world, entity);
        assert_eq!(world.get::<f32>(entity), Some(&1.0));
        console.execute("pause", &mut app.context, &mut world, entity);
        app.run_frame(Instant::now());
        console.execute("set speed 2", &mut app.context, &mut world, entity);
        console.execute("set speed NaN", &mut app.context, &mut world, entity);
        console.execute("set x 4", &mut app.context, &mut world, entity);
        assert_eq!(world.get::<f32>(entity), Some(&2.0));
        app.context.in_fixed_update = true;
        console.execute("set speed 4", &mut app.context, &mut world, entity);
        assert_eq!(world.get::<f32>(entity), Some(&2.0));
        app.context.in_fixed_update = false;
        assert!(world.despawn(entity));
        console.execute("get speed", &mut app.context, &mut world, entity);
        assert_eq!(
            console.history().last(),
            Some("entity or component is missing")
        );
        assert_eq!(console.history().count(), 6);

        let mut read_only = DebugConsole::new(ConsoleMode::ReadOnly, FieldInspector::default());
        for line in ["pause", "step", "resume", "set speed 4"] {
            read_only.execute(line, &mut app.context, &mut world, entity);
            assert_eq!(read_only.history().last(), Some("Read-only console"));
        }
        assert!(!app.context.simulation.step_requested);
    }

    #[test]
    fn pause_reasons_reset_clock_only_after_the_window_is_ready() {
        let mut app = Application::new(Engine::new(), EmptyGame);
        let start = Instant::now();
        app.suspended = false;
        app.update_pause(true);
        assert_eq!(app.timing.advance(start), (Duration::ZERO, 0));
        app.occluded = true;
        app.update_pause(false);
        app.suspended = true;
        app.zero_size = true;
        app.occluded = false;
        app.update_pause(true);
        assert!(app.paused());
        app.suspended = false;
        app.update_pause(true);
        assert!(app.paused());
        app.zero_size = false;
        app.update_pause(true);
        assert!(!app.paused());
        assert_eq!(
            app.timing.advance(start + Duration::from_secs(30)),
            (Duration::ZERO, 0)
        );
    }

    #[test]
    fn window_queries_keep_pause_reasons_independent_of_focus() {
        let mut app = Application::new(Engine::new(), EmptyGame);
        let start = Instant::now();
        app.suspended = false;
        app.context.input.set_focus(false);
        app.observe_window_state(Some(false), Some(true), start);
        assert!(!app.paused());
        assert_eq!(app.next_window_probe, Some(start + WINDOW_STATE_INTERVAL));
        app.timing.advance(start);

        app.observe_window_state(Some(true), Some(true), start);
        app.update_pause(false);
        assert!(app.paused());
        app.observe_window_state(Some(false), Some(false), start);
        app.update_pause(true);
        assert!(app.paused());
        app.observe_window_state(None, None, start);
        app.update_pause(true);
        assert!(!app.paused());
        assert_eq!(app.next_window_probe, None);
        assert_eq!(
            app.timing.advance(start + Duration::from_secs(30)),
            (Duration::ZERO, 0)
        );
    }

    #[test]
    fn changing_frame_limit_reuses_last_frame_without_resetting_simulation() {
        let mut app = Application::new(Engine::new(), EmptyGame);
        let start = Instant::now();
        app.last_frame = Some(start);
        app.timing.advance(start);
        app.timing.advance(start + Duration::from_millis(6));
        assert_eq!(app.context.fps_limit(), NonZeroU32::new(60));
        assert!(!app.frame_is_due(start + Duration::from_millis(10)));
        app.context.set_fps_limit(NonZeroU32::new(200));
        assert_eq!(app.frame_deadline(), Some(start + Duration::from_millis(5)));
        assert!(app.frame_is_due(start + Duration::from_millis(5)));
        assert!(app.timing.interpolation_alpha() > 0.0);
        app.context.set_fps_limit(NonZeroU32::new(u32::MAX));
        assert_eq!(app.frame_deadline(), Some(start + Duration::from_nanos(1)));
        app.context.set_fps_limit(None);
        assert!(app.frame_is_due(start));
        assert_eq!(app.context.fixed_timestep(), DEFAULT_FIXED_TIMESTEP);
    }
}
