use std::{
    error::Error,
    fs::{self, File},
    hint::black_box,
    io::{BufWriter, Write},
    path::Path,
    time::{Duration, Instant},
};

use game_engine::{
    NavigationGrid, RouteOptions, RouteSearch, RouteStatus, TiledCache, TiledDiff,
    TiledImportOptions, TiledMap, TiledWindow,
};

const ATLAS: &[u8] = include_bytes!("../../game/resources/maps/terrain.tsj");
const KEY: &str = "example/chunks";

#[test]
fn check_chunks() -> Result<(), Box<dyn Error>> {
    run(false)
}

#[test]
#[ignore = "release benchmark"]
fn benchmark_chunks() -> Result<(), Box<dyn Error>> {
    run(true)
}

fn run(bench: bool) -> Result<(), Box<dyn Error>> {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    fs::create_dir_all(&target)?;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let folder = target.join(format!("chunks-example-{}-{timestamp}", std::process::id()));
    fs::create_dir(&folder)?;
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let scratch = Scratch(folder);
    let path = scratch.0.join("map.tmj");
    let cache_path = scratch.0.join("map.getile");
    let size = if bench { 2048 } else { 130 };
    let revision = &format!("fixture-v1-{size}");
    fixture(&path, size)?;

    let started = Instant::now();
    let source = fs::read(&path)?;
    let read = started.elapsed();
    let options = TiledImportOptions::default();
    if bench {
        let started = Instant::now();
        drop(black_box(TiledMap::from_json(
            &path, &source, ATLAS, options,
        )?));
        println!(
            "TMJ: {} bytes, read {:.3} ms, full import {:.3} ms",
            source.len(),
            ms(read),
            ms(started.elapsed())
        );
        print_peak("Peak RSS after full import");
    }
    let started = Instant::now();
    TiledCache::export(&path, KEY, revision, &source, ATLAS, options, &cache_path)?;
    println!(
        "Cache: {} bytes, export {:.3} ms",
        fs::metadata(&cache_path)?.len(),
        ms(started.elapsed())
    );
    drop(source);
    let mut cache = TiledCache::open(&cache_path, KEY, revision)?;
    let mut diff = TiledDiff::new(&cache);
    diff.set_cell(&mut cache, 2, 32, 32, 1)?;
    let diff_path = scratch.0.join("map.diff.json");
    fs::write(&diff_path, diff.to_json()?)?;
    let saved = fs::read(&diff_path)?;
    let diff = TiledDiff::from_json(&saved, &mut cache)?;
    let window = TiledWindow::new(&mut cache, (1, 1), Some(&diff))?;
    assert!(
        !window
            .navigation
            .is_walkable(window.navigation.cell(32, 32).unwrap())
    );
    println!(
        "First window: {} chunks, {} colliders, {} bytes of saved edits",
        window.timing.chunks_read,
        window.colliders.len(),
        saved.len()
    );
    if !bench {
        let mut original = TiledWindow::new(&mut cache, (1, 1), None)?;
        let mut old_search = route(&original.navigation, 1);
        let mut before = route(&original.navigation, 1);
        let before = finish_route(&original.navigation, 1, &mut before);
        original.update(&mut cache, (1, 1), Some(&diff))?;
        let mut replaced = route(&original.navigation, 2);
        let after = finish_route(&original.navigation, 2, &mut replaced);
        assert_ne!(before, after);
        assert_eq!(
            old_search.advance(&original.navigation, 2, &mut 64),
            RouteStatus::Stale
        );

        let mut window = window;
        let mut displaced = route(&window.navigation, 2);
        window.update(&mut cache, (2, 1), Some(&diff))?;
        assert_eq!(
            displaced.advance(&window.navigation, 3, &mut 64),
            RouteStatus::Stale
        );
        println!(
            "Moved one column: {} new chunks; the old route was invalidated",
            window.timing.chunks_read
        );
        return Ok(());
    }

    let starts = (0..30)
        .map(|_| {
            let started = Instant::now();
            let mut reopened = TiledCache::open(&cache_path, KEY, revision)?;
            let diff = TiledDiff::from_json(&saved, &mut reopened)?;
            let ready = TiledWindow::new(&mut reopened, (1, 1), Some(&diff))?;
            let elapsed = started.elapsed();
            black_box(&ready);
            Ok(elapsed)
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    let mut update = Vec::new();
    let mut read = Vec::new();
    let mut prepare = Vec::new();
    let mut window = window;
    for trial in 0..1100 {
        let center = if trial % 2 == 0 { (2, 1) } else { (1, 1) };
        let started = Instant::now();
        window.update(&mut cache, center, Some(&diff))?;
        let elapsed = started.elapsed();
        assert_eq!(window.timing.chunks_read, 3);
        if trial >= 100 {
            update.push(elapsed);
            read.push(window.timing.read);
            prepare.push(window.timing.preparation);
        }
    }
    report("Cache open through first usable window", starts);
    report("Update window with three incoming chunks", update);
    report("Read and decode incoming chunks", read);
    report(
        "Prepare colliders, navigation, shadows and tilemap",
        prepare,
    );
    let mut route_ticks = Vec::new();
    for trial in 0..1100 {
        let grid = &window.navigation;
        let mut task = route(grid, 1);
        loop {
            let started = Instant::now();
            let status = task.advance(grid, 1, &mut 64);
            let elapsed = started.elapsed();
            if trial >= 100 {
                route_ticks.push(elapsed);
            }
            match black_box(status) {
                RouteStatus::InProgress => {}
                RouteStatus::Found(_) => break,
                status => panic!("unexpected route result: {status:?}"),
            }
        }
    }
    report(
        "Route search and smoothing, 96×96 window, 64 work units",
        route_ticks,
    );
    print_peak("Peak RSS after benchmark");
    Ok(())
}

fn route(grid: &NavigationGrid, revision: u64) -> RouteSearch {
    RouteSearch::new(
        grid,
        grid.cell(31, 32).unwrap(),
        grid.cell(47, 32).unwrap(),
        RouteOptions {
            revision,
            half_extent: 0.34,
            blocked: None,
        },
    )
}

fn finish_route(grid: &NavigationGrid, revision: u64, search: &mut RouteSearch) -> Vec<usize> {
    loop {
        match search.advance(grid, revision, &mut 64) {
            RouteStatus::InProgress => {}
            RouteStatus::Found(path) => return path,
            status => panic!("unexpected route result: {status:?}"),
        }
    }
}

fn fixture(path: &Path, size: u32) -> std::io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    write!(
        out,
        r#"{{"orientation":"orthogonal","width":{size},"height":{size},"tilewidth":16,"tileheight":16,"tilesets":[{{"firstgid":1,"source":"terrain.tsj"}}],"layers":["#
    )?;
    for layer in 1..=2 {
        if layer == 2 {
            out.write_all(b",")?;
        }
        write!(
            out,
            r#"{{"id":{layer},"name":"Layer {layer}","type":"tilelayer","width":{size},"height":{size}"#
        )?;
        if layer == 2 {
            out.write_all(br#","properties":[{"name":"solid","type":"bool","value":true},{"name":"casts_shadow","type":"bool","value":true}]"#)?;
        }
        out.write_all(b",\"data\":[")?;
        for y in 0..size {
            for x in 0..size {
                if x != 0 || y != 0 {
                    out.write_all(b",")?;
                }
                let gid = if layer == 1 && (x + y * 3) % 17 < 3 {
                    b'4'
                } else if layer == 2 && ((x % 64 < 5 && y % 64 != 32) || y % 64 >= 58) {
                    b'1'
                } else {
                    b'0'
                };
                out.write_all(&[gid])?;
            }
        }
        out.write_all(b"]}")?;
    }
    out.write_all(b"]}")?;
    out.flush()
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn report(label: &str, mut samples: Vec<Duration>) {
    samples.sort_unstable();
    let percentile = |p: usize| ms(samples[(samples.len() * p).div_ceil(100) - 1]);
    println!(
        "{label}: p95 {:.3} ms, p99 {:.3} ms (n={})",
        percentile(95),
        percentile(99),
        samples.len()
    );
}

fn print_peak(label: &str) {
    if let Ok(status) = fs::read_to_string("/proc/self/status")
        && let Some(peak) = status.lines().find(|line| line.starts_with("VmHWM:"))
    {
        println!("{label}: {}", peak.trim_start_matches("VmHWM:").trim());
    }
}
