use game_engine::{
    Context, FrameStatus, Game, InputButton, Mesh, MouseButton, OrthographicCamera, PhysicalSize,
    Quat, RenderError, Renderer, Transform, Vec2, Vertex,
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
    transform: Transform,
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

        let input = ctx.input();
        let delta = ctx.delta_time().as_secs_f32();
        let axis = |positive, negative| {
            i8::from(input.action(positive).held) - i8::from(input.action(negative).held)
        };
        let direction = Vec2::new(
            f32::from(axis(MOVE_RIGHT, MOVE_LEFT)),
            f32::from(axis(MOVE_UP, MOVE_DOWN)),
        );
        self.transform.position += direction.normalize_or_zero().extend(0.0) * delta;
        let rotation = f32::from(axis(ROTATE_LEFT, ROTATE_RIGHT));
        if rotation != 0.0 {
            self.transform.rotation = (Quat::from_rotation_z(rotation * delta * 2.0)
                * self.transform.rotation)
                .normalize();
        }
        let scale = f32::from(axis(SCALE_UP, SCALE_DOWN));
        if scale != 0.0 {
            let size = (self.transform.scale.x * (scale * delta).exp()).clamp(0.25, 4.0);
            self.transform.scale.x = size;
            self.transform.scale.y = size;
        }
    }

    fn update(&mut self, ctx: &mut Context) {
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
        let Some((renderer, mesh)) = &mut self.graphics else {
            return;
        };
        let color = if self.alternate_color {
            [0.085, 0.026, 0.091, 1.0]
        } else {
            [0.016, 0.030, 0.058, 1.0]
        };
        let Some(view_projection) = CAMERA.view_projection(ctx.window().inner_size()) else {
            return;
        };
        let model_view_projection = view_projection * self.transform.matrix();
        match renderer.render_transformed(color, Some(mesh), model_view_projection) {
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
