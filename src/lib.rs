//! Window management, input, and rendering for desktop games.

mod assets;
mod atlas;
mod ecs;
mod engine;
mod input;
mod math;
mod network;
mod renderer;
mod sprite;
mod text;
mod timing;

pub use assets::{AssetError, AssetEvent, AssetId, AssetRequestId, AssetStore};
pub use ecs::{Entity, EntityError, Schedule, Velocity, World, movement_system};
pub use engine::{Context, Engine, EngineError, Game};
pub use input::{
    ButtonState, InputButton, InputState, KeyCode, LogicalPosition, MouseButton, PhysicalPosition,
    PhysicalSize,
};

pub use math::{Mat4, OrthographicCamera, Quat, Transform, Vec2, Vec3};
pub use renderer::{FrameStatus, Mesh, RenderError, Renderer, Vertex};
pub use sprite::Sprite;
pub use text::TextRun;

pub use network::{MAX_MESSAGE_SIZE, TcpConnection};
