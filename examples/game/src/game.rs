use std::{
    path::Path,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use game_engine::{
    Aabb2, AmbientLight2d, AssetEvent, AssetId, AssetRequestId, AssetStore, Camera2d, Collider2d,
    Context, DebugLine2d, Entity, FrameStatus, Game, GamepadButton, InputButton, KeyCode,
    Lighting2d, MouseButton, NormalMap2d, PhysicalSize, Physics2d, PointLight2d, Quat, Renderer,
    RigidBody2d, SceneInstance, Sprite, SpriteFrame, TileSet, TilemapDraw, Transform, Vec2, World,
    WorldTransform,
};

use crate::{
    audio::AudioDemo,
    multiplayer::Multiplayer,
    multiplayer::network::{
        NetworkClient, NetworkEvent, ResumeTicket, ServerTls, TILE_COUNT,
        protocol::{LobbyCommand, lobby_command::Action},
    },
    scenes::{LEVELS, LocalScene},
    ui::lobby::LobbyUi,
    ui::{
        connect::{ConnectAction, ConnectUi},
        debug::DebugUi,
        hud::DemoUi,
        navigation,
    },
};

pub(crate) const CHANGE_COLOR: &str = "change_color";
pub(crate) const MOVE_LEFT: &str = "move_left";
pub(crate) const MOVE_RIGHT: &str = "move_right";
pub(crate) const MOVE_UP: &str = "move_up";
pub(crate) const MOVE_DOWN: &str = "move_down";
pub(crate) const ROTATE_LEFT: &str = "rotate_left";
pub(crate) const ROTATE_RIGHT: &str = "rotate_right";
pub(crate) const SCALE_DOWN: &str = "scale_down";
pub(crate) const SCALE_UP: &str = "scale_up";

struct Resources {
    store: AssetStore,
    window_ready: Option<AssetId>,
    window_ready_request: Option<AssetRequestId>,
    sprite_request: Option<AssetRequestId>,
    sprite: Option<AssetId>,
    tile_request: Option<AssetRequestId>,
    normal_request: Option<AssetRequestId>,
    normal: Option<AssetId>,
    tiles: Option<(AssetId, TileSet)>,
    asset_status: &'static str,
    uploaded: bool,
}

impl Resources {
    fn request(audio: Option<&mut AudioDemo>, local_mode: bool, lighting_enabled: bool) -> Self {
        let root = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|directory| directory.join("resources")))
            .filter(|directory| directory.is_dir())
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"));
        let mut resources = Self {
            store: AssetStore::new(root),
            window_ready: None,
            window_ready_request: None,
            sprite_request: None,
            sprite: None,
            tile_request: None,
            normal_request: None,
            normal: None,
            tiles: None,
            asset_status: "LOADING SPRITES",
            uploaded: false,
        };
        resources.request_visuals(local_mode, lighting_enabled);
        resources.window_ready_request = resources.request_asset("text/window-ready.txt");
        if let Some(audio) = audio {
            audio.request(&mut resources.store);
        }
        resources
    }

    fn request_visuals(&mut self, local_mode: bool, lighting_enabled: bool) {
        let sprite_file = if local_mode {
            "textures/diamond.png"
        } else {
            "textures/player-animation.png"
        };
        self.sprite_request = self.request_asset(sprite_file);
        if !local_mode {
            self.tile_request = self.request_asset("textures/terrain.png");
            if lighting_enabled {
                self.normal_request = self.request_asset("textures/player-animation-normal.png");
            }
        }
        self.asset_status = if self.sprite_request.is_some() {
            "LOADING SPRITES"
        } else {
            "SPRITE LOAD FAILED"
        };
    }

    fn request_asset(&mut self, path: &str) -> Option<AssetRequestId> {
        self.store
            .request_load(path)
            .map_err(|error| {
                eprintln!("Could not request {path}: {error}");
            })
            .ok()
    }

    fn enter_network_mode(&mut self, renderer: &mut Renderer, lighting_enabled: bool) {
        if let Some(sprite) = self.sprite.take() {
            renderer.unload_sprite_texture(sprite);
            self.store.unload(sprite);
        }
        self.uploaded = false;
        self.request_visuals(false, lighting_enabled);
    }

    fn poll(
        &mut self,
        renderer: &mut Renderer,
        mut audio: Option<&mut AudioDemo>,
    ) -> Option<AssetId> {
        let mut initialized = None;
        for event in self.store.poll_events() {
            match event {
                AssetEvent::Loaded { request, id } if Some(request) == self.sprite_request => {
                    self.sprite = Some(id);
                    if let Err(error) = self.store.watch(id) {
                        eprintln!("Could not watch sprite: {error}");
                    }
                    if self.upload(renderer, id) {
                        initialized = Some(id);
                    }
                }
                AssetEvent::Loaded { request, id } if Some(request) == self.normal_request => {
                    match renderer.load_normal_map(&self.store, id) {
                        Ok(()) => self.normal = Some(id),
                        Err(error) => eprintln!("Normal map upload failed: {error}"),
                    }
                    self.store.unload(id);
                }
                AssetEvent::Loaded { request, id } if Some(request) == self.tile_request => {
                    match renderer.load_sprite_texture(&self.store, id) {
                        Ok(()) => {
                            let frames = (0..u32::from(TILE_COUNT))
                                .map(|column| SpriteFrame {
                                    x: column * 16,
                                    y: 0,
                                    width: 16,
                                    height: 16,
                                })
                                .collect();
                            let tileset = TileSet::new(frames).expect("valid demo tileset");
                            self.tiles = Some((id, tileset));
                        }
                        Err(error) => eprintln!("Tileset upload failed: {error}"),
                    }
                    self.store.unload(id);
                }
                AssetEvent::Loaded { request, id } => {
                    if audio
                        .as_mut()
                        .is_some_and(|demo| demo.loaded(&mut self.store, request, id))
                    {
                        continue;
                    }
                    if Some(request) == self.window_ready_request {
                        self.window_ready = Some(id);
                        if let Some(message) = self.store.get(id) {
                            println!("{}", String::from_utf8_lossy(&message).trim_end());
                        }
                    } else {
                        self.store.unload(id);
                    }
                }
                AssetEvent::LoadFailed { request, error } => {
                    if Some(request) == self.sprite_request {
                        self.asset_status = "SPRITE LOAD FAILED";
                    }
                    eprintln!("Asset loading failed: {error}");
                }
                AssetEvent::Reloaded { id } if Some(id) == self.sprite => {
                    let already_uploaded = self.uploaded;
                    if self.upload(renderer, id) {
                        println!("Sprite reloaded.");
                        if !already_uploaded {
                            initialized = Some(id);
                        }
                    }
                }
                AssetEvent::Reloaded { .. } => {}
                AssetEvent::ReloadFailed { error, .. } => {
                    eprintln!("Asset refresh failed: {error}");
                }
            }
        }
        initialized
    }

    fn upload(&mut self, renderer: &mut Renderer, id: AssetId) -> bool {
        match renderer.load_sprite_texture(&self.store, id) {
            Ok(()) => {
                self.uploaded = true;
                self.asset_status = "SPRITES READY";
                true
            }
            Err(error) => {
                eprintln!("Sprite upload failed: {error}");
                self.asset_status = if self.uploaded {
                    "SPRITE RELOAD FAILED"
                } else {
                    "SPRITE LOAD FAILED"
                };
                false
            }
        }
    }

    fn texture(&self) -> Option<AssetId> {
        self.sprite.filter(|_| self.uploaded)
    }
}

