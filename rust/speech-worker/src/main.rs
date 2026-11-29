//! The speech engine's process (HE-89; apps/server/src/speech-worker.ts): the server starts it (huntaway-machine's
//! `speech::SpeechEngine`) when a dictation needs it and stops it once it has been idle a while, so the model's memory is
//! given back. transcribe.cpp runs native code, which can crash; here that ends this process, not the server.
//!
//! Its stdin is one JSON request a line (`WorkerRequest`): a model's file and the audio to transcribe, as base64 of
//! 16 kHz mono 16-bit PCM, or a downloaded model's file to hash. It answers each on a line of stdout (`WorkerAnswer`),
//! in order, with the request's id. The model loaded stays loaded for the next request; a request for another file
//! loads that one instead. Its stdin closed, it exits 0.

mod transcribe;

use std::io::{BufRead, Read, Write};
use std::path::PathBuf;

use huntaway_speech_worker::audio::{decode_base64, join_texts, pcm_to_float, split_at_pauses};
use huntaway_speech_worker::protocol::{Ask, NOT_A_REQUEST, WorkerAnswer, WorkerRequest};
use sha2::{Digest, Sha256};

use crate::transcribe::{BACKEND_AUTO, BACKEND_CPU, Engine, Model};

/// The most samples a model not made for long audio is given at once: 30 seconds, as T3 Code gives them.
const PIECE: usize = 16_000 * 30;

/// The SHA-256 of the file `path`, in hex, read a megabyte at a time.
fn sha256(path: &str) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("{e}: {path}"))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("{e}: {path}"))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The engine, loaded on the first transcription; a failure to load it is kept, as `native.js` keeps a backend's.
struct Worker {
    engine: Option<Result<&'static Engine, String>>,
    /// The model loaded, and its file.
    loaded: Option<(String, Model<'static>)>,
}

impl Worker {
    fn engine(&mut self) -> Result<&'static Engine, String> {
        self.engine
            .get_or_insert_with(|| {
                let override_path = std::env::var_os("TRANSCRIBE_LIBRARY")
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from);
                let mut roots = Vec::new();
                if let Some(dir) = std::env::current_exe()
                    .ok()
                    .and_then(|e| e.parent().map(PathBuf::from))
                {
                    roots.push(dir);
                }
                if let Ok(cwd) = std::env::current_dir() {
                    roots.push(cwd);
                }
                let resolved = transcribe::resolve(override_path.as_deref(), &roots)?;
                // The engine lives as long as the process: models borrow it.
                Engine::load(&resolved).map(|e| &*Box::leak(Box::new(e)))
            })
            .clone()
    }

    /// The model in `path`, loaded once: on the backend transcribe.cpp picks (a GPU, if it has one), else on the CPU.
    fn model(&mut self, path: &str) -> Result<&Model<'static>, String> {
        if self.loaded.as_ref().is_some_and(|(p, _)| p == path) {
            return Ok(&self.loaded.as_ref().expect("just checked").1);
        }
        self.loaded = None;
        let engine = self.engine()?;
        let model = engine
            .load_model(path, BACKEND_AUTO)
            .or_else(|_| engine.load_model(path, BACKEND_CPU))?;
        Ok(&self.loaded.insert((path.to_owned(), model)).1)
    }

    fn transcribe(&mut self, model: &str, audio: &str) -> Result<String, String> {
        let model = self.model(model)?;
        let bytes = decode_base64(audio).ok_or_else(|| "the audio isn't base64".to_string())?;
        let pcm = pcm_to_float(&bytes);
        let max_ms = model.max_audio_ms()?;
        let max = if max_ms > 0 {
            PIECE.min(usize::try_from(max_ms * 16 / 2).unwrap_or(PIECE))
        } else {
            PIECE
        };
        let pieces = if model.long_form() && max_ms == 0 {
            vec![&pcm[..]]
        } else {
            split_at_pauses(&pcm, max)
        };
        let texts = pieces
            .into_iter()
            .map(|piece| model.transcribe(piece))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(join_texts(&texts))
    }

    fn answer(&mut self, line: &str) -> WorkerAnswer {
        let Ok(request) = serde_json::from_str::<WorkerRequest>(line) else {
            return WorkerAnswer {
                id: NOT_A_REQUEST,
                result: Err("the request isn't one".into()),
            };
        };
        let result = match &request.ask {
            Ask::Sha256 { path } => sha256(path),
            Ask::Transcribe { model, audio } => self.transcribe(model, audio),
        };
        WorkerAnswer {
            id: request.id,
            result,
        }
    }
}

fn main() {
    let mut worker = Worker {
        engine: None,
        loaded: None,
    };
    let stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.split(b'\n') {
        let Ok(line) = line else { break };
        let line = String::from_utf8_lossy(&line);
        if line.trim().is_empty() {
            continue;
        }
        let answer = worker.answer(&line);
        if writeln!(stdout, "{}", answer.to_line())
            .and_then(|()| stdout.flush())
            .is_err()
        {
            break;
        }
    }
    // Its stdin closed: the server is done with it. The model is left to the process's end, as the TS worker leaves it.
    std::process::exit(0);
}
