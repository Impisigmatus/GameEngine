use std::{io, net::SocketAddr, sync::Arc, thread, time::Duration};

use game_engine::{
    MATERIAL_CHUNK_SIZE as SIZE, MATERIAL_SIDE as SIDE, MaterialCatalog, TcpConnection,
};
use prost::Message;
use tokio::sync::{mpsc, watch};

mod proto {
    include!(concat!(env!("OUT_DIR"), "/game.materials.v1.rs"));
}
use proto::{Hello, Packet, Paint, Resync, Snapshot, packet::Body};

const VERSION: u32 = 1;
const ACROSS: usize = SIDE / SIZE;
const CHUNKS: usize = ACROSS * ACROSS;

pub struct Network {
    pub paint: mpsc::Sender<Paint>,
    pub grid: watch::Receiver<Option<Arc<[u8]>>>,
    pub error: watch::Receiver<Option<String>>,
}

impl Network {
    pub fn start(address: SocketAddr, catalog: MaterialCatalog) -> io::Result<Self> {
        let (paint, commands) = mpsc::channel(64);
        let (grids, grid) = watch::channel(None);
        let (errors, error) = watch::channel(None);
        thread::Builder::new()
            .name("materials-peer".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .and_then(|runtime| {
                        runtime.block_on(worker(address, catalog, commands, grids))
                    });
                if let Err(failure) = result {
                    errors.send_replace(Some(failure.to_string()));
                }
            })?;
        Ok(Self { paint, grid, error })
    }

    pub fn paint(&self, sequence: u64, x: usize, y: usize, id: u8) {
        let _ = self.paint.try_send(Paint {
            sequence,
            x: x as u32,
            y: y as u32,
            material: u32::from(id),
        });
    }
}

async fn send(connection: &mut TcpConnection, body: Body) -> io::Result<()> {
    tokio::time::timeout(
        Duration::from_secs(3),
        connection.send(Packet { body: Some(body) }.encode_to_vec()),
    )
    .await?
}

async fn connect(address: SocketAddr, catalog: &MaterialCatalog) -> io::Result<TcpConnection> {
    let mut connection =
        tokio::time::timeout(Duration::from_secs(3), TcpConnection::connect(address)).await??;
    send(
        &mut connection,
        Body::Hello(Hello {
            version: VERSION,
            catalog_revision: catalog.revision(),
        }),
    )
    .await?;
    let welcome = tokio::time::timeout(Duration::from_secs(3), connection.recv())
        .await??
        .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
    check_welcome(&welcome, catalog)?;
    Ok(connection)
}

fn check_welcome(frame: &[u8], catalog: &MaterialCatalog) -> io::Result<()> {
    match Packet::decode(frame)?.body {
        Some(Body::Welcome(welcome))
            if welcome.version == VERSION && welcome.catalog_revision == catalog.revision() =>
        {
            Ok(())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incompatible materials server",
        )),
    }
}

fn receive(frame: io::Result<Option<Vec<u8>>>) -> io::Result<Snapshot> {
    let frame = frame?.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
    let Some(Body::Snapshot(snapshot)) = Packet::decode(frame.as_slice())?.body else {
        return Err(invalid());
    };
    Ok(snapshot)
}

async fn worker(
    address: SocketAddr,
    catalog: MaterialCatalog,
    mut commands: mpsc::Receiver<Paint>,
    grids: watch::Sender<Option<Arc<[u8]>>>,
) -> io::Result<()> {
    let mut connection = connect(address, &catalog).await?;
    let mut state = Replica::default();
    let deadline = tokio::time::sleep(Duration::from_secs(5));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                send(&mut connection, Body::Paint(command)).await?;
            }
            frame = connection.recv() => {
                match state.receive(&catalog, receive(frame)?)? {
                    Outcome::Waiting => {}
                    Outcome::Resync => send(&mut connection, Body::Resync(Resync {})).await?,
                    Outcome::Published => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(5));
                        grids.send_replace(state.grid.clone());
                    }
                }
            }
            _ = &mut deadline => return Err(io::Error::from(io::ErrorKind::TimedOut)),
        }
    }
}

#[derive(Default)]
struct Replica {
    tick: u64,
    grid: Option<Arc<[u8]>>,
    pending: Option<Transaction>,
    resync: bool,
}

struct Transaction {
    tick: u64,
    base: u64,
    full: bool,
    remaining: u32,
    count: u32,
    previous: Option<u32>,
    cells: Vec<u8>,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Waiting,
    Published,
    Resync,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid material snapshot")
}

