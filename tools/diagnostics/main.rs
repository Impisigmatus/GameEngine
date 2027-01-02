use std::{
    error::Error,
    hint::black_box,
    path::PathBuf,
    time::{Duration, Instant},
};

use game_engine::{
    ConsoleMode, Context, DebugConsole, DebugLine2d, Engine, Entity, FieldInspector, Game,
    InputButton, KeyCode, OrthographicCamera, Renderer, SystemClipboard, TextRun, Transform,
    UiFrame, UiItem, UiPanel, UiRect, UiTextEditState, Vec2, World, write_panic_report,
};

const STEP: Duration = Duration::from_millis(100);
const CLEAR: [f64; 4] = [0.025, 0.045, 0.07, 1.0];

struct Speed(f32);

struct Demo {
    world: World,
    entity: Entity,
    ticks: u64,
    console: DebugConsole,
    open: bool,
    line: UiTextEditState,
    clipboard: SystemClipboard,
    renderer: Option<Renderer>,
    runtime: tokio::runtime::Runtime,
}

impl Demo {
    fn new(open: bool) -> Result<Self, Box<dyn Error>> {
        let mut world = World::new();
        let entity = world.spawn();
        world.insert(entity, Transform::default())?;
        world.insert(entity, Speed(0.35))?;
        let mut inspector = FieldInspector::default();
        inspector.register_f32::<Transform>("x", |transform| transform.position.x, None)?;
        inspector.register_f32::<Speed>(
            "speed",
            |speed| speed.0,
            Some(|speed, value| speed.0 = value),
        )?;
        Ok(Self {
            world,
            entity,
            ticks: 0,
            console: DebugConsole::new(ConsoleMode::Local, inspector),
            open,
            line: UiTextEditState::default(),
            clipboard: SystemClipboard::default(),
            renderer: None,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
        })
    }

    fn tick(&mut self, step: Duration) {
        let speed = self.world.get::<Speed>(self.entity).unwrap().0;
        let x = &mut self
            .world
            .get_mut::<Transform>(self.entity)
            .unwrap()
            .position
            .x;
        let next = f64::from(*x) + step.as_secs_f64() * f64::from(speed);
        *x = ((next + 0.8).rem_euclid(1.6) - 0.8) as f32;
        self.ticks += 1;
    }

    fn x(&self) -> f32 {
        self.world.get::<Transform>(self.entity).unwrap().position.x
    }
}

fn label(text: &str, y: f32, color: [f32; 4]) -> TextRun<'_> {
    TextRun {
        text,
        position: Vec2::new(22.0, y),
        scale: 1.5,
        color,
    }
}

