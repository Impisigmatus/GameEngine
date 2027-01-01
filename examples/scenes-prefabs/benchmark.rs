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
    }
    Ok(())
}
