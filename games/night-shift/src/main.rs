mod apartment;
mod audio;
mod benchmark;
mod cat;
mod dog;
mod level;
mod mission;
mod profile;
mod quadruped_rig;
mod screens;

use std::{
    cell::RefCell,
    error::Error,
    num::NonZeroU32,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use benchmark::Mode;
use game_engine::{
    AmbientLight2d, AssetId, AssetStore, CameraShake2d, Context, DebugLine2d, Engine, Entity,
    Frame2d, FrameStatus, Game, InputButton, KeyCode, Material2dId, MultiLighting2d, NormalMap2d,
    OrthographicCamera, ParallaxLayer2d, ParticleSystem2d, PerceptionState, PostEffect2d,
    PresentMode, RenderOptions2d, Renderer, Sprite, SpriteMaterial2d, TextRun, Transform, UiEvent,
    UiFrame, UiItem, UiPanel, UiRect, UiResponse, UiState, Vec2, World, logical_viewport,
};
use mission::{Gait, Mission, Phase};
use profile::{Profile, Quality};

struct Graphics {
    renderer: Renderer,
    world: World,
    dog_rig: quadruped_rig::Rig,
    objective: Entity,
    nut: Entity,
    furniture: Vec<Entity>,
    shadow_occluders: Vec<game_engine::Aabb2>,
    particles: ParticleSystem2d,
    particle_tick: Option<u64>,
    window_light: Entity,
    window_parallax: ParallaxLayer2d,
    window_material: Material2dId,
    shake: CameraShake2d,
    previous_stun: u64,
    shown_camera: Option<OrthographicCamera>,
    cat_rig: quadruped_rig::Rig,
    sausage: Entity,
}

impl Graphics {
    fn new(ctx: &Context, mission: &Mission, root: PathBuf) -> Result<Self, Box<dyn Error>> {
        let mut renderer = pollster::block_on(Renderer::new(ctx.window()))?;
        let dog_registration = std::fs::read(root.join("dog-rig-body.bin"))?;
        let mut assets = AssetStore::new(root);
        let mut texture = |name: &str| -> Result<_, Box<dyn Error>> {
            let id = assets.load(name)?;
            renderer.load_sprite_texture(&assets, id)?;
            Ok(id)
        };
        let materials = texture("apartment-surfaces.png")?;
        let glow = texture("apartment-glow.png")?;
        let furniture = apartment::FURNITURE
            .iter()
            .map(|prop| texture(prop.asset))
            .collect::<Result<Vec<_>, _>>()?;
        let grate = texture("grate.png")?;
        let dog_body = texture("dog-rig-body.png")?;
        let dog_legs = texture("dog-rig-legs.png")?;
        let cat_body = texture("cat-rig-body.png")?;
        let cat_legs = texture("cat-rig-legs.png")?;
        let fridge = texture("fridge.png")?;
        let box_texture = texture("box.png")?;
        let sausage_texture = texture("sausage.png")?;
        let goal_texture = texture("goal.png")?;
        let nut_texture = texture("nut.png")?;
        let window_source = assets.load("window-reflection.wgsl")?;
        let window_material = renderer.create_material_2d(&assets, window_source, [[0.0; 4]; 4])?;
        let grate_normal = assets.load("grate-normal.png")?;
        renderer.load_normal_map(&assets, grate_normal)?;
        let mut world = World::new();
        for (center, tile) in mission.level.tiles() {
            let covered =
                tile == b'#' && apartment::FURNITURE.iter().any(|prop| prop.covers(center));
            let wall = tile == b'#' && !covered;
            let layer = if wall {
                mission.level.depth_layer(center)
            } else {
                0
            };
            let entity = sprite(
                &mut world,
                if tile == b'+' { grate } else { materials },
                center,
                1.0,
                layer,
            )?;
            if tile == b'+' {
                world.insert(entity, NormalMap2d(grate_normal))?;
            } else {
                world.insert(entity, apartment::surface(center, wall))?;
            }
        }
        let mut window_light = None;
        for (index, lamp) in apartment::LIGHTS.iter().enumerate() {
            let entity = sprite(&mut world, glow, lamp.position, lamp.radius, 1)?;
            world.get_mut::<Sprite>(entity).unwrap().size.y *= 0.72;
            world.insert(entity, apartment::light_patch(index))?;
            if index == 0 {
                window_light = Some(entity);
            }
        }
        let window_light = window_light.expect("living room light");
        let window_parallax = ParallaxLayer2d::new(apartment::LIVING_WINDOW, Vec2::new(0.96, 0.99))
            .expect("finite window light");
        let mut furniture_entities = Vec::with_capacity(apartment::FURNITURE.len());
        for (prop, texture) in apartment::FURNITURE.iter().zip(furniture) {
            let entity = sprite(
                &mut world,
                texture,
                prop.position,
                prop.size.x,
                mission.level.depth_layer(prop.ground()),
            )?;
            world.get_mut::<Sprite>(entity).unwrap().size = prop.size;
            world.insert(entity, prop.frame(false))?;
            furniture_entities.push(entity);
        }
        let cat_rig = quadruped_rig::Rig::new(&mut world, cat_body, cat_legs);
        let dog_rig =
            quadruped_rig::Rig::new_dog(&mut world, dog_body, dog_legs, dog_registration)?;
        sprite(
            &mut world,
            fridge,
            mission.level.journal,
            1.0,
            mission.level.depth_layer(mission.level.journal),
        )?;
        sprite(
            &mut world,
            box_texture,
            mission.level.train,
            1.15,
            mission.level.depth_layer(mission.level.train),
        )?;
        let sausage = sprite(&mut world, sausage_texture, mission.level.journal, 0.46, 3)?;
        let objective = sprite(&mut world, goal_texture, mission.level.journal, 1.0, 1)?;
        let nut = sprite(&mut world, nut_texture, mission.level.nut, 0.47, 1)?;
        Ok(Self {
            renderer,
            world,
            dog_rig,
            furniture: furniture_entities,
            shadow_occluders: apartment::shadow_occluders(&mission.level),
            objective,
            nut,
            particles: ParticleSystem2d::new(72, 152),
            particle_tick: None,
            window_light,
            window_parallax,
            window_material,
            shake: CameraShake2d::new(72),
            previous_stun: 0,
            shown_camera: None,
            cat_rig,
            sausage,
        })
    }

    fn apartment_effects(
        &mut self,
        app: &App,
        fixed: Duration,
        frozen: bool,
        camera: OrthographicCamera,
    ) -> Result<OrthographicCamera, Box<dyn Error>> {
        let tick = app.mission.tick;
        let elapsed = self
            .particle_tick
            .map_or(0, |previous| tick.saturating_sub(previous));
        let stun = app.mission.guard.stunned;
        let maximum = app.profile.quality == Quality::Maximum;
        let reset = self.particle_tick.is_some_and(|previous| tick < previous);
        if reset || !maximum {
            self.shake.clear();
        } else if !frozen && stun > tick && stun != self.previous_stun {
            self.shake.trigger(0.055, Duration::from_millis(220));
        } else if !frozen {
            self.shake.advance(fixed * elapsed.min(60) as u32);
        }
        self.previous_stun = stun;
        let mut position = apartment::LIVING_WINDOW;
        if maximum {
            position = self.window_parallax.position(camera.position);
            self.world
                .insert(self.window_light, SpriteMaterial2d(self.window_material))?;
            let mut parameters = [[0.0; 4]; 4];
            parameters[0][0] = (tick % 65_536) as f32 * fixed.as_secs_f32();
            self.renderer
                .set_material_parameters_2d(self.window_material, parameters)?;
        } else {
            self.world.remove::<SpriteMaterial2d>(self.window_light);
        }
        self.world
            .get_mut::<Transform>(self.window_light)
            .unwrap()
            .position = position.extend(0.0);
        Ok(self.shake.projection(&camera))
    }

    fn draw(
        &mut self,
        app: &App,
        ctx: &Context,
    ) -> Result<(bool, Option<Duration>), Box<dyn Error>> {
        let began = Instant::now();
        let mission = &app.mission;
        let frozen = app.menu || matches!(mission.phase, Phase::Caught | Phase::Escaped);
        let alpha = if frozen || app.benchmark.is_some() {
            1.0
        } else {
            ctx.interpolation_alpha()
        };
        let player = mission.previous_player.lerp(mission.player, alpha);
        let guard = mission
            .guard
            .previous_position
            .lerp(mission.guard.position, alpha);
        let stunned = mission.guard.stunned > mission.tick;
        self.cat_rig.draw(
            &mut self.world,
            &mission.cat.rig,
            player,
            alpha,
            mission.level.depth_layer(player) - 3,
        )?;
        self.dog_rig.draw(
            &mut self.world,
            &mission.guard.motion.rig,
            guard,
            alpha,
            mission.level.depth_layer(guard),
        )?;
        for (item, &entity) in apartment::FURNITURE.iter().zip(&self.furniture) {
            let faded = item.hides(player, Vec2::new(0.55, 0.65))
                || item.hides(guard, Vec2::new(0.95, 0.75));
            *self
                .world
                .get_mut::<game_engine::SpriteFrame>(entity)
                .unwrap() = item.frame(faded);
        }
        let sausage = if mission.phase == Phase::Returning || mission.phase == Phase::Escaped {
            player + Vec2::new(0.0, 0.62)
        } else {
            mission.level.journal + Vec2::new(0.0, 0.42)
        };
        self.world
            .get_mut::<Transform>(self.sausage)
            .unwrap()
            .position = sausage.extend(0.0);
        let carrier = if matches!(mission.phase, Phase::Returning | Phase::Escaped) {
            player
        } else {
            mission.level.journal
        };
        self.world.get_mut::<Sprite>(self.sausage).unwrap().layer =
            mission.level.depth_layer(carrier) + 1;
        let target = if mission.phase == Phase::Outbound {
            mission.level.journal
        } else {
            mission.level.train
        };
        for (entity, point) in [
            (self.objective, target),
            (self.nut, mission.nut.unwrap_or(Vec2::splat(-200.0))),
        ] {
            self.world.get_mut::<Transform>(entity).unwrap().position = point.extend(0.0);
        }
        let viewport = ctx.window().inner_size();
        let height = if app.benchmark.is_some() {
            benchmark::VIEW_HEIGHT
        } else {
            app.view_height
        };
        let camera = if app.circle_gait.is_some() || app.smoke_frames.is_some() {
            OrthographicCamera {
                position: player,
                height: apartment::DEFAULT_VIEW_HEIGHT,
            }
        } else {
            apartment::camera(
                player,
                height,
                viewport.width.max(1) as f32 / viewport.height.max(1) as f32,
                mission.level.bounds,
            )
        };
        let camera = self.apartment_effects(app, ctx.fixed_timestep(), frozen, camera)?;
        let color = match mission.guard.memory.state() {
            PerceptionState::Detected => [1.0, 0.22, 0.15],
            PerceptionState::Suspicious | PerceptionState::Lost => [1.0, 0.61, 0.18],
            _ => [0.83, 0.81, 0.36],
        };
        let mut lines = Vec::new();
        if mission.safe_zone_active() {
            let min = level::SAFE_MIN;
            let max = level::SAFE_MAX;
            let corners = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)];
            for (start, end) in corners.into_iter().zip(corners.into_iter().cycle().skip(1)) {
                lines.push(DebugLine2d {
                    start,
                    end,
                    color: [0.35, 0.84, 0.68],
                });
            }
        }
        if !stunned {
            vision_outline(&mut lines, mission, guard, mission.gait, color);
        }
        if let Some(&destination) = app.route.back() {
            let radius = 0.15;
            for direction in [Vec2::X, Vec2::Y] {
                lines.push(DebugLine2d {
                    start: destination - direction * radius,
                    end: destination + direction * radius,
                    color: [0.46, 0.86, 0.80],
                });
            }
        }
        if let Some((point, until)) = mission.noise {
            let radius = 0.15 + (35 - (until - mission.tick)) as f32 * 0.035;
            for step in 0..16 {
                let angle = step as f32 * std::f32::consts::TAU / 16.0;
                let next = angle + std::f32::consts::TAU / 16.0;
                lines.push(DebugLine2d {
                    start: point + Vec2::from_angle(angle) * radius,
                    end: point + Vec2::from_angle(next) * radius,
                    color: [0.43, 0.79, 0.89],
                });
            }
        }
        let objective = match mission.phase {
            Phase::Outbound => "Steal sausage from the fridge",
            Phase::Returning => "Return to the cardboard box",
            Phase::Escaped => "Sausage secured.",
            Phase::Caught => "Caught.",
        };
        let details = "RMB Move / Ctrl Sneak / Shift Run / Wheel Zoom";
        let quality = if app.profile.quality == Quality::Maximum {
            "MAXIMUM"
        } else {
            "MINIMUM"
        };
        let alert = if app
            .rejected_click_at
            .is_some_and(|time| time.elapsed() < Duration::from_secs(1))
        {
            "NO PATH TO TARGET"
        } else {
            match mission.guard.memory.state() {
                PerceptionState::Detected => "SEEN",
                PerceptionState::Suspicious => "GUARD ALERT",
                PerceptionState::Lost => "GUARD SEARCHING",
                _ => "",
            }
        };
        let footer = if mission.player_is_safe() && alert.is_empty() {
            format!("SAFE / F2 {quality} / {:.0} FPS", ctx.fps())
        } else if alert.is_empty() {
            format!("F2 {quality} / {:.0} FPS", ctx.fps())
        } else {
            format!("{alert} / {:.0} FPS", ctx.fps())
        };
        if !stunned && mission.guard.memory.state() == PerceptionState::Detected {
            let direction = (guard - player).normalize_or_zero();
            if direction != Vec2::ZERO {
                let tip = player + direction * 0.95;
                let side = direction.perp() * 0.15;
                for tail in [tip - direction * 0.22 + side, tip - direction * 0.22 - side] {
                    lines.push(DebugLine2d {
                        start: tail,
                        end: tip,
                        color,
                    });
                }
            }
        }
        let window = ctx.window();
        let viewport = logical_viewport(window.inner_size(), window.scale_factor());
        let hud_scale = ((viewport.x - 24.0) / 690.0)
            .min(viewport.y / 420.0)
            .clamp(0.1, 1.0);
        let panel_size = Vec2::new(690.0, 105.0) * hud_scale;
        let logical_screen = |world| {
            camera
                .world_to_screen(world, window.inner_size())
                .map(|point| {
                    Vec2::new(point.x as f32, point.y as f32) / window.scale_factor() as f32
                })
        };
        let hud_origin = logical_screen(player + Vec2::new(-1.0, 1.25))
            .zip(logical_screen(player + Vec2::new(1.0, -0.15)))
            .map_or(Vec2::splat(12.0), |(min, max)| {
                apartment::hud_origin(viewport, panel_size, min, max)
            });
        let mut ui = UiFrame::default();
        ui.items.push(UiItem::Panel(UiPanel {
            rect: UiRect {
                position: hud_origin,
                size: panel_size,
            },
            color: [0.013, 0.025, 0.043, 0.97],
        }));
        for (row, text) in [objective, details, &footer].into_iter().enumerate() {
            ui.items.push(UiItem::Text(TextRun {
                text,
                position: hud_origin + Vec2::new(16.0, 14.0 + row as f32 * 28.0) * hud_scale,
                scale: if row == 0 { 3.0 } else { 2.4 } * hud_scale,
                color: if row == 0 {
                    [0.96, 0.77, 0.36, 1.0]
                } else if row == 2 && !alert.is_empty() {
                    [1.0, 0.61, 0.39, 1.0]
                } else {
                    [0.74, 0.88, 0.93, 1.0]
                },
            }));
        }
        let mut frame = Frame2d::new(&self.world, &camera, [0.016, 0.023, 0.036, 1.0]);
        frame.debug_lines = &lines;
        let ending = app.modal_screen(ctx);
        frame.ui = Some(
            ending
                .as_ref()
                .map_or((&ui, UiResponse::default()), |screen| {
                    (screen, app.screen_response)
                }),
        );
        let mut options = RenderOptions2d::default();
        let last_tick = self.particle_tick.replace(mission.tick);
        if last_tick.is_none_or(|tick| tick > mission.tick) {
            self.particles.clear();
        }
        if app.profile.quality == Quality::Maximum {
            if !frozen
                && let Some(previous) = last_tick
                && mission.tick > previous
            {
                let elapsed = mission.tick - previous;
                self.particles
                    .update(ctx.fixed_timestep() * elapsed.min(60) as u32);
                if mission.tick / 13 != previous / 13 {
                    self.particles
                        .emit(apartment::LIVING_WINDOW, apartment::dust(false));
                }
                if mission.tick / 17 != previous / 17 {
                    self.particles
                        .emit(apartment::KITCHEN_LAMP, apartment::dust(true));
                }
            }
            frame.particles = Some(&self.particles);
            frame.lighting = Some(MultiLighting2d {
                ambient: AmbientLight2d([0.57, 0.55, 0.62]),
                points: &apartment::LIGHTS,
                occluders: &self.shadow_occluders,
            });
            options.effects = &[PostEffect2d::Bloom {
                threshold: 0.9,
                strength: 0.13,
            }];
        } else if !self.particles.is_empty() {
            self.particles.clear();
        }
        if app
            .benchmark
            .as_ref()
            .is_some_and(|bench| bench.mode == Mode::Work)
        {
            let preparation = began.elapsed();
            let sample = self.renderer.render_scene_2d_profiled(frame, options)?;
            return Ok((
                sample.is_some(),
                sample.map(|sample| preparation + sample.cpu + sample.gpu_wait),
            ));
        }
        let status = self.renderer.render_scene_2d(frame, options)?;
        if status == FrameStatus::Presented {
            self.shown_camera = Some(camera);
        }
        Ok((status == FrameStatus::Presented, None))
    }
}

