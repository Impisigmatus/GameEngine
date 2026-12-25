use std::{
    io,
    net::SocketAddr,
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use game_engine::TcpConnection;
use prost::Message;
use tokio::{sync::oneshot, time};

mod protocol {
    include!(concat!(env!("OUT_DIR"), "/game.network.v1.rs"));
}

use protocol::{Disconnect, EchoRequest, Hello, Packet, Ping, packet::Body};

const VERSION: u32 = 1;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
const PONG_TIMEOUT: Duration = Duration::from_secs(5);
const DISCONNECT_TIMEOUT: Duration = Duration::from_millis(250);
const ECHO: &[u8] = b"GameEngine network test";

pub(crate) enum NetworkEvent {
    Connected,
    EchoReceived,
    RoundTrip(Duration),
}

pub(crate) struct NetworkClient {
    pub(crate) events: Receiver<NetworkEvent>,
    pub(crate) result: oneshot::Receiver<io::Result<()>>,
    stop: Option<oneshot::Sender<()>>,
}

impl NetworkClient {
    pub(crate) fn start(address: SocketAddr) -> io::Result<(Self, JoinHandle<()>)> {
        let (events_tx, events) = mpsc::sync_channel(16);
        let (stop, stop_rx) = oneshot::channel();
        let (result_tx, result) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("example-network".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .and_then(|runtime| runtime.block_on(run(address, events_tx, stop_rx)));
                let _ = result_tx.send(result);
            })?;
        Ok((
            Self {
                events,
                result,
                stop: Some(stop),
            },
            worker,
        ))
    }
}

