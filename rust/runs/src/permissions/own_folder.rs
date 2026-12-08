//! A thread's own folder, which its agent writes without asking (apps/server/src/permissions/ownFolder.ts).

use std::path::Path;

use huntaway_protocol::contracts::{Task, TaskKind, TaskType};
use huntaway_protocol::domain::thread_kind::{ThreadKind, ThreadKindFields, thread_kind_of};
use huntaway_store::datadir::DataDir;
use serde_json::Value;

use super::js::object;

/// The kinds whose agent writes its own folder (`<data dir>/documents/<task id>`) without asking.
fn own_folder(kind: &ThreadKind) -> bool {
    matches!(
        kind,
        ThreadKind::Scratch { .. }
            | ThreadKind::Assistant
            | ThreadKind::PensRoot
            | ThreadKind::Pen { .. }
            | ThreadKind::Learning { .. }
            | ThreadKind::Document { .. }
    )
}
const WRITES: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// A path with its symlinks resolved as far as it exists; None for a symlink that leads nowhere, or an error on the
/// way.
fn resolved(path: &str) -> Option<String> {
    let mut rest: Vec<String> = vec![];
    let mut existing = if path.len() > 1 {
        path.trim_end_matches('/').to_owned()
    } else {
        path.to_owned()
    };
    loop {
        if let Ok(real) = std::fs::canonicalize(Path::new(&existing)) {
            let mut parts = vec![real.display().to_string()];
            parts.extend(rest.iter().rev().cloned());
            let joined = parts.join("/");
            let mut out = String::with_capacity(joined.len());
            for c in joined.chars() {
                if !(c == '/' && out.ends_with('/')) {
                    out.push(c);
                }
            }
            return Some(out);
        }
        // A dangling symlink: writing through it would create its target, wherever that is.
        if std::fs::read_link(Path::new(&existing)).is_ok() {
            return None;
        }
        let cut = existing.rfind('/')?;
        if cut == 0 || existing == "/" {
            return None;
        }
        rest.push(existing[cut + 1..].to_owned());
        existing.truncate(cut);
    }
}

/// Whether the call writes the thread's own folder (a labelled task's, a scratch or document thread's, the
/// assistant's workspace).
pub fn writes_own_folder(data: &DataDir, task: &Task, tool: &str, input: &Value) -> bool {
    let kind = thread_kind_of(&ThreadKindFields::from(task));
    if task.kind != TaskKind::Task
        || !(!task.labels.is_empty() || own_folder(&kind))
        || !WRITES.contains(&tool)
    {
        return false;
    }
    let file = object(input).and_then(|o| match o.get("file_path") {
        None | Some(Value::Null) => o.get("notebook_path"),
        found => found,
    });
    let Some(file) = file.and_then(Value::as_str) else {
        return false;
    };
    // A `..`, or a symlink in the folder, could lead back out of it.
    if !file.starts_with('/') || file.split('/').any(|p| p == "..") {
        return false;
    }
    let Some(f) = resolved(file) else {
        return false;
    };
    // 6.7: the assistant's workspace is its own too, and its routine threads' (their `work_dir`).
    let workspace = match (&task.task_type, &task.work_dir) {
        (Some(TaskType::Assistant | TaskType::Routine), Some(w)) => Some(if w.starts_with('/') {
            w.clone()
        } else {
            format!("{}/{w}", data.root.display())
        }),
        _ => None,
    };
    let documents = data.documents(&task.id).display().to_string();
    for own in std::iter::once(documents).chain(workspace) {
        if let Some(d) = resolved(&own) {
            let prefix = if d.ends_with('/') {
                d.clone()
            } else {
                format!("{d}/")
            };
            if f == d || f.starts_with(&prefix) {
                return true;
            }
        }
    }
    false
}