fn vision_outline(
    lines: &mut Vec<DebugLine2d>,
    mission: &Mission,
    origin: Vec2,
    gait: Gait,
    color: [f32; 3],
) {
    let edge = |index: u32| {
        let angle = -0.825 + 1.65 * index as f32 / 24.0;
        let heading = mission.guard.facing.y.atan2(mission.guard.facing.x);
        let direction = Vec2::from_angle(heading + angle);
        let target = origin + direction * gait.range();
        let fraction = match game_engine::grid_sight_2d(origin, target, 96, |x, y| {
            mission.level.tile(x, y) == b'#'
                || (mission.safe_zone_active() && level::Level::safe_tile(x, y))
        }) {
            game_engine::GridSight2d::Clear => 1.0,
            game_engine::GridSight2d::Blocked(fraction) => fraction,
            game_engine::GridSight2d::Unknown => 0.0,
        };
        origin.lerp(target, fraction)
    };
    let mut previous = edge(0);
    for index in 1..=24 {
        let next = edge(index);
        if mission.level.guard_clear(
            previous.lerp(origin, 0.01),
            next.lerp(origin, 0.01),
            mission.safe_zone_active(),
        ) {
            lines.push(DebugLine2d {
                start: previous,
                end: next,
                color,
            });
        }
        previous = next;
    }
    for endpoint in [edge(0), edge(24)] {
        lines.push(DebugLine2d {
            start: origin,
            end: endpoint,
            color,
        });
    }
}

