//! A board: a profile's, a project's or a group's tasks by status, as columns or a list (board/TaskBoard.tsx, Board.tsx
//! and taskBoard/). The board's own state is here: its filters, search, sort, view, the column the narrow layout shows,
//! what is dragged and where it would go, the lasso, its menus and dialogs. What is drawn is in the modules:
//!
//! - [`toolbar`]: the header's controls (the bins, the search, Filter, Sort, the view switch) and the filter bar.
//! - [`column`]: the kanban board's columns and strips, and the narrow layout's one column at a time.
//! - [`list`]: the list view.
//! - [`card`]: a task's card and list row, and [`badges`] what they say of it.
//! - [`moves`]: a task moved by a drop or its menu, and what that asks first ([`move_ask`]).
//! - [`lasso`]: the lasso and the bar of picked tasks.
//!
//! Hooks for the work that comes after G2.2, each marked `HOOK(G2.x)`: stacks gathered into one card and their switch
//! (G2.3), the pens' tabs and rows (G2.3), the graph view (G2.3), New task's dialog (G2.4).

pub mod badges;
pub mod card;
mod clock;
pub mod column;
pub mod dialogs;
pub mod lasso;
pub mod list;
pub mod merge_badges;
pub mod move_ask;
mod moves;
pub mod reads;
pub mod toolbar;

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, MouseButton,
    ParentElement, Pixels, Point, Render, SharedString, Styled, Subscription, Window, div,
    prelude::*, px,
};
use huntaway_client::storage::{ARCHIVED_SECTION, BACKLOG, BOARD_COLUMN, BOARD_SORT, BOARD_VIEW};
use huntaway_editor::{InputEvent, InputStyle, Keys, TextInput};
use huntaway_protocol::domain::{Resolution, Status};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::menu::{ContextMenu, MenuClosed, MenuItem};
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::popover::Measured;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::window_controls;
use serde_json::json;

use crate::app::AppState;
use crate::model::{
    self, BoardKind, BoardQuery, BoardTasks, HTask, SortKey, View, WIDE_BOARD, WIDE_VIEWS,
};
use crate::parts::{Places, Weight, icon, profile_avatar, text};
use crate::stacks::entries::{BoardStacks, Shown};
use card::CardEnv;

/// Where a dragged task would go: its column, and the card it would go before (none: the end).
#[derive(Clone, Debug, PartialEq)]
pub struct DropTarget {
    pub status: Status,
    pub before: Option<String>,
}

/// A bin's popover: shown while the pointer is on its label or popover, kept open by a click.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BinShown {
    #[default]
    Closed,
    Hover,
    Pinned,
    /// A task dragged over its label opened it: it closes as the drag ends (`Bin`'s `over`).
    Dragged,
}

/// The lasso being drawn: its points (window positions), what was picked before, and whether it adds to that.
pub struct Lasso {
    pub points: Vec<Point<Pixels>>,
    pub base: Vec<String>,
    pub add: bool,
    /// The card it started on, for a click that picks it.
    pub target: Option<String>,
}

pub struct TaskBoard {
    pub app: Entity<AppState>,
    pub kind: BoardKind,
    pub query: BoardQuery,
    pub search: Entity<TextInput>,
    /// The search's list is open, and the hit picked in it (with the text it was picked in).
    pub search_open: bool,
    pub search_pick: (String, usize),
    pub search_box: Measured,
    /// The list view's sections that are closed.
    pub collapsed: HashSet<Status>,
    pub filter_open: bool,
    pub filter_button: Measured,
    pub sort_button: Measured,
    pub menu: Option<Entity<ContextMenu>>,
    pub reminders_bin: BinShown,
    pub reminders_button: Measured,
    pub merge_bin: BinShown,
    pub merge_button: Measured,
    pub reminders_popover: Measured,
    pub merge_popover: Measured,
    /// Where a press outside a pinned bin's popover was: let go there, it's a click, which closes it (a drag isn't).
    pub bin_press: Option<Point<Pixels>>,
    pub tabs_scroll: gpui::ScrollHandle,
    /// The list view's scroller, and whether it is to go to the archived tasks once drawn (`toggleArchived`'s scroll).
    pub list_scroll: gpui::ScrollHandle,
    /// The search's hits and the Filter menu, which scroll (the mirror's scrollers).
    pub hits_scroll: gpui::ScrollHandle,
    pub filter_scroll: gpui::ScrollHandle,
    /// The kanban board's sideways scroller, and each column's list of cards: the mirror's scrollers follow them.
    pub kanban_scroll: gpui::ScrollHandle,
    /// The narrow layout's column whose tab the tabs were last scrolled to (`scrollIntoView` as the column changes).
    pub tabs_at: std::cell::Cell<Option<Status>>,
    pub column_scrolls: std::cell::RefCell<HashMap<Status, gpui::ScrollHandle>>,
    pub to_archived: std::cell::Cell<bool>,
    /// The narrow layout's swipe between columns under way: how far the finger has gone across, and down.
    pub swipe: Option<(f32, f32)>,
    pub drop_target: Option<DropTarget>,
    /// The task being dragged.
    pub dragging: Option<String>,
    /// The gathered stack being dragged, by its key, once it has been over a column.
    pub drag_stack: Option<String>,
    pub drop_err: Option<String>,
    pub lasso: Option<Lasso>,
    pub confirm: Option<Entity<ConfirmModal>>,
    /// The move being asked about (moves.rs).
    asking: Option<(moves::Move, move_ask::Asking)>,
    /// A card menu's dialog: a reminder's time, a title, another project (dialogs.rs).
    pub dialog: Option<gpui::AnyView>,
    /// Where each card was drawn (`card:<id>`) and each column (`column:<status>`).
    pub places: Places,
    pub(crate) focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
    _clock: gpui::Task<()>,
}

