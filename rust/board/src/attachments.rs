//! Files attached to prompts (apps/server/src/tasks/Attachments.ts; docs/plan/inventory/07-server-root-api.md, 7.3 and
//! 9): saved under `<data dir>/attachments/<id>/<name>` (huntaway-store's `datadir::attachments`). Uploads and
//! downloads are JSON with base64 data. Nothing records which task a file is for: references are found by scanning the
//! texts that can hold a path, and a folder nothing refers to is pruned once it is a week old.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use huntaway_protocol::contracts::{Attachment, AttachmentData};
use huntaway_protocol::errors::RpcError;
use huntaway_store::datadir::attachments::{self as files, MAX_BYTES, clean_name, ids_in, mime};
use rusqlite::Connection;

use crate::{Areas, Fail};

/// How long a folder nothing refers to is kept: long enough for a draft to be sent.
pub const UNUSED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How often the pruner runs after its first run at startup.
pub const PRUNE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Standard padded base64; like the browser's `Uint8Array.fromBase64` (what Effect's `Base64.decode` calls), the
/// unused bits of the last character aren't checked.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
);

/// Strict base64 (padded, the standard alphabet), as uploads carry it (`decodeStrictBase64`).
pub fn decode_strict_base64(data: &str) -> Result<Vec<u8>, RpcError> {
    let bad = || RpcError::invalid("data", "data must be base64");
    let body = data.trim_end_matches('=');
    if data.len() % 4 != 0
        || data.len() - body.len() > 2
        || !body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    {
        return Err(bad());
    }
    BASE64.decode(data).map_err(|_| bad())
}

