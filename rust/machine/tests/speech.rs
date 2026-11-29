//! Dictation's models and transcribing (apps/server/src/speech/Speech.test.ts's cases): models served by a fake HTTP
//! client, never Hugging Face's, and a fake engine that hashes the file itself and "hears" which file it was given.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use huntaway_machine::speech::{
    CatalogModel, Engine, Fail, Http, HttpResponse, Speech, SpeechPhase, model_url,
};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::errors::RpcError;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

const BYTES: &[u8] = b"a speech model, in GGUF";

fn sha_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn model(id: &str, sha256: &str) -> CatalogModel {
    CatalogModel {
        id: format!("test/{id}"),
        revision: "r1".into(),
        name: id.into(),
        description: format!("The {id} model"),
        filename: format!("{id}.gguf"),
        size: BYTES.len() as u64,
        sha256: sha256.into(),
        languages: vec!["en".into()],
        recommended: false,
    }
}

/// The test's HTTP server: a model's bytes at its URL, once `gate` is open.
struct FakeHttp {
    served: HashMap<String, Vec<u8>>,
    gate: watch::Receiver<bool>,
}

impl Http for FakeHttp {
    fn get(&self, url: &str) -> BoxFuture<'static, Result<HttpResponse, String>> {
        let bytes = self.served.get(url).cloned();
        let mut gate = self.gate.clone();
        Box::pin(async move {
            let _ = gate.wait_for(|open| *open).await;
            Ok(match bytes {
                None => HttpResponse {
                    status: 404,
                    body: futures_util::stream::iter([Ok(b"not found".to_vec())]).boxed(),
                },
                Some(b) => HttpResponse {
                    status: 200,
                    body: futures_util::stream::iter([Ok(b)]).boxed(),
                },
            })
        })
    }
}

/// An engine that hashes the file itself and hears which file it was given.
struct FakeEngine {
    unsupported: Option<String>,
    heard: Mutex<Vec<PathBuf>>,
}

impl Engine for FakeEngine {
    fn unsupported(&self) -> Option<String> {
        self.unsupported.clone()
    }

    fn transcribe(&self, model: PathBuf, _audio: String) -> BoxFuture<'_, Result<String, String>> {
        let name = model.file_name().unwrap().to_string_lossy().into_owned();
        self.heard.lock().unwrap().push(model);
        Box::pin(async move { Ok(format!("  heard with {name}  ")) })
    }

    fn sha256(&self, path: PathBuf) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            std::fs::read(&path)
                .map(|b| sha_of(&b))
                .map_err(|e| e.to_string())
        })
    }
}

struct Test {
    speech: Arc<Speech>,
    engine: Arc<FakeEngine>,
    gate: watch::Sender<bool>,
    _dir: tempfile::TempDir,
}

fn test_speech(catalog: Vec<CatalogModel>, unsupported: Option<&str>) -> Test {
    let dir = tempfile::tempdir().unwrap();
    let served = catalog
        .iter()
        .filter(|m| m.revision != "gone")
        .map(|m| (model_url(m), BYTES.to_vec()))
        .collect();
    let (gate, gate_rx) = watch::channel(true);
    let engine = Arc::new(FakeEngine {
        unsupported: unsupported.map(String::from),
        heard: Mutex::default(),
    });
    let speech = Speech::new(
        catalog,
        dir.path(),
        Arc::new(Db::memory(Arc::new(Events::new()))),
        engine.clone(),
        Arc::new(FakeHttp {
            served,
            gate: gate_rx,
        }),
    );
    Test {
        speech,
        engine,
        gate,
        _dir: dir,
    }
}

/// Base64 of `bytes` zero bytes: silence, as 16-bit PCM.
fn audio(bytes: usize) -> String {
    use std::fmt::Write;
    // Base64 of zero bytes, by hand: every three zero bytes are "AAAA".
    assert_eq!(bytes % 3, 0);
    let mut s = String::new();
    for _ in 0..bytes / 3 {
        let _ = write!(s, "AAAA");
    }
    s
}

fn tag(f: Fail) -> &'static str {
    match f {
        Fail::Error(RpcError::NotFound { .. }) => "NotFound",
        Fail::Error(RpcError::Conflict { .. }) => "Conflict",
        Fail::Error(RpcError::Unavailable { .. }) => "Unavailable",
        Fail::Error(RpcError::Invalid { .. }) => "Invalid",
        other => panic!("not expected: {other:?}"),
    }
}

