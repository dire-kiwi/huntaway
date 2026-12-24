//! Dictation (Settings → Voice input): the speech models on this host, and hearing a recording with the one chosen.

mod audio;
mod catalog;
pub mod worker;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::{AbortHandle, JoinHandle};

use self::catalog::Model;
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Res, conflict, invalid, not_found, unavailable};
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::text::{secs, tail};
use crate::settings::store;
use crate::warn;

const SETTING: &str = "speech_model";
/// The longest a recording may take to be heard.
const LIMIT: Duration = secs(5 * 60);
/// How long the engine, and the model it holds in memory, stay after the last recording.
const IDLE: Duration = secs(10 * 60);

/// The models there are, and the program that hears with them, or why there is none.
struct Setup {
    models: Vec<Model>,
    engine: Result<Vec<String>, String>,
}
impl Setup {
    fn new(platform: &str) -> Self {
        Self { models: catalog::all(), engine: engine(platform) }
    }
    fn model(&self, id: &str) -> Res<&Model> {
        self.models.iter().find(|m| m.id == id).ok_or_else(|| not_found("speech model", id))
    }
}
/// transcribe.cpp is beside the board's program in a release, and in `node_modules` in a checkout.
fn engine(platform: &str) -> Result<Vec<String>, String> {
    let tuple = match platform {
        "linux-x64" => "linux-x64-cpu-vulkan",
        "linux-arm64" => "linux-arm64-cpu-vulkan",
        "mac-arm64" => "darwin-arm64-metal",
        "mac-x64" => "darwin-x64-cpu",
        _ => return Err(format!("transcribe.cpp has no build for {platform}")),
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let given = std::env::var_os("HUNTAWAY_SPEECH_DIR").map(PathBuf::from);
    let beside = exe.parent().map(|dir| dir.join("transcribe-cpp"));
    let module =
        |root: &Path| root.join("apps/server/node_modules/transcribe-cpp").canonicalize().ok()?.parent().map(|m| m.join("@transcribe-cpp").join(tuple));
    let folder = given.into_iter().chain(beside).chain(exe.ancestors().filter_map(module)).find(|f| f.join("contract.json").is_file());
    let folder = folder.ok_or("transcribe.cpp isn't installed with this server")?;
    Ok(vec![exe.to_string_lossy().into_owned(), "speech-worker".into(), folder.to_string_lossy().into_owned()])
}

#[derive(Default)]
struct Downloads {
    now: Option<SpeechDownload>,
    failed: Option<SpeechStatusFailed>,
    task: Option<JoinHandle<()>>,
}
struct Engine {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    said: Arc<Mutex<String>>,
}
#[derive(Default)]
pub struct State {
    setup: OnceLock<Setup>,
    downloads: Mutex<Downloads>,
    engine: tokio::sync::Mutex<Option<Engine>>,
    idle: Mutex<Option<AbortHandle>>,
}
impl State {
    fn setup(&self, app: &Inner) -> &Setup {
        self.setup.get_or_init(|| Setup::new(&app.config.platform))
    }
}

fn file(app: &Inner, m: &Model) -> PathBuf {
    app.dir.file("speech/models").join(&m.filename)
}
/// The model that is used: the one chosen, else the first there is.
fn active<'a>(app: &Inner, setup: &'a Setup) -> Res<Option<&'a Model>> {
    let chosen = app.read(|t| store::get(t, SETTING))?;
    let installed = || setup.models.iter().filter(|m| file(app, m).exists());
    Ok(installed().find(|m| Some(&m.id) == chosen.as_ref()).or_else(|| installed().next()))
}
fn choose(app: &Inner, id: &str) -> Res<()> {
    app.tx(|t| store::set(t, SETTING, Some(id)))
}

