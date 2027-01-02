#[cfg(feature = "desktop")]
mod gpu;
mod metrics;
mod scenario;
mod simulation;
mod snapshot;

use std::{error::Error, time::Instant};

use metrics::{distribution, ns};
use scenario::{CELLS, MODELS, Model, SIZE, scenario};
use serde_json::{Value, json};
use simulation::Simulation;
use snapshot::{FULL, apply, encode, projection};

type StepResult = Result<StepTimes, Box<dyn Error>>;

#[derive(Default)]
struct StepTimes {
    submit_ns: Option<u64>,
    wait_read_ns: Option<u64>,
    compute_ns: Option<u64>,
}

fn measure(
    warmup: u32,
    samples: u32,
    initial: &[u32],
    state_bytes: u64,
    mut step: impl FnMut(u32, &mut [u32]) -> StepResult,
) -> Result<Value, Box<dyn Error>> {
    let mut state = initial.to_vec();
    let mut previous = vec![0; CELLS];
    let mut restored = previous.clone();
    let mut full = Vec::new();
    encode(None, initial, 0, FULL, &mut full);
    apply(&full, 0, FULL, &restored, &mut previous)?;
    projection(initial, &mut restored);
    assert_eq!(previous, restored);
    let mut wire = Vec::new();
    let mut baseline_tick = 0;
    let (mut ticks, mut end_to_end, mut submit, mut wait, mut compute) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut encode_times, mut delta_bytes, mut changes) = (Vec::new(), Vec::new(), Vec::new());

    for tick in 1..=warmup + samples {
        let start = Instant::now();
        let times = step(tick, &mut state)?;
        let step_ns = ns(start.elapsed());
        let published = tick.is_multiple_of(3);
        let mut encode_ns = 0;
        if published {
            let start = Instant::now();
            encode(Some(&previous), &state, tick, baseline_tick, &mut wire);
            encode_ns = ns(start.elapsed());
        }
        let output_ns = ns(start.elapsed());
        if published {
            apply(&wire, tick, baseline_tick, &previous, &mut restored)?;
            let changed = previous
                .iter()
                .zip(&restored)
                .filter(|(old, new)| old != new)
                .count();
            projection(&state, &mut previous);
            assert_eq!(restored, previous);
            baseline_tick = tick;
            if tick > warmup {
                delta_bytes.push(wire.len() as u64);
                encode_times.push(encode_ns);
                changes.push(changed as u64);
                end_to_end.push(output_ns);
            }
        }
        if tick > warmup {
            ticks.push(step_ns);
            submit.extend(times.submit_ns);
            wait.extend(times.wait_read_ns);
            compute.extend(times.compute_ns);
        }
    }

    let total_delta_bytes: u64 = delta_bytes.iter().sum();
    let delta_bytes_per_second = (!delta_bytes.is_empty())
        .then(|| total_delta_bytes as f64 * 20.0 / delta_bytes.len() as f64);
    let compute_samples = compute.len();
    let compute_ns = if compute_samples == samples as usize {
        distribution(compute)
    } else {
        None
    };
    Ok(json!({
        "tick_ns": distribution(ticks),
        "publish_tick_ns": distribution(end_to_end),
        "submit_ns": distribution(submit),
        "wait_read_ns": distribution(wait),
        "compute_ns": compute_ns,
        "compute_samples": compute_samples,
        "delta_encode_ns": distribution(encode_times),
        "full_snapshot_bytes": full.len(),
        "delta_bytes": distribution(delta_bytes),
        "delta_bytes_per_second_at_20hz": delta_bytes_per_second,
        "changed_cells_per_snapshot": distribution(changes),
        "simulation_buffer_bytes": state_bytes,
        "host_snapshot_buffers_bytes": state.capacity() * size_of::<u32>()
            + previous.capacity() + restored.capacity() + full.capacity() + wire.capacity(),
        "occupied_cells": state.iter().filter(|&&value| (1..=5).contains(&simulation::material(value))).count(),
        "final_state_crc32": state.iter().fold(crc32fast::Hasher::new(), |mut hash, value| {
            hash.update(&value.to_le_bytes());
            hash
        }).finalize(),
    }))
}

fn cpu(
    model: Model,
    seed: u32,
    warmup: u32,
    samples: u32,
    initial: &[u32],
) -> Result<Value, Box<dyn Error>> {
    let mut simulation = Simulation::new(initial.to_vec());
    measure(
        warmup,
        samples,
        initial,
        simulation.memory_bytes() as u64,
        |tick, state| {
            simulation.step(model, seed, tick, true);
            state.copy_from_slice(&simulation.state);
            Ok(StepTimes::default())
        },
    )
}

