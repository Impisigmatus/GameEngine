use std::{path::Path, thread, time::Duration};

use game_engine::{SceneError, SceneReload, SceneReloadEvent, SceneReloadFile, SceneReloadTiming};
use serde::Deserialize;

#[derive(Deserialize)]
struct Lamp {
    color: String,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let resources =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("integration/checks/scenes-prefabs/resources");
    let file = |key: &str, name| SceneReloadFile {
        key: key.into(),
        path: resources.join(name),
    };
    let mut scene = SceneReload::<Lamp>::new(
        file("reload/scene", "reload-scene.json"),
        vec![file("reload/lamp", "reload-lamp.json")],
        Duration::from_millis(100),
    )?;
    loop {
        match scene.update(Duration::from_millis(2), |components, lamp| {
            components.insert(lamp.color.clone())?;
            Ok::<_, SceneError>(())
        }) {
            SceneReloadEvent::Applied(timing) => {
                let (world, instance) = scene.active().unwrap();
                let color = instance
                    .prefab_entity(&["lamp"], "bulb")
                    .and_then(|entity| world.get::<String>(entity));
                println!("Lamp color: {color:?} | {timing:?}");
            }
            SceneReloadEvent::Rejected(error) => {
                eprintln!("{error}");
                if let Some((world, instance)) = scene.active()
                    && let Some(color) = instance
                        .prefab_entity(&["lamp"], "bulb")
                        .and_then(|entity| world.get::<String>(entity))
                {
                    println!("Active lamp color: {color}");
                }
            }
            _ => {}
        }
        thread::sleep(Duration::from_millis(16));
    }
}

pub fn benchmark() -> Result<(), Box<dyn std::error::Error>> {
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let scratch = Scratch(
        std::env::temp_dir().join(format!("scene-reload-bench-{}-{stamp}", std::process::id())),
    );
    std::fs::create_dir(&scratch.0)?;
    for size in [100, 10_000] {
        let path = scratch.0.join(format!("{size}.json"));
        let nodes: Vec<_> = (0..size)
            .map(|id| serde_json::json!({"id": id.to_string(), "data": id}))
            .collect();
        let mut document = serde_json::json!({"version": 1, "nodes": nodes});
        std::fs::write(&path, serde_json::to_vec(&document)?)?;
        let mut reload = SceneReload::<usize>::new(
            SceneReloadFile {
                key: "bench".into(),
                path: path.clone(),
            },
            vec![],
            Duration::from_millis(5),
        )?;
        let mut samples = Vec::new();
        for revision in 0..=20 {
            if revision != 0 {
                document["nodes"][0]["data"] = revision.into();
                let temporary = path.with_extension("tmp");
                std::fs::write(&temporary, serde_json::to_vec(&document)?)?;
                std::fs::rename(temporary, &path)?;
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                match reload.update(Duration::from_millis(2), |components, data| {
                    components.insert(*data)?;
                    Ok::<_, SceneError>(())
                }) {
                    SceneReloadEvent::Applied(timing) => {
                        if revision != 0 {
                            samples.push(timing);
                        }
                        break;
                    }
                    SceneReloadEvent::Rejected(error) => return Err(error.into()),
                    _ if std::time::Instant::now() >= deadline => {
                        return Err("reload timed out".into());
                    }
                    _ => thread::sleep(Duration::from_millis(1)),
                }
            }
        }
        println!("{size} nodes, {} replacements, milliseconds", samples.len());
        type Metric = (&'static str, fn(&SceneReloadTiming) -> Duration);
        let metrics: [Metric; 4] = [
            ("read", |t| t.read),
            ("prepare", |t| t.prepare),
            ("max frame", |t| t.max_frame_work),
            ("publish", |t| t.publish),
        ];
        for (name, field) in metrics {
            let mut values: Vec<_> = samples.iter().map(field).collect();
            values.sort_unstable();
            let ms = |index: usize| values[index].as_secs_f64() * 1000.0;
            println!("  {name}: p95 {:.3}, p99 {:.3}", ms(18), ms(19));
        }
    }
    Ok(())
}
