#[path = "../moving-sprite/window.rs"]
mod window;
mod wire {
    include!(concat!(env!("OUT_DIR"), "/game.network.v1.rs"));
}

use game_engine::{OrthographicCamera, UiFrame, UiItem, UiPanel, UiRect, UiResponse, Vec2, World};
use prost::Message;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wire::lobby_command::Action;
use wire::packet::Body;
use wire::{InputCommand, LobbyCommand, LobbyState, Packet, PlayerState, WorldSnapshot};

type BoxError = Box<dyn std::error::Error>;
const VERSION: u32 = 12;

fn send(stream: &mut TcpStream, membership: u64, body: Body) -> io::Result<()> {
    let bytes = Packet {
        membership,
        body: Some(body),
    }
    .encode_to_vec();
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
}

fn receive(stream: &mut TcpStream) -> io::Result<Packet> {
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix)?;
    let len = u32::from_be_bytes(prefix) as usize;
    if !(1..=65_536).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid packet length",
        ));
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes)?;
    Packet::decode(bytes.as_slice()).map_err(io::Error::other)
}

struct Client {
    socket: TcpStream,
    incoming: Receiver<io::Result<Packet>>,
    host: bool,
    membership: u64,
    own_id: u64,
    transition: u64,
    tick: u64,
    sequence: u64,
    players: BTreeMap<u64, PlayerState>,
    entered: bool,
    ready: bool,
    started: bool,
    last_send: Instant,
}

impl Client {
    fn connect(address: &str, host: bool) -> Result<Self, BoxError> {
        let mut socket = TcpStream::connect(address)?;
        socket.set_nodelay(true)?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        send(
            &mut socket,
            0,
            Body::Hello(wire::Hello {
                protocol_version: VERSION,
                ..Default::default()
            }),
        )?;
        let mut reader = socket.try_clone()?;
        let (sender, incoming) = mpsc::sync_channel(64);
        std::thread::spawn(move || {
            loop {
                let packet = receive(&mut reader);
                let closed = packet.is_err();
                if sender.send(packet).is_err() || closed {
                    break;
                }
            }
        });
        Ok(Self {
            socket,
            incoming,
            host,
            membership: 0,
            own_id: 0,
            transition: 0,
            tick: 0,
            sequence: 0,
            players: BTreeMap::new(),
            entered: false,
            ready: false,
            started: false,
            last_send: Instant::now(),
        })
    }

    fn command(&mut self, action: Action, room_id: u64) -> io::Result<()> {
        send(
            &mut self.socket,
            self.membership,
            Body::LobbyCommand(LobbyCommand {
                action: action as i32,
                room_id,
                ready: true,
                ..Default::default()
            }),
        )
    }

    fn lobby(&mut self, membership: u64, state: LobbyState) -> io::Result<()> {
        if membership != self.membership {
            self.players.clear();
            self.tick = 0;
            self.membership = membership;
        }
        if state.room_id == 0 && !self.entered {
            if self.host {
                self.command(Action::Create, 0)?;
                self.entered = true;
            } else if let Some(room) = state.rooms.iter().find(|room| !room.playing) {
                self.command(Action::Join, room.id)?;
                self.entered = true;
            }
        } else if state.room_id != 0 && !state.playing {
            if !self.ready {
                self.command(Action::Ready, 0)?;
                self.ready = true;
            }
            if self.host
                && !self.started
                && state.members.len() == 2
                && state.members.iter().all(|member| member.ready)
            {
                self.command(Action::Start, 0)?;
                self.started = true;
            }
        }
        Ok(())
    }

    fn snapshot(&mut self, snapshot: WorldSnapshot) -> io::Result<()> {
        if snapshot.baseline_tick == 0 {
            self.players.clear();
        } else if snapshot.baseline_tick != self.tick {
            return send(
                &mut self.socket,
                self.membership,
                Body::Resync(wire::Resync {}),
            );
        }
        self.tick = snapshot.tick;
        self.transition = snapshot.transition;
        for player in snapshot.removed_players {
            self.players.remove(&player);
        }
        for player in snapshot.players {
            self.players.insert(player.id, player);
        }
        Ok(())
    }

