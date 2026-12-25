//! Core window management and game loop for desktop games.

mod engine;
mod input;
mod timing;

pub use engine::{Context, Engine, EngineError, Game};
pub use input::{
    ButtonState, InputButton, InputState, KeyCode, LogicalPosition, MouseButton, PhysicalPosition,
    PhysicalSize,
};
