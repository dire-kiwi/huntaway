//! A task's thread (HE-141, G3.2): apps/web/src/components/task/Thread.tsx's `ThreadView` and the rows of
//! task/thread/ (ItemList, items, tools, subagents), drawn from the thread huntaway-client follows (`threads.watch`, older
//! pages with `threads.page`) as itemModel.ts makes rows of it ([`model`]).
//!
//! ```ignore
//! let thread = cx.new(|cx| ThreadView::new(client.clone(), "HE-12", cx)); // a task's id or key
//! ```
//!
//! [`ThreadView`] is the scrolled list of the thread (Thread.tsx's scroller, and the subagent bar over it when a
//! subagent's own thread is shown); the composer, the background banner ([`background`]) and the summaries above it are
//! the task view's (G3.1, G3.4). The rows are a virtual list (GPUI's `list`, heights measured): it starts at the end, stays there while
//! the thread grows, and keeps what's on screen where it was as older pages come in above it. Scrolled near the top, it
//! loads the page before.
//!
//! The cards (G3.3) are [`cards`]': the request cards (permissions, questions, plans, the board's approvals, quizzes,
//! connections), the assistant's suggestions, interactive (A2UI) replies and HTML pages (in frames, crate::frames).
//! Rewinding from a user message is G3.5's ([`rewind`]: the mark beside it, on the task's `checkpoints.turns`).
//! The subagents (HE-112) are [`agents`]': the Subagents section beside the thread and the header's Agents pill, each
//! showing a subagent's own thread here; "Show in thread" reveals its row. Folding finished turns follows Settings →
//! Experiments' `fold_turns`. In the web build the rows the list doesn't draw are in the accessibility mirror too
//! ([`ThreadView::undrawn_rows`]).
//! Not done: a published document's link under its call, selecting text across rows
//! (each Markdown row selects its own).

pub mod agents;
pub(crate) mod background;
mod cards;
pub mod model;
mod rewind;
mod rows;
mod text;
pub mod tools;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FollowMode, IntoElement, ListAlignment,
    ListState, ParentElement, Render, SharedString, Styled, WeakEntity, Window, div, list, px,
};
use huntaway_client::client::{Client, ThreadHandle};
use huntaway_markdown::{LinkTarget, Markdown, Options, TaskLink};
use huntaway_protocol::domain::Task;
use huntaway_widgets::theme;

use model::{FoldedTurn, Row, ThreadModel};
use text::Drift;

/// The key [`ThreadView::settle`] keeps the last row's bottom's move under.
const TAIL: &str = "\u{0}tail";

/// Thread.tsx's thread column: `max-w-3xl` (768px).
pub const COLUMN: f32 = 768.;

/// The column's padding beside its rows, and over the first and under the last: `px-5 py-6 narrow:px-3 narrow:py-4`.
fn pads(narrow: bool) -> (f32, f32) {
    if narrow { (12., 16.) } else { (20., 24.) }
}

/// What the list shows, one entry a row (`space-y-4` between them).
#[derive(Clone, Debug)]
enum Entry {
    /// Why the thread can't be shown, and the way to try again.
    Notice(String),
    /// "Load earlier messages" (or that they're loading).
    Older,
    /// A row of the main conversation, with the key it keeps (a tool group keeps its first one).
    Row(String, Rc<Row>),
    /// A finished turn folded into one row (the "Fold finished turns" experiment).
    Folded(Rc<FoldedTurn>),
    /// The reply being written.
    Streaming,
    /// "Working…", or what the agent waits on.
    Working,
}

impl Entry {
    fn key(&self) -> &str {
        match self {
            Entry::Notice(_) => "notice",
            Entry::Older => "older",
            Entry::Row(key, _) => key,
            Entry::Folded(t) => &t.at,
            Entry::Streaming => "streaming",
            Entry::Working => "working",
        }
    }

    /// Whether it draws the same as `other` (a row's content compared by identity, as the model keeps what's
    /// unchanged).
    fn same(&self, other: &Entry) -> bool {
        match (self, other) {
            (Entry::Row(a, x), Entry::Row(b, y)) => a == b && Rc::ptr_eq(x, y),
            (Entry::Folded(a), Entry::Folded(b)) => a == b,
            (Entry::Notice(a), Entry::Notice(b)) => a == b,
            (Entry::Older, Entry::Older)
            | (Entry::Streaming, Entry::Streaming)
            | (Entry::Working, Entry::Working) => true,
            _ => false,
        }
    }

    /// Whether it's one of the thread's own rows (`space-y-4`'s children), rather than the notice or the loader
    /// above them.
    fn in_column(&self) -> bool {
        !matches!(self, Entry::Notice(_) | Entry::Older)
    }
}

