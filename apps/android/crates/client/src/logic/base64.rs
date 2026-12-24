//! Base64 with its padding, as the RPC carries files.

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let all = three.iter().chain(&[0, 0]).take(3).fold(0u32, |all, b| all << 8 | u32::from(*b));
        for i in 0..4 {
            let letter = LETTERS[(all >> (18 - 6 * i) & 63) as usize];
            out.push(if i <= three.len() { letter.into() } else { '=' });
        }
    }
    out
}

/// What `text` stands for, or nothing when it isn't base64.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    const NOT: u8 = 255;
    const VALUES: [u8; 256] = {
        let (mut values, mut i) = ([NOT; 256], 0);
        while i < 64 {
            values[LETTERS[i] as usize] = i as u8;
            i += 1;
        }
        values
    };
    let text = text.trim_end_matches('=').as_bytes();
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    for four in text.chunks(4) {
        let mut all = 0u32;
        for i in 0..4 {
            let value = four.get(i).map_or(0, |b| VALUES[usize::from(*b)]);
            if value == NOT {
                return None;
            }
            all = all << 6 | u32::from(value);
        }
        out.extend_from_slice(&all.to_be_bytes()[1..four.len()]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_wrote() {
        for (plain, said) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!((encode(plain.as_bytes()).as_str(), decode(said).as_deref()), (said, Some(plain.as_bytes())));
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode(&encode(&all)), Some(all));
        assert_eq!((decode("Zm9v!"), decode("Zm9vY")), (None, None));
    }
}
