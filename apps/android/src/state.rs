//! The app's one state, its navigation, and how calls to the board come back into it.
//!
//! Every screen keeps its own part (`screens::*::Ui`) here and draws from the state alone; nothing in a view waits.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

pub use huntaway_client::logic::pages::PageRef;
use huntaway_client::model::Status;
use huntaway_client::{Board, BoardLink, CallError, Client, Pending, ThreadView};
use huntaway_platform::dictation::Dictation;
use rune::{Tx, Waker};

use crate::screens;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Inbox,
    Tasks,
    Assistant,
    Docs,
    Board,
}

/// A task by its host and id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TaskRef {
    pub host: String,
    pub id: String,
}

/// A screen opened over the tabs; Back closes the last.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    /// Another board to connect to, over the one there is.
    Connect,
    Task(TaskRef),
    Page(PageRef),
}

/// The one sheet that can be open. Screens add their own; `ui::sheet` draws it and `State::close_sheet` closes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Sheet {
    Profile,
    Project,
    NewTask,
    /// A task's menu, its statuses, and its details.
    TaskMenu(TaskRef),
    TaskMove(TaskRef),
    TaskDetails(TaskRef),
    /// Asks whether to move a task whose agent's todos aren't done.
    TaskHeld(TaskRef, Status),
    /// A link out of the app that a page asked for.
    AskLink(String),
    Forget,
}

/// Whether the app has a board.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Reading the kept link.
    #[default]
    Starting,
    Connect,
    Board,
}

type Job = Box<dyn FnMut(&mut State, &mut Tx) -> bool>;

#[derive(Default)]
pub struct State {
    pub phase: Phase,
    pub client: Option<Client>,
    pub link: BoardLink,
    pub board: Arc<Board>,
    /// The watched threads, by task. A screen asks for one with [`State::watch`]; they go when nothing shows them.
    pub threads: HashMap<TaskRef, Arc<ThreadView>>,
    /// The wall clock in milliseconds, to the minute.
    pub now: i64,
    pub tab: Tab,
    pub stack: Vec<Screen>,
    pub sheet: Option<Sheet>,
    pub picked_profile: Option<String>,
    /// `<host id>/<project id>`, or every project.
    pub picked_project: Option<String>,
    pub shell: crate::shell::Ui,
    pub connect: screens::connect::Ui,
    pub inbox: screens::inbox::Ui,
    pub tasks: screens::tasks::Ui,
    pub new_task: screens::new_task::Ui,
    pub thread: screens::thread::Ui,
    pub task: screens::task::Ui,
    pub composer: screens::composer::Ui,
    pub requests: screens::requests::Ui,
    pub assistant: screens::assistant::Ui,
    pub docs: screens::docs::Ui,
    pub pages: screens::page::Ui,
    /// The microphone, and which field has it.
    pub dictation: Dictation<State>,
    /// The tab, the screens and whether New task is up, where the dictation began.
    dictating: Option<(Tab, Vec<Screen>, bool)>,
    pub waker: Option<Waker>,
    /// This is the app a person launched, not a scene or a test: only it writes to the phone's store and searches the network.
    pub launched: bool,
    jobs: Vec<Job>,
    watches: HashMap<TaskRef, huntaway_client::Watch>,
}

impl State {
    /// Takes what the last launch kept, unless the app has got further by itself.
    pub fn begin(&mut self, kept: crate::keep::Kept) {
        self.launched = true;
        if self.phase != Phase::Starting {
            return;
        }
        self.picked_profile = kept.profile;
        match kept.link {
            Some(link) => {
                // The link that launched the app came first, and a board starts from nothing.
                let opened = self.pages.link.take();
                self.use_board(link);
                self.pages.link = opened;
            }
            None => {
                self.phase = Phase::Connect;
                screens::connect::enter(self);
            }
        }
    }

    /// Uses `link`'s board from now on.
    pub fn use_board(&mut self, link: BoardLink) {
        self.leave_board();
        self.client = Some(Client::connect(link.clone(), self.wake()));
        self.link = link;
        self.phase = Phase::Board;
    }

    /// Lets go of the board and all that showed it; answers its client, for a last call.
    pub fn leave_board(&mut self) -> Option<Client> {
        let old = std::mem::take(self);
        *self = Self {
            phase: Phase::Connect,
            picked_profile: old.picked_profile,
            waker: old.waker,
            launched: old.launched,
            dictation: old.dictation,
            ..Self::default()
        };
        old.client
    }

    /// Keeps the link and the picked profile for the next launch.
    pub fn keep(&self) {
        if !self.launched {
            return;
        }
        let link = (self.phase == Phase::Board).then(|| self.link.clone());
        crate::keep::write(crate::keep::Kept { link, profile: self.picked_profile.clone() });
    }