impl Focusable for TaskBoard {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The board's search and filters are kept in the tab's session (`ia.board.query.<board>`).
fn query_key(board: &str) -> String {
    format!("ia.board.query.{board}")
}

impl TaskBoard {
    pub fn new(
        app: Entity<AppState>,
        kind: BoardKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            let mut keys = Keys::field();
            keys.escape = huntaway_editor::EnterKey::Emit;
            TextInput::new(window, cx)
                .with_placeholder("Search tasks")
                .with_label("Search tasks")
                .with_style(InputStyle::search())
                .with_keys(keys)
        });
        let subs = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.subscribe_in(&search, window, Self::on_search),
        ];
        let query = app
            .read(cx)
            .session
            .raw(&query_key(&kind.key()))
            .map(|j| BoardQuery::parse(&j))
            .unwrap_or_default();
        Self {
            app,
            kind,
            query,
            search,
            search_open: false,
            search_pick: (String::new(), 0),
            search_box: Measured::default(),
            collapsed: HashSet::new(),
            filter_open: false,
            filter_button: Measured::default(),
            sort_button: Measured::default(),
            menu: None,
            reminders_bin: BinShown::Closed,
            reminders_button: Measured::default(),
            merge_bin: BinShown::Closed,
            merge_button: Measured::default(),
            reminders_popover: Measured::default(),
            merge_popover: Measured::default(),
            bin_press: None,
            tabs_scroll: gpui::ScrollHandle::new(),
            list_scroll: gpui::ScrollHandle::new(),
            hits_scroll: gpui::ScrollHandle::new(),
            filter_scroll: gpui::ScrollHandle::new(),
            kanban_scroll: gpui::ScrollHandle::new(),
            tabs_at: std::cell::Cell::new(None),
            column_scrolls: Default::default(),
            to_archived: std::cell::Cell::new(false),
            swipe: None,
            drop_target: None,
            dragging: None,
            drag_stack: None,
            drop_err: None,
            lasso: None,
            confirm: None,
            asking: None,
            dialog: None,
            places: Places::default(),
            focus: cx.focus_handle(),
            _subscriptions: subs,
            _clock: clock::start(cx),
        }
    }

    // ---- what it keeps in the browser ------------------------------------------------------------------------------

    /// Column `s`'s list of cards' scroller.
    pub fn column_scroll(&self, s: Status) -> gpui::ScrollHandle {
        self.column_scrolls
            .borrow_mut()
            .entry(s)
            .or_default()
            .clone()
    }

    pub fn view(&self, cx: &App) -> View {
        View::parse(BOARD_VIEW.get(&self.app.read(cx).store).as_deref())
    }

    pub fn set_view(&mut self, v: View, cx: &mut Context<Self>) {
        BOARD_VIEW.set(&self.app.read(cx).store, Some(v.id()));
        self.sync_graph(v, cx);
        self.app.update(cx, |a, cx| a.set_picked([], cx));
        cx.notify();
    }

    /// The graph view is G2.3's (extras.rs): it's told when the board's view is it (G2.3/G2.4 hook).
    fn sync_graph(&self, v: View, cx: &mut App) {
        if let Some(e) = self.app.read(cx).extras.clone() {
            let want = if v == View::Graph {
                crate::extras::View::Graph
            } else {
                crate::extras::View::Board
            };
            if e.read(cx).view != want {
                e.update(cx, |e, cx| e.set_view(want, cx));
            }
        }
    }

    pub fn sort(&self, cx: &App) -> SortKey {
        SortKey::parse(BOARD_SORT.get(&self.app.read(cx).store).as_deref())
    }

    pub fn set_sort(&mut self, s: SortKey, cx: &mut Context<Self>) {
        let store = self.app.read(cx).store.clone();
        BOARD_SORT.set(&store, (s != SortKey::Manual).then_some(s.id()));
        cx.notify();
    }

    pub fn backlog_open(&self, cx: &App) -> bool {
        BACKLOG.get(&self.app.read(cx).store).as_deref() == Some("open")
    }

    pub fn toggle_backlog(&mut self, cx: &mut Context<Self>) {
        let open = self.backlog_open(cx);
        BACKLOG.set(
            &self.app.read(cx).store,
            Some(if open { "closed" } else { "open" }),
        );
        cx.notify();
    }

    pub fn archived_open(&self, cx: &App) -> bool {
        ARCHIVED_SECTION.get(&self.app.read(cx).store).as_deref() == Some("open")
    }

    pub fn set_archived_open(&mut self, open: bool, cx: &mut Context<Self>) {
        ARCHIVED_SECTION.set(
            &self.app.read(cx).store,
            Some(if open { "open" } else { "closed" }),
        );
        cx.notify();
    }

    /// From the Done column's archived button: the list view with Archived open.
    pub fn show_archived(&mut self, cx: &mut Context<Self>) {
        self.set_archived_open(true, cx);
        self.to_archived.set(true);
        self.set_view(View::List, cx);
    }

    pub fn set_query(&mut self, q: BoardQuery, cx: &mut Context<Self>) {
        let session = self.app.read(cx).session.clone();
        let key = query_key(&self.kind.key());
        if q.is_filtering() {
            session.set_raw(&key, serde_json::to_string(&q).ok().as_deref());
        } else {
            session.set_raw(&key, None);
        }
        self.query = q;
        self.app.update(cx, |a, cx| a.set_picked([], cx));
        cx.notify();
    }

    /// The column the narrow layout shows: the one picked last (`ia.board.column.<board>`), else what needs attention,
    /// else the first with tasks.
    pub fn narrow_column(&self, tasks: &BoardTasks, cx: &App) -> Status {
        let picked = BOARD_COLUMN
            .of(&self.kind.key())
            .get(&self.app.read(cx).store)
            .and_then(|s| Status::parse(&s))
            .filter(|s| tasks.shown_statuses.contains(s));
        picked.unwrap_or_else(|| {
            let work: Vec<Status> = tasks
                .shown_statuses
                .iter()
                .copied()
                .filter(|s| *s != Status::Backlog)
                .collect();
            let has = |s: &Status| tasks.count(*s) > 0;
            work.iter()
                .find(|s| **s == Status::NeedsAttention && has(s))
                .or_else(|| work.iter().find(|s| has(s)))
                .or(work.first())
                .copied()
                .unwrap_or(Status::Todo)
        })
    }

    /// A touch pan over the narrow layout's column (`NarrowColumns`' scroll snapping): across, it follows the finger,
    /// and let go a quarter of the way or more (or 60px), the column beside it is picked, as a swipe scrolls the React
    /// board's columns to the next one. Down, it's the column's own scroll.
    pub fn swipe_columns(
        &mut self,
        e: &gpui::ScrollEvent,
        statuses: &[Status],
        shown: Status,
        width: f32,
        cx: &mut Context<Self>,
    ) {
        // A pan over the column's tabs scrolls them (its position is where it started, every step).
        if e.source != gpui::ScrollSource::Touch || self.tabs_scroll.bounds().contains(&e.position)
        {
            return;
        }
        let d = e.delta.pixel_delta(px(16.));
        match e.touch_phase {
            gpui::TouchPhase::Started => self.swipe = Some((f32::from(d.x), f32::from(d.y))),
            gpui::TouchPhase::Moved => {
                // Momentum after the finger lifts isn't a swipe.
                let Some((x, y)) = self.swipe.as_mut() else {
                    return;
                };
                *x += f32::from(d.x);
                *y += f32::from(d.y);
            }
            gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => {
                let Some((x, y)) = self.swipe.take() else {
                    return;
                };
                let (x, y) = (x + f32::from(d.x), y + f32::from(d.y));
                let at = statuses.iter().position(|s| *s == shown).unwrap_or(0);
                if e.touch_phase == gpui::TouchPhase::Ended
                    && x.abs() > y.abs()
                    && x.abs() >= (width / 4.).min(60.)
                {
                    let to = if x < 0. { at + 1 } else { at.wrapping_sub(1) };
                    if let Some(&s) = statuses.get(to) {
                        self.pick_column(s, cx);
                    }
                }
                cx.notify();
                return;
            }
        }
        if self.swipe.is_some_and(|(x, y)| x.abs() > y.abs()) {
            cx.notify();
        }
    }

    pub fn pick_column(&mut self, s: Status, cx: &mut Context<Self>) {
        BOARD_COLUMN
            .of(&self.kind.key())
            .set(&self.app.read(cx).store, Some(s.as_str()));
        cx.notify();
    }

    // ---- the search ------------------------------------------------------------------------------------------------

    fn on_search(
        &mut self,
        _: &Entity<TextInput>,
        e: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            InputEvent::Changed | InputEvent::Focused => {
                self.search_open = true;
                cx.notify();
            }
            InputEvent::Blurred => {
                self.search_open = false;
                cx.notify();
            }
            InputEvent::Escape => {
                let text = self.search.read(cx).text();
                if self.search_open && !model::search_words(&text).is_empty() {
                    self.search_open = false;
                } else if !text.is_empty() {
                    self.search.update(cx, |i, cx| i.set_text("", cx));
                } else {
                    self.focus.focus(window, cx);
                }
                cx.notify();
            }
            InputEvent::Submit(_) => {
                if let Some(hit) = self.picked_hit(cx) {
                    self.open_hit(&hit, window, cx);
                }
            }
            InputEvent::SelectionChanged => {}
        }
    }

    /// The hits the search lists (at most 20), and how many it found.
    pub fn hits(&self, tasks: &BoardTasks, cx: &App) -> (Vec<model::SearchHit>, usize) {
        let text = self.search.read(cx).text();
        let now = self.app.read(cx).now();
        let all = model::search_tasks(
            &tasks.tasks,
            &text,
            |t| tasks.key_of(t),
            |t| tasks.project_name(t),
            |t| model::is_archived(t, now),
        );
        let n = all.len();
        (all.into_iter().take(20).collect(), n)
    }

    pub fn search_at(&self, shown: usize, cx: &App) -> usize {
        let text = self.search.read(cx).text();
        let at = if self.search_pick.0 == text {
            self.search_pick.1
        } else {
            0
        };
        at.min(shown.saturating_sub(1))
    }

    fn picked_hit(&self, cx: &App) -> Option<model::SearchHit> {
        let tasks = self.tasks(cx);
        let (hits, _) = self.hits(&tasks, cx);
        if !self.search_open || hits.is_empty() {
            return None;
        }
        hits.get(self.search_at(hits.len(), cx)).cloned()
    }

    pub fn step_search(&mut self, down: bool, cx: &mut Context<Self>) {
        let tasks = self.tasks(cx);
        let (hits, _) = self.hits(&tasks, cx);
        let text = self.search.read(cx).text();
        if !self.search_open {
            self.search_open = true;
        } else if !hits.is_empty() {
            let at = self.search_at(hits.len(), cx);
            let n = hits.len();
            self.search_pick = (text, if down { (at + 1) % n } else { (at + n - 1) % n });
        }
        cx.notify();
    }

    pub fn set_search_pick(&mut self, i: usize, cx: &mut Context<Self>) {
        let text = self.search.read(cx).text();
        if self.search_pick != (text.clone(), i) {
            self.search_pick = (text, i);
            cx.notify();
        }
    }

    pub fn open_hit(
        &mut self,
        hit: &model::SearchHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_open = false;
        self.focus.focus(window, cx);
        let id = hit.task.id.clone();
        self.app.update(cx, |a, cx| a.open_task(&id, cx));
    }

    /// "/" anywhere on the page: to the search field, its text selected.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |i, cx| {
            i.focus(window, cx);
            let n = i.text().len();
            i.select(huntaway_editor::Selection::new(0, n), cx);
        });
    }

    // ---- the tasks -------------------------------------------------------------------------------------------------

    /// What the board shows now.
    pub fn tasks(&self, cx: &App) -> BoardTasks {
        let app = self.app.read(cx);
        let board_view = self.view(cx) == View::Board;
        let extras = app.extras.as_ref().map(|e| e.read(cx));
        let (sort, now) = (self.sort(cx), app.now());
        // A profile's board shows the pen tab picked.
        let mut tasks = BoardTasks::only(
            &app.board,
            &self.kind,
            &self.query,
            sort,
            now,
            board_view && !app.narrow,
            |t| extras.is_none_or(|e| e.shows(&t.id)),
        );
        // On the kanban board, not in rows of pens, the gathered stacks are each one card (`useBoardStacks`).
        if let Some(e) = extras
            && board_view
            && !e.in_lanes()
        {
            let shown = Shown {
                columns: &tasks.shown,
                keep: &|t| self.query.keeps(t),
                shows: &|s| self.query.shows_status(s),
                sort,
                now,
            };
            let stacks = crate::stacks::group_stacks(&tasks.tasks);
            tasks.stacks = Some(BoardStacks::new(stacks, |s| e.is_gathered(s), &shown));
        }
        tasks
    }

    /// G2.3/G2.4's state, on a profile's board.
    pub fn extras(&self, cx: &App) -> Option<Entity<crate::extras::Extras>> {
        self.app.read(cx).extras.clone()
    }

    /// Opens New task's dialog for a task in column `s` (G2.3/G2.4 hook).
    pub fn new_task_in(&self, s: Status, window: &mut Window, cx: &mut App) {
        let app = self.app.read(cx);
        if let Some(e) = app.extras.clone() {
            // A project's board starts it in its project; a profile's offers its projects.
            let project = match &self.kind {
                BoardKind::Project {
                    host_id,
                    project_id,
                } => app
                    .board
                    .projects
                    .iter()
                    .find(|p| *p.host_id == **host_id && p.id == *project_id)
                    .cloned(),
                _ => None,
            };
            // A group's board starts it in the group's first project, and offers its group task (`in:group`).
            let group = match &self.kind {
                BoardKind::Group { host_id, name } => Some((host_id.to_string(), name.clone())),
                _ => None,
            };
            let opened = crate::new_task::Opened {
                project,
                store: Some(app.store.clone()),
                group,
            };
            crate::extras::open_new_task(&e, model::ws(s), opened, window, cx);
        }
    }

    fn task(&self, id: &str, cx: &App) -> Option<HTask> {
        self.app.read(cx).board.tasks.get(id).cloned()
    }

    // ---- dragging and dropping (taskBoard/useBoardDrops.ts) --------------------------------------------------------

    pub fn drag_started(&mut self, id: &str, cx: &mut Context<Self>) {
        self.dragging = Some(id.to_owned());
        cx.notify();
    }

    /// The pointer moved, dragging a task, over column `status` (whose shown cards are `ids`): the card it would go
    /// before is the first whose middle is below the pointer.
    pub fn drag_over(&mut self, status: Status, ids: &[String], y: Pixels, cx: &mut Context<Self>) {
        let manual = self.sort(cx) == SortKey::Manual;
        let before = if manual {
            ids.iter()
                .find(|id| {
                    self.places
                        .get(&format!("card:{id}"))
                        // A gathered stack's card, which stands for its level `id`.
                        .or_else(|| self.places.get(&format!("stack-of:{id}")))
                        .is_some_and(|b| y < b.origin.y + b.size.height / 2.)
                })
                .cloned()
        } else {
            None
        };
        let target = Some(DropTarget { status, before });
        if self.drop_target != target {
            self.drop_target = target;
            cx.notify();
        }
    }

    pub fn drag_left(&mut self, cx: &mut Context<Self>) {
        if self.drop_target.take().is_some() {
            cx.notify();
        }
    }

    /// A dragged task was let go over column `status`.
    pub fn dropped(&mut self, d: &card::DraggedTask, status: Status, cx: &mut Context<Self>) {
        let before = self
            .drop_target
            .take()
            .filter(|t| t.status == status)
            .and_then(|t| t.before);
        self.dragging = None;
        self.end_bin_drag();
        let Some(task) = self.task(&d.id, cx) else {
            cx.notify();
            return;
        };
        // Carried out of the Reminders bin, it no longer waits on its reminder.
        if d.from_reminders && task.remind_at.is_some() {
            self.save_marks(&task, json!({"remind_at": null}), cx);
        }
        self.drop_task(task, status, before, cx);
        cx.notify();
    }

    pub fn close_confirm(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        cx.notify();
    }

    fn save_marks(&mut self, task: &HTask, patch: serde_json::Value, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(client) = app.client.clone() else {
            let (host, id) = (task.host_id.to_string(), task.id.clone());
            self.app.update(cx, |a, cx| {
                a.board = huntaway_client::board::with_patch(&a.board, &host, &id, &patch);
                cx.notify();
            });
            return;
        };
        let (host, id) = (task.host_id.to_string(), task.id.clone());
        let saving = client.save_marks(&host, &id, patch);
        cx.spawn(async move |this, cx| {
            if let Err(e) = saving.await {
                let _ = this.update(cx, |b, cx| {
                    b.drop_err = crate::task::model::error_text(&e);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ---- menus -------------------------------------------------------------------------------------------------------

    pub(crate) fn show_menu(
        &mut self,
        at: Point<Pixels>,
        title: Option<SharedString>,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| ContextMenu::new(at, title, items, window, cx));
        cx.subscribe(&menu, |b, _, _: &MenuClosed, cx| {
            b.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some(menu);
        cx.notify();
    }

    /// A card's menu (taskBoard/Menus.tsx's `CardMenu`): the columns and resolutions to move it to, and its star.
    pub fn open_card_menu(
        &mut self,
        id: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.task(id, cx) else {
            return;
        };
        let now = self.app.read(cx).now();
        let archived = model::is_archived(&task, now);
        let key = card::key_of(&self.app.read(cx).board, &task);
        let view = cx.entity();
        let mut moves: Vec<MenuItem> = model::STATUSES
            .iter()
            .filter(|(s, _)| *s != Status::Done)
            .map(|&(s, label)| {
                let (view, task) = (view.clone(), task.clone());
                MenuItem::new(label)
                    .status(model::ws(s))
                    .checked(task.status == s && !archived)
                    .on_select(move |_, cx| {
                        if task.status != s || archived {
                            let t = task.clone();
                            view.update(cx, |b, cx| b.drop_task(t, s, None, cx));
                        }
                    })
            })
            .collect();
        for (i, (r, label)) in [
            (Resolution::Done, "Done"),
            (Resolution::NotDone, "Not done"),
            (Resolution::WontFix, "Won't fix"),
        ]
        .into_iter()
        .enumerate()
        {
            let (view, id) = (view.clone(), task.id.clone());
            let item = MenuItem::new(label)
                .status(huntaway_widgets::Status::Done)
                .checked(task.status == Status::Done && task.resolution == Some(r) && !archived)
                .on_select(move |_, cx| view.update(cx, |b, cx| b.complete(&id, r, cx)));
            moves.push(if i == 0 { item.divider() } else { item });
        }
        let star = {
            let (view, task) = (view.clone(), task.clone());
            MenuItem::new(if task.starred { "Unstar" } else { "Star" }).on_select(move |_, cx| {
                let t = task.clone();
                view.update(cx, |b, cx| {
                    b.save_marks(&t, json!({"starred": !t.starred}), cx)
                })
            })
        };
        let narrow = self.app.read(cx).narrow;
        let (title, mut items) = if narrow {
            (format!("Move {key} to"), {
                let mut m = moves;
                m.push(star.divider());
                m
            })
        } else {
            (key, vec![MenuItem::new("Move to").submenu(moves), star])
        };
        // Its reminder, its pen, its title, another project (taskBoard/Menus.tsx's order).
        items.push(self.reminder_menu(&task, window, cx));
        if let Some(e) = self.extras(cx) {
            let picked: Vec<String> = self.app.read(cx).picked.iter().cloned().collect();
            let pen = crate::pens::card_menu(&e, &task, &picked, cx);
            if !pen.is_empty() {
                items.push(
                    MenuItem::new("Pen")
                        .checked(task.pen_id.is_some())
                        .submenu(pen),
                );
            }
        }
        {
            let (view, t) = (view.clone(), task.clone());
            items.push(
                MenuItem::new("Set title…")
                    .divider()
                    .on_select(move |window, cx| {
                        let t = t.clone();
                        view.update(cx, |b, cx| b.open_title(t, window, cx))
                    }),
            );
        }
        if dialogs::movable(&task) {
            let (view, t) = (view.clone(), task.clone());
            items.push(MenuItem::new("Move to project…").on_select(move |_, cx| {
                let t = t.clone();
                view.update(cx, |b, cx| b.open_move(t, cx))
            }));
        }
        // The tasks made from its prompt, compared (R7.14).
        let siblings = crate::sets::fanout_of(self.app.read(cx).board.tasks.values(), &task).len();
        if siblings > 1 {
            let (app, id) = (self.app.clone(), task.id.clone());
            items.push(
                MenuItem::new(format!("Compare all {siblings} from its prompt"))
                    .on_select(move |_, cx| app.read(cx).router.open_compare(&id)),
            );
        }
        // The assistant lasts: it can't be deleted.
        if !model::is_assistants(&task) {
            let (view, t) = (view.clone(), task.clone());
            items.push(
                MenuItem::new("Delete…")
                    .divider()
                    .danger()
                    .on_select(move |_, cx| {
                        let t = t.clone();
                        view.update(cx, |b, cx| b.open_delete(t, cx))
                    }),
            );
        }
        self.show_menu(at, Some(title.into()), items, window, cx);
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        cx.notify();
    }

    /// A card menu's Remind me → At…: the time and what for.
    pub fn pick_reminder(&mut self, task: &HTask, window: &mut Window, cx: &mut Context<Self>) {
        let (client, now) = (self.app.read(cx).client.clone(), self.app.read(cx).now());
        let view = cx.entity();
        let task = task.clone();
        let d = cx.new(|cx| {
            dialogs::ReminderDialog::new(
                task,
                client,
                now,
                move |_, cx| view.update(cx, |b, cx| b.close_dialog(cx)),
                window,
                cx,
            )
        });
        self.dialog = Some(d.into());
        cx.notify();
    }

    /// A card menu's Set title….
    pub fn open_title(&mut self, task: HTask, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.app.read(cx).client.clone();
        let view = cx.entity();
        let d = cx.new(|cx| {
            dialogs::TitleDialog::new(
                task,
                client,
                move |_, cx| view.update(cx, |b, cx| b.close_dialog(cx)),
                window,
                cx,
            )
        });
        self.dialog = Some(d.into());
        cx.notify();
    }

    /// A card menu's Move to project….
    pub fn open_move(&mut self, task: HTask, cx: &mut Context<Self>) {
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        let router = Some(self.app.read(cx).router.clone());
        let view = cx.entity();
        let d = cx.new(|_| {
            dialogs::MoveTaskDialog::new(task, client, router, move |_, cx| {
                view.update(cx, |b, cx| b.close_dialog(cx))
            })
        });
        self.dialog = Some(d.into());
        cx.notify();
    }

    /// A card menu's Delete…: asked, then deleted, closing what showed it over the board.
    pub fn open_delete(&mut self, task: HTask, cx: &mut Context<Self>) {
        let view = cx.entity();
        let app = self.app.read(cx);
        let (client, router) = (app.client.clone(), app.router.clone());
        let modal = dialogs::delete_dialog(
            &task,
            client,
            Some(router),
            dialogs::Leave::Board,
            move |_, cx| view.update(cx, |b, cx| b.close_confirm(cx)),
            cx,
        );
        self.confirm = Some(modal);
        cx.notify();
    }

    /// The Sort button's menu (`SortMenu`).
    pub fn open_sort_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.sort_button.get() else {
            return;
        };
        let at = gpui::point(b.origin.x, b.origin.y + b.size.height + px(4.));
        let sort = self.sort(cx);
        let view = cx.entity();
        let items = model::SORTS
            .iter()
            .map(|&(k, _, label)| {
                let view = view.clone();
                let item = MenuItem::new(label)
                    .checked(k == sort)
                    .on_select(move |_, cx| view.update(cx, |b, cx| b.set_sort(k, cx)));
                if k == SortKey::Activity {
                    item.divider()
                } else {
                    item
                }
            })
            .collect();
        self.show_menu(at, Some("Sort by".into()), items, window, cx);
    }

    // ---- the lasso (board/Lasso.tsx) -------------------------------------------------------------------------------

    pub fn lasso_down(&mut self, e: &gpui::MouseDownEvent, cx: &mut Context<Self>) {
        if !e.modifiers.control {
            return;
        }
        let picked = self.app.read(cx).picked.iter().cloned().collect();
        let target = self
            .places
            .all()
            .into_iter()
            .find(|(k, b)| k.starts_with("card:") && b.contains(&e.position))
            .map(|(k, _)| k["card:".len()..].to_owned());
        self.lasso = Some(Lasso {
            points: vec![e.position],
            base: picked,
            add: e.modifiers.shift,
            target,
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub fn lasso_move(&mut self, e: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(l) = self.lasso.as_mut() else {
            return;
        };
        if e.pressed_button != Some(MouseButton::Right) {
            self.lasso = None;
            cx.notify();
            return;
        }
        let last = *l.points.last().expect("a lasso has a point");
        let d = e.position - last;
        if f32::from(d.x).hypot(f32::from(d.y)) < 3. {
            return;
        }
        l.points.push(e.position);
        self.lasso_pick(cx);
        cx.notify();
    }

    fn lasso_pick(&mut self, cx: &mut Context<Self>) {
        let Some(l) = &self.lasso else { return };
        let poly: Vec<model::Pt> = l
            .points
            .iter()
            .map(|p| model::Pt {
                x: f32::from(p.x),
                y: f32::from(p.y),
            })
            .collect();
        let ids: Vec<String> = self
            .places
            .all()
            .into_iter()
            .filter_map(|(k, b)| {
                let id = k.strip_prefix("card:")?;
                let r = model::Rect {
                    left: f32::from(b.origin.x),
                    top: f32::from(b.origin.y),
                    right: f32::from(b.origin.x + b.size.width),
                    bottom: f32::from(b.origin.y + b.size.height),
                };
                model::polygon_hits_rect(&poly, r).then(|| id.to_owned())
            })
            .collect();
        let next: Vec<String> = if l.add {
            l.base.iter().cloned().chain(ids).collect()
        } else {
            ids
        };
        self.app.update(cx, |a, cx| a.set_picked(next, cx));
    }

    pub fn lasso_up(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.lasso.take() else { return };
        let pts: Vec<model::Pt> = l
            .points
            .iter()
            .map(|p| model::Pt {
                x: f32::from(p.x),
                y: f32::from(p.y),
            })
            .collect();
        if model::reach(&pts) < 6. {
            // A click: picks the task under it, or lets it go.
            let mut next: Vec<String> = l.base.clone();
            if let Some(id) = l.target {
                if let Some(i) = next.iter().position(|x| *x == id) {
                    next.remove(i);
                } else {
                    next.push(id);
                }
            }
            self.app.update(cx, |a, cx| a.set_picked(next, cx));
        } else {
            self.lasso = Some(l);
            self.lasso_pick(cx);
            self.lasso = None;
        }
        cx.notify();
    }

    // ---- layout ------------------------------------------------------------------------------------------------------

    /// The board's width: the window's, less the sidebar's beside it.
    fn width(&self, window: &Window, cx: &App) -> f32 {
        let w = f32::from(window.viewport_size().width);
        if self.app.read(cx).narrow {
            w
        } else {
            w - crate::sidebar::WIDTH
        }
    }

    fn header(
        &self,
        tasks: &BoardTasks,
        controls: Vec<AnyElement>,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = self.app.read(cx);
        let board = &app.board;
        let many_hosts = board.hosts.len() > 1;
        let (lead, name, note): (Option<AnyElement>, String, AnyElement) = match &self.kind {
            BoardKind::Profile { name, .. } => {
                let hosts = if many_hosts {
                    let on: Vec<String> = board
                        .hosts
                        .iter()
                        .filter(|h| {
                            board
                                .profiles
                                .iter()
                                .any(|p| p.host_id == h.id.as_str().into() && &p.name == name)
                        })
                        .map(|h| h.name.clone())
                        .collect();
                    format!("{} · ", on.join(", "))
                } else {
                    String::new()
                };
                let n = tasks.projects.len();
                (
                    Some(profile_avatar(name, false, 18., 10.).into_any_element()),
                    name.clone(),
                    text(11.5, 17.25)
                        .min_w_0()
                        .truncate()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(if n == 0 {
                            format!("{hosts}No projects yet")
                        } else {
                            format!("{hosts}{n} project{}", if n == 1 { "" } else { "s" })
                        }))
                        .into_any_element(),
                )
            }
            BoardKind::Project { .. } => {
                let p = tasks.projects.first();
                (
                    (!narrow).then(|| icon("folder-git-2", 16., theme::muted()).into_any_element()),
                    p.map_or_else(String::new, |p| p.name.clone()),
                    text(11.5, 17.25)
                        .min_w_0()
                        .truncate()
                        .font_family(theme::MONO)
                        .text_color(theme::faint())
                        .child(p.map_or_else(String::new, |p| p.repo_path.clone()))
                        .into_any_element(),
                )
            }
            BoardKind::Group { name, .. } => (
                (!narrow).then(|| icon("folder", 16., theme::muted()).into_any_element()),
                name.clone(),
                text(11.5, 17.25)
                    .min_w_0()
                    .truncate()
                    .text_color(theme::faint())
                    .child(
                        tasks
                            .projects
                            .iter()
                            .map(|p| p.name.clone())
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .into_any_element(),
            ),
        };
        let app_entity = self.app.clone();
        let project_settings = match &self.kind {
            BoardKind::Project { project_id, .. } => Some(project_id.clone()),
            _ => None,
        };
        // HE-148
        let images = tasks
            .projects
            .first()
            .filter(|_| project_settings.is_some())
            .filter(|p| board.host_has(&p.host_id, crate::images::CAPABILITY))
            .map(|p| crate::images::gallery_button(&self.app, &p.id));
        // A profile's board takes scratch tasks only where a host of the profile runs agents (`scratchHost`).
        let can_add = !tasks.projects.is_empty()
            || matches!(&self.kind, BoardKind::Profile { name, .. }
                if crate::new_task::scratch_profile(&self.app.read(cx).board, name).is_some());
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                huntaway_a11y::Role::Banner,
            )))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if narrow { 8. } else { 12. }))
            .h(px(48.))
            .px(px(if narrow { 12. } else { 20. }))
            .border_b_1()
            .border_color(theme::line())
            .when(narrow, |d| {
                let app = app_entity.clone();
                d.child(
                    div().ml(px(-6.)).flex_none().child(
                        IconButton::new("menu-button", Icon::Menu, 18.)
                            .title("Menu")
                            .on_click(move |_, _, cx| {
                                app.update(cx, |a, cx| {
                                    a.drawer_open = true;
                                    cx.notify();
                                })
                            }),
                    ),
                )
            })
            .children(lead)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        text(14., 21.)
                            .flex_none()
                            .when(narrow, |d| d.flex_shrink(1.).min_w_0().truncate())
                            .semibold()
                            .child(huntaway_a11y::text(name)),
                    )
                    .when(!narrow, |d| d.child(note)),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(window_controls::no_drag())
                    .children(controls)
                    .children(images)
                    .when_some(project_settings, |d, id| {
                        let app = app_entity.clone();
                        d.child(
                            IconButton::new("project-settings", Icon::Settings2, 15.)
                                .title("Project settings")
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |a, cx| {
                                        a.go(
                                            &huntaway_client::route::Route::ProjectSettings {
                                                project_id: id.clone(),
                                                tab: None,
                                            },
                                            cx,
                                        )
                                    })
                                }),
                        )
                    })
                    .when(can_add, |d| {
                        d.child(new_task_button(narrow, window).on_click(
                            cx.listener(|b, _, window, cx| b.new_task_in(Status::Todo, window, cx)),
                        ))
                    }),
            )
            .children(window_controls::bar_end(20.))
    }
}