fn console_frame<'a>(status: &'a str, prompt: &'a str, console: &'a DebugConsole) -> UiFrame<'a> {
    let mut items = vec![
        UiItem::Panel(UiPanel {
            rect: UiRect {
                position: Vec2::new(12.0, 12.0),
                size: Vec2::new(690.0, 192.0),
            },
            color: [0.07, 0.12, 0.18, 1.0],
        }),
        UiItem::Text(label(status, 24.0, [0.75, 0.95, 1.0, 1.0])),
    ];
    items.extend(
        console
            .history()
            .enumerate()
            .map(|(index, line)| UiItem::Text(label(line, 48.0 + index as f32 * 20.0, [1.0; 4]))),
    );
    items.push(UiItem::Text(label(prompt, 174.0, [0.75, 0.95, 1.0, 1.0])));
    UiFrame { items }
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        ctx.set_simulation_paused(true);
        ctx.set_ime_allowed(self.open);
        match self.runtime.block_on(Renderer::new(ctx.window())) {
            Ok(renderer) => {
                self.renderer = Some(renderer);
                self.console
                    .execute("help", ctx, &mut self.world, self.entity);
            }
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        self.tick(ctx.delta_time());
        if ctx.simulation_paused() {
            println!("Stepped: ticks={}, x={:.3}", self.ticks, self.x());
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        if ctx.input().action("quit").pressed {
            ctx.request_exit();
            return;
        }
        if ctx.input().action("console").pressed {
            self.open = !self.open;
            ctx.set_ime_allowed(self.open);
        }
        if self.open && self.line.update(ctx.input(), &mut self.clipboard).submitted {
            let line = std::mem::take(&mut self.line);
            if !line.text().trim().is_empty() {
                self.console.execute(
                    &line.text().to_ascii_lowercase(),
                    ctx,
                    &mut self.world,
                    self.entity,
                );
            }
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let x = self.x();
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let camera = OrthographicCamera {
            position: Vec2::ZERO,
            height: 2.0,
        };
        let corners = [
            Vec2::new(x - 0.08, -0.55),
            Vec2::new(x + 0.08, -0.55),
            Vec2::new(x + 0.08, -0.39),
            Vec2::new(x - 0.08, -0.39),
        ];
        let lines = std::array::from_fn::<_, 4, _>(|i| DebugLine2d {
            start: corners[i],
            end: corners[(i + 1) % corners.len()],
            color: [0.3, 0.85, 1.0],
        });
        let result = if self.open {
            let state = if ctx.simulation_paused() {
                "PAUSED"
            } else {
                "RUNNING"
            };
            let status = format!(
                "{state}  TICKS {}  X {x:.3}  F2: CONSOLE  ESC: EXIT",
                self.ticks
            );
            let prompt = format!(
                "CMD: {}",
                self.line.text().chars().take(65).collect::<String>()
            );
            renderer.render_sprites_with_ui(
                CLEAR,
                &self.world,
                &camera,
                &lines,
                &console_frame(&status, &prompt, &self.console),
                Default::default(),
            )
        } else {
            renderer.render_sprites_with_debug(
                CLEAR,
                &self.world,
                &camera,
                &lines,
                &[label("F2: CONSOLE  ESC: EXIT", 24.0, [1.0; 4])],
            )
        };
        if let Err(error) = result {
            ctx.request_exit_with_error(error.into());
        }
    }
}

fn measure() -> Result<(), Box<dyn Error>> {
    const TICKS: u64 = 100_000;
    for open in [false, true] {
        let mut demo = Demo::new(open)?;
        let start = Instant::now();
        for _ in 0..TICKS {
            demo.tick(STEP);
            if demo.open {
                let status = format!("RUNNING  TICKS {}  X {:.3}", demo.ticks, demo.x());
                let prompt = format!("CMD: {}", demo.line.text());
                black_box(console_frame(&status, &prompt, &demo.console));
            }
            black_box(demo.x());
        }
        println!(
            "console={}, ticks={TICKS}, {:.1} ns/tick",
            if open { "open" } else { "hidden" },
            start.elapsed().as_secs_f64() * 1e9 / TICKS as f64
        );
    }
    Ok(())
}

fn install_report_hook(dir: PathBuf) {
    std::panic::set_hook(Box::new(move |info| match write_panic_report(&dir, info) {
        Ok(path) => eprintln!("Local panic report: {}", path.display()),
        Err(error) => eprintln!("Cannot write local panic report: {error}"),
    }));
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--measure" => return measure(),
        [flag, dir] if flag == "--panic-report" => {
            install_report_hook(PathBuf::from(dir));
            panic!("test payload containing a private token");
        }
        [] => {}
        _ => return Err("usage: diagnostics [--measure | --panic-report DIRECTORY]".into()),
    }
    install_report_hook(PathBuf::from("build/diagnostics"));
    Engine::new()
        .with_title("Developer diagnostics")
        .with_size(740, 410)
        .with_fixed_timestep(STEP)
        .with_action_binding("console", InputButton::Key(KeyCode::F2))
        .with_action_binding("quit", InputButton::Key(KeyCode::Escape))
        .run(Demo::new(true)?)?;
    Ok(())
}