/// The thread of one task: see the module.
pub struct ThreadView {
    client: Client,
    /// The task as asked for: its id or key.
    want: String,
    /// Its host's id, once the board has it.
    host: String,
    /// Itself, for the cards' buttons.
    entity: WeakEntity<Self>,
    /// What the cards keep between frames (G3.3).
    cards: cards::Cards,
    task: Option<Arc<Task>>,
    /// Where its paths are shown relative to (its worktree, or its project's repository).
    cwd: Option<String>,
    handle: Option<ThreadHandle>,
    /// The client's thread as last read.
    thread: huntaway_client::thread::ThreadView,
    preview: Option<String>,
    model: ThreadModel,
    entries: Vec<Entry>,
    list: ListState,
    /// Each tool group's key, by its calls: a group keeps the key it was first drawn with as older calls join it.
    group_keys: HashMap<String, String>,
    /// What's opened: tool calls, groups, thinking, events, subagents, prompts, folded turns.
    open: HashSet<String>,
    /// The subagent whose own thread is shown in place of the main one.
    viewing: Option<String>,
    older_failed: bool,
    /// The "Fold finished turns" experiment.
    pub fold_turns: bool,
    /// Draw the page's thin scrollbar beside the rows when they overflow (Chromium's; headless Chromium, as the screenshots
    /// take the React page, hides its scrollbars).
    scrollbar: bool,
    /// The window is a phone's (`narrow:`), as of the last frame.
    narrow: bool,
    markdowns: RefCell<HashMap<String, Entity<Markdown>>>,
    /// Each entry's drift as last laid out (see [`text::Drift`]), with the Markdown documents in it, by its key.
    drifts: HashMap<String, (Drift, Vec<Entity<Markdown>>)>,
    /// The drift of the entry being drawn.
    drift: Drift,
    /// The Markdown documents of the entry being drawn.
    drift_docs: Vec<Entity<Markdown>>,
    /// The pixels each entry is moved down by (or up), so the rows land where Chromium's do (see [`Self::settle`]).
    fixes: HashMap<String, f32>,
    /// Where Chromium's row starts below each one's box, then (a fraction of a pixel, either way).
    offsets: HashMap<String, f32>,
    settling: bool,
    sub_scroll: gpui::ScrollHandle,
    on_drawn: Option<Box<dyn FnOnce()>>,
    /// What opens the tasks the thread links to (a routine report's run, in a dialog over the page).
    pub router: Option<huntaway_client::route::Router>,
    /// The task as its view read it (`tasks.get`), for one the board hasn't got (a routine's thread): its host and it.
    fetched: Option<(String, Arc<Task>)>,
    /// G3.5: the task's turns, for the user messages' rewind marks.
    turns: rewind::ThreadTurns,
    /// Each entry's height as last measured, by its key, for the mirror's nodes of rows not drawn.
    heights: Rc<RefCell<HashMap<String, f32>>>,
    /// The subagent "Show in thread" went to, and where its row was drawn, to scroll to once it is.
    reveal: Option<(String, DrawnAt)>,
    /// How far below the top of the screen the row the list was scrolled to by an older page should be, once the
    /// rows above it are measured (see [`Self::set_entries`]).
    keep_at: Option<gpui::Pixels>,
    /// An opened group of tool calls that grew above the screen: its key, its height and where in it the list was
    /// scrolled to before (see [`Self::set_entries`]).
    grown: Option<(String, gpui::Pixels, gpui::Pixels)>,
    /// Whether its rows have been measured once (and so it's scrolled where it will stay): the mirror reads them
    /// from then on.
    shown: bool,
    /// The thread's own focus, which a click on it (not in a field) takes: keys 1-9 pick in its cards then.
    keys: gpui::FocusHandle,
    _follow: Vec<gpui::Task<()>>,
}