fn sprite(
    world: &mut World,
    texture: AssetId,
    position: Vec2,
    size: f32,
    layer: i32,
) -> Result<Entity, Box<dyn Error>> {
    let entity = world.spawn();
    world.insert(
        entity,
        Transform {
            position: position.extend(0.0),
            ..Default::default()
        },
    )?;
    world.insert(
        entity,
        Sprite {
            texture,
            size: Vec2::splat(size),
            layer,
        },
    )?;
    Ok(entity)
}

struct App {
    mission: Mission,
    view_height: f32,
    profile: Profile,
    menu: bool,
    started: bool,
    route: std::collections::VecDeque<Vec2>,
    rejected_click_at: Option<Instant>,
    screen_pointer: UiState,
    screen_response: UiResponse,
    graphics: Option<Graphics>,
    audio: Option<audio::Audio>,
    fatal: Rc<RefCell<Option<Box<dyn Error>>>>,
    resources: PathBuf,
    smoke_frames: Option<u32>,
    circle_gait: Option<Gait>,
    benchmark: Option<benchmark::Benchmark>,
    benchmark_simulation: Option<Duration>,
}

impl App {
    fn benchmark_present_mode(&self) -> Option<PresentMode> {
        self.benchmark.as_ref().map(|bench| match bench.mode {
            Mode::Present => PresentMode::Fifo,
            Mode::Work | Mode::Throughput => PresentMode::Immediate,
        })
    }

