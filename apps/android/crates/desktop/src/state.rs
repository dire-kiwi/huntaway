//! The app's one state, and how calls to the board come back into it. Nothing in a view waits.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use huntaway_client::logic::board::unread_in_review;
use huntaway_client::logic::comments::Review;
use huntaway_client::logic::kanban::Scope;
use huntaway_client::logic::message::Attached;
use huntaway_client::logic::query::Kind as Label;
use huntaway_client::logic::relations::Relations;
use huntaway_client::logic::rows;
use huntaway_client::logic::sidebar::{group_of, group_projects, profile_of};
use huntaway_client::logic::time::Zone;
use huntaway_client::model::{Host, Project, Task};
use huntaway_client::{Board, BoardLink, CallError, Client, Pending, ThreadView};
use rune::{Key, KeyEvent, Mods, PopupMenuRequest, Tx, Waker};
use serde_json::{Value, json};

use crate::action::Action;
use crate::confirm::Confirm;
use crate::local::place::Place;
use crate::page::{self, Page, Stands};
use crate::pick::{self, Pick};
use crate::prefs::Prefs;
use crate::reads::Got;
use crate::saved::Written;
use crate::{
    add_project, analytics, attach, automations, board, composer, connect, details, dialogs, dictate, google, guide, inbox, links, memory, new_task, project,
    reads, requests, rewind, rules, sidebar, task, thread,
};

/// A task by its host and id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TaskRef {
    pub host: String,
    pub id: String,
}

impl TaskRef {
    pub fn of(t: &Task) -> Self {
        Self { host: t.host_id.clone(), id: t.id.clone() }
    }
}

/// Light or dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Look {
    /// As the computer is.
    #[default]
    System,
    Light,
    Dark,
}

impl Look {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn named(name: &str) -> Self {
        Self::ALL.into_iter().find(|l| l.name() == name).unwrap_or_default()
    }

    pub fn is_dark(self, system: bool) -> bool {
        if self == Self::System { system } else { self == Self::Dark }
    }
}

/// What can stand over a dialog.
pub enum Top {
    /// A list to pick one of.
    Pick(Pick),
    /// Whether to do what can't be undone.
    Confirm(Rc<Confirm>),
    /// An Asana task for the one that is being written.
    Asana,
    /// A routine or an automation, as it is written.
    Automation,
    /// A dialog of Settings, over the one it was opened from.
    Settings(crate::settings::Dialog),
    /// What there is to know of something, beside the element of the key `anchor`.
    Help { anchor: String, label: String, said: std::borrow::Cow<'static, str> },
}

/// The one dialog or menu that can be open over the board and the task.
#[derive(Clone, Debug, PartialEq)]
pub enum Over {
    /// A dialog of Settings.
    Settings(crate::settings::Dialog),
    /// A card's menu, where the pointer was.
    CardMenu(TaskRef, [f32; 2]),
    /// The agent's todos aren't done: whether to move the task all the same.
    Held(board::Move),
    /// A done task's work isn't merged: whether to call it done all the same.
    Unmerged(board::Asked),
    /// What is ready for merge.
    Queue,
    /// What waits for its reminder.
    Reminders,
    /// When to be reminded of a task that was dropped on them.
    Remind(TaskRef),
    Filter,
    Sort,
    /// A stack's menu, by its key, where the pointer was.
    StackMenu(String, [f32; 2]),
    /// A pen's menu, by the profile and its key, where the pointer was.
    PenMenu(String, Option<(f32, f32)>),
    /// The pens that aren't active.
    Pens,
    /// Which pen the picked tasks go in; the first of them.
    Picked(TaskRef),
    Ask(dialogs::Ask),
    /// When to be reminded of the open task.
    TaskReminder(TaskRef),
    /// The menu of something an assistant works on, by its id, where the pointer was.
    Tracked(String, [f32; 2]),
    /// Which Asana task it is linked to.
    Asana(TaskRef),
    /// What the assistant may do without asking.
    Rules(TaskRef),
    /// How full the agent's context is.
    Context(TaskRef),
    /// The subagents of its thread.
    Agents(TaskRef),
    /// What another assistant knows, for this one's memory.
    Import(TaskRef),
    /// What something in an interactive reply opened.
    Reply(TaskRef, crate::interactive::Place),
    /// Which message to go back to, and how.
    Rewind(TaskRef),
    /// The tasks made from one prompt with this one, beside each other.
    Compare(TaskRef),
    Projects,
    /// A project's menu in the sidebar, by its host and id, where the pointer was.
    ProjectMenu(String, String, [f32; 2]),
    /// The menu of a profile, by its name.
    ProfileMenu(String, [f32; 2]),
    /// A group's, by its host and name.
    GroupMenu(String, String, [f32; 2]),
    /// The menu of a task that the sidebar lists: with a star, a reminder or in the inbox.
    MarkedMenu(TaskRef, [f32; 2]),
    NewTask,
    AppMenu,
    /// What the agent may do without asking.
    Modes(TaskRef),
    /// The models its agent can run with.
    Model(TaskRef),
    /// How hard it can think.
    Effort(TaskRef),
    /// The versions of a document of the open task.
    Versions(TaskRef, Label),
    /// The days a brief was written on.
    Briefs(TaskRef),
    /// A picture, by its host, over everything.
    Picture(String, Attached),
    /// How an assistant's Google account is connected.
    Google(google::Of),
    /// Which mode a plan goes on in, by its request.
    PlanModes(String),
    Disconnect,
}

/// Whether the app has a board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Reading the kept link.
    #[default]
    Starting,
    Connect,
    /// The server of this computer starts, or didn't.
    Local,
    Board,
}

