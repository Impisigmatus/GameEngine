use std::{
    io,
    net::SocketAddr,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use game_engine::TcpConnection;

use crate::chunks::MapLayout;
use prost::Message;
use tokio::{
    sync::{oneshot, watch},
    time,
};

pub(crate) mod protocol {
    include!(concat!(env!("OUT_DIR"), "/game.topdown.v1.rs"));
}

use protocol::{Hello, Input, Packet, Snapshot, Welcome, packet::Body};

const VERSION: u32 = 4;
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
    let layout = match time::timeout(TIMEOUT, receive(&mut connection)).await?? {
        Body::Welcome(message) if message.version == VERSION && message.player_id != 0 => {
            let layout = MapLayout::from_welcome(&message)?;
            let _ = welcome.send(message);
            layout
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid top-down welcome",
            ));
        }
    };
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
                    layout.validate_chunks(&snapshot.chunks)?;
                    if !snapshot.clock.as_ref().is_some_and(crate::clock::valid) {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid top-down clock"));
                    }
                    let mut npc_ids = std::collections::BTreeSet::new();
                    if snapshot.npcs.len() > 16 || snapshot.npcs.iter().any(|npc| {
                        npc.id == 0 || !npc_ids.insert(npc.id)
                            || !npc.x.is_finite() || !npc.y.is_finite() || (npc.resting && !npc.waiting)
                    }) {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid top-down NPC snapshot"));
                    }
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
    use std::path::Path;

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

    async fn launch(binary: &std::ffi::OsStr, saves: &Path) -> (Server, SocketAddr) {
        launch_world(binary, saves, None).await
    }

    async fn launch_world(
        binary: &std::ffi::OsStr,
        saves: &Path,
        seed: Option<u64>,
    ) -> (Server, SocketAddr) {
        launch_with_rates(binary, saves, seed, None).await
    }

    async fn launch_with_rates(
        binary: &std::ffi::OsStr,
        saves: &Path,
        seed: Option<u64>,
        rates: Option<(u32, u32)>,
    ) -> (Server, SocketAddr) {
        let mut command = Command::new(binary);
        command
            .args(["-listen", "127.0.0.1:0", "-save-dir"])
            .arg(saves);
        if let Some(seed) = seed {
            command.arg("-seed").arg(seed.to_string());
        }
        if let Some((clock_rate, sim_rate)) = rates {
            command
                .arg("-clock-rate")
                .arg(clock_rate.to_string())
                .arg("-sim-rate")
                .arg(sim_rate.to_string());
        }
        let mut server = Server(command.stdout(Stdio::piped()).spawn().unwrap());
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
        (server, address)
    }

    #[tokio::test]
    #[ignore = "requires TOPDOWN_SERVER_BIN and localhost sockets"]
    async fn server_clock_and_npc_schedule_are_shared_with_a_late_join() {
        const RATE: u32 = 14_400;
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("TOPDOWN_SERVER_BIN");
        let saves = SaveDir::new();
        let (_server, address) = launch_with_rates(&binary, &saves.0, None, Some((RATE, 4))).await;
        let (mut first, first_worker) = Network::start(address).unwrap();

        let is_night = |snapshot: &Snapshot| crate::clock::night(snapshot.clock.as_ref().unwrap());
        let has_resting_patrol =
            |snapshot: &Snapshot| snapshot.npcs.iter().any(|npc| npc.id == 1 && npc.resting);
        let first_night = wait_for_snapshot(&mut first, is_night).await;
        let (mut joined, joined_worker) = Network::start(address).unwrap();
        let joined_rest = wait_for_snapshot(&mut joined, has_resting_patrol).await;
        let first_rest = wait_for_snapshot(&mut first, has_resting_patrol).await;
        assert!(joined_rest.tick >= first_night.tick);
        for snapshot in [&first_night, &joined_rest, &first_rest] {
            let time = snapshot.clock.as_ref().unwrap();
            let seconds = 28_800 + snapshot.tick * u64::from(RATE) / 20;
            assert_eq!(time.day, seconds / 86_400 + 1);
            assert_eq!(u64::from(time.second_of_day), seconds % 86_400);
            assert!(is_night(snapshot));
        }
        let at_dawn = wait_for_snapshot(&mut joined, |snapshot| {
            !is_night(snapshot)
                && snapshot
                    .npcs
                    .iter()
                    .any(|npc| npc.id == 1 && !npc.resting && !npc.waiting)
        })
        .await;
        assert_eq!(at_dawn.clock.unwrap().day, 2);

        drop((first, joined));
        first_worker.join().unwrap();
        joined_worker.join().unwrap();
    }

    async fn drive_until(
        net: &mut Network,
        command: Input,
        predicate: impl Fn(&Snapshot) -> bool,
    ) -> Snapshot {
        let input = net.input.clone();
        let result = tokio::select! {
            snapshot = wait_for_snapshot(net, predicate) => snapshot,
            _ = async {
                let mut timer = time::interval(TICK);
                loop {
                    timer.tick().await;
                    input.send_replace(Some((command, Instant::now())));
                }
            } => unreachable!(),
        };
        net.input.send_replace(Some((
            Input {
                x: 0,
                y: 0,
                ..command
            },
            Instant::now(),
        )));
        result
    }

    #[tokio::test]
    #[ignore = "requires a Go server binary at TOPDOWN_SERVER_BIN"]
    async fn two_clients_observe_patrol_wait_and_resume_at_the_door() {
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("set TOPDOWN_SERVER_BIN");
        let (_server, address) = launch(&binary, Path::new("")).await;
        let (mut first, first_worker) = Network::start(address).unwrap();
        let first_id = time::timeout(TIMEOUT, &mut first.welcome)
            .await
            .unwrap()
            .unwrap()
            .player_id;
        let (mut second, second_worker) = Network::start(address).unwrap();
        time::timeout(TIMEOUT, &mut second.welcome)
            .await
            .unwrap()
            .unwrap();
        wait_for_snapshot(&mut first, |snapshot| snapshot.players.len() == 2).await;
        let at_door = drive_until(
            &mut first,
            Input {
                x: 1,
                y: 0,
                interact: 0,
            },
            |snapshot| {
                snapshot
                    .players
                    .iter()
                    .any(|p| p.id == first_id && p.x >= -0.94)
            },
        )
        .await;
        let waiting = |snapshot: &Snapshot| {
            snapshot.tick >= at_door.tick
                && snapshot
                    .npcs
                    .iter()
                    .any(|npc| npc.id == 1 && npc.waiting && (-1.35..-0.60).contains(&npc.x))
        };
        let stalled = wait_for_snapshot(&mut first, waiting).await;
        wait_for_snapshot(&mut second, waiting).await;
        let stalled_x = stalled.npcs.iter().find(|npc| npc.id == 1).unwrap().x;
        drive_until(
            &mut first,
            Input {
                x: -1,
                y: 0,
                interact: 0,
            },
            |snapshot| {
                snapshot
                    .players
                    .iter()
                    .any(|p| p.id == first_id && p.x < -1.55)
            },
        )
        .await;
        let cleared = drive_until(
            &mut first,
            Input {
                x: 0,
                y: 1,
                interact: 0,
            },
            |snapshot| {
                snapshot
                    .players
                    .iter()
                    .any(|p| p.id == first_id && p.y > 0.6)
            },
        )
        .await;
        let crossed = |snapshot: &Snapshot| {
            snapshot.tick >= cleared.tick
                && snapshot.npcs.iter().any(|npc| {
                    npc.id == 1
                        && if stalled_x < -0.875 {
                            npc.x > -0.65
                        } else {
                            npc.x < -1.1
                        }
                })
        };
        wait_for_snapshot(&mut first, crossed).await;
        wait_for_snapshot(&mut second, crossed).await;
        drop(first);
        first_worker.join().unwrap();
        drop(second);
        second_worker.join().unwrap();
    }

    fn chest_open(snapshot: &Snapshot) -> Option<bool> {
        snapshot
            .chunks
            .iter()
            .flat_map(|chunk| &chunk.chests)
            .find(|chest| chest.id == "west-lockbox")
            .map(|chest| chest.opened)
    }

    #[tokio::test]
    #[ignore = "requires a Go top-down binary at TOPDOWN_SERVER_BIN"]
    async fn two_clients_share_the_doorway_and_disconnect() {
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("set TOPDOWN_SERVER_BIN");
        let (_server, address) = launch(&binary, Path::new("")).await;
        let (mut first, first_worker) = Network::start(address).unwrap();
        let first_welcome = time::timeout(TIMEOUT, &mut first.welcome)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first_welcome.map_id, "courtyard");
        assert_eq!(first_welcome.chunk_size, 8);
        let (mut second, second_worker) = Network::start(address).unwrap();
        let second_welcome = time::timeout(TIMEOUT, &mut second.welcome)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(first_welcome.player_id, second_welcome.player_id);
        assert_eq!(second_welcome.map_id, first_welcome.map_id);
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
                input.send_replace(Some((
                    Input {
                        x: 1,
                        y: 0,
                        interact: 0,
                    },
                    Instant::now(),
                )));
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

    struct SaveDir(std::path::PathBuf);

    impl SaveDir {
        fn new() -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
            loop {
                let serial = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
                let dir = std::env::temp_dir().join(format!(
                    "topdown-restoration-{}-{nonce}-{serial}",
                    std::process::id()
                ));
                match std::fs::create_dir(&dir) {
                    Ok(()) => return Self(dir),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("could not create test save directory: {error}"),
                }
            }
        }
    }

    impl Drop for SaveDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    #[ignore = "requires a Go top-down binary at TOPDOWN_SERVER_BIN"]
    async fn opened_chest_survives_chunk_unload_and_restart() {
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("set TOPDOWN_SERVER_BIN");
        let dir = SaveDir::new();
        let (server, address) = launch(&binary, &dir.0).await;
        let (mut first, first_worker) = Network::start(address).unwrap();
        let started =
            wait_for_snapshot(&mut first, |snapshot| chest_open(snapshot) == Some(false)).await;
        let first_id = started.players[0].id;
        let (mut second, second_worker) = Network::start(address).unwrap();
        wait_for_snapshot(&mut second, |snapshot| snapshot.players.len() == 2).await;

        drive_until(
            &mut first,
            Input {
                x: 0,
                y: 0,
                interact: 1,
            },
            |snapshot| chest_open(snapshot) == Some(true),
        )
        .await;
        wait_for_snapshot(&mut second, |snapshot| chest_open(snapshot) == Some(true)).await;
        drive_until(
            &mut first,
            Input {
                x: 1,
                y: 0,
                interact: 1,
            },
            |snapshot| {
                snapshot
                    .players
                    .iter()
                    .any(|p| p.id == first_id && p.x > -0.65)
            },
        )
        .await;
        drive_until(
            &mut first,
            Input {
                x: 0,
                y: -1,
                interact: 1,
            },
            |snapshot| {
                chest_open(snapshot).is_none()
                    && snapshot
                        .players
                        .iter()
                        .any(|p| p.id == first_id && p.y < 0.0)
            },
        )
        .await;
        wait_for_snapshot(&mut second, |snapshot| {
            chest_open(snapshot) == Some(true) && snapshot.players.iter().all(|p| p.id != first_id)
        })
        .await;
        drive_until(
            &mut first,
            Input {
                x: 0,
                y: 1,
                interact: 1,
            },
            |snapshot| chest_open(snapshot) == Some(true),
        )
        .await;

        time::timeout(TIMEOUT, async {
            while !std::fs::read_to_string(dir.0.join("world.json"))
                .is_ok_and(|data| data.contains("west-lockbox"))
            {
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("saved state must reach disk");
        drop(first);
        drop(second);
        first_worker.join().unwrap();
        second_worker.join().unwrap();
        drop(server);

        let (_server, address) = launch(&binary, &dir.0).await;
        let (mut restored, worker) = Network::start(address).unwrap();
        wait_for_snapshot(&mut restored, |snapshot| chest_open(snapshot) == Some(true)).await;
        drop(restored);
        worker.join().unwrap();
    }
    #[tokio::test]
    #[ignore = "requires a Go top-down binary at TOPDOWN_SERVER_BIN"]
    async fn generated_world_shared_between_clients_restores_open_chest() {
        const SEED: u64 = 42;
        const MAP_ID: &str = "generated-v1-000000000000002a";
        const CHEST: &str = "chest-4-4";
        let opened = |snapshot: &Snapshot| {
            snapshot
                .chunks
                .iter()
                .flat_map(|chunk| &chunk.chests)
                .find(|chest| chest.id == CHEST)
                .map(|chest| chest.opened)
        };
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("set TOPDOWN_SERVER_BIN");
        let dir = SaveDir::new();
        let (server, address) = launch_world(&binary, &dir.0, Some(SEED)).await;
        let (mut first, first_worker) = Network::start(address).unwrap();
        let first_welcome = time::timeout(TIMEOUT, &mut first.welcome)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first_welcome.map_id, MAP_ID);
        assert_eq!((first_welcome.width, first_welcome.height), (64, 64));
        let (mut second, second_worker) = Network::start(address).unwrap();
        let second_welcome = time::timeout(TIMEOUT, &mut second.welcome)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first_welcome.map_id, second_welcome.map_id);
        let ready =
            |snapshot: &Snapshot| snapshot.players.len() == 2 && opened(snapshot) == Some(false);
        let initial = wait_for_snapshot(&mut first, ready).await;
        let peer = wait_for_snapshot(&mut second, ready).await;
        assert_eq!(initial.chunks, peer.chunks);

        drive_until(
            &mut first,
            Input {
                x: 0,
                y: 0,
                interact: 1,
            },
            |snapshot| opened(snapshot) == Some(true),
        )
        .await;
        wait_for_snapshot(&mut second, |snapshot| opened(snapshot) == Some(true)).await;
        drop(second);
        second_worker.join().unwrap();

        // Leave the starting chunk outside the server's active neighborhood
        // while no other player is keeping it loaded. The corridor stays open.
        drive_until(
            &mut first,
            Input {
                x: 0,
                y: -1,
                interact: 1,
            },
            |snapshot| opened(snapshot).is_none() && snapshot.players.len() == 1,
        )
        .await;
        drive_until(
            &mut first,
            Input {
                x: 0,
                y: 1,
                interact: 1,
            },
            |snapshot| opened(snapshot) == Some(true),
        )
        .await;

        let path = dir.0.join(MAP_ID).join("world.json");
        time::timeout(TIMEOUT, async {
            while !std::fs::read_to_string(&path).is_ok_and(|data| data.contains(CHEST)) {
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("generated save must reach disk");
        drop(first);
        first_worker.join().unwrap();
        drop(server);

        let (_server, address) = launch_world(&binary, &dir.0, Some(SEED)).await;
        let (mut restored, worker) = Network::start(address).unwrap();
        let reloaded =
            wait_for_snapshot(&mut restored, |snapshot| opened(snapshot) == Some(true)).await;
        let before = initial
            .chunks
            .iter()
            .find(|chunk| (chunk.column, chunk.row) == (0, 0))
            .unwrap();
        let after = reloaded
            .chunks
            .iter()
            .find(|chunk| (chunk.column, chunk.row) == (0, 0))
            .unwrap();
        assert_eq!(before.cells, after.cells);
        drop(restored);
        worker.join().unwrap();
    }
}
