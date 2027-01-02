use std::{io, net::SocketAddr, path::Path, sync::Arc};

use game_engine::TcpConnection;
use tokio::net::TcpStream;
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};

#[derive(Clone)]
pub(crate) struct ServerTls {
    connector: TlsConnector,
    name: Option<ServerName<'static>>,
}

impl ServerTls {
    pub(crate) fn load(ca: &Path, name: Option<String>) -> io::Result<Self> {
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_file_iter(ca).map_err(io::Error::other)? {
            roots
                .add(certificate.map_err(io::Error::other)?)
                .map_err(io::Error::other)?;
        }
        if roots.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "TLS CA file contains no certificates",
            ));
        }
        let name = name
            .map(ServerName::try_from)
            .transpose()
            .map_err(io::Error::other)?;
        #[expect(deprecated, reason = "use the ring provider for the MinGW cross-build")]
        let provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            connector: TlsConnector::from(Arc::new(config)),
            name,
        })
    }

    pub(crate) async fn connect(&self, address: SocketAddr) -> io::Result<TcpConnection> {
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