    /// The profile whose projects, assistant and documents are shown.
    pub fn profile(&self) -> Option<&str> {
        huntaway_client::logic::board::shown_profile(&self.board.profiles, self.picked_profile.as_deref())
    }

    /// What the client's threads call to have the poll run.
    pub fn wake(&self) -> huntaway_client::Wake {
        self.waker.clone().unwrap_or_else(|| Arc::new(|| {}))
    }

    /// Runs `then` with a call's answer, on the UI thread, at the next poll after it comes.
    pub fn when<T: 'static>(&mut self, mut pending: Pending<T>, then: impl FnOnce(&mut State, Result<T, CallError>, &mut Tx) + 'static) {
        let mut then = Some(then);
        self.jobs.push(Box::new(move |s, tx| {
            let Some(answer) = pending.take() else { return false };
            if let Some(then) = then.take() {
                then(s, answer, tx);
            }
            true
        }));
    }

    /// Runs `then` on the UI thread after `delay`.
    pub fn after(&mut self, tx: &mut Tx, delay: Duration, then: impl FnOnce(&mut State, &mut Tx) + 'static) {
        let due = tx.clock() + delay.as_secs_f64();
        let mut then = Some(then);
        tx.wake_at(due);
        self.jobs.push(Box::new(move |s, tx| {
            if tx.clock() < due {
                return false;
            }
            if let Some(then) = then.take() {
                then(s, tx);
            }
            true
        }));
    }

    pub fn open(&mut self, screen: Screen) {
        self.sheet = None;
        if self.stack.last() != Some(&screen) {
            self.stack.push(screen);
        }
    }

    pub fn close_sheet(&mut self, _tx: &mut Tx) {
        self.sheet = None;
    }

    /// Back: the sheet, then the last screen. False when there is nothing of the app's to close.
    pub fn back(&mut self) -> bool {
        self.sheet.take().is_some() || self.stack.pop().is_some()
    }

    /// Writes what was dictated since the last poll, and drops a dictation whose screen was left.
    fn listen(&mut self, tx: &mut Tx) -> bool {
        let heard = self.dictation.poll();
        for (write, text) in heard.writes {
            write(self, &text);
        }
        if let Some(wait) = self.dictation.wakes_in() {
            tx.wake_after(wait);
        }
        let Some(owner) = self.dictation.owner().map(str::to_owned) else {
            self.dictating = None;
            return heard.changed;
        };
        let here = (self.tab, self.stack.clone(), self.sheet == Some(Sheet::NewTask));
        if *self.dictating.get_or_insert_with(|| here.clone()) == here {
            return heard.changed;
        }
        self.dictating = None;
        self.dictation.cancel(&owner);
        true
    }

    /// Takes what the client's threads have brought since the last poll. True when something shown changed.
    pub fn sync(&mut self, now: i64, tx: &mut Tx) -> bool {
        let mut changed = screens::connect::poll(self);
        changed |= self.listen(tx);
        for mut job in std::mem::take(&mut self.jobs) {
            if job(self, tx) {
                changed = true;
            } else {
                self.jobs.push(job);
            }
        }
        let Some(client) = self.client.clone() else { return changed };
        let minute = now - now.rem_euclid(60_000);
        if minute != self.now {
            self.now = minute;
            tx.wake_after(Duration::from_millis((minute + 60_000 - now).unsigned_abs()));
            changed = true;
        }
        let board = client.board();
        if board.revision != self.board.revision {
            self.board = board;
            changed = true;
        }
        screens::task::mark_read(self);
        screens::assistant::ask(self);
        let wanted = self.shown_threads();
        self.watches.retain(|task, _| wanted.contains(task));
        self.threads.retain(|task, _| wanted.contains(task));
        for task in wanted {
            let watch = self.watches.entry(task.clone()).or_insert_with(|| client.watch(&task.host, &task.id));
            let view = watch.view();
            if self.threads.get(&task).is_none_or(|had| had.revision != view.revision) {
                self.threads.insert(task, view);
                changed = true;
            }
        }
        screens::page::sync(self, tx) || changed
    }

    /// Loads a page of a watched thread's older items.
    pub fn older(&self, task: &TaskRef) {
        if let Some(watch) = self.watches.get(task) {
            watch.load_older();
        }
    }

    fn shown_threads(&self) -> Vec<TaskRef> {
        let mut shown: Vec<TaskRef> = self.stack.iter().filter_map(|s| if let Screen::Task(t) = s { Some(t.clone()) } else { None }).collect();
        if self.tab == Tab::Assistant {
            shown.extend(screens::assistant::thread(self));
        }
        shown
    }
}
