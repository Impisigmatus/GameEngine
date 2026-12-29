use std::{fs, io, path::PathBuf, time::Duration};

use game_engine::TcpConnection;
use serde::{Deserialize, Serialize};
use tokio::{net::TcpListener, time::timeout};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Progress {
    version: u32,
    checkpoint: u32,
}

impl Progress {
    fn restore(bytes: &[u8]) -> io::Result<Self> {
        let progress: Self = serde_json::from_slice(bytes)?;
        if progress.version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported save version",
            ));
        }
        Ok(progress)
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let path =
        std::env::temp_dir().join(format!("game-engine-save-example-{}", std::process::id()));
    fs::create_dir(&path)?;
    let scratch = Scratch(path);
    let progress = Progress {
        version: 1,
        checkpoint: 3,
    };
    let save_path = scratch.0.join("progress.json");
    fs::write(&save_path, serde_json::to_vec(&progress)?)?;

    // A new server instance can reconstruct its checkpoint from the saved bytes.
    let restored = Progress::restore(&fs::read(save_path)?)?;
    assert_eq!(restored, progress);
    timeout(Duration::from_secs(3), query_restored_server(restored)).await??;
    assert!(Progress::restore(br#"{"version":2,"checkpoint":3}"#).is_err());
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
        assert_eq!(Progress::restore(&bytes)?.checkpoint, 3);
        Ok(())
    };
    tokio::try_join!(server, client)?;
    Ok(())
}
