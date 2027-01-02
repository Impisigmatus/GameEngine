#[path = "../../examples/moving-sprite/window.rs"]
mod window;

use std::{
    error::Error,
    fs,
    hint::black_box,
    path::{Path, PathBuf},
    time::Instant,
};

use game_engine::{
    Aabb2, AmbientLight2d, AssetStore, DebugLine2d, Lighting2d, OrthographicCamera,
    ParticleSystem2d, PointLight2d, TiledImportOptions, TiledMap, TiledShape, TilemapDraw, UiFrame,
    UiResponse, Vec2, World,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct References {
    tilesets: [TilesetReference; 1],
}

#[derive(Deserialize)]
struct TilesetReference {
    source: PathBuf,
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut check = false;
    let mut bench = false;
    let mut path = None;
    for arg in &mut args {
        match arg.to_str() {
            Some("--check") => check = true,
            Some("--bench") => bench = true,
            Some(value) if value.starts_with("--") => {
                return Err(format!("unknown option {value}").into());
            }
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err("expected at most one TMJ path".into()),
        }
    }
    let path = path.unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../integration/game/resources/maps/level-one.tmj")
    });
    let read = |path: &Path| fs::read(path).map_err(|error| format!("{}: {error}", path.display()));
    let source = read(&path)?;
    let references: References =
        serde_json::from_slice(&source).map_err(|error| format!("{}: {error}", path.display()))?;
    let [reference] = references.tilesets;
    let atlas = read(&path.with_file_name(reference.source))?;
    let options = TiledImportOptions {
        origin_px: Vec2::new(512.0, 256.0),
        pixels_per_unit: 320.0,
    };
    let import = || TiledMap::from_json(&path, &source, &atlas, options);
    if bench {
        for _ in 0..10 {
            black_box(import()?);
        }
        let mut timings = Vec::new();
        for _ in 0..100 {
            let start = Instant::now();
            let map = black_box(import()?);
            timings.push(start.elapsed());
            drop(map);
        }
        timings.sort_unstable();
        println!(
            "{}: import p95 {:.3} ms, p99 {:.3} ms",
            path.display(),
            timings[94].as_secs_f64() * 1000.0,
            timings[98].as_secs_f64() * 1000.0
        );
        return Ok(());
    }
    let map = import()?;
    println!(
        "{}: {} layers, {} colliders, {} shadow casters",
        path.display(),
        map.layers.len(),
        map.colliders.len(),
        map.shadow_occluders.len()
    );
    if map.shadow_occluders.len() > 96 {
        eprintln!("Lighting uses at most 96 shadow casters in range per light");
    }
    let mut assets = AssetStore::new(".".into());
    let texture = assets.load(&map.image_path)?;
    let bytes = assets.get(texture).expect("loaded atlas");
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|error| format!("{}: {error}", map.image_path.display()))?;
    if (image.width(), image.height()) != map.image_size {
        return Err(format!(
            "{}: PNG dimensions {}×{} differ from TSJ dimensions {}×{}",
            map.image_path.display(),
            image.width(),
            image.height(),
            map.image_size.0,
            map.image_size.1,
        )
        .into());
    }
    drop(image);
    if check {
        return Ok(());
    }

    let lines = overlay(&map);
    let bounds = map.tilemap.bounds().expect("validated bounds");
    let center = bounds.min() * 0.5 + bounds.max() * 0.5;
    let size = bounds.max() - bounds.min();
    let world = World::new();
    let particles = ParticleSystem2d::default();
    window::run(
        "Tiled preview",
        |renderer| {
            renderer.load_sprite_texture(&assets, texture)?;
            Ok(())
        },
        |_, _| {},
        |renderer, (), ctx| {
            let viewport = ctx.window().inner_size();
            let aspect = viewport.width.max(1) as f32 / viewport.height.max(1) as f32;
            let camera = OrthographicCamera {
                position: center,
                height: size.y.max(size.x / aspect) * 1.08,
            };
            let light_position = center + Vec2::Y * size.y * 0.2;
            renderer.render_tilemap_with_lighting(
                [0.03, 0.04, 0.06, 1.0],
                (
                    &world,
                    Some(TilemapDraw {
                        map: &map.tilemap,
                        tileset: &map.tileset,
                        texture,
                    }),
                ),
                &camera,
                &lines,
                (&UiFrame::default(), UiResponse::default()),
                (
                    &particles,
                    Lighting2d {
                        ambient: AmbientLight2d([0.38, 0.38, 0.42]),
                        point: Some(PointLight2d {
                            position: light_position,
                            color: [1.0, 0.9, 0.76],
                            intensity: 1.3,
                            radius: size.max_element().clamp(0.001, 10_000.0),
                            height: (size.y * 0.25).clamp(0.001, 10_000.0),
                        }),
                        occluders: &map.shadow_occluders,
                    },
                ),
            )
        },
    )
}

fn outline(lines: &mut Vec<DebugLine2d>, bounds: Aabb2, color: [f32; 3]) {
    let min = bounds.min();
    let max = bounds.max();
    let corners = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)];
    for index in 0..4 {
        lines.push(DebugLine2d {
            start: corners[index],
            end: corners[(index + 1) % 4],
            color,
        });
    }
}

fn overlay(map: &TiledMap) -> Vec<DebugLine2d> {
    let mut lines = Vec::new();
    let marker = map.tilemap.tile_size().min_element() * 0.24;
    for object in map
        .layers
        .iter()
        .filter(|layer| layer.visible)
        .flat_map(|layer| &layer.objects)
        .filter(|object| object.visible)
    {
        match object.shape {
            TiledShape::Point(point) => {
                for axis in [Vec2::X, Vec2::Y] {
                    lines.push(DebugLine2d {
                        start: point - axis * marker,
                        end: point + axis * marker,
                        color: [0.43, 0.82, 1.0],
                    });
                }
            }
            TiledShape::Rectangle(bounds) => outline(&mut lines, bounds, [1.0, 0.74, 0.26]),
            TiledShape::Segment([start, end]) => lines.push(DebugLine2d {
                start,
                end,
                color: [0.43, 0.82, 1.0],
            }),
        }
    }
    for &bounds in &map.shadow_occluders {
        outline(&mut lines, bounds, [0.70, 0.42, 0.94]);
    }
    for &bounds in &map.colliders {
        outline(&mut lines, bounds, [0.30, 0.95, 0.60]);
    }
    lines
}
