use std::{error::Error, hint::black_box, path::Path, time::Instant};

use game_engine::SceneFile;
use serde_json::{Value, json};

const WARMUP: usize = 10;
const SAMPLES: usize = 100;

fn print_stats(label: &str, samples: &mut [u128]) {
    samples.sort_unstable();
    let percentile = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1] as f64 / 1e6;
    println!(
        "{label}: p95={:.3} ms p99={:.3} ms",
        percentile(95),
        percentile(99)
    );
}

pub fn run() -> Result<(), Box<dyn Error>> {
    for count in [100, 10_000] {
        let nodes: Vec<_> = (0..count)
            .map(|index| {
                json!({
                    "id": format!("node-{index}"),
                    "parent": (index != 0).then_some("node-0"),
                    "data": {"active": true},
                })
            })
            .collect();
        let bytes = serde_json::to_vec(&json!({"version": 2, "key": "bench/map", "nodes": nodes}))?;
        let mut read_times = Vec::new();
        let mut build_times = Vec::new();
        for index in 0..(WARMUP + SAMPLES) {
            let start = Instant::now();
            let file = SceneFile::<Value>::from_json(
                Path::new("benchmark.json"),
                black_box(&bytes),
                "bench/map",
            )?;
            let read = start.elapsed();
            let start = Instant::now();
            let scene = file.document().instantiate(|_, _| {})?;
            let build = start.elapsed();
            black_box(&scene);
            if index >= WARMUP {
                read_times.push(read.as_nanos());
                build_times.push(build.as_nanos());
            }
        }
        println!(
            "{count} nodes, {} bytes, {WARMUP} warmups, {SAMPLES} samples",
            bytes.len()
        );
        print_stats("read/validate", &mut read_times);
        print_stats("instantiate", &mut build_times);
        run_nested(count)?;
    }
    Ok(())
}

fn run_nested(count: usize) -> Result<(), Box<dyn Error>> {
    use game_engine::{SceneError, SceneSource};

    let nodes: Vec<_> = (0..100)
        .map(|index| json!({"id":format!("node-{index}"),"parent":(index != 0).then_some("node-0"),"data":{"active":true}}))
        .collect();
    let prefab_bytes = serde_json::to_vec(&json!({"version":3,"key":"bench/chunk","nodes":nodes}))?;
    let instances: Vec<_> = (0..count / 100)
        .map(|index| json!({"id":format!("instance-{index}"),"prefab":"bench/chunk"}))
        .collect();
    let scene_bytes = serde_json::to_vec(
        &json!({"version":3,"key":"bench/map","nodes":[],"instances":instances}),
    )?;
    let mut times = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for index in 0..(WARMUP + SAMPLES) {
        let start = Instant::now();
        let scene = SceneSource::from_json(
            Path::new("bench-scene.json"),
            black_box(&scene_bytes),
            "bench/map",
        )?;
        let prefab = SceneSource::from_json(
            Path::new("bench-prefab.json"),
            black_box(&prefab_bytes),
            "bench/chunk",
        )?;
        let read = start.elapsed();
        let resolve_start = Instant::now();
        let scene = scene.resolve::<Value>(std::slice::from_ref(&prefab))?;
        let resolve = resolve_start.elapsed();
        let build_start = Instant::now();
        let instance = scene.try_instantiate::<SceneError>(|_, _| Ok(()))?;
        let build = build_start.elapsed();
        let total = start.elapsed();
        assert_eq!(black_box(&instance).0.entities().count(), count);
        if index >= WARMUP {
            for (samples, duration) in times.iter_mut().zip([read, resolve, build, total]) {
                samples.push(duration.as_nanos());
            }
        }
    }
    println!(
        "nested {count} nodes, {} bytes, {WARMUP} warmups, {SAMPLES} samples",
        scene_bytes.len() + prefab_bytes.len()
    );
    for (label, samples) in ["read/validate", "resolve", "instantiate", "total"]
        .into_iter()
        .zip(&mut times)
    {
        print_stats(label, samples);
    }
    Ok(())
}
