#[path = "../../integration/support/parallax_effects.rs"]
mod effects;
#[path = "../../integration/support/embedded_assets.rs"]
mod embedded_assets;
mod scene;

use std::{
    error::Error,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use game_engine::{
    AssetId, AssetStore, Context, Engine, FrameStatus, Game, PhysicalSize, PresentMode, Renderer,
    RendererOptions,
};
use scene::{Counts, Kind, Scene};
use serde::Serialize;

const DISPLAY_TAIL: usize = 16;

struct Settings {
    kind: Kind,
    work: bool,
    warmup: usize,
    samples: usize,
    size: PhysicalSize<u32>,
}

#[derive(Serialize)]
struct Sample {
    app_interval_ns: u64,
    scene_cpu_ns: u64,
    renderer_cpu_ns: Option<u64>,
    surface_ns: Option<u64>,
    gpu_wait_ns: Option<u64>,
    full_frame_ns: Option<u64>,
}

#[derive(Serialize)]
struct Device {
    name: String,
    driver: String,
    driver_info: String,
    backend: String,
    device_type: String,
    refresh_millihertz: Option<u32>,
}

struct Benchmark {
    run_id: String,
    settings: Settings,
    renderer: Renderer,
    scene: Scene,
    effects: Option<effects::Effects>,
    expected: Counts,
    device: Device,
    monitor: Option<winit::monitor::MonitorHandle>,
    samples: Vec<Sample>,
    main_pass_ns: Vec<u64>,
    shadows_ns: Vec<u64>,
    warmup_left: usize,
    attempts: usize,
    skipped: usize,
    tail_presented: usize,
    previous: Option<Instant>,
}

fn ns(time: std::time::Duration) -> u64 {
    time.as_nanos().min(u128::from(u64::MAX)) as u64
}

impl Benchmark {
    fn render(&mut self, ctx: &mut Context) -> Result<(), Box<dyn Error>> {
        self.attempts += 1;
        if self.attempts > self.settings.warmup + self.settings.samples + DISPLAY_TAIL + 120 {
            return Err("benchmark did not acquire enough frames at the requested size".into());
        }
        let window = ctx.window();
        if window.inner_size() != self.settings.size {
            let _ = window.request_inner_size(self.settings.size);
            return Ok(());
        }
        let start = Instant::now();
        self.scene.update(self.attempts as u32);
        if let Some(effects) = &mut self.effects {
            let phase = self.attempts as f32 * 0.025;
            effects.mark(Some(game_engine::Vec2::new(0.5 + phase.sin() * 0.29, 0.6)));
            let camera = self.scene.camera();
            effects.prepare(
                &mut self.renderer,
                self.scene.world_mut(),
                &camera,
                self.settings.size,
                phase,
            )?;
        }
        let frame = self.scene.frame();
        let frame_camera = frame.camera;
        let scene_cpu_ns = ns(start.elapsed());
        let profile = if self.settings.work {
            let profile = if let Some(effects) = &mut self.effects {
                let profile = self.renderer.render_scene_2d_profiled_with_targets(
                    frame,
                    Default::default(),
                    effects.inputs(frame_camera),
                )?;
                if profile.is_some() {
                    effects.inputs_drawn();
                }
                profile
            } else {
                self.renderer
                    .render_scene_2d_profiled(frame, Default::default())?
            };
            let Some(profile) = profile else {
                self.skipped += 1;
                return Ok(());
            };
            Some(profile)
        } else {
            if let Some(effects) = &mut self.effects {
                for (target, input) in effects.inputs(frame_camera) {
                    self.renderer.render_scene_to_target_2d(target, input)?;
                }
                effects.inputs_drawn();
            }
            if self.renderer.render_scene_2d(frame, Default::default())? != FrameStatus::Presented {
                self.skipped += 1;
                return Ok(());
            }
            None
        };
        let interval = self
            .previous
            .replace(start)
            .map_or(0, |previous| ns(start - previous));
        let gpu = if self.settings.work {
            self.renderer.take_gpu_profiles()
        } else {
            Vec::new()
        };
        if self.warmup_left > 0 {
            self.warmup_left -= 1;
            return Ok(());
        }
        if self.samples.len() < self.settings.samples {
            self.samples.push(Sample {
                app_interval_ns: interval,
                scene_cpu_ns,
                renderer_cpu_ns: profile.map(|p| ns(p.cpu)),
                surface_ns: profile.map(|p| ns(p.surface)),
                gpu_wait_ns: profile.map(|p| ns(p.gpu_wait)),
                full_frame_ns: profile.map(|p| scene_cpu_ns + ns(p.cpu) + ns(p.gpu_wait)),
            });
            for sample in gpu {
                self.main_pass_ns.push(ns(sample.main_pass));
                self.shadows_ns.extend(sample.shadow_mask.map(ns));
            }
        } else {
            self.tail_presented += 1;
        }
        if self.samples.len() == self.settings.samples
            && (self.settings.work || self.tail_presented == DISPLAY_TAIL)
        {
            let monitor = window.current_monitor();
            let refresh = monitor
                .as_ref()
                .and_then(|monitor| monitor.refresh_rate_millihertz());
            if monitor != self.monitor || refresh != self.device.refresh_millihertz {
                return Err("monitor or refresh rate changed during the benchmark".into());
            }
            let actual = self.scene.counts();
            if actual != self.expected {
                return Err("benchmark workload changed after warmup".into());
            }
            let report = serde_json::json!({
                "schema": 1,
                "mode": if self.settings.work { "work" } else { "display" },
                "scene": self.settings.kind.name(),
                "engine_version": env!("CARGO_PKG_VERSION"),
                "run_id": self.run_id,
                "target_os": std::env::consts::OS,
                "release": !cfg!(debug_assertions),
                "pid": std::process::id(),
                "size": [self.settings.size.width, self.settings.size.height],
                "present_mode": self.renderer.active_present_mode().map(|mode| format!("{mode:?}")),
                "device": self.device,
                "counts": actual,
                "warmup": self.settings.warmup,
                "skipped": self.skipped,
                "capture_tail_frames": self.tail_presented,
                "samples": self.samples,
                "main_pass_ns": self.main_pass_ns,
                "shadow_mask_ns": self.shadows_ns,
            });
            println!("{}", serde_json::to_string(&report)?);
            ctx.request_exit();
        }
        Ok(())
    }
}

struct Application {
    settings: Option<Settings>,
    assets: AssetStore,
    texture: AssetId,
    benchmark: Option<Benchmark>,
    runtime: tokio::runtime::Runtime,
}

impl Application {
    fn open(&mut self, ctx: &Context) -> Result<Benchmark, Box<dyn Error>> {
        let settings = self.settings.take().ok_or("benchmark already opened")?;
        let window = ctx.window();
        window.set_decorations(false);
        let _ = window.request_inner_size(settings.size);
        let monitor = window.current_monitor();
        if let Some(monitor) = &monitor {
            let size = monitor.size();
            let origin = monitor.position();
            window.set_outer_position(game_engine::PhysicalPosition::new(
                origin.x + (size.width.saturating_sub(settings.size.width) / 2) as i32,
                origin.y + (size.height.saturating_sub(settings.size.height) / 2) as i32,
            ));
        }
        let mut renderer = self.runtime.block_on(Renderer::with_options(
            window.clone(),
            RendererOptions {
                gpu_profiling: settings.work,
            },
        ))?;
        let info = renderer.adapter_info();
        let device = Device {
            name: info.name,
            driver: info.driver,
            driver_info: info.driver_info,
            backend: format!("{:?}", info.backend),
            device_type: format!("{:?}", info.device_type),
            refresh_millihertz: monitor
                .as_ref()
                .and_then(|monitor| monitor.refresh_rate_millihertz()),
        };
        renderer.set_present_mode(if settings.work {
            PresentMode::Immediate
        } else {
            PresentMode::Fifo
        });
        renderer.load_sprite_texture(&self.assets, self.texture)?;
        let mut scene = Scene::new(settings.kind, self.texture)?;
        let effects = if settings.kind == Kind::MixedEffects {
            Some(effects::Effects::new(&mut renderer, scene.world_mut())?)
        } else {
            None
        };
        let capacity = settings.samples;
        Ok(Benchmark {
            run_id: format!(
                "{}-{}",
                std::process::id(),
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
            ),
            expected: scene.counts(),
            scene,
            effects,
            renderer,
            device,
            monitor,
            warmup_left: settings.warmup,
            settings,
            attempts: 0,
            skipped: 0,
            tail_presented: 0,
            previous: None,
            samples: Vec::with_capacity(capacity),
            main_pass_ns: Vec::with_capacity(capacity),
            shadows_ns: Vec::with_capacity(capacity),
        })
    }
}

impl Game for Application {
    fn start(&mut self, ctx: &mut Context) {
        match self.open(ctx) {
            Ok(benchmark) => self.benchmark = Some(benchmark),
            Err(error) => {
                ctx.request_exit_with_error(game_engine::RenderError::Gpu(error.to_string()).into())
            }
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        if let Some(benchmark) = &mut self.benchmark
            && let Err(error) = benchmark.render(ctx)
        {
            ctx.request_exit_with_error(game_engine::RenderError::Gpu(error.to_string()).into());
        }
    }
}

fn asset() -> Result<(embedded_assets::EmbeddedAssets, AssetStore, AssetId), Box<dyn Error>> {
    let dir = embedded_assets::EmbeddedAssets::new(&[(
        "diamond.png",
        include_bytes!("../../examples/moving-sprite/diamond.png"),
    )])?;
    let mut store = AssetStore::new(dir.path());
    let id = store.load("diamond.png")?;
    Ok((dir, store, id))
}

fn headless(texture: AssetId) -> Result<(), Box<dyn Error>> {
    let mut scenes = serde_json::Map::new();
    for kind in Kind::ALL {
        let mut scene = Scene::new(kind, texture)?;
        let counts = scene.counts();
        for frame in 0..120 {
            scene.update(frame);
        }
        assert_eq!(scene.counts(), counts);
        scenes.insert(kind.name().into(), serde_json::to_value(counts)?);
    }
    println!(
        "{}",
        serde_json::json!({"schema": 1, "mode": "headless", "scenes": scenes})
    );
    Ok(())
}

fn interpolation(texture: AssetId) -> Result<(), Box<dyn Error>> {
    let mut scene = Scene::new(Kind::Sprites, texture)?;
    let mut results = Vec::new();
    for pair in 0..3 {
        for interpolate in [pair % 2 == 1, pair % 2 == 0] {
            for frame in 0..120 {
                scene.write_transforms(frame, interpolate);
            }
            let start = Instant::now();
            for frame in 0..1000 {
                scene.write_transforms(frame, interpolate);
                std::hint::black_box(&scene);
            }
            results.push(serde_json::json!({
                "interpolation": interpolate, "frames": 1000, "total_ns": ns(start.elapsed()),
            }));
        }
    }
    println!(
        "{}",
        serde_json::json!({"schema": 1, "mode": "interpolation", "runs": results})
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let (_directory, assets, texture) = asset()?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--headless"] {
        return headless(texture);
    }
    if args == ["--interpolation"] {
        return interpolation(texture);
    }
    let [scene, mode, warmup, samples, width, height, delay_ms] = args.as_slice() else {
        return Err("usage: frame-benchmark --headless | --interpolation | SCENE work|display WARMUP SAMPLES WIDTH HEIGHT DELAY_MS".into());
    };
    let kind = Kind::ALL
        .into_iter()
        .chain([Kind::MixedEffects])
        .find(|kind| kind.name() == scene)
        .ok_or("unknown scene")?;
    let work = match mode.as_str() {
        "work" => true,
        "display" => false,
        _ => return Err("expected work or display".into()),
    };
    let warmup = warmup.parse()?;
    let samples = samples.parse()?;
    let width = width.parse()?;
    let height = height.parse()?;
    let delay_ms: u64 = delay_ms.parse()?;
    if !(1..=10_000).contains(&warmup)
        || !(1..=30_000).contains(&samples)
        || width == 0
        || height == 0
        || delay_ms > 60_000
    {
        return Err("invalid size, warmup, sample count or delay".into());
    }
    let settings = Settings {
        kind,
        work,
        warmup,
        samples,
        size: PhysicalSize::new(width, height),
    };
    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
    Engine::new()
        .with_title("GameEngine frame benchmark")
        .with_size(width, height)
        .with_fps_limit(None)
        .run(Application {
            settings: Some(settings),
            texture,
            assets,
            benchmark: None,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
        })?;
    Ok(())
}
