mod chunks;
mod generation;
mod level;
mod network;
mod npc;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};

use game_engine::{
    AssetId, AssetStore, Camera2d, Context, Engine, Entity, Game, InputButton, KeyCode, Renderer,
    Sprite, SpriteFrame, TextRun, TileSet, TilemapDraw, Transform, UiFrame, UiItem, UiResponse,
    Vec2, World, move_top_down,
};

use chunks::{ChunkCoord, ChunkView, INTERACTION_RADIUS, MapLayout};
use level::{HALF_SIZE, LOCAL_MAP, Level, SPEED};
use network::{
    Network, TICK,
    protocol::{Input, Npc},
};
use npc::Patrols;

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
    local_center: Option<ChunkCoord>,
    chunks: ChunkView,
    opened: BTreeSet<String>,
    chests: BTreeMap<String, Entity>,
    interact: u64,
    world: World,
    avatars: BTreeMap<u64, Avatar>,
    npcs: BTreeMap<u64, Avatar>,
    patrols: Patrols,
    own: Option<u64>,
    network: Option<Network>,
    graphics: Option<Graphics>,
    camera: Camera2d,
    last_snapshot: Option<(u64, Instant)>,
    status: String,
}

impl TopDown {
    fn position(&self, id: u64) -> Option<Vec2> {
        let entity = self.avatars.get(&id)?.entity;
        Some(self.world.get::<Transform>(entity)?.position.truncate())
    }

