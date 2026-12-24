use tokio::sync::Notify;

use super::*;
use crate::error::Error;
use crate::testing::{Board, board, script};

const BYTES: &[u8] = b"a speech model, in GGUF";

struct Site {
    board: Board,
    /// The models are given once this is told, when they wait for it.
    go: Arc<Notify>,
}
/// A board whose models are a site's of the test's own, and whose engine is a script.
async fn site(waits: bool, models: &[(&str, &str)]) -> Site {
    let board = board().await;
    let go = Arc::new(Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let wait = go.clone();
    let give = async move || {
        if waits {
            wait.notified().await;
        }
        BYTES
    };
    let router = axum::Router::new().route("/model", axum::routing::get(give));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let model = |(name, path): &(&str, &str)| Model {
        id: format!("test/{name}"),
        url: format!("http://{at}/{path}"),
        name: "A model",
        description: "",
        filename: format!("{name}.gguf"),
        size: i64::try_from(BYTES.len()).unwrap(),
        sha256: if *name == "bad" { "0".repeat(64) } else { hex::encode(Sha256::digest(BYTES)) },
        languages: vec!["en".into()],
        recommended: false,
    };
    let engine = format!("{}/engine", board.config.home);
    // It says first what isn't an answer, then the model it was asked with; and it is over once one is called "crash".
    script(
        &engine,
        "#!/bin/sh\necho started >> \"$0.starts\"\nwhile read -r line; do\n  echo loading\n  case \"$line\" in\n    *crash*) echo 'out of memory' >&2; exit 3 ;;\n    *none*) echo '{\"error\": \"no such sound\"}' ;;\n    *) echo '{\"text\": \"  heard it  \"}' ;;\n  esac\ndone\n",
    );
    let setup = Setup { models: models.iter().map(model).collect(), engine: Ok(vec![engine]) };
    assert!(board.speech.setup.set(setup).is_ok());
    Site { board, go }
}
impl Site {
    async fn settled(&self) -> SpeechStatus {
        let task = held(&self.board.speech.downloads).task.take();
        task.unwrap().await.unwrap();
        status(&self.board).unwrap()
    }
    fn files(&self) -> Vec<String> {
        let names = std::fs::read_dir(self.board.dir.file("speech/models")).unwrap();
        names.map(|n| n.unwrap().file_name().into_string().unwrap()).collect()
    }
}
fn sound() -> String {
    STANDARD.encode(vec![0; audio::LEAST])
}

#[tokio::test]
async fn models_are_downloaded_chosen_and_removed() {
    let s = site(false, &[("small", "model"), ("large", "model")]).await;
    let b = &s.board;
    assert_eq!(status(b).unwrap().models.iter().map(|m| m.installed).collect::<Vec<_>>(), [false, false]);
    assert!(matches!(transcribe(b, &sound()).await, Err(Error::Unavailable { .. })));
    assert_eq!(download(b, "test/large").unwrap().downloading.unwrap().model, "test/large");
    let after = s.settled().await;
    assert_eq!((after.downloading, after.failed, after.active.as_deref()), (None, None, Some("test/large")));
    assert_eq!(s.files(), ["large.gguf"]);
    download(b, "test/small").unwrap();
    assert_eq!(s.settled().await.active.as_deref(), Some("test/small"));
    assert_eq!(select(b, "test/large").unwrap().active.as_deref(), Some("test/large"));
    assert_eq!(remove(b, "test/large").unwrap().active.as_deref(), Some("test/small"));
    assert!(matches!(select(b, "test/large"), Err(Error::NotFound { .. })));
    assert!(matches!(download(b, "test/none"), Err(Error::NotFound { .. })));
}

#[tokio::test]
async fn a_download_that_goes_wrong_leaves_nothing() {
    let s = site(false, &[("bad", "model"), ("missing", "nowhere")]).await;
    download(&s.board, "test/bad").unwrap();
    let after = s.settled().await;
    assert!(after.active.is_none() && after.failed.unwrap().reason.starts_with("its SHA-256 is "));
    assert!(s.files().is_empty());
    download(&s.board, "test/missing").unwrap();
    assert_eq!(s.settled().await.failed.unwrap().reason, "downloading it: HTTP 404");
}

#[tokio::test]
async fn a_download_can_be_given_up() {
    let s = site(true, &[("a", "model"), ("b", "model")]).await;
    download(&s.board, "test/a").unwrap();
    assert!(matches!(download(&s.board, "test/b"), Err(Error::Conflict { .. })));
    let after = cancel(&s.board).await.unwrap();
    assert_eq!((after.downloading, after.failed, after.active), (None, None, None));
    s.go.notify_one();
    download(&s.board, "test/b").unwrap();
    s.go.notify_one();
    assert_eq!(s.settled().await.active.as_deref(), Some("test/b"));
}

#[tokio::test]
async fn a_recording_is_heard() {
    let s = site(false, &[("small", "model"), ("crash", "model"), ("none", "model")]).await;
    let b = &s.board;
    for name in ["none", "crash", "small"] {
        download(b, &format!("test/{name}")).unwrap();
        s.settled().await;
    }
    for _ in 0..2 {
        assert_eq!(transcribe(b, &sound()).await.unwrap().text, "heard it");
    }
    let starts = || std::fs::read_to_string(format!("{}/engine.starts", b.config.home)).unwrap().lines().count();
    assert_eq!(starts(), 1);
    select(b, "test/none").unwrap();
    assert!(matches!(transcribe(b, &sound()).await, Err(Error::Unavailable { reason, .. }) if reason == "no such sound"));
    select(b, "test/crash").unwrap();
    let why = transcribe(b, &sound()).await.unwrap_err().text();
    assert!(why.contains("the speech engine exited (3)"), "{why}");
    select(b, "test/small").unwrap();
    assert_eq!(transcribe(b, &sound()).await.unwrap().text, "heard it");
    assert_eq!(starts(), 2);
    for wrong in ["not base64!", "AAAA"] {
        assert!(matches!(transcribe(b, wrong).await, Err(Error::Invalid { .. })));
    }
}

#[tokio::test]
async fn where_there_is_no_engine() {
    let board = board().await;
    let setup = Setup::new("plan9-x64");
    assert_eq!(setup.engine.as_ref().unwrap_err(), "transcribe.cpp has no build for plan9-x64");
    assert!(setup.models.len() == 5 && setup.models[3].languages.len() > 90);
    assert!(board.speech.setup.set(setup).is_ok());
    assert!(matches!(transcribe(&board, &sound()).await, Err(Error::Unavailable { .. })));
    let id = catalog::all().remove(0).id;
    assert!(matches!(download(&board, &id), Err(Error::Unavailable { .. })));
}
