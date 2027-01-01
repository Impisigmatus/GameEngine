use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant, SystemTime},
};

use game_engine::{
    SceneError, SceneReload, SceneReloadError, SceneReloadEvent, SceneReloadFile, Transform,
};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn next(reload: &mut SceneReload<i32>) -> SceneReloadEvent<SceneError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let event = reload.update(Duration::ZERO, |writer, value| {
            if *value < 0 {
                writer.insert(Transform::default())?;
            }
            writer.insert(*value)?;
            Ok(())
        });
        if matches!(
            event,
            SceneReloadEvent::Applied(_) | SceneReloadEvent::Rejected(_)
        ) {
            return event;
        }
        assert!(Instant::now() < deadline, "reload timed out");
        thread::sleep(Duration::from_millis(1));
    }
}

fn write_prefab(path: &std::path::Path, value: i32) {
    let temporary = path.with_extension("tmp");
    fs::write(
        &temporary,
        format!(r#"{{"version":1,"nodes":[{{"id":"child","data":{value}}}]}}"#),
    )
    .unwrap();
    fs::rename(temporary, path).unwrap();
}

#[test]
fn nested_changes_failures_and_recovery_keep_active_scene_atomic() {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch =
        Scratch(std::env::temp_dir().join(format!("scene-reload-{}-{stamp}", std::process::id())));
    fs::create_dir(&scratch.0).unwrap();
    let file = |key: &str| SceneReloadFile {
        key: key.into(),
        path: scratch.0.join(key),
    };
    fs::write(
        scratch.0.join("root"),
        r#"{"version":3,"key":"root","nodes":[],"instances":[{"id":"a","prefab":"middle"}]}"#,
    )
    .unwrap();
    fs::write(
        scratch.0.join("middle"),
        r#"{"version":3,"key":"middle","nodes":[],"instances":[{"id":"b","prefab":"leaf"}]}"#,
    )
    .unwrap();
    let leaf = scratch.0.join("leaf");
    write_prefab(&leaf, 1);
    let mut reload = SceneReload::new(
        file("root"),
        vec![file("middle"), file("leaf")],
        Duration::from_millis(5),
    )
    .unwrap();
    let value = |reload: &SceneReload<i32>| {
        let (world, scene) = reload.active().unwrap();
        *world
            .get::<i32>(scene.prefab_entity(&["a", "b"], "child").unwrap())
            .unwrap()
    };
    assert!(matches!(next(&mut reload), SceneReloadEvent::Applied(_)));
    assert_eq!(value(&reload), 1);
    fs::write(scratch.0.join("invalid"), "{").unwrap();
    fs::rename(scratch.0.join("invalid"), &leaf).unwrap();
    assert!(matches!(next(&mut reload), SceneReloadEvent::Rejected(_)));
    assert_eq!(value(&reload), 1);
    write_prefab(&leaf, -1);
    match next(&mut reload) {
        SceneReloadEvent::Rejected(SceneReloadError::Binding {
            path,
            instances,
            node,
            ..
        }) => {
            assert_eq!(path.as_ref(), leaf);
            assert_eq!(instances.as_ref(), ["a", "b"]);
            assert_eq!(node, "child");
        }
        event => panic!("expected binding error, got {event:?}"),
    }
    assert_eq!(value(&reload), 1);
    write_prefab(&leaf, 2);
    write_prefab(&leaf, 3);
    assert!(matches!(next(&mut reload), SceneReloadEvent::Applied(_)));
    if value(&reload) == 2 {
        assert!(matches!(next(&mut reload), SceneReloadEvent::Applied(_)));
    }
    assert_eq!(value(&reload), 3);
}
