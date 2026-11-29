//! The speech engine's real process (apps/server/src/speech/SpeechEngine.test.ts's cases), this crate's binary under
//! huntaway-machine's `SpeechEngine`, with no model: it hashes a file, says why it can't load a model that isn't there,
//! and is still there for the next request after a failed one. transcribe.cpp is the library `pnpm install` put in the
//! checkout's node_modules (or `TRANSCRIBE_LIBRARY`).
//!
//! With `HUNTAWAY_SPEECH_TEST_MODEL` set to a GGUF model's file (one of the catalog's, downloaded by hand), a recording
//! is transcribed with it too: `HUNTAWAY_SPEECH_TEST_PCM`, 16 kHz mono 16-bit PCM (`ffmpeg -i x.wav -f s16le -ac 1 -ar
//! 16000 x.pcm`), whose transcript must contain `HUNTAWAY_SPEECH_TEST_TEXT`; else two seconds of silence, which must
//! transcribe without an error.

use std::path::PathBuf;

use base64::Engine as _;
use huntaway_machine::speech::{Engine, SpeechEngine};
use sha2::{Digest, Sha256};

fn engine() -> SpeechEngine {
    SpeechEngine::new(
        PathBuf::from(env!("CARGO_BIN_EXE_huntaway-speech-worker")),
        vec![],
        "linux-x64",
    )
}

/// Whether the worker finds transcribe.cpp: `TRANSCRIBE_LIBRARY`, or the checkout's node packages.
fn engine_installed() -> bool {
    std::env::var_os("TRANSCRIBE_LIBRARY").is_some_and(|p| !p.is_empty())
        || PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .any(|d| {
                d.join("node_modules/.pnpm").read_dir().is_ok_and(|mut e| {
                    e.any(|e| {
                        e.is_ok_and(|e| {
                            e.file_name()
                                .to_string_lossy()
                                .starts_with("@transcribe-cpp+")
                        })
                    })
                })
            })
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[tokio::test]
async fn runs_in_a_process_of_its_own_and_answers_each_request_in_turn() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    let file = dir.path().join("model.gguf");
    let bytes = b"not really a model";
    std::fs::write(&file, bytes).unwrap();
    assert_eq!(engine.sha256(file.clone()).await.unwrap(), hex(bytes));
    let missing = engine
        .transcribe(dir.path().join("model.gguf.none"), b64(&[0; 320]))
        .await
        .unwrap_err();
    let garbled = engine
        .transcribe(file.clone(), b64(&[0; 320]))
        .await
        .unwrap_err();
    if engine_installed() {
        assert!(missing.ends_with("file not found (status 3)"), "{missing}");
        assert!(garbled.ends_with("gguf load error (status 4)"), "{garbled}");
    } else {
        // CI's `cargo test` runs without the checkout's node packages: the worker says the engine isn't there.
        eprintln!("transcribe.cpp isn't installed (pnpm install): only its absence is checked");
        assert!(
            missing.starts_with("No transcribe.cpp native library found"),
            "{missing}"
        );
        assert_eq!(garbled, missing);
    }
    // Still answering after the failures.
    assert_eq!(engine.sha256(file).await.unwrap().len(), 64);
}

#[tokio::test]
async fn a_request_given_up_on_leaves_no_answer_for_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine();
    // A large file (sparse, so it takes no room) whose hash takes long enough to give up on.
    let big = dir.path().join("big.gguf");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(2_000_000_000)
        .unwrap();
    let small = dir.path().join("small.gguf");
    std::fs::write(&small, b"small").unwrap();
    let want = hex(b"small");

    // With the worker up, a request for the big file runs until it waits for its answer (so the worker has it), and is
    // given up on.
    assert_eq!(engine.sha256(small.clone()).await.unwrap(), want);
    {
        use futures_util::FutureExt;
        let slow = engine.sha256(big);
        assert!(slow.now_or_never().is_none());
    }
    assert_eq!(engine.sha256(small.clone()).await.unwrap(), want);
    assert_eq!(engine.sha256(small).await.unwrap(), want);
}

#[tokio::test]
async fn without_the_library_a_transcription_says_why_and_hashing_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let engine = SpeechEngine::new(
        PathBuf::from("/usr/bin/env"),
        vec![
            "TRANSCRIBE_LIBRARY=/nonexistent/libtranscribe.so".into(),
            env!("CARGO_BIN_EXE_huntaway-speech-worker").into(),
        ],
        "linux-x64",
    );
    let file = dir.path().join("m.gguf");
    std::fs::write(&file, b"m").unwrap();
    assert_eq!(
        engine
            .transcribe(file.clone(), b64(&[0; 320]))
            .await
            .unwrap_err(),
        "TRANSCRIBE_LIBRARY points at a missing file: /nonexistent/libtranscribe.so"
    );
    assert_eq!(engine.sha256(file).await.unwrap(), hex(b"m"));
}

#[tokio::test]
async fn a_worker_that_cant_start_says_so_and_the_next_request_tries_again() {
    let engine = SpeechEngine::new(
        PathBuf::from("/nonexistent/huntaway-speech-worker"),
        vec![],
        "linux-x64",
    );
    let e = engine.sha256(PathBuf::from("/x")).await.unwrap_err();
    assert!(e.starts_with("the speech engine couldn't start: "), "{e}");
    let e = engine.sha256(PathBuf::from("/x")).await.unwrap_err();
    assert!(e.starts_with("the speech engine couldn't start: "), "{e}");
    assert_eq!(engine.unsupported(), None);
    assert_eq!(
        SpeechEngine::new(PathBuf::from("/x"), vec![], "freebsd-x64").unsupported(),
        Some("transcribe.cpp has no build for freebsd-x64".into())
    );
}

#[tokio::test]
async fn a_worker_that_exits_fails_its_request_with_what_it_said() {
    // A "worker" that says something on stderr and exits without answering.
    let engine = SpeechEngine::new(
        PathBuf::from("/bin/sh"),
        vec!["-c".into(), "read line; echo 'it broke' >&2; exit 3".into()],
        "linux-x64",
    );
    let e = engine.sha256(PathBuf::from("/x")).await.unwrap_err();
    assert_eq!(e, "the speech engine exited (3): it broke");
}

#[tokio::test]
async fn transcribes_with_a_real_model_when_one_is_given() {
    let Some(model) = std::env::var_os("HUNTAWAY_SPEECH_TEST_MODEL") else {
        eprintln!("skipped: HUNTAWAY_SPEECH_TEST_MODEL names no model");
        return;
    };
    let engine = engine();
    let pcm = match std::env::var_os("HUNTAWAY_SPEECH_TEST_PCM") {
        Some(p) => std::fs::read(p).unwrap(),
        None => vec![0; 16_000 * 2 * 2],
    };
    let text = engine
        .transcribe(PathBuf::from(model), b64(&pcm))
        .await
        .unwrap();
    if let Ok(want) = std::env::var("HUNTAWAY_SPEECH_TEST_TEXT") {
        assert!(
            text.to_lowercase().contains(&want.to_lowercase()),
            "{text:?} has no {want:?}"
        );
    }
}
