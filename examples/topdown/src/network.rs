use std::{
    io,
    net::SocketAddr,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use game_engine::TcpConnection;
use prost::Message;
use tokio::{
    sync::{oneshot, watch},
    time,
};

pub(crate) mod protocol {
    include!(concat!(env!("OUT_DIR"), "/game.topdown.v1.rs"));
}

use protocol::{Hello, Input, Packet, Snapshot, Welcome, packet::Body};

const VERSION: u32 = 1;
pub(crate) const TICK: Duration = Duration::from_millis(50);
const TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Network {
    pub(crate) welcome: oneshot::Receiver<Welcome>,
    pub(crate) snapshots: watch::Receiver<Option<Snapshot>>,
    pub(crate) result: oneshot::Receiver<io::Result<()>>,
    pub(crate) input: watch::Sender<Option<(Input, Instant)>>,
    _cancel: oneshot::Sender<()>,
}

impl Network {
    pub(crate) fn start(address: SocketAddr) -> io::Result<(Self, JoinHandle<()>)> {
        let (welcomed, welcome) = oneshot::channel();
        let (updated, snapshots) = watch::channel(None);
        let (finished, result) = oneshot::channel();
        let (input, commands) = watch::channel(None);
        let (cancel, stopped) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("topdown-network".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .and_then(|runtime| {
                        runtime.block_on(async {
                            tokio::select! {
                                result = session(address, welcomed, updated, commands) => result,
                                _ = stopped => Ok(()),
                            }
                        })
                    });
                let _ = finished.send(result);
            })?;
        Ok((
            Self {
                welcome,
                snapshots,
                result,
                input,
                _cancel: cancel,
            },
            worker,
        ))
    }
}

async fn send(connection: &mut TcpConnection, body: Body) -> io::Result<()> {
    connection
        .send(Packet { body: Some(body) }.encode_to_vec())
        .await
}

async fn receive(connection: &mut TcpConnection) -> io::Result<Body> {
    let payload = connection.recv().await?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::UnexpectedEof, "top-down server disconnected")
    })?;
    Packet::decode(payload.as_slice())?
        .body
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing top-down packet body"))
}

async fn session(
    address: SocketAddr,
    welcome: oneshot::Sender<Welcome>,
    snapshots: watch::Sender<Option<Snapshot>>,
    input: watch::Receiver<Option<(Input, Instant)>>,
) -> io::Result<()> {
    let mut connection = time::timeout(TIMEOUT, TcpConnection::connect(address)).await??;
    time::timeout(
        TIMEOUT,
        send(&mut connection, Body::Hello(Hello { version: VERSION })),
    )
    .await??;
    match time::timeout(TIMEOUT, receive(&mut connection)).await?? {
        Body::Welcome(message) if message.version == VERSION && message.player_id != 0 => {
            let _ = welcome.send(message);
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid top-down welcome",
            ));
        }
    }
    let mut interval = time::interval(TICK);
    interval.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut deadline = time::Instant::now() + TIMEOUT;
    loop {
        tokio::select! {
            _ = interval.tick() => {
                let command = input.borrow().filter(|(_, observed)| observed.elapsed() < 3 * TICK)
                    .map_or_else(Input::default, |(command, _)| command);
                time::timeout(TIMEOUT, send(&mut connection, Body::Input(command))).await??;
            }
            packet = receive(&mut connection) => match packet? {
                Body::Snapshot(snapshot) if snapshot.players.len() <= 32 => {
                    deadline = time::Instant::now() + TIMEOUT;
                    snapshots.send_replace(Some(snapshot));
                }
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid top-down snapshot")),
            },
            _ = time::sleep_until(deadline) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "top-down snapshots timed out"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    };

    use super::*;
    use crate::level::LOCAL_MAP;

    struct Server(Child);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    async fn wait_for_snapshot(
        net: &mut Network,
        predicate: impl Fn(&Snapshot) -> bool,
    ) -> Snapshot {
        time::timeout(
            TIMEOUT,
            net.snapshots
                .wait_for(|snapshot| snapshot.as_ref().is_some_and(&predicate)),
        )
        .await
        .expect("snapshot deadline")
        .expect("network must stay connected")
        .clone()
        .unwrap()
    }

    #[tokio::test]
    #[ignore = "requires a Go top-down binary at TOPDOWN_SERVER_BIN"]
    async fn two_clients_share_the_doorway_and_disconnect() {
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("set TOPDOWN_SERVER_BIN");
        let mut server = Server(
            Command::new(binary)
                .args(["-listen", "127.0.0.1:0"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = server.0.stdout.take().unwrap();
        let (ready, listening) = oneshot::channel();
        thread::spawn(move || {
            let _ = ready.send(BufReader::new(stdout).lines().next().unwrap().unwrap());
        });
        let address = time::timeout(TIMEOUT, listening)
            .await
            .unwrap()
            .unwrap()
            .strip_prefix("Listening on ")
            .unwrap()
            .parse()
            .unwrap();

        let (mut first, first_worker) = Network::start(address).unwrap();
        let first_welcome = time::timeout(TIMEOUT, &mut first.welcome)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first_welcome.map_json, LOCAL_MAP);
        let (mut second, second_worker) = Network::start(address).unwrap();
        let second_welcome = time::timeout(TIMEOUT, &mut second.welcome)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(first_welcome.player_id, second_welcome.player_id);
        assert_eq!(second_welcome.map_json, LOCAL_MAP);
        let initial = wait_for_snapshot(&mut first, |snapshot| snapshot.players.len() == 2).await;
        let start = initial
            .players
            .iter()
            .find(|player| player.id == first_welcome.player_id)
            .unwrap();
        assert!(
            start.x < -1.085 && (start.y - 0.375).abs() < 1e-5,
            "first client must start to the left of the doorway: {start:?}"
        );
        wait_for_snapshot(&mut second, |snapshot| snapshot.players.len() == 2).await;

        let mut commands = time::interval(TICK);
        let across = |snapshot: &Snapshot| {
            snapshot
                .players
                .iter()
                .any(|player| player.id == first_welcome.player_id && player.x > -0.65)
        };
        let input = first.input.clone();
        let drive = async move {
            loop {
                commands.tick().await;
                input.send_replace(Some((Input { x: 1, y: 0 }, Instant::now())));
            }
        };
        let observed = tokio::select! {
            snapshot = wait_for_snapshot(&mut second, across) => snapshot,
            _ = drive => unreachable!(),
        };
        wait_for_snapshot(&mut first, |snapshot| {
            snapshot.tick >= observed.tick && across(snapshot)
        })
        .await;

        drop(first);
        first_worker.join().unwrap();
        wait_for_snapshot(&mut second, |snapshot| {
            snapshot.players.len() == 1 && snapshot.players[0].id == second_welcome.player_id
        })
        .await;
        drop(second);
        second_worker.join().unwrap();
    }
}
