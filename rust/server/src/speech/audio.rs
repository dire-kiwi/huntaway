//! A dictation's sound: 16-bit samples, 16,000 a second.

const RATE: usize = 16_000;
pub const MOST: usize = RATE * 300 * 2;
pub const LEAST: usize = RATE * 3 / 10 * 2;
const FRAME: usize = RATE / 50;
/// The most a model that takes no long recordings is given at once.
pub const PIECE: usize = RATE * 30;

pub fn problem(bytes: &[u8]) -> Option<&'static str> {
    match bytes.len() {
        0 => Some("the recording is empty"),
        n if n % 2 != 0 => Some("the recording isn't 16-bit PCM"),
        n if n < LEAST => Some("the recording is too short"),
        n if n > MOST => Some("the recording is longer than 5 minutes"),
        _ => None,
    }
}
pub fn samples(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(2).map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0).collect()
}
/// Pieces of at most that many samples, each cut where it is quietest near its end.
pub fn pieces(mut left: &[f32], most: usize) -> Vec<&[f32]> {
    let mut out = vec![];
    while left.len() > most {
        let energy = |at: &usize| left[*at..at + FRAME].iter().map(|s| s * s).sum::<f32>();
        let frames = (most * 3 / 5..=most.saturating_sub(FRAME)).step_by(FRAME);
        let cut = frames.min_by(|a, b| energy(a).total_cmp(&energy(b))).map_or(most, |at| at + FRAME / 2);
        let (piece, rest) = left.split_at(cut);
        out.push(piece);
        left = rest;
    }
    if !left.is_empty() {
        out.push(left);
    }
    out
}
pub fn joined(texts: &[String]) -> String {
    texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dictations_sound() {
        let said = [0, 3, MOST + 2, LEAST - 2, LEAST, MOST].map(|n| problem(&vec![0; n]));
        let wanted = ["the recording is empty", "the recording isn't 16-bit PCM", "the recording is longer than 5 minutes", "the recording is too short"];
        assert_eq!((&said[..4], &said[4..]), (&wanted.map(Some)[..], &[None, None][..]));
        assert_eq!(samples(&[0x00, 0x80, 0x00, 0x00, 0x00, 0x40, 0xff, 0x7f]), [-1.0, 0.0, 0.5, 32767.0 / 32768.0]);
        let mut sound = vec![0.5; 10_000];
        sound[7000..7400].fill(0.0);
        let cut: Vec<usize> = pieces(&sound, 8000).iter().map(|p| p.len()).collect();
        assert!(cut.len() == 2 && (7000..=7400).contains(&cut[0]) && cut[0] + cut[1] == 10_000);
        assert_eq!(pieces(&sound, 20_000).len(), 1);
        let long = vec![0.1; 100_000];
        let many = pieces(&long, 8000);
        assert!(many.iter().all(|p| p.len() <= 8000) && many.iter().map(|p| p.len()).sum::<usize>() == 100_000);
        assert_eq!(joined(&[" Hello there. ".into(), String::new(), "How are you? ".into()]), "Hello there. How are you?");
    }
}