impl Drop for NetworkClient {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

async fn run(
    address: SocketAddr,
    events: SyncSender<NetworkEvent>,
    mut stop: oneshot::Receiver<()>,
) -> io::Result<()> {
    let mut connection = tokio::select! {
        biased;
        _ = &mut stop => return Ok(()),
        result = time::timeout(HANDSHAKE_TIMEOUT, TcpConnection::connect(address)) => result??,
    };
    tokio::select! {
        biased;
        _ = &mut stop => {
            let goodbye = send(&mut connection, Body::Disconnect(Disconnect {
                reason: "client closing".into(),
            }));
            let _ = time::timeout(DISCONNECT_TIMEOUT, goodbye).await;
            Ok(())
        }
        result = session(&mut connection, events, HEARTBEAT_INTERVAL, PONG_TIMEOUT) => result,
    }
}

async fn session(
    connection: &mut TcpConnection,
    events: SyncSender<NetworkEvent>,
    interval: Duration,
    pong_timeout: Duration,
) -> io::Result<()> {
    time::timeout(HANDSHAKE_TIMEOUT, async {
        send(
            connection,
            Body::Hello(Hello {
                protocol_version: VERSION,
            }),
        )
        .await?;
        match receive(connection).await? {
            Body::Welcome(welcome) if welcome.protocol_version == VERSION => Ok(()),
            _ => Err(invalid("expected Welcome with protocol version 1")),
        }
    })
    .await??;
    let _ = events.try_send(NetworkEvent::Connected);

    time::timeout(HANDSHAKE_TIMEOUT, async {
        send(
            connection,
            Body::EchoRequest(EchoRequest {
                payload: ECHO.into(),
            }),
        )
        .await?;
        match receive(connection).await? {
            Body::EchoResponse(response) if response.payload == ECHO => Ok(()),
            _ => Err(invalid("expected matching EchoResponse")),
        }
    })
    .await??;
    let _ = events.try_send(NetworkEvent::EchoReceived);

    let mut nonce = 0_u64;
    let mut next_ping = time::Instant::now();
    loop {
        tokio::select! {
            _ = time::sleep_until(next_ping) => {}
            result = receive(connection) => {
                result?;
                return Err(invalid("unexpected server message between heartbeats"));
            }
        }
        next_ping = time::Instant::now() + interval;
        nonce = nonce.wrapping_add(1);
        let sent = Instant::now();
        time::timeout(pong_timeout, async {
            send(connection, Body::Ping(Ping { nonce })).await?;
            match receive(connection).await? {
                Body::Pong(pong) if pong.nonce == nonce => Ok(()),
                _ => Err(invalid("expected Pong with matching nonce")),
            }
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "server heartbeat timed out"))??;
        let _ = events.try_send(NetworkEvent::RoundTrip(sent.elapsed()));
    }
}

async fn send(connection: &mut TcpConnection, body: Body) -> io::Result<()> {
    connection
        .send(Packet { body: Some(body) }.encode_to_vec())
        .await
}

async fn receive(connection: &mut TcpConnection) -> io::Result<Body> {
    let payload = connection
        .recv()
        .await?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "server closed connection"))?;
    let body = Packet::decode(payload.as_slice())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        .body
        .ok_or_else(|| invalid("missing message body"))?;
    if let Body::Disconnect(message) = body {
        Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            format!("server disconnected: {}", message.reason),
        ))
    } else {
        Ok(body)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    };

    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    async fn read_body(peer: &mut TcpStream) -> Body {
        let length = peer.read_u32().await.unwrap();
        let mut payload = vec![0; length as usize];
        peer.read_exact(&mut payload).await.unwrap();
        Packet::decode(payload.as_slice()).unwrap().body.unwrap()
    }

    async fn write_body(peer: &mut TcpStream, body: Body) {
        let payload = Packet { body: Some(body) }.encode_to_vec();
        peer.write_u32(payload.len() as u32).await.unwrap();
        peer.write_all(&payload).await.unwrap();
    }

    #[tokio::test]
    async fn unanswered_heartbeat_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut connection = TcpConnection::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let mut peer = listener.accept().await.unwrap().0;
        let (events, _receiver) = mpsc::sync_channel(16);
        let fake_server = async {
            assert!(matches!(read_body(&mut peer).await, Body::Hello(_)));
            write_body(
                &mut peer,
                Body::Welcome(protocol::Welcome {
                    protocol_version: VERSION,
                }),
            )
            .await;
            let Body::EchoRequest(request) = read_body(&mut peer).await else {
                panic!("expected echo request");
            };
            write_body(
                &mut peer,
                Body::EchoResponse(protocol::EchoResponse {
                    payload: request.payload,
                }),
            )
            .await;
            assert!(matches!(read_body(&mut peer).await, Body::Ping(_)));
        };
        let (result, ()) = time::timeout(HANDSHAKE_TIMEOUT, async {
            tokio::join!(
                session(
                    &mut connection,
                    events,
                    HEARTBEAT_INTERVAL,
                    Duration::from_millis(50)
                ),
                fake_server,
            )
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    struct TestServer(Child);

    impl Drop for TestServer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn launch_server(binary: std::ffi::OsString) -> (TestServer, SocketAddr) {
        let mut server = TestServer(
            Command::new(binary)
                .args(["-listen", "127.0.0.1:0"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = server.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let line = BufReader::new(stdout).lines().next();
            let _ = tx.send(line);
        });
        let line = rx
            .recv_timeout(HANDSHAKE_TIMEOUT)
            .unwrap()
            .unwrap()
            .unwrap();
        let address = line.strip_prefix("Listening on ").unwrap().parse().unwrap();
        (server, address)
    }

    #[tokio::test]
    #[ignore = "requires a Go server binary at GAME_SERVER_BIN"]
    async fn rust_and_go_exchange_protobuf() {
        let binary = std::env::var_os("GAME_SERVER_BIN").expect("set GAME_SERVER_BIN");
        let (mut server, address) = launch_server(binary);
        let mut incompatible = TcpConnection::connect(address).await.unwrap();
        send(
            &mut incompatible,
            Body::Hello(Hello {
                protocol_version: VERSION + 1,
            }),
        )
        .await
        .unwrap();
        let error = time::timeout(HANDSHAKE_TIMEOUT, receive(&mut incompatible))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);

        let (mut client, worker) = NetworkClient::start(address).unwrap();
        for expected in ["connected", "echo", "rtt"] {
            let event = client.events.recv_timeout(HANDSHAKE_TIMEOUT).unwrap();
            match (expected, event) {
                ("connected", NetworkEvent::Connected) | ("echo", NetworkEvent::EchoReceived) => {}
                ("rtt", NetworkEvent::RoundTrip(duration)) => assert!(duration < PONG_TIMEOUT),
                _ => panic!("missing expected {expected} event"),
            }
        }
        server.0.kill().unwrap();
        let error = time::timeout(HANDSHAKE_TIMEOUT, &mut client.result)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
        ));
        worker.join().unwrap();
    }
}
