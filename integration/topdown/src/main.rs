mod chunks;
mod clock;
#[cfg(test)]
#[path = "../../support/decoder_cases.rs"]
mod decoder_cases;
mod generation;
mod inventory;
mod level;
mod minimap;
mod network;
mod npc;
mod orders;
mod perception;
mod tls;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Instant,
};

use game_engine::{
    AmbientLight2d, AssetId, AssetStore, Camera2d, Context, DebugLine2d, Engine, Entity, Game,
    InputButton, Inventory, InventoryCommand, KeyCode, Lighting2d, MouseButton, ParticleSystem2d,
    Renderer, Sprite, SpriteFrame, TextRun, TileSet, TilemapDraw, Transform, UiFrame, UiItem,
    UiResponse, Vec2, World, logical_viewport, move_top_down,
};

use chunks::{ChunkCoord, ChunkView, INTERACTION_RADIUS, MapLayout};
use level::{HALF_SIZE, LOCAL_MAP, Level, SPEED};
use network::{
    Network, TICK,
    protocol::{Input, MoveResult, MoveTarget, Npc, WorldClock},
};
use npc::Patrols;

const MAX_ORDER_HUD_ROWS: usize = 4;
const HUD_POSITION: f32 = 18.0;
const HUD_SCALE: f32 = 2.0;

struct Avatar {
    entity: Entity,
    from: Vec2,
    target: Vec2,
}

struct Graphics {
    renderer: Renderer,
    tileset: TileSet,
    terrain: AssetId,
    player: AssetId,
    peer: AssetId,
    chest_closed: AssetId,
    chest_open: AssetId,
    npc: AssetId,
    npc_waiting: AssetId,
}

impl Graphics {
    fn new(ctx: &Context) -> Result<Self, Box<dyn std::error::Error>> {
        let root = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|directory| directory.join("resources")))
            .filter(|directory| directory.join("terrain.png").is_file())
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"));
        let mut assets = AssetStore::new(root);
        let mut renderer = pollster::block_on(Renderer::new(ctx.window()))?;
        let mut load = |name| -> Result<_, Box<dyn std::error::Error>> {
            let id = assets.load(name)?;
            renderer.load_sprite_texture(&assets, id)?;
            Ok(id)
        };
        let terrain = load("terrain.png")?;
        let player = load("player.png")?;
        let peer = load("peer.png")?;
        let chest_closed = load("chest-closed.png")?;
        let chest_open = load("chest-open.png")?;
        let npc = load("npc.png")?;
        let npc_waiting = load("npc-waiting.png")?;
        let tileset = TileSet::new(
            [0, 16]
                .map(|x| SpriteFrame {
                    x,
                    y: 0,
                    width: 16,
                    height: 16,
                })
                .to_vec(),
        )?;
        Ok(Self {
            renderer,
            tileset,
            terrain,
            player,
            peer,
            chest_closed,
            chest_open,
            npc,
            npc_waiting,
        })
    }
}

struct TopDown {
    local: Option<Level>,
    clock: clock::Clock,
    clock_rate: u32,
    sim_rate: u32,
    remote_clock: Option<WorldClock>,
    resting_npcs: usize,
    local_center: Option<(ChunkCoord, Option<ChunkCoord>)>,
    orders: orders::Orders,
    peer_orders: BTreeMap<u64, MoveResult>,
    chunks: ChunkView,
    minimap: minimap::Minimap,
    opened: BTreeSet<String>,
    inventory: Inventory,
    inventory_ui: inventory::InventoryUi,
    inventory_sequence: u64,
    pending_inventory: Option<u64>,
    local_save: Option<inventory::SaveFile>,
    chests: BTreeMap<String, Entity>,
    interact: u64,
    world: World,
    avatars: BTreeMap<u64, Avatar>,
    npcs: BTreeMap<u64, Avatar>,
    patrols: Patrols,
    perception: Vec<Npc>,
    perception_debug: bool,
    own: Option<u64>,
    network: Option<Network>,
    graphics: Option<Graphics>,
    camera: Camera2d,
    last_snapshot: Option<(u64, Instant)>,
    last_local_step: Option<Instant>,
    status: String,
}

