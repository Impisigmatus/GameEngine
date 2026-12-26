use std::{path::Path, time::Instant};

use game_engine::{
    AssetEvent, AssetId, AssetRequestId, AssetStore, Collider2d, Context, DebugLine2d, Entity,
    FrameStatus, Game, InputButton, KeyCode, MouseButton, OrthographicCamera, PhysicalSize,
    Physics2d, Quat, Renderer, RigidBody2d, Sprite, Transform, Vec2, Vec3, World,
};

use crate::{
    audio_demo::AudioDemo,
    multiplayer::Multiplayer,
    network::{NetworkClient, NetworkEvent, protocol::InputCommand},
    ui_demo::DemoUi,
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

const PLAYER_START: Vec3 = Vec3::new(-0.55, 0.65, 0.0);

const CAMERA: OrthographicCamera = OrthographicCamera {
    position: Vec2::ZERO,
    height: 2.0,
};

struct Resources {
    store: AssetStore,
    window_ready: Option<AssetId>,
    diamond_request: Option<AssetRequestId>,
    diamond: Option<AssetId>,
    asset_status: &'static str,
    uploaded: bool,
}

impl Resources {
    fn request(audio: Option<&mut AudioDemo>) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
        let mut store = AssetStore::new(root);
        let diamond_request = store
            .request_load("diamond.png")
            .map_err(|error| {
                eprintln!("Could not request the sprite: {error}");
            })
            .ok();
        if let Err(error) = store.request_load("window-ready.txt") {
            eprintln!("Could not request the window message: {error}");
        }
        if let Some(audio) = audio {
            audio.request(&mut store);
        }
        let asset_status = if diamond_request.is_some() {
            "LOADING SPRITES"
        } else {
            "SPRITE LOAD FAILED"
        };
        Self {
            store,
            window_ready: None,
            diamond_request,
            diamond: None,
            asset_status,
            uploaded: false,
        }
    }

    fn poll(
        &mut self,
        renderer: &mut Renderer,
        mut audio: Option<&mut AudioDemo>,
    ) -> Option<AssetId> {
        let mut initialized = None;
        for event in self.store.poll_events() {
            match event {
                AssetEvent::Loaded { request, id } if Some(request) == self.diamond_request => {
                    self.diamond = Some(id);
                    if let Err(error) = self.store.watch(id) {
                        eprintln!("Could not watch sprite: {error}");
                    }
                    if self.upload(renderer, id) {
                        initialized = Some(id);
                    }
                }
                AssetEvent::Loaded { request, id } => {
                    if audio
                        .as_mut()
                        .is_some_and(|demo| demo.loaded(&mut self.store, request, id))
                    {
                        continue;
                    }
                    self.window_ready = Some(id);
                    if let Some(message) = self.store.get(id) {
                        println!("{}", String::from_utf8_lossy(&message).trim_end());
                    }
                }
                AssetEvent::LoadFailed { request, error } => {
                    if Some(request) == self.diamond_request {
                        self.asset_status = "SPRITE LOAD FAILED";
                    }
                    eprintln!("Asset loading failed: {error}");
                }
                AssetEvent::Reloaded { id } => {
                    let already_uploaded = self.uploaded;
                    if self.upload(renderer, id) {
                        println!("Sprite reloaded.");
                        if !already_uploaded {
                            initialized = Some(id);
                        }
                    }
                }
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
        self.diamond.filter(|_| self.uploaded)
    }
}

#[derive(Default)]
pub(crate) struct ExampleGame {
    local_mode: bool,
    network: Option<NetworkClient>,
    multiplayer: Multiplayer,
    resources: Option<Resources>,
    graphics: Option<Renderer>,
    audio_enabled: bool,
    audio: Option<AudioDemo>,
    ui: DemoUi,
    world: World,
    physics: Physics2d,
    show_physics: bool,
    player: Option<Entity>,
    first_frame: bool,
    alternate_color: bool,
    last_focus: Option<bool>,
    last_size: Option<PhysicalSize<u32>>,
    first_fixed_step: bool,
}

impl ExampleGame {
    pub(crate) fn new(network: Option<NetworkClient>, audio_enabled: bool) -> Self {
        Self {
            local_mode: network.is_none(),
            audio_enabled,
            network,
            ..Self::default()
        }
    }

    fn poll_network(&mut self) {
        let Some(client) = &mut self.network else {
            return;
        };
        for event in client.events.try_iter() {
            match event {
                NetworkEvent::Connected(id, geometry) => {
                    self.multiplayer.geometry = Some(geometry);
                    self.multiplayer.own_id = Some(id);
                    println!("Connected to game server as player {id}.");
                }
                NetworkEvent::EchoReceived => println!("Server echo received."),
                NetworkEvent::RoundTrip(rtt) => println!("Network RTT: {rtt:?}"),
            }
        }
        let now = Instant::now();
        self.multiplayer.interpolate(now, &mut self.world);
        if client.snapshots.has_changed().unwrap_or(false)
            && let Some(texture) = self.resources.as_ref().and_then(Resources::texture)
            && let Some(snapshot) = client.snapshots.borrow_and_update().clone()
        {
            self.multiplayer
                .apply(snapshot, now, &mut self.world, texture);
        }
        match client.result.try_recv() {
            Ok(Err(error)) => eprintln!("Network disconnected: {error}"),
            Ok(Ok(())) => println!("Network disconnected."),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                eprintln!("Network worker stopped unexpectedly.");
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return,
        }
        self.network = None;
        self.multiplayer.clear(&mut self.world);
    }
}

impl ExampleGame {
    fn spawn_local_player(&mut self, texture: AssetId) {
        let player = self.world.spawn();
        for (entity, position, size, body, layer) in [
            (
                self.world.spawn(),
                Vec3::new(0.0, -0.8, 0.0),
                Vec2::new(3.0, 0.22),
                RigidBody2d::static_body(),
                0,
            ),
            (
                self.world.spawn(),
                Vec3::new(0.55, -0.49, 0.0),
                Vec2::new(0.25, 0.4),
                RigidBody2d::static_body(),
                0,
            ),
            (
                player,
                PLAYER_START,
                Vec2::splat(0.24),
                RigidBody2d::dynamic(),
                1,
            ),
        ] {
            self.world
                .insert(
                    entity,
                    Transform {
                        position,
                        ..Default::default()
                    },
                )
                .expect("new entity is alive");
            self.world
                .insert(
                    entity,
                    Sprite {
                        texture,
                        size,
                        layer,
                    },
                )
                .expect("new entity is alive");
            self.world
                .insert(entity, Collider2d::new(size * 0.5).expect("positive size"))
                .expect("new entity is alive");
            self.world
                .insert(entity, body)
                .expect("new entity is alive");
        }
        self.player = Some(player);
    }

    fn debug_lines(&self, ctx: &Context) -> Vec<DebugLine2d> {
        if let Some(scene) = &self.multiplayer.geometry {
            return scene
                .colliders
                .iter()
                .flat_map(|bounds| collider_lines(bounds.min(), bounds.max(), [0.2, 1.0, 0.2]))
                .collect();
        }
        if !self.show_physics {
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
        if let Some(origin) = ctx
            .input()
            .cursor_position_physical()
            .and_then(|cursor| CAMERA.screen_to_world(cursor, ctx.window().inner_size()))
        {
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
        if self.audio_enabled {
            match AudioDemo::new() {
                Ok(audio) => self.audio = Some(audio),
                Err(error) => eprintln!("Audio unavailable: {error:#}"),
            }
        }
        self.resources = Some(Resources::request(self.audio.as_mut()));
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
        let menu_blocks =
            self.ui.menu_open || input.button(InputButton::Key(KeyCode::Escape)).pressed;
        let horizontal = if menu_blocks {
            0
        } else {
            axis(MOVE_RIGHT, MOVE_LEFT)
        };
        if let Some(client) = &self.network {
            let command = InputCommand {
                horizontal: i32::from(horizontal),
                vertical: 0,
            };
            client.set_input(command);
            return;
        }
        if menu_blocks {
            return;
        }
        let Some(player) = self.player else {
            return;
        };
        let reset = input.button(InputButton::Key(KeyCode::KeyR)).pressed;
        let body = self
            .world
            .get_mut::<RigidBody2d>(player)
            .expect("player has a body");
        if reset {
            body.velocity = Vec2::ZERO;
        }
        body.velocity.x = f32::from(horizontal);

        let transform = self
            .world
            .get_mut::<Transform>(player)
            .expect("player has transform");
        if reset {
            *transform = Transform {
                position: PLAYER_START,
                ..Default::default()
            };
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
    }

    fn update(&mut self, ctx: &mut Context) {
        if let (Some(resources), Some(renderer)) = (&mut self.resources, &mut self.graphics)
            && let Some(texture) = resources.poll(renderer, self.audio.as_mut())
            && self.local_mode
        {
            self.spawn_local_player(texture);
        }
        self.poll_network();
        let input = ctx.input();
        let menu = self.ui.update(input);
        if menu.blocks_gameplay
            && let Some(client) = &self.network
        {
            client.set_input(InputCommand::default());
        }
        if menu.quit {
            ctx.request_exit();
            return;
        }

        if !menu.blocks_gameplay
            && self.local_mode
            && input.button(InputButton::Key(KeyCode::F1)).pressed
        {
            self.show_physics = !self.show_physics;
        }
        if !menu.blocks_gameplay && input.action(CHANGE_COLOR).pressed {
            self.alternate_color = !self.alternate_color;
            println!("Color changed.");
            if let Some(audio) = &mut self.audio {
                audio.play_effect();
            }
        }

        if !menu.blocks_gameplay
            && input.button(InputButton::Mouse(MouseButton::Left)).pressed
            && let Some(position) = input.cursor_position_physical()
            && let Some(world) = CAMERA.screen_to_world(position, ctx.window().inner_size())
        {
            println!("Cursor: ({:.2}, {:.2}) world units", world.x, world.y);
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
    }

    fn render(&mut self, ctx: &mut Context) {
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
            "LOCAL".to_owned()
        } else if self.multiplayer.own_id.is_some() {
            format!("ONLINE / {} PLAYERS", self.multiplayer.player_count())
        } else if self.network.is_some() {
            "CONNECTING".to_owned()
        } else {
            "DISCONNECTED".to_owned()
        };
        let controls = if self.local_mode {
            "ARROWS: MOVE  R: RESET  F1: COLLIDERS"
        } else {
            "LEFT AND RIGHT: MOVE"
        };
        let caption = format!(
            "{mode}   FPS: {:.0}\n{status}   ESC: MENU\n{controls}",
            ctx.fps()
        );
        let ui = self.ui.frame(ctx.input(), &caption);
        match renderer.render_sprites_with_ui(
            color,
            &self.world,
            &CAMERA,
            &lines,
            &ui,
            self.ui.response(),
        ) {
            Ok(FrameStatus::Presented) => {}
            Ok(FrameStatus::Skipped) => return,
            Err(error) => {
                ctx.request_exit_with_error(error.into());
                return;
            }
        }

        if !self.first_frame && !ctx.frame_time().is_zero() {
            self.first_frame = true;
            println!("Frame time: {:?}, FPS: {:.1}", ctx.frame_time(), ctx.fps());
        }
    }

    fn shutdown(&mut self, _ctx: &mut Context) {
        self.network = None;
        if let Some(audio) = self.audio.take() {
            audio.stop();
        }
        if let Some(mut resources) = self.resources.take() {
            if let Some(diamond) = resources.diamond {
                if let Some(renderer) = &mut self.graphics {
                    renderer.unload_sprite_texture(diamond);
                }
                resources.store.unload(diamond);
            }
            if let Some(id) = resources.window_ready {
                resources.store.unload(id);
            }
        }
        println!("Game closed.");
    }
}
