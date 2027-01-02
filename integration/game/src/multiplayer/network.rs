use game_engine::{Reconnect, SessionWorker};
use std::{
    io,
    net::SocketAddr,
    path::Path,
    sync::Arc,
    sync::mpsc::{self, Receiver, SyncSender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use game_engine::{Aabb2, TcpConnection, Vec2};
use prost::Message;
use tokio::{
    net::TcpStream,
    sync::{mpsc as async_mpsc, oneshot, watch},
    time,
};

use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};

pub(crate) mod protocol {
    include!(concat!(env!("OUT_DIR"), "/game.network.v1.rs"));
}

use protocol::{
    Disconnect, EchoRequest, Hello, InputCommand, Packet, Ping, WorldSnapshot, packet::Body,
};

const VERSION: u32 = 12;
const RESUME_TOKEN_SIZE: usize = 32;
pub(crate) const TILE_COUNT: u8 = 4;
const INPUT_INTERVAL: Duration = Duration::from_millis(50);
const INPUT_MAX_AGE: Duration = Duration::from_millis(150);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
const PONG_TIMEOUT: Duration = Duration::from_secs(5);
const DISCONNECT_TIMEOUT: Duration = Duration::from_millis(250);
const ECHO: &[u8] = b"GameEngine network test";

pub(crate) enum NetworkEvent {
    Connected(u64),
    EchoReceived,
    RoundTrip(Duration),
    Zone(u64, protocol::ZoneEvent),
    LobbyError(u64, String),
}

#[derive(Debug, PartialEq)]
pub(crate) struct SceneGeometry {
    pub(crate) id: u32,
    pub(crate) exit: Aabb2,
    pub(crate) colliders: Vec<Aabb2>,
    pub(crate) player_half_extent: f32,
    pub(crate) tilemap: game_engine::Tilemap,
    pub(crate) crouched_half_height: f32,
    pub(crate) slopes: Vec<(Vec2, Vec2)>,
    pub(crate) zones: Vec<Aabb2>,
    pub(crate) platform_motion: Option<(Aabb2, f32)>,
    pub(crate) ladders: Vec<Aabb2>,
    pub(crate) practice_target: Option<Aabb2>,
}

impl SceneGeometry {
    pub(crate) fn from_scene(scene: &protocol::Scene) -> io::Result<Self> {
        let half_extent = scene.player_half_extent;
        if !half_extent.is_finite()
            || half_extent <= 0.0
            || !(half_extent * 2.0).is_finite()
            || scene.id == 0
            || !(1..=64).contains(&scene.static_colliders.len())
        {
            return Err(invalid("invalid server scene dimensions"));
        }
        let colliders = scene
            .static_colliders
            .iter()
            .map(decode_bounds)
            .collect::<io::Result<_>>()?;
        let map = scene
            .tilemap
            .as_ref()
            .ok_or_else(|| invalid("missing tilemap"))?;
        if !(1..=64).contains(&map.columns)
            || !(1..=64).contains(&map.rows)
            || !(1..=4).contains(&map.layers.len())
            || map.layers.iter().filter(|layer| layer.solid).count() != 1
        {
            return Err(invalid("invalid server tilemap dimensions or layers"));
        }
        let layers = map
            .layers
            .iter()
            .map(|layer| game_engine::TileLayer {
                order: layer.order,
                cells: layer.cells.clone(),
            })
            .collect();
        let tilemap = game_engine::Tilemap::new(
            Vec2::new(map.origin_x, map.origin_y),
            Vec2::splat(map.tile_size),
            map.columns,
            map.rows,
            TILE_COUNT,
            layers,
        )
        .map_err(io::Error::other)?;
        let crouched_half_height = scene.crouched_half_height;
        if !crouched_half_height.is_finite()
            || !(0.0..half_extent).contains(&crouched_half_height)
            || crouched_half_height == 0.0
            || scene.slopes.len() > 16
            || scene.zones.len() > 16
        {
            return Err(invalid("invalid advanced physics scene dimensions"));
        }
        let slopes = scene
            .slopes
            .iter()
            .map(|slope| {
                let start = Vec2::new(slope.left_x, slope.left_y);
                let end = Vec2::new(slope.right_x, slope.right_y);
                if start.is_finite() && end.is_finite() && start.x < end.x {
                    Ok((start, end))
                } else {
                    Err(invalid("invalid slope"))
                }
            })
            .collect::<io::Result<_>>()?;
        let mut zone_ids = std::collections::HashSet::new();
        let zones = scene
            .zones
            .iter()
            .map(|zone| {
                if zone.id == 0 || !zone_ids.insert(zone.id) {
                    return Err(invalid("invalid zone ID"));
                }
                decode_bounds(
                    zone.bounds
                        .as_ref()
                        .ok_or_else(|| invalid("missing zone bounds"))?,
                )
            })
            .collect::<io::Result<_>>()?;
        let platform_motion = scene
            .platform_origin
            .as_ref()
            .map(|origin| {
                if !scene.platform_travel.is_finite() {
                    return Err(invalid("invalid platform travel"));
                }
                Ok((decode_bounds(origin)?, scene.platform_travel))
            })
            .transpose()?;
        if scene.ladders.len() > 16 {
            return Err(invalid("too many ladders"));
        }
        let ladders = scene
            .ladders
            .iter()
            .map(decode_bounds)
            .collect::<io::Result<_>>()?;
        let practice_target = scene
            .practice_target
            .as_ref()
            .map(decode_bounds)
            .transpose()?;
        Ok(Self {
            id: scene.id,
            ladders,
            practice_target,
            platform_motion,
            tilemap,
            exit: decode_bounds(scene.exit.as_ref().ok_or_else(|| invalid("missing exit"))?)?,
            colliders,
            player_half_extent: half_extent,
            crouched_half_height,
            slopes,
            zones,
        })
    }
}

pub(crate) fn decode_bounds(bounds: &protocol::StaticCollider2d) -> io::Result<Aabb2> {
    let min = Vec2::new(bounds.min_x, bounds.min_y);
    let max = Vec2::new(bounds.max_x, bounds.max_y);
    if min.cmplt(max).all() {
        Aabb2::new(min, max).ok_or_else(|| invalid("invalid scene bounds"))
    } else {
        Err(invalid("invalid scene bounds"))
    }
}

#[cfg(test)]
pub(crate) fn test_tilemap() -> protocol::Tilemap {
    protocol::Tilemap {
        columns: 1,
        rows: 1,
        origin_y: 1.0,
        tile_size: 1.0,
        layers: vec![protocol::TileLayer {
            order: -1,
            cells: vec![1],
            solid: true,
        }],
        ..Default::default()
    }
}

#[derive(Clone)]
pub(crate) struct LobbyView {
    pub(crate) membership: u64,
    pub(crate) state: protocol::LobbyState,
}

#[derive(Clone)]
pub(crate) struct RoomSnapshot {
    pub(crate) received_at: Instant,
    pub(crate) membership: u64,
    pub(crate) state: WorldSnapshot,
}

#[derive(Clone)]
pub(crate) struct ServerTls {
    connector: TlsConnector,
    name: Option<ServerName<'static>>,
}

impl ServerTls {
    pub(crate) fn load(ca: &Path, name: Option<String>) -> io::Result<Self> {
        let name = name
            .map(ServerName::try_from)
            .transpose()
            .map_err(io::Error::other)?;
        let config = client_tls_config(ca)?;
        Ok(Self {
            connector: TlsConnector::from(Arc::new(config)),
            name,
        })
    }

    async fn connect(&self, address: SocketAddr) -> io::Result<TcpConnection> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        let name = self
            .name
            .clone()
            .unwrap_or_else(|| ServerName::from(address.ip()));
        Ok(TcpConnection::from_stream(
            self.connector.connect(name, stream).await?,
        ))
    }
}