#[derive(Default)]
pub(crate) struct ExampleGame {
    local_mode: bool,
    network: Option<NetworkClient>,
    server_tls: Option<ServerTls>,
    resume_ticket: Option<ResumeTicket>,
    pending_connection: Option<NetworkClient>,
    network_workers: Vec<JoinHandle<()>>,
    connect_ui: Option<ConnectUi>,
    multiplayer: Multiplayer,
    lobby_ui: LobbyUi,
    resources: Option<Resources>,
    graphics: Option<Renderer>,
    audio_enabled: bool,
    lighting_enabled: bool,
    frame_stats: Option<Vec<Duration>>,
    settings: crate::settings::GameSettings,
    settings_path: Option<std::path::PathBuf>,
    settings_ui: crate::ui::settings::SettingsUi,
    audio: Option<AudioDemo>,
    ui: DemoUi,
    debug_ui: DebugUi,
    world: World,
    physics: Physics2d,
    show_physics: bool,
    player: Option<Entity>,
    camera: Camera2d,
    camera_target: Option<Entity>,
    local_bounds: Option<Aabb2>,
    scene: SceneInstance,
    scene_index: Option<usize>,
    player_spawn: Transform,
    first_frame: bool,
    alternate_color: bool,
    last_focus: Option<bool>,
    last_size: Option<PhysicalSize<u32>>,
    first_fixed_step: bool,
    release_gameplay: bool,
}

impl ExampleGame {
    pub(crate) fn new(
        network: Option<(NetworkClient, JoinHandle<()>)>,
        audio_enabled: bool,
        particles_enabled: bool,
        lighting_enabled: bool,
        frame_stats: bool,
    ) -> Self {
        let mut multiplayer = Multiplayer::default();
        if !particles_enabled {
            multiplayer.particles = game_engine::ParticleSystem2d::new(0, 1);
        }
        let (network, worker) = network.unzip();
        Self {
            local_mode: network.is_none(),
            network_workers: worker.into_iter().collect(),
            audio_enabled,
            lighting_enabled,
            frame_stats: frame_stats.then(Vec::new),
            multiplayer,
            network,
            ..Self::default()
        }
    }

    pub(crate) fn with_server_tls(mut self, tls: Option<ServerTls>) -> Self {
        self.server_tls = tls;
        self
    }

    pub(crate) fn with_settings(
        mut self,
        settings: crate::settings::GameSettings,
        path: std::path::PathBuf,
    ) -> Self {
        self.settings = settings;
        self.settings_path = Some(path);
        self
    }

