use std::{path::Path, sync::Arc, time::Instant};

use game_engine::{
    AssetError, AssetId, AssetStore, Context, Entity, FrameStatus, Game, InputButton, MouseButton,
    OrthographicCamera, PhysicalSize, Quat, RenderError, Renderer, Schedule, Sprite, Transform,
    Vec2, Vec3, Velocity, World, movement_system,
};

use crate::{
    multiplayer::Multiplayer,
    network::{NetworkClient, NetworkEvent, protocol::InputCommand},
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

const CAMERA: OrthographicCamera = OrthographicCamera {
    position: Vec2::ZERO,
    height: 2.0,
};

struct Resources {
    store: AssetStore,
    window_ready: Option<AssetId>,
    diamond: AssetId,
}

impl Resources {
    fn load() -> Result<Self, AssetError> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
        let mut store = AssetStore::new(root);
        let diamond = store.load("diamond.png")?;
        let window_ready = match Self::show_window_message(&mut store) {
            Ok(id) => Some(id),
            Err(error) => {
                eprintln!(
                    "{error}: {}",
                    std::error::Error::source(&error).expect("file error has a source")
                );
                None
            }
        };
        Ok(Self {
            store,
            window_ready,
            diamond,
        })
    }

    fn show_window_message(store: &mut AssetStore) -> Result<AssetId, AssetError> {
        let id = store.load("window-ready.txt")?;
        let message = store.get(id).expect("loaded resource exists");
        let repeated_id = store.load("window-ready.txt")?;
        let repeated = store.get(repeated_id).expect("loaded resource exists");
        println!("{}", String::from_utf8_lossy(&message).trim_end());
        println!(
            "Window message cache hit: {}",
            id == repeated_id && Arc::ptr_eq(&message, &repeated)
        );
        Ok(id)
    }
}

#[derive(Default)]
pub(crate) struct ExampleGame {
    network: Option<NetworkClient>,
    multiplayer: Multiplayer,
    resources: Option<Resources>,
    graphics: Option<Renderer>,
    world: World,
    schedule: Schedule,
    player: Option<Entity>,
    first_frame: bool,
    alternate_color: bool,
    last_focus: Option<bool>,
    last_size: Option<PhysicalSize<u32>>,
    first_fixed_step: bool,
}

impl ExampleGame {
    pub(crate) fn new(network: Option<NetworkClient>) -> Self {
        Self {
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
                NetworkEvent::Connected(id) => {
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
            && let Some(resources) = &self.resources
            && let Some(snapshot) = client.snapshots.borrow_and_update().clone()
        {
            self.multiplayer
                .apply(snapshot, now, &mut self.world, resources.diamond);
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

impl Game for ExampleGame {
    fn start(&mut self, ctx: &mut Context) {
        let result = pollster::block_on(async {
            let resources = Resources::load()?;
            let mut renderer = Renderer::new(ctx.window()).await?;
            renderer.load_sprite_texture(&resources.store, resources.diamond)?;
            Ok::<_, RenderError>((renderer, resources))
        });
        match result {
            Ok((renderer, resources)) => {
                let texture = resources.diamond;
                if self.network.is_none() {
                    let backdrop = self.world.spawn();
                    let player = self.world.spawn();
                    for (id, position, layer) in [
                        (backdrop, Vec3::new(-0.3, -0.15, 0.0), 0),
                        (player, Vec3::ZERO, 1),
                    ] {
                        self.world
                            .insert(
                                id,
                                Transform {
                                    position,
                                    ..Default::default()
                                },
                            )
                            .expect("new entity is alive");
                        self.world
                            .insert(
                                id,
                                Sprite {
                                    texture,
                                    size: Vec2::splat(1.2),
                                    layer,
                                },
                            )
                            .expect("new entity is alive");
                    }
                    self.world
                        .insert(player, Velocity::default())
                        .expect("new entity is alive");
                    self.schedule.add_system(movement_system);
                    self.player = Some(player);
                }
                self.graphics = Some(renderer);
                self.resources = Some(resources);
            }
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
        let horizontal = axis(MOVE_RIGHT, MOVE_LEFT);
        let vertical = axis(MOVE_UP, MOVE_DOWN);
        if let Some(client) = &self.network {
            let command = InputCommand {
                horizontal: i32::from(horizontal),
                vertical: i32::from(vertical),
            };
            client.set_input(command);
            return;
        }
        let Some(player) = self.player else {
            return;
        };
        let direction = Vec2::new(f32::from(horizontal), f32::from(vertical));
        self.world
            .get_mut::<Velocity>(player)
            .expect("player has velocity")
            .0 = direction.normalize_or_zero().extend(0.0);
        let transform = self
            .world
            .get_mut::<Transform>(player)
            .expect("player has transform");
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
        self.schedule.run(&mut self.world, timestep);
    }

    fn update(&mut self, ctx: &mut Context) {
        self.poll_network();
        let input = ctx.input();
        if input.action(CHANGE_COLOR).pressed {
            self.alternate_color = !self.alternate_color;
            println!("Color changed.");
        }

        if input.button(InputButton::Mouse(MouseButton::Left)).pressed
            && let Some(position) = input.cursor_position_physical()
            && let Some(world) = CAMERA.screen_to_world(position, ctx.window().inner_size())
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
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(renderer) = &mut self.graphics else {
            return;
        };
        let color = if self.alternate_color {
            [0.085, 0.026, 0.091, 1.0]
        } else {
            [0.016, 0.030, 0.058, 1.0]
        };
        match renderer.render_sprites(color, &self.world, &CAMERA) {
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
        if let Some(mut resources) = self.resources.take() {
            if let Some(renderer) = &mut self.graphics {
                renderer.unload_sprite_texture(resources.diamond);
            }
            resources.store.unload(resources.diamond);
            if let Some(id) = resources.window_ready {
                resources.store.unload(id);
            }
        }
        println!("Game closed.");
    }
}