fn client_tls_config(ca: &Path) -> io::Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(ca).map_err(io::Error::other)? {
        roots
            .add(certificate.map_err(io::Error::other)?)
            .map_err(io::Error::other)?;
    }
    if roots.is_empty() {
        return Err(invalid("TLS CA file contains no certificates"));
    }
    #[expect(deprecated, reason = "use the ring provider for the MinGW cross-build")]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(config)
}

#[derive(Clone)]
struct ResumeProfile {
    address: SocketAddr,
    tls: Option<ServerTls>,
    token: [u8; RESUME_TOKEN_SIZE],
}

#[derive(Clone)]
pub(crate) struct ResumeTicket(Reconnect<ResumeProfile>);

impl ResumeTicket {
    pub(crate) fn reconnect(&self) -> io::Result<(NetworkClient, JoinHandle<()>)> {
        self.0.connect(|profile| {
            NetworkClient::start_session(profile.address, profile.tls.clone(), Some(profile.token))
        })
    }
}

#[derive(Default)]
struct ResumeHandshake {
    token: Option<[u8; RESUME_TOKEN_SIZE]>,
    received: Option<watch::Sender<Option<[u8; RESUME_TOKEN_SIZE]>>>,
}

struct LobbyChannels {
    commands: async_mpsc::Receiver<(u64, protocol::LobbyCommand)>,
    view: watch::Sender<Option<LobbyView>>,
    resume: ResumeHandshake,
}

pub(crate) struct NetworkClient {
    address: SocketAddr,
    tls: Option<ServerTls>,
    resume_token: watch::Receiver<Option<[u8; RESUME_TOKEN_SIZE]>>,
    pub(crate) events: Receiver<NetworkEvent>,
    pub(crate) worker: SessionWorker,
    input: watch::Sender<Option<(u64, InputCommand, Instant)>>,
    pub(crate) snapshots: watch::Receiver<Option<RoomSnapshot>>,
    pub(crate) lobby: watch::Receiver<Option<LobbyView>>,
    lobby_commands: async_mpsc::Sender<(u64, protocol::LobbyCommand)>,
}

impl NetworkClient {
    #[cfg(test)]
    pub(crate) fn start(address: SocketAddr) -> io::Result<(Self, JoinHandle<()>)> {
        Self::start_with_tls(address, None)
    }

    pub(crate) fn start_with_tls(
        address: SocketAddr,
        tls: Option<ServerTls>,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        Self::start_session(address, tls, None)
    }

    fn start_session(
        address: SocketAddr,
        tls: Option<ServerTls>,
        token: Option<[u8; RESUME_TOKEN_SIZE]>,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        let (events_tx, events) = mpsc::sync_channel(128);
        let (input, input_rx) = watch::channel(None);
        let (snapshots_tx, snapshots) = watch::channel(None);
        let (lobby_view, lobby) = watch::channel(None);
        let (lobby_commands, commands) = async_mpsc::channel(16);
        let (received, resume_token) = watch::channel(None);
        let lobby_channels = LobbyChannels {
            commands,
            view: lobby_view,
            resume: ResumeHandshake {
                token,
                received: (tls.is_some() || address.ip().is_loopback()).then_some(received),
            },
        };
        let worker_tls = tls.clone();
        let (session, worker) = SessionWorker::spawn("example-network", move |stop| {
            run(
                (address, worker_tls),
                events_tx,
                stop,
                input_rx,
                snapshots_tx,
                lobby_channels,
            )
        })?;
        Ok((
            Self {
                address,
                tls,
                resume_token,
                events,
                worker: session,
                input,
                snapshots,
                lobby,
                lobby_commands,
            },
            worker,
        ))
    }

    pub(crate) fn resume_ticket(&self) -> Option<ResumeTicket> {
        Some(ResumeTicket(Reconnect::new(ResumeProfile {
            address: self.address,
            tls: self.tls.clone(),
            token: (*self.resume_token.borrow())?,
        })))
    }

    pub(crate) fn lobby_command(&self, membership: u64, command: protocol::LobbyCommand) -> bool {
        self.lobby_commands.try_send((membership, command)).is_ok()
    }

    pub(crate) fn set_input(&self, membership: u64, command: InputCommand) {
        self.input
            .send_replace(Some((membership, command, Instant::now())));
    }
}

async fn run(
    endpoint: (SocketAddr, Option<ServerTls>),
    events: SyncSender<NetworkEvent>,
    mut stop: oneshot::Receiver<()>,
    input: watch::Receiver<Option<(u64, InputCommand, Instant)>>,
    snapshots: watch::Sender<Option<RoomSnapshot>>,
    lobby: LobbyChannels,
) -> io::Result<()> {
    let (address, tls) = endpoint;
    let connect = async {
        if let Some(tls) = tls {
            tls.connect(address).await
        } else {
            TcpConnection::connect(address).await
        }
    };
    let mut connection = tokio::select! {
        biased;
        _ = &mut stop => return Ok(()),
        result = time::timeout(HANDSHAKE_TIMEOUT, connect) => result??,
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
        result = session(&mut connection, events, input, snapshots, lobby, HEARTBEAT_INTERVAL, PONG_TIMEOUT) => result,
    }
}