    fn reap_workers(&mut self) {
        let mut index = 0;
        while index < self.network_workers.len() {
            if self.network_workers[index].is_finished() {
                if self.network_workers.swap_remove(index).join().is_err() {
                    eprintln!("Network worker panicked.");
                }
            } else {
                index += 1;
            }
        }
    }

    fn update_connection(&mut self, input: &game_engine::InputState) {
        let ui = self.connect_ui.as_mut().expect("connection dialog is open");
        let attempt = match ui.update(input, self.pending_connection.is_some()) {
            Some(ConnectAction::Cancel) => {
                self.pending_connection = None;
                self.connect_ui = None;
                self.resume_ticket = None;
                return;
            }
            Some(ConnectAction::Connect(address)) => Some(NetworkClient::start_with_tls(
                address,
                self.server_tls.clone(),
            )),
            Some(ConnectAction::Reconnect) => {
                self.resume_ticket.as_ref().map(ResumeTicket::reconnect)
            }
            None => None,
        };
        if let Some(attempt) = attempt {
            match attempt {
                Ok((client, worker)) => {
                    self.pending_connection = Some(client);
                    self.network_workers.push(worker);
                    return;
                }
                Err(error) => {
                    eprintln!("Could not start connection: {error}");
                    ui.failed("COULD NOT START CONNECTION");
                    return;
                }
            }
        }

        let Some(client) = &mut self.pending_connection else {
            return;
        };
        let failure = match client.worker.try_result() {
            Ok(Err(error)) => {
                eprintln!("Could not connect: {error}");
                Some(match error.kind() {
                    std::io::ErrorKind::ConnectionRefused => "SERVER REFUSED CONNECTION",
                    std::io::ErrorKind::TimedOut => "CONNECTION TIMED OUT",
                    std::io::ErrorKind::InvalidData => "INCOMPATIBLE SERVER OR INVALID RESPONSE",
                    std::io::ErrorKind::ConnectionAborted if self.resume_ticket.is_some() => {
                        "COULD NOT RESTORE YOUR PLACE"
                    }
                    std::io::ErrorKind::ConnectionAborted => "SERVER REJECTED CONNECTION",
                    _ => "CONNECTION FAILED. TRY AGAIN",
                })
            }
            Ok(Ok(())) | Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                Some("CONNECTION CLOSED. TRY AGAIN")
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => None,
        };
        if let Some(message) = failure {
            ui.failed(message);
            self.pending_connection = None;
            return;
        }
        let ready = client.lobby.borrow().as_ref().is_some_and(|view| {
            self.resume_ticket.is_none()
                || (view.state.playing
                    && client
                        .snapshots
                        .borrow()
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.membership == view.membership))
        });
        if ready {
            self.enter_network_mode();
        }
    }

    fn enter_network_mode(&mut self) {
        self.network = self.pending_connection.take();
        self.connect_ui = None;
        self.resume_ticket = None;
        if !self.local_mode {
            return;
        }
        self.local_mode = false;
        self.world = World::new();
        self.player = None;
        self.local_bounds = None;
        self.scene = SceneInstance::default();
        self.scene_index = None;
        self.camera.reset();
        self.camera_target = None;
        self.ui = DemoUi::default();
        if let (Some(resources), Some(renderer)) = (&mut self.resources, &mut self.graphics) {
            resources.enter_network_mode(renderer, self.lighting_enabled);
        }
    }

    fn poll_network(&mut self, elapsed: Duration) {
        let Some(client) = &mut self.network else {
            return;
        };
        if client.lobby.has_changed().unwrap_or(false)
            && let Some(view) = client.lobby.borrow_and_update().clone()
        {
            if view.membership != self.lobby_ui.membership()
                || view.state.playing != self.lobby_ui.playing()
            {
                self.multiplayer.clear(&mut self.world);
                self.debug_ui.clear_network();
                self.camera.reset();
                self.camera_target = None;
                self.ui = DemoUi::default();
            }
            self.lobby_ui.refresh(view);
        }
        let membership = self.lobby_ui.membership();
        for event in client.events.try_iter() {
            match event {
                NetworkEvent::Connected(id) => {
                    self.multiplayer.own_id = Some(id);
                    println!("Connected to game server as player {id}.");
                }
                NetworkEvent::EchoReceived => println!("Server echo received."),
                NetworkEvent::RoundTrip(rtt) => {
                    self.debug_ui.rtt = Some(rtt);
                    println!("Network RTT: {rtt:?}");
                }
                NetworkEvent::LobbyError(epoch, reason) if epoch == membership => {
                    self.lobby_ui.error(reason)
                }
                NetworkEvent::Zone(epoch, event) if epoch == membership => println!(
                    "Player {} {} zone {} (transition {})",
                    event.player_id,
                    if event.entered { "entered" } else { "left" },
                    event.zone_id,
                    event.transition,
                ),
                NetworkEvent::LobbyError(..) | NetworkEvent::Zone(..) => {}
            }
        }
        let now = Instant::now();
        self.multiplayer.interpolate(now, elapsed, &mut self.world);
        if client.snapshots.has_changed().unwrap_or(false)
            && let Some(texture) = self.resources.as_ref().and_then(Resources::texture)
            && self.lobby_ui.playing()
            && let Some(snapshot) = client.snapshots.borrow_and_update().clone()
            && snapshot.membership == membership
        {
            let previous_respawn = self.multiplayer.own_respawn_epoch();
            if snapshot.state.transition != self.multiplayer.transition {
                self.debug_ui.clear_network();
            }
            self.debug_ui.snapshot_at = Some(snapshot.received_at);
            self.multiplayer.apply(
                snapshot.state,
                snapshot.received_at,
                &mut self.world,
                texture,
            );
            if previous_respawn.is_some()
                && self.multiplayer.own_respawn_epoch() != previous_respawn
            {
                self.camera.reset();
            }
        }
        match client.worker.try_result() {
            Ok(Err(error)) => eprintln!("Network disconnected: {error}"),
            Ok(Ok(())) => println!("Network disconnected."),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                eprintln!("Network worker stopped unexpectedly.");
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return,
        }
        self.resume_ticket = self
            .lobby_ui
            .playing()
            .then(|| client.resume_ticket())
            .flatten();
        if self.resume_ticket.is_some() {
            self.connect_ui = Some(ConnectUi::reconnect());
        }
        self.network = None;
        self.debug_ui.clear_network();
        self.multiplayer.clear(&mut self.world);
        self.camera.reset();
        self.camera_target = None;
        self.multiplayer.own_id = None;
        self.lobby_ui.disconnected();
    }
}