impl TopDown {
    fn position(&self, id: u64) -> Option<Vec2> {
        let entity = self.avatars.get(&id)?.entity;
        Some(self.world.get::<Transform>(entity)?.position.truncate())
    }

    fn interpolate_avatars(&mut self, since: Instant, now: Instant) {
        let alpha = (now.saturating_duration_since(since).as_secs_f32() / TICK.as_secs_f32())
            .clamp(0.0, 1.0);
        for avatar in self.avatars.values().chain(self.npcs.values()) {
            self.world
                .get_mut::<Transform>(avatar.entity)
                .expect("avatar has a transform")
                .position = avatar.from.lerp(avatar.target, alpha).extend(0.0);
        }
    }

    fn ensure_avatar(&mut self, id: u64, position: Vec2) -> &mut Avatar {
        let graphics = self.graphics.as_ref().expect("graphics initialized");
        self.avatars.entry(id).or_insert_with(|| {
            let entity = self.world.spawn();
            let own = self.own == Some(id);
            self.world
                .insert(
                    entity,
                    Transform {
                        position: position.extend(0.0),
                        ..Transform::default()
                    },
                )
                .expect("just spawned");
            self.world
                .insert(
                    entity,
                    Sprite {
                        texture: if own { graphics.player } else { graphics.peer },
                        size: Vec2::splat(2.0 * HALF_SIZE),
                        layer: i32::from(own),
                    },
                )
                .expect("just spawned");
            Avatar {
                entity,
                from: position,
                target: position,
            }
        })
    }

    fn show_npcs(&mut self, states: Vec<Npc>, networked: bool) {
        let Some(graphics) = &self.graphics else {
            return;
        };
        self.perception.clone_from(&states);
        self.resting_npcs = states.iter().filter(|state| state.resting).count();
        let present: BTreeSet<_> = states.iter().map(|state| state.id).collect();
        self.npcs.retain(|id, avatar| {
            if present.contains(id) {
                true
            } else {
                self.world.despawn(avatar.entity);
                false
            }
        });
        for state in states {
            let target = Vec2::new(state.x, state.y);
            let avatar = self.npcs.entry(state.id).or_insert_with(|| {
                let entity = self.world.spawn();
                self.world
                    .insert(
                        entity,
                        Transform {
                            position: target.extend(0.0),
                            ..Transform::default()
                        },
                    )
                    .expect("just spawned");
                Avatar {
                    entity,
                    from: target,
                    target,
                }
            });
            avatar.from = if networked {
                self.world
                    .get::<Transform>(avatar.entity)
                    .expect("NPC transform")
                    .position
                    .truncate()
            } else {
                avatar.target
            };
            avatar.target = target;
            self.world
                .insert(
                    avatar.entity,
                    Sprite {
                        texture: if state.waiting {
                            graphics.npc_waiting
                        } else {
                            graphics.npc
                        },
                        size: Vec2::splat(HALF_SIZE * 2.0),
                        layer: 0,
                    },
                )
                .expect("live NPC");
        }
    }

    fn update_local_chunks(&mut self, position: Vec2) {
        let center = self.chunks.layout.chunk_at(position);
        if let Some(level) = &self.local {
            let next = self.orders.next_chunk(level);
            if self.local_center != Some((center, next)) {
                self.local_center = Some((center, next));
                let mut area = level.area(center, &self.opened);
                if let Some((column, row)) = next
                    && !area
                        .iter()
                        .any(|chunk| chunk.column == column && chunk.row == row)
                    && let Some(chunk) = level.chunk((column, row), &self.opened)
                {
                    area.push(chunk);
                }
                self.chunks.request(area);
            }
        }
    }