#[cfg(feature = "desktop")]
fn verify_gpu(
    gpu: &gpu::Gpu,
    model: Model,
    seed: u32,
    initial: &[u32],
    flow: bool,
) -> Result<(), Box<dyn Error>> {
    let mut reference = Simulation::new(initial.to_vec());
    let mut run = gpu.run(initial);
    let mut observed = vec![0; CELLS];
    for tick in 1..=24 {
        reference.step(model, seed, tick, flow);
        run.step(model, seed, tick, flow, &mut observed)?;
        if let Some(index) = observed
            .iter()
            .zip(&reference.state)
            .position(|(a, b)| a != b)
        {
            return Err(format!("{model:?} GPU differs at tick {tick}, cell {index}").into());
        }
    }
    Ok(())
}

#[cfg(feature = "desktop")]
fn gpu_result(
    gpu: &gpu::Gpu,
    model: Model,
    seed: u32,
    warmup: u32,
    samples: u32,
    initial: &[u32],
) -> Result<Value, Box<dyn Error>> {
    verify_gpu(gpu, model, seed, initial, true)?;
    let mut run = gpu.run(initial);
    measure(
        warmup,
        samples,
        initial,
        run.memory_bytes(),
        |tick, state| {
            let sample = run.step(model, seed, tick, true, state)?;
            Ok(StepTimes {
                submit_ns: Some(sample.submit_ns),
                wait_read_ns: Some(sample.wait_read_ns),
                compute_ns: sample.compute_ns,
            })
        },
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let backend = args.next().unwrap_or_else(|| "cpu".into());
    let warmup: u32 = args.next().as_deref().unwrap_or("240").parse()?;
    let samples: u32 = args.next().as_deref().unwrap_or("1201").parse()?;
    let seed: u32 = args.next().as_deref().unwrap_or("19").parse()?;
    let rotation: usize = args.next().as_deref().unwrap_or("0").parse()?;
    if args.next().is_some()
        || !matches!(backend.as_str(), "cpu" | "gpu" | "both")
        || !(3..=100_000).contains(&samples)
        || warmup > 100_000
        || rotation > 2
    {
        return Err("usage: materials-benchmark [cpu|gpu|both] [warmup] [samples >= 3] [seed] [rotation 0..2]".into());
    }

    #[cfg(not(feature = "desktop"))]
    if backend != "cpu" {
        return Err("GPU measurements require the desktop feature".into());
    }

    #[cfg(feature = "desktop")]
    let gpu = if backend == "cpu" {
        None
    } else {
        Some(
            tokio::runtime::Builder::new_current_thread()
                .build()?
                .block_on(gpu::Gpu::new())?,
        )
    };
    #[cfg(feature = "desktop")]
    let adapter = gpu.as_ref().map(|gpu| json!({
        "name": gpu.info.name, "driver": gpu.info.driver, "driver_info": gpu.info.driver_info,
        "backend": format!("{:?}", gpu.info.backend), "type": format!("{:?}", gpu.info.device_type),
    }));
    #[cfg(not(feature = "desktop"))]
    let adapter = Value::Null;

    let initial = scenario(seed);
    let mut results = Vec::new();
    for offset in 0..3 {
        let model = MODELS[(offset + rotation) % MODELS.len()];
        let order = if rotation == 1 {
            ["gpu", "cpu"]
        } else {
            ["cpu", "gpu"]
        };
        let mut checksum = None;
        for implementation in order {
            if backend != "both" && backend != implementation {
                continue;
            }
            let metrics = match implementation {
                "cpu" => cpu(model, seed, warmup, samples, &initial)?,
                #[cfg(feature = "desktop")]
                "gpu" => gpu_result(
                    gpu.as_ref().unwrap(),
                    model,
                    seed,
                    warmup,
                    samples,
                    &initial,
                )?,
                _ => unreachable!(),
            };
            let observed = metrics["final_state_crc32"].as_u64().unwrap();
            if checksum
                .replace(observed)
                .is_some_and(|expected| expected != observed)
            {
                return Err(
                    format!("{model:?} CPU and GPU final states have different checksums").into(),
                );
            }
            results.push(json!({
                "implementation": implementation, "model": format!("{model:?}"), "metrics": metrics,
            }));
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1, "side": SIZE, "seed": seed, "warmup": warmup, "samples": samples,
            "simulation_hz": 60, "snapshots_hz": 20, "adapter": adapter, "results": results,
        }))?
    );
    Ok(())
}

#[cfg(all(test, feature = "desktop"))]
#[tokio::test]
#[ignore = "requires a headless compute adapter"]
async fn gpu_matches_cpu() {
    let gpu = gpu::Gpu::new().await.unwrap();
    for seed in [19, 89] {
        let initial = scenario(seed);
        for model in MODELS {
            for flow in [false, true] {
                verify_gpu(&gpu, model, seed, &initial, flow).unwrap();
            }
        }
    }
}
