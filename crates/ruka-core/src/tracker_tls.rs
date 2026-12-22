//! TEMPORARY third-party TLS connector for `rune-http` backed by `rustls` + `webpki-roots`.
//!
//! Tracked in `CUSTOM_IMPLEMENTATIONS.md`. Replace this module and remove the `rustls` /
//! `webpki-roots` workspace dependencies as soon as `anomalyco/rune` exports a public native
//! `rune_http::TlsConnector` (or built-in HTTPS client).

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use rune_http::{Error as HttpError, IoStream, Result as HttpResult, TlsConnector};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

struct RustlsIoStream(StreamOwned<ClientConnection, Box<dyn IoStream>>);

impl Read for RustlsIoStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for RustlsIoStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl IoStream for RustlsIoStream {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.get_mut().set_read_timeout(timeout)
    }

    fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.get_mut().set_write_timeout(timeout)
    }
}

/// Pure-Rust `TlsConnector` implementation for `rune-http` using Mozilla root CAs.
pub struct RustlsConnector {
    config: Arc<ClientConfig>,
}

impl RustlsConnector {
    pub fn new() -> Result<Self, String> {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // Temporary `ring` provider until Rune exposes a native TlsConnector (see CUSTOM_IMPLEMENTATIONS.md).
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("failed to configure TLS protocol versions: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            config: Arc::new(config),
        })
    }
}

impl TlsConnector for RustlsConnector {
    fn connect(&self, host: &str, stream: Box<dyn IoStream>) -> HttpResult<Box<dyn IoStream>> {
        let server_name = ServerName::try_from(host.to_owned())
            .map_err(|e| HttpError::Tls(format!("invalid server name '{host}': {e}")))?;
        let conn = ClientConnection::new(self.config.clone(), server_name)
            .map_err(|e| HttpError::Tls(format!("TLS handshake init failed: {e}")))?;
        Ok(Box::new(RustlsIoStream(StreamOwned::new(conn, stream))))
    }
}

/// Build a `RuneHttpTransport` wired to the temporary `RustlsConnector`.
pub fn default_https_transport() -> crate::tracker::RuneHttpTransport {
    let tls = RustlsConnector::new()
        .ok()
        .map(|c| Arc::new(c) as Arc<dyn TlsConnector>);
    crate::tracker::RuneHttpTransport::new(tls)
}
