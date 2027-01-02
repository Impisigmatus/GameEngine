pub(crate) mod session;
pub(crate) mod snapshot;
use std::{io, net::SocketAddr};

use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use tokio_util::{
    bytes::{Buf, BufMut, BytesMut},
    codec::{Decoder, Encoder, Framed},
};

/// Maximum payload in bytes for one network message.
pub const MAX_MESSAGE_SIZE: usize = 64 * 1024;

/// A TCP stream carrying length-prefixed messages.
pub struct TcpConnection {
    stream: Framed<Box<dyn MessageStream>, MessageCodec>,
}

trait MessageStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> MessageStream for T {}

impl TcpConnection {
    /// Connect to a TCP peer.
    pub async fn connect(address: SocketAddr) -> io::Result<Self> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        Ok(Self::from_stream(stream))
    }

    /// Frame messages on an established byte stream, including a verified TLS stream.
    pub fn from_stream(stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static) -> Self {
        Self {
            stream: Framed::new(Box::new(stream), MessageCodec),
        }
    }

    /// Send a nonempty payload of at most `MAX_MESSAGE_SIZE` bytes.
    pub async fn send(&mut self, payload: Vec<u8>) -> io::Result<()> {
        self.stream.send(payload).await
    }

    /// Receive the next message, or return `None` on clean EOF.
    ///
    /// The decoder retains partial messages across canceled receive futures.
    pub async fn recv(&mut self) -> io::Result<Option<Vec<u8>>> {
        self.stream.next().await.transpose()
    }
}

struct MessageCodec;

impl Decoder for MessageCodec {
    type Item = Vec<u8>;
    type Error = io::Error;

    fn decode(&mut self, input: &mut BytesMut) -> io::Result<Option<Self::Item>> {
        let Some(header) = input.first_chunk::<4>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*header) as usize;
        if !(1..=MAX_MESSAGE_SIZE).contains(&length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid network message length",
            ));
        }
        // Keep the header until the payload is complete so EOF also detects
        // a truncated frame when only its header was received.
        if input.len() < 4 + length {
            return Ok(None);
        }
        input.advance(4);
        Ok(Some(input.split_to(length).to_vec()))
    }
}

impl Encoder<Vec<u8>> for MessageCodec {
    type Error = io::Error;

    fn encode(&mut self, payload: Vec<u8>, output: &mut BytesMut) -> io::Result<()> {
        if !(1..=MAX_MESSAGE_SIZE).contains(&payload.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid network message length",
            ));
        }
        output.reserve(4 + payload.len());
        output.put_u32(payload.len() as u32);
        output.extend_from_slice(&payload);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn receives_split_messages_and_detects_truncated_eof() -> io::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut connection = TcpConnection::connect(listener.local_addr()?).await?;
        let (mut peer, _) = listener.accept().await?;
        peer.write_all(&[0, 0, 0, 3, 42]).await?;
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), connection.recv())
                .await
                .is_err()
        );
        peer.write_all(&[43, 44]).await?;
        assert_eq!(connection.recv().await?, Some(vec![42, 43, 44]));
        drop(peer);
        assert_eq!(connection.recv().await?, None);
        for suffix in [&[0, 0][..], &[0, 0, 0, 2][..], &[0, 0, 0, 2, 42][..]] {
            let mut connection = TcpConnection::connect(listener.local_addr()?).await?;
            let (mut peer, _) = listener.accept().await?;
            peer.write_all(suffix).await?;
            drop(peer);
            assert!(connection.recv().await.is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn rejects_invalid_lengths() -> io::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        for size in [0_u32, MAX_MESSAGE_SIZE as u32 + 1] {
            let mut connection = TcpConnection::connect(listener.local_addr()?).await?;
            let (mut peer, _) = listener.accept().await?;
            assert!(connection.send(Vec::new()).await.is_err());
            assert!(
                connection
                    .send(vec![0; MAX_MESSAGE_SIZE + 1])
                    .await
                    .is_err()
            );
            peer.write_all(&size.to_be_bytes()).await?;
            assert!(connection.recv().await.is_err());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../integration/support/decoder_cases.rs"]
mod decoder_cases;

#[cfg(test)]
#[test]
fn decoder_frame_cases() {
    let plain = &[0, 0, 0, 3, 5, 6, 7];
    let partial = &[0, 0, 0, 3, 5, 6];
    let mut codec = MessageCodec;
    assert_eq!(
        codec.decode_eof(&mut BytesMut::from(&plain[..])).unwrap(),
        Some(vec![5, 6, 7])
    );
    assert!(codec.decode_eof(&mut BytesMut::from(&partial[..])).is_err());
    let large = ((MAX_MESSAGE_SIZE + 1) as u32).to_be_bytes();
    assert!(codec.decode(&mut BytesMut::from(&large[..])).is_err());
    let mut maximum = BytesMut::from(&(MAX_MESSAGE_SIZE as u32).to_be_bytes()[..]);
    maximum.resize(MAX_MESSAGE_SIZE + 4, 17);
    assert_eq!(
        codec.decode_eof(&mut maximum).unwrap().unwrap().len(),
        MAX_MESSAGE_SIZE
    );

    decoder_cases::exercise(
        &[plain, partial, &large, &[0; 4]],
        MAX_MESSAGE_SIZE + 4,
        |_, input| {
            let mut bytes = BytesMut::from(input);
            let mut codec = MessageCodec;
            while !bytes.is_empty() {
                let previous = bytes.len();
                match codec.decode_eof(&mut bytes) {
                    Ok(Some(frame)) => {
                        assert!((1..=MAX_MESSAGE_SIZE).contains(&frame.len()));
                        assert_eq!(previous - bytes.len(), frame.len() + 4);
                    }
                    Ok(None) => {
                        assert!(bytes.is_empty());
                        break;
                    }
                    Err(_) => break,
                }
            }
            assert_eq!(codec.decode_eof(&mut BytesMut::new()).unwrap(), None);
        },
    );
}
