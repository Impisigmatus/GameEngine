use std::{error::Error, num::NonZeroU32, time::Duration};

use game_engine::{
    Context, Engine, Game, Mat4, Mesh, PresentMode, RenderError, Renderer, Vec3, Vertex,
};

struct Simulation {
    ticks: u32,
    previous: f32,
    current: f32,
    mode: PresentMode,
    graphics: Option<(Renderer, Mesh)>,
    runtime: tokio::runtime::Runtime,
    reported_mode: bool,
}

impl Simulation {
    fn open_renderer(&self, ctx: &Context) -> Result<(Renderer, Mesh), RenderError> {
        let mut renderer = self.runtime.block_on(Renderer::new(ctx.window()))?;
        renderer.set_present_mode(self.mode);
        let mesh = renderer.create_mesh(
            &[
                Vertex {
                    position: [-0.08, -0.07],
                    color: [0.2, 0.8, 1.0],
                },
                Vertex {
                    position: [0.08, -0.07],
                    color: [0.2, 0.8, 1.0],
                },
                Vertex {
                    position: [0.0, 0.09],
                    color: [0.2, 0.8, 1.0],
                },
            ],
            &[0, 1, 2],
        )?;
        Ok((renderer, mesh))
    }
}

impl Game for Simulation {
    fn start(&mut self, ctx: &mut Context) {
        // The window exists when start runs, so the renderer can use its surface.
        match self.open_renderer(ctx) {
            Ok(graphics) => self.graphics = Some(graphics),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        assert_eq!(ctx.fixed_timestep(), Duration::from_millis(50));
        self.previous = self.current;
        self.current += 0.08;
        self.ticks += 1;
        if self.ticks == 20 {
            println!("20 fixed updates, 1 second of simulation");
            ctx.request_exit();
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some((renderer, mesh)) = &mut self.graphics else {
            return;
        };
        if ctx.frame_time().is_zero() {
            self.previous = self.current;
        }
        let x = self.previous + (self.current - self.previous) * ctx.interpolation_alpha();
        let transform = Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
        match renderer.render_transformed([0.02, 0.04, 0.09, 1.0], Some(mesh), transform) {
            Ok(_) if !self.reported_mode && renderer.active_present_mode().is_some() => {
                println!(
                    "Requested {:?}, active {:?}",
                    renderer.present_mode(),
                    renderer.active_present_mode()
                );
                self.reported_mode = true;
            }
            Err(error) => ctx.request_exit_with_error(error.into()),
            Ok(_) => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mut limit = NonZeroU32::new(60);
    let mut mode = PresentMode::Fifo;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fps" => limit = NonZeroU32::new(args.next().ok_or("missing FPS value")?.parse()?),
            "--present" => {
                mode = match args.next().as_deref() {
                    Some("fifo") => PresentMode::Fifo,
                    Some("mailbox") => PresentMode::Mailbox,
                    Some("immediate") => PresentMode::Immediate,
                    _ => return Err("expected fifo, mailbox or immediate".into()),
                };
            }
            _ => return Err(format!("unknown option: {arg}").into()),
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Engine::new()
        .with_title("Fixed step")
        .with_fps_limit(limit)
        .with_fixed_timestep(Duration::from_millis(50))
        .run(Simulation {
            ticks: 0,
            previous: -0.8,
            current: -0.8,
            mode,
            graphics: None,
            runtime,
            reported_mode: false,
        })?;
    Ok(())
}
