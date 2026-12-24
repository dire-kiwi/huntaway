//! Sockets to a board, over TLS for an https one.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::Value;
use tungstenite::WebSocket;
use tungstenite::handshake::HandshakeError;
use tungstenite::protocol::WebSocketConfig;

/// The most one message may take (`RPC_MAX_MESSAGE` in packages/contracts/src/rpc/HostRpcs.ts).
const MAX_MESSAGE: usize = 512 * 1024 * 1024;
const MAX_HEALTH: u64 = 64 * 1024;

pub(crate) type Ws = WebSocket<Stream>;

pub(crate) enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Stream {
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Tls(tls) => &tls.sock,
        }
    }

    /// Connects to a board's `url`, waiting `patience` for each of its addresses, and then for each read and write.
    fn open(url: &str, patience: Duration) -> Result<Self, String> {
        let (tls, authority) = split(url).ok_or("not an address")?;
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => (host, port.parse().map_err(|_| "not a port")?),
            _ => (authority, if tls { 443 } else { 80 }),
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let mut failed = "no address has that name".to_owned();
        for address in (host, port).to_socket_addrs().map_err(|e| e.to_string())? {
            let tcp = match TcpStream::connect_timeout(&address, patience) {
                Ok(tcp) => tcp,
                Err(e) => {
                    failed = said(&e);
                    continue;
                }
            };
            let ready = tcp.set_nodelay(true).and_then(|()| tcp.set_read_timeout(Some(patience))).and_then(|()| tcp.set_write_timeout(Some(patience)));
            ready.map_err(|e| said(&e))?;
            if !tls {
                return Ok(Self::Plain(tcp));
            }
            let name = ServerName::try_from(host.to_owned()).map_err(|e| e.to_string())?;
            let connection = ClientConnection::new(tls_config()?, name).map_err(|e| e.to_string())?;
            return Ok(Self::Tls(Box::new(StreamOwned::new(connection, tcp))));
        }
        Err(failed)
    }
}

/// Whether `url` is https, and its host and port.
fn split(url: &str) -> Option<(bool, &str)> {
    url.strip_prefix("https://").map(|rest| (true, rest)).or_else(|| url.strip_prefix("http://").map(|rest| (false, rest)))
}

fn said(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "it took too long".into(),
        io::ErrorKind::ConnectionRefused => "connection refused".into(),
        _ => e.to_string(),
    }
}

#[expect(deprecated, reason = "ring has no post-quantum key exchange, but its successor aws-lc-rs needs cmake to build for Android")]
fn tls_config() -> Result<Arc<ClientConfig>, String> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    let make = || {
        let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().map_err(|e| e.to_string())?;
        Ok(Arc::new(config.with_root_certificates(roots).with_no_client_auth()))
    };
    CONFIG.get_or_init(make).clone()
}

/// Opens a websocket at `path` of the board at `url`. It blocks until [`TcpStream::set_nonblocking`].
pub(crate) fn websocket(url: &str, path: &str, patience: Duration) -> Result<Ws, String> {
    let stream = Stream::open(url, patience)?;
    let (tls, authority) = split(url).ok_or("not an address")?;
    let request = format!("{}://{authority}{path}", if tls { "wss" } else { "ws" });
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
    match tungstenite::client::client_with_config(request, stream, Some(config)) {
        Ok((ws, _)) => Ok(ws),
        Err(HandshakeError::Interrupted(_)) => Err("it took too long".into()),
        Err(HandshakeError::Failure(tungstenite::Error::Io(e))) => Err(said(&e)),
        Err(HandshakeError::Failure(e)) => Err(e.to_string()),
    }
}

/// `GET /api/health` of the board at `url`; nothing when no board answers there in time.
pub(crate) fn health(url: &str, patience: Duration) -> Option<Value> {
    let mut stream = Stream::open(url, patience).ok()?;
    let (_, authority) = split(url)?;
    // HTTP/1.0, so the answer is whole when the connection closes and never in chunks.
    write!(stream, "GET /api/health HTTP/1.0\r\nHost: {authority}\r\nAccept: application/json\r\n\r\n").ok()?;
    let mut answer = Vec::new();
    stream.take(MAX_HEALTH).read_to_end(&mut answer).ok()?;
    let answer = String::from_utf8(answer).ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let ok = head.split_whitespace().nth(1) == Some("200");
    if ok { serde_json::from_str(body).ok() } else { None }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}