pub fn status(app: &Inner) -> Res<SpeechStatus> {
    let setup = app.speech.setup(app);
    let shown = |m: &Model| SpeechModel {
        id: m.id.clone(),
        name: m.name.into(),
        description: m.description.into(),
        size: m.size,
        languages: m.languages.clone(),
        recommended: m.recommended,
        installed: file(app, m).exists(),
    };
    let active = active(app, setup)?.map(|m| m.id.clone());
    let downloads = held(&app.speech.downloads);
    let (downloading, failed) = (downloads.now.clone(), downloads.failed.clone());
    Ok(SpeechStatus { unsupported: setup.engine.clone().err(), models: setup.models.iter().map(shown).collect(), active, downloading, failed })
}

async fn fetch(app: &Inner, m: &Model, part: &Path) -> Result<(), String> {
    let downloading = |e: reqwest::Error| format!("downloading it: {}", crate::error::request(&e));
    let saving = |e: std::io::Error| format!("saving it: {e}");
    let answer = app.http.get(&m.url).send().await.map_err(downloading)?;
    if !answer.status().is_success() {
        return Err(format!("downloading it: HTTP {}", answer.status().as_u16()));
    }
    let mut to = tokio::fs::File::create(part).await.map_err(saving)?;
    let (mut received, mut sum, mut body) = (0, Sha256::new(), answer.bytes_stream());
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(downloading)?;
        received += i64::try_from(chunk.len()).unwrap_or(i64::MAX);
        if received > m.size {
            return Err(format!("the download is bigger than the model's {} bytes", m.size));
        }
        to.write_all(&chunk).await.map_err(saving)?;
        sum.update(&chunk);
        if let Some(now) = &mut held(&app.speech.downloads).now {
            now.received = received;
        }
    }
    if received != m.size {
        return Err(format!("downloaded {received} bytes of it, not {}", m.size));
    }
    to.sync_all().await.map_err(saving)?;
    let sum = hex::encode(sum.finalize());
    if sum != m.sha256 {
        return Err(format!("its SHA-256 is {sum}, not {}", m.sha256));
    }
    tokio::fs::rename(part, file(app, m)).await.map_err(|e| format!("putting it in place: {e}"))?;
    choose(app, &m.id).map_err(|e| e.text())
}
/// The download there is ends with this, however it ends.
struct Downloading {
    app: App,
    part: PathBuf,
}
impl Drop for Downloading {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.part);
        held(&self.app.speech.downloads).now = None;
    }
}

pub fn download(app: &App, id: &str) -> Res<SpeechStatus> {
    let setup = app.speech.setup(app);
    let m = setup.model(id)?;
    if let Err(why) = &setup.engine {
        return Err(unavailable("dictation", why));
    }
    if file(app, m).exists() {
        choose(app, id)?;
        return status(app);
    }
    let dir = app.dir.file("speech/models");
    std::fs::create_dir_all(&dir).map_err(|e| unavailable("dictation", format!("making {}: {e}", dir.display())))?;
    {
        let mut downloads = held(&app.speech.downloads);
        if let Some(now) = &downloads.now {
            return Err(conflict(ConflictReason::AlreadyRunning, format!("{} is downloading", now.model)));
        }
        let phase = SpeechDownloadPhase::Downloading;
        *downloads = Downloads { now: Some(SpeechDownload { model: id.into(), phase, received: 0, total: m.size }), ..Downloads::default() };
        let (guard, id) = (Downloading { app: app.clone(), part: dir.join(format!("{}.part", m.filename)) }, id.to_owned());
        downloads.task = Some(tokio::spawn(async move {
            let app = &guard.app;
            let Ok(m) = app.speech.setup(app).model(&id) else { return };
            if let Err(reason) = fetch(app, m, &guard.part).await {
                warn!("speech", "downloading the speech model {id} failed: {reason}");
                held(&app.speech.downloads).failed = Some(SpeechStatusFailed { model: id, reason });
            }
        }));
    }
    status(app)
}
pub async fn cancel(app: &Inner) -> Res<SpeechStatus> {
    let task = held(&app.speech.downloads).task.take();
    if let Some(task) = task {
        task.abort();
        let _ = task.await;
    }
    status(app)
}
pub fn remove(app: &Inner, id: &str) -> Res<SpeechStatus> {
    let _ = std::fs::remove_file(file(app, app.speech.setup(app).model(id)?));
    status(app)
}
pub fn select(app: &Inner, id: &str) -> Res<SpeechStatus> {
    if !file(app, app.speech.setup(app).model(id)?).exists() {
        return Err(not_found("installed speech model", id));
    }
    choose(app, id)?;
    status(app)
}

