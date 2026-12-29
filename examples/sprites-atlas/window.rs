use game_engine::{Context, Engine, FrameStatus, Game, RenderError, Renderer};
use std::{cell::RefCell, error::Error, rc::Rc};

type BoxError = Box<dyn Error>;

pub fn run<State>(
    title: &str,
    init: impl FnMut(&mut Renderer) -> Result<State, BoxError>,
    draw: impl FnMut(&mut Renderer, &mut State, &Context) -> Result<FrameStatus, RenderError>,
) -> Result<(), BoxError> {
    let startup_error = Rc::new(RefCell::new(None));
    Engine::new()
        .with_title(title)
        .with_size(640, 480)
        .run(WindowDemo {
            renderer: None,
            state: None,
            startup_error: startup_error.clone(),
            init,
            draw,
        })?;
    match startup_error.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

struct WindowDemo<State, Init, Draw> {
    renderer: Option<Renderer>,
    state: Option<State>,
    startup_error: Rc<RefCell<Option<BoxError>>>,
    init: Init,
    draw: Draw,
}

impl<State, Init, Draw> Game for WindowDemo<State, Init, Draw>
where
    Init: FnMut(&mut Renderer) -> Result<State, BoxError>,
    Draw: FnMut(&mut Renderer, &mut State, &Context) -> Result<FrameStatus, RenderError>,
{
    fn start(&mut self, ctx: &mut Context) {
        let result = (|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let mut renderer = runtime.block_on(Renderer::new(ctx.window()))?;
            self.state = Some((self.init)(&mut renderer)?);
            self.renderer = Some(renderer);
            Ok::<_, BoxError>(())
        })();
        if let Err(error) = result {
            self.startup_error.replace(Some(error));
            ctx.request_exit();
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        if let (Some(renderer), Some(state)) = (&mut self.renderer, &mut self.state)
            && let Err(error) = (self.draw)(renderer, state, ctx)
        {
            ctx.request_exit_with_error(error.into());
        }
    }
}