fn files_in(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn downloads_a_model_checks_it_uses_it_and_transcribes_with_it() {
    let sha = sha_of(BYTES);
    let t = test_speech(vec![model("small", &sha), model("large", &sha)], None);
    let speech = &t.speech;
    let before = speech.status().unwrap();
    assert_eq!(
        before
            .models
            .iter()
            .map(|m| (m.id.as_str(), m.installed))
            .collect::<Vec<_>>(),
        [("test/small", false), ("test/large", false)]
    );
    assert_eq!(before.active, None);
    let none = speech.transcribe(audio(16_002)).await.unwrap_err();
    assert_eq!(tag(none), "Unavailable");

    let started = speech.download("test/large").await.unwrap();
    let going = started.downloading.unwrap();
    assert_eq!(going.model, "test/large");
    assert_eq!(going.phase, SpeechPhase::Downloading);
    speech.settled().await;
    let after = speech.status().unwrap();
    assert_eq!(after.downloading, None);
    assert_eq!(after.failed, None);
    assert_eq!(after.active.as_deref(), Some("test/large"));
    assert_eq!(
        after.models.iter().map(|m| m.installed).collect::<Vec<_>>(),
        [false, true]
    );
    assert_eq!(files_in(speech.dir()), ["large.gguf"]);

    let heard = speech.transcribe(audio(16_002)).await.unwrap();
    assert_eq!(heard.text, "heard with large.gguf");
    assert_eq!(
        *t.engine.heard.lock().unwrap(),
        [speech.dir().join("large.gguf")]
    );

    // A second model is used once it is in; the first can be chosen again, and removed.
    speech.download("test/small").await.unwrap();
    speech.settled().await;
    assert_eq!(
        speech.status().unwrap().active.as_deref(),
        Some("test/small")
    );
    assert_eq!(
        speech.select("test/large").unwrap().active.as_deref(),
        Some("test/large")
    );
    assert_eq!(
        speech.remove("test/large").unwrap().active.as_deref(),
        Some("test/small")
    );
    assert_eq!(
        speech.select("test/large").unwrap_err(),
        Fail::Error(RpcError::not_found("installed speech model", "test/large"))
    );
    assert_eq!(
        speech.download("test/none").await.unwrap_err(),
        Fail::Error(RpcError::not_found("speech model", "test/none"))
    );
    // An installed model is chosen at once, with no download.
    let again = speech.download("test/small").await.unwrap();
    assert_eq!(again.downloading, None);
    assert_eq!(again.active.as_deref(), Some("test/small"));
}

#[tokio::test]
async fn keeps_nothing_of_a_download_whose_checksum_or_size_is_wrong_and_says_why() {
    let bad = model("bad", &"0".repeat(64));
    let mut missing = model("missing", &"0".repeat(64));
    missing.revision = "gone".into();
    let mut short = model("short", &sha_of(BYTES));
    short.size += 1;
    let mut long = model("long", &sha_of(BYTES));
    long.size -= 1;
    let t = test_speech(vec![bad, missing, short, long], None);
    let speech = &t.speech;

    speech.download("test/bad").await.unwrap();
    speech.settled().await;
    let s = speech.status().unwrap();
    let failed = s.failed.unwrap();
    assert_eq!(failed.model, "test/bad");
    assert!(failed.reason.contains("SHA-256"), "{}", failed.reason);
    assert_eq!(s.active, None);
    assert_eq!(files_in(speech.dir()), Vec::<String>::new());

    speech.download("test/missing").await.unwrap();
    speech.settled().await;
    let reason = speech.status().unwrap().failed.unwrap().reason;
    assert!(reason.contains("HTTP 404"), "{reason}");

    speech.download("test/short").await.unwrap();
    speech.settled().await;
    assert_eq!(
        speech.status().unwrap().failed.unwrap().reason,
        "downloaded 23 bytes of it, not 24"
    );
    speech.download("test/long").await.unwrap();
    speech.settled().await;
    assert_eq!(
        speech.status().unwrap().failed.unwrap().reason,
        "the download is bigger than the model's 22 bytes"
    );
    assert_eq!(files_in(speech.dir()), Vec::<String>::new());
}

#[tokio::test]
async fn downloads_one_model_at_a_time_and_a_cancel_stops_it() {
    let sha = sha_of(BYTES);
    let t = test_speech(vec![model("a", &sha), model("b", &sha)], None);
    let speech = &t.speech;
    t.gate.send_replace(false);
    speech.download("test/a").await.unwrap();
    let second = speech.download("test/b").await.unwrap_err();
    assert_eq!(
        second,
        Fail::Error(RpcError::Conflict {
            reason: huntaway_protocol::contracts::ConflictReason::AlreadyRunning,
            detail: "test/a is downloading".into()
        })
    );
    // Let it start and wait at the gate, then cancel it.
    tokio::task::yield_now().await;
    let cancelled = speech.cancel().await.unwrap();
    assert_eq!(cancelled.downloading, None);
    assert_eq!(cancelled.failed, None);
    assert!(cancelled.models.iter().all(|m| !m.installed));
    assert_eq!(files_in(speech.dir()), Vec::<String>::new());
    // Cancelled before it had begun: settled too.
    t.gate.send_replace(true);
    speech.download("test/b").await.unwrap();
    let cancelled = speech.cancel().await.unwrap();
    assert_eq!(cancelled.downloading, None);
    assert!(cancelled.models.iter().all(|m| !m.installed));
}

#[tokio::test]
async fn neither_downloads_nor_transcribes_where_the_engine_has_no_build() {
    let t = test_speech(vec![model("x", &"0".repeat(64))], Some("no build here"));
    let speech = &t.speech;
    assert_eq!(
        speech.transcribe(audio(16_002)).await.unwrap_err(),
        Fail::Error(RpcError::Unavailable {
            what: "dictation".into(),
            reason: "no build here".into()
        })
    );
    assert_eq!(
        speech.status().unwrap().unsupported.as_deref(),
        Some("no build here")
    );
    assert_eq!(
        tag(speech.download("test/x").await.unwrap_err()),
        "Unavailable"
    );
}

#[tokio::test]
async fn refuses_audio_that_isnt_16_bit_pcm() {
    let t = test_speech(vec![], None);
    let speech = &t.speech;
    assert_eq!(
        speech.transcribe(audio(3)).await.unwrap_err(),
        Fail::Error(RpcError::invalid("audio", "the recording isn't 16-bit PCM"))
    );
    assert_eq!(
        speech.transcribe("not base64!".into()).await.unwrap_err(),
        Fail::Error(RpcError::invalid("audio", "the audio isn't base64"))
    );
    assert_eq!(
        speech.transcribe(String::new()).await.unwrap_err(),
        Fail::Error(RpcError::invalid("audio", "the recording is empty"))
    );
    assert_eq!(
        speech.transcribe(audio(9_594)).await.unwrap_err(),
        Fail::Error(RpcError::invalid("audio", "the recording is too short"))
    );
    assert_eq!(
        speech.transcribe(audio(9_600)).await.unwrap_err(),
        Fail::Error(RpcError::Unavailable {
            what: "dictation".into(),
            reason: "no speech model is installed: download one in Settings → Voice input".into()
        })
    );
}

/// The real HTTP client, against Hugging Face, with `HUNTAWAY_SPEECH_TEST_NETWORK=1`: a small file of a catalog model's
/// repository (its `.gitattributes`), at its pinned revision, through the redirects, refused for being bigger than the
/// one byte this entry says it is. No model is downloaded.
#[tokio::test]
async fn the_real_client_reaches_hugging_face_when_asked_to() {
    if std::env::var_os("HUNTAWAY_SPEECH_TEST_NETWORK").is_none() {
        eprintln!("skipped: HUNTAWAY_SPEECH_TEST_NETWORK is not set");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut m = huntaway_machine::speech::catalog().pop().unwrap();
    m.filename = ".gitattributes".into();
    m.size = 1;
    let engine = Arc::new(FakeEngine {
        unsupported: None,
        heard: Mutex::default(),
    });
    let speech = Speech::new(
        vec![m.clone()],
        dir.path(),
        Arc::new(Db::memory(Arc::new(Events::new()))),
        engine,
        Arc::new(huntaway_machine::speech::ReqwestHttp::new()),
    );
    speech.download(&m.id).await.unwrap();
    speech.settled().await;
    assert_eq!(
        speech.status().unwrap().failed.unwrap().reason,
        "the download is bigger than the model's 1 bytes"
    );
}