impl ThreadView {
    /// The thread of `task` (its id or key) on `client`'s board, followed while this lives.
    pub fn new(client: Client, task: &str, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(1000.)).measure_all();
        list.set_follow_mode(FollowMode::Tail);
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |_, _window, cx| {
            // Later: the list's state is borrowed while it tells of a scroll.
            let this = this.clone();
            cx.defer(move |cx| {
                if let Some(this) = this.upgrade() {
                    this.update(cx, |v, cx| v.near_top(cx));
                }
            });
        });
        let board = client.board().clone();
        let follow = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let mut changes = board.changes();
            loop {
                if this.update(cx, |v, cx| v.board_changed(cx)).is_err() {
                    return;
                }
                if changes.next().await.is_none() {
                    return;
                }
            }
        });
        let (cards, frame_events) = cards::Cards::new(cx);
        let frames = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let mut events = frame_events;
            while let Some((id, event)) = events.next().await {
                if this
                    .update(cx, |v, cx| v.frame_event(&id, event, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        ThreadView {
            client,
            want: task.to_owned(),
            host: String::new(),
            entity: cx.entity().downgrade(),
            cards,
            task: None,
            cwd: None,
            handle: None,
            thread: Default::default(),
            preview: None,
            model: ThreadModel::default(),
            entries: vec![],
            list,
            group_keys: HashMap::new(),
            open: HashSet::new(),
            viewing: None,
            older_failed: false,
            fold_turns: false,
            scrollbar: SCROLLBARS.get(),
            narrow: false,
            markdowns: RefCell::new(HashMap::new()),
            drifts: HashMap::new(),
            drift: Drift::default(),
            drift_docs: vec![],
            fixes: HashMap::new(),
            offsets: HashMap::new(),
            settling: false,
            sub_scroll: gpui::ScrollHandle::new(),
            on_drawn: None,
            router: None,
            fetched: None,
            turns: Default::default(),
            heights: Default::default(),
            shown: false,
            reveal: None,
            keep_at: None,
            grown: None,
            keys: cx.focus_handle(),
            _follow: vec![follow, frames],
        }
    }

    /// Called once the thread has drawn its first items (the web build marks the page for scripts).
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    /// Whether it has anything to show (a thread with no items shows its task's notice, as Thread.tsx's `empty`).
    pub fn has_items(&self) -> bool {
        !self.entries.is_empty()
    }

    /// The task, once the board has it.
    pub fn task(&self) -> Option<&Arc<Task>> {
        self.task.as_ref()
    }

    /// The task's host, once the board has the task (empty until then).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Follows `task` on `host` though the board hasn't got it (a routine's thread, which no list has).
    pub fn set_fetched(&mut self, host: &str, task: Arc<Task>, cx: &mut Context<Self>) {
        self.fetched = Some((host.to_owned(), task));
        self.board_changed(cx);
    }

    /// It has rows to show, or its agent is running.
    pub fn has_rows(&self) -> bool {
        !self.entries.is_empty() || self.task.as_ref().is_some_and(|t| t.running)
    }

    /// Its thread is read and has nothing in it, and its agent isn't running (Thread.tsx's `empty`).
    pub fn loaded_empty(&self) -> bool {
        self.thread.snap.is_some()
            && self.entries.is_empty()
            && !self.task.as_ref().is_some_and(|t| t.running)
    }

    /// The board changed: the task as it is now, and its thread followed once its host is known.
    fn board_changed(&mut self, cx: &mut Context<Self>) {
        let board = self.client.board().get();
        let found = board.tasks.get(&self.want).or_else(|| {
            board
                .tasks
                .values()
                .find(|t| t.item.key.eq_ignore_ascii_case(&self.want))
        });
        let (host, task) = match (found, &self.fetched) {
            (Some(found), _) => (found.host_id.to_string(), found.item.clone()),
            (None, Some((host, task))) if task.id == self.want || task.key == self.want => {
                (host.clone(), task.clone())
            }
            _ => return,
        };
        let cwd = task.worktree_path.clone().or_else(|| {
            let pid = task.project_id.as_deref()?;
            board
                .projects
                .iter()
                .find(|p| p.item.id == pid)
                .map(|p| p.item.repo_path.clone())
        });
        let changed = self.task.as_ref().is_none_or(|t| !Arc::ptr_eq(t, &task));
        self.cwd = cwd;
        self.host = host.clone();
        self.task = Some(task.clone());
        if self.handle.is_none()
            && let Some(handle) = self.client.thread(&host, &task.id)
        {
            let (view, preview) = (handle.view.clone(), handle.preview.clone());
            self.handle = Some(handle);
            self._follow
                .push(cx.spawn(async move |this: WeakEntity<Self>, cx| {
                    let mut changes = futures::stream::select(view.changes(), preview.changes());
                    loop {
                        let (v, p) = (
                            view.get(),
                            preview.with(|p| p.as_ref().map(|p| p.text.clone())),
                        );
                        if this.update(cx, |t, cx| t.thread_changed(v, p, cx)).is_err() {
                            return;
                        }
                        if changes.next().await.is_none() {
                            return;
                        }
                    }
                }));
        }
        self.follow_turns(cx);
        // Settings → Experiments' "Fold finished turns" (ItemList.tsx's `experimentsAtom`).
        let fold = board.experiments().iter().any(|e| e == "fold_turns");
        if changed || fold != self.fold_turns {
            self.fold_turns = fold;
            self.rebuild(cx);
        }
    }

    fn thread_changed(
        &mut self,
        thread: huntaway_client::thread::ThreadView,
        preview: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let rebuild = thread != self.thread;
        self.thread = thread;
        self.preview = preview.filter(|p| !p.is_empty());
        if rebuild {
            self.rebuild(cx);
        } else {
            let entries = self.entries_now();
            self.set_entries(entries, cx);
        }
        self.load_back_to_viewed(cx);
    }

    fn running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.running)
    }

    /// The model again from the thread's window, and the list's entries from it.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        if let Some(snap) = &self.thread.snap {
            let context = snap.context.as_ref().map_or(0, Vec::len);
            self.model = model::build(
                &snap.items,
                &snap.requests,
                context,
                self.running(),
                Some(&self.model),
            );
        }
        self.sync_surfaces();
        let entries = self.entries_now();
        self.set_entries(entries, cx);
    }

    /// The mirror's nodes of the rows the list doesn't draw (scrolled far out of view), each at its place in the
    /// scrolled column with its text, as the React page has every loaded row in its DOM: a check finds them, and
    /// scrolls to one before a click. Those below the screen are where the list measured them; those above, spread
    /// over the height above it by the heights they had when drawn.
    fn undrawn_rows(
        &self,
        state: &ListState,
        quizzes: HashMap<String, cards::QuizSummary>,
    ) -> huntaway_a11y::Hook {
        let state = state.clone();
        let entries = self.entries.clone();
        let cwd = self.cwd.clone();
        let heights = self.heights.clone();
        let older = if self.thread.loading {
            "Loading earlier messages\u{2026}"
        } else if self.older_failed {
            "Couldn't load earlier messages. Try again"
        } else {
            "Load earlier messages"
        };
        let why = self.thread.failed.clone().unwrap_or_default();
        huntaway_a11y::hook(move |window, _cx| {
            let viewport = state.viewport_bounds();
            if viewport.size.height <= px(0.) {
                return;
            }
            let drawn = huntaway_a11y::recorded_keys();
            let first = state.logical_scroll_top();
            let mut heights = heights.borrow_mut();
            let mut at: Vec<Option<gpui::Bounds<gpui::Pixels>>> = vec![None; entries.len()];
            for (ix, e) in entries.iter().enumerate().skip(first.item_ix) {
                if let Some(b) = state.bounds_for_item(ix) {
                    heights.insert(e.key().to_owned(), f32::from(b.size.height));
                    at[ix] = Some(b);
                }
            }
            // Above the screen, from the top of the row it's scrolled into up, at the heights they had when drawn
            // (scaled to the height the list has above it).
            let above = (-f32::from(state.scroll_px_offset_for_scrollbar().y)
                - f32::from(first.offset_in_item))
            .max(0.);
            let guess: Vec<f32> = entries
                .iter()
                .take(first.item_ix)
                .map(|e| heights.get(e.key()).copied().unwrap_or(40.))
                .collect();
            let sum: f32 = guess.iter().sum();
            let scale = if sum > 0. { above / sum } else { 0. };
            let mut y = f32::from(viewport.top()) - f32::from(first.offset_in_item);
            for (ix, h) in guess.iter().enumerate().rev() {
                let h = h * scale;
                y -= h;
                at[ix] = Some(gpui::Bounds::new(
                    gpui::point(viewport.left(), px(y)),
                    gpui::size(viewport.size.width, px(h.max(1.))),
                ));
            }
            // The column's rows first (after those drawn, so in the same column), then the loader and the notice.
            let mut order: Vec<usize> = (0..entries.len()).collect();
            order.sort_by_key(|&ix| !entries[ix].in_column());
            for ix in order {
                let (e, Some(b)) = (&entries[ix], at[ix]) else {
                    continue;
                };
                // A quiz card is its group (`Question N`) with its pill's words, its hint and its mark's feedback
                // (`quiz-hint`, `quiz-marked`).
                let quiz = quizzes.get(e.key());
                let texts = |parts: Vec<String>| -> Vec<Node> {
                    parts
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .map(huntaway_a11y::text_node)
                        .collect()
                };
                let (key, parts) = match e {
                    Entry::Older => ("older".to_owned(), texts(vec![older.to_owned()])),
                    Entry::Notice(_) => ("notice".to_owned(), texts(vec![why.clone()])),
                    _ => match quiz {
                        Some(q) => {
                            let marker = |id: &str, text: &str| {
                                Node::new(Role::Generic)
                                    .attr("data-testid", id.to_owned())
                                    .text(text.to_owned())
                            };
                            let mut parts = texts(q.said.iter().cloned().collect());
                            parts.extend(q.hint.as_deref().map(|h| marker("quiz-hint", h)));
                            parts.extend(q.feedback.as_deref().map(|f| marker("quiz-marked", f)));
                            (format!("row:{}", e.key()), parts)
                        }
                        None => (
                            format!("row:{}", e.key()),
                            texts(entry_text(e, cwd.as_deref())),
                        ),
                    },
                };
                if parts.is_empty() || drawn.contains(key.as_str()) {
                    continue;
                }
                let mut node = Node::new(Role::Generic).key(key);
                if let Some(q) = quiz {
                    node = Node::new(Role::Group)
                        .name(q.label.clone())
                        .key(node.key.clone().unwrap_or_default());
                }
                // In the column the drawn rows are in (recorded just before these), which puts its rows in the order
                // they're shown: the thread's, as React's one column has them (a check's first card is the first).
                if e.in_column() {
                    node = node.in_group(column_node());
                }
                huntaway_a11y::leaf_with(node, b, parts, window);
            }
        })
    }

    /// Whether it's loaded and has nothing to show (Thread.tsx's `empty`: the task view shows its notice).
    pub fn is_empty(&self) -> bool {
        self.thread.snap.is_some()
            && self.thread.failed.is_none()
            && self.model.items.is_empty()
            && !self.running()
            && !self.more()
            && self.preview.is_none()
    }

    /// Whether there's more of the thread before what's loaded.
    fn more(&self) -> bool {
        self.thread
            .snap
            .as_ref()
            .and_then(|s| s.start)
            .is_some_and(|s| s > 0)
    }

    fn entries_now(&mut self) -> Vec<Entry> {
        let mut out = vec![];
        if let Some(why) = &self.thread.failed {
            out.push(Entry::Notice(why.clone()));
        }
        if self.more() {
            out.push(Entry::Older);
        }
        // G4.3: a learning thread's finished turns are always folded (ItemList.tsx's `learning`), its thinking with them.
        let learning = self.learning();
        let turns: Vec<Rc<FoldedTurn>> = if self.fold_turns || learning {
            model::finished_turns(&self.model.items, learning)
                .into_iter()
                .map(Rc::new)
                .collect()
        } else {
            vec![]
        };
        let hidden: HashSet<&String> = turns
            .iter()
            .filter(|t| !self.open.contains(&format!("turn:{}", t.at)))
            .flat_map(|t| t.folded.iter())
            .collect();
        let rows: Vec<Rc<Row>> = self.model.items.clone();
        for row in rows {
            if let Some(t) = turns.iter().find(|t| t.at == row.key()) {
                out.push(Entry::Folded(t.clone()));
            }
            if hidden.contains(&row.key().to_owned()) {
                continue;
            }
            let key = self.stable_key(&row);
            out.push(Entry::Row(key, row));
        }
        if self.preview.is_some() {
            out.push(Entry::Streaming);
        }
        if let Some(t) = &self.task
            && t.running
            && !t.background_work.as_ref().is_some_and(|b| b.idle)
        {
            out.push(Entry::Working);
        }
        out
    }

    /// A row's key as the list keeps it: a tool group's is the one it was first drawn with.
    fn stable_key(&mut self, row: &Row) -> String {
        let Row::Tools { key, calls } = row else {
            return row.key().to_owned();
        };
        let kept = calls
            .iter()
            .find_map(|c| self.group_keys.get(&c.id).cloned())
            .unwrap_or_else(|| key.clone());
        for c in calls {
            self.group_keys.insert(c.id.clone(), kept.clone());
        }
        kept
    }

    /// Shows `next`, telling the list which entries were added, removed or changed, so what's on screen stays put.
    fn set_entries(&mut self, next: Vec<Entry>, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.entries, next);
        let new = &self.entries;
        let prefix = old
            .iter()
            .zip(new.iter())
            .take_while(|(a, b)| a.key() == b.key())
            .count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a.key() == b.key())
            .count();
        let (old_mid, new_mid) = (prefix..old.len() - suffix, prefix..new.len() - suffix);
        // The space above a row depends on whether it's the column's first: the one after a change is laid out again.
        let mut changed: Vec<usize> = (0..prefix)
            .chain(new_mid.end..new.len())
            .filter(|&i| {
                let j = if i < prefix {
                    i
                } else {
                    i - new_mid.end + old_mid.end
                };
                !old[j].same(&new[i])
            })
            .collect();
        if new_mid.end < new.len() {
            changed.push(new_mid.end);
        }
        // Rows put in above the screen (an older page) leave what's on screen where it was, as Thread.tsx's `restore`
        // does: the list keeps its place by the row at its top, but not when that's the loader above the rows, so the
        // first row on screen after the change is noted, and put back where it was once the new rows are measured.
        let top = self.list.logical_scroll_top();
        let mut keep = None;
        // An opened group of tool calls an older page adds calls to grows above what's on screen in it: its height
        // before, to keep what was on screen where it was once it's measured again.
        let at_new = if top.item_ix < prefix {
            Some(top.item_ix)
        } else if top.item_ix >= old_mid.end {
            Some(top.item_ix - old_mid.end + new_mid.end)
        } else {
            None
        };
        if let Some(ix) = at_new
            && let (Some(Entry::Row(key, a)), Some(Entry::Row(_, b))) =
                (old.get(top.item_ix), new.get(ix))
            && let (Row::Tools { calls: before, .. }, Row::Tools { calls: after, .. }) =
                (&**a, &**b)
            && after.len() > before.len()
            && self.open.contains(&format!("group:{key}"))
            && let Some(bounds) = self.list.bounds_for_item(top.item_ix)
        {
            self.grown = Some((key.clone(), bounds.size.height, top.offset_in_item));
        }
        if !self.list.is_following_tail()
            && top.item_ix < old_mid.end
            && suffix > 0
            && old_mid != new_mid
        {
            let viewport = self.list.viewport_bounds();
            // The space above a row is 24px for the column's first (`py-6`; a phone's 16), 16 for the rest: what's kept
            // in place is the row's content, not its box.
            let over_first = pads(self.narrow).1;
            let pad = |entries: &[Entry], ix: usize| {
                if entries[..ix].iter().any(Entry::in_column) {
                    16.
                } else {
                    over_first
                }
            };
            // The first row after the change, if it's on screen: one below it (rows put in below what's on screen, a
            // card in front of the working row at the end while the thread is scrolled up) is left alone, as the
            // list's place by its top row doesn't move. Put back, it was scrolled to as the top row (as far as the
            // end allowed) and then that far up again, which took the thread up by the screen each time.
            keep = (old_mid.end..old.len())
                .find_map(|ix| self.list.bounds_for_item(ix).map(|b| (ix, b)))
                .filter(|(_, b)| b.top() < viewport.bottom())
                .map(|(ix, b)| {
                    let at = ix - old_mid.end + new_mid.end;
                    let moved = px(pad(&old, ix) - pad(new, at));
                    (at, b.top() - viewport.top() + moved)
                });
        }
        // A quiz card that waits for an answer, new (the agent asked, or gave a hint): the list follows its end again, so
        // the card is drawn. The React thread has the card in the page wherever it's scrolled; a row this list doesn't
        // draw isn't in the page's mirror with its fields and buttons (only its group and pill), so the card, asked
        // after the user scrolled up to answer the one before, couldn't be found below.
        let open_quiz = |entries: &[Entry]| -> HashSet<String> {
            entries
                .iter()
                .filter_map(|e| match e {
                    Entry::Row(key, row) => match &**row {
                        Row::Quiz { request, .. }
                            if request
                                .get("resolution")
                                .is_none_or(serde_json::Value::is_null) =>
                        {
                            Some(key.clone())
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        };
        let asked = !open_quiz(new).is_subset(&open_quiz(&old));
        if old_mid != new_mid || !old_mid.is_empty() {
            self.list.splice(old_mid, new_mid.len());
        }
        if asked && !self.list.is_following_tail() && keep.is_none() {
            self.list.set_follow_mode(FollowMode::Tail);
        }
        if let Some((ix, y)) = keep {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: ix,
                offset_in_item: px(0.),
            });
            self.keep_at = Some(y);
        }
        for i in changed {
            self.list.remeasure_items(i..i + 1);
        }
        cx.notify();
    }

    /// Scrolled near the top of what's loaded (or it doesn't fill the screen): the page before it.
    /// Whether its rows have been laid out (and it's scrolled to the end).
    fn laid_out(&self) -> bool {
        self.list.viewport_bounds().size.height > px(0.)
            && !self.entries.is_empty()
            && self
                .entries
                .iter()
                .all(|e| self.drifts.contains_key(e.key()))
    }

    fn near_top(&mut self, cx: &mut Context<Self>) {
        if !self.laid_out()
            || self.keep_at.is_some()
            || self.viewing.is_some()
            || !self.more()
            || self.thread.loading
            || self.older_failed
        {
            return;
        }
        let top = -f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        if top < 800. {
            self.load_older(cx);
        }
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = &self.handle else { return };
        let thread = handle.thread.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let failed = thread.older().await.is_err();
            let _ = this.update(cx, |v, cx| {
                v.older_failed = failed;
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, what: String, cx: &mut Context<Self>) {
        if !self.open.remove(&what) {
            self.open.insert(what);
        }
        if self.fold_turns || self.learning() {
            let entries = self.entries_now();
            self.set_entries(entries, cx);
        }
        cx.notify();
    }

    /// A learning subject's thread (G4.3).
    fn learning(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|t| crate::model::is_learning_thread(t))
    }

    /// Opens `what` (for a page that shows a row opened: `tool:<call id>`, `group:<key>`, `sub:<id>`, `think:<key>`…).
    pub fn set_open(&mut self, what: impl Into<String>, cx: &mut Context<Self>) {
        self.open.insert(what.into());
        cx.notify();
    }

    /// Shows subagent `id`'s own thread in place of the main one, or the main one again.
    pub fn show_subagent(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.viewing = id;
        self.sub_scroll = gpui::ScrollHandle::new();
        // Escape goes back from it (`back_from_subagent`).
        VIEWING.with(|v| *v.borrow_mut() = self.viewing.is_some().then(|| self.entity.clone()));
        self.older_failed = false;
        self.load_back_to_viewed(cx);
        cx.notify();
    }

    /// The subagent whose own thread is shown, if one is.
    pub fn viewing(&self) -> Option<&str> {
        self.viewing.as_deref()
    }

    /// The thread's subagents, newest first with the running ones on top (AgentsPill.tsx's `useSubagentList`).
    pub fn subagent_list(&self) -> Vec<Rc<model::Subagent>> {
        let mut list: Vec<Rc<model::Subagent>> = self
            .model
            .subagent_order
            .iter()
            .rev()
            .filter_map(|id| self.model.subagents.get(id).cloned())
            .collect();
        list.sort_by_key(|s| s.status != model::SubagentStatus::Running);
        list
    }

    /// Back from a subagent's own thread to the one that started it (or the main one): Escape's, before the task
    /// panel's. False when no subagent's thread is shown.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.viewing.clone() else {
            return false;
        };
        let parent = self.model.subagents.get(&id).and_then(|s| s.parent.clone());
        self.show_subagent(parent, cx);
        true
    }

    /// The main thread again, at subagent `id`'s row, opened (and the rows round it that hid it: the subagents that
    /// started it, the group's earlier calls): the subagent bar's "Show in thread".
    pub fn reveal_subagent(&mut self, id: &str, cx: &mut Context<Self>) {
        let line = model::lineage(&self.model.subagents, id);
        for sub in &line {
            self.open.insert(format!("sub:{sub}"));
        }
        // The outermost: the row in the main conversation.
        let top = line.last().cloned().unwrap_or_else(|| id.to_owned());
        let at = self.entries.iter().position(|e| match e {
            Entry::Row(_, row) => match &**row {
                Row::Tools { calls, .. } => calls.iter().any(|c| c.id == top),
                _ => false,
            },
            _ => false,
        });
        if let Some(Entry::Row(key, _)) = at.and_then(|ix| self.entries.get(ix)) {
            self.open.insert(format!("group:{key}"));
        }
        self.show_subagent(None, cx);
        // Its rows change height: the list measures them again, then it's scrolled to the row. A list following its
        // end would go back there as it's laid out: it stops, until it's scrolled to the end again.
        self.list.pause_following_tail();
        self.list.remeasure();
        if let Some(ix) = at {
            self.list.scroll_to_reveal_item(ix);
        }
        self.reveal = Some((id.to_owned(), Rc::new(std::cell::Cell::new(None))));
        cx.notify();
    }

    /// Whether subagent `id` started before what's loaded: its call is one of the window's context items, from
    /// before its start (Thread.tsx's `paging.before`), so its own items can be too.
    fn started_before(&self, id: &str) -> bool {
        self.thread.snap.as_ref().is_some_and(|s| {
            let context = s.context.as_ref().map_or(0, Vec::len);
            s.items
                .iter()
                .take(context)
                .any(|i| i.get("id").and_then(|v| v.as_str()) == Some(id))
        })
    }

    /// A subagent shown that started before what's loaded: the pages before, until its start is in.
    fn load_back_to_viewed(&mut self, cx: &mut Context<Self>) {
        let Some(id) = &self.viewing else { return };
        if self.started_before(id) && self.more() && !self.thread.loading && !self.older_failed {
            self.load_older(cx);
        }
    }

    /// The Markdown view of row `key`, made once and given the text it has now; its height counts in the row's drift.
    fn markdown(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> Entity<Markdown> {
        let md = self.markdown_view(key, text, cx);
        self.drift_docs.push(md.clone());
        md
    }

    /// [`Self::markdown`] with its code blocks highlighted (MarkdownView's `code`: a quiz card's prompt).
    fn markdown_code(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> Entity<Markdown> {
        if !self.markdowns.borrow().contains_key(key) {
            let options = Options {
                highlight_code: true,
                resolve_task: Some(self.resolver()),
                ..Options::default()
            };
            let md = cx.new(|cx| {
                let mut md = Markdown::new(SharedString::from(text.to_owned()), options, cx);
                md.on_link(|target, _window, cx| open_link(target, cx));
                md
            });
            self.markdowns.borrow_mut().insert(key.to_owned(), md);
        }
        self.markdown(key, text, cx)
    }

    fn markdown_view(&self, key: &str, text: &str, cx: &mut Context<Self>) -> Entity<Markdown> {
        if let Some(md) = self.markdowns.borrow().get(key) {
            if md.read(cx).source() != text {
                let text = SharedString::from(text.to_owned());
                md.update(cx, |md, cx| md.set_source(text, cx));
            }
            return md.clone();
        }
        let options = Options {
            resolve_task: Some(self.resolver()),
            ..Options::default()
        };
        let source = SharedString::from(text.to_owned());
        let md = cx.new(|cx| {
            let mut md = Markdown::new(source, options, cx);
            md.on_link(|target, _window, cx| open_link(target, cx));
            md
        });
        self.markdowns
            .borrow_mut()
            .insert(key.to_owned(), md.clone());
        md
    }

    /// Finds the task a key in the text names, on the board as it is when it's drawn (taskRefs.ts's `resolveTaskRef`,
    /// simplified: the key on this task's profile first, or in the profile named before it).
    fn resolver(&self) -> huntaway_markdown::ResolveTask {
        let board = self.client.board().clone();
        let near = self.task.as_ref().map(|t| t.profile_id.clone());
        Rc::new(move |key: &str, profile: &str| {
            let b = board.get();
            let profile_id = (!profile.is_empty()).then(|| {
                b.profiles
                    .iter()
                    .find(|p| p.item.name.eq_ignore_ascii_case(profile) || p.item.id == profile)
                    .map(|p| p.item.id.clone())
            });
            let want = match &profile_id {
                Some(Some(id)) => Some(id.clone()),
                Some(None) => None,
                None => near.clone(),
            };
            let mut found = b
                .tasks
                .values()
                .filter(|t| t.item.key.eq_ignore_ascii_case(key));
            let task = match &want {
                Some(p) => {
                    let all: Vec<_> = found.collect();
                    all.iter()
                        .find(|t| &t.item.profile_id == p)
                        .or(all.first())
                        .map(|t| t.item.clone())
                }
                None => found.next().map(|t| t.item.clone()),
            }?;
            Some(TaskLink {
                id: task.id.clone(),
                title: task.title.clone(),
                qualified: matches!(&profile_id, Some(Some(id)) if *id == task.profile_id),
            })
        })
    }

    fn render_entry(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(entry) = self.entries.get(ix).cloned() else {
            return div().into_any_element();
        };
        let first_in_column = entry.in_column() && !self.entries[..ix].iter().any(Entry::in_column);
        let last = ix + 1 == self.entries.len();
        self.drift = Drift::starting_at(self.offsets.get(entry.key()).copied().unwrap_or(0.));
        self.drift_docs.clear();
        let fix = self.fixes.get(entry.key()).copied().unwrap_or(0.);
        let body = match &entry {
            Entry::Notice(why) => self.render_notice(why, cx),
            Entry::Older => self.render_older(cx),
            Entry::Row(key, row) => self.render_row(key, row, self.running(), window, cx),
            Entry::Folded(turn) => self.render_folded(turn, cx),
            Entry::Streaming => self.render_streaming(),
            Entry::Working => self.render_working(),
        };
        let drift = (
            std::mem::take(&mut self.drift),
            std::mem::take(&mut self.drift_docs),
        );
        self.drifts.insert(entry.key().to_owned(), drift);
        // Each row a node of its own key, so its mirror stays the same element as rows before it come and go.
        let node =
            huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).key(entry.key().to_owned());
        if !entry.in_column() {
            // Above the column: the notice and the loader are as wide as the thread.
            return body
                .a11y(Node::new(Role::Generic).key(entry.key().to_owned()))
                .into_any_element();
        }
        let tail = self.fixes.get(TAIL).copied().unwrap_or(0.);
        // The mirror: each row a child of the column (`div.mx-auto`), which the loader above isn't in.
        let body = body
            .a11y(
                Node::new(Role::Generic)
                    .key(format!("row:{}", entry.key()))
                    .in_group(column_node()),
            )
            .into_any_element();
        let (beside, over) = pads(self.narrow);
        column(
            body,
            beside,
            if first_in_column { over } else { 16. } + fix,
            if last { over + tail } else { 0. },
        )
        .a11y(node)
        .into_any_element()
    }

    /// Moves each row by whole pixels so that it starts where Chromium's does. GPUI gives each row a whole number of
    /// pixels, and each text and document in it the next or nearest whole pixel; Chromium keeps the fractions and
    /// places each row where the last ended, snapping only what it paints. So each row's drift (what its boxes leave
    /// out) is added up from the top, and each row is moved to start `round(D)` from where GPUI puts it, `D` the drift
    /// of the rows above it. Run after a frame: the rows' drifts are
    /// known once laid out (all of them, as the list measures every row), and a change lays them all out again.
    fn settle(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.settling = false;
        // Before the rows are measured again below (which forgets their heights until the next frame).
        self.restore_place(cx);
        let scale = window.scale_factor();
        let (mut sum, mut placed) = (0., 0.);
        let mut fixes = HashMap::new();
        let mut offsets = HashMap::new();
        for e in &self.entries {
            let key = e.key();
            let Some((drift, docs)) = self.drifts.get(key) else {
                continue;
            };
            let mut d = drift.total();
            for doc in docs {
                if let Some(h) = doc.read(cx).laid_height() {
                    // GPUI gives a document's box the next whole device pixel.
                    d += h - (h * scale).ceil() / scale;
                }
            }
            // Where it starts: the drift of the rows above it, to the nearest pixel.
            let fix = f32::round(sum) - placed;
            if fix != 0. {
                fixes.insert(key.to_owned(), fix);
            }
            placed += fix;
            if sum != placed {
                offsets.insert(key.to_owned(), sum - placed);
            }
            sum += d;
        }
        // And the end of the last, which the list is scrolled to.
        let tail = f32::round(sum) - placed;
        if tail != 0. {
            fixes.insert(TAIL.to_owned(), tail);
        }
        if fixes != self.fixes || offsets != self.offsets {
            self.fixes = fixes;
            self.offsets = offsets;
            self.list.remeasure();
            cx.notify();
        }
        if !self.shown && self.laid_out() {
            self.shown = true;
            cx.notify();
        }
        // "Show in thread": once the row is drawn, it's put near the top of the screen.
        if let Some((_, at)) = &self.reveal
            && let Some(b) = at.get()
        {
            let viewport = self.list.viewport_bounds();
            let by = b.top() - viewport.top() - px(16.);
            self.reveal = None;
            if by.abs() > px(1.) {
                self.list.scroll_by(by);
                cx.notify();
            }
        }
        self.load_back_to_viewed(cx);
        // After each change: a page that doesn't fill the screen loads the one before it.
        self.near_top(cx);
    }

    /// What an older page moved is put back where it was, once the rows it added are measured (see
    /// [`Self::set_entries`]): the row the list was scrolled to, below the loader; an opened group of tool calls that
    /// grew above what's on screen in it.
    fn restore_place(&mut self, cx: &mut Context<Self>) {
        if self.keep_at.is_some() {
            if self.laid_out()
                && let Some(y) = self.keep_at.take()
                && y != px(0.)
            {
                self.list.scroll_by(-y);
            }
            cx.notify();
        }
        if let Some((key, before, offset)) = self.grown.clone() {
            let ix = self.entries.iter().position(|e| e.key() == key);
            match ix
                .filter(|_| self.laid_out())
                .map(|ix| (ix, self.list.bounds_for_item(ix)))
            {
                Some((ix, Some(b))) => {
                    self.grown = None;
                    self.list.scroll_to(gpui::ListOffset {
                        item_ix: ix,
                        offset_in_item: offset + (b.size.height - before),
                    });
                }
                // Gone: nothing to keep.
                None if ix.is_none() => self.grown = None,
                _ => {}
            }
            cx.notify();
        }
    }

    fn render_subagent_thread(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(sub) = self.model.subagents.get(id).cloned() else {
            return div().into_any_element();
        };
        // Thread.tsx: the loader shows over a subagent's thread while it loads back to its start.
        let older = (self.more() && (self.thread.loading || self.started_before(id))).then(|| {
            self.render_older(cx)
                .a11y(Node::new(Role::Generic).key("older"))
                .into_any_element()
        });
        // Its column is one row starting on a whole pixel (under the 40px bar), counted afresh each frame: not what the
        // main thread's last entry left (whose cells would pile up frame by frame).
        self.drift = Drift::default();
        let (beside, over) = pads(self.narrow);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_subagent_bar(&sub, cx))
            .child(
                div()
                    .id("subagent-thread")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sub_scroll)
                    .children(older)
                    .child(column(
                        self.render_subagent_own(&sub, window, cx),
                        beside,
                        over,
                        over,
                    ))
                    .a11y(
                        huntaway_a11y::handle_scroller(&self.sub_scroll)
                            .key("scroller")
                            .attr("data-autoscroll", "")
                            .attr("class", "min-h-0 flex-1 overflow-y-auto"),
                    ),
            )
            .into_any_element()
    }
}