async fn session(
    connection: &mut TcpConnection,
    events: SyncSender<NetworkEvent>,
    input: watch::Receiver<Option<(u64, InputCommand, Instant)>>,
    snapshots: watch::Sender<Option<RoomSnapshot>>,
    mut lobby: LobbyChannels,
    interval: Duration,
    pong_timeout: Duration,
) -> io::Result<()> {
    let player_id = time::timeout(HANDSHAKE_TIMEOUT, async {
        send(
            connection,
            Body::Hello(Hello {
                protocol_version: VERSION,
                resume_token: lobby
                    .resume
                    .token
                    .map_or_else(Vec::new, |token| token.to_vec()),
            }),
        )
        .await?;
        match receive(connection).await? {
            Body::Welcome(welcome)
                if welcome.protocol_version == VERSION && welcome.player_id != 0 =>
            {
                if let Some(received) = &lobby.resume.received {
                    let token = if welcome.resume_token.is_empty() {
                        None
                    } else {
                        Some(
                            welcome
                                .resume_token
                                .try_into()
                                .map_err(|_| invalid("invalid reconnect credential"))?,
                        )
                    };
                    received.send_replace(token);
                }
                Ok(welcome.player_id)
            }
            _ => Err(invalid(
                "expected Welcome with compatible protocol and player ID",
            )),
        }
    })
    .await??;
    let _ = events.try_send(NetworkEvent::Connected(player_id));

    time::timeout(
        HANDSHAKE_TIMEOUT,
        send(
            connection,
            Body::EchoRequest(EchoRequest {
                payload: ECHO.into(),
            }),
        ),
    )
    .await??;
    let echo_deadline = time::Instant::now() + HANDSHAKE_TIMEOUT;
    let mut echo_pending = true;
    let mut lobby_received = false;
    let mut resume_pending = lobby.resume.token.is_some();
    let mut nonce = 0_u64;
    let mut assembler = SnapshotAssembler::default();
    let mut transition = 0;
    let mut membership = 0;
    let mut playing = false;
    let mut pending = None;
    let mut heartbeat = time::interval(interval);
    let mut input_timer = time::interval(INPUT_INTERVAL);
    heartbeat.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    input_timer.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    loop {
        let pong_deadline = pending
            .map(|(deadline, _)| deadline)
            .unwrap_or(echo_deadline);
        tokio::select! {
            _ = time::sleep_until(echo_deadline), if echo_pending => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "server echo timed out"));
            }
            _ = time::sleep_until(echo_deadline), if !lobby_received || resume_pending => {
                let reason = if lobby_received {
                    "resumed world snapshot timed out"
                } else {
                    "server lobby state timed out"
                };
                return Err(io::Error::new(io::ErrorKind::TimedOut, reason));
            }
            _ = time::sleep_until(pong_deadline), if pending.is_some() => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "server heartbeat timed out"));
            }
            _ = heartbeat.tick(), if pending.is_none() => {
                nonce = nonce.wrapping_add(1);
                let sent = Instant::now();
                let deadline = time::Instant::now() + pong_timeout;
                time::timeout_at(deadline, send(connection, Body::Ping(Ping { nonce }))).await??;
                pending = Some((deadline, sent));
            }
            Some((epoch, command)) = lobby.commands.recv() => {
                if epoch == membership {
                    time::timeout(pong_timeout, send_tagged(connection, epoch, Body::LobbyCommand(command))).await??;
                }
            }
            _ = input_timer.tick(), if playing && !echo_pending => {
                let command = input.borrow()
                    .filter(|(epoch, cmd, observed)| *epoch == membership && cmd.transition == transition && observed.elapsed() < INPUT_MAX_AGE)
                    .map_or(InputCommand { transition, ..Default::default() }, |(_, command, _)| command);
                let deadline = pending.map_or_else(
                    || time::Instant::now() + pong_timeout,
                    |(deadline, _)| deadline,
                );
                time::timeout_at(deadline, send_tagged(connection, membership, Body::InputCommand(command))).await??;
            }
            result = receive_tagged(connection) => match result? {
                (_, Body::EchoResponse(response)) if echo_pending && response.payload == ECHO => {
                    echo_pending = false;
                    let _ = events.try_send(NetworkEvent::EchoReceived);
                }
                (_, Body::Pong(pong)) if pong.nonce == nonce && pending.is_some() => {
                    if let Some((_, sent)) = pending.take() {
                        let _ = events.try_send(NetworkEvent::RoundTrip(sent.elapsed()));
                    }
                }
                (epoch, Body::LobbyState(state)) if epoch >= membership => {
                    let is_playing = state.room_id != 0 && state.playing;
                    if epoch != membership || playing != is_playing {
                        assembler = SnapshotAssembler::default();
                        snapshots.send_replace(None);
                        transition = 0;
                        membership = epoch;
                        playing = is_playing;
                    }
                    lobby_received = true;
                    lobby.view.send_replace(Some(LobbyView { membership, state }));
                }
                (epoch, Body::LobbyError(error)) if epoch == membership => {
                    let _ = events.try_send(NetworkEvent::LobbyError(epoch, error.reason));
                }
                (epoch, Body::ZoneEvent(event)) if playing && epoch == membership => enqueue_zone(&events, epoch, event)?,
                (epoch, Body::WorldSnapshot(snapshot)) if playing && epoch == membership => match assembler.apply(*snapshot)? {
                    SnapshotUpdate::Applied => {
                        resume_pending = false;
                        let snapshot = assembler.latest.as_ref().expect("applied snapshot");
                        transition = snapshot.transition;
                        snapshots.send_replace(Some(RoomSnapshot { received_at: Instant::now(), membership, state: snapshot.clone() }));
                    }
                    SnapshotUpdate::RequestFull => {
                        time::timeout(
                            pong_timeout,
                            send_tagged(connection, membership, Body::Resync(protocol::Resync {})),
                        ).await??;
                    }
                    SnapshotUpdate::Ignored => {}
                },
                (epoch, Body::LobbyState(_) | Body::LobbyError(_) | Body::WorldSnapshot(_) | Body::ZoneEvent(_))
                    if epoch < membership => {}
                _ => return Err(invalid("unexpected server message")),
            }
        }
    }
}

#[derive(Default)]
struct SnapshotAssembler {
    latest: Option<WorldSnapshot>,
    waiting_for_full: bool,
}

enum SnapshotUpdate {
    Applied,
    RequestFull,
    Ignored,
}

impl SnapshotAssembler {
    fn apply(&mut self, mut update: WorldSnapshot) -> io::Result<SnapshotUpdate> {
        if self
            .latest
            .as_ref()
            .is_some_and(|last| update.tick <= last.tick || update.transition < last.transition)
        {
            return Ok(SnapshotUpdate::Ignored);
        }
        if update.baseline_tick != 0 {
            if self.waiting_for_full {
                return Ok(SnapshotUpdate::Ignored);
            }
            let Some(baseline) = self.latest.as_ref().filter(|last| {
                last.tick == update.baseline_tick && last.transition == update.transition
            }) else {
                self.waiting_for_full = true;
                return Ok(SnapshotUpdate::RequestFull);
            };
            merge_snapshot_delta(&mut update, baseline)?;
        } else if update.scene.is_none() {
            return Err(invalid("full snapshot missing scene geometry"));
        }
        if update.players.len() > 16
            || update.platforms.len() > 16
            || update.players.iter().any(|player| player.id == 0)
            || update.players.iter().enumerate().any(|(i, player)| {
                update.players[..i]
                    .iter()
                    .any(|other| other.id == player.id)
            })
        {
            return Err(invalid("invalid reconstructed entities"));
        }
        self.waiting_for_full = false;
        update.baseline_tick = 0;
        update.removed_players.clear();
        update.removed_platforms.clear();
        self.latest = Some(update);
        Ok(SnapshotUpdate::Applied)
    }
}

fn merge_snapshot_delta(update: &mut WorldSnapshot, baseline: &WorldSnapshot) -> io::Result<()> {
    if update.scene.is_some() {
        return Err(invalid("delta contains scene geometry"));
    }
    update.scene.clone_from(&baseline.scene);

    let mut players = baseline.players.clone();
    players.retain(|p| {
        !update.removed_players.contains(&p.id)
            && !update.players.iter().any(|change| change.id == p.id)
    });
    players.append(&mut update.players);
    update.players = players;

    let mut platforms = baseline.platforms.clone();
    platforms.retain(|p| {
        !update.removed_platforms.contains(&p.id)
            && !update.platforms.iter().any(|change| change.id == p.id)
    });
    platforms.append(&mut update.platforms);
    update.platforms = platforms;
    Ok(())
}

fn enqueue_zone(
    events: &SyncSender<NetworkEvent>,
    membership: u64,
    event: protocol::ZoneEvent,
) -> io::Result<()> {
    events
        .try_send(NetworkEvent::Zone(membership, event))
        .map_err(|error| {
            io::Error::other(match error {
                mpsc::TrySendError::Full(_) => "zone event queue overflow",
                mpsc::TrySendError::Disconnected(_) => "zone event receiver closed",
            })
        })
}

async fn send(connection: &mut TcpConnection, body: Body) -> io::Result<()> {
    send_tagged(connection, 0, body).await
}

async fn send_tagged(
    connection: &mut TcpConnection,
    membership: u64,
    body: Body,
) -> io::Result<()> {
    connection
        .send(
            Packet {
                membership,
                body: Some(body),
            }
            .encode_to_vec(),
        )
        .await
}

async fn receive(connection: &mut TcpConnection) -> io::Result<Body> {
    receive_tagged(connection).await.map(|(_, body)| body)
}

async fn receive_tagged(connection: &mut TcpConnection) -> io::Result<(u64, Body)> {
    let payload = connection
        .recv()
        .await?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "server closed connection"))?;
    decode_packet(&payload)
}