/// A board's New task button (`NewTaskButton`): just its + in the narrow layout. HOOK(G2.4): it opens New task's
/// dialog.
fn new_task_button(narrow: bool, window: &Window) -> gpui::Stateful<gpui::Div> {
    div()
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button).name("New task"),
        ))
        .id("new-task")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(if narrow { 36. } else { 28. }))
        .when(narrow, |d| d.w(px(36.)))
        .when(!narrow, |d| d.px(px(10.)))
        .rounded(px(6.))
        .bg(theme::accent_strong())
        .hover(|s| s.bg(theme::accent()))
        .cursor_pointer()
        .text_color(gpui::white())
        .text_size(px(12.))
        .line_height(px(16.))
        .child(icon("plus", 14., gpui::white()))
        .when(!narrow, |d| d.child(toolbar::label(window, "New task")))
}

/// The pens' tabs under a profile board's header (board/Pens.tsx's `PenTabs`): All with its count, the + that makes a
/// pen, and the pens thread. HOOK(G2.3): the pens' own tabs, the Active and Inactive views, and what they do.
fn pen_tabs(total: usize, narrow: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_end()
        .h(px(36.))
        .px(px(if narrow { 6. } else { 12. }))
        .border_b_1()
        .border_color(theme::line())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(32.))
                .px(px(10.))
                .border_b_2()
                .border_color(theme::accent())
                .child(text(12.5, 18.75).child(huntaway_a11y::text("All")))
                .child(
                    text(11., 16.5)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(total.to_string())),
                ),
        )
        .child(
            div()
                .h(px(32.))
                .px(px(7.))
                .flex()
                .items_center()
                .child(icon("plus", 14., theme::faint())),
        )
        .child(
            div()
                .ml_auto()
                .self_center()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme::muted())
                .child(icon("messages-square", 14., theme::muted()))
                .when(!narrow, |d| d.child(huntaway_a11y::text("Pens thread"))),
        )
}