/// Bytes as base64 (`Base64.encode`).
pub fn encode_base64(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

/// How many bytes strict base64 `data` decodes to.
fn decoded_size(data: &str) -> f64 {
    // `length` in UTF-16 units, as JavaScript counts.
    let length = if data.is_ascii() {
        data.len()
    } else {
        data.encode_utf16().count()
    };
    (length as f64 / 4.0) * 3.0
        - if data.ends_with("==") {
            2.0
        } else if data.ends_with('=') {
            1.0
        } else {
            0.0
        }
}

/// JavaScript's `String.prototype.trim`.
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn too_large(given: &str) -> RpcError {
    RpcError::invalid(
        "data",
        format!("{given} is larger than {} MB", MAX_BYTES / 1024 / 1024),
    )
}

/// The attachment ids `texts` refer to.
fn collect(c: &Connection, statements: &[(&str, Option<&str>)]) -> Result<BTreeSet<String>, Fail> {
    let mut out = BTreeSet::new();
    for (sql, param) in statements {
        let mut s = c.prepare_cached(sql)?;
        let rows = match param {
            Some(p) => s
                .query_map([p], |r| r.get::<_, Option<String>>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => s
                .query_map([], |r| r.get::<_, Option<String>>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        for text in rows.into_iter().flatten() {
            out.extend(ids_in(&text));
        }
    }
    Ok(out)
}

/// The ids a task refers to: its description, queued and steered messages, and its thread's items and requests.
pub fn of_task(c: &Connection, task: &str) -> Result<BTreeSet<String>, Fail> {
    collect(
        c,
        &[
            (
                "SELECT description AS text FROM tasks WHERE id = ?1",
                Some(task),
            ),
            (
                "SELECT text FROM task_queue WHERE task_id = ?1 AND instr(text, 'attachments') > 0",
                Some(task),
            ),
            (
                "SELECT text FROM task_steers WHERE task_id = ?1 AND instr(text, 'attachments') > 0",
                Some(task),
            ),
            (
                "SELECT data AS text FROM thread_items WHERE task_id = ?1 AND instr(data, 'attachments') > 0",
                Some(task),
            ),
            (
                "SELECT data AS text FROM thread_requests WHERE task_id = ?1 AND instr(data, 'attachments') > 0",
                Some(task),
            ),
        ],
    )
}

/// The ids any task, or a project's gallery of images (HE-148), refers to.
pub fn referenced(c: &Connection) -> Result<BTreeSet<String>, Fail> {
    collect(
        c,
        &[
            (
                "SELECT description AS text FROM tasks WHERE instr(description, 'attachments') > 0",
                None,
            ),
            (
                "SELECT text FROM task_queue WHERE instr(text, 'attachments') > 0",
                None,
            ),
            (
                "SELECT text FROM task_steers WHERE instr(text, 'attachments') > 0",
                None,
            ),
            (
                "SELECT data AS text FROM thread_items WHERE instr(data, 'attachments') > 0",
                None,
            ),
            (
                "SELECT data AS text FROM thread_requests WHERE instr(data, 'attachments') > 0",
                None,
            ),
            // HE-148: the projects' galleries, whose images outlive the threads that generated them.
            (
                "SELECT 'attachments/' || id || '/' || name AS text FROM project_images",
                None,
            ),
        ],
    )
}

/// Milliseconds since the epoch now.
pub fn wall_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Areas {
    /// `attachments.upload`: saves a file (`data` strict base64, at most 10 MiB decoded) under a cleaned name.
    pub fn attachments_upload(&self, given: &str, data: &str) -> Result<Attachment, Fail> {
        let b64 = js_trim(data);
        if decoded_size(b64) > MAX_BYTES as f64 {
            return Err(too_large(given).into());
        }
        let bytes = decode_strict_base64(b64)?;
        self.attachments_save(given, &bytes)
    }

    /// Saves a file the board made as `upload` does one sent to it (`Attachments.save`).
    pub fn attachments_save(&self, given: &str, bytes: &[u8]) -> Result<Attachment, Fail> {
        if bytes.len() > MAX_BYTES {
            return Err(too_large(given).into());
        }
        let saved = files::save(&self.data, given, bytes).map_err(|e| {
            Fail::Error(RpcError::invalid(
                "data",
                format!("saving {}: {e}", clean_name(given)),
            ))
        })?;
        let Some(a) = saved else {
            return Err(too_large(given).into());
        };
        Ok(Attachment {
            id: a.id,
            name: a.name,
            path: a.path.to_string_lossy().into_owned(),
            size: a.size as i64,
            mime: a.mime.to_owned(),
        })
    }

    /// `attachments.get`: a saved file, base64. `NotFound("attachment", "<id>/<name>")` unless the id is one (32
    /// hex), the name a cleaned one, and the file there.
    pub fn attachments_get(&self, id: &str, name: &str) -> Result<AttachmentData, Fail> {
        match files::read(&self.data, id, name) {
            Some(bytes) => Ok(AttachmentData {
                name: name.to_owned(),
                size: bytes.len() as i64,
                mime: mime(name).to_owned(),
                data: encode_base64(&bytes),
            }),
            None => Err(Fail::Error(RpcError::not_found(
                "attachment",
                format!("{id}/{name}"),
            ))),
        }
    }

    /// The attachment folders a task's agent may read without asking (`--add-dir`): those its thread refers to and
    /// those `text` does, that are there.
    pub fn attachments_dirs_for(&self, task: &str, text: &str) -> Result<Vec<PathBuf>, Fail> {
        let mut ids = self.db.read(|c| of_task(c, task))?;
        ids.extend(ids_in(text));
        Ok(ids
            .iter()
            .map(|id| self.data.attachment(id))
            .filter(|d| d.is_dir())
            .collect())
    }

    fn remove_folder(&self, id: &str) -> bool {
        let path = self.data.attachment(id);
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match removed {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(module = "attachments", "attachments: removing {id}: {e}");
                false
            }
        }
    }

    /// Removes those of `ids` nothing refers to any more (after deleting what did).
    pub fn attachments_remove_unreferenced(&self, ids: &BTreeSet<String>) -> Result<(), Fail> {
        if ids.is_empty() {
            return Ok(());
        }
        let keep = self.db.read(referenced)?;
        for id in ids {
            if !keep.contains(id) && self.data.attachment(id).is_dir() {
                self.remove_folder(id);
            }
        }
        Ok(())
    }

    /// Removes the folders nothing refers to that are older than a week at `now_ms` (by their mtime): how many. Never
    /// fails.
    pub fn attachments_prune(&self, now_ms: i64) -> usize {
        let Ok(entries) = std::fs::read_dir(self.data.attachments()) else {
            return 0;
        };
        let cutoff = now_ms - UNUSED_FOR.as_millis() as i64;
        let old: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_string_lossy().into_owned();
                let mtime = std::fs::metadata(self.data.attachment(&id))
                    .and_then(|m| m.modified())
                    .ok()?;
                let ms = mtime.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64;
                (ms < cutoff).then_some(id)
            })
            .collect();
        if old.is_empty() {
            return 0;
        }
        let keep = match self.db.read(referenced) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(module = "attachments", "attachments: {e:?}");
                return 0;
            }
        };
        let removed = old
            .iter()
            .filter(|id| !keep.contains(*id) && self.remove_folder(id))
            .count();
        if removed > 0 {
            tracing::info!(
                module = "attachments",
                "attachments: removed {removed} no longer referred to"
            );
        }
        removed
    }

    /// The pruner (Startup step 4): now, then every 6 hours, for as long as the task runs. `now_ms` is the wall clock
    /// (swapped in tests); each run's count goes to `ran`.
    pub async fn attachments_pruner(
        self: Arc<Self>,
        now_ms: impl Fn() -> i64 + Send + 'static,
        ran: impl Fn(usize) + Send + 'static,
    ) {
        loop {
            let areas = self.clone();
            let at = now_ms();
            let n = tokio::task::spawn_blocking(move || areas.attachments_prune(at))
                .await
                .unwrap_or(0);
            ran(n);
            tokio::time::sleep(PRUNE_EVERY).await;
        }
    }

    /// Starts the pruner on the runtime, on the wall clock.
    pub fn spawn_attachments_pruner(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(self.clone().attachments_pruner(wall_millis, |_| {}))
    }
}

#[cfg(test)]
mod tests;
