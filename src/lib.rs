//! Window management, input, and rendering for desktop games.

mod engine;
mod input;
mod math;
mod renderer;
mod timing;

pub use engine::{Context, Engine, EngineError, Game};
pub use input::{
    ButtonState, InputButton, InputState, KeyCode, LogicalPosition, MouseButton, PhysicalPosition,
    PhysicalSize,
};

pub use math::{Mat4, OrthographicCamera, Quat, Transform, Vec2, Vec3};
pub use renderer::{FrameStatus, Mesh, RenderError, Renderer, Vertex};