impl ExampleGame {
    fn load_local_scene(&mut self, index: usize) {
        let Some(resources) = &mut self.resources else {
            return;
        };
        let Some(texture) = resources.texture() else {
            return;
        };
        match LocalScene::load(&mut resources.store, texture, index) {
            Ok(level) => {
                self.local_bounds = local_camera_bounds(&level.world);
                self.world = level.world;
                self.player = Some(level.player);
                self.player_spawn = level.spawn;
                self.scene = level.instance;
                self.scene_index = Some(index);
                println!("Loaded scene: {}", LEVELS[index].1);
            }
            Err(error) => eprintln!("Could not load {}: {error:#}", LEVELS[index].0),
        }
    }

    fn scene_light(&self, now: Instant) -> Option<(PointLight2d, Vec<Aabb2>)> {
        if !self.lighting_enabled {
            return None;
        }
        let player = self.player.or_else(|| self.multiplayer.own_entity())?;
        let location = self.world.get::<Transform>(player)?.position.truncate();
        let occluders = if let Some(scene) = &self.multiplayer.geometry {
            scene
                .colliders
                .iter()
                .copied()
                .chain(self.multiplayer.platform_bounds(now))
                .collect()
        } else {
            self.world
                .query::<Collider2d>()
                .filter_map(|(entity, collider)| {
                    if entity == player {
                        return None;
                    }
                    collider.bounds(self.world.get::<Transform>(entity)?)
                })
                .collect()
        };
        let light = PointLight2d {
            position: location + Vec2::Y * 0.32,
            color: [1.0, 0.90, 0.72],
            intensity: 1.65,
            radius: 1.5,
            height: 0.45,
        };
        Some((light, occluders))
    }

    fn debug_lines(&self, ctx: &Context) -> Vec<DebugLine2d> {
        if let Some(scene) = &self.multiplayer.geometry {
            return scene
                .colliders
                .iter()
                .flat_map(|bounds| collider_lines(bounds.min(), bounds.max(), [0.2, 1.0, 0.2]))
                .chain(collider_lines(
                    scene.exit.min(),
                    scene.exit.max(),
                    [1.0, 0.7, 0.04],
                ))
                .chain(scene.slopes.iter().map(|&(from, to)| DebugLine2d {
                    start: from,
                    end: to,
                    color: [0.24, 0.82, 1.0],
                }))
                .chain(scene.ladders.iter().flat_map(|bounds| {
                    collider_lines(bounds.min(), bounds.max(), [0.86, 0.74, 0.40])
                }))
                .chain(self.multiplayer.practice_target().into_iter().flat_map(
                    |(bounds, health)| {
                        let color = if health > 0 {
                            [1.0, 0.4, 0.21]
                        } else {
                            [0.36, 0.36, 0.36]
                        };
                        collider_lines(bounds.min(), bounds.max(), color)
                    },
                ))
                .chain(scene.zones.iter().flat_map(|bounds| {
                    collider_lines(bounds.min(), bounds.max(), [0.9, 0.32, 0.95])
                }))
                .chain(
                    self.multiplayer
                        .platform_bounds(Instant::now())
                        .flat_map(|bounds| {
                            collider_lines(bounds.min(), bounds.max(), [0.24, 0.82, 1.0])
                        }),
                )
                .collect();
        }
        if !self.show_physics && !self.debug_ui.visible {
            return Vec::new();
        }
        let mut lines = Vec::new();
        for (entity, collider) in self.world.query::<Collider2d>() {
            let Some(bounds) = self
                .world
                .get::<Transform>(entity)
                .and_then(|transform| collider.bounds(transform))
            else {
                continue;
            };
            lines.extend(collider_lines(bounds.min(), bounds.max(), [0.2, 1.0, 0.2]));
        }
        if let Some(origin) = ctx.input().cursor_position_physical().and_then(|cursor| {
            self.camera
                .projection()
                .screen_to_world(cursor, ctx.window().inner_size())
        }) {
            let hit = self.physics.raycast(&self.world, origin, Vec2::NEG_Y, 2.0);
            let end = hit.map_or(origin - Vec2::Y * 2.0, |hit| hit.point);
            let color = [1.0, 0.75, 0.1];
            lines.push(DebugLine2d {
                start: origin,
                end,
                color,
            });
            if hit.is_some() {
                let half_width = Vec2::X * 0.035;
                lines.push(DebugLine2d {
                    start: end - half_width,
                    end: end + half_width,
                    color,
                });
            }
        }
        lines
    }
}