/// Where an element was drawn, once it is.
type DrawnAt = Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>;

/// Whether threads made from now on draw their scrollbar ([`ThreadView::scrollbar`]): not for the screenshots compared
/// with headless Chromium's.
pub fn set_scrollbars(shown: bool) {
    SCROLLBARS.set(shown);
}

thread_local! {
    static SCROLLBARS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// The thread whose subagent's own thread is shown, which Escape goes back from first.
    static VIEWING: RefCell<Option<WeakEntity<ThreadView>>> = const { RefCell::new(None) };
}

/// Escape, before the task panel closes: back from a subagent's own thread, if one is shown. True if it went back.
pub fn back_from_subagent(cx: &mut App) -> bool {
    let Some(view) = VIEWING
        .with(|v| v.borrow().clone())
        .and_then(|v| v.upgrade())
    else {
        return false;
    };
    view.update(cx, |v, cx| v.back(cx))
}

/// The main thread again where a subagent's own thread is shown (its task closed, or another opened in its place).
pub fn leave_subagent(cx: &mut App) {
    if let Some(view) = VIEWING
        .with(|v| v.borrow().clone())
        .and_then(|v| v.upgrade())
    {
        // Later: the panel is being drawn.
        cx.defer(move |cx| view.update(cx, |v, cx| v.show_subagent(None, cx)));
    }
}

