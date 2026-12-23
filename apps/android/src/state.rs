//! The app's one state, its navigation, and how calls to the board come back into it.
//!
//! Every screen keeps its own part (`screens::*::Ui`) here and draws from the state alone; nothing in a view waits.

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_client::{Board, BoardLink, CallError, Client, Pending, ThreadView};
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

/// A plugin's page, as `PageRef` in apps/mobile/src/logic/pages.ts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PageRef {
    pub plugin: String,
    pub path: String,
    pub search: String,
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
    /// The wall clock in milliseconds, brought up to date by the poll at most every 15 seconds.
    pub now: i64,
    pub tab: Tab,
    pub stack: Vec<Screen>,
    pub sheet: Option<Sheet>,
    pub picked_profile: Option<String>,
    /// `<host id>/<project id>`, or every project.
    pub picked_project: Option<String>,
    pub connect: screens::connect::Ui,
    pub tasks: screens::tasks::Ui,
    pub new_task: screens::new_task::Ui,
    pub thread: screens::thread::Ui,
    pub docs: screens::docs::Ui,
    pub waker: Option<Waker>,
    jobs: Vec<Job>,
    watches: HashMap<TaskRef, huntaway_client::Watch>,
}

impl State {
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

    /// Takes what the client's threads have brought since the last poll. True when something shown changed.
    pub fn sync(&mut self, now: i64, tx: &mut Tx) -> bool {
        let mut changed = false;
        if now - self.now >= 15_000 {
            self.now = now;
            changed = true;
        }
        for mut job in std::mem::take(&mut self.jobs) {
            if job(self, tx) {
                changed = true;
            } else {
                self.jobs.push(job);
            }
        }
        let Some(client) = self.client.clone() else { return changed };
        let board = client.board();
        if board.revision != self.board.revision {
            self.board = board;
            changed = true;
        }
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
        changed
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