    fn set_position(&mut self, id: u64, position: Vec2) {
        let (Some(avatar), Some(graphics)) = (self.avatars.get_mut(&id), self.graphics.as_ref())
        else {
            return;
        };
        self.world
            .get_mut::<Transform>(avatar.entity)
            .expect("avatar has a transform")
            .position = position.extend(0.0);
        let sprite = self
            .world
            .get_mut::<Sprite>(avatar.entity)
            .expect("avatar has a sprite");
        sprite.texture = if self.own == Some(id) {
            graphics.player
        } else {
            graphics.peer
        };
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

    fn show_npcs(&mut self, states: Vec<Npc>, interpolate: bool) {
        let Some(graphics) = &self.graphics else {
            return;
        };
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
            let transform = self
                .world
                .get_mut::<Transform>(avatar.entity)
                .expect("NPC transform");
            avatar.from = transform.position.truncate();
            avatar.target = target;
            if !interpolate {
                transform.position = target.extend(0.0);
            }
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
        if let Some(level) = &self.local
            && self.local_center != Some(center)
        {
            self.local_center = Some(center);
            self.chunks.request(level.area(center, &self.opened));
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
        if let Some((chest, _)) = nearest {
            self.opened.insert(chest.id.clone());
            self.local_center = None;
        }
    }

    fn update_chunks(&mut self) {
        if !self.chunks.advance() {
            return;
        }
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
        match network.result.try_recv() {
            Ok(result) => {
                self.status = result.err().map_or_else(
                    || "DISCONNECTED".into(),
                    |error| format!("DISCONNECTED: {error}"),
                );
                eprintln!("{}", self.status);
                self.network = None;
                return;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.status = "DISCONNECTED".into();
                self.network = None;
                return;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => (),
        }
        if self.own.is_none()
            && let Ok(welcome) = network.welcome.try_recv()
        {
            let layout = MapLayout::from_welcome(&welcome).expect("network validated the welcome");
            self.chunks = ChunkView::new(layout);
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
            let alpha = (now.saturating_duration_since(started).as_secs_f32() / TICK.as_secs_f32())
                .clamp(0.0, 1.0);
            for avatar in self.avatars.values().chain(self.npcs.values()) {
                let position = avatar.from.lerp(avatar.target, alpha);
                self.world
                    .get_mut::<Transform>(avatar.entity)
                    .expect("avatar has a transform")
                    .position = position.extend(0.0);
            }
        }
        if let Some(snapshot) = snapshot
            && self
                .last_snapshot
                .is_none_or(|(tick, _)| snapshot.tick > tick)
        {
            self.last_snapshot = Some((snapshot.tick, now));
            self.chunks.request(snapshot.chunks);
            self.show_npcs(snapshot.npcs, true);
            let mut present = BTreeSet::new();
            for state in snapshot.players {
                let target = Vec2::new(state.x, state.y);
                if state.id == 0 || !target.is_finite() || !present.insert(state.id) {
                    continue;
                }
                let previous = self.position(state.id).unwrap_or(target);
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
        let axis = |positive, negative| {
            i32::from(ctx.input().action(positive).held)
                - i32::from(ctx.input().action(negative).held)
        };
        let (x, y) = (axis("right", "left"), axis("up", "down"));
        let interact = ctx.input().action("interact").pressed;
        if let Some(network) = &self.network {
            if interact {
                self.interact = self.interact.saturating_add(1);
            }
            network.input.send_replace(Some((
                Input {
                    x,
                    y,
                    interact: self.interact,
                },
                Instant::now(),
            )));
        } else if self.own == Some(0)
            && let Some(position) = self.position(0)
        {
            let Some(walls) = self.chunks.collision(position) else {
                return;
            };
            let next = move_top_down(
                position,
                Vec2::splat(HALF_SIZE),
                Vec2::new(x as f32, y as f32),
                SPEED,
                ctx.delta_time(),
                self.chunks.layout.bounds(),
                &walls,
            );
            self.set_position(0, next);
            if let Some(level) = &self.local {
                self.patrols
                    .tick(level, &self.chunks, next, ctx.delta_time());
                self.show_npcs(self.patrols.visible(&self.chunks), false);
            }
            if interact {
                self.open_local_chest(next);
            }
        }
    }

    fn update(&mut self, _ctx: &mut Context) {
        self.update_network(Instant::now());
        if let Some(position) = self.position(0) {
            self.update_local_chunks(position);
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
        let caption = format!(
            "{}  /  E OPEN CHEST  /  NPC PURPLE: MOVING  AMBER: WAITING",
            self.status
        );
        let ui = UiFrame {
            items: vec![UiItem::Text(TextRun {
                text: &caption,
                position: Vec2::splat(18.0),
                scale: 2.0,
                color: [1.0; 4],
            })],
        };
        let map = TilemapDraw {
            map: &self.chunks.tilemap,
            tileset: &graphics.tileset,
            texture: graphics.terrain,
        };
        if let Err(error) = graphics.renderer.render_tilemap_with_ui(
            [0.018, 0.025, 0.041, 1.0],
            (&self.world, Some(map)),
            self.camera.projection(),
            &[],
            &ui,
            UiResponse::default(),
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
    const USAGE: &str = "usage: topdown [--server <ip:port> | --seed <u64>] [--title <title>]";
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--server" if server.is_none() => server = Some(args.next().ok_or(USAGE)?.parse()?),
            "--seed" if seed.is_none() => {
                seed = Some(generation::parse_seed(&args.next().ok_or(USAGE)?)?);
            }
            "--title" if title.is_none() => title = Some(args.next().ok_or(USAGE)?),
            _ => return Err(USAGE.into()),
        }
    }
    let level = match (server, seed) {
        (Some(_), Some(_)) => return Err(USAGE.into()),
        (None, Some(seed)) => generation::generate_level(seed)?,
        (_, None) => Level::parse(LOCAL_MAP)?,
    };
    let (network, worker) = server.map(Network::start).transpose()?.unzip();
    let local = network.is_none();
    let chunks = ChunkView::new(level.layout);
    let patrols = if local {
        Patrols::new(&level)
    } else {
        Patrols::default()
    };
    let mut engine = Engine::new()
        .with_title(title.unwrap_or_else(|| "Top-down".into()))
        .with_size(1000, 640);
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
        local_center: None,
        chunks,
        opened: BTreeSet::new(),
        chests: BTreeMap::new(),
        interact: 0,
        world: World::default(),
        avatars: BTreeMap::new(),
        npcs: BTreeMap::new(),
        patrols,
        own: local.then_some(0),
        network,
        graphics: None,
        camera,
        last_snapshot: None,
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
