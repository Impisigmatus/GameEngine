use std::sync::Arc;
use std::time::{Duration, Instant};

use thiserror::Error;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    error::{EventLoopError, OsError},
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey, PhysicalKey},
    window::{Theme, Window, WindowId},
};

use crate::{GamepadBinding, GamepadError, GamepadId, InputButton, InputState, RenderError};

use super::{gamepad::GamepadBackend, timing::Timing};

const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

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
    frame_time: Duration,
    frame_profile: FrameProfile,
    in_fixed_update: bool,
    exit_requested: bool,
    exit_error: Option<EngineError>,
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
            self.fixed_timestep
        } else {
            self.frame_time
        }
    }

    /// Configured duration of a simulation step.
    pub fn fixed_timestep(&self) -> Duration {
        self.fixed_timestep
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
            fixed_timestep: FRAME_INTERVAL,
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
    occluded: bool,
    zero_size: bool,
    next_frame: Option<Instant>,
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
                frame_time: Duration::ZERO,
                frame_profile: FrameProfile::default(),
                in_fixed_update: false,
                exit_requested: false,
                exit_error: None,
            },
            config,
            game,
            suspended: true,
            occluded: false,
            zero_size: false,
            next_frame: None,
            error: None,
        }
    }

    fn paused(&self) -> bool {
        self.suspended || self.occluded || self.zero_size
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
            self.next_frame = None;
            tracing::debug!(paused = self.paused(), "changed game loop pause state");
        }
    }

    fn redraw(&mut self) {
        // Poll while still marked paused on the first frame back, so queued
        // physical presses during a pause cannot trigger game actions.
        let drained = self.context.gamepad_backend.poll(&mut self.context.input);
        self.context.input.finish_gamepad_poll(drained);
        let now = Instant::now();
        let (elapsed, fixed_steps) = self.timing.advance(now);
        self.next_frame = Some(now + FRAME_INTERVAL);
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
        self.update_pause(was_paused);
        if self.context.exit_requested {
            event_loop.exit();
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        let was_paused = self.paused();
        self.suspended = true;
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
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::RedrawRequested if !was_paused => self.redraw(),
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
                if event.state.is_pressed() {
                    if event.logical_key == Key::Named(NamedKey::Backspace) {
                        self.context.input.push_text("\u{8}");
                    } else if let Some(text) = &event.text {
                        self.context.input.push_text(text);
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
            WindowEvent::MouseInput { state, button, .. } if !self.suspended => {
                self.context
                    .input
                    .set_button(InputButton::Mouse(button), state.is_pressed());
            }
            WindowEvent::Occluded(occluded) => self.occluded = occluded,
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
        if let Some(window) = &self.context.window
            && !self.paused()
        {
            let now = Instant::now();
            let next_frame = self.next_frame.unwrap_or(now);
            if next_frame <= now {
                window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Wait);
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(next_frame));
            }
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EmptyGame;
    impl Game for EmptyGame {}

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
}