impl Engine {
    fn start(command: &[String]) -> Result<Self, String> {
        let mut program = Command::new(&command[0]);
        program.args(&command[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = program.spawn().map_err(|e| format!("the speech engine couldn't start: {e}"))?;
        let gone = "the speech engine has no input or output";
        let (Some(input), Some(output), Some(mut errors)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else { return Err(gone.into()) };
        let said = Arc::new(Mutex::new(String::new()));
        let to = said.clone();
        tokio::spawn(async move {
            let mut bytes = [0; 4096];
            while let Ok(n @ 1..) = errors.read(&mut bytes).await {
                let mut said = held(&to);
                said.push_str(&String::from_utf8_lossy(&bytes[..n]));
                *said = tail(&said, 2000).to_owned();
            }
        });
        Ok(Self { child, input, output: BufReader::new(output).lines(), said })
    }
    async fn ask(&mut self, request: &Value) -> Result<Value, String> {
        let written = self.input.write_all(format!("{request}\n").as_bytes()).await;
        while let (Ok(()), Ok(Some(line))) = (&written, self.output.next_line().await) {
            // Its library may write lines of its own.
            if let Ok(answer @ Value::Object(_)) = json::from_str(&line) {
                return Ok(answer);
            }
        }
        let how = self.child.wait().await.map_or_else(|e| e.to_string(), |status| format!("exited ({})", crate::platform::proc::code(status)));
        let said = held(&self.said).trim().lines().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" / ");
        Err(if said.is_empty() { format!("the speech engine {how}") } else { format!("the speech engine {how}: {said}") })
    }
}
/// Has the engine hear it: one recording at a time, and when it is given up the engine ends with it.
async fn hear(app: &App, command: &[String], model: &Path, audio: &str) -> Result<String, String> {
    let mut slot = app.speech.engine.lock().await;
    let mut engine = match slot.take().map(|mut e| (e.child.try_wait(), e)) {
        Some((Ok(None), engine)) => engine,
        _ => Engine::start(command)?,
    };
    let request = json!({"model": model, "audio": audio});
    let answer = tokio::time::timeout(LIMIT, engine.ask(&request)).await.map_err(|_| "the speech engine took too long")??;
    *slot = Some(engine);
    match &answer["text"] {
        Value::String(text) => Ok(text.trim().to_owned()),
        _ => Err(answer["error"].as_str().unwrap_or("the speech engine answered with nothing").to_owned()),
    }
}
pub async fn transcribe(app: &App, audio: &str) -> Res<SpeechTranscript> {
    let setup = app.speech.setup(app);
    let command = setup.engine.as_ref().map_err(|why| unavailable("dictation", why))?;
    let sound = STANDARD.decode(audio).map_err(|_| invalid("audio", "the audio isn't base64"))?;
    if let Some(why) = audio::problem(&sound) {
        return Err(invalid("audio", why));
    }
    let none = || unavailable("dictation", "no speech model is installed: download one in Settings → Voice input");
    let model = file(app, active(app, setup)?.ok_or_else(none)?);
    let text = hear(app, command, &model, audio).await.map_err(|why| unavailable("dictation", why))?;
    let later = app.clone();
    let idle = tokio::spawn(async move {
        tokio::time::sleep(IDLE).await;
        *later.speech.engine.lock().await = None;
    });
    if let Some(before) = held(&app.speech.idle).replace(idle.abort_handle()) {
        before.abort();
    }
    Ok(SpeechTranscript { text })
}

#[cfg(test)]
mod tests;
