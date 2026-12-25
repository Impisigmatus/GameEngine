use game_engine::{
    Context, FrameStatus, Game, InputButton, Mesh, MouseButton, PhysicalSize, RenderError,
    Renderer, Vertex,
};

pub(crate) const CHANGE_COLOR: &str = "change_color";

const TRIANGLE_VERTICES: [Vertex; 3] = [
    Vertex {
        position: [0.0, 0.6],
        color: [1.0, 0.05, 0.05],
    },
    Vertex {
        position: [-0.55, -0.5],
        color: [0.05, 1.0, 0.05],
    },
    Vertex {
        position: [0.55, -0.5],
        color: [0.05, 0.05, 1.0],
    },
];

#[derive(Default)]
pub(crate) struct ExampleGame {
    graphics: Option<(Renderer, Mesh)>,
    first_frame: bool,
    alternate_color: bool,
    last_focus: Option<bool>,
    last_size: Option<PhysicalSize<u32>>,
    first_fixed_step: bool,
}

impl Game for ExampleGame {
    fn start(&mut self, ctx: &mut Context) {
        let result = pollster::block_on(async {
            let renderer = Renderer::new(ctx.window()).await?;
            let mesh = renderer.create_mesh(&TRIANGLE_VERTICES, &[0, 1, 2])?;
            Ok::<_, RenderError>((renderer, mesh))
        });
        match result {
            Ok(graphics) => self.graphics = Some(graphics),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        if !self.first_fixed_step {
            self.first_fixed_step = true;
            println!("Fixed timestep: {:?}", ctx.delta_time());
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        let input = ctx.input();
        if input.action(CHANGE_COLOR).pressed {
            self.alternate_color = !self.alternate_color;
            println!("Color changed.");
        }

        if input.button(InputButton::Mouse(MouseButton::Left)).pressed
            && let Some(position) = input.cursor_position_logical()
        {
            println!(
                "Cursor: ({:.1}, {:.1}) logical pixels",
                position.x, position.y
            );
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
        let Some((renderer, mesh)) = &mut self.graphics else {
            return;
        };
        let color = if self.alternate_color {
            [0.085, 0.026, 0.091, 1.0]
        } else {
            [0.016, 0.030, 0.058, 1.0]
        };
        match renderer.render(color, Some(mesh)) {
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
        println!("Game closed.");
    }
}
