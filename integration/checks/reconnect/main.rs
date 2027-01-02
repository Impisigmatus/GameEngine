use std::{io, time::Duration};

use game_engine::{Reconnect, SessionWorker, TcpConnection};
use tokio::{net::TcpListener, time::timeout};

#[tokio::test(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    timeout(Duration::from_secs(3), resume()).await?
}

async fn resume() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let profile = Reconnect::new(listener.local_addr()?);
    // This demonstration has one fixed player on a private loopback listener.
    let server = async {
        for _ in 0..2 {
            let (stream, _) = listener.accept().await?;
            let mut connection = TcpConnection::from_stream(stream);
            assert_eq!(connection.recv().await?, Some(b"join".to_vec()));
            connection.send(b"player-1".to_vec()).await?;
        }
        Ok::<_, io::Error>(())
    };
    let client = async {
        for _ in 0..2 {
            let (mut worker, thread) = profile.connect(|&address| {
                SessionWorker::spawn("example-client", move |_| async move {
                    let mut connection = TcpConnection::connect(address).await?;
                    connection.send(b"join".to_vec()).await?;
                    assert_eq!(connection.recv().await?, Some(b"player-1".to_vec()));
                    assert_eq!(connection.recv().await?, None);
                    Ok(())
                })
            })?;
            let result = worker.result().await;
            thread
                .join()
                .map_err(|_| io::Error::other("client worker panicked"))?;
            result.map_err(io::Error::other)??;
        }
        Ok(())
    };
    tokio::try_join!(server, client)?;
    println!("Reconnected as player-1 after EOF");
    Ok(())
}
