use std::{collections::BTreeMap, io, time::Duration};

use game_engine::TcpConnection;
use tokio::{net::TcpListener, time::timeout};

#[tokio::test(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    timeout(Duration::from_secs(3), play_lobby()).await?
}

async fn play_lobby() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;

    let server = async {
        let mut members = BTreeMap::<Vec<u8>, u8>::new();
        let mut open_connections = Vec::new();
        // One frame contains the requested room. The response is its member count.
        for _ in 0..3 {
            let (stream, _) = listener.accept().await?;
            let mut connection = TcpConnection::from_stream(stream);
            let room = connection
                .recv()
                .await?
                .ok_or(io::ErrorKind::UnexpectedEof)?;
            let count = members.entry(room).or_default();
            *count += 1;
            connection.send(vec![*count]).await?;
            open_connections.push(connection);
        }
        Ok::<_, io::Error>(())
    };
    let client = async {
        let mut open_connections = Vec::new();
        for (room, count) in [
            (b"amber".as_slice(), 1),
            (b"violet".as_slice(), 1),
            (b"amber".as_slice(), 2),
        ] {
            let mut connection = TcpConnection::connect(address).await?;
            connection.send(room.to_vec()).await?;
            assert_eq!(connection.recv().await?, Some(vec![count]));
            open_connections.push(connection);
        }
        Ok(())
    };
    tokio::try_join!(server, client)?;
    println!("Amber has two members and Violet has one");
    Ok(())
}
