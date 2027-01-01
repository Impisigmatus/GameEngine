use super::*;
use quinn::{ClientConfig, Endpoint, TransportConfig, crypto::rustls::QuicClientConfig};
use std::net::Ipv4Addr;

const TIMING_ALPN: &[u8] = b"gameengine-platformer-timing-v1";
const DATAGRAM_LIMIT: usize = 1100;

pub(super) struct Datagrams {
    _endpoint: Endpoint,
    connection: quinn::Connection,
}

impl Datagrams {
    pub(super) async fn connect(
        address: SocketAddr,
        ca: &Path,
    ) -> io::Result<(TcpConnection, Self)> {
        let mut tls = client_tls_config(ca)?;
        tls.alpn_protocols = vec![TIMING_ALPN.to_vec()];
        let mut client = ClientConfig::new(Arc::new(
            QuicClientConfig::try_from(tls).map_err(io::Error::other)?,
        ));
        let mut transport = TransportConfig::default();
        transport.enable_segmentation_offload(false);
        transport.datagram_receive_buffer_size(Some(64 * 1024));
        client.transport_config(Arc::new(transport));
        let mut endpoint = Endpoint::client((Ipv4Addr::LOCALHOST, 0).into())?;
        endpoint.set_default_client_config(client);
        let connection = time::timeout(
            Duration::from_secs(8),
            endpoint
                .connect(address, &address.ip().to_string())
                .map_err(io::Error::other)?,
        )
        .await?
        .map_err(io::Error::other)?;
        if connection.max_datagram_size().is_none() {
            return Err(invalid("QUIC datagrams not negotiated"));
        }
        let (send, receive) = connection.open_bi().await.map_err(io::Error::other)?;
        let stream = TcpConnection::from_stream(tokio::io::join(receive, send));
        Ok((
            stream,
            Self {
                _endpoint: endpoint,
                connection,
            },
        ))
    }

    pub(super) async fn recv(&self) -> io::Result<(u64, Body)> {
        let data = self
            .connection
            .read_datagram()
            .await
            .map_err(io::Error::other)?;
        if data.len() > DATAGRAM_LIMIT {
            return Err(invalid("oversized QUIC snapshot"));
        }
        let result = decode_packet(&data)?;
        if !matches!(&result.1, Body::WorldSnapshot(snapshot) if snapshot.baseline_tick != 0) {
            return Err(invalid("QUIC datagram must contain a delta snapshot"));
        }
        Ok(result)
    }
}

/// A reliable full snapshot anchors every delta until the next complete state.
#[derive(Default)]
pub(super) struct SnapshotDatagrams {
    anchor: Option<WorldSnapshot>,
    pending: Option<WorldSnapshot>,
    resync_requested: bool,
}

impl SnapshotDatagrams {
    pub(super) fn apply(
        &mut self,
        assembler: &mut SnapshotAssembler,
        mut update: WorldSnapshot,
    ) -> io::Result<SnapshotUpdate> {
        if assembler
            .latest
            .as_ref()
            .is_some_and(|last| update.tick <= last.tick || update.transition < last.transition)
        {
            return Ok(SnapshotUpdate::Ignored);
        }
        if update.baseline_tick == 0 {
            assembler.apply(update)?;
            self.anchor.clone_from(&assembler.latest);
            self.resync_requested = false;
            if let Some(pending) = self.pending.take() {
                let anchor = self.anchor.as_ref().expect("full was applied");
                if pending.baseline_tick == anchor.tick && pending.transition == anchor.transition {
                    return self.apply(assembler, pending);
                }
                if pending.baseline_tick > anchor.tick && pending.transition >= anchor.transition {
                    self.pending = Some(pending);
                }
            }
            return Ok(SnapshotUpdate::Applied);
        }
        if update.baseline_tick >= update.tick || update.scene.is_some() {
            return Err(invalid("invalid QUIC delta"));
        }
        match self.anchor.as_ref() {
            Some(anchor)
                if update.transition == anchor.transition
                    && update.baseline_tick == anchor.tick =>
            {
                merge_snapshot_delta(&mut update, anchor)?;
                update.baseline_tick = 0;
                assembler.apply(update)
            }
            Some(anchor)
                if update.baseline_tick <= anchor.tick || update.transition < anchor.transition =>
            {
                Ok(SnapshotUpdate::Ignored)
            }
            _ => {
                if self
                    .pending
                    .as_ref()
                    .is_none_or(|pending| update.tick > pending.tick)
                {
                    self.pending = Some(update);
                }
                if std::mem::replace(&mut self.resync_requested, true) {
                    Ok(SnapshotUpdate::Ignored)
                } else {
                    Ok(SnapshotUpdate::RequestFull)
                }
            }
        }
    }
}

#[test]
fn datagrams_recover_without_a_chain_of_intermediate_deltas() {
    fn full(tick: u64, transition: u64) -> WorldSnapshot {
        WorldSnapshot {
            tick,
            transition,
            scene: Some(protocol::Scene {
                id: 1,
                ..Default::default()
            }),
            ..Default::default()
        }
    }
    fn delta(tick: u64, baseline_tick: u64, transition: u64) -> WorldSnapshot {
        WorldSnapshot {
            tick,
            baseline_tick,
            transition,
            prediction: Some(protocol::PredictionState {
                acknowledged_input: tick,
                ..Default::default()
            }),
            ..Default::default()
        }
    }
    let mut datagrams = SnapshotDatagrams::default();
    let mut assembler = SnapshotAssembler::default();
    let mut apply = |update| datagrams.apply(&mut assembler, update).unwrap();
    assert!(matches!(apply(full(1, 1)), SnapshotUpdate::Applied));
    assert!(matches!(apply(delta(3, 1, 1)), SnapshotUpdate::Applied));
    assert!(matches!(apply(delta(2, 1, 1)), SnapshotUpdate::Ignored));
    assert!(matches!(apply(delta(4, 1, 1)), SnapshotUpdate::Applied));
    assert!(matches!(apply(delta(6, 5, 2)), SnapshotUpdate::RequestFull));
    assert!(matches!(apply(delta(7, 5, 2)), SnapshotUpdate::Ignored));
    assert!(matches!(apply(full(5, 2)), SnapshotUpdate::Applied));
    let state = assembler.latest.unwrap();
    assert_eq!(state.transition, 2);
    assert_eq!(state.tick, 7);
    assert_eq!(state.prediction.unwrap().acknowledged_input, 7);
    assert!(state.scene.is_some());
}
