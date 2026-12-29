use game_engine::{Context, Engine, EngineError, Game};

#[derive(Default)]
struct ProfileDemo {
    frames: u32,
}

impl Game for ProfileDemo {
    fn update(&mut self, ctx: &mut Context) {
        self.frames += 1;
        if self.frames.is_multiple_of(60) {
            let frame = ctx.frame_profile();
            println!(
                "CPU frame: interval {:?}, fixed {:?}, update {:?}, render {:?}",
                frame.interval, frame.fixed, frame.update, frame.render
            );
        }
        if self.frames == 180 {
            ctx.request_exit();
        }
    }
}

fn main() -> Result<(), EngineError> {
    Engine::new()
        .with_title("CPU frame profiling")
        .run(ProfileDemo::default())
}