fn local_camera_bounds(world: &World) -> Option<Aabb2> {
    let (min, max) = world
        .query::<Sprite>()
        .filter_map(|(entity, sprite)| {
            let matrix = world.get::<WorldTransform>(entity)?.0;
            let half = sprite.size * 0.5;
            let corners = [
                -half,
                Vec2::new(half.x, -half.y),
                half,
                Vec2::new(-half.x, half.y),
            ];
            let mut corners = corners
                .into_iter()
                .map(|point| matrix.transform_point3(point.extend(0.0)).truncate());
            let first = corners.next()?;
            Some(corners.fold((first, first), |(min, max), point| {
                (min.min(point), max.max(point))
            }))
        })
        .reduce(|(min, max), (next_min, next_max)| (min.min(next_min), max.max(next_max)))?;
    Aabb2::new(min, max)
}

fn collider_lines(min: Vec2, max: Vec2, color: [f32; 3]) -> [DebugLine2d; 4] {
    let corners = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)];
    std::array::from_fn(|index| DebugLine2d {
        start: corners[index],
        end: corners[(index + 1) % corners.len()],
        color,
    })
}

impl Game for ExampleGame {
    fn start(&mut self, ctx: &mut Context) {
        self.settings.apply_controls(ctx);
        ctx.set_fullscreen(self.settings.fullscreen);
        if self.audio_enabled {
            match AudioDemo::new() {
                Ok(audio) => self.audio = Some(audio),
                Err(error) => eprintln!("Audio unavailable: {error:#}"),
            }
        }
        self.resources = Some(Resources::request(
            self.audio.as_mut(),
            self.local_mode,
            self.lighting_enabled,
        ));
        match pollster::block_on(Renderer::new(ctx.window())) {
            Ok(renderer) => self.graphics = Some(renderer),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        if !self.first_fixed_step {
            self.first_fixed_step = true;
            println!("Fixed timestep: {:?}", ctx.delta_time());
        }

        let input = ctx.input();
        let timestep = ctx.delta_time();
        let delta = timestep.as_secs_f32();
        let axis = |positive, negative| {
            i8::from(input.action(positive).held) - i8::from(input.action(negative).held)
        };
        let menu_blocks = self.settings_ui.blocks_input(input)
            || self.connect_ui.is_some()
            || self.ui.menu_open
            || (!self.local_mode && !self.lobby_ui.playing())
            || input.button(InputButton::Key(KeyCode::Escape)).pressed
            || input.action(navigation::MENU).pressed;
        let gameplay_blocked = menu_blocks || self.release_gameplay;
        if menu_blocks {
            self.release_gameplay = true;
        } else if self.release_gameplay
            && !crate::settings::ACTIONS
                .iter()
                .any(|action| input.action(action).held)
        {
            // Consume this final blocked tick too, including any queued press edges.
            self.release_gameplay = false;
        }
        let horizontal = if gameplay_blocked {
            0
        } else {
            axis(MOVE_RIGHT, MOVE_LEFT)
        };
        if let Some(client) = &self.network {
            let jump = !gameplay_blocked && input.action(MOVE_UP).pressed;
            let crouch = !gameplay_blocked && input.action(MOVE_DOWN).held;
            let pressed = |key| !gameplay_blocked && input.button(InputButton::Key(key)).pressed;
            let held = |key| !gameplay_blocked && input.button(InputButton::Key(key)).held;
            let sample = crate::multiplayer::SampledInput {
                horizontal: i32::from(horizontal),
                jump,
                crouch,
                attack: pressed(KeyCode::KeyJ),
                vertical: i32::from(held(KeyCode::KeyE)) - i32::from(held(KeyCode::KeyQ)),
            };
            if let Some(command) = self.multiplayer.sample_input(sample, timestep, false) {
                client.set_input(self.lobby_ui.membership(), command);
            }
            return;
        }
        if menu_blocks {
            return;
        }
        let Some(player) = self.player else {
            return;
        };
        let reset = !gameplay_blocked
            && (input.button(InputButton::Key(KeyCode::KeyR)).pressed
                || input.action(navigation::RESET).pressed);
        let body = self
            .world
            .get_mut::<RigidBody2d>(player)
            .expect("player has a body");
        if reset {
            self.camera.reset();
            body.velocity = Vec2::ZERO;
        }
        body.velocity.x = f32::from(horizontal);

        let transform = self
            .world
            .get_mut::<Transform>(player)
            .expect("player has transform");
        if reset {
            *transform = self.player_spawn;
        }
        let rotation = f32::from(axis(ROTATE_LEFT, ROTATE_RIGHT));
        if rotation != 0.0 {
            transform.rotation =
                (Quat::from_rotation_z(rotation * delta * 2.0) * transform.rotation).normalize();
        }
        let scale = f32::from(axis(SCALE_UP, SCALE_DOWN));
        if scale != 0.0 {
            let size = (transform.scale.x * (scale * delta).exp()).clamp(0.25, 4.0);
            transform.scale.x = size;
            transform.scale.y = size;
        }
        self.physics.step(&mut self.world, timestep);
        if let Err(error) = self.scene.update_transforms(&mut self.world) {
            eprintln!("Could not update scene transforms: {error:#}");
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        self.reap_workers();
        if let (Some(resources), Some(renderer)) = (&mut self.resources, &mut self.graphics)
            && resources.poll(renderer, self.audio.as_mut()).is_some()
            && self.local_mode
        {
            self.load_local_scene(0);
        }
        self.multiplayer
            .advance_animations(ctx.delta_time(), &mut self.world);
        let lobby_was_open = !self.local_mode && !self.lobby_ui.playing();
        self.poll_network(ctx.frame_time());
        self.release_gameplay |= lobby_was_open || self.connect_ui.is_some();
        let blocked_settings = self.settings_ui.blocks_input(ctx.input());
        if self.connect_ui.is_none()
            && self.settings_ui.update(ctx, &mut self.settings)
            && let Some(path) = &self.settings_path
            && let Err(error) = self.settings.save(path)
        {
            eprintln!("Could not save settings: {error}");
        }
        if blocked_settings || self.settings_ui.open {
            self.release_gameplay = true;
            return;
        }
        let input = ctx.input();
        let show_debug = self.connect_ui.is_none()
            && (self.local_mode || self.lobby_ui.playing())
            && !self.ui.menu_open
            && !input.button(InputButton::Key(KeyCode::Escape)).pressed;
        self.debug_ui.update(
            input,
            &self.world,
            ctx.frame_profile(),
            self.multiplayer.last_correction(),
            show_debug,
        );
        if self.connect_ui.is_some() {
            self.update_connection(input);
            return;
        }
        if let Some(audio) = &mut self.audio {
            if input.button(InputButton::Key(KeyCode::KeyM)).pressed {
                audio.toggle_mute();
            }
            if input.button(InputButton::Key(KeyCode::Equal)).pressed {
                audio.change_volume(true);
            }
            if input.button(InputButton::Key(KeyCode::Minus)).pressed {
                audio.change_volume(false);
            }
            audio.update();
        }
        if !self.local_mode && !self.lobby_ui.playing() {
            let (command, quit) = self.lobby_ui.update(input, self.multiplayer.own_id);
            if let Some(command) = command
                && let Some(client) = &self.network
                && !client.lobby_command(self.lobby_ui.membership(), command)
            {
                self.lobby_ui.error("COULD NOT SEND COMMAND");
            }
            if quit {
                ctx.request_exit();
            }
            return;
        }
        let was_open = self.ui.menu_open;
        let menu = self.ui.update(input, !self.local_mode);
        self.release_gameplay |= menu.blocks_gameplay;
        if menu.connect {
            self.connect_ui = Some(ConnectUi::default());
            return;
        }
        if menu.leave_room
            && let Some(client) = &self.network
            && !client.lobby_command(
                self.lobby_ui.membership(),
                LobbyCommand {
                    action: Action::Leave as i32,
                    ..LobbyCommand::default()
                },
            )
        {
            eprintln!("Could not send leave command.");
        }
        if !was_open
            && menu.blocks_gameplay
            && let Some(client) = &self.network
            && let Some(command) = self.multiplayer.sample_input(
                crate::multiplayer::SampledInput::default(),
                Duration::ZERO,
                true,
            )
        {
            client.set_input(self.lobby_ui.membership(), command);
        }
        if menu.quit {
            ctx.request_exit();
            return;
        }

        let pad_level = self.local_mode
            && !menu.blocks_gameplay
            && !self.release_gameplay
            && input.action(navigation::LEVEL).pressed;
        let rumble = pad_level
            .then(|| {
                input
                    .gamepads()
                    .find(|&id| input.gamepad_button(id, GamepadButton::North).pressed)
            })
            .flatten();
        if !menu.blocks_gameplay
            && self.local_mode
            && (input.button(InputButton::Key(KeyCode::Tab)).pressed || pad_level)
        {
            self.load_local_scene(
                self.scene_index
                    .map_or(0, |index| (index + 1) % LEVELS.len()),
            );
        }
        if !menu.blocks_gameplay
            && self.local_mode
            && input.button(InputButton::Key(KeyCode::F1)).pressed
        {
            self.show_physics = !self.show_physics;
        }
        if !menu.blocks_gameplay
            && !self.debug_ui.response.captures_pointer
            && input.action(CHANGE_COLOR).pressed
        {
            self.alternate_color = !self.alternate_color;
            println!("Color changed.");
            if let Some(audio) = &mut self.audio {
                audio.play_effect();
            }
        }

        if !menu.blocks_gameplay {
            if input.button(InputButton::Key(KeyCode::KeyC)).pressed {
                self.camera.zoom(0.8);
            }
            if input.button(InputButton::Key(KeyCode::KeyV)).pressed {
                self.camera.zoom(1.25);
            }
        }
        let target = self.player.or_else(|| self.multiplayer.own_entity());
        if self.camera_target != target {
            self.camera.reset();
            self.camera_target = target;
        }
        let bounds = self
            .multiplayer
            .geometry
            .as_ref()
            .and_then(|scene| scene.tilemap.bounds())
            .or(self.local_bounds);
        let position = target
            .and_then(|entity| self.world.get::<Transform>(entity))
            .map_or(Vec2::ZERO, |transform| transform.position.truncate());
        self.camera.update(
            position,
            bounds,
            ctx.window().inner_size(),
            ctx.frame_time(),
        );

        if !menu.blocks_gameplay
            && !self.debug_ui.response.captures_pointer
            && input.button(InputButton::Mouse(MouseButton::Left)).pressed
            && let Some(position) = input.cursor_position_physical()
            && let Some(world) = self
                .camera
                .projection()
                .screen_to_world(position, ctx.window().inner_size())
        {
            println!("Cursor: ({:.2}, {:.2}) world units", world.x, world.y);
        }

        let focused = input.is_focused();
        if self.last_focus.replace(focused) != Some(focused) {
            println!("Window focused: {focused}");
        }

        let size = input.window_size();
        if self.last_size.replace(size) != Some(size) {
            println!(
                "Window size: {}×{} physical pixels",
                size.width, size.height
            );
        }
        if let Some(id) = rumble {
            // Some controllers do not support force feedback.
            let _ = ctx.rumble(id, 0.3, 0.15, Duration::from_millis(120));
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let light = self.scene_light(Instant::now());
        if let (Some(entity), Some(normal)) = (
            self.multiplayer.own_entity(),
            self.resources
                .as_ref()
                .and_then(|resources| resources.normal),
        ) && self.world.get::<NormalMap2d>(entity).is_none()
        {
            self.world
                .insert(entity, NormalMap2d(normal))
                .expect("own player exists");
        }
        let lines = self.debug_lines(ctx);
        let Some(renderer) = &mut self.graphics else {
            return;
        };
        let color = if self.alternate_color {
            [0.085, 0.026, 0.091, 1.0]
        } else {
            [0.016, 0.030, 0.058, 1.0]
        };
        let status = self
            .resources
            .as_ref()
            .map_or("LOADING SPRITES", |resources| resources.asset_status);
        let mode = if self.local_mode {
            self.scene_index
                .map_or("LOCAL", |index| LEVELS[index].1)
                .to_owned()
        } else if self.multiplayer.own_id.is_some() {
            format!(
                "ONLINE / {} PLAYERS / LEVEL {}{}",
                self.multiplayer.player_count(),
                self.multiplayer
                    .geometry
                    .as_ref()
                    .map_or(0, |scene| scene.id),
                self.multiplayer.zone_status.map_or("", |entered| {
                    if entered {
                        " / IN ZONE"
                    } else {
                        " / OUTSIDE ZONE"
                    }
                })
            )
        } else if self.network.is_some() {
            "CONNECTING".to_owned()
        } else {
            "DISCONNECTED".to_owned()
        };
        let pad_connected = ctx.input().gamepads().next().is_some();
        let [left, right, jump, crouch] = if pad_connected {
            &self.settings.pad.bindings
        } else {
            &self.settings.keys
        };
        let controls = if self.local_mode && pad_connected {
            format!("{left}/{right}: MOVE   NORTH: LEVEL   WEST: RESET")
        } else if self.local_mode {
            format!("{left}/{right}: MOVE  TAB: LEVEL  F1: COLLIDERS")
        } else {
            {
                let target = self
                    .multiplayer
                    .practice_target()
                    .map_or(0, |(_, health)| health);
                format!(
                    "{left}/{right}: MOVE  {jump}: JUMP  {crouch}: CROUCH  E/Q: CLIMB  J: ATTACK  TARGET: {target}/3"
                )
            }
        };
        let shortcuts = if pad_connected {
            "START: MENU   SELECT: SETTINGS"
        } else {
            "ESC: MENU   F2: DEBUG   F3: SETTINGS"
        };
        let caption = format!(
            "{mode}   FPS: {:.0}\n{status}   {shortcuts}\n{controls}",
            ctx.fps()
        );
        let lobby_screen = (!self.local_mode && !self.lobby_ui.playing())
            .then(|| self.lobby_ui.screen(self.multiplayer.own_id));
        let settings_labels = self.settings_ui.labels(&self.settings);
        let (mut ui, mut ui_response) = if self.settings_ui.open {
            (
                self.settings_ui.frame(ctx.input(), &settings_labels),
                self.settings_ui.response,
            )
        } else if let Some(connect) = &self.connect_ui {
            (
                connect.frame(ctx.input(), self.pending_connection.is_some()),
                connect.response,
            )
        } else if let Some(screen) = &lobby_screen {
            let mut frame = screen.frame(ctx.input());
            self.lobby_ui.draw_focus(&mut frame);
            (frame, self.lobby_ui.response)
        } else {
            (
                self.ui.frame(
                    ctx.input(),
                    &caption,
                    !self.local_mode,
                    self.lobby_ui.save_code(),
                ),
                self.ui.response(),
            )
        };
        if self.debug_ui.visible
            && !self.settings_ui.open
            && self.connect_ui.is_none()
            && lobby_screen.is_none()
            && !self.ui.menu_open
        {
            self.debug_ui.append(ctx.input(), &mut ui);
            ui_response = self.debug_ui.response;
        }
        let tilemap = self
            .multiplayer
            .geometry
            .as_ref()
            .zip(
                self.resources
                    .as_ref()
                    .and_then(|resources| resources.tiles.as_ref()),
            )
            .map(|(scene, (texture, tileset))| TilemapDraw {
                map: &scene.tilemap,
                tileset,
                texture: *texture,
            });
        let scene = (&self.world, tilemap);
        let camera = self.camera.projection();
        let ui = (&ui, ui_response);
        let particles = &self.multiplayer.particles;
        let result = if let Some((point, occluders)) = &light {
            renderer.render_tilemap_with_lighting(
                color,
                scene,
                camera,
                &lines,
                ui,
                (
                    particles,
                    Lighting2d {
                        ambient: AmbientLight2d([0.24, 0.27, 0.35]),
                        point: Some(*point),
                        occluders,
                    },
                ),
            )
        } else {
            renderer.render_tilemap_with_particles(color, scene, camera, &lines, ui, particles)
        };
        match result {
            Ok(FrameStatus::Presented) => {}
            Ok(FrameStatus::Skipped) => return,
            Err(error) => {
                ctx.request_exit_with_error(error.into());
                return;
            }
        }

        if (self.local_mode || self.lobby_ui.playing())
            && let Some(samples) = &mut self.frame_stats
            && !ctx.frame_time().is_zero()
        {
            samples.push(ctx.frame_time());
            if samples.len() == 480 {
                samples.sort_unstable();
                let millis = |rank: usize| samples[rank - 1].as_secs_f64() * 1000.0;
                let late = samples
                    .iter()
                    .filter(|sample| **sample > Duration::from_micros(16_667))
                    .count();
                println!(
                    "480 frames: p50={:.2} ms p95={:.2} ms p99={:.2} ms over 16.67 ms={late}",
                    millis(240),
                    millis(456),
                    millis(476),
                );
                samples.clear();
            }
        }
        if !self.first_frame && !ctx.frame_time().is_zero() {
            self.first_frame = true;
            println!("Frame time: {:?}, FPS: {:.1}", ctx.frame_time(), ctx.fps());
        }
    }

    fn shutdown(&mut self, _ctx: &mut Context) {
        self.network = None;
        self.pending_connection = None;
        for worker in self.network_workers.drain(..) {
            if worker.join().is_err() {
                eprintln!("Network worker panicked.");
            }
        }
        if let Some(audio) = self.audio.take() {
            audio.stop();
        }
        if let Some(mut resources) = self.resources.take() {
            if let Some(sprite) = resources.sprite {
                if let Some(renderer) = &mut self.graphics {
                    renderer.unload_sprite_texture(sprite);
                }
                resources.store.unload(sprite);
            }
            if let Some(id) = resources.window_ready {
                resources.store.unload(id);
            }
        }
        println!("Game closed.");
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn failed_scene_transition_keeps_the_active_world() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("game-engine-scene-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
        for file in [
            "scenes/level-one.json",
            "prefabs/beacon.json",
            "textures/diamond.png",
        ] {
            let destination = root.join(file);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(original.join(file), destination).unwrap();
        }
        fs::write(root.join("scenes/level-two.json"), b"broken scene").unwrap();
        let mut store = AssetStore::new(root.clone());
        let texture = store.load("textures/diamond.png").unwrap();
        let mut game = ExampleGame {
            local_mode: true,
            resources: Some(Resources {
                tile_request: None,
                normal_request: None,
                normal: None,
                tiles: None,
                store,
                window_ready: None,
                window_ready_request: None,
                sprite_request: None,
                sprite: Some(texture),
                asset_status: "SPRITES READY",
                uploaded: true,
            }),
            ..ExampleGame::default()
        };
        game.load_local_scene(0);
        let player = game.player.unwrap();
        game.load_local_scene(1);
        assert_eq!(game.scene_index, Some(0));
        assert_eq!(game.player, Some(player));
        assert!(game.world.contains(player));
        drop(game);
        fs::remove_dir_all(root).unwrap();
    }
}