/// Something worked out of the board, and the board (which one, its revision) it is of.
type OfBoard<T> = RefCell<Option<((u64, u64), Rc<T>)>>;
type Job = Box<dyn FnMut(&mut State, &mut Tx) -> bool>;

#[derive(Default)]
pub struct State {
    pub phase: Phase,
    pub client: Option<Client>,
    pub link: BoardLink,
    pub board: Arc<Board>,
    /// How many boards were used before this one, whose revisions start over.
    pub boards: u64,
    /// The watched threads, by task: the open task's.
    pub threads: HashMap<TaskRef, Arc<ThreadView>>,
    /// The wall clock in milliseconds: to the second while an agent runs, else to the minute.
    pub now: i64,
    /// Where the person is, as far as clocks go.
    pub zone: Zone,
    pub look: Look,
    pub prefs: Prefs,
    /// What the person chose to see; [`State::scope`] says what is seen.
    pub picked: Option<Scope>,
    /// What fills the window beside the sidebar.
    pub page: Page,
    pub paging: page::Ui,
    pub open: Option<TaskRef>,
    /// The open task, when the board leaves it out.
    away: Option<(TaskRef, Arc<Task>)>,
    /// The open task is beside the board rather than over it.
    pub beside: bool,
    /// The window has the keyboard: what it shows is being looked at.
    pub focused: bool,
    pub over: Option<Over>,
    /// A text field's own menu (Linux has no native one).
    pub popup: Option<PopupMenuRequest>,
    pub connect: connect::Ui,
    pub local: crate::local::Ui,
    pub windows: crate::windows::Ui,
    pub forwards: crate::forward::Forwards,
    pub sidebar: sidebar::Ui,
    pub inbox: inbox::Ui,
    pub setup: crate::setup::Ui,
    pub plugins: crate::plugins::Ui,
    pub settings: crate::settings::Ui,
    pub notify: crate::notify::Ui,
    pub kanban: board::Ui,
    pub task: task::Ui,
    pub thread: thread::Ui,
    pub composer: composer::Ui,
    /// The comments on a task's changes that weren't sent yet.
    pub comments: HashMap<TaskRef, Review>,
    pub changes: crate::changes::Ui,
    pub code: crate::code::Ui,
    pub compare: crate::compare::Ui,
    pub terminals: crate::terminal::Ui,
    pub browser: crate::browser::Ui,
    pub desk: crate::desk::Ui,
    pub saved: crate::saved::Saved,
    pub dictation: dictate::Ui,
    pub pictures: attach::Pictures,
    pub requests: requests::Ui,
    pub new_task: new_task::Ui,
    /// The new tasks that were written and not made, by where they go.
    pub new_drafts: Vec<(String, new_task::Draft)>,
    /// What is written in the open [`Over::Ask`].
    pub asked: dialogs::Ui,
    pub pick: pick::Ui,
    /// What stands over all else, the last on top.
    pub top: Vec<Top>,
    pub confirming: Action,
    pub automations: automations::Ui,
    pub project_page: project::Ui,
    pub workflow: project::workflows::Editor,
    pub adding: add_project::Ui,
    pub links: links::Ui,
    pub rules: rules::Ui,
    pub memory: memory::Ui,
    pub rewind: rewind::Ui,
    pub google: google::Ui,
    pub analytics: analytics::Ui,
    pub guide: guide::Ui,
    pub gallery: crate::gallery::Ui,
    pub interactive: crate::interactive::Ui,
    pub learn: crate::learn::Ui,
    pub usage: Action,
    pub waker: Option<Waker>,
    /// The link came with the launch or this is a scene or a test: nothing is kept.
    pub passing: bool,
    /// This is the app in its window, not a scene or a test: it may look for boards on the network.
    pub launched: bool,
    pub reads: reads::Reads,
    /// How the board's tasks hang together.
    relations: OfBoard<Relations>,
    /// The task whose branch was copied a moment ago, and until when to say so.
    pub copied: Option<(TaskRef, i64)>,
    jobs: Vec<Job>,
    watches: HashMap<TaskRef, huntaway_client::Watch>,
}