    fn open_local_chest(&mut self, position: Vec2) {
        let layout = self.chunks.layout;
        let nearest = self
            .chunks
            .chests()
            .filter(|chest| !chest.opened && !self.opened.contains(&chest.id))
            .map(|chest| {
                (
                    chest,
                    layout
                        .cell_center(chest.column, chest.row)
                        .distance_squared(position),
                )
            })
            .filter(|(_, distance)| *distance <= INTERACTION_RADIUS.powi(2))
            .min_by(|(_, a), (_, b)| a.total_cmp(b));
        let Some((chest, _)) = nearest else {
            return;
        };
        let mut inventory = self.inventory.clone();
        if inventory
            .try_add(inventory::COIN, inventory::LOOT, inventory::limit)
            .is_err()
        {
            self.inventory_ui.status = "INVENTORY FULL";
            return;
        }
        let mut opened = self.opened.clone();
        opened.insert(chest.id.clone());
        if self.persist_inventory(&opened, &inventory) {
            self.inventory = inventory;
            self.opened = opened;
            self.local_center = None;
            self.inventory_ui.status = "COINS PICKED UP";
        }
    }

    fn persist_inventory(&mut self, opened: &BTreeSet<String>, inventory: &Inventory) -> bool {
        if let Some(save) = &self.local_save
            && let Err(error) = save.save(opened, inventory)
        {
            eprintln!("Could not save top-down inventory: {error}");
            self.inventory_ui.status = "COULD NOT SAVE INVENTORY";
            return false;
        }
        true
    }

    fn inventory_command(&mut self, command: InventoryCommand) {
        if let Some(network) = &self.network {
            if self.pending_inventory.is_none()
                && self.own.is_some()
                && let Some(sequence) = self.inventory_sequence.checked_add(1)
                && network
                    .inventory_commands
                    .try_send(inventory::encode(sequence, command))
                    .is_ok()
            {
                self.inventory_sequence = sequence;
                self.pending_inventory = Some(sequence);
                self.inventory_ui.status = "WAITING FOR SERVER";
            }
        } else if self.local.is_some() {
            let mut inventory = self.inventory.clone();
            if inventory.apply(command, inventory::limit).is_err() {
                self.inventory_ui.status = "SLOT OPERATION REJECTED";
                return;
            }
            if self.persist_inventory(&self.opened.clone(), &inventory) {
                self.inventory = inventory;
                self.inventory_ui.status = "";
            }
        }
    }

    fn update_inventory_ui(&mut self, ctx: &Context) {
        let input = ctx.input();
        let pressed = |key| input.button(InputButton::Key(key)).pressed;
        if pressed(KeyCode::KeyI) || (self.inventory_ui.open && pressed(KeyCode::Escape)) {
            self.inventory_ui.open = !self.inventory_ui.open;
            self.inventory_ui.selected = None;
            self.inventory_ui.split = false;
            self.inventory_ui.grid.cancel();
            return;
        }
        if !self.inventory_ui.open || self.pending_inventory.is_some() {
            return;
        }
        if pressed(KeyCode::KeyS) {
            self.inventory_ui.split = !self.inventory_ui.split;
        }
        let viewport = logical_viewport(input.window_size(), input.scale_factor());
        if let Some(index) = self
            .inventory_ui
            .update_grid(input, viewport, &self.inventory)
            && let Some(command) = self.inventory_ui.activate(&self.inventory, index)
        {
            self.inventory_command(command);
        }
    }

