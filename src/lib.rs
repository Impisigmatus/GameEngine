//! A desktop 2D game engine with a fixed-step runtime, ECS, and rendering.
//!
//! The default `desktop` feature provides the window runtime, renderer and audio.
//! [`World`] and [`Schedule`] are usable independently of the runtime.
//! [`AssetStore`] loads resources, [`SceneDocument`] describes a world, and
//! the desktop renderer draws sprites, tilemaps, lighting, and UI.
//!
//! [`TcpConnection`] frames application messages. Use [`SessionWorker`] for a
//! cancellable background session and [`SnapshotBuffer`] for playback of
//! decoded snapshots. Each application defines its gameplay protocol.
//!
//! ```
//! use game_engine::{Transform, Vec3, World};
//!
//! let mut world = World::new();
//! let player = world.spawn();
//! world.insert(player, Transform::default())?;
//! world.get_mut::<Transform>(player).unwrap().position = Vec3::X;
//! assert_eq!(world.get::<Transform>(player).unwrap().position, Vec3::X);
//! # Ok::<(), game_engine::EntityError>(())
//! ```

mod assets;
#[cfg(feature = "desktop")]
mod audio;
mod localization;
mod math;
mod network;
mod physics;
mod render;
mod runtime;
#[cfg(feature = "desktop")]
mod ui;
mod world;

pub use assets::{AssetError, AssetEvent, AssetId, AssetRequestId, AssetStore};
#[cfg(feature = "desktop")]
pub use audio::{
    AudioBus, AudioChannel, AudioClip, AudioError, AudioMixer, AudioPlaybackError, AudioStream,
    PlaybackSettings, SoundId, SpatialAudio2D, VoiceOptions,
};
pub use dpi::{LogicalPosition, PhysicalPosition, PhysicalSize};
pub use render::render_2d::animation::{
    AnimationClip, AnimationError, AnimationEvent, AnimationEventBatch, AnimationMarkerError,
    AnimationPlayback, AnimationStateMachine, Animator, SpriteFrame,
};
pub use render::render_2d::camera2d::Camera2d;
#[cfg(feature = "desktop")]
pub use render::render_2d::feel::SpriteFlash2d;
pub use render::render_2d::feel::{CameraShake2d, HitStop, Trail2d};
#[cfg(feature = "desktop")]
pub use render::render_2d::lighting::{
    AmbientLight2d, Lighting2d, LightingError, MAX_POINT_LIGHTS_2D, MultiLighting2d, PointLight2d,
};
#[cfg(feature = "desktop")]
pub use render::render_2d::material::{
    Material2dId, MaterialError2d, MaterialInputError2d, MaterialParameters2d, SpriteMaterial2d,
};
pub use render::render_2d::parallax::ParallaxLayer2d;
pub use render::render_2d::particles::{ParticleBurst2d, ParticleSystem2d};
#[cfg(feature = "desktop")]
pub use render::render_2d::post::{
    PixelPerfect2d, PostEffect2d, PostError, SceneTransition2d, TransitionKind2d,
};
#[cfg(feature = "desktop")]
pub use render::render_2d::target::{RenderTarget2dId, RenderTargetError};
#[cfg(feature = "desktop")]
pub use runtime::engine::{Context, Engine, EngineError, FrameProfile, Game};
pub use runtime::feel::{ActionTimeline, Easing, Timer, TimerTick, Tween, TweenValue};
#[cfg(feature = "desktop")]
pub use runtime::gamepad::{
    GamepadAxis, GamepadBinding, GamepadButton, GamepadDeadZones, GamepadError, GamepadId,
};
#[cfg(feature = "desktop")]
pub use runtime::input::{
    ButtonState, InputButton, InputState, KeyCode, ModifiersState, MouseButton,
};
pub use world::ecs::{Entity, EntityError, Schedule, Velocity, World, movement_system};
pub use world::inventory::{Inventory, InventoryCommand, InventoryError, ItemId, ItemStack};