    fn can_resume(&self) -> bool {
        self.started && matches!(self.mission.phase, Phase::Outbound | Phase::Returning)
    }

    fn modal_screen(&self, ctx: &Context) -> Option<UiFrame<'static>> {
        if self.benchmark.is_some() {
            return None;
        }
        let window = ctx.window();
        let viewport = logical_viewport(window.inner_size(), window.scale_factor());
        if self.menu {
            return Some(screens::menu(
                viewport,
                self.can_resume(),
                self.profile.checkpoint,
            ));
        }
        screens::screen(self.mission.phase, viewport, self.profile.checkpoint)
    }

    fn start_over(&mut self) {
        self.profile.checkpoint = false;
        self.save();
        self.mission = Mission::new(false);
        self.route.clear();
        self.menu = false;
        self.started = true;
        self.screen_pointer.cancel();
    }

    fn save(&self) {
        if self.smoke_frames.is_some() || self.circle_gait.is_some() || self.benchmark.is_some() {
            return;
        }
        if let Err(error) = self.profile.write() {
            eprintln!("Night Shift profile: {error}");
        }
    }
}

impl Game for App {
    fn start(&mut self, ctx: &mut Context) {
        let benchmark_window = self
            .benchmark
            .as_ref()
            .map_or(benchmark::WindowMode::Standard, |bench| bench.window_mode);
        if benchmark_window != benchmark::WindowMode::Standard {
            let window = ctx.window();
            let Some(monitor) = window.current_monitor() else {
                self.fatal
                    .replace(Some("benchmark requires a current monitor".into()));
                ctx.request_exit();
                return;
            };
            let size = monitor.size();
            self.benchmark
                .as_mut()
                .expect("benchmark window")
                .expected_size = size;
            if benchmark_window == benchmark::WindowMode::Borderless {
                ctx.set_fullscreen(true);
            } else {
                let _ = window.request_inner_size(size);
            }
        }
        match Graphics::new(ctx, &self.mission, self.resources.clone()) {
            Ok(mut graphics) => {
                if let Some(mode) = self.benchmark_present_mode() {
                    if benchmark_window == benchmark::WindowMode::Standard {
                        let _ = ctx
                            .window()
                            .request_inner_size(game_engine::PhysicalSize::new(1920, 1080));
                    }
                    graphics.renderer.set_present_mode(mode);
                    graphics.renderer.set_maximum_frame_latency(
                        self.benchmark
                            .as_ref()
                            .and_then(|bench| bench.requested_frame_latency),
                    );
                    let adapter = graphics.renderer.adapter_info();
                    eprintln!(
                        "Night Shift renderer: {:?}, {}, {} {}",
                        adapter.backend, adapter.name, adapter.driver, adapter.driver_info
                    );
                }
                self.graphics = Some(graphics);
            }
            Err(error) => {
                self.fatal.replace(Some(error));
                ctx.request_exit();
            }
        }
        if self.benchmark.is_none() {
            let limit = if self.smoke_frames.is_some() || self.circle_gait.is_some() {
                NonZeroU32::new(60)
            } else {
                self.profile.quality.fps_limit()
            };
            ctx.set_fps_limit(limit);
        }
        if self.graphics.is_some()
            && self.smoke_frames.is_none()
            && self.circle_gait.is_none()
            && self.benchmark.is_none()
        {
            match audio::Audio::new(&self.resources) {
                Ok(audio) => self.audio = Some(audio),
                Err(error) => eprintln!("Night Shift audio unavailable: {error}"),
            }
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        if self.menu || self.benchmark.is_some() {
            return;
        }
        if self.smoke_frames.is_some()
            && let Some(point) = cat::showcase_target(self.mission.tick)
        {
            self.mission.replace_route(&mut self.route, point);
        }
        let held = ctx.input().modifiers();
        let gait = self.circle_gait.unwrap_or_else(|| {
            if self.smoke_frames.is_some() {
                Gait::Walk
            } else {
                Gait::from_held(held.control_key(), held.shift_key())
            }
        });
        let previous = self.mission.phase;
        let noise = self.mission.noise;
        let stunned = self.mission.guard.stunned;
        let collected_journal = self.mission.step_route(
            &mut self.route,
            gait,
            ctx.input().action("throw").pressed,
            ctx.fixed_timestep(),
        );
        if let Some(audio) = &mut self.audio {
            audio.update(
                self.mission.noise.is_some() && self.mission.noise != noise
                    || stunned != self.mission.guard.stunned,
                collected_journal,
            );
        }
        let escaped = previous != Phase::Escaped && self.mission.phase == Phase::Escaped;
        if collected_journal || escaped {
            self.profile.checkpoint = collected_journal;
            self.save();
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        if self.benchmark.is_some() || self.circle_gait.is_some() {
            return;
        }
        if !self.menu && matches!(self.mission.phase, Phase::Outbound | Phase::Returning) {
            self.view_height =
                apartment::zoom_height(self.view_height, ctx.input().wheel_delta_logical().y);
        }
        let mouse = game_engine::MouseButton::Right;
        if !self.menu
            && matches!(self.mission.phase, Phase::Outbound | Phase::Returning)
            && let Some(pixel) = ctx.input().mouse_press_position_physical(mouse)
            && let Some(camera) = self
                .graphics
                .as_ref()
                .and_then(|graphics| graphics.shown_camera)
            && let Some(point) = camera.screen_to_world(pixel, ctx.window().inner_size())
        {
            if self.mission.replace_route(&mut self.route, point) {
                self.rejected_click_at = None;
            } else {
                self.rejected_click_at = Some(Instant::now());
            }
        }
        let pressed = |action| ctx.input().action(action).pressed;
        let [quality, confirm, menu] = ["quality", "confirm", "menu"].map(pressed);
        if quality {
            self.profile.quality = if self.profile.quality == Quality::Minimum {
                Quality::Maximum
            } else {
                Quality::Minimum
            };
            ctx.set_fps_limit(self.profile.quality.fps_limit());
            self.save();
        }
        if let Some(screen) = self.modal_screen(ctx) {
            self.screen_response = self.screen_pointer.update(ctx.input(), &screen);
            let clicked = self.screen_response.event;
            if clicked == Some(UiEvent::Clicked(screens::EXIT)) {
                ctx.request_exit();
                return;
            }
            if self.menu {
                match clicked {
                    Some(UiEvent::Clicked(screens::START)) => self.start_over(),
                    Some(UiEvent::Clicked(screens::CONTINUE)) => {
                        if !self.can_resume() {
                            self.mission = Mission::new(true);
                            self.route.clear();
                        }
                        self.menu = false;
                        self.started = true;
                        self.screen_pointer.cancel();
                    }
                    _ => {}
                }
            } else if confirm || clicked == Some(UiEvent::Clicked(screens::RESTART)) {
                self.start_over();
            } else if clicked == Some(UiEvent::Clicked(screens::CHECKPOINT)) {
                self.mission = Mission::new(true);
                self.route.clear();
                self.screen_pointer.cancel();
            }
        } else {
            self.screen_pointer.cancel();
            self.screen_response = UiResponse::default();
        }
        if menu {
            if self.menu {
                ctx.request_exit();
            } else {
                self.mission.previous_player = self.mission.player;
                self.mission.guard.previous_position = self.mission.guard.position;
                self.menu = true;
            }
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(mut graphics) = self.graphics.take() else {
            return;
        };
        if let Some(benchmark) = &mut self.benchmark {
            let window = ctx.window();
            let size = window.inner_size();
            let expected = benchmark.expected_size;
            let borderless = benchmark.window_mode == benchmark::WindowMode::Borderless;
            if size != expected || window.fullscreen().is_some() != borderless {
                self.fatal.replace(Some(
                    format!(
                        "benchmark requires {} at {}x{}, got {}x{}",
                        benchmark.window_mode.label(),
                        expected.width,
                        expected.height,
                        size.width,
                        size.height
                    )
                    .into(),
                ));
                ctx.request_exit();
                return;
            }
            if self.benchmark_simulation.is_none() {
                let simulation_start = Instant::now();
                if let Err(error) = benchmark.step(&mut self.mission, ctx.fixed_timestep()) {
                    self.fatal.replace(Some(error.into()));
                    ctx.request_exit();
                    return;
                }
                self.benchmark_simulation = Some(simulation_start.elapsed());
            }
        }
        match graphics.draw(self, ctx) {
            Ok((presented, work)) => {
                if presented && let Some(expected) = self.benchmark_present_mode() {
                    let actual = graphics.renderer.active_present_mode();
                    if actual != Some(expected) {
                        self.fatal.replace(Some(
                            format!("benchmark requires {expected:?}; surface selected {actual:?}")
                                .into(),
                        ));
                        ctx.request_exit();
                        return;
                    }
                }
                self.graphics = Some(graphics);
                if !presented {
                    return;
                }
                let simulation_time = self.benchmark_simulation.take().unwrap_or_default();
                if let Some(benchmark) = &mut self.benchmark
                    && benchmark.presented(work.map(|time| time + simulation_time), || {
                        let window = ctx.window();
                        (
                            window
                                .current_monitor()
                                .and_then(|monitor| monitor.refresh_rate_millihertz()),
                            window.inner_size(),
                        )
                    })
                {
                    ctx.request_exit();
                }
                if self.circle_gait.is_some() && self.route.is_empty() {
                    println!("Night Shift rendered two laps using the cat rig");
                    ctx.request_exit();
                }
                if let Some(frames) = &mut self.smoke_frames {
                    *frames -= 1;
                    match *frames {
                        204 => self.menu = false,
                        12 => self.mission.phase = Phase::Escaped,
                        6 => self.mission.phase = Phase::Caught,
                        0 => {
                            println!(
                                "Night Shift rendered the start menu, E/NE/N walkthrough and both endings"
                            );
                            ctx.request_exit();
                        }
                        _ => {}
                    }
                }
            }
            Err(error) => {
                self.fatal.replace(Some(error));
                ctx.request_exit();
            }
        }
    }
}

impl Quality {
    fn fps_limit(self) -> Option<NonZeroU32> {
        match self {
            Self::Minimum => None,
            Self::Maximum => NonZeroU32::new(60),
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut resources = std::env::current_exe()?.with_file_name("resources");
    let mut smoke_frames = None;
    let mut circle_direction = None;
    let mut circle_gait = None;
    let mut profile = Profile::read().unwrap_or_else(|error| {
        eprintln!("Night Shift profile: {error}");
        Profile::default()
    });
    let mut quality = None;
    let mut benchmark_mode = None;
    let mut frame_latency = None;
    let mut benchmark_window = None;
    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--resources") => resources = args.next().ok_or("missing resources path")?.into(),
            Some("--smoke") => smoke_frames = Some(210),
            Some("--walk-circle") => circle_direction = Some(1.0),
            Some("--walk-circle-reverse") => circle_direction = Some(-1.0),
            Some("--circle-gait") => {
                let mode = args.next().ok_or("missing circle gait")?;
                circle_gait = Some(match mode.to_str() {
                    Some("walk") => Gait::Walk,
                    Some("run") => Gait::Run,
                    Some("sneak") => Gait::Sneak,
                    _ => return Err("circle gait must be walk, run, or sneak".into()),
                });
            }
            Some("--minimum") => quality = Some(Quality::Minimum),
            Some("--maximum") => quality = Some(Quality::Maximum),
            Some(flag @ ("--benchmark-work" | "--benchmark-display" | "--benchmark-present")) => {
                let mode = match flag {
                    "--benchmark-work" => Mode::Work,
                    "--benchmark-display" => Mode::Throughput,
                    _ => Mode::Present,
                };
                if benchmark_mode.replace(mode).is_some() {
                    return Err("select only one benchmark mode".into());
                }
            }
            Some("--benchmark-frame-latency") => {
                let value = args.next().ok_or("missing benchmark frame latency")?;
                let value = value.to_str().ok_or("invalid benchmark frame latency")?;
                frame_latency = Some(
                    value
                        .parse::<NonZeroU32>()
                        .ok()
                        .filter(|value| value.get() <= 3)
                        .ok_or("benchmark frame latency must be 1, 2 or 3")?,
                );
            }
            Some("--benchmark-window") => {
                let value = args.next().ok_or("missing benchmark window mode")?;
                benchmark_window = Some(match value.to_str() {
                    Some("desktop-size") => benchmark::WindowMode::DesktopSize,
                    Some("borderless") => benchmark::WindowMode::Borderless,
                    _ => {
                        return Err(
                            "benchmark window mode must be desktop-size or borderless".into()
                        );
                    }
                });
            }
            _ => return Err(format!("unknown argument: {}", argument.to_string_lossy()).into()),
        }
    }
    if smoke_frames.is_some() && benchmark_mode.is_some() {
        return Err("--smoke runs independently of benchmarks".into());
    }
    let mut benchmark = benchmark_mode.map(benchmark::Benchmark::new);
    if let Some(latency) = frame_latency {
        let bench = benchmark
            .as_mut()
            .filter(|bench| bench.mode == Mode::Present)
            .ok_or("--benchmark-frame-latency requires --benchmark-present")?;
        bench.requested_frame_latency = Some(latency);
    }
    if let Some(window_mode) = benchmark_window {
        let bench = benchmark
            .as_mut()
            .filter(|bench| bench.mode == Mode::Present)
            .ok_or("--benchmark-window requires --benchmark-present")?;
        bench.window_mode = window_mode;
    }
    if circle_gait.is_some() && circle_direction.is_none() {
        return Err("--circle-gait requires --walk-circle or --walk-circle-reverse".into());
    }
    if smoke_frames.is_some() || circle_direction.is_some() || benchmark.is_some() {
        profile = Profile::default();
    }
    if let Some(quality) = quality {
        profile.quality = quality;
    }
    let mut engine = Engine::new()
        .with_title("Ночная смена / Night Shift")
        .with_size(1280, 720);
    if benchmark.is_some() {
        engine = engine.with_size(1920, 1080).with_fps_limit(None);
    }
    for (action, key) in [
        ("throw", KeyCode::Space),
        ("menu", KeyCode::Escape),
        ("quality", KeyCode::F2),
        ("confirm", KeyCode::Enter),
    ] {
        engine = engine.with_action_binding(action, InputButton::Key(key));
    }
    if benchmark
        .as_ref()
        .is_some_and(|bench| bench.mode == Mode::Present)
    {
        std::thread::sleep(Duration::from_secs(5));
    }
    let fatal = Rc::new(RefCell::new(None));
    let mut mission = Mission::new(profile.checkpoint);
    let route = if let Some(sign) = circle_direction {
        if smoke_frames.is_some() || benchmark.is_some() {
            return Err("the walking preview runs independently of smoke and benchmarks".into());
        }
        let (start, route) = cat::walk_circle(sign);
        mission.player = start;
        mission.previous_player = start;
        route
    } else {
        Default::default()
    };
    engine.run(App {
        mission,
        view_height: apartment::DEFAULT_VIEW_HEIGHT,
        profile,
        menu: benchmark.is_none() && circle_direction.is_none(),
        started: false,
        route,
        rejected_click_at: None,
        screen_pointer: UiState::default(),
        screen_response: UiResponse::default(),
        graphics: None,
        audio: None,
        fatal: fatal.clone(),
        resources,
        smoke_frames,
        circle_gait: circle_direction.map(|_| circle_gait.unwrap_or(Gait::Walk)),
        benchmark,
        benchmark_simulation: None,
    })?;
    if let Some(error) = fatal.take() {
        return Err(error);
    }
    Ok(())
}
