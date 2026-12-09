//! Whether a Huntaway server answers on a port (apps/desktop/src/main/health.ts): `GET /api/health` over plain HTTP on
//! 127.0.0.1, a second to answer. Blocking: called from the servers' own threads.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// One probe's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// A success.
    Up,
    /// Nothing listens there.
    Refused,
    /// No answer in time, or not a success.
    Other,
}

/// One probe of `http://127.0.0.1:<port>/api/health`.
pub fn probe(port: u16) -> Probe {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = Duration::from_secs(1);
    let mut tcp = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => return Probe::Refused,
        Err(_) => return Probe::Other,
    };
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));
    let request =
        format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if tcp.write_all(request.as_bytes()).is_err() {
        return Probe::Other;
    }
    let mut head = [0u8; 64];
    let mut got = 0;
    while got < 12 {
        match tcp.read(&mut head[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    let status = String::from_utf8_lossy(&head[..got]);
    match status
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
    {
        Some(code) if (200..300).contains(&code) => Probe::Up,
        _ => Probe::Other,
    }
}

/// Something answers on the port, but not as a Huntaway server.
pub fn not_huntaway(port: u16) -> String {
    format!(
        "Something on http://127.0.0.1:{port} doesn't answer as a Huntaway server. Is another program using port {port}?"
    )
}

/// Whether a Huntaway server answers on `port`. Only a refused connection counts as none: one that is still starting
/// is waited for, for up to `tries` probes a second apart, rather than started a second time. After that, something
/// else has the port (the error).
pub fn healthy(port: u16, tries: u32) -> Result<bool, String> {
    let mut i = 0;
    loop {
        match probe(port) {
            Probe::Up => return Ok(true),
            Probe::Refused => return Ok(false),
            Probe::Other => {}
        }
        i += 1;
        if i >= tries {
            return Err(not_huntaway(port));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A port nothing listens on: the near end of a connection, so nothing ever has. One a listener let go can still
    /// be listened on, by each child another test forks until that child execs.
    pub fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        near.local_addr().unwrap().port()
    }

    /// The port of a new HTTP server that answers `/api/health` with `status`, until the process ends. The system picks
    /// it.
    pub fn health_server(status: u16) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                    )
                    .as_bytes(),
                );
            }
        });
        port
    }

    #[test]
    fn tells_a_server_from_none_and_from_another_program() {
        let port = free_port();
        assert_eq!(probe(port), Probe::Refused);
        assert_eq!(healthy(port, 3), Ok(false));
        assert_eq!(healthy(health_server(200), 3), Ok(true));
        let other = health_server(404);
        assert_eq!(probe(other), Probe::Other);
        assert_eq!(healthy(other, 1), Err(not_huntaway(other)));
    }
}
