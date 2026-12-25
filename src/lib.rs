//! Core window management and game loop for desktop games.

mod engine;
mod timing;

pub use engine::{Context, Engine, EngineError, Game};
