//! Snappy's raw format, decompressed (teleport/snappy.ts): LevelDB's table blocks (Chrome's localStorage) are compressed
//! with it. <https://github.com/google/snappy/blob/main/format_description.txt>. No I/O here.

/// `b` decompressed, or None when it isn't valid Snappy.
pub fn unsnappy(b: &[u8]) -> Option<Vec<u8>> {
    let at = |i: usize| b.get(i).copied().unwrap_or(0) as usize;
    let mut i = 0usize;
    let mut length = 0usize;
    let mut shift = 0u32;
    loop {
        let x = *b.get(i)?;
        i += 1;
        if shift > 28 {
            return None;
        }
        length += ((x & 0x7f) as usize) << shift;
        shift += 7;
        if x < 0x80 {
            break;
        }
    }
    let mut out = vec![0u8; length];
    let mut o = 0usize;
    while i < b.len() {
        let tag = b[i] as usize;
        i += 1;
        let kind = tag & 3;
        if kind == 0 {
            let mut len = tag >> 2;
            if len >= 60 {
                let extra = len - 59;
                len = 0;
                for k in 0..extra {
                    len += at(i + k) << (8 * k);
                }
                i += extra;
            }
            len += 1;
            if i + len > b.len() || o + len > length {
                return None;
            }
            out[o..o + len].copy_from_slice(&b[i..i + len]);
            i += len;
            o += len;
            continue;
        }
        let (len, offset) = match kind {
            1 => {
                let r = (((tag >> 2) & 7) + 4, ((tag >> 5) << 8) | at(i));
                i += 1;
                r
            }
            2 => {
                let r = ((tag >> 2) + 1, at(i) | (at(i + 1) << 8));
                i += 2;
                r
            }
            _ => {
                let r = (
                    (tag >> 2) + 1,
                    at(i) | (at(i + 1) << 8) | (at(i + 2) << 16) | (at(i + 3) << 24),
                );
                i += 4;
                r
            }
        };
        if offset == 0 || offset > o || o + len > length {
            return None;
        }
        // A copy may overlap what it writes (a run), so byte by byte.
        for k in 0..len {
            out[o + k] = out[o - offset + k];
        }
        o += len;
    }
    (o == length).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decompresses_a_literal_followed_by_a_copy() {
        // "abcabc": preamble len 6, literal "abc", copy offset 3 len 3 (2-byte offset form).
        let compressed = [0x06, 0x08, 0x61, 0x62, 0x63, 0x0a, 0x03, 0x00];
        assert_eq!(unsnappy(&compressed).as_deref(), Some(&b"abcabc"[..]));
    }

    #[test]
    fn returns_none_on_garbage() {
        assert_eq!(unsnappy(&[0xff, 0xff, 0xff]), None);
    }
}
