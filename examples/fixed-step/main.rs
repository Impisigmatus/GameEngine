use std::time::Duration;

use game_engine::{Context, Engine, EngineError, Game};

struct Simulation {
    ticks: u32,
}

impl Game for Simulation {
    fn fixed_update(&mut self, ctx: &mut Context) {
        assert_eq!(ctx.fixed_timestep(), Duration::from_millis(50));
        self.ticks += 1;
        if self.ticks == 20 {
            println!("20 fixed updates, 1 second of simulation");
            ctx.request_exit();
        }
    }
}

fn main() -> Result<(), EngineError> {
    Engine::new()
        .with_title("Fixed step")
        .with_fixed_timestep(Duration::from_millis(50))
        .run(Simulation { ticks: 0 })
}
