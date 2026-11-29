//! The Language Server Protocol's framing over a server's stdio (apps/server/src/lsp/framing.ts): each JSON-RPC message
//! after a header that gives its length in bytes (`Content-Length: 123\r\n\r\n`). A language server's socket carries
//! one message to a text frame, so what the server writes is cut into messages here, and what the board writes it is
//! given its header. Pure.

use std::sync::LazyLock;

use regex::Regex;

/// The most one message may hold (the socket's own limit): a header that says more ends the stream.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// The longest a header may be before the stream is taken as not the protocol's.
const MAX_HEADER: usize = 8192;

/// A message as a language server reads it on its stdin.
pub fn frame(message: &str) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", message.len()).into_bytes();
    out.extend_from_slice(message.as_bytes());
    out
}

/// What has been read of a server's output and not yet cut into messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unframed {
    pub rest: Vec<u8>,
    /// The stream can't be read any more (a header without a length, or one too long): nothing more comes of it.
    pub broken: bool,
}

static LENGTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?imR)^content-length:[ \t]*(\d+)[ \t]*$").unwrap());

fn header_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|w| w == b"\r\n\r\n")
}

impl Unframed {
    /// `chunk` added to what was left: the whole messages there are now (the rest is kept).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        if self.broken {
            return vec![];
        }
        self.rest.extend_from_slice(chunk);
        let mut messages = vec![];
        loop {
            let Some(end) = header_end(&self.rest) else {
                self.broken = self.rest.len() > MAX_HEADER;
                return messages;
            };
            let head = String::from_utf8_lossy(&self.rest[..end]);
            let size = LENGTH
                .captures(&head)
                .and_then(|c| c[1].parse::<usize>().ok())
                .filter(|n| *n <= MAX_FRAME);
            let Some(size) = size else {
                self.rest.clear();
                self.broken = true;
                return messages;
            };
            let start = end + 4;
            if self.rest.len() < start + size {
                return messages;
            }
            messages.push(String::from_utf8_lossy(&self.rest[start..start + size]).into_owned());
            self.rest.drain(..start + size);
        }
    }
}

#[cfg(test)]
mod tests {
    //! framing.test.ts's framing cases.
    use super::*;

    #[test]
    fn gives_a_message_its_length_in_bytes() {
        assert_eq!(
            frame(r#"{"a":"é"}"#),
            "Content-Length: 10\r\n\r\n{\"a\":\"é\"}".as_bytes()
        );
    }

    #[test]
    fn cuts_a_servers_output_however_its_chunked() {
        let mut stream = frame(r#"{"id":1}"#);
        stream.extend(frame(r#"{"m":"é"}"#));
        stream.extend(b"Content-Length: 4\r\nContent-Type: x\r\n\r\ntrue");
        for size in [1, 3, 7, 1000] {
            let mut state = Unframed::default();
            let mut got = vec![];
            for chunk in stream.chunks(size) {
                got.extend(state.push(chunk));
            }
            assert_eq!(
                got,
                [r#"{"id":1}"#, r#"{"m":"é"}"#, "true"],
                "in chunks of {size}"
            );
            assert!(state.rest.is_empty());
        }
    }

    #[test]
    fn gives_up_on_a_stream_that_isnt_the_protocols() {
        let mut state = Unframed::default();
        assert!(state.push(b"Hello: there\r\n\r\n{}").is_empty());
        assert!(state.broken);
        assert!(state.push(&frame("{}")).is_empty());
        let mut long = Unframed::default();
        long.push("x".repeat(9000).as_bytes());
        assert!(long.broken);
        let mut huge = Unframed::default();
        huge.push(b"Content-Length: 99999999999\r\n\r\n");
        assert!(huge.broken);
    }
}
