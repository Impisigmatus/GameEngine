//! Window management, input, and rendering for desktop games.

mod assets;
mod audio;
mod math;
mod network;
mod physics;
mod render;
mod runtime;
mod ui;
mod world;

pub use assets::{AssetError, AssetEvent, AssetId, AssetRequestId, AssetStore};
pub use audio::{AudioChannel, AudioClip, AudioError, AudioMixer, PlaybackSettings, SoundId};
pub use render::render_2d::animation::{
    AnimationClip, AnimationError, AnimationPlayback, Animator, SpriteFrame,
};
pub use render::render_2d::camera2d::Camera2d;
pub use render::render_2d::lighting::{AmbientLight2d, Lighting2d, LightingError, PointLight2d};
pub use render::render_2d::particles::{ParticleBurst2d, ParticleSystem2d};
pub use runtime::engine::{Context, Engine, EngineError, FrameProfile, Game};
pub use runtime::input::{
    ButtonState, InputButton, InputState, KeyCode, LogicalPosition, MouseButton, PhysicalPosition,
    PhysicalSize,
};
pub use world::ecs::{Entity, EntityError, Schedule, Velocity, World, movement_system};
pub use world::inventory::{Inventory, InventoryCommand, InventoryError, ItemId, ItemStack};

pub use math::{Mat4, OrthographicCamera, Quat, Transform, Vec2, Vec3};
pub use physics::physics_2d::{Aabb2, Collider2d, Physics2d, RayHit2d, RigidBody2d};
pub use physics::top_down::move_top_down;
pub use render::gpu_timer::GpuFrameProfile;
pub use render::render_2d::sprite::{NormalMap2d, Sprite};
pub use render::render_2d::text::TextRun;
pub use render::renderer::{
    DebugLine2d, FrameStatus, Mesh, RenderError, Renderer, RendererOptions, Vertex,
};
pub use world::scene::{
    PrefabDocument, SceneDocument, SceneError, SceneInstance, SceneNode, SceneNodeComponents,
    SceneSlot, WorldTransform,
};

pub use network::session::{Reconnect, SessionWorker};
pub use network::snapshot::{SnapshotBuffer, SnapshotPair};
pub use network::{MAX_MESSAGE_SIZE, TcpConnection};

pub use ui::{
    InventoryGrid, MinimapArea, MinimapMarker, MinimapView, UiButton, UiColumn, UiEvent, UiFrame,
    UiId, UiItem, UiPanel, UiRect, UiResponse, UiState, logical_viewport,
};

pub use render::render_2d::tilemap::{TileLayer, TileSet, Tilemap, TilemapDraw, TilemapError};

pub use world::navigation::{NavigationGrid, PathSearch, PathStatus};
pub use world::scene_2d::{BodyNode2d, SceneBindingError, SpriteNode2d, bind_2d_components};
