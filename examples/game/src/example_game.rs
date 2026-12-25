use std::{num::NonZeroU32, rc::Rc};

use game_engine::{Context, Game, InputButton, MouseButton, PhysicalSize};
use softbuffer::{SoftBufferError, Surface};
use winit::window::Window;

pub(crate) const CHANGE_COLOR: &str = "change_color";

type FrameSurface = Surface<Rc<Window>, Rc<Window>>;

#[derive(Default)]
pub(crate) struct ExampleGame {
    surface: Option<FrameSurface>,
    first_frame: bool,
    alternate_color: bool,
    last_focus: Option<bool>,
    last_size: Option<PhysicalSize<u32>>,
    first_fixed_step: bool,
}

impl Game for ExampleGame {
    fn start(&mut self, ctx: &mut Context) {
        let window = ctx.window();
        match softbuffer::Context::new(Rc::clone(&window))
            .and_then(|display| Surface::new(&display, window))
        {
            Ok(surface) => self.surface = Some(surface),
            Err(error) => {
                eprintln!("Could not initialize the example framebuffer: {error}");
                ctx.request_exit();
            }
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
        let color = if self.alternate_color {
            0x0052_2d55
        } else {
            0x0022_3044
        };
        if let Some(surface) = &mut self.surface
            && let Err(error) = present_frame(surface, &ctx.window(), color)
        {
            eprintln!("Could not present the example frame: {error}");
            ctx.request_exit();
            return;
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

fn present_frame(
    surface: &mut FrameSurface,
    window: &Window,
    color: u32,
) -> Result<(), SoftBufferError> {
    let size = window.inner_size();
    let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
    else {
        return Ok(());
    };

    surface.resize(width, height)?;
    let mut buffer = surface.buffer_mut()?;
    buffer.fill(color);
    window.pre_present_notify();
    buffer.present()
}