    fn update_chunks(&mut self) {
        if !self.chunks.advance() {
            return;
        }
        self.minimap.update(&self.chunks);
        let Some(graphics) = &self.graphics else {
            return;
        };
        let present: BTreeSet<_> = self.chunks.chests().map(|chest| &chest.id).collect();
        self.chests.retain(|id, entity| {
            let keep = present.contains(id);
            if !keep {
                self.world.despawn(*entity);
            }
            keep
        });
        for chest in self.chunks.chests() {
            let entity = *self.chests.entry(chest.id.clone()).or_insert_with(|| {
                let entity = self.world.spawn();
                let center = self.chunks.layout.cell_center(chest.column, chest.row);
                self.world
                    .insert(
                        entity,
                        Transform {
                            position: center.extend(0.0),
                            ..Transform::default()
                        },
                    )
                    .expect("just spawned");
                entity
            });
            self.world
                .insert(
                    entity,
                    Sprite {
                        texture: if chest.opened {
                            graphics.chest_open
                        } else {
                            graphics.chest_closed
                        },
                        size: Vec2::splat(0.25),
                        layer: -1,
                    },
                )
                .expect("live chest entity");
        }
    }

    fn update_network(&mut self, now: Instant) {
        let Some(network) = &mut self.network else {
            return;
        };
        match network.worker.try_result() {
            Ok(result) => {
                self.status = result.err().map_or_else(
                    || "DISCONNECTED".into(),
                    |error| format!("DISCONNECTED: {error}"),
                );
                eprintln!("{}", self.status);
                self.network = None;
                self.perception.clear();
                self.orders = orders::Orders::default();
                self.peer_orders.clear();
                self.minimap = minimap::Minimap::default();
                self.pending_inventory = None;
                self.inventory_ui.status = "DISCONNECTED";
                return;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.status = "DISCONNECTED".into();
                self.network = None;
                self.perception.clear();
                self.orders = orders::Orders::default();
                self.peer_orders.clear();
                self.minimap = minimap::Minimap::default();
                self.pending_inventory = None;
                self.inventory_ui.status = "DISCONNECTED";
                return;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => (),
        }
        if self.own.is_none()
            && let Ok(welcome) = network.welcome.try_recv()
        {
            let layout = MapLayout::from_welcome(&welcome).expect("network validated the welcome");
            self.chunks = ChunkView::new(layout);
            self.minimap = minimap::Minimap::default();
            self.own = Some(welcome.player_id);
            self.status = format!("ONLINE PLAYER {}", welcome.player_id);
        }
        if self.own.is_none() {
            return;
        }
        let snapshot = network
            .snapshots
            .has_changed()
            .unwrap_or(false)
            .then(|| network.snapshots.borrow_and_update().clone())
            .flatten();
        if let Some((_, started)) = self.last_snapshot {
            self.interpolate_avatars(started, now);
        }
        if let Some(snapshot) = snapshot
            && self
                .last_snapshot
                .is_none_or(|(tick, _)| snapshot.tick > tick)
        {
            self.last_snapshot = Some((snapshot.tick, now));
            if let Some(state) = &snapshot.inventory
                && let Ok(inventory) = inventory::decode(state)
            {
                self.inventory = inventory;
                if self.pending_inventory == Some(state.sequence) {
                    self.pending_inventory = None;
                    self.inventory_ui.status = if state.accepted {
                        ""
                    } else {
                        "SLOT OPERATION REJECTED"
                    };
                }
            }
            self.remote_clock = snapshot.clock;
            self.chunks.request(snapshot.chunks);
            self.show_npcs(snapshot.npcs, true);
            let mut present = BTreeSet::new();
            self.peer_orders.clear();
            for state in snapshot.players {
                let target = Vec2::new(state.x, state.y);
                if state.id == 0 || !target.is_finite() || !present.insert(state.id) {
                    continue;
                }
                if let Some(result) = state.move_result {
                    if self.own == Some(state.id) {
                        self.orders.acknowledge(result);
                    } else {
                        self.peer_orders.insert(state.id, result);
                    }
                }
                let previous = self.position(state.id).unwrap_or(target);
                if self.own == Some(state.id)
                    && let Some(avatar) = self.avatars.get(&state.id)
                {
                    self.minimap.track(target - avatar.target);
                }
                let avatar = self.ensure_avatar(state.id, target);
                avatar.from = previous;
                avatar.target = target;
            }
            self.avatars.retain(|id, avatar| {
                let keep = present.contains(id);
                if !keep {
                    self.world.despawn(avatar.entity);
                }
                keep
            });
        }
    }
}

impl Game for TopDown {
    fn start(&mut self, ctx: &mut Context) {
        match Graphics::new(ctx) {
            Ok(graphics) => self.graphics = Some(graphics),
            Err(error) => {
                eprintln!("Could not initialize top-down graphics: {error}");
                ctx.request_exit();
                return;
            }
        }
        if self.own == Some(0) {
            let spawn = self.local.as_ref().expect("local map").spawns[0];
            self.ensure_avatar(0, spawn);
            self.update_local_chunks(spawn);
            self.update_chunks();
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        let inventory_open =
            self.inventory_ui.open || ctx.input().button(InputButton::Key(KeyCode::KeyI)).held;
        let axis = |positive, negative| {
            i32::from(ctx.input().action(positive).held)
                - i32::from(ctx.input().action(negative).held)
        };
        let (x, y) = if inventory_open {
            (0, 0)
        } else {
            (axis("right", "left"), axis("up", "down"))
        };
        let interact = !inventory_open && ctx.input().action("interact").pressed;
        let input = ctx.input();
        let online = self.network.is_some();
        if (x != 0 || y != 0 || input.button(InputButton::Key(KeyCode::Escape)).pressed)
            && self.orders.active()
        {
            self.orders.issue(None, online);
        } else if x == 0
            && y == 0
            && !inventory_open
            && self.own.is_some()
            && (online || self.local.is_some())
            && let Some(cursor) = input.mouse_press_position_physical(MouseButton::Right)
        {
            let viewport = logical_viewport(input.window_size(), input.scale_factor());
            let logical = Vec2::new(cursor.x as f32, cursor.y as f32) / input.scale_factor() as f32;
            let orders = (usize::from(self.orders.result.is_some()) + self.peer_orders.len())
                .min(MAX_ORDER_HUD_ROWS);
            let hud_bottom = HUD_POSITION + (2 + orders) as f32 * 8.0 * HUD_SCALE;
            if logical.y >= hud_bottom
                && !self
                    .minimap
                    .rect(viewport)
                    .is_some_and(|rect| rect.contains(logical))
                && let Some(world) = self
                    .camera
                    .projection()
                    .screen_to_world(cursor, input.window_size())
                && let Some((column, row)) = self.chunks.layout.cell_at(world)
            {
                self.orders.issue(Some(MoveTarget { column, row }), online);
            }
        }
        if let Some(network) = &self.network {
            if interact {
                self.interact = self.interact.saturating_add(1);
            }
            network.input.send_replace(Some((
                Input {
                    x,
                    y,
                    interact: self.interact,
                    move_order: self.orders.pending,
                },
                Instant::now(),
            )));
        } else if self.own == Some(0)
            && let Some(avatar) = self.avatars.get_mut(&0)
        {
            self.clock.advance(self.clock_rate);
            let level = self.local.as_ref().expect("local map");
            self.patrols
                .plan(level, &self.chunks, clock::night(&self.clock.reading()));
            let mut next = avatar.target;
            self.orders.plan(level, next);
            let mut interaction_position = None;
            for substep in 0..self.sim_rate {
                if self.orders.active() {
                    if !inventory_open {
                        next = self
                            .orders
                            .step(level, &self.chunks, next, ctx.delta_time());
                    }
                } else if let Some(walls) = self.chunks.collision(next) {
                    next = move_top_down(
                        next,
                        Vec2::splat(HALF_SIZE),
                        Vec2::new(x as f32, y as f32),
                        SPEED,
                        ctx.delta_time(),
                        self.chunks.layout.bounds(),
                        &walls,
                    );
                }
                if substep == 0 && interact {
                    interaction_position = Some(next);
                }
                self.patrols
                    .step(level, &self.chunks, next, ctx.delta_time());
            }
            self.patrols.perceive(&self.chunks, avatar.target, next);
            self.minimap.track(next - avatar.target);
            avatar.from = avatar.target;
            avatar.target = next;
            self.last_local_step = Some(Instant::now());
            self.show_npcs(self.patrols.visible(&self.chunks), false);
            if let Some(position) = interaction_position {
                self.open_local_chest(position);
            }
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        let now = Instant::now();
        self.update_network(now);
        if ctx.input().button(InputButton::Key(KeyCode::F3)).pressed {
            self.perception_debug = !self.perception_debug;
        }
        self.update_inventory_ui(ctx);
        if let Some(avatar) = self.avatars.get(&0) {
            self.update_local_chunks(avatar.target);
        }
        if let Some(started) = self.last_local_step {
            self.interpolate_avatars(started, now);
        }
        self.update_chunks();
    }

    fn render(&mut self, ctx: &mut Context) {
        let target = self
            .own
            .and_then(|id| self.position(id))
            .unwrap_or(Vec2::ZERO);
        self.camera.update(
            target,
            Some(self.chunks.layout.bounds()),
            ctx.input().window_size(),
            ctx.frame_time(),
        );
        let Some(graphics) = &mut self.graphics else {
            return;
        };
        let local_clock = self.clock.reading();
        let reading = if self.local.is_some() {
            Some(&local_clock)
        } else {
            self.remote_clock.as_ref()
        };
        let time = reading.map_or_else(
            || "SYNCING CLOCK".into(),
            |reading| {
                let minutes = reading.second_of_day / 60;
                let phase = if clock::night(reading) {
                    "NIGHT"
                } else {
                    "DAY"
                };
                format!(
                    "DAY {} {:02}:{:02} {phase} / NPC RESTING {}",
                    reading.day,
                    minutes / 60,
                    minutes % 60,
                    self.resting_npcs
                )
            },
        );
        let mut caption = format!(
            "{}  /  FPS: {:.0}\nRMB MOVE  /  E OPEN CHEST  /  I INVENTORY  /  F3 SENSES  /  {time}",
            self.status,
            ctx.fps()
        );
        let mut lines = Vec::new();
        if self.perception_debug {
            for npc in &self.perception {
                if let Some(position) = self.npcs.get(&npc.id).and_then(|avatar| {
                    self.world
                        .get::<Transform>(avatar.entity)
                        .map(|transform| transform.position.truncate())
                }) {
                    perception::debug_lines(&self.chunks, npc, position, &mut lines);
                }
            }
        }
        for (index, (id, result)) in self
            .orders
            .result
            .iter()
            .map(|r| (self.own.unwrap_or_default(), r))
            .chain(self.peer_orders.iter().map(|(&id, result)| (id, result)))
            .enumerate()
        {
            if index < MAX_ORDER_HUD_ROWS {
                caption.push_str(&format!(
                    "\nPLAYER {id}  #{}  {}",
                    result.sequence,
                    orders::label(result)
                ));
            }
            if let Some(marker) = result.target {
                let target = self.chunks.layout.cell_center(marker.column, marker.row);
                let color = if Some(id) == self.own {
                    [0.30, 0.95, 1.0]
                } else {
                    [1.0, 0.55, 0.27]
                };
                for axis in [Vec2::X, Vec2::Y] {
                    lines.push(DebugLine2d {
                        start: target - axis * 0.055,
                        end: target + axis * 0.055,
                        color,
                    });
                }
            }
        }
        let ambient = reading.map_or([1.0; 3], clock::ambient);
        let mut ui = UiFrame {
            items: vec![UiItem::Text(TextRun {
                text: &caption,
                position: Vec2::splat(HUD_POSITION),
                scale: HUD_SCALE,
                color: [1.0; 4],
            })],
        };
        let input = ctx.input();
        let viewport = logical_viewport(input.window_size(), input.scale_factor());
        let markers = self
            .avatars
            .iter()
            .map(|(&id, avatar)| {
                let own = self.own == Some(id);
                (
                    avatar,
                    own,
                    if own {
                        [0.30, 0.95, 1.0, 1.0]
                    } else {
                        [1.0, 0.55, 0.27, 1.0]
                    },
                )
            })
            .chain(
                self.npcs
                    .values()
                    .map(|avatar| (avatar, false, [0.80, 0.83, 0.55, 1.0])),
            )
            .filter_map(|(avatar, own, color)| {
                let position = self
                    .world
                    .get::<Transform>(avatar.entity)?
                    .position
                    .truncate();
                // The latest authoritative target must still be in the loaded area.
                self.chunks
                    .is_active(avatar.target)
                    .then_some(game_engine::MinimapMarker {
                        position,
                        color,
                        heading: if own { self.minimap.heading } else { None },
                        size: if own { 6.0 } else { 4.0 },
                        layer: i32::from(own),
                    })
            });
        self.minimap.draw(&mut ui, &self.chunks, viewport, markers);
        let labels = inventory::InventoryUi::labels(&self.inventory);
        let inventory_response = if self.inventory_ui.open {
            self.inventory_ui.draw(&mut ui, viewport, &labels);
            self.inventory_ui.response
        } else {
            UiResponse::default()
        };
        let map = TilemapDraw {
            map: &self.chunks.tilemap,
            tileset: &graphics.tileset,
            texture: graphics.terrain,
        };
        if let Err(error) = graphics.renderer.render_tilemap_with_lighting(
            [
                0.018 * f64::from(ambient[0]),
                0.025 * f64::from(ambient[1]),
                0.041 * f64::from(ambient[2]),
                1.0,
            ],
            (&self.world, Some(map)),
            self.camera.projection(),
            &lines,
            (&ui, inventory_response),
            (
                &ParticleSystem2d::new(0, 1),
                Lighting2d {
                    ambient: AmbientLight2d(ambient),
                    point: None,
                    occluders: &[],
                },
            ),
        ) {
            ctx.request_exit_with_error(error.into());
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut server = None;
    let mut title = None;
    let mut seed = None;
    let mut clock_rate = None;
    let mut sim_rate = None;
    let mut save: Option<PathBuf> = None;
    let mut profile: Option<PathBuf> = None;
    let mut tls_ca: Option<PathBuf> = None;
    let mut tls_name = None;
    const USAGE: &str = "usage: topdown [--server <ip:port> [--profile <file>] [--tls-ca <PEM>] [--tls-name <name>] | [--seed <u64>] [--clock-rate <1..86400>] [--sim-rate <1..4>] [--save <file>]] [--title <title>]";
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--server" if server.is_none() => server = Some(args.next().ok_or(USAGE)?.parse()?),
            "--seed" if seed.is_none() => {
                seed = Some(generation::parse_seed(&args.next().ok_or(USAGE)?)?);
            }
            "--clock-rate" if clock_rate.is_none() => {
                clock_rate = Some(args.next().ok_or(USAGE)?.parse()?);
            }
            "--sim-rate" if sim_rate.is_none() => {
                sim_rate = Some(args.next().ok_or(USAGE)?.parse()?);
            }
            "--save" if save.is_none() => save = Some(args.next().ok_or(USAGE)?.into()),
            "--profile" if profile.is_none() => profile = Some(args.next().ok_or(USAGE)?.into()),
            "--tls-ca" if tls_ca.is_none() => tls_ca = Some(args.next().ok_or(USAGE)?.into()),
            "--tls-name" if tls_name.is_none() => tls_name = Some(args.next().ok_or(USAGE)?),
            "--title" if title.is_none() => title = Some(args.next().ok_or(USAGE)?),
            _ => return Err(USAGE.into()),
        }
    }
    if (server.is_some()
        && (seed.is_some() || clock_rate.is_some() || sim_rate.is_some() || save.is_some()))
        || (server.is_none() && (profile.is_some() || tls_ca.is_some()))
        || (tls_name.is_some() && tls_ca.is_none())
    {
        return Err(USAGE.into());
    }
    let clock_rate = clock_rate.unwrap_or(clock::DEFAULT_RATE);
    let sim_rate = sim_rate.unwrap_or(1);
    if !(1..=clock::MAX_RATE).contains(&clock_rate)
        || !(1..=clock::MAX_SIM_RATE).contains(&sim_rate)
    {
        return Err(USAGE.into());
    }
    let level = match seed {
        Some(seed) => generation::generate_level(seed)?,
        None => Level::parse(LOCAL_MAP)?,
    };
    let tls = tls_ca
        .map(|path| tls::ServerTls::load(&path, tls_name))
        .transpose()?;
    let (network, worker) = server
        .map(|address| Network::connect(address, tls, profile))
        .transpose()?
        .unzip();
    let local = network.is_none();
    let chunks = ChunkView::new(level.layout);
    let local_save = if local {
        let map = inventory::save_key(&level, seed.is_some());
        let path = save
            .unwrap_or_else(|| inventory::config_dir().join(format!("topdown-local-{map}.json")));
        Some(inventory::SaveFile::open(&path, map)?)
    } else {
        None
    };
    let (opened, inventory) = match &local_save {
        Some(save) => save.load(&level)?,
        None => (BTreeSet::new(), Inventory::new(inventory::SLOTS)),
    };
    let patrols = if local {
        Patrols::new(&level)
    } else {
        Patrols::default()
    };
    let mut engine = Engine::new()
        .with_title(title.unwrap_or_else(|| "Top-down".into()))
        .with_size(1000, 640)
        .with_fixed_timestep(TICK);
    for (action, keys) in [
        ("up", [KeyCode::KeyW, KeyCode::ArrowUp]),
        ("down", [KeyCode::KeyS, KeyCode::ArrowDown]),
        ("left", [KeyCode::KeyA, KeyCode::ArrowLeft]),
        ("right", [KeyCode::KeyD, KeyCode::ArrowRight]),
    ] {
        for key in keys {
            engine = engine.with_action_binding(action, InputButton::Key(key));
        }
    }
    let engine = engine.with_action_binding("interact", InputButton::Key(KeyCode::KeyE));
    let mut camera = Camera2d::default();
    camera.zoom(1.75);
    let result = engine.run(TopDown {
        local: local.then_some(level),
        clock: clock::Clock::default(),
        clock_rate,
        sim_rate,
        remote_clock: None,
        resting_npcs: 0,
        local_center: None,
        orders: orders::Orders::default(),
        peer_orders: BTreeMap::new(),
        chunks,
        minimap: minimap::Minimap::default(),
        opened,
        inventory,
        inventory_ui: inventory::InventoryUi::default(),
        inventory_sequence: 0,
        pending_inventory: None,
        local_save,
        chests: BTreeMap::new(),
        interact: 0,
        world: World::default(),
        avatars: BTreeMap::new(),
        npcs: BTreeMap::new(),
        patrols,
        perception: Vec::new(),
        perception_debug: false,
        own: local.then_some(0),
        network,
        graphics: None,
        camera,
        last_snapshot: None,
        last_local_step: None,
        status: if local {
            seed.map_or_else(|| "LOCAL".into(), |seed| format!("LOCAL SEED {seed}"))
        } else {
            "CONNECTING".into()
        },
    });
    if let Some(worker) = worker {
        worker
            .join()
            .map_err(|_| "top-down network worker panicked")?;
    }
    result?;
    Ok(())
}
