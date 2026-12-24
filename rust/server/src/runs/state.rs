//! What the server remembers of the runs at work: what each has said, and what is due for it in a while.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Duration;

use tokio::task::AbortHandle;

use super::output::Kept;
use crate::app::App;
use crate::error::Res;
use crate::platform::lock::held;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Timer {
    /// Ending an agent of whose work only servers are left.
    Detach,
    /// Ending an agent that doesn't stop when asked.
    Stop,
    /// Ending one that doesn't take in a message.
    Steer,
    /// Ending one that takes no turn on what became of its background work.
    Grace,
    /// Stopping one that doesn't stop its shells.
    Shells,
}

pub type Later = Pin<Box<dyn Future<Output = Res<()>> + Send>>;

/// A run's agent being started.
struct Launch {
    work: AbortHandle,
    /// It is prepared, and its process comes up: from here on it is stopped as one that runs.
    comes_up: bool,
}

#[derive(Default)]
pub struct Runs {
    kept: Mutex<HashMap<String, Kept>>,
    /// The model each task's messages went on with, when its own didn't answer.
    fallbacks: Mutex<HashMap<String, Option<String>>>,
    timers: Mutex<HashMap<(Timer, String), AbortHandle>>,
    launches: Mutex<HashMap<String, Launch>>,
    writes_documents: Mutex<HashSet<String>>,
}

impl Runs {
    pub fn kept(&self, task: &str, run: &str) -> Option<Kept> {
        let mut all = held(&self.kept);
        if all.get(task)?.run == run { all.remove(task) } else { None }
    }
    pub fn keep(&self, task: &str, kept: Kept) {
        held(&self.kept).insert(task.to_owned(), kept);
    }
    pub fn forget(&self, task: &str, run: &str) {
        drop(self.kept(task, run));
        held(&self.fallbacks).remove(task);
    }

    pub fn fallback(&self, task: &str) -> Option<Option<String>> {
        held(&self.fallbacks).get(task).cloned()
    }
    pub fn set_fallback(&self, task: &str, to: Option<String>) {
        held(&self.fallbacks).insert(task.to_owned(), to);
    }

    /// Whether a run at work can write its task's documents, which one started without them can't.
    pub fn writes_documents(&self, run: &str) -> bool {
        held(&self.writes_documents).contains(run)
    }
    pub fn set_writes_documents(&self, run: &str, on: bool) {
        let mut all = held(&self.writes_documents);
        if on {
            all.insert(run.to_owned())
        } else {
            all.remove(run)
        };
    }

    pub fn launching(&self, run: &str, launch: AbortHandle) {
        let mut all = held(&self.launches);
        all.retain(|_, l| !l.work.is_finished());
        all.insert(run.to_owned(), Launch { work: launch, comes_up: false });
    }
    /// Notes that a run is prepared; not when it was given up on.
    pub fn comes_up(&self, run: &str) -> bool {
        held(&self.launches).get_mut(run).map(|l| l.comes_up = true).is_some()
    }
    /// Takes the launch of a run that is still being prepared (or comes up, for one to `kill`), for it to be given up on.
    pub fn take_launch(&self, run: &str, kill: bool) -> Option<AbortHandle> {
        let mut all = held(&self.launches);
        if all.get(run).is_some_and(|l| l.comes_up && !kill) {
            return None;
        }
        all.remove(run).map(|l| l.work).filter(|w| !w.is_finished())
    }

    /// Whether anything still starts, for the tests to wait for.
    pub fn is_launching(&self) -> bool {
        held(&self.launches).values().any(|l| !l.work.is_finished())
    }

    pub fn is_set(&self, timer: Timer, run: &str) -> bool {
        held(&self.timers).get(&(timer, run.to_owned())).is_some_and(|t| !t.is_finished())
    }
    /// The timer that runs now is over: another of its kind doesn't end what it goes on to do.
    pub fn over(&self, timer: Timer, run: &str) {
        held(&self.timers).remove(&(timer, run.to_owned()));
    }
}

/// Does something for a run in a while, instead of what was due of its kind.
pub fn later(app: &App, timer: Timer, run: &str, after: Duration, work: impl FnOnce(App) -> Later + Send + 'static) {
    let (app_, name) = (app.clone(), run.to_owned());
    let task = tokio::spawn(async move {
        tokio::time::sleep(after).await;
        if let Err(e) = work(app_).await {
            crate::error!("runs", "run={name} {e}");
        }
    });
    let mut all = held(&app.runs.timers);
    all.retain(|_, t| !t.is_finished());
    if let Some(before) = all.insert((timer, run.to_owned()), task.abort_handle()) {
        before.abort();
    }
}
