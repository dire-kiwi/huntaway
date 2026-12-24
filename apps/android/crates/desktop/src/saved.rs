//! What a person has written and not sent, kept between launches in a file that only they can read: each task's message
//! with its files, the comments on its changes, and new tasks.

use std::collections::BTreeMap;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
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
/// How many windows can keep what is written in each.
const SLOTS: usize = 32;
/// Which of the files is this window's: held as long as it is open.
static SLOT: OnceLock<(usize, File)> = OnceLock::new();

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

    /// Adds what another window had. What both wrote of one task stands one below the other.
    fn add(&mut self, other: Self) {
        for (of, theirs) in other.messages {
            let ours = self.messages.entry(of).or_default();
            if ours.text != theirs.text {
                let between = if ours.text.is_empty() || theirs.text.is_empty() { "" } else { "\n\n" };
                ours.text = format!("{}{between}{}", ours.text, theirs.text);
            }
            ours.files.extend(theirs.files.into_iter().filter(|f| !ours.files.contains(f)).collect::<Vec<_>>());
        }
        for (of, theirs) in other.comments {
            self.comments.entry(of).or_default().join(theirs);
        }
        self.new_tasks.extend(other.new_tasks.into_iter().filter(|d| !self.new_tasks.contains(d)).collect::<Vec<_>>());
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
    Some(AppDirs::new(crate::ID)?.state().to_owned())
}

/// Reads what was kept, and what windows that are closed now left: slow, so not on the UI thread.
pub fn read() -> Written {
    let Some(dir) = folder() else { return Written::default() };
    let Some((slot, lock)) = (0..SLOTS).find_map(|n| Some((n, claim(&dir, n)?))) else { return Written::default() };
    let had = gather(&dir, slot);
    let _first = SLOT.set((slot, lock));
    had
}

fn file(slot: usize) -> String {
    if slot == 0 { "drafts.json".into() } else { format!("drafts-{}.json", slot + 1) }
}

/// Takes one of the files, unless another window has it.
fn claim(dir: &Path, slot: usize) -> Option<File> {
    folders(dir).ok()?;
    let lock = options().open(dir.join(format!("{}.lock", file(slot)))).ok()?;
    lock.try_lock().ok().map(|()| lock)
}

/// What `slot` has, with what is in the files that no window has, which go.
fn gather(dir: &Path, slot: usize) -> Written {
    let mut all = read_in(dir, slot);
    for other in (0..SLOTS).filter(|n| *n != slot && dir.join(file(*n)).is_file()) {
        let Some(_lock) = claim(dir, other) else { continue };
        let theirs = read_in(dir, other);
        let mut both = all.clone();
        both.add(theirs);
        if write_in(dir, slot, &both).is_ok() {
            all = both;
            let _gone = std::fs::remove_file(dir.join(file(other)));
        }
    }
    all
}

fn read_in(dir: &Path, slot: usize) -> Written {
    std::fs::read(dir.join(file(slot))).ok().and_then(|had| serde_json::from_slice(&had).ok()).unwrap_or_default()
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
    if let Some((dir, (slot, _))) = folder().zip(SLOT.get()) {
        // A disk that can't keep it changes nothing of what is being written.
        let _kept = write_in(&dir, *slot, &it);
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

/// The folder, which only this person can look into, as its files.
fn folders(dir: &Path) -> std::io::Result<()> {
    let mut folders = DirBuilder::new();
    folders.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folders, 0o700);
    folders.create(dir)
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn write_in(dir: &Path, slot: usize, it: &Written) -> std::io::Result<()> {
    let to = dir.join(file(slot));
    if *it == Written::default() {
        return match std::fs::remove_file(to) {
            Err(why) if why.kind() != std::io::ErrorKind::NotFound => Err(why),
            _ => Ok(()),
        };
    }
    folders(dir)?;
    // Whole or not at all, whatever happens in between.
    let part = dir.join(format!("{}.part", file(slot)));
    let mut file = options().truncate(true).open(&part)?;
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
        assert!(write_in(&dir, 0, &is).is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(file(0))).map(|m| m.permissions().mode() & 0o777).ok(), Some(0o600));
        }
        let mut next = State::default();
        read_in(&dir, 0).put(&mut next);
        assert_eq!(Written::of(&next), is);

        assert!(write_in(&dir, 0, &Written::default()).is_ok());
        assert!(!dir.join(file(0)).exists(), "a file of nothing isn't left behind");
        assert_eq!(read_in(&dir, 0), Written::default());
        assert!(std::fs::remove_dir_all(dir).is_ok());
    }

    #[test]
    fn each_window_has_a_file_and_what_a_closed_one_left_is_taken_over() {
        let dir = std::env::temp_dir().join(format!("huntaway-slots-{}", std::process::id()));
        let said = |text: &str| Written { messages: [("local/t1".to_owned(), Message { text: text.into(), files: Vec::new() })].into(), ..Written::default() };
        let one = claim(&dir, 0);
        assert!(one.is_some() && claim(&dir, 0).is_none(), "it is taken");
        let two = claim(&dir, 1);
        assert!(two.is_some() && write_in(&dir, 0, &said("one")).is_ok() && write_in(&dir, 1, &said("two")).is_ok());
        assert_eq!(gather(&dir, 0), said("one"), "the second window is still there");
        // As when its window is closed: a program that another test starts may have a copy of it for a moment.
        assert!(two.is_some_and(|lock| lock.unlock().is_ok()));
        assert_eq!(gather(&dir, 0), said("one\n\ntwo"));
        assert!(!dir.join(file(1)).exists() && read_in(&dir, 0) == said("one\n\ntwo"));
        assert_eq!(gather(&dir, 0), said("one\n\ntwo"), "and only once");
        assert!(std::fs::remove_dir_all(dir).is_ok());
    }
}
