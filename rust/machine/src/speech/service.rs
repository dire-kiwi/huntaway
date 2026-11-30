//! `Speech` (apps/server/src/speech/Speech.ts): the models this host has under `<data>/speech/models/`, the one it uses
//! (the `speech_model` setting, else the first installed in the catalog's order), a download in the background, and
//! transcribing a recording. A model is downloaded into a `.part` file beside where it goes, its size and SHA-256
//! checked, and renamed into place, so a file under its own name is always a whole model. One download at a time; a
//! cancel or a failure removes the part; the last failure is kept to show. Settings reads `status` every second while
//! a download goes (`downloading` is its progress).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use huntaway_platform::db::Db;
use huntaway_protocol::errors::RpcError;
use huntaway_speech_worker::audio::{decode_base64, pcm_problem};
use huntaway_store::rows::settings;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::catalog::{CatalogModel, model_url};
use super::engine::Engine;
use super::http::Http;
use super::types::{
    SpeechDownload, SpeechFailed, SpeechModel, SpeechPhase, SpeechStatus, SpeechTranscript,
};

/// The `settings` key of the model chosen.
pub const SETTING: &str = "speech_model";

/// A method's failure: one of the contract's errors, or a defect (the database failing, as the TS's `orDie`).
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    Error(RpcError),
    Defect(String),
}

impl From<RpcError> for Fail {
    fn from(e: RpcError) -> Self {
        Fail::Error(e)
    }
}

fn unavailable(reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Unavailable {
        what: "dictation".into(),
        reason: reason.into(),
    })
}

fn defect(e: huntaway_store::Error) -> Fail {
    Fail::Defect(e.to_string())
}

pub struct Speech {
    catalog: Vec<CatalogModel>,
    /// `<data>/speech/models`.
    dir: PathBuf,
    db: Arc<Db>,
    engine: Arc<dyn Engine>,
    http: Arc<dyn Http>,
    downloading: watch::Sender<Option<SpeechDownload>>,
    failed: Mutex<Option<SpeechFailed>>,
    /// The download going, if one is.
    fiber: Mutex<Option<JoinHandle<()>>>,
}

/// What a download leaves when it ends however it ends (a cancel drops it): no part file, and no download going.
struct Settle {
    part: PathBuf,
    downloading: watch::Sender<Option<SpeechDownload>>,
}

impl Drop for Settle {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.part);
        self.downloading.send_replace(None);
    }
}

impl Speech {
    /// Over `catalog` (tests give one of their own; the server [`super::catalog()`]), in the data folder `data_dir`.
    pub fn new(
        catalog: Vec<CatalogModel>,
        data_dir: &Path,
        db: Arc<Db>,
        engine: Arc<dyn Engine>,
        http: Arc<dyn Http>,
    ) -> Arc<Speech> {
        Arc::new(Speech {
            catalog,
            dir: data_dir.join("speech").join("models"),
            db,
            engine,
            http,
            downloading: watch::channel(None).0,
            failed: Mutex::new(None),
            fiber: Mutex::new(None),
        })
    }

