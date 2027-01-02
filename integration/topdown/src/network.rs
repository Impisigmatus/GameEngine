use std::{
    io,
    net::SocketAddr,
    path::PathBuf,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use game_engine::{SessionWorker, TcpConnection};

use crate::{chunks::MapLayout, inventory, tls::ServerTls};
use prost::Message;
use tokio::{
    sync::{mpsc, oneshot, watch},
    time,
};

pub(crate) mod protocol {
    include!(concat!(env!("OUT_DIR"), "/game.topdown.v1.rs"));
}

use protocol::{Hello, Input, InventoryCommand, Packet, Snapshot, Welcome, packet::Body};

const VERSION: u32 = 7;
pub(crate) const TICK: Duration = Duration::from_millis(50);
const TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Network {
    pub(crate) welcome: oneshot::Receiver<Welcome>,
    pub(crate) snapshots: watch::Receiver<Option<Snapshot>>,
    pub(crate) worker: SessionWorker,
    pub(crate) input: watch::Sender<Option<(Input, Instant)>>,
    pub(crate) inventory_commands: mpsc::Sender<InventoryCommand>,
}

impl Network {
    #[cfg(test)]
    pub(crate) fn start(address: SocketAddr) -> io::Result<(Self, JoinHandle<()>)> {
        Self::connect(address, None, None)
    }

    pub(crate) fn connect(
        address: SocketAddr,
        tls: Option<ServerTls>,
        profile: Option<PathBuf>,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        if profile.is_some() && tls.is_none() && !address.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a remote profile requires TLS",
            ));
        }
        let (welcomed, welcome) = oneshot::channel();
        let (updated, snapshots) = watch::channel(None);
        let (input, commands) = watch::channel(None);
        let (inventory_commands, inventory_rx) = mpsc::channel(1);
        let (worker, thread) = SessionWorker::spawn(
            "topdown-network",
            move |stopped| async move {
                tokio::select! {
                    result = session(address, (tls, profile), welcomed, updated, commands, inventory_rx) => result,
                    _ = stopped => Ok(()),
                }
            },
        )?;
        Ok((
            Self {
                welcome,
                snapshots,
                worker,
                input,
                inventory_commands,
            },
            thread,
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
    decode_packet(&payload)
}

fn decode_packet(payload: &[u8]) -> io::Result<Body> {
    Packet::decode(payload)?
        .body
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing top-down packet body"))
}

async fn session(
    address: SocketAddr,
    (tls, profile): (Option<ServerTls>, Option<PathBuf>),
    welcome: oneshot::Sender<Welcome>,
    snapshots: watch::Sender<Option<Snapshot>>,
    input: watch::Receiver<Option<(Input, Instant)>>,
    mut inventory_commands: mpsc::Receiver<InventoryCommand>,
) -> io::Result<()> {
    let bad_profile =
        || io::Error::new(io::ErrorKind::InvalidData, "invalid top-down profile token");
    let valid_token = |token: &str| {
        token.len() == 64
            && token
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    };
    let resume_token = if let Some(path) = &profile {
        match std::fs::read_to_string(path) {
            Ok(token) if valid_token(&token) => token,
            Ok(_) => return Err(bad_profile()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        }
    } else {
        String::new()
    };
    let mut connection = time::timeout(TIMEOUT, async {
        match tls {
            Some(tls) => tls.connect(address).await,
            None => TcpConnection::connect(address).await,
        }
    })
    .await??;
    time::timeout(
        TIMEOUT,
        send(
            &mut connection,
            Body::Hello(Hello {
                version: VERSION,
                resume_token: resume_token.clone(),
                request_profile: profile.is_some(),
            }),
        ),
    )
    .await??;
    let (layout, own) = match time::timeout(TIMEOUT, receive(&mut connection)).await?? {
        Body::Welcome(message) if message.version == VERSION && message.player_id != 0 => {
            let layout = MapLayout::from_welcome(&message)?;
            if let Some(path) = &profile {
                if !valid_token(&message.resume_token)
                    || (!resume_token.is_empty() && resume_token != message.resume_token)
                {
                    return Err(bad_profile());
                }
                if resume_token.is_empty() {
                    inventory::write_profile(path, &message.resume_token)?;
                }
            }
            let own = message.player_id;
            let _ = welcome.send(message);
            (layout, own)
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
    let mut acknowledged_move = 0;
    loop {
        tokio::select! {
            _ = interval.tick() => {
                let command = match *input.borrow() {
                    Some((command, observed)) => Input {
                        move_order: command.move_order.filter(|order| order.sequence > acknowledged_move),
                        ..if observed.elapsed() < 3 * TICK { command } else { Input::default() }
                    },
                    None => Input::default(),
                };
                time::timeout(TIMEOUT, send(&mut connection, Body::Input(command))).await??;
            }
            Some(command) = inventory_commands.recv() => {
                time::timeout(TIMEOUT, send(&mut connection, Body::InventoryCommand(command))).await??;
            }
            packet = receive(&mut connection) => match packet? {
                Body::Snapshot(snapshot) if snapshot.players.len() <= 32 => {
                    layout.validate_chunks(&snapshot.chunks)?;
                    for player in &snapshot.players {
                        if let Some(result) = &player.move_result {
                            if !crate::orders::valid(result, layout) {
                                return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid top-down move result"));
                            }
                            if player.id == own {
                                acknowledged_move = acknowledged_move.max(result.sequence);
                            }
                        }
                    }
                    inventory::decode(snapshot.inventory.as_ref().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "missing top-down inventory")
                    })?)?;
                    if !snapshot.clock.as_ref().is_some_and(crate::clock::valid) {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid top-down clock"));
                    }
                    let mut npc_ids = std::collections::BTreeSet::new();
                    if snapshot.npcs.len() > 16 || snapshot.npcs.iter().any(|npc| {
                        npc.id == 0 || !npc_ids.insert(npc.id)
                            || !crate::perception::valid(npc, layout) || (npc.resting && !npc.waiting)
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
        std::thread::spawn(move || {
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
    #[ignore = "requires a Go server binary at TOPDOWN_SERVER_BIN"]
    async fn two_clients_observe_authoritative_move_orders() {
        use protocol::{MoveOrder, MoveStatus, MoveTarget};

        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("test server binary");
        let saves = SaveDir::new();
        let (_server, address) = launch(&binary, &saves.0).await;
        let (mut owner, owner_worker) = Network::start(address).unwrap();
        let id = time::timeout(TIMEOUT, &mut owner.welcome)
            .await
            .unwrap()
            .unwrap()
            .player_id;
        let (mut observer, observer_worker) = Network::start(address).unwrap();
        time::timeout(TIMEOUT, &mut observer.welcome)
            .await
            .unwrap()
            .unwrap();
        wait_for_snapshot(&mut observer, |snapshot| {
            snapshot.players.iter().any(|p| p.id == id)
        })
        .await;

        let issue = |network: &Network, sequence, target| {
            network.input.send_replace(Some((
                Input {
                    move_order: Some(MoveOrder { sequence, target }),
                    ..Default::default()
                },
                Instant::now(),
            )));
        };
        let matches = |snapshot: &Snapshot, sequence, status: MoveStatus| {
            snapshot.players.iter().any(|p| {
                p.id == id
                    && p.move_result
                        .is_some_and(|r| r.sequence == sequence && r.status == status as i32)
            })
        };
        let goal = MoveTarget { column: 6, row: 6 };
        issue(&owner, 1, Some(MoveTarget { column: 9, row: 6 }));
        wait_for_snapshot(&mut observer, |snapshot| {
            matches(snapshot, 1, MoveStatus::Moving)
        })
        .await;
        issue(&owner, 2, Some(goal));
        let reached = |snapshot: &Snapshot| matches(snapshot, 2, MoveStatus::Arrived);
        let (first, second) = tokio::join!(
            wait_for_snapshot(&mut owner, reached),
            wait_for_snapshot(&mut observer, reached),
        );
        let player =
            |snapshot: Snapshot| snapshot.players.into_iter().find(|p| p.id == id).unwrap();
        let (first, second) = (player(first), player(second));
        assert_eq!(first, second);
        assert_eq!(first.move_result.unwrap().target, Some(goal));
        let map = crate::level::Level::parse(crate::level::LOCAL_MAP).unwrap();
        let expected = map.layout.cell_center(goal.column, goal.row);
        assert!(game_engine::Vec2::new(first.x, first.y).abs_diff_eq(expected, 1e-5));

        issue(&owner, 3, Some(MoveTarget { column: 2, row: 6 }));
        wait_for_snapshot(&mut observer, |snapshot| {
            matches(snapshot, 3, MoveStatus::Moving)
        })
        .await;
        issue(&owner, 4, None);
        let cancelled = |snapshot: &Snapshot| matches(snapshot, 4, MoveStatus::Cancelled);
        let (first, second) = tokio::join!(
            wait_for_snapshot(&mut owner, cancelled),
            wait_for_snapshot(&mut observer, cancelled),
        );
        let later_tick = first.tick.max(second.tick) + 4;
        let parked = player(first);
        assert_eq!(parked, player(second));
        let still_parked = |snapshot: &Snapshot| snapshot.tick >= later_tick && cancelled(snapshot);
        let (first, second) = tokio::join!(
            wait_for_snapshot(&mut owner, still_parked),
            wait_for_snapshot(&mut observer, still_parked),
        );
        assert_eq!(parked, player(first));
        assert_eq!(parked, player(second));

        issue(&owner, 5, Some(MoveTarget { column: 0, row: 0 }));
        wait_for_snapshot(&mut observer, |snapshot| {
            matches(snapshot, 5, MoveStatus::Rejected)
        })
        .await;

        drop(owner);
        drop(observer);
        owner_worker.join().unwrap();
        observer_worker.join().unwrap();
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

    async fn same_sense_tick(
        first: &mut Network,
        second: &mut Network,
        mut tick: u64,
        awareness: protocol::Awareness,
    ) -> (Snapshot, Snapshot) {
        time::timeout(TIMEOUT, async {
            loop {
                let ready = |snapshot: &Snapshot| {
                    snapshot.tick >= tick
                        && snapshot
                            .npcs
                            .iter()
                            .any(|npc| npc.id == 1 && npc.awareness() == awareness)
                };
                let (a, b) = tokio::join!(
                    wait_for_snapshot(first, ready),
                    wait_for_snapshot(second, ready)
                );
                if a.tick == b.tick {
                    return (a, b);
                }
                tick = a.tick.max(b.tick);
            }
        })
        .await
        .expect("clients did not observe the same perception tick")
    }

    #[tokio::test]
    #[ignore = "requires a Go server binary at TOPDOWN_SERVER_BIN"]
    async fn two_clients_share_npc_detection_and_lost_position() {
        use protocol::Awareness;
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("test server binary");
        let (_server, address) = launch(&binary, Path::new("")).await;
        let (mut first, first_worker) = Network::start(address).unwrap();
        wait_for_snapshot(&mut first, |snapshot| !snapshot.npcs.is_empty()).await;
        let (mut second, second_worker) = Network::start(address).unwrap();
        wait_for_snapshot(&mut second, |snapshot| snapshot.players.len() == 2).await;

        let moving = |x| Input {
            x,
            y: 0,
            interact: 0,
            move_order: None,
        };
        let has = |snapshot: &Snapshot, state| {
            snapshot
                .npcs
                .iter()
                .any(|npc| npc.id == 1 && npc.awareness() == state)
        };
        let detected = drive_until(&mut first, moving(1), |snapshot| {
            has(snapshot, Awareness::Detected)
        })
        .await;
        let patrol = |snapshot: &Snapshot| {
            snapshot
                .npcs
                .iter()
                .find(|npc| npc.id == 1)
                .cloned()
                .unwrap()
        };
        let (first_detected, other_detected) =
            same_sense_tick(&mut first, &mut second, detected.tick, Awareness::Detected).await;
        assert_eq!(patrol(&first_detected), patrol(&other_detected));

        let lost = drive_until(&mut first, moving(-1), |snapshot| {
            has(snapshot, Awareness::Lost)
        })
        .await;
        let (first_lost, other_lost) =
            same_sense_tick(&mut first, &mut second, lost.tick + 2, Awareness::Lost).await;
        assert_eq!(patrol(&first_lost), patrol(&other_lost));
        let known = patrol(&lost).last_known;
        assert!(known.is_some());
        assert_eq!(patrol(&first_lost).last_known, known);

        drop((first, second));
        first_worker.join().unwrap();
        second_worker.join().unwrap();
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
                move_order: None,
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
                move_order: None,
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
                move_order: None,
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
    async fn two_clients_restore_private_inventory() {
        let binary = std::env::var_os("TOPDOWN_SERVER_BIN").expect("set TOPDOWN_SERVER_BIN");
        let directory = SaveDir::new();
        let (_server, address) = launch(&binary, &directory.0).await;
        let first_profile = directory.0.join("first.profile");
        let second_profile = directory.0.join("second.profile");
        let (mut first, first_worker) =
            Network::connect(address, None, Some(first_profile.clone())).unwrap();
        time::timeout(TIMEOUT, &mut first.welcome)
            .await
            .unwrap()
            .unwrap();
        let (mut second, second_worker) =
            Network::connect(address, None, Some(second_profile.clone())).unwrap();
        let second_welcome = time::timeout(TIMEOUT, &mut second.welcome)
            .await
            .unwrap()
            .unwrap();
        drive_until(
            &mut second,
            Input {
                x: 0,
                y: 1,
                interact: 0,
                move_order: None,
            },
            |snapshot| {
                snapshot
                    .players
                    .iter()
                    .any(|player| player.id == second_welcome.player_id && player.y >= 0.21)
            },
        )
        .await;

        let pick_up = Input {
            x: 0,
            y: 0,
            interact: 1,
            move_order: None,
        };
        first.input.send_replace(Some((pick_up, Instant::now())));
        second.input.send_replace(Some((pick_up, Instant::now())));
        let first_snapshot =
            wait_for_snapshot(&mut first, |snapshot| chest_open(snapshot) == Some(true)).await;
        let second_snapshot =
            wait_for_snapshot(&mut second, |snapshot| chest_open(snapshot) == Some(true)).await;
        let total = |snapshot: &Snapshot| -> u32 {
            snapshot
                .inventory
                .as_ref()
                .unwrap()
                .slots
                .iter()
                .map(|slot| slot.quantity)
                .sum()
        };
        assert_eq!(total(&first_snapshot) + total(&second_snapshot), 3);
        let (mut winner, winner_worker, profile, mut other, other_worker) =
            if total(&first_snapshot) == 3 {
                (first, first_worker, first_profile, second, second_worker)
            } else {
                (second, second_worker, second_profile, first, first_worker)
            };
        winner
            .inventory_commands
            .send(inventory::encode(
                1,
                game_engine::InventoryCommand::Move { from: 0, to: 1 },
            ))
            .await
            .unwrap();
        let moved = wait_for_snapshot(&mut winner, |snapshot| {
            snapshot.inventory.as_ref().unwrap().sequence == 1
        })
        .await;
        let moved = moved.inventory.unwrap();
        assert!(moved.accepted);
        assert_eq!(moved.slots[0].index, 1);
        assert_eq!(moved.slots[0].quantity, 3);
        drop(winner);
        winner_worker.join().unwrap();
        wait_for_snapshot(&mut other, |snapshot| snapshot.players.len() == 1).await;

        let (mut rejoined, rejoined_worker) =
            Network::connect(address, None, Some(profile)).unwrap();
        let restored = wait_for_snapshot(&mut rejoined, |snapshot| total(snapshot) == 3).await;
        assert_eq!(restored.inventory.unwrap().slots, moved.slots);
        drop((rejoined, other));
        rejoined_worker.join().unwrap();
        other_worker.join().unwrap();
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
                        move_order: None,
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
                move_order: None,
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
                move_order: None,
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
                move_order: None,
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
                move_order: None,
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
                move_order: None,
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
                move_order: None,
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
                move_order: None,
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

#[cfg(test)]
#[test]
fn decoder_topdown_packet_cases() {
    let seed = Packet {
        body: Some(Body::Hello(Hello {
            version: VERSION,
            ..Default::default()
        })),
    }
    .encode_to_vec();
    let partial = &seed[..seed.len() - 1];
    assert!(matches!(decode_packet(&seed), Ok(Body::Hello(_))));
    assert!(decode_packet(partial).is_err());
    assert!(decode_packet(&[]).is_err());
    crate::decoder_cases::exercise(
        &[&seed, partial, &[]],
        game_engine::MAX_MESSAGE_SIZE,
        |_, bytes| {
            if let Ok(body) = decode_packet(bytes) {
                let encoded = Packet {
                    body: Some(body.clone()),
                }
                .encode_to_vec();
                let restored = decode_packet(&encoded).unwrap();
                assert_eq!(
                    Packet {
                        body: Some(restored)
                    }
                    .encode_to_vec(),
                    encoded
                );
            }
        },
    );
}
