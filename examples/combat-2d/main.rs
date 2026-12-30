use game_engine::{
    Aabb2, CombatState2d, Combatant2d, Context, DebugLine2d, Engine, EngineError, Game, Hitbox2d,
    Hurtbox2d, InputButton, KeyCode, OrthographicCamera, ProjectileContact2d, Renderer, TextRun,
    UiFrame, UiItem, UiResponse, Vec2, World, cast_projectile_2d,
};

const ATTACKER: u64 = 1;
const TARGET: u64 = 2;

struct Demo {
    renderer: Option<Renderer>,
    world: World,
    combat: CombatState2d,
    target: Combatant2d,
    tick: u64,
    melee_until: u64,
    wall_enabled: bool,
    trajectory: Option<DebugLine2d>,
    status: &'static str,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            renderer: None,
            world: World::new(),
            combat: CombatState2d::default(),
            target: Combatant2d {
                id: TARGET,
                hurtbox: target_bounds(0.3),
                health: 100,
                knockback: Vec2::ZERO,
                invulnerable_until: 0,
            },
            tick: 0,
            melee_until: 0,
            wall_enabled: true,
            trajectory: None,
            status: "READY",
        }
    }
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("Tokio runtime");
        match runtime.block_on(Renderer::new(ctx.window())) {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        self.tick += 1;
        if ctx.input().action("quit").pressed {
            ctx.request_exit();
            return;
        }
        if ctx.input().action("reset").pressed {
            self.combat = CombatState2d::default();
            self.target.health = 100;
            self.target.hurtbox = target_bounds(0.3);
            self.target.invulnerable_until = 0;
            self.melee_until = 0;
            self.trajectory = None;
            self.status = "RESET";
        }
        if ctx.input().action("wall").pressed {
            self.wall_enabled = !self.wall_enabled;
            self.trajectory = None;
            self.status = "WALL TOGGLED";
        }
        if ctx.input().action("melee").pressed {
            self.melee_until = self.tick + 8;
            self.status = "MELEE";
        }

        let mut attacks = Vec::new();
        if self.tick < self.melee_until {
            attacks.push(Hitbox2d {
                attacker: ATTACKER,
                attack_id: self.melee_until * 2,
                bounds: melee_bounds(),
                damage: 15,
                knockback: Vec2::new(0.08, 0.0),
                invulnerability_ticks: 20,
            });
        }
        if ctx.input().action("sweep").pressed {
            let start = Vec2::new(-0.75, 0.0);
            let delta = Vec2::new(1.6, 0.0);
            let wall = [wall_bounds()];
            let walls = if self.wall_enabled { &wall[..] } else { &[] };
            let targets = [Hurtbox2d {
                target: TARGET,
                bounds: self.target.hurtbox,
            }];
            let hit = match cast_projectile_2d(start, delta, 0.03, walls, &targets) {
                Ok(hit) => hit,
                Err(error) => {
                    eprintln!("{error}");
                    ctx.request_exit();
                    return;
                }
            };
            let end = hit.map_or(start + delta, |hit| hit.position);
            self.trajectory = Some(DebugLine2d {
                start,
                end,
                color: [0.98, 0.85, 0.32],
            });
            match hit.map(|hit| hit.contact) {
                Some(ProjectileContact2d::Wall(_)) => self.status = "SWEEP STOPPED AT WALL",
                Some(ProjectileContact2d::Target(_)) => {
                    self.status = "SWEEP REACHED TARGET";
                    attacks.push(Hitbox2d {
                        attacker: ATTACKER,
                        attack_id: self.tick * 2 + 1,
                        bounds: self.target.hurtbox,
                        damage: 25,
                        knockback: Vec2::new(0.12, 0.0),
                        invulnerability_ticks: 20,
                    });
                }
                None => self.status = "SWEEP MISSED",
            }
        }

        let result = self
            .combat
            .step(self.tick, &attacks, std::slice::from_mut(&mut self.target));
        let events = match result {
            Ok(events) => events,
            Err(error) => {
                eprintln!("{error}");
                ctx.request_exit();
                return;
            }
        };
        if !events.is_empty() {
            let impulse = std::mem::take(&mut self.target.knockback);
            let next_x = (self.target.hurtbox.min().x + 0.105 + impulse.x).min(1.2);
            self.target.hurtbox = target_bounds(next_x);
            self.status = "HIT";
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let mut lines = Vec::new();
        if self.wall_enabled {
            outline(wall_bounds(), [0.33, 0.80, 0.90], &mut lines);
        }
        if self.tick < self.melee_until {
            outline(melee_bounds(), [0.95, 0.48, 0.24], &mut lines);
        }
        let immune = self.tick < self.target.invulnerable_until;
        let target_color = if immune {
            [0.90, 0.70, 0.95]
        } else {
            [0.48, 0.90, 0.61]
        };
        outline(self.target.hurtbox, target_color, &mut lines);
        lines.extend(self.trajectory.iter().copied());

        let label = format!(
            "J MELEE / SPACE SWEEP / B WALL / R RESET / ESC QUIT\nHP {} / INVULNERABILITY {} TICKS\n{}",
            self.target.health,
            self.target.invulnerable_until.saturating_sub(self.tick),
            self.status,
        );
        let ui = UiFrame {
            items: vec![UiItem::Text(TextRun {
                text: &label,
                position: Vec2::splat(18.0),
                scale: 1.5,
                color: [0.93, 0.95, 0.98, 1.0],
            })],
        };
        let camera = OrthographicCamera {
            position: Vec2::ZERO,
            height: 1.65,
        };
        if let Err(error) = renderer.render_sprites_with_ui(
            [0.025, 0.035, 0.057, 1.0],
            &self.world,
            &camera,
            &lines,
            &ui,
            UiResponse::default(),
        ) {
            ctx.request_exit_with_error(error.into());
        }
    }
}

fn target_bounds(x: f32) -> Aabb2 {
    let center = Vec2::new(x, 0.0);
    let half = Vec2::new(0.105, 0.16);
    Aabb2::new(center - half, center + half).unwrap()
}

fn wall_bounds() -> Aabb2 {
    Aabb2::new(Vec2::new(-0.26, -0.3), Vec2::new(-0.24, 0.3)).unwrap()
}

fn melee_bounds() -> Aabb2 {
    Aabb2::new(Vec2::new(-0.13, -0.18), Vec2::new(0.57, 0.18)).unwrap()
}

fn outline(bounds: Aabb2, color: [f32; 3], lines: &mut Vec<DebugLine2d>) {
    let min = bounds.min();
    let max = bounds.max();
    let corners = [min, Vec2::new(min.x, max.y), max, Vec2::new(max.x, min.y)];
    for index in 0..corners.len() {
        lines.push(DebugLine2d {
            start: corners[index],
            end: corners[(index + 1) % corners.len()],
            color,
        });
    }
}

fn main() -> Result<(), EngineError> {
    let mut engine = Engine::new().with_title("Combat 2D").with_size(700, 430);
    for (action, key) in [
        ("melee", KeyCode::KeyJ),
        ("sweep", KeyCode::Space),
        ("wall", KeyCode::KeyB),
        ("reset", KeyCode::KeyR),
        ("quit", KeyCode::Escape),
    ] {
        engine = engine.with_action_binding(action, InputButton::Key(key));
    }
    engine.run(Demo::default())
}