    /// Where the models are: `<data>/speech/models`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn find(&self, id: &str) -> Result<&CatalogModel, Fail> {
        self.catalog
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| RpcError::not_found("speech model", id).into())
    }

    fn file_of(&self, m: &CatalogModel) -> PathBuf {
        self.dir.join(&m.filename)
    }

    fn part_of(&self, m: &CatalogModel) -> PathBuf {
        self.dir.join(format!("{}.part", m.filename))
    }

    fn is_installed(&self, m: &CatalogModel) -> bool {
        self.file_of(m).exists()
    }

    fn choose(&self, id: &str) -> Result<(), Fail> {
        self.db
            .tx(|tx| settings::set(tx, SETTING, Some(id)))
            .map_err(defect)
    }

    /// The model in use: the one chosen if it is installed, else the first installed in the catalog's order.
    fn active(&self) -> Result<Option<&CatalogModel>, Fail> {
        let chosen = self
            .db
            .read(|c| settings::get(c, SETTING))
            .map_err(defect)?;
        let installed: Vec<&CatalogModel> = self
            .catalog
            .iter()
            .filter(|m| self.is_installed(m))
            .collect();
        Ok(installed
            .iter()
            .find(|m| Some(&m.id) == chosen.as_ref())
            .or(installed.first())
            .copied())
    }

    pub fn status(&self) -> Result<SpeechStatus, Fail> {
        let models = self
            .catalog
            .iter()
            .map(|m| SpeechModel {
                id: m.id.clone(),
                name: m.name.clone(),
                description: m.description.clone(),
                size: m.size,
                languages: m.languages.clone(),
                recommended: m.recommended,
                installed: self.is_installed(m),
            })
            .collect();
        Ok(SpeechStatus {
            unsupported: self.engine.unsupported(),
            models,
            active: self.active()?.map(|m| m.id.clone()),
            downloading: self.downloading.borrow().clone(),
            failed: self
                .failed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        })
    }

    /// Start downloading `id` in the background; it is used once it is in (`speech.download`).
    pub async fn download(self: &Arc<Self>, id: &str) -> Result<SpeechStatus, Fail> {
        let m = self.find(id)?.clone();
        if let Some(why) = self.engine.unsupported() {
            return Err(unavailable(why));
        }
        if self.is_installed(&m) {
            self.choose(&m.id)?;
            return self.status();
        }
        // One download at a time, claimed at once so two clicks can't both start one.
        let fresh = SpeechDownload {
            model: m.id.clone(),
            phase: SpeechPhase::Downloading,
            received: 0,
            total: m.size,
        };
        let mut going = None;
        self.downloading.send_if_modified(|d| match d {
            None => {
                *d = Some(fresh);
                true
            }
            Some(other) => {
                going = Some(other.model.clone());
                false
            }
        });
        if let Some(other) = going {
            return Err(RpcError::Conflict {
                reason: huntaway_protocol::contracts::ConflictReason::AlreadyRunning,
                detail: format!("{other} is downloading"),
            }
            .into());
        }
        if let Err(e) = tokio::fs::create_dir_all(&self.dir).await {
            self.downloading.send_replace(None);
            return Err(unavailable(format!("making {}: {e}", self.dir.display())));
        }
        *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // Made before the task, so a cancel before it has run settles it too.
        let settle = Settle {
            part: self.part_of(&m),
            downloading: self.downloading.clone(),
        };
        let me = self.clone();
        let task = tokio::spawn(async move {
            let _settle = settle;
            me.fetch(m).await
        });
        if let Some(old) = self
            .fiber
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(task)
        {
            old.abort();
        }
        self.status()
    }

    async fn fetch(&self, m: CatalogModel) {
        if let Err(reason) = self.fetch_model(&m).await {
            tracing::warn!(
                module = "speech",
                "downloading the speech model {} failed: {reason}",
                m.id
            );
            *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(SpeechFailed {
                model: m.id.clone(),
                reason,
            });
        }
    }

    async fn fetch_model(&self, m: &CatalogModel) -> Result<(), String> {
        let part = self.part_of(m);
        let response = self
            .http
            .get(&model_url(m))
            .await
            .map_err(|e| format!("downloading it: {e}"))?;
        if !(200..300).contains(&response.status) {
            return Err(format!("downloading it: HTTP {}", response.status));
        }
        let saving = |e: std::io::Error| format!("saving it: {e}");
        let mut file = tokio::fs::File::create(&part).await.map_err(saving)?;
        let mut body = response.body;
        let mut received = 0u64;
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| format!("downloading it: {e}"))?;
            received += chunk.len() as u64;
            if received > m.size {
                return Err(format!(
                    "the download is bigger than the model's {} bytes",
                    m.size
                ));
            }
            self.downloading.send_replace(Some(SpeechDownload {
                model: m.id.clone(),
                phase: SpeechPhase::Downloading,
                received,
                total: m.size,
            }));
            file.write_all(&chunk).await.map_err(saving)?;
        }
        file.flush().await.map_err(saving)?;
        drop(file);
        if received != m.size {
            return Err(format!("downloaded {received} bytes of it, not {}", m.size));
        }
        self.downloading.send_replace(Some(SpeechDownload {
            model: m.id.clone(),
            phase: SpeechPhase::Verifying,
            received,
            total: m.size,
        }));
        let sum = self
            .engine
            .sha256(part.clone())
            .await
            .map_err(|e| format!("checking it: {e}"))?;
        if sum != m.sha256 {
            return Err(format!("its SHA-256 is {sum}, not {}", m.sha256));
        }
        tokio::fs::rename(&part, self.file_of(m))
            .await
            .map_err(|e| format!("putting it in place: {e}"))?;
        self.db
            .tx(|tx| settings::set(tx, SETTING, Some(&m.id)))
            .map_err(|e: huntaway_store::Error| e.to_string())
    }

    /// Stop the download going, and remove what it had.
    pub async fn cancel(&self) -> Result<SpeechStatus, Fail> {
        let task = self.fiber.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(task) = task {
            task.abort();
            // Its end (the part removed, no download going) is done once it has stopped.
            let _ = task.await;
        }
        self.status()
    }

    /// Delete an installed model's file.
    pub fn remove(&self, id: &str) -> Result<SpeechStatus, Fail> {
        let m = self.find(id)?;
        let _ = std::fs::remove_file(self.file_of(m));
        self.status()
    }

    /// Use `id` for dictation; it must be installed.
    pub fn select(&self, id: &str) -> Result<SpeechStatus, Fail> {
        let m = self.find(id)?;
        if !self.is_installed(m) {
            return Err(RpcError::not_found("installed speech model", id).into());
        }
        self.choose(&m.id)?;
        self.status()
    }

    /// What the model in use hears in `audio` (base64 of 16 kHz mono 16-bit PCM).
    pub async fn transcribe(&self, audio: String) -> Result<SpeechTranscript, Fail> {
        if let Some(why) = self.engine.unsupported() {
            return Err(unavailable(why));
        }
        let Some(bytes) = decode_base64(&audio) else {
            return Err(RpcError::invalid("audio", "the audio isn't base64").into());
        };
        if let Some(problem) = pcm_problem(&bytes) {
            return Err(RpcError::invalid("audio", problem).into());
        }
        let Some(m) = self.active()? else {
            return Err(unavailable(
                "no speech model is installed: download one in Settings → Voice input",
            ));
        };
        let file = self.file_of(m);
        let text = self
            .engine
            .transcribe(file, audio)
            .await
            .map_err(unavailable)?;
        Ok(SpeechTranscript {
            text: text.trim().to_owned(),
        })
    }

    /// Waits for the download going, if there is one, to end.
    pub async fn settled(&self) {
        let mut rx = self.downloading.subscribe();
        let _ = rx.wait_for(Option::is_none).await;
    }
}