impl State {
    /// Takes what the last launch kept.
    pub fn begin(&mut self, kept: crate::keep::Kept) {
        if self.phase != Phase::Starting {
            return;
        }
        (self.look, self.prefs) = (kept.look, kept.prefs);
        let named = || self.launched.then(Place::here).flatten()?.elsewhere;
        match kept.link {
            _ if kept.here => self.use_this_computer(),
            Some(link) => self.use_board(link),
            // The Electron app's own setting, which is read again at each launch.
            None if !self.passing
                && let Some((url, token)) = named() =>
            {
                self.use_board(BoardLink { url, token })
            }
            None => {}
        }
        if self.phase == Phase::Starting {
            connect::enter(self);
        }
    }

    /// Starts with the board handed to this launch, and keeps nothing of it. Without a usable one it says why and asks.
    pub fn begin_with(&mut self, link: Result<BoardLink, String>) {
        self.passing = true;
        let (link, why) = link.map_or_else(|why| (None, Some(why)), |link| (Some(link), None));
        self.begin(crate::keep::Kept { link, ..Default::default() });
        self.connect.error = why.map(|why| (connect::Way::Address, why));
    }

    /// Uses `link`'s board from now on.
    pub fn use_board(&mut self, link: BoardLink) {
        self.leave_board();
        self.boards += 1;
        self.client = Some(Client::connect(link.clone(), self.wake()));
        self.link = link;
        self.phase = Phase::Board;
    }

    /// Lets go of the board and all that showed it.
    pub fn leave_board(&mut self) {
        let old = std::mem::take(self);
        // What was being written is for whoever comes back to that board.
        let written = Written::of(&old);
        *self = Self {
            boards: old.boards,
            look: old.look,
            prefs: old.prefs,
            focused: old.focused,
            local: old.local,
            waker: old.waker,
            passing: old.passing,
            launched: old.launched,
            zone: old.zone,
            ..Self::default()
        };
        written.put(self);
        connect::enter(self);
    }

