use std::{io, time::Duration};

use game_engine::TcpConnection;
use tokio::{net::TcpListener, time::timeout};

#[tokio::test(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    timeout(Duration::from_secs(3), exchange()).await?
}

async fn exchange() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;

    let server = async {
        let (stream, _) = listener.accept().await?;
        let mut connection = TcpConnection::from_stream(stream);
        assert_eq!(connection.recv().await?, Some(b"ping".to_vec()));
        connection.send(b"pong".to_vec()).await
    };
    let client = async {
        let mut connection = TcpConnection::connect(address).await?;
        connection.send(b"ping".to_vec()).await?;
        assert_eq!(connection.recv().await?, Some(b"pong".to_vec()));
        Ok(())
    };
    tokio::try_join!(server, client)?;
    println!("Connected and received pong");
    Ok(())
}