fn decode_packet(payload: &[u8]) -> io::Result<(u64, Body)> {
    let packet = Packet::decode(payload)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let body = packet.body.ok_or_else(|| invalid("missing message body"))?;
    if let Body::Disconnect(message) = body {
        Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            format!("server disconnected: {}", message.reason),
        ))
    } else {
        Ok((packet.membership, body))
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

    #[test]
    fn delta_requires_its_baseline_and_requests_resync_once() {
        let mut assembler = SnapshotAssembler::default();
        let full = WorldSnapshot {
            tick: 1,
            scene: Some(protocol::Scene {
                id: 1,
                ..Default::default()
            }),
            players: vec![protocol::PlayerState {
                id: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(matches!(
            assembler.apply(full).unwrap(),
            SnapshotUpdate::Applied
        ));
        let delta = WorldSnapshot {
            tick: 3,
            baseline_tick: 1,
            removed_players: vec![1],
            players: vec![protocol::PlayerState {
                id: 2,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(matches!(
            assembler.apply(delta).unwrap(),
            SnapshotUpdate::Applied
        ));
        let applied = assembler.latest.as_ref().unwrap();
        assert_eq!(applied.scene.as_ref().unwrap().id, 1);
        assert_eq!(applied.players.len(), 1);
        assert_eq!(applied.players[0].id, 2);

        let missing = WorldSnapshot {
            tick: 5,
            baseline_tick: 4,
            ..Default::default()
        };
        assert!(matches!(
            assembler.apply(missing.clone()).unwrap(),
            SnapshotUpdate::RequestFull
        ));
        assert!(matches!(
            assembler.apply(missing).unwrap(),
            SnapshotUpdate::Ignored
        ));
        assert_eq!(assembler.latest.as_ref().unwrap().tick, 3);

        let recovered = WorldSnapshot {
            tick: 6,
            transition: 1,
            scene: Some(protocol::Scene {
                id: 2,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            assembler.apply(recovered).unwrap(),
            SnapshotUpdate::Applied
        ));
        assert_eq!(assembler.latest.unwrap().scene.unwrap().id, 2);
    }

    #[test]
    fn zone_events_survive_snapshot_coalescing_and_report_queue_overflow() {
        let (sender, receiver) = mpsc::sync_channel(2);
        let mut assembler = SnapshotAssembler::default();
        for tick in 1..=2 {
            enqueue_zone(
                &sender,
                0,
                protocol::ZoneEvent {
                    sequence: tick,
                    ..Default::default()
                },
            )
            .unwrap();
            assembler
                .apply(WorldSnapshot {
                    tick,
                    scene: Some(protocol::Scene {
                        id: 1,
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .unwrap();
        }
        let error = enqueue_zone(
            &sender,
            0,
            protocol::ZoneEvent {
                sequence: 3,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "zone event queue overflow");
        assert_eq!(assembler.latest.unwrap().tick, 2);
        for sequence in 1..=2 {
            assert!(
                matches!(receiver.try_recv().unwrap(), NetworkEvent::Zone(0, event) if event.sequence == sequence)
            );
        }
    }

    #[test]
    fn scene_geometry_rejects_invalid_size_bounds_and_count() {
        let bounds = protocol::StaticCollider2d {
            min_x: -1.0,
            min_y: -0.5,
            max_x: 1.0,
            max_y: 0.0,
        };
        let mut scene = protocol::Scene {
            id: 1,
            exit: Some(bounds),
            player_half_extent: 0.14,
            crouched_half_height: 0.075,
            static_colliders: vec![bounds],
            tilemap: Some(test_tilemap()),
            ..Default::default()
        };
        assert_eq!(
            SceneGeometry::from_scene(&scene).unwrap().colliders.len(),
            1
        );
        scene.tilemap.as_mut().unwrap().layers[0].cells.push(1);
        assert!(SceneGeometry::from_scene(&scene).is_err());
        scene.tilemap = Some(test_tilemap());
        scene.player_half_extent = f32::NAN;
        assert!(SceneGeometry::from_scene(&scene).is_err());
        scene.player_half_extent = 0.14;
        scene.static_colliders[0].max_x = -2.0;
        assert!(SceneGeometry::from_scene(&scene).is_err());
        scene.static_colliders = vec![bounds; 65];
        assert!(SceneGeometry::from_scene(&scene).is_err());
    }

    async fn read_body(peer: &mut TcpStream) -> Body {
        let length = peer.read_u32().await.unwrap();
        let mut payload = vec![0; length as usize];
        peer.read_exact(&mut payload).await.unwrap();
        Packet::decode(payload.as_slice()).unwrap().body.unwrap()
    }

    async fn write_body(peer: &mut TcpStream, body: Body) {
        let payload = Packet {
            body: Some(body),
            membership: 0,
        }
        .encode_to_vec();
        peer.write_u32(payload.len() as u32).await.unwrap();
        peer.write_all(&payload).await.unwrap();
    }

    async fn assert_handshake_timeout(resuming: bool, reason: &str) {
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
                    player_id: 1,
                    resume_token: Vec::new(),
                }),
            )
            .await;
            if resuming {
                write_body(
                    &mut peer,
                    Body::LobbyState(protocol::LobbyState {
                        room_id: 1,
                        playing: true,
                        ..Default::default()
                    }),
                )
                .await;
            }
            loop {
                match read_body(&mut peer).await {
                    Body::EchoRequest(request) => {
                        write_body(
                            &mut peer,
                            Body::EchoResponse(protocol::EchoResponse {
                                payload: request.payload,
                            }),
                        )
                        .await
                    }
                    Body::Ping(ping) => {
                        write_body(&mut peer, Body::Pong(protocol::Pong { nonce: ping.nonce }))
                            .await
                    }
                    Body::InputCommand(_) if resuming => {}
                    _ => panic!("unexpected message during the handshake"),
                }
            }
        };
        let result = tokio::select! {
            result = session(
                &mut connection,
                events,
                watch::channel(None).1,
                watch::channel(None).0,
                LobbyChannels {
                    commands: async_mpsc::channel(1).1,
                    view: watch::channel(None).0,
                    resume: ResumeHandshake {
                        token: resuming.then_some([1; RESUME_TOKEN_SIZE]),
                        ..ResumeHandshake::default()
                    },
                },
                HEARTBEAT_INTERVAL,
                Duration::from_secs(2),
            ) => result,
            _ = fake_server => unreachable!(),
            _ = time::sleep(HANDSHAKE_TIMEOUT + Duration::from_secs(1)) => panic!("missing handshake timeout"),
        };
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(error.to_string(), reason);
    }

    #[tokio::test]
    async fn missing_lobby_state_times_out_even_with_working_heartbeat() {
        assert_handshake_timeout(false, "server lobby state timed out").await;
    }

    #[tokio::test]
    async fn resumed_session_requires_a_world_snapshot() {
        assert_handshake_timeout(true, "resumed world snapshot timed out").await;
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
                    player_id: 1,
                    resume_token: Vec::new(),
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
            loop {
                if matches!(read_body(&mut peer).await, Body::Ping(_)) {
                    break;
                }
            }
        };
        let (result, ()) = time::timeout(HANDSHAKE_TIMEOUT, async {
            tokio::join!(
                session(
                    &mut connection,
                    events,
                    watch::channel(None).1,
                    watch::channel(None).0,
                    LobbyChannels {
                        commands: async_mpsc::channel(1).1,
                        view: watch::channel(None).0,
                        resume: ResumeHandshake::default(),
                    },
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

    struct TestSaveDir(std::path::PathBuf);

    impl TestSaveDir {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let name = format!(
                "game-engine-saves-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            );
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir(&dir).expect("create isolated save directory");
            Self(dir)
        }
    }

    impl Drop for TestSaveDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct TestServer(Child, Option<TestSaveDir>);

    impl Drop for TestServer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn launch_server(binary: std::ffi::OsString) -> (TestServer, SocketAddr) {
        let save_dir = TestSaveDir::new();
        let (mut server, address) = launch_server_using_saves(binary, &save_dir.0);
        server.1 = Some(save_dir);
        (server, address)
    }

    fn launch_server_using_saves(
        binary: std::ffi::OsString,
        save_dir: &std::path::Path,
    ) -> (TestServer, SocketAddr) {
        let mut server = TestServer(
            Command::new(binary)
                .args(["-listen", "127.0.0.1:0", "-save-dir"])
                .arg(save_dir)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
            None,
        );
        let stdout = server.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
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

    async fn wait_for_snapshot(
        client: &mut NetworkClient,
        predicate: impl Fn(&WorldSnapshot) -> bool,
    ) -> WorldSnapshot {
        time::timeout(HANDSHAKE_TIMEOUT, async {
            loop {
                client.snapshots.changed().await.unwrap();
                if let Some(snapshot) = client.snapshots.borrow_and_update().as_ref()
                    && predicate(&snapshot.state)
                {
                    return snapshot.state.clone();
                }
            }
        })
        .await
        .expect("expected world snapshot")
    }

    async fn drive_until(
        client: &mut NetworkClient,
        command: InputCommand,
        predicate: impl Fn(&WorldSnapshot) -> bool,
    ) -> WorldSnapshot {
        let input = client.input.clone();
        let membership = client.lobby.borrow().as_ref().unwrap().membership;
        tokio::select! {
            snapshot = wait_for_snapshot(client, predicate) => snapshot,
            _ = async {
                loop {
                    input.send_replace(Some((membership, command, Instant::now())));
                    time::sleep(INPUT_INTERVAL).await;
                }
            } => unreachable!(),
        }
    }

    async fn wait_for_lobby(
        client: &NetworkClient,
        predicate: impl Fn(&LobbyView) -> bool,
    ) -> LobbyView {
        let mut view = client.lobby.clone();
        let state = time::timeout(
            HANDSHAKE_TIMEOUT,
            view.wait_for(|state| state.as_ref().is_some_and(&predicate)),
        )
        .await
        .expect("expected lobby state")
        .unwrap()
        .clone();
        state.unwrap()
    }

    async fn send_lobby(
        client: &NetworkClient,
        action: protocol::lobby_command::Action,
        room_id: u64,
    ) {
        let view = wait_for_lobby(client, |_| true).await;
        assert!(client.lobby_command(
            view.membership,
            protocol::LobbyCommand {
                action: action as i32,
                room_id,
                character: 1,
                ready: true,
                ..Default::default()
            }
        ));
    }

    async fn create_room(host: &NetworkClient) -> u64 {
        send_lobby(host, protocol::lobby_command::Action::Create, 0).await;
        wait_for_lobby(host, |view| view.state.room_id != 0)
            .await
            .state
            .room_id
    }

    async fn start_room(host: &NetworkClient, guest: Option<&NetworkClient>) {
        use protocol::lobby_command::Action;
        for player in std::iter::once(host).chain(guest) {
            send_lobby(player, Action::Ready, 0).await;
        }
        wait_for_lobby(host, |view| {
            view.state.members.iter().all(|member| member.ready)
        })
        .await;
        send_lobby(host, Action::Start, 0).await;
        wait_for_lobby(host, |view| view.state.playing).await;
    }

    async fn join_room(client: &NetworkClient, room: u64) -> LobbyView {
        send_lobby(client, protocol::lobby_command::Action::Join, room).await;
        wait_for_lobby(client, |view| view.state.room_id == room).await
    }

    fn connected_id(client: &NetworkClient) -> u64 {
        match client.events.recv_timeout(HANDSHAKE_TIMEOUT).unwrap() {
            NetworkEvent::Connected(id) => id,
            _ => panic!("missing connection event"),
        }
    }

    fn player_motion(snapshot: &WorldSnapshot, id: u64) -> Option<protocol::PlayerMotion> {
        snapshot
            .players
            .iter()
            .find(|player| player.id == id)
            .and_then(|player| protocol::PlayerMotion::try_from(player.motion).ok())
    }

    fn position(snapshot: &WorldSnapshot, id: u64) -> Option<(f32, f32)> {
        snapshot
            .players
            .iter()
            .find(|player| player.id == id)
            .map(|p| (p.x, p.y))
    }

    #[tokio::test]
    #[ignore = "requires a Go server binary at GAME_SERVER_BIN"]
    async fn combat_prediction_matches_server_and_second_client() {
        use crate::multiplayer::prediction::Prediction;

        let binary = std::env::var_os("GAME_SERVER_BIN").expect("set GAME_SERVER_BIN");
        let (_server, address) = launch_server(binary);
        let (mut host, _host_worker) = NetworkClient::start(address).unwrap();
        let host_id = connected_id(&host);
        let room = create_room(&host).await;
        let (mut guest, _guest_worker) = NetworkClient::start(address).unwrap();
        connected_id(&guest);
        join_room(&guest, room).await;
        start_room(&host, Some(&guest)).await;

        let initial = wait_for_snapshot(&mut host, |snapshot| snapshot.scene.is_some()).await;
        let geometry = SceneGeometry::from_scene(initial.scene.as_ref().unwrap()).unwrap();
        let target = geometry.practice_target.unwrap();
        drive_until(
            &mut host,
            InputCommand {
                horizontal: 1,
                ..Default::default()
            },
            |snapshot| {
                position(snapshot, host_id)
                    .is_some_and(|(x, y)| x > target.min().x - 0.40 && y < target.max().y + 0.09)
            },
        )
        .await;
        let ready = drive_until(
            &mut host,
            InputCommand {
                sequence: 1,
                ..Default::default()
            },
            |snapshot| {
                snapshot
                    .prediction
                    .as_ref()
                    .is_some_and(|state| state.acknowledged_input == 1)
            },
        )
        .await;
        let baseline = ready.prediction.unwrap();
        assert_eq!(baseline.target_health, 3);
        let attack = InputCommand {
            sequence: 2,
            attack_sequence: 1,
            transition: ready.transition,
            ..Default::default()
        };
        let mut prediction = Prediction::default();
        prediction.reconcile(baseline, &geometry);
        prediction.push(attack, &geometry);
        let expected = prediction.practice_target().unwrap();
        assert_eq!(expected.1, 2);

        let confirmed = drive_until(&mut host, attack, |snapshot| {
            snapshot
                .prediction
                .as_ref()
                .is_some_and(|state| state.acknowledged_attack == 1)
        })
        .await
        .prediction
        .unwrap();
        assert_eq!((confirmed.target_offset, confirmed.target_health), expected);
        let remote = wait_for_snapshot(&mut guest, |snapshot| {
            snapshot
                .prediction
                .as_ref()
                .is_some_and(|state| state.target_health == 2)
        })
        .await
        .prediction
        .unwrap();
        assert_eq!(remote.target_offset, expected.0);
        assert_eq!(remote.acknowledged_attack, 0);

        let repeated = drive_until(
            &mut host,
            InputCommand {
                sequence: 3,
                ..attack
            },
            |snapshot| {
                snapshot.prediction.as_ref().is_some_and(|state| {
                    state.acknowledged_input == 3
                        && state.scene_tick > confirmed.target_invulnerable_until
                })
            },
        )
        .await
        .prediction
        .unwrap();
        assert_eq!((repeated.target_offset, repeated.target_health), expected);
        assert_eq!(repeated.acknowledged_attack, 1);
    }

    #[tokio::test]
    #[ignore = "requires a Go server binary at GAME_SERVER_BIN"]
    async fn rust_and_go_exchange_protobuf_save_and_restore() {
        use protocol::lobby_command::Action;

        let binary = std::env::var_os("GAME_SERVER_BIN").expect("set GAME_SERVER_BIN");
        let save_dir = TestSaveDir::new();
        let (server, address) = launch_server_using_saves(binary.clone(), &save_dir.0);
        let (mut host, host_worker) = NetworkClient::start(address).unwrap();
        let first = connected_id(&host);
        let room = create_room(&host).await;
        let (mut guest, guest_worker) = NetworkClient::start(address).unwrap();
        let second = connected_id(&guest);
        join_room(&guest, room).await;
        start_room(&host, Some(&guest)).await;
        let code = wait_for_lobby(&host, |lobby| !lobby.state.save_code.is_empty())
            .await
            .state
            .save_code;
        assert_eq!(code.len(), 32);
        assert!(
            wait_for_lobby(&guest, |lobby| lobby.state.playing)
                .await
                .state
                .save_code
                .is_empty()
        );
        let initial =
            wait_for_snapshot(&mut host, |snapshot| position(snapshot, first).is_some()).await;
        let scene = SceneGeometry::from_scene(initial.scene.as_ref().unwrap()).unwrap();
        let floor = scene.colliders[0].max().y + scene.player_half_extent;
        let platform = scene.colliders[3];
        let takeoff = platform.min().x - scene.player_half_extent - 0.19;
        let mut command = InputCommand {
            horizontal: 1,
            ..Default::default()
        };
        drive_until(&mut host, command, |snapshot| {
            position(snapshot, first).is_some_and(|(x, y)| x >= takeoff && (y - floor).abs() < 1e-5)
        })
        .await;
        command.horizontal = 0;
        command.jump_sequence = 1;
        drive_until(&mut host, command, |snapshot| {
            player_motion(snapshot, first) == Some(protocol::PlayerMotion::Jump)
                && position(snapshot, first)
                    .is_some_and(|(_, y)| y > platform.max().y + scene.player_half_extent)
        })
        .await;
        command.horizontal = 1;
        let exit_center = (scene.exit.min().x + scene.exit.max().x) * 0.5;
        let over_exit = drive_until(&mut host, command, |snapshot| {
            snapshot.transition > 0
                || position(snapshot, first).is_some_and(|(x, _)| x >= exit_center)
        })
        .await;
        command.horizontal = 0;
        let next = if over_exit.transition > 0 {
            over_exit
        } else {
            drive_until(&mut host, command, |snapshot| snapshot.transition > 0).await
        };
        let level = next.scene.unwrap().id;
        assert_eq!(level, 2);
        let other = wait_for_snapshot(&mut guest, |snapshot| {
            snapshot
                .scene
                .as_ref()
                .is_some_and(|scene| scene.id == level)
        })
        .await;
        assert!(position(&other, first).is_some() && position(&other, second).is_some());

        // Stagger the players who start in the same column so that the host
        // has room to jump beside the platform before steering into the zone.
        let mut command = InputCommand {
            horizontal: -1,
            transition: 1,
            ..Default::default()
        };
        drive_until(&mut guest, command, |snapshot| {
            position(snapshot, second).is_some_and(|(x, _)| x <= 0.62)
        })
        .await;
        guest.set_input(
            guest.lobby.borrow().as_ref().unwrap().membership,
            InputCommand {
                transition: 1,
                ..Default::default()
            },
        );
        wait_for_snapshot(&mut host, |snapshot| {
            player_motion(snapshot, first) == Some(protocol::PlayerMotion::Idle)
        })
        .await;
        command.horizontal = 0;
        command.jump_sequence = 1;
        drive_until(&mut host, command, |snapshot| {
            position(snapshot, first).is_some_and(|(_, y)| y > -0.07)
        })
        .await;
        command.horizontal = -1;
        drive_until(&mut host, command, |snapshot| {
            snapshot
                .prediction
                .as_ref()
                .is_some_and(|state| state.in_zone)
        })
        .await;
        host.set_input(
            host.lobby.borrow().as_ref().unwrap().membership,
            InputCommand {
                transition: 1,
                jump_sequence: 1,
                ..Default::default()
            },
        );
        let fell_and_respawned = |snapshot: &WorldSnapshot| {
            snapshot
                .players
                .iter()
                .any(|player| player.id == second && player.respawn_epoch > 0)
        };
        let respawned = drive_until(
            &mut guest,
            InputCommand {
                horizontal: -1,
                crouch: true,
                transition: 1,
                ..Default::default()
            },
            fell_and_respawned,
        )
        .await;
        assert_eq!(respawned.transition, 1);
        assert!(position(&respawned, second).is_some_and(|(x, _)| x > 0.7));
        guest.set_input(
            guest.lobby.borrow().as_ref().unwrap().membership,
            InputCommand {
                transition: 1,
                ..Default::default()
            },
        );
        wait_for_snapshot(&mut host, fell_and_respawned).await;

        // The checkpoint save is written asynchronously. Wait for its durable
        // replacement so killing the server here tests restoration, not shutdown.
        time::timeout(HANDSHAKE_TIMEOUT, async {
            loop {
                let written = std::fs::read_dir(&save_dir.0)
                    .unwrap()
                    .filter_map(Result::ok)
                    .filter(|entry| {
                        entry
                            .path()
                            .extension()
                            .is_some_and(|suffix| suffix == "json")
                    })
                    .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
                    .any(|data| {
                        let compact: String = data.chars().filter(|c| !c.is_whitespace()).collect();
                        compact.contains(r#""level":2"#) && compact.contains(r#""checkpoint":1"#)
                    });
                if written {
                    break;
                }
                time::sleep(INPUT_INTERVAL).await;
            }
        })
        .await
        .expect("server saves the checkpoint before restart");

        drop(server);
        drop(host);
        drop(guest);
        host_worker.join().unwrap();
        guest_worker.join().unwrap();

        let (_server, address) = launch_server_using_saves(binary, &save_dir.0);
        let (mut host, host_worker) = NetworkClient::start(address).unwrap();
        let first = connected_id(&host);
        let lobby = wait_for_lobby(&host, |_| true).await;
        assert!(host.lobby_command(
            lobby.membership,
            protocol::LobbyCommand {
                action: Action::Restore as i32,
                save_code: code,
                ..Default::default()
            }
        ));
        let view = wait_for_lobby(&host, |lobby| lobby.state.room_id != 0).await;
        assert!(!view.state.playing);
        let (mut guest, guest_worker) = NetworkClient::start(address).unwrap();
        let second = connected_id(&guest);
        join_room(&guest, view.state.room_id).await;
        start_room(&host, Some(&guest)).await;
        for player in [&mut host, &mut guest] {
            let saved = wait_for_snapshot(player, |snapshot| {
                position(snapshot, first).is_some() && position(snapshot, second).is_some()
            })
            .await;
            assert_eq!(saved.scene.as_ref().unwrap().id, level);
            assert!(
                [first, second].into_iter().any(|id| {
                    position(&saved, id).is_some_and(|(x, _)| (x - 0.9).abs() < 1e-5)
                })
            );
        }
        drop(host);
        drop(guest);
        host_worker.join().unwrap();
        guest_worker.join().unwrap();
    }

    #[derive(Default)]
    struct ProxyStats {
        dropped_delta: std::sync::atomic::AtomicBool,
        requested_resync: std::sync::atomic::AtomicBool,
    }

    async fn relay_with_jitter(
        mut reader: impl tokio::io::AsyncRead + Unpin,
        mut writer: impl tokio::io::AsyncWrite + Unpin,
        stats: &ProxyStats,
        toward_server: bool,
    ) -> io::Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let mut frame_index = 0;
        loop {
            let length = reader.read_u32().await?;
            let mut payload = vec![0; length as usize];
            reader.read_exact(&mut payload).await?;
            match Packet::decode(payload.as_slice()).unwrap().body {
                Some(Body::WorldSnapshot(snapshot))
                    if !toward_server
                        && snapshot.baseline_tick != 0
                        && !stats.dropped_delta.swap(true, Relaxed) =>
                {
                    continue;
                }
                Some(Body::Resync(_)) => stats.requested_resync.store(true, Relaxed),
                _ => {}
            }
            let delay_ms = [14, 30, 21][frame_index % 3];
            frame_index += 1;
            time::sleep(Duration::from_millis(delay_ms)).await;
            writer.write_u32(length).await?;
            writer.write_all(&payload).await?;
        }
    }

    #[tokio::test]
    #[ignore = "requires a Go server binary at GAME_SERVER_BIN"]
    async fn rust_and_go_exchange_protobuf_reconnects_to_the_same_player() {
        let binary = std::env::var_os("GAME_SERVER_BIN").expect("set GAME_SERVER_BIN");
        let (_server, address) = launch_server(binary);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = listener.local_addr().unwrap();
        let (interrupt, interrupted) = oneshot::channel::<()>();
        let proxy = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut server = TcpStream::connect(address).await.unwrap();
            tokio::select! {
                result = tokio::io::copy_bidirectional(&mut client, &mut server) => {
                    panic!("first network link closed before interruption: {result:?}");
                }
                _ = interrupted => {}
            }
            drop((client, server));

            let (mut client, _) = listener.accept().await.unwrap();
            let mut server = TcpStream::connect(address).await.unwrap();
            tokio::io::copy_bidirectional(&mut client, &mut server)
                .await
                .unwrap();
        });

        let (mut host, host_worker) = NetworkClient::start(address).unwrap();
        let room = create_room(&host).await;
        let (guest, guest_worker) = NetworkClient::start(proxy_address).unwrap();
        let joined = join_room(&guest, room).await;
        let guest_id = connected_id(&guest);
        start_room(&host, Some(&guest)).await;
        let before =
            wait_for_snapshot(&mut host, |snapshot| position(snapshot, guest_id).is_some()).await;
        let ticket = guest.resume_ticket().unwrap();

        interrupt.send(()).unwrap();
        let detached =
            wait_for_snapshot(&mut host, |snapshot| position(snapshot, guest_id).is_none()).await;
        assert!(detached.tick > before.tick);
        drop(guest);
        guest_worker.join().unwrap();

        let (mut guest, guest_worker) = ticket.reconnect().unwrap();
        let resumed = wait_for_lobby(&guest, |view| {
            view.state.room_id == room && view.state.playing
        })
        .await;
        assert!(resumed.membership > joined.membership);
        assert_eq!(connected_id(&guest), guest_id);
        let after = wait_for_snapshot(&mut guest, |snapshot| {
            position(snapshot, guest_id).is_some()
        })
        .await;
        assert!(after.tick > detached.tick);
        assert_eq!(after.baseline_tick, 0);
        assert_eq!(
            after
                .players
                .iter()
                .filter(|player| player.id == guest_id)
                .count(),
            1
        );
        assert_eq!(after.prediction.as_ref().unwrap().acknowledged_input, 0);

        // A graceful shutdown ends the reservation even for a resumed player.
        drop(guest);
        guest_worker.join().unwrap();
        proxy.await.unwrap();
        wait_for_snapshot(&mut host, |snapshot| position(snapshot, guest_id).is_none()).await;
        drop(host);
        host_worker.join().unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a Go server binary at GAME_SERVER_BIN"]
    async fn rust_and_go_exchange_protobuf_with_jitter_and_missing_update() {
        use std::sync::{Arc, atomic::Ordering::Relaxed};

        let binary = std::env::var_os("GAME_SERVER_BIN").expect("set GAME_SERVER_BIN");
        let (_server, address) = launch_server(binary);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = listener.local_addr().unwrap();
        let stats = Arc::new(ProxyStats::default());
        let proxy_stats = Arc::clone(&stats);
        let proxy = tokio::spawn(async move {
            let (client, _) = listener.accept().await.unwrap();
            let server = TcpStream::connect(address).await.unwrap();
            let (client_rx, client_tx) = client.into_split();
            let (server_rx, server_tx) = server.into_split();
            tokio::select! {
                _ = relay_with_jitter(client_rx, server_tx, &proxy_stats, true) => {},
                _ = relay_with_jitter(server_rx, client_tx, &proxy_stats, false) => {},
            }
        });

        let (mut direct, direct_worker) = NetworkClient::start(address).unwrap();
        let (mut delayed, delayed_worker) = NetworkClient::start(proxy_address).unwrap();
        let first = connected_id(&direct);
        let room = create_room(&direct).await;
        join_room(&delayed, room).await;
        start_room(&direct, Some(&delayed)).await;
        let initial =
            wait_for_snapshot(&mut delayed, |snapshot| snapshot.prediction.is_some()).await;
        let second = delayed
            .events
            .try_iter()
            .find_map(|event| match event {
                NetworkEvent::Connected(id) => Some(id),
                _ => None,
            })
            .unwrap();
        assert_ne!(first, second);

        let sequence = 42;
        let confirmed = drive_until(
            &mut delayed,
            InputCommand {
                horizontal: -1,
                sequence,
                transition: initial.transition,
                ..Default::default()
            },
            |snapshot| {
                snapshot
                    .prediction
                    .as_ref()
                    .is_some_and(|p| p.acknowledged_input == sequence)
            },
        )
        .await;
        assert!(stats.dropped_delta.load(Relaxed));
        assert!(stats.requested_resync.load(Relaxed));
        assert!(confirmed.scene.is_some());
        wait_for_snapshot(&mut direct, |snapshot| {
            snapshot.tick >= confirmed.tick && position(snapshot, second).is_some()
        })
        .await;
        let direct_rtt = direct
            .events
            .try_iter()
            .find_map(|event| match event {
                NetworkEvent::RoundTrip(value) => Some(value),
                _ => None,
            })
            .unwrap();
        let delayed_rtt = delayed
            .events
            .try_iter()
            .find_map(|event| match event {
                NetworkEvent::RoundTrip(value) => Some(value),
                _ => None,
            })
            .unwrap();
        assert!(delayed_rtt >= Duration::from_millis(28));
        eprintln!("Direct RTT {direct_rtt:?}, with jitter {delayed_rtt:?}");
        drop(delayed);
        drop(direct);
        delayed_worker.join().unwrap();
        direct_worker.join().unwrap();
        proxy.abort();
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
                resume_token: Vec::new(),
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
        let first = connected_id(&client);
        for expected in ["echo", "rtt"] {
            let event = client.events.recv_timeout(HANDSHAKE_TIMEOUT).unwrap();
            match (expected, event) {
                ("echo", NetworkEvent::EchoReceived) => {}
                ("rtt", NetworkEvent::RoundTrip(duration)) => assert!(duration < PONG_TIMEOUT),
                _ => panic!("missing expected {expected} event"),
            }
        }
        let room = create_room(&client).await;
        start_room(&client, None).await;
        let initial =
            wait_for_snapshot(&mut client, |snapshot| position(snapshot, first).is_some()).await;
        let geometry = SceneGeometry::from_scene(initial.scene.as_ref().unwrap()).unwrap();
        let floor = geometry.colliders[0].max().y + geometry.player_half_extent;
        let landed = wait_for_snapshot(&mut client, |snapshot| {
            position(snapshot, first).is_some_and(|(_, y)| (y - floor).abs() < 1e-5)
        })
        .await;
        assert!(position(&initial, first).unwrap().1 > floor);
        assert_eq!(
            player_motion(&initial, first),
            Some(protocol::PlayerMotion::Fall)
        );
        assert_eq!(
            player_motion(&landed, first),
            Some(protocol::PlayerMotion::Idle)
        );
        let wall = geometry.colliders[1].max().x + geometry.player_half_extent;

        let (mut second_client, second_worker) = NetworkClient::start(address).unwrap();
        let second = connected_id(&second_client);
        assert_ne!(first, second);
        assert!(join_room(&second_client, room).await.state.playing);
        let joined = wait_for_snapshot(&mut second_client, |snapshot| {
            position(snapshot, first).is_some() && position(snapshot, second).is_some()
        })
        .await;
        assert!(joined.tick > landed.tick);
        assert_eq!(joined.scene, initial.scene);

        let (mut other_host, other_host_worker) = NetworkClient::start(address).unwrap();
        let other_host_id = connected_id(&other_host);
        let other_room = create_room(&other_host).await;
        assert_ne!(other_room, room);
        let (mut other_guest, other_guest_worker) = NetworkClient::start(address).unwrap();
        let other_guest_id = connected_id(&other_guest);
        join_room(&other_guest, other_room).await;
        send_lobby(&other_guest, protocol::lobby_command::Action::Select, 0).await;
        wait_for_lobby(&other_guest, |view| view.state.character == 1).await;
        start_room(&other_host, Some(&other_guest)).await;
        let other_lobby_epoch = wait_for_lobby(&other_guest, |view| view.state.playing)
            .await
            .membership;
        let other_before = wait_for_snapshot(&mut other_host, |snapshot| {
            position(snapshot, other_host_id).is_some_and(|(_, y)| (y - floor).abs() < 1e-5)
                && position(snapshot, other_guest_id).is_some()
        })
        .await;
        assert!(position(&other_before, first).is_none());
        assert!(position(&other_before, second).is_none());
        assert_eq!(
            other_before
                .players
                .iter()
                .find(|p| p.id == other_guest_id)
                .unwrap()
                .character,
            1
        );

        let standing_y = position(&landed, first).unwrap().1;
        let lowered_y = standing_y - geometry.player_half_extent + geometry.crouched_half_height;
        let crouched = drive_until(
            &mut client,
            InputCommand {
                crouch: true,
                ..Default::default()
            },
            |snapshot| snapshot.players.iter().any(|p| p.id == first && p.crouched),
        )
        .await;
        assert!((position(&crouched, first).unwrap().1 - lowered_y).abs() < 1e-5);
        let other_crouched = wait_for_snapshot(&mut second_client, |snapshot| {
            snapshot.tick >= crouched.tick
                && snapshot.players.iter().any(|p| p.id == first && p.crouched)
        })
        .await;
        assert_eq!(position(&other_crouched, first), position(&crouched, first));
        assert_eq!(initial.platforms.len(), 1);
        assert_ne!(crouched.platforms, initial.platforms);
        drive_until(&mut client, InputCommand::default(), |snapshot| {
            snapshot
                .players
                .iter()
                .any(|p| p.id == first && !p.crouched && (p.y - standing_y).abs() < 1e-5)
        })
        .await;

        drive_until(
            &mut client,
            InputCommand {
                horizontal: -1,
                ..Default::default()
            },
            |snapshot| player_motion(snapshot, first) == Some(protocol::PlayerMotion::Walk),
        )
        .await;
        wait_for_snapshot(&mut second_client, |snapshot| {
            player_motion(snapshot, first) == Some(protocol::PlayerMotion::Walk)
        })
        .await;

        let moved = drive_until(
            &mut client,
            InputCommand {
                horizontal: -1,
                ..Default::default()
            },
            |snapshot| position(snapshot, first).is_some_and(|(x, _)| (x - wall).abs() < 1e-5),
        )
        .await;
        let (moved_x, moved_y) = position(&moved, first).unwrap();
        assert!((moved_y - floor).abs() < 1e-5);
        wait_for_snapshot(&mut second_client, |snapshot| {
            snapshot.tick >= moved.tick
                && position(snapshot, first).is_some_and(|(x, _)| x <= moved_x)
        })
        .await;

        client.set_input(
            client.lobby.borrow().as_ref().unwrap().membership,
            InputCommand::default(),
        );
        let stopped =
            wait_for_snapshot(&mut client, |snapshot| snapshot.tick >= moved.tick + 5).await;
        let position_at_stop = position(&stopped, first);
        let later = wait_for_snapshot(&mut second_client, |snapshot| {
            snapshot.tick >= stopped.tick + 2
        })
        .await;
        assert_eq!(position(&later, first), position_at_stop);

        // Approach the platform, then jump from beside it. The other
        // client remains idle throughout both transitions.
        let mut current = stopped;
        for (visit, horizontal) in [(0, 1), (1, -1)] {
            let scene = SceneGeometry::from_scene(current.scene.as_ref().unwrap()).unwrap();
            let platform = scene.colliders[3];
            let side = if horizontal > 0 {
                platform.min().x - scene.player_half_extent
            } else {
                platform.max().x + scene.player_half_extent
            };
            let mut command = InputCommand {
                horizontal,
                transition: visit,
                jump_sequence: 0,
                crouch: false,
                ..Default::default()
            };
            let takeoff = side - horizontal as f32 * 0.19;
            drive_until(&mut client, command, |snapshot| {
                position(snapshot, first).is_some_and(|(x, y)| {
                    (x - takeoff) * horizontal as f32 >= 0.0 && (y - floor).abs() < 1e-5
                })
            })
            .await;
            command.horizontal = 0;
            command.jump_sequence = 1;
            drive_until(&mut client, command, |snapshot| {
                snapshot.transition == visit
                    && player_motion(snapshot, first) == Some(protocol::PlayerMotion::Jump)
                    && position(snapshot, first)
                        .is_some_and(|(_, y)| y > platform.max().y + scene.player_half_extent)
            })
            .await;
            wait_for_snapshot(&mut second_client, |snapshot| {
                snapshot.transition == visit
                    && player_motion(snapshot, first) == Some(protocol::PlayerMotion::Jump)
            })
            .await;
            command.horizontal = horizontal;
            let exit_center = (scene.exit.min().x + scene.exit.max().x) * 0.5;
            let over_exit = drive_until(&mut client, command, |snapshot| {
                snapshot.transition > visit
                    || position(snapshot, first)
                        .is_some_and(|(x, _)| (x - exit_center) * horizontal as f32 >= 0.0)
            })
            .await;
            command.horizontal = 0;
            current = if over_exit.transition > visit {
                over_exit
            } else {
                drive_until(&mut client, command, |snapshot| {
                    snapshot.transition == visit + 1
                })
                .await
            };
            let other = wait_for_snapshot(&mut second_client, |s| s.transition == visit + 1).await;
            assert_eq!(current.scene, other.scene);
            assert_ne!(current.scene.as_ref().unwrap().id, scene.id);
            for player in [first, second] {
                assert!(position(&current, player).is_some());
                assert!(position(&other, player).is_some());
            }
            if visit == 0 {
                let independent = wait_for_snapshot(&mut other_host, |snapshot| {
                    snapshot.tick > other_before.tick
                })
                .await;
                assert_eq!(independent.transition, other_before.transition);
                assert_eq!(
                    position(&independent, other_host_id),
                    position(&other_before, other_host_id)
                );
                assert!(position(&independent, first).is_none());
                assert!(position(&independent, second).is_none());
                assert!(!other_host.events.try_iter().any(|event| matches!(
                    event, NetworkEvent::Zone(_, event) if event.player_id == first || event.player_id == second
                )));

                send_lobby(&other_guest, protocol::lobby_command::Action::Leave, 0).await;
                wait_for_lobby(&other_guest, |view| view.state.room_id == 0).await;
                let rejoined = join_room(&other_guest, room).await;
                assert!(rejoined.state.playing && rejoined.membership > other_lobby_epoch);
                let joined =
                    wait_for_snapshot(&mut other_guest, |s| position(s, other_guest_id).is_some())
                        .await;
                assert_eq!(joined.transition, current.transition);
                assert_eq!(joined.scene, current.scene);
                assert_eq!(joined.players.len(), 3);
                assert!(position(&joined, other_host_id).is_none());
                send_lobby(&other_guest, protocol::lobby_command::Action::Leave, 0).await;
                wait_for_lobby(&other_guest, |view| view.state.room_id == 0).await;
            }
        }
        assert_eq!(current.scene, initial.scene);

        drop(second_client);
        second_worker.join().unwrap();
        wait_for_snapshot(&mut client, |snapshot| {
            position(snapshot, first).is_some() && position(snapshot, second).is_none()
        })
        .await;
        drop(other_host);
        drop(other_guest);
        other_host_worker.join().unwrap();
        other_guest_worker.join().unwrap();
        server.0.kill().unwrap();
        let error = time::timeout(HANDSHAKE_TIMEOUT, client.worker.result())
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

#[cfg(test)]
#[path = "network_scenario.rs"]
mod network_scenario;

#[cfg(test)]
#[path = "../../../support/decoder_cases.rs"]
mod decoder_cases;

#[cfg(test)]
#[test]
fn decoder_platformer_packet_cases() {
    let seed = Packet {
        membership: 7,
        body: Some(Body::Hello(Hello {
            protocol_version: VERSION,
            ..Default::default()
        })),
    }
    .encode_to_vec();
    let partial = &seed[..seed.len() - 1];
    assert!(matches!(decode_packet(&seed), Ok((7, Body::Hello(_)))));
    assert!(decode_packet(partial).is_err());
    assert!(decode_packet(&[]).is_err());
    decoder_cases::exercise(
        &[&seed, partial, &[]],
        game_engine::MAX_MESSAGE_SIZE,
        |_, bytes| {
            if let Ok((membership, body)) = decode_packet(bytes) {
                let encoded = Packet {
                    membership,
                    body: Some(body.clone()),
                }
                .encode_to_vec();
                let (restored_membership, restored) = decode_packet(&encoded).unwrap();
                assert_eq!(
                    Packet {
                        membership: restored_membership,
                        body: Some(restored)
                    }
                    .encode_to_vec(),
                    encoded
                );
            }
        },
    );
}
