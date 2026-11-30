//! The audio of a dictation (HE-89; apps/server/src/speech/audio.ts), as plain functions: the browser's 16-bit PCM as
//! the engine's float samples, and a long recording cut at its pauses into pieces a model takes at once (T3 Code cuts
//! at what Silero hears as silence; this cuts at the quietest stretch, which is enough for one speaker at a
//! microphone).

/// The audio a dictation sends: 16 kHz mono, 16-bit little-endian PCM (`SPEECH_SAMPLE_RATE`).
pub const SAMPLE_RATE: usize = 16_000;
/// The longest dictation: five minutes (`SPEECH_MAX_SECONDS`).
pub const MAX_SECONDS: usize = 300;
/// The shortest: less than this is a tap of the button, which the engine can't take (`SPEECH_MIN_SECONDS`).
pub const MIN_SECONDS: f64 = 0.3;

/// The most bytes a dictation's PCM may be: five minutes of 16-bit samples.
pub const MAX_PCM_BYTES: usize = SAMPLE_RATE * MAX_SECONDS * 2;

/// The fewest bytes: `MIN_SECONDS` of 16-bit samples (`Math.ceil(16000 * 0.3) * 2`).
pub const MIN_PCM_BYTES: usize = 4_800 * 2;

/// Why audio was refused, or None when it is 16-bit PCM of a usable length.
pub fn pcm_problem(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some("the recording is empty".into());
    }
    if bytes.len() % 2 != 0 {
        return Some("the recording isn't 16-bit PCM".into());
    }
    if bytes.len() < MIN_PCM_BYTES {
        return Some("the recording is too short".into());
    }
    if bytes.len() > MAX_PCM_BYTES {
        return Some(format!(
            "the recording is longer than {} minutes",
            MAX_SECONDS / 60
        ));
    }
    None
}

/// Base64 as Effect's `Base64.decode` takes it: padded, line breaks ignored, stray bits in the last symbol allowed;
/// None for text that isn't.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    const BASE64: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    let stripped: String = text.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    BASE64.decode(stripped).ok()
}

/// 16-bit little-endian PCM as samples between -1 and 1 (an odd last byte is dropped).
pub fn pcm_to_float(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

/// The samples' frames the quietest stretch is looked for in: 20 ms.
const FRAME: usize = SAMPLE_RATE / 50;

/// `pcm` in pieces of at most `max` samples, each cut at the quietest 20 ms in the last 40% of the piece (a pause
/// between words, as a rule), so no word is split where the speaker paused for one.
pub fn split_at_pauses(pcm: &[f32], max: usize) -> Vec<&[f32]> {
    let mut pieces = Vec::new();
    let mut start = 0;
    while pcm.len() - start > max {
        let from = start + (max as f64 * 0.6).floor() as usize;
        // `to` may come before `from` (or before 0, in the TS) for a `max` under a frame: then nothing is looked at.
        let to = (start + max).checked_sub(FRAME);
        let mut cut = start + max;
        let mut quietest = f64::INFINITY;
        if let Some(to) = to {
            let mut at = from;
            while at <= to {
                let energy: f64 = (at..at + FRAME)
                    .map(|i| f64::from(pcm.get(i).copied().unwrap_or(0.0)).powi(2))
                    .sum();
                if energy < quietest {
                    quietest = energy;
                    cut = at + FRAME / 2;
                }
                at += FRAME;
            }
        }
        pieces.push(&pcm[start..cut]);
        start = cut;
    }
    if start < pcm.len() {
        pieces.push(&pcm[start..]);
    }
    pieces
}

/// The pieces' texts as one: trimmed, with one space between.
pub fn join_texts<S: AsRef<str>>(texts: &[S]) -> String {
    texts
        .iter()
        .map(|t| t.as_ref().trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    // audio.test.ts's cases.
    use super::*;

    #[test]
    fn takes_16_bit_pcm_of_a_third_of_a_second_to_five_minutes() {
        assert_eq!(pcm_problem(&[]).as_deref(), Some("the recording is empty"));
        assert_eq!(
            pcm_problem(&[0; 3]).as_deref(),
            Some("the recording isn't 16-bit PCM")
        );
        assert_eq!(
            pcm_problem(&vec![0; MAX_PCM_BYTES + 2]).as_deref(),
            Some("the recording is longer than 5 minutes")
        );
        assert_eq!(
            pcm_problem(&vec![0; MIN_PCM_BYTES - 2]).as_deref(),
            Some("the recording is too short")
        );
        assert_eq!(pcm_problem(&vec![0; MIN_PCM_BYTES]), None);
        assert_eq!(pcm_problem(&vec![0; MAX_PCM_BYTES]), None);
        assert_eq!(
            MIN_PCM_BYTES,
            (SAMPLE_RATE as f64 * MIN_SECONDS).ceil() as usize * 2
        );
    }

    #[test]
    fn reads_little_endian_samples_as_floats_between_minus_one_and_one() {
        let bytes = [0x00, 0x80, 0x00, 0x00, 0x00, 0x40, 0xff, 0x7f];
        assert_eq!(pcm_to_float(&bytes), [-1.0, 0.0, 0.5, 32767.0 / 32768.0]);
    }

    #[test]
    fn cuts_long_audio_at_its_quietest_stretch_never_into_more_than_the_limit() {
        // 10,000 samples of sound with a pause at 7,000–7,400.
        let pcm: Vec<f32> = (0..10_000)
            .map(|i| if (7000..7400).contains(&i) { 0.0 } else { 0.5 })
            .collect();
        let pieces = split_at_pauses(&pcm, 8000);
        assert_eq!(pieces.len(), 2);
        assert!((7000..=7400).contains(&pieces[0].len()));
        assert_eq!(pieces.iter().map(|p| p.len()).sum::<usize>(), pcm.len());
        // Short audio is one piece; very long audio is many, each within the limit.
        assert_eq!(split_at_pauses(&pcm, 20_000).len(), 1);
        let long = vec![0.1; 100_000];
        let many = split_at_pauses(&long, 8000);
        assert!(many.iter().all(|p| p.len() <= 8000));
        assert_eq!(many.iter().map(|p| p.len()).sum::<usize>(), 100_000);
    }

    #[test]
    fn reads_base64_as_effect_does() {
        assert_eq!(decode_base64("SGVsbG8="), Some(b"Hello".to_vec()));
        assert_eq!(decode_base64("SGVs\r\nbG8="), Some(b"Hello".to_vec()));
        assert_eq!(decode_base64(""), Some(vec![]));
        assert_eq!(decode_base64("not base64!"), None);
        assert_eq!(decode_base64("SGVsbG8"), None);
    }

    #[test]
    fn joins_the_pieces_texts_with_one_space() {
        assert_eq!(
            join_texts(&[" Hello there. ", "", "How are you? "]),
            "Hello there. How are you?"
        );
    }
}