impl Replica {
    fn receive(&mut self, catalog: &MaterialCatalog, frame: Snapshot) -> io::Result<Outcome> {
        if frame.tick < self.tick
            || (!frame.full && frame.tick <= frame.base)
            || !(1..=CHUNKS as u32).contains(&frame.count)
            || (frame.full && (frame.base != 0 || frame.count as usize != CHUNKS || !frame.dense))
        {
            return Err(invalid());
        }
        let interrupted = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.tick != frame.tick);
        if interrupted && self.pending.take().is_some_and(|pending| pending.full) {
            self.resync = false;
        }
        if !frame.full
            && (interrupted || self.grid.is_none() || self.tick != frame.base || self.resync)
        {
            return if std::mem::replace(&mut self.resync, true) {
                Ok(Outcome::Waiting)
            } else {
                Ok(Outcome::Resync)
            };
        }
        let transaction = self.pending.get_or_insert_with(|| Transaction {
            tick: frame.tick,
            base: frame.base,
            full: frame.full,
            count: frame.count,
            remaining: frame.count,
            previous: None,
            cells: if frame.full {
                vec![0; SIDE * SIDE]
            } else {
                self.grid.as_ref().unwrap().to_vec()
            },
        });
        if transaction.base != frame.base
            || transaction.full != frame.full
            || transaction.count != frame.count
            || transaction.previous.is_some_and(|last| last >= frame.chunk)
        {
            return Err(invalid());
        }
        if frame.chunk as usize == CHUNKS
            && !frame.full
            && frame.count == 1
            && !frame.dense
            && frame.cells.is_empty()
        {
            // The empty delta still advances the baseline tick.
        } else {
            transaction.apply(catalog, &frame)?;
        }
        transaction.previous = Some(frame.chunk);
        transaction.remaining -= 1;
        if transaction.remaining == 0 {
            let transaction = self.pending.take().unwrap();
            self.tick = transaction.tick;
            self.grid = Some(Arc::from(transaction.cells));
            self.resync = false;
            return Ok(Outcome::Published);
        }
        Ok(Outcome::Waiting)
    }
}

impl Transaction {
    fn apply(&mut self, catalog: &MaterialCatalog, frame: &Snapshot) -> io::Result<()> {
        let chunk = frame.chunk as usize;
        if chunk >= CHUNKS {
            return Err(invalid());
        }
        if frame.dense {
            if frame.cells.len() != SIZE * SIZE {
                return Err(invalid());
            }
            for (offset, &id) in frame.cells.iter().enumerate() {
                self.write(catalog, chunk, offset, id)?;
            }
        } else {
            let (entries, rest) = frame.cells.as_chunks::<3>();
            if !rest.is_empty() || entries.is_empty() || frame.cells.len() >= SIZE * SIZE {
                return Err(invalid());
            }
            let mut last = None;
            for &[hi, lo, id] in entries {
                let offset = usize::from(u16::from_be_bytes([hi, lo]));
                if last.is_some_and(|last| last >= offset) {
                    return Err(invalid());
                }
                self.write(catalog, chunk, offset, id)?;
                last = Some(offset);
            }
        }
        Ok(())
    }

    fn write(
        &mut self,
        catalog: &MaterialCatalog,
        chunk: usize,
        offset: usize,
        id: u8,
    ) -> io::Result<()> {
        if offset >= SIZE * SIZE || !catalog.contains(id) {
            return Err(invalid());
        }
        let x = chunk % ACROSS * SIZE + offset % SIZE;
        let y = chunk / ACROSS * SIZE + offset / SIZE;
        if id != 0 && (x == 0 || y == 0 || x + 1 == SIDE || y + 1 == SIDE) {
            return Err(invalid());
        }
        self.cells[y * SIDE + x] = id;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        path::PathBuf,
        process::{Child, Command, Stdio},
    };

    fn frame(tick: u64, base: u64, count: u32, chunk: u32, cells: Vec<u8>) -> Snapshot {
        Snapshot {
            tick,
            base,
            full: false,
            count,
            chunk,
            dense: false,
            cells,
        }
    }

    #[test]
    fn incomplete_snapshot_keeps_last_grid_and_requests_full_once() {
        let catalog = crate::catalog();
        let mut replica = Replica {
            tick: 3,
            grid: Some(Arc::from(vec![0; SIDE * SIDE])),
            ..Default::default()
        };
        assert_eq!(
            replica
                .receive(&catalog, frame(6, 3, 2, 0, vec![0, 33, 6]))
                .unwrap(),
            Outcome::Waiting
        );
        assert_eq!(replica.grid.as_ref().unwrap()[SIDE + 1], 0);
        assert_eq!(
            replica
                .receive(&catalog, frame(9, 6, 1, CHUNKS as u32, vec![]))
                .unwrap(),
            Outcome::Resync
        );
        assert_eq!(
            replica
                .receive(&catalog, frame(12, 9, 1, CHUNKS as u32, vec![]))
                .unwrap(),
            Outcome::Waiting
        );
        assert_eq!(replica.tick, 3);
    }