/// What a row the list doesn't draw says, as the runs of text the drawn row's nodes have (so a check reads the same
/// text either way), for its node in the mirror ([`ThreadView::undrawn_rows`]).
fn entry_text(entry: &Entry, cwd: Option<&str>) -> Vec<String> {
    match entry {
        Entry::Row(_, row) => match &**row {
            // Its text, and the names of the files attached to it (a picture's thumbnail has none).
            Row::User { text, .. } => {
                let (body, files) = crate::composer::model::split_attachments(text);
                let names = files.into_iter().map(|f| f.name);
                std::iter::once(body)
                    .chain(names.filter(|n| !crate::composer::model::is_image(n)))
                    .collect()
            }
            Row::Text { text, .. } | Row::Event { text, .. } => {
                vec![text.clone()]
            }
            Row::Tools { calls, .. } => calls
                .iter()
                .flat_map(|c| {
                    let m = tools::tool_meta(&c.name, &c.input, cwd);
                    let summary = m.summary.split_whitespace().collect::<Vec<_>>().join(" ");
                    [m.label, summary]
                })
                .collect(),
            _ => vec![],
        },
        _ => vec![],
    }
}

/// The mirror's thread column round the rows (Thread.tsx's list), as the checks find it.
fn column_node() -> Node {
    Node::new(Role::Generic)
        .key("column")
        .attr("class", "mx-auto w-full max-w-3xl space-y-4 px-5 py-6")
        // Its rows in the order they're shown (those drawn are recorded before the ones the list doesn't draw).
        .attr("data-a11y-order", "y")
}

