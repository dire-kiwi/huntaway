//! The speech engine (HE-89; apps/server/src/speech/SpeechEngine.ts): transcribe.cpp in a process of its own (the
//! `huntaway-speech-worker` binary), started the first time it is needed and stopped once it has had nothing to do for
//! [`IDLE`], which gives back the memory its model takes (a gigabyte or so). One request at a time goes to it; it
//! answers them in order. When it exits (a crash in native code, say), what it was asked fails and the next request
//! starts it again. A request given up on (its future dropped: a cancelled download, a client gone) stops the process
//! with it, so no work goes on for nobody and no answer is left for the next request.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_platform::lines::TextLines;
use huntaway_speech_worker::protocol::{Ask, WorkerAnswer, WorkerRequest};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;

/// What transcribes and hashes for [`super::Speech`]; tests give one of their own.
pub trait Engine: Send + Sync {
    /// None when this host can transcribe; else why not.
    fn unsupported(&self) -> Option<String>;
    /// What the model in the file `model` hears in `audio` (base64 of 16 kHz mono 16-bit PCM); an error is why not,
    /// as the composer shows it.
    fn transcribe(&self, model: PathBuf, audio: String) -> BoxFuture<'_, Result<String, String>>;
    /// The SHA-256 of the file `path`, in hex.
    fn sha256(&self, path: PathBuf) -> BoxFuture<'_, Result<String, String>>;
}

/// The platforms transcribe.cpp has a prebuilt engine for (`ServerConfig.platform`).
const SUPPORTED: [&str; 5] = [
    "linux-x64",
    "linux-arm64",
    "mac-arm64",
    "mac-x64",
    "win32-x64",
];

/// How long the engine stays loaded after its last request.
pub const IDLE: Duration = Duration::from_secs(10 * 60);

/// The longest a request may take: five minutes of audio on a slow CPU, or hashing a large model.
pub const TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The worker process: dropping it kills it.
struct Worker {
    stdin: ChildStdin,
    answers: mpsc::UnboundedReceiver<String>,
    /// Why it ended, once it has.
    exited: watch::Receiver<Option<String>>,
    /// The end of what it wrote to stderr.
    stderr: Arc<Mutex<String>>,
    _kill: oneshot::Sender<()>,
}

impl Worker {
    fn gone(&self) -> bool {
        self.exited.borrow().is_some()
    }

    /// Why it can't answer: how it ended, and the last of what it said.
    async fn gone_error(&mut self) -> String {
        let why = self
            .exited
            .wait_for(Option::is_some)
            .await
            .map(|w| w.clone().unwrap_or_default())
            .unwrap_or_else(|_| "stopped".into());
        let err = self
            .stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let lines: Vec<&str> = err.trim().split('\n').collect();
        let last = lines[lines.len().saturating_sub(2)..].join(" / ");
        if last.is_empty() {
            format!("the speech engine {why}")
        } else {
            format!("the speech engine {why}: {last}")
        }
    }

    async fn ask(&mut self, request: WorkerRequest) -> Result<String, String> {
        let line = format!("{}\n", request.to_line());
        if self.stdin.write_all(line.as_bytes()).await.is_err() || self.stdin.flush().await.is_err()
        {
            return Err(self.gone_error().await);
        }
        // Lines that aren't the answer to this request are skipped: one left by a request given up on, or stray output.
        loop {
            match self.answers.recv().await {
                Some(line) => match WorkerAnswer::from_line(&line) {
                    Some(answer) if answer.id == request.id => return answer.result,
                    _ => continue,
                },
                None => return Err(self.gone_error().await),
            }
        }
    }
}

/// The real engine: the worker binary, started as needed.
pub struct SpeechEngine {
    program: PathBuf,
    args: Vec<String>,
    unsupported: Option<String>,
    /// The worker running, if one is; its lock is the one request at a time.
    current: Arc<tokio::sync::Mutex<Option<Worker>>>,
    /// What stops the worker once it has been idle for `IDLE`.
    idle: Mutex<Option<AbortHandle>>,
    next_id: AtomicI64,
}

