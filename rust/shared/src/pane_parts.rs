//! A desktop pane's big messages in parts (HE-71).

use std::borrow::Cow;

/// The most one part of a desktop pane's message holds (HE-71): far under the server's websocket limit (16 MiB).
pub const PANE_PART: usize = 1024 * 1024;
/// The most parts a message may have: 100 MiB, the most a pane's answer could be before the limit.
pub const PANE_MAX_PARTS: usize = 100;

/// A websocket message: text, or binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneFrame<'a> {
    Text(Cow<'a, str>),
    Binary(&'a [u8]),
}

/// A desktop pane's message to the server (`/api/browser`, the `desktop` role) as the websocket messages that carry it
/// (HE-71): itself when it is at most `PANE_PART` long (in UTF-16 code units, as the TypeScript counts), else
/// `{"parts":n}` and its UTF-8 in `n` binary parts, which the server's `PaneJoin` puts back together. A DevTools answer
/// (a whole page's accessibility tree, a screenshot) can be tens of MiB, more than the server's websocket takes in one
/// message. None when it would take more than `PANE_MAX_PARTS`.
pub fn pane_parts(text: &str) -> Option<Vec<PaneFrame<'_>>> {
    if text.len() <= PANE_PART || crate::js::utf16_len(text) <= PANE_PART {
        return Some(vec![PaneFrame::Text(Cow::Borrowed(text))]);
    }
    let bytes = text.as_bytes();
    let n = bytes.len().div_ceil(PANE_PART);
    if n > PANE_MAX_PARTS {
        return None;
    }
    let mut parts = vec![PaneFrame::Text(Cow::Owned(format!("{{\"parts\":{n}}}")))];
    parts.extend(bytes.chunks(PANE_PART).map(PaneFrame::Binary));
    Some(parts)
}

/// The number of parts a `{"parts":n}` header announces (1 to 3 digits), if `frame` is one.
fn header(frame: &str) -> Option<usize> {
    let digits = frame.strip_prefix("{\"parts\":")?.strip_suffix('}')?;
    if digits.is_empty() || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// `TextDecoder`'s `decode`: invalid UTF-8 as U+FFFD, and a leading byte order mark dropped.
fn decode(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_owned()
}

/// The server's side of `pane_parts`: given each websocket message in turn, the pane's message once it is whole. A
/// pane sends a message's parts one after another, so only one is ever being put together.
#[derive(Debug, Default)]
pub struct PaneJoin {
    left: usize,
    parts: Vec<u8>,
}

impl PaneJoin {
    pub fn new() -> PaneJoin {
        PaneJoin::default()
    }

    /// The message `frame` completes, if any; a part that doesn't fit what came before is dropped.
    pub fn push(&mut self, frame: PaneFrame<'_>) -> Option<String> {
        match frame {
            PaneFrame::Text(text) => self.push_text(&text),
            PaneFrame::Binary(bytes) => self.push_binary(bytes),
        }
    }

    /// `push` of a text message.
    pub fn push_text(&mut self, frame: &str) -> Option<String> {
        self.parts.clear();
        match header(frame) {
            Some(n) if (1..=PANE_MAX_PARTS).contains(&n) => {
                self.left = n;
                None
            }
            _ => {
                self.left = 0;
                Some(frame.to_owned())
            }
        }
    }

    /// `push` of a binary message.
    pub fn push_binary(&mut self, frame: &[u8]) -> Option<String> {
        if self.left == 0 {
            return Some(decode(frame));
        }
        self.parts.extend_from_slice(frame);
        self.left -= 1;
        if self.left > 0 {
            return None;
        }
        Some(decode(&std::mem::take(&mut self.parts)))
    }
}

// A desktop pane's big answers in parts (HE-71): what `pane_parts` splits, `PaneJoin` gives back as it was
// (packages/shared's paneParts.test.ts).
#[cfg(test)]
mod tests {
    use super::*;

    fn joined(frames: Vec<PaneFrame<'_>>) -> Vec<String> {
        let mut join = PaneJoin::new();
        frames.into_iter().filter_map(|f| join.push(f)).collect()
    }

    fn text(s: &str) -> PaneFrame<'_> {
        PaneFrame::Text(Cow::Borrowed(s))
    }

    #[test]
    fn sends_a_message_that_fits_as_it_is() {
        let m = r#"{"id":1,"result":{}}"#;
        assert_eq!(pane_parts(m), Some(vec![text(m)]));
        assert_eq!(joined(vec![text(m)]), [m]);
    }

    #[test]
    fn splits_a_big_one_into_binary_parts_that_join_again_characters_split_across_parts_and_all() {
        // "é" is two bytes and "😀" four, so the parts' edges fall inside characters.
        let value = "é😀x".repeat(PANE_PART / 2);
        let message = serde_json::json!({ "id": 7, "result": { "value": value } }).to_string();
        let parts = pane_parts(&message).unwrap_or_default();
        assert_eq!(
            parts[0],
            text(&format!("{{\"parts\":{}}}", parts.len() - 1))
        );
        assert!(parts.len() - 1 > 2);
        assert!(
            parts[1..]
                .iter()
                .all(|p| matches!(p, PaneFrame::Binary(b) if b.len() <= PANE_PART))
        );
        assert_eq!(joined(parts), [message]);
    }

    #[test]
    fn passes_on_the_messages_before_and_after_one_in_parts() {
        let big = serde_json::json!({ "id": 2, "result": { "value": "a".repeat(PANE_PART * 2) } })
            .to_string();
        let event = r#"{"method":"Page.loadEventFired","params":{}}"#;
        let mut frames = vec![text(event)];
        frames.extend(pane_parts(&big).unwrap_or_default());
        frames.push(text(event));
        assert_eq!(joined(frames), [event, big.as_str(), event]);
    }

    #[test]
    fn wont_split_one_over_the_most_parts() {
        assert_eq!(
            pane_parts(&"a".repeat(PANE_PART * PANE_MAX_PARTS + 1)),
            None
        );
    }
}