pub use localization::{LocaleCatalog, LocaleError, Localizer};
pub use math::{Mat4, OrthographicCamera, Quat, Transform, Vec2, Vec3};
pub use physics::combat::{
    CombatError2d, CombatState2d, Combatant2d, HitEvent2d, Hitbox2d, Hurtbox2d,
    ProjectileContact2d, ProjectileHit2d, cast_projectile_2d,
};
pub use physics::contacts::{PhysicsState2d, TriggerEvent2d};
pub use physics::controller::{
    CharacterController2d, CharacterInput2d, CharacterState2d, CharacterTerrain2d,
};
pub use physics::ground_movement::{approach_ground_speed, move_top_down};
pub use physics::physics_2d::{Aabb2, Collider2d, Physics2d, RayHit2d, RigidBody2d};
pub use physics::shapes::{CollisionFilter2d, Sensor2d, Shape2d, ShapeCastHit2d, ShapeCollider2d};
#[cfg(feature = "desktop")]
pub use render::gpu_timer::GpuFrameProfile;
#[cfg(feature = "desktop")]
pub use render::render_2d::sprite::{NormalMap2d, Sprite};
#[cfg(feature = "desktop")]
pub use render::render_2d::text::TextRun;
#[cfg(feature = "desktop")]
pub use render::renderer::{
    DebugLine2d, Frame2d, FrameStatus, Mesh, PresentMode, RenderError, RenderOptions2d, Renderer,
    RendererOptions, SceneFrameProfile, SceneRenderError2d, Vertex,
};
pub use world::scene::{
    DocumentError, PrefabDocument, PrefabFile, ResolvedScene, SceneDocument, SceneError, SceneFile,
    SceneInstance, SceneNode, SceneNodeComponents, SceneReload, SceneReloadError, SceneReloadEvent,
    SceneReloadFile, SceneReloadTiming, SceneSlot, SceneSource, WorldTransform,
};

pub use network::session::{Reconnect, SessionWorker};
pub use network::snapshot::{SnapshotBuffer, SnapshotPair};
pub use network::{MAX_MESSAGE_SIZE, TcpConnection};

#[cfg(feature = "desktop")]
pub use render::render_2d::unicode_text::UnicodeTextRun;
#[cfg(feature = "desktop")]
pub use ui::layout::{
    UiAxis, UiContainer, UiDrawEntry, UiDrawItem, UiDrawList, UiNineSlice, UiScrollState,
    UiSliceQuad,
};
#[cfg(feature = "desktop")]
pub use ui::text_edit::{
    SystemClipboard, UiClipboard, UiClipboardError, UiTextEditResponse, UiTextEditState,
};
#[cfg(feature = "desktop")]
pub use ui::widgets::{
    UiModal, UiTheme, UiWidget, UiWidgetEvent, UiWidgetKind, UiWidgetResponse, UiWidgetState,
    UiWidgets,
};

#[cfg(feature = "desktop")]
pub use ui::{
    InventoryGrid, MinimapArea, MinimapMarker, MinimapView, UiButton, UiColumn, UiEvent, UiFocus,
    UiFrame, UiId, UiItem, UiNavInput, UiPanel, UiRect, UiResponse, UiState, logical_viewport,
};

pub use render::render_2d::tilemap::{TileLayer, TileSet, Tilemap, TilemapDraw, TilemapError};

pub use world::navigation::{
    NavigationGrid, PathSearch, PathStatus, RouteOptions, RouteSearch, RouteStatus,
};
#[cfg(feature = "desktop")]
pub use world::scene_2d::{BodyNode2d, SceneBindingError, SpriteNode2d, bind_2d_components};

#[cfg(feature = "diagnostics")]
pub use runtime::diagnostics::{
    ConsoleMode, DebugConsole, FieldInspector, InspectorError, write_panic_report,
};

pub use world::tiled::{
    TILED_CHUNK_SIZE, TiledCache, TiledCacheError, TiledChunk, TiledDiff, TiledImportOptions,
    TiledLayer, TiledMap, TiledObject, TiledProperties, TiledProperty, TiledShape, TiledWindow,
    TiledWindowTiming,
};

pub use world::materials::{
    MATERIAL_CHUNK_SIZE, MATERIAL_SIDE, MaterialCatalog, MaterialChunk, MaterialError,
    MaterialGrid, MaterialStep,
};

pub use world::perception::{
    GridSight2d, Noise2d, PerceptionMemory, PerceptionState, PerceptionThresholds, VisionCone2d,
    VisionObservation, grid_sight_2d,
};
