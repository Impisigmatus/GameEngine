use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    panic::PanicHookInfo,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_REPORT: AtomicU64 = AtomicU64::new(0);

/// Write a local Rust panic report without the panic payload, arguments,
/// environment, command history or full source path.
pub fn write_panic_report(dir: &Path, info: &PanicHookInfo<'_>) -> io::Result<PathBuf> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = time.as_secs();
    let nanos = time.subsec_nanos();
    let pid = std::process::id();
    let sequence = NEXT_REPORT.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("panic-{seconds}-{nanos}-{pid}-{sequence}.json"));
    let source = info.location().map(|location| {
        serde_json::json!({
            "file": location.file().rsplit(['/', '\\']).next(),
            "line": location.line(),
        })
    });
    let report = serde_json::json!({
        "engine_version": env!("CARGO_PKG_VERSION"),
        "unix_seconds": seconds,
        "os": std::env::consts::OS,
        "source": source,
        "message": "[redacted]",
    });

    fs::create_dir_all(dir)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let result = serde_json::to_writer_pretty(&mut file, &report)
        .map_err(io::Error::from)
        .and_then(|()| file.write_all(b"\n"));
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{panic, process::Command, sync::atomic::AtomicBool};

    const PROBE_DIR: &str = "GAMEENGINE_DIAGNOSTICS_TEST_REPORT_DIR";
    const TOKEN: &str = "private-test-token-A97";

    #[test]
    fn report_child() {
        let Some(dir) = std::env::var_os(PROBE_DIR).map(PathBuf::from) else {
            return;
        };
        let expected = !dir.is_file();
        static WRITTEN: AtomicBool = AtomicBool::new(false);
        panic::set_hook(Box::new(move |info| {
            WRITTEN.store(write_panic_report(&dir, info).is_ok(), Ordering::Relaxed);
        }));
        assert!(panic::catch_unwind(|| panic!("{TOKEN}")).is_err());
        assert_eq!(WRITTEN.load(Ordering::Relaxed), expected);
    }

    #[test]
    fn report_redacts_payload_and_handles_unwritable_destination() {
        let dir = std::env::temp_dir().join(format!(
            "gameengine-report-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let executable = std::env::current_exe().unwrap();
        let run_child = |destination: &Path| {
            let output = Command::new(&executable)
                .args([
                    "--exact",
                    "runtime::diagnostics::report::tests::report_child",
                ])
                .env(PROBE_DIR, destination)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(!String::from_utf8_lossy(&output.stderr).contains(TOKEN));
        };
        run_child(&dir);
        let files: Vec<_> = fs::read_dir(&dir).unwrap().collect();
        assert_eq!(files.len(), 1);
        let report_path = files.into_iter().next().unwrap().unwrap().path();
        let text = fs::read_to_string(&report_path).unwrap();
        let report: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["message"], "[redacted]");
        assert_eq!(report["source"]["file"], "report.rs");
        assert!(!text.contains(TOKEN));
        run_child(&report_path);
        assert_eq!(fs::read_to_string(&report_path).unwrap(), text);
        fs::remove_dir_all(&dir).unwrap();
    }
}