/// A row in the thread's column: centred, at most 768px wide with `beside` each side, `top` above it ([`pads`]' for the
/// first, then 16px, `space-y-4`) and `bottom` under it.
fn column(body: AnyElement, beside: f32, top: f32, bottom: f32) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .child(
            div()
                .w_full()
                .max_w(px(COLUMN))
                .px(px(beside))
                .pt(px(top))
                .pb(px(bottom))
                .child(body),
        )
        .into_any_element()
}

/// Opens a link of a message: another page in a new tab, a board document in the board; a task isn't opened from here
/// yet.
fn open_link(target: &LinkTarget, cx: &mut App) {
    crate::app::open_markdown_link(target, cx)
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.narrow = huntaway_widgets::narrow(window);
        let root = huntaway_widgets::text::page(div())
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(theme::bg());
        if (self.thread.snap.is_some() || self.thread.failed.is_some())
            && let Some(drawn) = self.on_drawn.take()
        {
            // Once its rows are laid out and painted.
            window.on_next_frame(move |_, _| drawn());
        }
        // Thread.tsx's `data-thread`: `items` once it's loaded, `notice` when it can't be.
        let mut node = Node::new(Role::Generic).key("thread");
        if self.thread.failed.is_some() {
            node = node.attr("data-thread", "notice");
        } else if self.thread.snap.is_some() && (self.shown || self.viewing.is_some()) {
            node = node.attr("data-thread", "items");
        }
        if let Some(id) = self.viewing.clone() {
            // The thread's keyboard stays here (a press on a row's "Open subagent thread" gave it to the thread): drawn
            // without it, the focus would be on nothing on the page, and Escape wouldn't go back.
            return root
                .track_focus(&self.keys)
                .child(self.render_subagent_thread(&id, window, cx))
                .a11y(node)
                .into_any_element();
        }
        if !self.settling {
            self.settling = true;
            let this = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                let _ = this.update(cx, |v, cx| v.settle(window, cx));
            });
        }
        let state = self.list.clone();
        let offset = -f32::from(state.scroll_px_offset_for_scrollbar().y);
        let max = f32::from(state.max_offset_for_scrollbar().y);
        let viewport = f32::from(state.viewport_bounds().size.height);
        let thumb = huntaway_widgets::scroll::thumb(viewport, viewport + max, -offset)
            .filter(|_| self.scrollbar);
        // The quiz cards as the mirror has those the list doesn't draw: the group each is, and its pill's words.
        let quiz_rows: Vec<(String, i64, serde_json::Value)> = self
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Row(_, row) => match &**row {
                    Row::Quiz { key, id, request } => Some((key.clone(), *id, request.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let quizzes: HashMap<String, cards::QuizSummary> = quiz_rows
            .into_iter()
            .map(|(key, id, request)| (key, self.quiz_summary(id, &request, cx)))
            .collect();
        let scope = self.cards.frames.clone();
        let full = self.render_full_page(window, cx);
        root.track_focus(&self.keys)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|v, _, window, cx| {
                    // A click on the thread (not one a field in it took) takes the keyboard from elsewhere.
                    if !v.keys.contains_focused(window, cx) {
                        window.focus(&v.keys, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, window, cx| {
                // Keys 1-9 pick in the latest card that takes them, unless they're typed in a field.
                let k = &e.keystroke;
                if k.modifiers.control
                    || k.modifiers.alt
                    || k.modifiers.platform
                    || e.is_held
                    || !v.keys.is_focused(window)
                {
                    return;
                }
                if let Some(n) = k.key.parse::<usize>().ok().filter(|n| (1..=9).contains(n))
                    && v.digit(n, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .children(full)
            .child(
                scope.wrap(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .h_full()
                                .child(
                                    // Its rows are read once they're measured and it's scrolled to its end.
                                    huntaway_a11y::mute(
                                        list(
                                            state.clone(),
                                            cx.processor(|this, ix, window, cx| {
                                                this.render_entry(ix, window, cx)
                                            }),
                                        )
                                        .size_full(),
                                        !self.shown,
                                    ),
                                )
                                .when(self.shown, |d| d.child(self.undrawn_rows(&state, quizzes)))
                                .a11y(
                                    huntaway_a11y::list_scroller(&state, {
                                        let this = cx.entity().downgrade();
                                        move |_, cx| {
                                            let _ = this.update(cx, |v, cx| v.near_top(cx));
                                        }
                                    })
                                    .key("scroller")
                                    // The rows drawn, and the columns of those it doesn't draw above and below
                                    // them, in the order they're shown (see `undrawn_rows`).
                                    .attr("data-a11y-order", "y")
                                    .attr("data-autoscroll", "")
                                    .attr("class", "min-h-0 flex-1 overflow-y-auto"),
                                ),
                        )
                        .when_some(thumb, |d, (top, height)| {
                            d.child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .w(px(huntaway_widgets::scroll::SCROLLBAR_WIDTH))
                                    .h_full()
                                    .child(
                                        div()
                                            .absolute()
                                            .top(px(top + 2.))
                                            .left(px(2.))
                                            .w(px(huntaway_widgets::scroll::SCROLLBAR_WIDTH - 4.))
                                            .h(px((height - 4.).max(8.)))
                                            .rounded_full()
                                            .bg(theme::scrollbar()),
                                    ),
                            )
                        }),
                ),
            )
            .a11y(node)
            .into_any_element()
    }
}

use gpui::prelude::FluentBuilder as _;
use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
use huntaway_a11y::{A11yExt as _, Node, Role};
