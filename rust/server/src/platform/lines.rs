//! Whole lines out of text that comes in pieces.

#[derive(Debug, Default)]
pub struct Lines {
    buffer: Vec<u8>,
    /// What was given out already, until the buffer is cleared of it.
    given: usize,
    /// How far there is no other end of a line.
    looked: usize,
}
impl Lines {
    pub fn add(&mut self, piece: &[u8]) {
        self.buffer.extend_from_slice(piece);
    }
    /// The next whole line, without its end.
    pub fn next(&mut self) -> Option<&[u8]> {
        let Some(at) = self.buffer[self.looked..].iter().position(|b| *b == b'\n') else {
            // Only here, once for all the lines there were: a line at a time would move the rest each time.
            self.buffer.drain(..self.given);
            self.given = 0;
            self.looked = self.buffer.len();
            return None;
        };
        let (from, end) = (self.given, self.looked + at);
        (self.given, self.looked) = (end + 1, end + 1);
        Some(&self.buffer[from..end])
    }
    /// How long the line is that has no end yet.
    pub fn waiting(&self) -> usize {
        self.buffer.len() - self.given
    }
    /// What there is after the last whole line, taken out.
    pub fn rest(&mut self) -> Vec<u8> {
        let rest = self.buffer.split_off(self.given);
        *self = Self::default();
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_put_together_again() {
        let mut lines = Lines::default();
        let mut got = vec![];
        for piece in ["a", "b\n\nc", "d", "\ne\nf"] {
            lines.add(piece.as_bytes());
            while let Some(line) = lines.next() {
                got.push(String::from_utf8(line.to_vec()).unwrap());
            }
        }
        assert_eq!(got, ["ab", "", "cd", "e"]);
        assert_eq!((lines.waiting(), lines.rest(), lines.next()), (1, b"f".to_vec(), None));
    }
}