    /// Keeps the link and the look for the next launch.
    pub fn keep(&self) {
        if !self.passing {
            let here = self.is_here();
            let link = (self.phase == Phase::Board && !here).then(|| self.link.clone());
            crate::keep::write(crate::keep::Kept { link, here, look: self.look, prefs: self.prefs.clone() });
        }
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

    /// This is the app in its window.
    pub fn launch(&mut self) {
        (self.launched, self.zone) = (true, Zone::local());
    }

    pub fn relations(&self) -> Rc<Relations> {
        let of = (self.boards, self.board.revision);
        let mut had = self.relations.borrow_mut();
        match had.as_ref().filter(|(at, _)| *at == of) {
            Some((_, relations)) => relations.clone(),
            None => had.insert((of, Rc::new(Relations::new(&self.board)))).1.clone(),
        }
    }

    /// Shows for a moment that `t`'s branch was copied.
    pub fn copied(&mut self, t: TaskRef, tx: &mut Tx) {
        self.copied = Some((t, crate::now() + 1200));
        tx.wake_after(Duration::from_millis(1210));
    }

    pub fn task(&self, t: &TaskRef) -> Option<&Arc<Task>> {
        let away = || self.away.as_ref().filter(|(of, _)| of == t).map(|(_, task)| task);
        self.board.tasks.get(&(t.host.clone(), t.id.clone())).or_else(away)
    }

    /// A task as its host has it, for what the board leaves out.
    pub fn sought(&self, t: &TaskRef) -> Got<Task> {
        self.read_as(&t.host, "tasks.get", json!({ "id": t.id }), None)
    }

    /// `task` with its review and summaries, which the board leaves out of those that are done.
    pub fn whole(&self, task: &Arc<Task>) -> Arc<Task> {
        if !task.detail_omitted {
            return task.clone();
        }
        let Got::Is(had) = self.sought(&TaskRef::of(task)) else { return task.clone() };
        Arc::new(Task { review: had.review.clone(), summaries: had.summaries.clone(), detail_omitted: false, ..(**task).clone() })
    }

    /// Finds the open task when the board leaves it out: a reviewer's thread that has ended, or one of an archived project.
    fn seek(&mut self) -> bool {
        let known = |t: &TaskRef| self.board.tasks.contains_key(&(t.host.clone(), t.id.clone()));
        let Some(t) = self.open.clone().filter(|t| self.board.loaded && !known(t)) else { return self.away.take().is_some() };
        let Got::Is(had) = self.sought(&t) else { return false };
        if self.away.as_ref().is_some_and(|(of, _)| *of == t) {
            return false;
        }
        self.away = Some((t.clone(), Arc::new(Task { host_id: t.host, ..(*had).clone() })));
        true
    }

    pub fn host(&self, id: &str) -> Option<&Host> {
        self.board.hosts.iter().find(|h| h.id == id)
    }

    /// Whether something that is tried out is on, by the board's own settings.
    pub fn experiment(&self, name: &str) -> bool {
        let hub = self.board.local_host_id.as_deref().and_then(|id| self.host(id));
        hub.is_some_and(|h| h.settings.experiments.iter().any(|e| e == name))
    }

    pub fn project_of(&self, t: &Task) -> Option<&Project> {
        self.board.projects.iter().find(|p| p.host_id == t.host_id && Some(&p.id) == t.project_id.as_ref())
    }

    /// The agent a task runs: `claude`, `codex` or `acp`.
    pub fn agent_of(&self, t: &Task) -> &str {
        let config = self.board.configs.iter().find(|c| c.host_id == t.host_id && Some(&c.id) == t.claude_config_id.as_ref());
        config.map(|c| c.agent.as_str()).filter(|a| !a.is_empty()).unwrap_or("claude")
    }

    /// What the board shows: what was picked while it is there, else the first profile.
    pub fn scope(&self) -> Option<Scope> {
        let first = || {
            let had = self.prefs.profile.clone().filter(|name| self.board.profiles.iter().any(|p| p.name == *name));
            had.or_else(|| self.board.profiles.first().map(|p| p.name.clone())).map(Scope::Profile)
        };
        self.picked.as_ref().filter(|scope| self.is_there(scope)).cloned().or_else(first)
    }

    /// The profile that is shown: that of what is shown, but a project that is pinned to every profile is shown in the
    /// one it was opened from.
    pub fn profile(&self) -> Option<&str> {
        let had = self.prefs.profile.as_deref().filter(|name| self.board.profiles.iter().any(|p| p.name == *name));
        let of = |host: &str, id: &str| profile_of(&self.board, host, id);
        match self.scope()? {
            Scope::Profile(name) => self.board.profiles.iter().find(|p| p.name == name).map(|p| p.name.as_str()),
            Scope::Project { host, id } => {
                let p = self.project(&host, &id)?;
                had.filter(|_| self.prefs.marks.is_pinned(p)).or_else(|| of(host.as_str(), &p.profile_id))
            }
            Scope::Group { host, name } => {
                let projects = group_projects(&self.board, &host, &name);
                let planned = self.board.tasks.values().filter(|t| t.host_id == host && group_of(t) == Some(&name));
                let mut owners = projects.iter().map(|p| of(&host, &p.profile_id)).chain(planned.map(|t| of(&host, &t.profile_id))).flatten();
                let first = owners.next();
                had.filter(|had| first == Some(had) || owners.any(|o| o == *had)).or(first)
            }
        }
    }

    pub fn open_task(&mut self, t: TaskRef) {
        self.over = None;
        self.go_to_its_page(&t);
        self.kanban.leave_search();
        if self.open.as_ref() != Some(&t) {
            self.open = Some(t);
            self.top.clear();
            self.task.left();
            self.memory.left();
            self.thread.left();
            self.changes.left();
            self.code.left();
        }
    }

    /// An assistant's thread is a page of its own; in the threads workspace every thread is, in its own profile's inbox.
    fn go_to_its_page(&mut self, t: &TaskRef) {
        let Some(task) = self.task(t).cloned() else { return };
        if let Some(page) = self.page_of(&task) {
            if self.page != page {
                self.visit(page);
            }
        } else if self.prefs.threads {
            self.page = Page::Board;
            let owner = profile_of(&self.board, &task.host_id, &task.profile_id).filter(|name| self.profile() != Some(name));
            if let Some(name) = owner.map(str::to_owned) {
                self.show(Scope::Profile(name));
            }
        }
    }

    pub fn close_task(&mut self, _: &mut Tx) {
        self.shut_task();
    }

    pub fn shut_task(&mut self) {
        self.open = None;
        self.over = None;
        self.top.clear();
        self.task.left();
        self.memory.left();
        self.thread.left();
        self.changes.left();
        self.code.left();
    }

    /// Out of what is read of the open task: a file or a panel of its tabs, a subagent's thread, then the task.
    pub fn leave_task(&mut self, tx: &mut Tx) {
        let out = KeyEvent { key: Key::Escape, mods: Mods::NONE };
        if crate::changes::on_key(self, &out, tx) || crate::code::on_key(self, &out, tx) {
            return;
        }
        if self.open.clone().is_none_or(|t| !crate::agents::back(self, &t)) && self.stands() != Some(Stands::Whole) {
            self.close_task(tx);
        }
    }

    /// Closes what stands over the board and the task.
    pub fn close_over(&mut self, _: &mut Tx) {
        self.over = None;
        self.kanban.sub = None;
    }

    /// Closes what stands on top.
    pub fn close_top(&mut self, _: &mut Tx) {
        self.top.pop();
    }

    /// `tasks.update`, shown at once; a refusal is said by [`State::say_refused`].
    pub fn update_task(&mut self, t: &TaskRef, patch: Value) {
        let Some(client) = self.client.clone() else { return };
        crate::notify::note_move(self, t, &patch);
        let answer = client.update_task(&t.host, &t.id, patch);
        if self.open.as_ref() == Some(t) {
            self.task.refused = None;
        }
        let t = t.clone();
        self.when(answer, move |s, answer, _| match answer {
            Ok(_) => s.reread(&["git.mergeWork"]),
            Err(why) => s.say_refused(&t, why.text),
        });
    }

    /// Says why something didn't work, where the person is.
    pub fn say(&mut self, why: String) {
        let said = if self.open.is_some() { &mut self.task.refused } else { &mut self.kanban.error };
        *said = Some(why);
    }

    /// Says why a task wasn't changed: in the task while it is open, for it may cover the board, else over the board.
    pub fn say_refused(&mut self, t: &TaskRef, why: String) {
        let said = if self.open.as_ref() == Some(t) { &mut self.task.refused } else { &mut self.kanban.error };
        *said = Some(why);
    }

    /// Closes what stands over the board for a task that isn't there any more, or that is already where it asks to move
    /// it: nothing would be drawn of it, and it would keep the keys from the board.
    fn close_over_gone(&mut self) -> bool {
        let gone = match &self.over {
            Some(
                Over::CardMenu(t, _)
                | Over::MarkedMenu(t, _)
                | Over::Modes(t)
                | Over::Remind(t)
                | Over::TaskReminder(t)
                | Over::Asana(t)
                | Over::Rules(t)
                | Over::Model(t)
                | Over::Effort(t)
                | Over::Versions(t, _)
                | Over::Briefs(t),
            ) => self.task(t).is_none(),
            Some(Over::Compare(t) | Over::Context(t) | Over::Agents(t) | Over::Import(t) | Over::Rewind(t) | Over::Reply(t, _)) => self.task(t).is_none(),
            Some(Over::ProjectMenu(host, id, _)) => self.project(host, id).is_none(),
            Some(Over::Ask(ask)) => ask.task().is_some_and(|t| self.task(t).is_none()),
            Some(Over::Held(m)) => self.task(&m.task).is_none(),
            Some(Over::Unmerged(asked)) => self.task(&asked.to.task).is_none_or(|t| t.status == asked.to.to),
            _ => false,
        };
        if gone {
            self.over = None;
        }
        let lost = |top: &Top| matches!(top, Top::Pick(pick) if pick.task().is_some_and(|t| self.task(t).is_none()));
        let lost = self.top.iter().position(lost);
        if let Some(at) = lost {
            self.top.truncate(at);
        }
        gone || lost.is_some()
    }

    /// Asks about unmerged work once nothing is in the way: the host says so late, and the person may have opened
    /// something since, be typing or in a field's own menu, or be in the middle of a click. A task that was moved
    /// meanwhile isn't asked about.
    fn ask_unmerged(&mut self, tx: &mut Tx) -> bool {
        let mut waiting = std::mem::take(&mut self.kanban.unmerged);
        waiting.retain(|asked| !asked.unmerged || self.task(&asked.to.task).is_some_and(|t| t.status == asked.from));
        self.kanban.unmerged = waiting;
        let Some(next) = self.kanban.unmerged.iter().position(|asked| asked.unmerged) else { return false };
        // The open task's own question comes over it.
        let own = self.open.as_ref() == Some(&self.kanban.unmerged[next].to.task);
        let covered = self.popup.is_some() || self.over.is_some() || !self.top.is_empty() || (self.covers() && !own);
        if covered || tx.text_focused() || crate::shell::hand_busy(tx) {
            return false;
        }
        self.over = Some(Over::Unmerged(self.kanban.unmerged.remove(next)));
        true
    }

    /// A task in review is seen while it is open in a window that is looked at: its host is told once for each time it
    /// comes there.
    fn mark_seen(&mut self) {
        let fresh = self.open.as_ref().and_then(|open| self.task(open)).is_some_and(|t| unread_in_review(t));
        // Until the host answers, that it is read is only what this app shows; a refusal isn't asked for again.
        if self.task.seen.as_ref().is_some_and(|seen| Some(&seen.task) != self.open.as_ref() || !fresh && !seen.telling) {
            self.task.seen = None;
        }
        let (Some(open), Some(client)) = (self.open.clone().filter(|_| fresh && self.focused && self.task.seen.is_none()), &self.client) else { return };
        let answer = client.update_task(&open.host, &open.id, json!({ "review_unread": false }));
        self.task.seen = Some(task::Seen { task: open.clone(), telling: true });
        self.when(answer, move |s, answer, _| {
            if let Some(seen) = s.task.seen.as_mut().filter(|seen| seen.task == open) {
                seen.telling = false;
            }
            if let Err(why) = answer {
                s.say_refused(&open, why.text);
            }
        });
    }

    /// Takes what the client's threads have brought since the last poll. True when something shown changed.
    pub fn sync(&mut self, now: i64, tx: &mut Tx) -> bool {
        let mut changed = false;
        for mut job in std::mem::take(&mut self.jobs) {
            if job(self, tx) {
                changed = true;
            } else {
                self.jobs.push(job);
            }
        }
        changed |= connect::poll(self) | crate::local::poll(self) | project::workflows::poll(self, tx) | analytics::poll(self, tx) | guide::poll(self, tx);
        changed |= self.copied.take_if(|(_, until)| *until <= now).is_some();
        crate::saved::follow(self, now, tx);
        let Some(client) = self.client.clone() else {
            changed |= crate::setup::follow(self) | page::follow(self);
            task::follow(self);
            changed |= new_task::follow(self, tx);
            return changed | self.follow_panes(now, tx);
        };
        let board = client.board();
        if board.revision != self.board.revision {
            let before = std::mem::replace(&mut self.board, board);
            crate::notify::observe(self, &before);
            self.reread_news(&before);
            changed = true;
        }
        crate::notify::follow(self, now, tx);
        changed |= crate::settings::server::follow(self, now) | crate::settings::hosts::follow(self, now);
        changed |= crate::setup::follow(self) | page::follow(self);
        task::follow(self);
        let running = self.board.tasks.values().any(|t| t.running && t.run_started_at.is_some()) || crate::settings::network::counts_down(self);
        let step = if running { 1000 } else { 60_000 };
        let tick = now - now.rem_euclid(step);
        if tick != self.now {
            self.now = tick;
            tx.wake_after(Duration::from_millis((tick + step - now).unsigned_abs()));
            changed = true;
        }
        details::follow(self);
        memory::follow(self);
        changed |= new_task::follow(self, tx);
        changed |= links::poll(self, now, tx) | add_project::poll(self, now, tx) | crate::dictate::poll(self, tx);
        self.pictures.tidy(now);
        changed |= self.sync_reads(now, tx);
        changed |= self.seek() | self.follow_panes(now, tx);
        changed |= self.close_over_gone();
        changed |= self.ask_unmerged(tx);
        self.mark_seen();
        self.watches.retain(|t, _| Some(t) == self.open.as_ref());
        self.threads.retain(|t, _| Some(t) == self.open.as_ref());
        if let Some(open) = self.open.clone() {
            let watch = self.watches.entry(open.clone()).or_insert_with(|| client.watch(&open.host, &open.id));
            let view = watch.view();
            if self.threads.get(&open).is_none_or(|had| had.revision != view.revision || !rows::same_thread(had, &view)) {
                self.threads.insert(open, view);
                changed = true;
            }
        }
        changed
    }

    fn follow_panes(&mut self, now: i64, tx: &mut Tx) -> bool {
        let files = crate::changes::follow(self, now) | crate::code::follow(self) | crate::compare::follow(self, now);
        files
            | crate::learn::follow(self, now, tx)
            | crate::terminal::follow(self, now, tx)
            | crate::browser::follow(self, now, tx)
            | crate::desk::follow(self, now, tx)
    }

    /// Loads a page of the open thread's older items.
    pub fn older(&self, t: &TaskRef) {
        if self.threads.get(t).is_some_and(|v| v.older && !v.loading_older)
            && let Some(watch) = self.watches.get(t)
        {
            watch.load_older();
        }
    }
}
