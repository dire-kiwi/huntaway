//! Messages as a language server reads and writes them: each after a header with its length.

const MAX: usize = 16 * 1024 * 1024;

pub fn frame(message: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{message}", message.len()).into_bytes()
}

/// What was read and isn't a whole message yet.
#[derive(Default)]
pub struct Unframed {
    rest: Vec<u8>,
    /// It wrote something else, so there is no telling where the next message starts.
    pub broken: bool,
}
impl Unframed {
    pub fn add(&mut self, chunk: &[u8]) {
        self.rest.extend_from_slice(chunk);
    }
    pub fn next(&mut self) -> Option<String> {
        let Some(end) = self.rest.windows(4).position(|w| w == b"\r\n\r\n") else {
            self.broken |= self.rest.len() > 8192;
            return None;
        };
        let head = String::from_utf8_lossy(&self.rest[..end]).into_owned();
        let named = head.lines().filter_map(|l| l.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("content-length"));
        let Some(size) = named.and_then(|(_, n)| n.trim().parse::<usize>().ok()).filter(|n| *n <= MAX) else {
            self.broken = true;
            return None;
        };
        let start = end + 4;
        if self.rest.len() < start + size {
            return None;
        }
        let message = String::from_utf8_lossy(&self.rest[start..start + size]).into_owned();
        self.rest.drain(..start + size);
        Some(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_put_together_again() {
        let all = [frame("{\"é\":1}"), frame("{}")].concat();
        let mut u = Unframed::default();
        let mut got = vec![];
        for byte in &all {
            u.add(&[*byte]);
            got.extend(u.next());
        }
        assert_eq!(got, ["{\"é\":1}", "{}"]);
        u.add(b"content-type: x\r\ncontent-length:  2 \r\n\r\nhiContent-Length: 1\r\n\r\nx");
        assert_eq!((u.next(), u.next(), u.next(), u.broken), (Some("hi".into()), Some("x".into()), None, false));
        u.add(b"What: is this\r\n\r\n");
        assert_eq!((u.next(), u.broken), (None, true));
    }
}
