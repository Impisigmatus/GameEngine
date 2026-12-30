use std::{
    collections::BTreeMap,
    fmt::Write,
    time::{SystemTime, UNIX_EPOCH},
};

use super::*;
use crate::multiplayer::prediction::Prediction;
use protocol::{LobbyCommand, lobby_command::Action};

fn unix_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

async fn lobby_command(connection: &mut TcpConnection, membership: u64, action: Action) {
    send_tagged(
        connection,
        membership,
        Body::LobbyCommand(LobbyCommand {
            action: action as i32,
            ready: true,
            character: 1,
            ..Default::default()
        }),
    )
    .await
    .unwrap();
}

async fn lobby_state(
    connection: &mut TcpConnection,
    matches: impl Fn(&protocol::LobbyState) -> bool,
) -> u64 {
    loop {
        let (membership, packet) = receive_tagged(connection).await.unwrap();
        match packet {
            Body::LobbyState(state) if matches(&state) => return membership,
            Body::LobbyError(error) => panic!("lobby: {}", error.reason),
            _ => {}
        }
    }
}

#[tokio::test]
#[ignore = "requires a standalone timing-profile Go server"]
async fn platformer_timing_scenario() {
    let address = std::env::var("ENGINE_TIMING_ENDPOINT")
        .unwrap()
        .parse()
        .unwrap();
    let hz: u64 = std::env::var("ENGINE_TIMING_HZ").unwrap().parse().unwrap();
    assert!(matches!(hz, 20 | 60));
    let seconds: u64 = std::env::var("ENGINE_TIMING_SECONDS")
        .unwrap_or_else(|_| "20".into())
        .parse()
        .unwrap();
    assert!((5..=120).contains(&seconds));
    let mut connection = TcpConnection::connect(address).await.unwrap();
    let membership = tokio::time::timeout(Duration::from_secs(10), async {
        let protocol_version = if hz == 20 { VERSION } else { 60_012 };
        send(
            &mut connection,
            Body::Hello(Hello {
                protocol_version,
                resume_token: Vec::new(),
            }),
        )
        .await
        .unwrap();
        assert!(matches!(receive(&mut connection).await.unwrap(),
            Body::Welcome(welcome) if welcome.protocol_version == protocol_version));
        lobby_command(&mut connection, 0, Action::Create).await;
        let membership = lobby_state(&mut connection, |state| state.room_id != 0).await;
        lobby_command(&mut connection, membership, Action::Ready).await;
        lobby_state(&mut connection, |state| {
            state.members.iter().any(|member| member.ready)
        })
        .await;
        lobby_command(&mut connection, membership, Action::Start).await;
        lobby_state(&mut connection, |state| state.playing).await
    })
    .await
    .expect("timed out setting up scenario");

    let mut interval = tokio::time::interval(INPUT_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = tokio::time::sleep(Duration::from_secs(seconds + 2));
    tokio::pin!(deadline);
    let mut assembler = SnapshotAssembler::default();
    let mut prediction = Prediction::default();
    let mut geometry = None;
    let mut transition = 0;
    let mut sequence = 0;
    let mut jump_sequence = 0;
    let mut last_ack = 0;
    let mut first_input = None;
    let mut sent = BTreeMap::new();
    let mut output = String::new();
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            _ = interval.tick() => {
                let Some(scene) = &geometry else { continue };
                sequence += 1;
                // Repeat a fixed input waveform, independent of delivery timing.
                let phase = sequence % 100;
                if phase == 35 || phase == 85 { jump_sequence += 1; }
                let command = InputCommand {
                    transition, sequence, jump_sequence,
                    horizontal: if phase < 45 { 1 } else if phase < 95 { -1 } else { 0 },
                    crouch: (12..22).contains(&phase) || (60..70).contains(&phase),
                    ..Default::default()
                };
                let now = unix_ns();
                let start = *first_input.get_or_insert(now);
                writeln!(output, "input\t{transition}\t{sequence}\t{now}\t{start}").unwrap();
                sent.insert(sequence, now);
                prediction.push_at_hz(command, scene, hz);
                send_tagged(&mut connection, membership, Body::InputCommand(command)).await.unwrap();
            }
            packet = receive_tagged(&mut connection) => {
                let (tag, body) = packet.unwrap();
                if tag != membership { continue }
                if let Body::WorldSnapshot(snapshot) = body {
                    match assembler.apply(*snapshot).unwrap() {
                        SnapshotUpdate::Applied => {},
                        SnapshotUpdate::RequestFull => {
                            send_tagged(&mut connection, membership, Body::Resync(protocol::Resync {})).await.unwrap();
                            continue;
                        }
                        SnapshotUpdate::Ignored => continue,
                    }
                    let snapshot = assembler.latest.as_ref().unwrap();
                    if geometry.is_none() || snapshot.transition != transition {
                        transition = snapshot.transition;
                        geometry = Some(SceneGeometry::from_scene(snapshot.scene.as_ref().unwrap()).unwrap());
                        prediction = Prediction::default();
                    }
                    let Some(state) = snapshot.prediction else { continue };
                    prediction.reconcile_at_hz(state, geometry.as_ref().unwrap(), hz);
                    let now = unix_ns();
                    let (correction, snapped) = prediction.last_correction.unwrap_or_default();
                    writeln!(output, "snapshot\t{transition}\t{}\t{now}\t{correction}\t{}", snapshot.tick, u8::from(snapped)).unwrap();
                    if state.acknowledged_input > last_ack {
                        last_ack = state.acknowledged_input;
                        if let Some(start) = sent.remove(&last_ack) {
                            writeln!(output, "ack\t{transition}\t{last_ack}\t{now}\t{start}").unwrap();
                        }
                        sent.retain(|seq, _| *seq > last_ack);
                    }
                }
            }
        }
    }
    writeln!(output, "end\t0\t0\t{}", unix_ns()).unwrap();
    assert!(
        sequence >= seconds * 15,
        "scenario did not send enough inputs"
    );
    std::fs::write(std::env::var("ENGINE_TIMING_CLIENT_LOG").unwrap(), output).unwrap();
}