impl Render for TaskBoard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Each frame draws the cards anew, and says where.
        self.places.clear();
        let width = self.width(window, cx);
        let wide = width >= WIDE_BOARD;
        let roomy = width >= WIDE_VIEWS;
        let app = self.app.read(cx);
        let narrow = app.narrow;
        let tasks = self.tasks(cx);
        // G2.3/G2.4 hook: the graph view is extras.rs's, which a page switch can pick too.
        let extras = self.extras(cx);
        let stored = self.view(cx);
        let view = match &extras {
            Some(e) if e.read(cx).view == crate::extras::View::Graph => View::Graph,
            Some(_) if stored == View::Graph => {
                self.sync_graph(View::Graph, cx);
                View::Graph
            }
            _ => stored,
        };
        let app = self.app.read(cx);
        let route_panel = app.router.panel().map(|p| p.task_id);
        let env = CardEnv {
            board: app.board.clone(),
            now: app.now(),
            wide: false,
            narrow,
            touch: huntaway_widgets::touch(),
            open: route_panel,
            picked: app.picked.clone(),
            progress: model::created_progress(&app.board),
            app: self.app.clone(),
            client: app.client.clone(),
            view: cx.entity(),
            places: self.places.clone(),
        };
        let bins = view == View::Board && !narrow;
        let controls = toolbar::controls(self, &tasks, &env, bins, wide, roomy, window, cx);
        let header = self
            .header(&tasks, controls, narrow, window, cx)
            .into_any_element();
        let filter_bar = if self.query.is_filtering() || !wide {
            Some(toolbar::filter_bar(self, &tasks, !wide, narrow, window, cx).into_any_element())
        } else {
            None
        };
        let lanes = extras
            .as_ref()
            .and_then(|e| crate::lanes::lanes(e, cx).map(|l| (e.clone(), l)));
        let body: AnyElement = match view {
            View::Triage => div()
                .p(px(32.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(
                    "Triage is not yet on this server: it comes with threads.",
                ))
                .into_any_element(),
            // G2.3/G2.4 hook: the graph view (board/GraphView.tsx), a profile's board's.
            View::Graph => extras
                .as_ref()
                .and_then(|e| {
                    // Every task shown, in the order of the statuses (`shownTasks`).
                    let mut shown: Vec<HTask> = tasks
                        .shown_statuses
                        .iter()
                        .flat_map(|s| tasks.shown(*s).iter().cloned())
                        .collect();
                    if self.query.shows_status(Status::Done) {
                        shown.extend(tasks.shown_archived.iter().cloned());
                    }
                    crate::extras::graph(e, shown, &env, px(width), window, cx)
                })
                .unwrap_or_else(|| {
                    div()
                        .p(px(32.))
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(
                            "The graph view of this board comes with G2.3.",
                        ))
                        .into_any_element()
                }),
            // G2.3 hook: the Active and Inactive views' rows of pens (lanes.rs).
            View::List if lanes.is_some() => {
                let (e, l) = lanes.as_ref().expect("lanes");
                crate::lanes::list_lanes(e, l, &tasks, &env, true, cx)
            }
            View::Board if lanes.is_some() && !narrow => {
                let (e, l) = lanes.as_ref().expect("lanes");
                crate::lanes::kanban_lanes(self, e, l, &tasks, &env, true, cx)
            }
            View::List => list::list_view(self, &tasks, &env, cx).into_any_element(),
            View::Board if narrow => {
                column::narrow_columns(self, &tasks, &env, window, cx).into_any_element()
            }
            View::Board => column::kanban(self, &tasks, &env, width, cx).into_any_element(),
        };
        let picked = env.picked.len();
        let menu = self.menu.clone();
        let confirm = self.confirm.clone();
        let asking = self.move_dialog(cx);
        // G2.3/G2.4 hook: the pens' tab bar, and the dialogs over the board (New task, a pen's name).
        let pen_bar = match (&extras, &self.kind) {
            (Some(e), BoardKind::Profile { .. }) => Some(crate::pens::tab_bar(e, window, cx)),
            (Some(_), _) => None,
            (None, BoardKind::Profile { .. }) => {
                Some(pen_tabs(tasks.total - tasks.archived.len(), narrow).into_any_element())
            }
            _ => None,
        };
        // New task's dialog opens over any board (a project's too), not only where the pens are.
        let extra_overlays = self
            .app
            .read(cx)
            .extras
            .as_ref()
            .map(|e| crate::extras::overlays(e, cx))
            .unwrap_or_default();
        div()
            .id("task-board")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|b, e: &gpui::KeyDownEvent, _, cx| b.bins_key(e, cx)))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|b, e: &gpui::MouseDownEvent, window, cx| {
                    // The lasso's picks are the board's, which Escape lets go: it takes the keyboard.
                    if e.modifiers.control {
                        window.focus(&b.focus, cx);
                    }
                    b.lasso_down(e, cx)
                }),
            )
            .on_mouse_move(cx.listener(|b, e: &gpui::MouseMoveEvent, _, cx| b.lasso_move(e, cx)))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|b, _: &gpui::MouseUpEvent, _, cx| b.lasso_up(cx)),
            )
            .child(header)
            .children(pen_bar)
            // G2.3 hook: why a change of pens failed.
            .children(
                extras
                    .as_ref()
                    .and_then(|e| crate::pens::error_bar(e, narrow, cx)),
            )
            .children(filter_bar)
            .when_some(self.drop_err.clone(), |d, err| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .border_b_1()
                        .border_color(theme::line())
                        .bg(alpha(tw::red_500(), 0.1))
                        .px(px(if narrow { 12. } else { 20. }))
                        .py(px(8.))
                        .text_size(px(12.5))
                        .text_color(tw::red_300())
                        .child(div().flex_1().min_w_0().child(huntaway_a11y::text(err)))
                        .child(
                            IconButton::new("drop-error", Icon::X, 14.)
                                .title("Dismiss")
                                .on_click(cx.listener(|b, _, _, cx| {
                                    b.drop_err = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(body)
            .children(toolbar::overlays(self, &tasks, &env, window, cx))
            .children(lasso::lasso_path(self))
            .children(lasso::selection_bar(picked, narrow, self.app.clone(), cx))
            .children(
                menu.as_ref()
                    .map(|m| ContextMenu::overlay(m, cx).into_any_element()),
            )
            .children(confirm)
            .children(asking)
            .children(self.dialog.clone())
            .children(extra_overlays)
    }
}

/// The status bar's colour for a column (for a drop line).
pub fn status_color(s: Status) -> gpui::Rgba {
    theme::status(model::ws(s))
}