    #[test]
    fn interrupted_resync_retries_and_welcome_must_match() {
        let catalog = crate::catalog();
        let mut replica = Replica {
            tick: 3,
            grid: Some(Arc::from(vec![0; SIDE * SIDE])),
            ..Default::default()
        };
        assert_eq!(
            replica
                .receive(&catalog, frame(9, 6, 1, CHUNKS as u32, vec![]))
                .unwrap(),
            Outcome::Resync
        );
        let full = Snapshot {
            tick: 12,
            base: 0,
            full: true,
            count: CHUNKS as u32,
            chunk: 0,
            dense: true,
            cells: vec![0; SIZE * SIZE],
        };
        assert_eq!(replica.receive(&catalog, full).unwrap(), Outcome::Waiting);
        assert_eq!(
            replica
                .receive(&catalog, frame(15, 12, 1, CHUNKS as u32, vec![]))
                .unwrap(),
            Outcome::Resync
        );
        assert_eq!(replica.tick, 3);

        let welcome = |version, catalog_revision| {
            Packet {
                body: Some(Body::Welcome(proto::Welcome {
                    version,
                    catalog_revision,
                })),
            }
            .encode_to_vec()
        };
        assert!(check_welcome(&welcome(VERSION + 1, catalog.revision()), &catalog).is_err());
        assert!(check_welcome(&welcome(VERSION, catalog.revision() + 1), &catalog).is_err());
        assert!(check_welcome(&welcome(VERSION, catalog.revision()), &catalog).is_ok());
    }

    struct Server(Child);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    async fn sync(
        connection: &mut TcpConnection,
        catalog: &MaterialCatalog,
        replica: &mut Replica,
        mut condition: impl FnMut(&Replica) -> bool,
    ) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let frame = receive(connection.recv().await).unwrap();
                let outcome = replica.receive(catalog, frame).unwrap();
                if outcome == Outcome::Resync {
                    send(connection, Body::Resync(Resync {})).await.unwrap();
                }
                if outcome == Outcome::Published && condition(replica) {
                    return;
                }
            }
        })
        .await
        .expect("server did not publish expected material grid");
    }

    #[tokio::test]
    #[ignore = "requires MATERIALS_SERVER_BIN and localhost sockets"]
    async fn two_clients_share_paint_and_restore_a_lost_baseline() {
        let binary = std::env::var_os("MATERIALS_SERVER_BIN").expect("MATERIALS_SERVER_BIN");
        let catalog_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/catalog.json");
        let mut server = Server(
            Command::new(binary)
                .args(["-addr", "127.0.0.1:0", "-catalog"])
                .arg(catalog_path)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        BufReader::new(server.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line
            .strip_prefix("Listening on ")
            .expect("server listener")
            .trim()
            .parse()
            .unwrap();
        let catalog = crate::catalog();
        let mut a = connect(address, &catalog).await.unwrap();
        let mut left = Replica::default();
        sync(&mut a, &catalog, &mut left, |_| true).await;
        send(
            &mut a,
            Body::Paint(Paint {
                sequence: 1,
                x: 33,
                y: 33,
                material: 6,
            }),
        )
        .await
        .unwrap();
        let painted = |r: &Replica| r.grid.as_ref().unwrap()[33 * SIDE + 33] == 6;
        sync(&mut a, &catalog, &mut left, painted).await;

        let mut b = connect(address, &catalog).await.unwrap();
        let mut right = Replica::default();
        sync(&mut b, &catalog, &mut right, painted).await;
        assert_eq!(left.grid, right.grid);

        right.grid = None;
        sync(&mut b, &catalog, &mut right, painted).await;
        send(
            &mut b,
            Body::Paint(Paint {
                sequence: 1,
                x: 34,
                y: 33,
                material: 6,
            }),
        )
        .await
        .unwrap();
        let second = |r: &Replica| r.grid.as_ref().unwrap()[33 * SIDE + 34] == 6;
        sync(&mut a, &catalog, &mut left, second).await;
        sync(&mut b, &catalog, &mut right, second).await;
        assert_eq!(left.grid, right.grid);
    }
}
