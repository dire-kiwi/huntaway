//! What `speech.*` answers and takes (packages/contracts/src/speech.ts, rpc/speech.ts), field for field and in the
//! schema's order. They belong in `huntaway-protocol` once the UI's dictation (G3.4) needs them.

use serde::{Deserialize, Serialize};

/// A speech model this host can download, and whether it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechModel {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The download's size in bytes.
    pub size: u64,
    /// The languages it transcribes, as ISO 639-1 codes.
    pub languages: Vec<String>,
    pub recommended: bool,
    pub installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechPhase {
    Downloading,
    Verifying,
}

/// A model being downloaded: bytes so far, of `total`, then its checksum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechDownload {
    pub model: String,
    pub phase: SpeechPhase,
    pub received: u64,
    pub total: u64,
}

/// The last download that failed, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechFailed {
    pub model: String,
    pub reason: String,
}

/// Dictation on this host: whether it can, its models, the one it uses, and a download going or failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechStatus {
    /// None when this host can transcribe; else why not (no build of the engine for its platform, say).
    pub unsupported: Option<String>,
    pub models: Vec<SpeechModel>,
    /// The model dictation uses: the one chosen, if it is installed, else the first installed; None with none.
    pub active: Option<String>,
    pub downloading: Option<SpeechDownload>,
    /// The last download that failed, and why; cleared by the next.
    pub failed: Option<SpeechFailed>,
}

/// What a dictation heard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechTranscript {
    pub text: String,
}

/// `speech.download`'s, `speech.remove`'s and `speech.select`'s payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechModelPayload {
    pub model: String,
}

/// `speech.transcribe`'s payload: base64 of 16 kHz mono 16-bit little-endian PCM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechTranscribePayload {
    pub audio: String,
}