    fn frame(&mut self, axis: i32) -> io::Result<()> {
        loop {
            let packet = match self.incoming.try_recv() {
                Ok(packet) => packet?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Err(io::Error::other("server disconnected"));
                }
            };
            match packet.body {
                Some(Body::Welcome(value)) if value.protocol_version == VERSION => {
                    self.own_id = value.player_id;
                }
                Some(Body::Welcome(_)) => {
                    return Err(io::Error::other("unexpected protocol version"));
                }
                Some(Body::LobbyState(value)) => self.lobby(packet.membership, value)?,
                Some(Body::WorldSnapshot(value)) if packet.membership == self.membership => {
                    self.snapshot(*value)?
                }
                Some(Body::LobbyError(error)) => return Err(io::Error::other(error.reason)),
                Some(Body::Disconnect(error)) => return Err(io::Error::other(error.reason)),
                _ => {}
            }
        }
        let interval = if self.tick == 0 {
            Duration::from_secs(1)
        } else {
            Duration::from_millis(50)
        };
        if self.last_send.elapsed() < interval {
            return Ok(());
        }
        self.last_send = Instant::now();
        self.sequence += 1;
        if self.tick != 0 {
            send(
                &mut self.socket,
                self.membership,
                Body::InputCommand(InputCommand {
                    sequence: self.sequence,
                    transition: self.transition,
                    horizontal: axis,
                    ..Default::default()
                }),
            )?;
        } else {
            send(
                &mut self.socket,
                self.membership,
                Body::Ping(wire::Ping {
                    nonce: self.sequence,
                }),
            )?;
        }
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

struct RoomView {
    movement: (i32, Instant),
    own_id: u64,
    players: BTreeMap<u64, PlayerState>,
    error: Option<String>,
    closed: bool,
}

struct RunningRoom {
    view: Arc<Mutex<RoomView>>,
    worker: Option<JoinHandle<()>>,
}

impl RunningRoom {
    fn start(address: &str, host: bool) -> Result<Self, BoxError> {
        let mut client = Client::connect(address, host)?;
        let view = Arc::new(Mutex::new(RoomView {
            movement: (0, Instant::now()),
            own_id: 0,
            players: BTreeMap::new(),
            error: None,
            closed: false,
        }));
        let output = Arc::clone(&view);
        let worker = std::thread::spawn(move || {
            loop {
                let (axis, time) = {
                    let state = output.lock().expect("room view");
                    if state.closed {
                        break;
                    }
                    state.movement
                };
                // A paused or hidden window stops refreshing input. The client
                // still services the connection and sends neutral intent.
                let axis = if time.elapsed() < Duration::from_millis(150) {
                    axis
                } else {
                    0
                };
                if let Err(error) = client.frame(axis) {
                    let mut state = output.lock().expect("room view");
                    state.error = Some(error.to_string());
                    state.players.clear();
                    break;
                }
                {
                    let mut state = output.lock().expect("room view");
                    state.own_id = client.own_id;
                    state.players.clone_from(&client.players);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Ok(Self {
            view,
            worker: Some(worker),
        })
    }
}

impl Drop for RunningRoom {
    fn drop(&mut self) {
        self.view.lock().expect("room view").closed = true;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn main() -> Result<(), BoxError> {
    let mut args = std::env::args().skip(1);
    let host = match args.next().as_deref() {
        Some("host") => true,
        Some("join") => false,
        _ => return Err("usage: two-player-room host|join [address]".into()),
    };
    let address = args.next().unwrap_or_else(|| "127.0.0.1:7777".into());
    let world = World::new();
    window::run(
        if host {
            "Two-player room | Host"
        } else {
            "Two-player room | Guest"
        },
        |_| RunningRoom::start(&address, host),
        |room, ctx| {
            let axis = i32::from(ctx.input().action("right").held)
                - i32::from(ctx.input().action("left").held);
            room.view.lock().expect("room view").movement = (axis, Instant::now());
        },
        move |renderer, room, ctx| {
            let (own_id, players, error) = {
                let view = room.view.lock().expect("room view");
                (view.own_id, view.players.clone(), view.error.clone())
            };
            // Render positions received from the server. Input only sends intent.
            let (width, height) = ctx.window().inner_size().into();
            let center = Vec2::new(width, height) * 0.5;
            let mut items: Vec<_> = players
                .values()
                .map(|player| {
                    UiItem::Panel(UiPanel {
                        rect: UiRect {
                            position: center + Vec2::new(player.x, -player.y) * 90.0,
                            size: Vec2::splat(22.0),
                        },
                        color: if player.id == own_id {
                            [0.30, 0.80, 1.0, 1.0]
                        } else {
                            [1.0, 0.55, 0.28, 1.0]
                        },
                    })
                })
                .collect();
            if let Some(error) = &error {
                items.push(UiItem::Text(game_engine::TextRun {
                    text: error,
                    position: Vec2::new(16.0, 16.0),
                    scale: 1.0,
                    color: [1.0; 4],
                }));
            } else if items.is_empty() {
                items.push(UiItem::Text(game_engine::TextRun {
                    text: "WAITING FOR TWO PLAYERS",
                    position: Vec2::new(16.0, 16.0),
                    scale: 2.0,
                    color: [1.0; 4],
                }));
            }
            renderer.render_sprites_with_ui(
                [0.03, 0.04, 0.07, 1.0],
                &world,
                &OrthographicCamera {
                    position: Vec2::ZERO,
                    height: 2.0,
                },
                &[],
                &UiFrame { items },
                UiResponse::default(),
            )
        },
    )
}
