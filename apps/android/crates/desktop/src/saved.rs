//! What a person has written and not sent, kept between launches in a file that only they can read: each task's message
//! with its files, the comments on its changes, and new tasks.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use huntaway_client::logic::comments::Review;
use huntaway_client::logic::message::Attached;
use rune::dirs::AppDirs;
use rune::{TextEdit, Tx, task};
use serde::{Deserialize, Serialize};

use crate::new_task::{self, Draft};
use crate::state::{State, TaskRef};

/// How long what is written can go unkept, in milliseconds.
const EVERY: i64 = 500;
const FILE: &str = "drafts.json";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Message {
    text: String,
    files: Vec<Attached>,
}

/// All of it, by its task's host and id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Written {
    messages: BTreeMap<String, Message>,
    comments: BTreeMap<String, Review>,
    /// By where they go. A place has several when one was refused after another was written.
    new_tasks: Vec<(String, Draft)>,
}

/// What was kept last.
#[derive(Default)]
pub struct Saved {
    had: Written,
    next: i64,
    waits: bool,
}

fn name(t: &TaskRef) -> String {
    format!("{}/{}", t.host, t.id)
}

fn named(name: &str) -> Option<TaskRef> {
    let (host, id) = name.rsplit_once('/')?;
    Some(TaskRef { host: host.to_owned(), id: id.to_owned() })
}

impl Written {
    pub fn of(s: &State) -> Self {
        let messages = s.composer.written().map(|(t, d)| (name(t), Message { text: d.edit.text.clone(), files: d.files.ready.clone() }));
        let comments = s.comments.iter().map(|(t, r)| (name(t), r.clone())).collect();
        Self { messages: messages.collect(), comments, new_tasks: new_task::drafts(s) }
    }

    /// Puts it back where it was written.
    pub fn put(self, s: &mut State) {
        for (of, m) in &self.messages {
            let Some(t) = named(of) else { continue };
            let draft = s.composer.draft(&t);
            draft.edit = TextEdit::new(&m.text);
            draft.files.ready.clone_from(&m.files);
        }
        s.comments = self.comments.iter().filter_map(|(of, r)| Some((named(of)?, r.clone()))).collect();
        s.new_drafts.clone_from(&self.new_tasks);
        s.saved.had = self;
    }
}

/// Keeps what was written since the last time, once in a while.
pub fn follow(s: &mut State, now: i64, tx: &mut Tx) {
    if s.passing || !s.launched {
        return;
    }
    let left = s.saved.next - now;
    if (1..=EVERY).contains(&left) {
        if !std::mem::replace(&mut s.saved.waits, true) {
            tx.wake_after(Duration::from_millis(left.unsigned_abs() + 1));
        }
        return;
    }
    (s.saved.next, s.saved.waits) = (now + EVERY, false);
    let is = Written::of(s);
    if is != s.saved.had {
        s.saved.had = is.clone();
        write(is);
    }
}

fn folder() -> Option<PathBuf> {
    Some(AppDirs::new("nz.dire.huntaway.desktop")?.state().to_owned())
}

/// Reads what was kept: slow, so not on the UI thread.
pub fn read() -> Written {
    folder().map(|dir| read_in(&dir)).unwrap_or_default()
}

fn read_in(dir: &Path) -> Written {
    std::fs::read(dir.join(FILE)).ok().and_then(|had| serde_json::from_slice(&had).ok()).unwrap_or_default()
}

/// The newest to keep, and the lock its writer holds: two saves in a row leave the second.
static NEWEST: Mutex<Option<Written>> = Mutex::new(None);
static WRITING: Mutex<()> = Mutex::new(());

fn write(it: Written) {
    *NEWEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(it);
    let _started = task::spawn("drafts-write", flush);
}

fn flush() {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(it) = NEWEST.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
    if let Some(dir) = folder() {
        // A disk that can't keep it changes nothing of what is being written.
        let _kept = write_in(&dir, &it);
    }
}

/// Keeps the last of it before the app is gone.
pub fn quit(s: &mut State) {
    if s.passing || !s.launched {
        return;
    }
    let is = Written::of(s);
    if is != s.saved.had {
        *NEWEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(is);
    }
    flush();
}

fn write_in(dir: &Path, it: &Written) -> std::io::Result<()> {
    let to = dir.join(FILE);
    if *it == Written::default() {
        return match std::fs::remove_file(to) {
            Err(why) if why.kind() != std::io::ErrorKind::NotFound => Err(why),
            _ => Ok(()),
        };
    }
    let (mut folders, mut options) = (std::fs::DirBuilder::new(), std::fs::OpenOptions::new());
    folders.recursive(true);
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        folders.mode(0o700);
        options.mode(0o600);
    }
    folders.create(dir)?;
    // Whole or not at all, whatever happens in between.
    let part = dir.join(format!("{FILE}.part"));
    let mut file = options.open(&part)?;
    file.write_all(&serde_json::to_vec(it)?)?;
    file.sync_all()?;
    std::fs::rename(part, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_is_written_in_a_file_of_ones_own_and_puts_it_back() {
        let mut s = State::default();
        let t = TaskRef { host: "local".into(), id: "t1".into() };
        let draft = s.composer.draft(&t);
        draft.edit = TextEdit::new("half a thought");
        draft.files.ready.push(Attached { path: "/files/a.png".into(), name: "a.png".into(), ..Attached::default() });
        let _empty = s.composer.draft(&TaskRef { host: "local".into(), id: "t2".into() });
        let is = Written::of(&s);
        assert_eq!(is.messages.keys().collect::<Vec<_>>(), ["local/t1"], "nothing written isn't kept");

        let dir = std::env::temp_dir().join(format!("huntaway-drafts-{}", std::process::id()));
        assert!(write_in(&dir, &is).is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(FILE)).map(|m| m.permissions().mode() & 0o777).ok(), Some(0o600));
        }
        let mut next = State::default();
        read_in(&dir).put(&mut next);
        assert_eq!(Written::of(&next), is);

        assert!(write_in(&dir, &Written::default()).is_ok());
        assert!(!dir.join(FILE).exists(), "a file of nothing isn't left behind");
        assert_eq!(read_in(&dir), Written::default());
        assert!(std::fs::remove_dir_all(dir).is_ok());
    }
}
