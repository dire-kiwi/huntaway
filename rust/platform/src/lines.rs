//! Lines of text another process writes, as the TypeScript's `Stream.decodeText` and `splitLines` give them: bytes that
//! aren't UTF-8 are U+FFFD. tokio's own `lines()` fails on such a line, which ended the reading of a process that goes on.

use tokio::io::{AsyncBufRead, AsyncBufReadExt};

pub struct TextLines<R> {
    reader: R,
    buf: Vec<u8>,
}

impl<R: AsyncBufRead + Unpin> TextLines<R> {
    pub fn new(reader: R) -> TextLines<R> {
        TextLines {
            reader,
            buf: vec![],
        }
    }

    /// The next line, without its `\n` or `\r\n`; None at the end, or once it can't be read. Dropped before it's done, it
    /// loses nothing: what it read is the start of the next one's line.
    pub async fn next(&mut self) -> Option<String> {
        self.reader.read_until(b'\n', &mut self.buf).await.ok()?;
        if self.buf.is_empty() {
            return None;
        }
        let line = std::mem::take(&mut self.buf);
        let line = match line.strip_suffix(b"\n") {
            Some(l) => l.strip_suffix(b"\r").unwrap_or(l),
            None => &line,
        };
        Some(String::from_utf8_lossy(line).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_line_that_isnt_utf8_is_read_and_so_are_those_after_it() {
        let mut lines = TextLines::new(&b"one\r\nt\xffwo\n\nlast"[..]);
        let mut got = vec![];
        while let Some(l) = lines.next().await {
            got.push(l);
        }
        assert_eq!(got, ["one", "t\u{fffd}wo", "", "last"]);
    }
}
