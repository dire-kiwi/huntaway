//! What is said rather than typed (apps/web/src/speech/recorder.ts): the sound as a host takes it, and its words put in
//! what is being written.

/// How many samples a second a host takes, and the shortest and longest recording in seconds.
pub const RATE: u32 = 16_000;
pub const LEAST: f32 = 0.3;
pub const MOST: u64 = 300;

/// `samples` as 16-bit numbers, the low byte first.
pub fn pcm16(samples: &[f32]) -> Vec<u8> {
    let number = |s: &f32| {
        let s = s.clamp(-1.0, 1.0);
        (s * if s < 0.0 { 32_768.0 } else { 32_767.0 }).round() as i16
    };
    samples.iter().flat_map(|s| number(s).to_le_bytes()).collect()
}

/// `text` with what was heard in the place of `start..end`, and where the caret goes.
pub fn insert(text: &str, start: usize, end: usize, heard: &str) -> (String, usize) {
    let said = heard.trim();
    if said.is_empty() {
        return (text.to_owned(), end);
    }
    let (before, after) = (&text[..start], &text[end..]);
    let lead = if before.is_empty() || before.ends_with(char::is_whitespace) { "" } else { " " };
    let joins = |c: char| c.is_whitespace() || ".,;:!?)".contains(c);
    let trail = if after.is_empty() || after.starts_with(joins) { "" } else { " " };
    (format!("{before}{lead}{said}{trail}{after}"), before.len() + lead.len() + said.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_heard_joins_what_is_written() {
        assert_eq!(insert("Please it", 6, 6, " do "), ("Please do it".into(), 9));
        assert_eq!(insert("ab", 1, 1, "x"), ("a x b".into(), 3));
        assert_eq!(insert("Say (this).", 5, 9, "that"), ("Say ( that).".into(), 10));
        assert_eq!(insert("keep", 0, 4, "  "), ("keep".into(), 4), "silence replaces nothing");
    }

    #[test]
    fn samples_keep_to_their_range() {
        assert_eq!(pcm16(&[0.0, 1.0, -1.0, 7.0]), [0, 0, 0xff, 0x7f, 0, 0x80, 0xff, 0x7f]);
    }
}
