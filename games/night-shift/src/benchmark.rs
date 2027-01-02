use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

use game_engine::Vec2;

use crate::mission::{Gait, Mission, Phase};

pub const VIEW_HEIGHT: f32 = 17.0;
const REPLAY_LENGTH: u32 = 440;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Work,
    Throughput,
    Present,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum WindowMode {
    #[default]
    Standard,
    DesktopSize,
    Borderless,
}

impl WindowMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::DesktopSize => "desktop-size",
            Self::Borderless => "borderless",
        }
    }
}

pub struct Benchmark {
    frames: u32,
    started: Option<Instant>,
    work: Vec<Duration>,
    pub mode: Mode,
    pub requested_frame_latency: Option<NonZeroU32>,
    pub window_mode: WindowMode,
    pub expected_size: game_engine::PhysicalSize<u32>,
    fps: f64,
    route: std::collections::VecDeque<Vec2>,
}

impl Benchmark {
    const WARMUP: u32 = 240;
    const SAMPLES: u32 = 1500;

    pub fn new(mode: Mode) -> Self {
        Self {
            frames: 0,
            started: None,
            work: Vec::with_capacity(Self::SAMPLES as usize),
            mode,
            requested_frame_latency: None,
            window_mode: WindowMode::default(),
            expected_size: game_engine::PhysicalSize::new(1920, 1080),
            fps: 0.0,
            route: Default::default(),
        }
    }

    pub fn step(&mut self, mission: &mut Mission, delta: Duration) -> Result<(), &'static str> {
        let offset = self.frames % REPLAY_LENGTH;
        if offset == 0 {
            *mission = Mission::new(true);
            mission.nut = None;
        }
        let target = match offset {
            0 => Some(Vec2::new(23.5, 7.5)),
            90 => Some(Vec2::new(23.5, 4.5)),
            175 => Some(Vec2::new(14.5, 4.5)),
            340 => Some(Vec2::new(14.5, 9.5)),
            _ => None,
        };
        if let Some(target) = target {
            self.route = mission
                .level
                .click_route(mission.player, target)
                .filter(|route| !route.is_empty())
                .ok_or("Night Shift benchmark route is blocked")?
                .into();
        }
        mission.step_route(&mut self.route, Gait::Walk, offset == 385, delta);
        if mission.phase != Phase::Returning {
            return Err("Night Shift benchmark ended before the replay completed");
        }
        Ok(())
    }

    pub fn presented(
        &mut self,
        work: Option<Duration>,
        output: impl FnOnce() -> (Option<u32>, game_engine::PhysicalSize<u32>),
    ) -> bool {
        self.frames += 1;
        if self.frames == Self::WARMUP {
            self.started = Some(Instant::now());
        } else if self.frames > Self::WARMUP
            && let Some(work) = work
        {
            self.work.push(work);
        }
        let end = Self::WARMUP + Self::SAMPLES;
        if self.frames == end {
            self.fps = f64::from(Self::SAMPLES) / self.started.unwrap().elapsed().as_secs_f64();
        }
        let tail = if self.mode == Mode::Present { 12 } else { 0 };
        if self.frames != end + tail {
            return false;
        }
        let fps = self.fps;
        self.work.sort_unstable();
        let percentile = |p: usize| {
            let index = (self.work.len() * p).div_ceil(100).saturating_sub(1);
            self.work
                .get(index)
                .map(|time| format!("{:.3}", time.as_secs_f64() * 1000.0))
                .unwrap_or_else(|| "null".to_owned())
        };
        let mode = match self.mode {
            Mode::Work => "work",
            Mode::Throughput => "throughput",
            Mode::Present => "present",
        };
        let (refresh, size) = output();
        let refresh = refresh.map_or_else(|| "null".to_owned(), |value| value.to_string());
        let frame_latency = self
            .requested_frame_latency
            .map_or_else(|| "null".to_owned(), |value| value.to_string());
        println!(
            "{{\"mode\":\"{mode}\",\"pid\":{},\"warmup\":{},\"frames\":{},\"tail\":{tail},\"refresh_millihertz\":{refresh},\"requested_frame_latency\":{frame_latency},\"window_mode\":\"{}\",\"client_width\":{},\"client_height\":{},\"fps\":{fps:.3},\"p95_ms\":{},\"p99_ms\":{}}}",
            std::process::id(),
            Self::WARMUP,
            Self::SAMPLES,
            self.window_mode.label(),
            size.width,
            size.height,
            percentile(95),
            percentile(99),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_crosses_the_grated_corridor_and_returns_upstairs() {
        let mut mission = Mission::new(true);
        let mut benchmark = Benchmark::new(Mode::Work);
        for frame in 0..REPLAY_LENGTH {
            benchmark.frames = frame;
            benchmark
                .step(&mut mission, Duration::from_nanos(16_666_666))
                .unwrap();
            if frame == 170 {
                assert!(
                    mission.player.y < 4.6,
                    "east gate failed: {:?}",
                    mission.player
                );
            }
            if frame == 419 {
                assert!(
                    mission.player.x < 15.0,
                    "corridor failed at tick {}: {:?}, guard {:?}, caught {}",
                    mission.tick,
                    mission.player,
                    mission.guard.position,
                    mission.phase == Phase::Caught
                );
            }
        }
        assert!(
            mission.player.y > 7.0,
            "central gate failed: {:?}, guard {:?}, tick {}",
            mission.player,
            mission.guard.position,
            mission.tick
        );
    }
}
