use std::{fs, io, path::PathBuf, time::Duration};

use game_engine::TcpConnection;
use serde::{Deserialize, Serialize};
use tokio::{net::TcpListener, time::timeout};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Progress {
    version: u32,
    checkpoint: Checkpoint,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Checkpoint {
    scene: String,
    node: String,
}

impl Progress {
    fn restore(bytes: &[u8]) -> io::Result<Self> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        #[derive(Deserialize)]
        struct Legacy {
            checkpoint: u32,
        }
        fn invalid(message: &'static str) -> io::Error {
            io::Error::new(io::ErrorKind::InvalidData, message)
        }
        let checkpoint = match serde_json::from_slice::<Header>(bytes)?.version {
            1 => {
                let legacy = serde_json::from_slice::<Legacy>(bytes)?;
                let (scene, node) = match legacy.checkpoint {
                    3 => ("example/level", "checkpoint-west"),
                    _ => return Err(invalid("unknown legacy checkpoint")),
                };
                Checkpoint {
                    scene: scene.into(),
                    node: node.into(),
                }
            }
            2 => serde_json::from_slice::<Self>(bytes)?.checkpoint,
            _ => return Err(invalid("unsupported save version")),
        };
        if checkpoint.scene != "example/level" || checkpoint.node != "checkpoint-west" {
            return Err(invalid("unknown checkpoint reference"));
        }
        Ok(Self {
            version: 2,
            checkpoint,
        })
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let path =
        std::env::temp_dir().join(format!("game-engine-save-example-{}", std::process::id()));
    fs::create_dir(&path)?;
    let scratch = Scratch(path);
    let save_path = scratch.0.join("progress.json");
    fs::write(&save_path, br#"{"version":1,"checkpoint":3}"#)?;

    // Migration is explicit: load the old save and then write the new format.
    let migrated = Progress::restore(&fs::read(&save_path)?)?;
    assert_eq!(migrated.version, 2);
    fs::write(&save_path, serde_json::to_vec_pretty(&migrated)?)?;
    let restored = Progress::restore(&fs::read(save_path)?)?;
    assert_eq!(restored, migrated);
    timeout(Duration::from_secs(3), query_restored_server(restored)).await??;
    assert!(Progress::restore(br#"{"version":3,"checkpoint":3}"#).is_err());
    assert!(Progress::restore(br#"{"version":1,"checkpoint":99}"#).is_err());
    println!("Restored checkpoint and synchronized it with a new client");
    Ok(())
}

async fn query_restored_server(progress: Progress) -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = async {
        let (stream, _) = listener.accept().await?;
        let mut connection = TcpConnection::from_stream(stream);
        assert_eq!(connection.recv().await?, Some(b"checkpoint".to_vec()));
        connection.send(serde_json::to_vec(&progress)?).await
    };
    let client = async {
        let mut connection = TcpConnection::connect(address).await?;
        connection.send(b"checkpoint".to_vec()).await?;
        let bytes = connection
            .recv()
            .await?
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        assert_eq!(Progress::restore(&bytes)?, progress);
        Ok(())
    };
    tokio::try_join!(server, client)?;
    Ok(())
}

#[cfg(test)]
#[path = "../../support/decoder_cases.rs"]
mod decoder_cases;

#[cfg(test)]
#[test]
fn decoder_progress_cases() {
    let legacy = br#"{"version":1,"checkpoint":3}"#;
    let migrated =
        br#"{"version":2,"checkpoint":{"scene":"example/level","node":"checkpoint-west"}}"#;
    let invalid = br#"{"version":1,"checkpoint":99}"#;
    assert_eq!(
        Progress::restore(legacy).unwrap(),
        Progress::restore(migrated).unwrap()
    );
    assert!(Progress::restore(invalid).is_err());
    decoder_cases::exercise(&[legacy, migrated, invalid], 256 * 1024, |_, bytes| {
        if let Ok(progress) = Progress::restore(bytes) {
            assert_eq!(progress.version, 2);
            assert_eq!(
                Progress::restore(&serde_json::to_vec(&progress).unwrap()).unwrap(),
                progress
            );
        }
    });
}