impl SpeechEngine {
    /// The worker `program` (with `args`), on a host whose platform is `platform` (`ServerConfig.platform`).
    pub fn new(program: PathBuf, args: Vec<String>, platform: &str) -> SpeechEngine {
        SpeechEngine {
            program,
            args,
            unsupported: if SUPPORTED.contains(&platform) {
                None
            } else {
                Some(format!("transcribe.cpp has no build for {platform}"))
            },
            current: Arc::default(),
            idle: Mutex::new(None),
            next_id: AtomicI64::new(0),
        }
    }

    fn start(&self) -> Result<Worker, String> {
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("the speech engine couldn't start: {e}"))?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let (answers_tx, answers) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut lines = TextLines::new(BufReader::new(stdout));
            while let Some(line) = lines.next().await {
                if answers_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let err_text = Arc::new(Mutex::new(String::new()));
        let err_sink = err_text.clone();
        let err_reader = tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut all = err_sink.lock().unwrap_or_else(|e| e.into_inner());
                all.push_str(&String::from_utf8_lossy(&buf[..n]));
                let over = all.chars().count().saturating_sub(2000);
                if over > 0 {
                    let cut = all.char_indices().nth(over).map_or(all.len(), |(i, _)| i);
                    all.drain(..cut);
                }
            }
        });
        let (exited_tx, exited) = watch::channel(None);
        let (kill, mut killed) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let why = tokio::select! {
                status = child.wait() => match status {
                    Ok(s) => match s.code() {
                        Some(code) => format!("exited ({code})"),
                        None => format!("exited ({s})"),
                    },
                    Err(e) => format!("stopped ({e})"),
                },
                // The worker was dropped: stop the process.
                _ = &mut killed => {
                    let _ = child.kill().await;
                    "stopped".to_string()
                }
            };
            // What it said before it went is all read once its stderr closes.
            let _ = err_reader.await;
            let _ = exited_tx.send(Some(why));
        });
        Ok(Worker {
            stdin,
            answers,
            exited,
            stderr: err_text,
            _kill: kill,
        })
    }

    /// Stop the worker `IDLE` after now, unless asked something before then.
    fn stop_later(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let current = self.current.clone();
        let task = runtime.spawn(async move {
            tokio::time::sleep(IDLE).await;
            current.lock().await.take();
        });
        if let Some(old) = self
            .idle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(task.abort_handle())
        {
            old.abort();
        }
    }

    fn clear_idle(&self) {
        if let Some(h) = self.idle.lock().unwrap_or_else(|e| e.into_inner()).take() {
            h.abort();
        }
    }

    /// One request, answered by the worker (started if none is running, or the last one has gone).
    pub async fn ask(&self, ask: Ask) -> Result<String, String> {
        /// Arms the idle stop however the request ends, given up on included.
        struct Later<'a>(&'a SpeechEngine);
        impl Drop for Later<'_> {
            fn drop(&mut self) {
                self.0.stop_later();
            }
        }

        let mut current = self.current.lock().await;
        self.clear_idle();
        let _later = Later(self);
        // The worker is taken out while it is asked: if this future is dropped, so is it, which stops the process.
        let mut worker = match current.take() {
            Some(w) if !w.gone() => w,
            _ => self.start()?,
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        match tokio::time::timeout(TIMEOUT, worker.ask(WorkerRequest { ask, id })).await {
            // Stop the worker: the next request starts another.
            Err(_) => Err("the speech engine took too long".into()),
            Ok(result) => {
                *current = Some(worker);
                result
            }
        }
    }
}

impl Engine for SpeechEngine {
    fn unsupported(&self) -> Option<String> {
        self.unsupported.clone()
    }

    fn transcribe(&self, model: PathBuf, audio: String) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(self.ask(Ask::Transcribe {
            model: model.to_string_lossy().into_owned(),
            audio,
        }))
    }

    fn sha256(&self, path: PathBuf) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(self.ask(Ask::Sha256 {
            path: path.to_string_lossy().into_owned(),
        }))
    }
}
