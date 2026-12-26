//! Window management, input, and rendering for desktop games.

mod animation;
mod assets;
mod atlas;
mod audio;
mod camera2d;
mod ecs;
mod engine;
mod input;
mod math;
mod network;
mod physics2d;
mod renderer;
mod scene;
mod sprite;
mod text;
mod timing;
mod ui;

pub use animation::{AnimationClip, AnimationError, AnimationPlayback, Animator, SpriteFrame};
pub use assets::{AssetError, AssetEvent, AssetId, AssetRequestId, AssetStore};
pub use audio::{AudioChannel, AudioClip, AudioError, AudioMixer, PlaybackSettings, SoundId};
pub use camera2d::Camera2d;
pub use ecs::{Entity, EntityError, Schedule, Velocity, World, movement_system};
pub use engine::{Context, Engine, EngineError, Game};
pub use input::{
    ButtonState, InputButton, InputState, KeyCode, LogicalPosition, MouseButton, PhysicalPosition,
    PhysicalSize,
};

pub use math::{Mat4, OrthographicCamera, Quat, Transform, Vec2, Vec3};
pub use physics2d::{Aabb2, Collider2d, Physics2d, RayHit2d, RigidBody2d};
pub use renderer::{DebugLine2d, FrameStatus, Mesh, RenderError, Renderer, Vertex};
pub use scene::{
    PrefabDocument, SceneDocument, SceneError, SceneInstance, SceneNode, SceneNodeComponents,
    WorldTransform,
};
pub use sprite::Sprite;
pub use text::TextRun;

pub use network::{MAX_MESSAGE_SIZE, TcpConnection};

pub use ui::{
    UiButton, UiColumn, UiEvent, UiFrame, UiId, UiItem, UiPanel, UiRect, UiResponse, UiState,
    logical_viewport,
};

mod tilemap;
pub use tilemap::{TileLayer, TileSet, Tilemap, TilemapDraw, TilemapError};
