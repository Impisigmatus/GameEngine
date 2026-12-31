use std::{io, net::SocketAddr, path::PathBuf, time::Duration};

use game_engine::{
    AssetStore, Camera2d, Context, Engine, EngineError, Game, Renderer, SceneSlot, Schedule,
    TcpConnection, Vec2,
};
use marker_module::{LoadedScene, register};
use prost::Message;

mod protocol {
    include!(concat!(env!("OUT_DIR"), "/external2d.v1.rs"));
}

use protocol::{Hello, Marker, Packet, Ping, packet::Body};

type Error = Box<dyn std::error::Error>;
const VERSION: u32 = 1;
const NONCE: u32 = 24;
const TIMEOUT: Duration = Duration::from_secs(3);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

async fn send(connection: &mut TcpConnection, body: Body) -> io::Result<()> {
    connection
        .send(Packet { body: Some(body) }.encode_to_vec())
        .await
}

async fn recv(connection: &mut TcpConnection) -> io::Result<Option<Body>> {
    connection
        .recv()
        .await?
        .map(|bytes| {
            Packet::decode(bytes.as_slice())?
                .body
                .ok_or_else(|| invalid("empty packet"))
        })
        .transpose()
}

async fn malformed_frame_is_rejected(address: SocketAddr, bytes: &[u8]) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(address).await?;
    stream.write_all(bytes).await?;
    stream.shutdown().await?;
    match stream.read_u8().await {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(invalid("server did not close the malformed frame")),
    }
}

async fn exchange(address: SocketAddr, version: u32) -> io::Result<Option<Marker>> {
    let mut connection = TcpConnection::connect(address).await?;
    send(&mut connection, Body::Hello(Hello { version })).await?;
    match recv(&mut connection).await? {
        None if version != VERSION => return Ok(None),
        Some(Body::Welcome(welcome)) if welcome.version == version && version == VERSION => {}
        _ => return Err(invalid("unexpected handshake outcome")),
    }
    send(&mut connection, Body::Ping(Ping { nonce: NONCE })).await?;
    match recv(&mut connection).await? {
        Some(Body::Pong(pong)) if pong.nonce == NONCE => {}
        _ => return Err(invalid("invalid pong")),
    }
    let marker = match recv(&mut connection).await? {
        Some(Body::Marker(marker)) if marker.x.is_finite() && marker.y.is_finite() => marker,
        _ => return Err(invalid("invalid marker")),
    };
    if connection.recv().await?.is_some() {
        return Err(invalid("expected clean EOF"));
    }
    Ok(Some(marker))
}

struct MarkerGame {
    renderer: Option<Renderer>,
    schedule: Schedule,
    assets: AssetStore,
    scene: SceneSlot<&'static str, LoadedScene>,
}

impl Game for MarkerGame {
    fn start(&mut self, ctx: &mut Context) {
        let (_, scene) = self.scene.active().expect("loaded scene");
        let setup = pollster::block_on(Renderer::new(ctx.window())).and_then(|mut renderer| {
            renderer.load_sprite_texture(&self.assets, scene.texture())?;
            Ok(renderer)
        });
        match setup {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => ctx.request_exit_with_error(EngineError::from(error)),
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        let (_, scene) = self.scene.active_mut().expect("loaded scene");
        self.schedule.run(scene.world_mut(), ctx.delta_time());
        if let Err(error) = scene.sync_transforms() {
            eprintln!("Cannot update marker scene: {error}");
            ctx.request_exit();
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let (_, scene) = self.scene.active().expect("loaded scene");
        if let Some(renderer) = &mut self.renderer
            && let Err(error) = renderer.render_sprites(
                [0.04, 0.06, 0.1, 1.0],
                scene.world(),
                Camera2d::default().projection(),
            )
        {
            ctx.request_exit_with_error(EngineError::from(error));
        }
    }
}

pub fn run() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let address = args
        .next()
        .ok_or("usage: external-2d ADDRESS [--check]")?
        .parse()?;
    let check = match args.next().as_deref() {
        None => false,
        Some("--check") if args.next().is_none() => true,
        _ => return Err("usage: external-2d ADDRESS [--check]".into()),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let marker = runtime
        .block_on(async {
            if check {
                tokio::time::timeout(TIMEOUT, malformed_frame_is_rejected(address, &[0, 1, 0, 1]))
                    .await??;
                tokio::time::timeout(
                    TIMEOUT,
                    malformed_frame_is_rejected(address, &[0, 0, 0, 2, 1]),
                )
                .await??;
                if tokio::time::timeout(TIMEOUT, exchange(address, VERSION + 1))
                    .await??
                    .is_some()
                {
                    return Err(invalid("server accepted incompatible protocol"));
                }
            }
            tokio::time::timeout(TIMEOUT, exchange(address, VERSION)).await?
        })?
        .ok_or("missing marker")?;
    let mut assets = AssetStore::new(PathBuf::from("resources"));
    let mut schedule = Schedule::new();
    let module = register(&mut schedule);
    let mut scene = SceneSlot::default();
    scene.try_switch("marker", |_| {
        let mut scene = module.load(&mut assets)?;
        module.apply_position(&mut scene, Vec2::new(marker.x, marker.y))?;
        Ok::<_, Error>(scene)
    })?;
    if !check {
        Engine::new().with_title("External 2D").run(MarkerGame {
            renderer: None,
            schedule,
            assets,
            scene,
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncWriteExt;

    use super::*;

    #[test]
    fn shared_frames() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for line in include_str!("../proto/frames.tsv").lines() {
                let (name, hex) = line.split_once('\t').unwrap();
                let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
                assert!(remainder.is_empty());
                let bytes = pairs
                    .iter()
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                    .collect::<Vec<_>>();
                let (stream, mut writer) = tokio::io::duplex(16);
                let mut connection = TcpConnection::from_stream(stream);
                let sending = async {
                    for byte in bytes {
                        writer.write_all(&[byte]).await.unwrap();
                        tokio::task::yield_now().await;
                    }
                    writer.shutdown().await.unwrap();
                };
                let receiving = async {
                    match name {
                        "eof" => assert!(connection.recv().await.unwrap().is_none()),
                        "one" => {
                            assert_eq!(connection.recv().await.unwrap().unwrap(), b"a");
                            assert!(connection.recv().await.unwrap().is_none());
                        }
                        "two" => {
                            assert_eq!(connection.recv().await.unwrap().unwrap(), b"a");
                            assert_eq!(connection.recv().await.unwrap().unwrap(), b"bc");
                            assert!(connection.recv().await.unwrap().is_none());
                        }
                        _ => assert!(connection.recv().await.is_err(), "{name}"),
                    }
                };
                tokio::join!(sending, receiving);
            }
        });
    }
}
