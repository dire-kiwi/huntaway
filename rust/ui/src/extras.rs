//! What G2.3 and G2.4 add to the board (HE-141): the pens' tabs, gathered stacks, the graph view and the new task
//! dialog, kept apart from the board's columns and cards (board.rs) so either can change on its own. [`Extras`] is
//! the state they share: the client's merged board (all of the wire's fields, which the board view's own model
//! doesn't keep), the client for changes, the pen tab and view picked, which stacks are gathered, and the dialogs open.
//!
//! The board view calls in at a few marked lines (`G2.3/G2.4 hook` in board.rs): [`Extras::shows`] filters its
//! tasks to the pen tab picked, [`crate::pens::tab_bar`] is its tab bar, [`graph`] takes the columns' place in the
//! graph view, [`column_entries`] puts gathered stacks' cards in its columns, [`open_new_task`] is the New task
//! button's and a column's +, and [`overlays`] draws the dialogs.

use std::collections::HashMap;

use futures::StreamExt;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Window, div,
};
use huntaway_client::Client;
use huntaway_client::board::{
    Board, HostBoard, HostItem, HostPart, apply_board_event, merge_boards,
};
use huntaway_client::session::{SessionState, SessionView};
use huntaway_protocol::domain::{Project, Task, TaskKind, TaskType};
use huntaway_widgets::Status;
use serde_json::{Value, json};

use crate::model::BoardKind;
use crate::new_task::NewTask;
use crate::pens::{self, Naming, PenTab};
use crate::stacks::{self, Placement, Stack, T};

/// Kanban columns, or the graph view (taskBoard/ViewToggle.tsx; the list and triage views are G2.2's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Board,
    Graph,
}

pub struct Extras {
    pub client: Option<Client>,
    pub board: Board,
    /// The board the page shows (set by the shell as it draws one): which tasks the stacks, the pens' labels and the
    /// graph are of. `None` until then, which is the first profile's board.
    pub scope: Option<BoardKind>,
    /// The tab shown: "" for All, a pen's key, or the Active or Inactive view.
    pub pen_tab: String,
    pub view: View,
    /// The top bar's switch: every stack gathered unless set otherwise on its own (`own`, by the stack's key).
    pub gathered: bool,
    pub own: HashMap<String, bool>,
    /// The page's storage, which keeps the stacks gathered or spread (`ia.board.stacks`, `ia.board.stackViews`).
    pub store: Option<huntaway_client::storage::Store>,
    pub naming: Option<Naming>,
    pub new_task: Option<Entity<NewTask>>,
    /// Why a change of pens failed, under the tab bar.
    pub error: Option<String>,
    /// The time relative times count from (fixed for screenshots).
    pub now_ms: Option<i64>,
    /// The page's state (its router and stores), set by the page as it makes this.
    pub app: Option<gpui::WeakEntity<crate::app::AppState>>,
    /// A pen tab's menu, its colours, or the inactive pens (Pens.tsx's `menu`).
    pub menu: Option<Entity<huntaway_widgets::menu::ContextMenu>>,
    /// A pen's deletion, asked.
    pub confirm: Option<Entity<huntaway_widgets::modal::ConfirmModal>>,
    /// The pen's row a dragged task is over, in the Active and Inactive views (its key).
    pub lane_over: Option<String>,
}

impl Extras {
    pub fn new(client: Option<Client>, now_ms: Option<i64>) -> Self {
        Self {
            client,
            board: Board::default(),
            scope: None,
            pen_tab: String::new(),
            view: View::Board,
            gathered: true,
            own: HashMap::new(),
            store: None,
            naming: None,
            new_task: None,
            error: None,
            now_ms,
            app: None,
            menu: None,
            confirm: None,
            lane_over: None,
        }
    }

    /// Follows `client`'s board from now on.
    pub fn follow(this: &Entity<Self>, client: Client, cx: &mut App) {
        let weak = this.downgrade();
        cx.spawn(async move |cx| {
            let observable = client.board().clone();
            let mut changes = observable.changes();
            loop {
                let now = observable.get();
                if weak.update(cx, |e, cx| e.set_board(now, cx)).is_err() {
                    return;
                }
                if changes.next().await.is_none() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The board of a `board.watch` snapshot (the bundled demo board, when there's no server).
    pub fn board_of_snapshot(snapshot: &Value) -> Board {
        let mut host = HostBoard::empty("h");
        for m in [
            json!({"type": "hello", "host_id": "h", "boot": "b", "seq": 0}),
            snapshot.clone(),
        ] {
            if let Ok(Some(next)) = apply_board_event(&host, &m) {
                host = next;
            }
        }
        let part = HostPart {
            host_id: "h".into(),
            session: SessionView {
                state: SessionState::Live,
                info: None,
            },
            board: Some(host),
            entry: None,
        };
        merge_boards(&Board::default(), &[part], Some("h"), true)
    }

    pub fn set_board(&mut self, board: Board, cx: &mut Context<Self>) {
        self.board = board;
        // A pen tab that's gone shows All (once the board has come: a tab kept over a reload waits for its pens).
        if self.board.loaded
            && !self.pen_tab.is_empty()
            && !pens::is_pen_view(&self.pen_tab)
            && !self.tabs().iter().any(|t| t.key == self.pen_tab)
        {
            self.pen_tab.clear();
        }
        cx.notify();
    }

    fn now(&self) -> i64 {
        self.now_ms.unwrap_or_else(|| {
            web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64)
        })
    }

    /// The profile the board shows (a project's or a group's board, its project's profile); without a board yet, the
    /// first.
    pub fn profile_name(&self) -> Option<String> {
        let profile_of = |host: &str, id: &str| {
            self.board
                .profiles
                .iter()
                .find(|p| &*p.host_id == host && p.id == id)
                .map(|p| p.name.clone())
        };
        match &self.scope {
            Some(BoardKind::Profile { name, .. }) => Some(name.clone()),
            Some(BoardKind::Project {
                host_id,
                project_id,
            }) => self
                .board
                .projects
                .iter()
                .find(|p| &*p.host_id == host_id && &p.id == project_id)
                .and_then(|p| profile_of(host_id, &p.profile_id)),
            Some(BoardKind::Group { host_id, name }) => self
                .board
                .projects
                .iter()
                .find(|p| &*p.host_id == host_id && p.group_name.as_deref() == Some(name))
                .and_then(|p| profile_of(host_id, &p.profile_id)),
            None => None,
        }
        .or_else(|| self.board.profiles.first().map(|p| p.name.clone()))
    }

    /// Whether the board shown is a profile's, which has the pens' tabs.
    pub fn on_profile_board(&self) -> bool {
        matches!(self.scope, None | Some(BoardKind::Profile { .. }))
    }

    /// Sets the board shown (no change, no redraw).
    pub fn set_scope(&mut self, kind: &BoardKind, cx: &mut Context<Self>) {
        if self.scope.as_ref() != Some(kind) {
            let was = match &self.scope {
                Some(BoardKind::Profile { name, .. }) => Some(name.clone()),
                _ => None,
            };
            self.scope = Some(kind.clone());
            // A profile's board opens on the tab it was last on (`ia.pen.<profile>`).
            if let BoardKind::Profile { name, .. } = kind
                && was.as_deref() != Some(name.as_str())
            {
                self.pen_tab = self.saved_tab(name, cx).unwrap_or_default();
            }
            cx.notify();
        }
    }

    /// Whether task `t` is one of the board's (`useBoardTasks`' pick, archived ones too).
    pub fn in_scope(&self, t: &T) -> bool {
        match &self.scope {
            Some(kind) => kind.holds(&self.board, t),
            None => self.profile_name().is_some_and(|name| {
                on_board(t)
                    && pens::profile_ids(&self.board, &name)
                        .contains(&format!("{}:{}", t.host_id, t.profile_id))
            }),
        }
    }

    pub fn tabs(&self) -> Vec<PenTab> {
        let Some(name) = self.profile_name() else {
            return vec![];
        };
        let ids = pens::profile_ids(&self.board, &name);
        pens::pen_tabs(&self.board.pens, &ids, self.board.local_host_id.as_deref())
    }

    /// The tasks the profile's board has (`boardTasks` of Board.tsx): on the board, not archived.
    pub fn board_tasks(&self) -> Vec<&T> {
        let now = self.now();
        self.board
            .tasks
            .values()
            .filter(|t| on_board(t) && self.in_scope(t) && !stacks::is_archived(t, now))
            .collect()
    }

    pub fn counts(&self, tabs: &[PenTab]) -> HashMap<String, usize> {
        pens::tab_counts(tabs, &self.board_tasks())
    }

    /// Whether the board's columns show task `id`: on the tab picked, and not a level of a gathered stack other than
    /// the one its card stands for.
    pub fn shows_in_columns(&self, id: &str) -> bool {
        self.shows(id) && (self.view != View::Board || !self.placement().hides(id))
    }

    /// Whether the board shows task `id` on the tab picked.
    pub fn shows(&self, id: &str) -> bool {
        if self.pen_tab.is_empty() || !self.on_profile_board() {
            return true;
        }
        let Some(t) = self.board.tasks.get(id) else {
            return true;
        };
        let tabs = self.tabs();
        if pens::is_pen_view(&self.pen_tab) {
            return pens::view_tabs(&tabs, &self.pen_tab)
                .iter()
                .any(|tab| pens::in_tab(tab, &t.host_id, t));
        }
        tabs.iter()
            .find(|tab| tab.key == self.pen_tab)
            .is_none_or(|tab| pens::in_tab(tab, &t.host_id, t))
    }

    pub fn pick_tab(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile_name().filter(|_| self.on_profile_board()) {
            self.save_tab(&profile, &key, cx);
        }
        self.pen_tab = key;
        cx.notify();
    }

    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        cx.notify();
    }

    /// The stacks among the board's tasks, each gathered into a card or spread, as picked.
    pub fn placement(&self) -> Placement {
        let tasks: Vec<T> = self
            .board
            .tasks
            .values()
            .filter(|t| t.kind == TaskKind::Task && self.in_scope(t) && self.shows(&t.id))
            .cloned()
            .collect();
        let gathered = |s: &Stack| self.own.get(&s.key).copied().unwrap_or(self.gathered);
        Placement::new(stacks::group_stacks(&tasks), gathered, self.now())
    }

    /// The stack a spread level is in, for its tab.
    pub fn spread_stack_of(&self, id: &str) -> Option<Stack> {
        let p = self.placement();
        p.stacks
            .into_iter()
            .find(|s| s.has(id) && !self.own.get(&s.key).copied().unwrap_or(self.gathered))
    }

    /// Keeps the stacks' views in `store` from now on, starting from what it has.
    pub fn keep_in(&mut self, store: huntaway_client::storage::Store) {
        use huntaway_client::storage::{STACKS, stack_views};
        self.gathered = STACKS.get(&store).as_deref() != Some("spread");
        self.own = stack_views().get(&store).into_iter().collect();
        self.store = Some(store);
    }

    fn save_views(&self) {
        use huntaway_client::storage::{STACKS, stack_views};
        if let Some(store) = &self.store {
            STACKS.set(
                store,
                Some(if self.gathered { "gathered" } else { "spread" }),
            );
            stack_views().set(store, &self.own.clone().into_iter().collect());
        }
    }

    pub fn set_gathered(&mut self, key: &str, gathered: bool, cx: &mut Context<Self>) {
        if gathered == self.gathered {
            self.own.remove(key);
        } else {
            self.own.insert(key.to_string(), gathered);
        }
        self.save_views();
        cx.notify();
    }

    pub fn gather_all(&mut self, gathered: bool, cx: &mut Context<Self>) {
        self.gathered = gathered;
        self.own.clear();
        self.save_views();
        cx.notify();
    }

    /// A task's key as its card shows it.
    pub fn key_of(&self, t: &T) -> String {
        let project = t.project_id.as_deref().and_then(|id| {
            self.board
                .projects
                .iter()
                .find(|p| p.host_id == t.host_id && p.id == id)
        });
        match project {
            Some(p) => format!("{}-{}", p.key, t.number),
            None => t.key.clone(),
        }
    }

    /// Asks for a pen's name: to rename `renaming`, to put `tasks` in a new pen of it (`useNewPen`), or to make one.
    pub fn start_naming(
        &mut self,
        renaming: Option<PenTab>,
        tasks: Vec<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = renaming
            .as_ref()
            .map(|t| t.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            huntaway_editor::TextInput::new(window, cx)
                .with_text(&initial)
                .with_placeholder("Today, Parked, Billing rework…")
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        // Enter saves it, as the form's submit does.
        cx.subscribe(&input, |e, _, ev: &huntaway_editor::InputEvent, cx| {
            if matches!(ev, huntaway_editor::InputEvent::Submit(_)) {
                e.save_naming(cx);
            }
        })
        .detach();
        self.naming = Some(Naming {
            renaming,
            tasks,
            input,
            busy: false,
            error: None,
        });
        cx.notify();
    }

    pub fn stop_naming(&mut self, cx: &mut Context<Self>) {
        self.naming = None;
        cx.notify();
    }

    /// Makes the pen named (on the board's own host, else the first with the profile), or renames one, then shows its
    /// tab.
    pub fn save_naming(&mut self, cx: &mut Context<Self>) {
        let profile_name = self.profile_name();
        let local = self.board.local_host_id.clone();
        let profiles = self.board.profiles.clone();
        let Some(naming) = &mut self.naming else {
            return;
        };
        let name = naming.input.read(cx).text().trim().to_string();
        if name.is_empty() || naming.busy {
            return;
        }
        // Tasks into a new pen of the name: why it failed shows on the board, and the dialog closes either way.
        if !naming.tasks.is_empty() {
            let tasks = std::mem::take(&mut naming.tasks);
            self.naming = None;
            self.move_to_pen(tasks, Some(name), cx);
            cx.notify();
            return;
        }
        let Some(client) = self.client.clone() else {
            naming.error = Some("Not connected to a server".into());
            cx.notify();
            return;
        };
        let calls: Vec<(String, &'static str, Value)> = match &naming.renaming {
            Some(tab) => tab
                .pens
                .iter()
                .map(|p| {
                    (
                        p.host_id.to_string(),
                        "pens.update",
                        json!({"id": p.id, "patch": {"name": name}}),
                    )
                })
                .collect(),
            None => {
                let profile = profile_name.and_then(|n| {
                    let mine = profiles.iter().filter(|p| p.name == n);
                    mine.clone()
                        .find(|p| Some(p.host_id.to_string()) == local)
                        .or_else(|| mine.clone().next())
                        .cloned()
                });
                match profile {
                    Some(p) => vec![(
                        p.host_id.to_string(),
                        "pens.create",
                        json!({"pen": {"profile_id": p.id, "name": name}}),
                    )],
                    None => {
                        naming.error = Some("No host with this profile is connected".into());
                        cx.notify();
                        return;
                    }
                }
            }
        };
        naming.busy = true;
        naming.error = None;
        cx.notify();
        let key = pens::pen_key(&name);
        // A new pen's tab shows; a renamed one's does if it was showing.
        let show = match &naming.renaming {
            None => true,
            Some(t) => t.key == self.pen_tab,
        };
        cx.spawn(async move |this, cx| {
            let mut failed = None;
            for (host, method, payload) in calls {
                if let Err(e) = client.mutate(&host, method, payload).await {
                    failed.get_or_insert(crate::task::model::error_text(&e).unwrap_or_default());
                }
            }
            let _ = this.update(cx, |e, cx| {
                match failed {
                    Some(err) => {
                        if let Some(n) = &mut e.naming {
                            n.busy = false;
                            n.error = Some(err);
                        }
                    }
                    None => {
                        e.naming = None;
                        if show {
                            e.pick_tab(key, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// On the board's columns: a task (not a review thread), not the assistant's, a pens thread, a learning subject's or a
/// stack's thread, nor one under another.
pub fn on_board(t: &Task) -> bool {
    t.kind == TaskKind::Task
        && t.parent_id.is_none()
        && !matches!(
            t.task_type,
            Some(
                TaskType::Assistant
                    | TaskType::Routine
                    | TaskType::Pens
                    | TaskType::Pen
                    | TaskType::Learning
                    | TaskType::Stack
            )
        )
}

/// A column's entries: a task's card, or a gathered stack's in the place of the level it stands for.
pub enum Entry<'a, C> {
    Card(&'a C),
    Stack(Stack),
}

/// Column `status`'s cards with the gathered stacks' (`columnEntries`): `tasks` are the column's in order, each with
/// its id, position and creation time; a gathered stack's levels leave it, and its card goes where its anchor sorts.
/// Sorted other than by hand (`manual` false), the cards keep the order they came in, and the stacks' cards follow.
pub fn column_entries<'a, C>(
    this: &Entity<Extras>,
    status: Status,
    tasks: Vec<&'a C>,
    of: impl Fn(&C) -> (&str, f64, &str),
    manual: bool,
    cx: &App,
) -> Vec<Entry<'a, C>> {
    let e = this.read(cx);
    if e.view != View::Board {
        return tasks.into_iter().map(Entry::Card).collect();
    }
    let p = e.placement();
    let mut out: Vec<(f64, String, Entry<'a, C>)> = tasks
        .into_iter()
        .filter(|t| !p.gathered.contains(of(t).0))
        .map(|t| {
            let (_, pos, created) = of(t);
            (pos, created.to_string(), Entry::Card(t))
        })
        .collect();
    for (id, pos, created) in p.anchors(status) {
        if let Some(s) = p.card(id, status) {
            out.push((pos, created.to_string(), Entry::Stack(s.clone())));
        }
    }
    if manual {
        out.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    }
    out.into_iter().map(|(_, _, e)| e).collect()
}

/// The graph view of `shown` (the board's tasks its filters keep, in the order of the statuses), in place of the
/// columns; `None` in the board view.
pub fn graph(
    this: &Entity<Extras>,
    shown: Vec<T>,
    env: &crate::board::card::CardEnv,
    width: Pixels,
    window: &gpui::Window,
    cx: &App,
) -> Option<AnyElement> {
    if this.read(cx).view != View::Graph {
        return None;
    }
    Some(crate::graph::graph_view(
        this, &shown, env, width, window, cx,
    ))
}

/// Opens the new task dialog, for a task in column `status`: on a pen's tab, for a task in its pen.
pub fn open_new_task(this: &Entity<Extras>, status: Status, window: &mut Window, cx: &mut App) {
    open_new_task_at(this, status, None, None, None, window, cx)
}

/// Opens the new task dialog in project `project` (a project's board's) or group `group` (a group's), keeping its
/// draft in `store`; on a pen's tab, for a task in its pen.
pub fn open_new_task_at(
    this: &Entity<Extras>,
    status: Status,
    project: Option<String>,
    group: Option<(String, String)>,
    store: Option<huntaway_client::storage::Store>,
    window: &mut Window,
    cx: &mut App,
) {
    let pen = {
        let e = this.read(cx);
        (e.on_profile_board() && !pens::is_pen_view(&e.pen_tab))
            .then(|| e.tabs().into_iter().find(|t| t.key == e.pen_tab))
            .flatten()
            .map(|t| t.name)
    };
    open_new_task_with(this, status, pen, project, group, store, window, cx);
}

/// Opens the new task dialog for a task in column `status` and in pen `pen` (a pen's row's +).
pub fn open_new_task_in(
    this: &Entity<Extras>,
    status: Status,
    pen: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    open_new_task_with(this, status, pen, None, None, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn open_new_task_with(
    this: &Entity<Extras>,
    status: Status,
    pen: Option<String>,
    project: Option<String>,
    group: Option<(String, String)>,
    store: Option<huntaway_client::storage::Store>,
    window: &mut Window,
    cx: &mut App,
) {
    let weak = this.downgrade();
    let dialog = cx.new(|cx| {
        let mut d = NewTask::new(weak, status, pen, window, cx);
        d.start_in(project, group, store, cx);
        d
    });
    this.update(cx, |e, cx| {
        e.new_task = Some(dialog);
        cx.notify();
    });
}

/// The dialogs open over the board: the new task dialog and a pen's name.
pub fn overlays(this: &Entity<Extras>, cx: &App) -> Vec<AnyElement> {
    let e = this.read(cx);
    let mut out = Vec::new();
    if let Some(d) = &e.new_task {
        out.push(div().child(d.clone()).into_any_element());
    }
    out.extend(pens::name_modal(this, cx));
    if let Some(m) = &e.menu {
        out.push(huntaway_widgets::menu::ContextMenu::overlay(m, cx).into_any_element());
    }
    if let Some(c) = &e.confirm {
        out.push(div().child(c.clone()).into_any_element());
    }
    out
}

/// The projects a new task on the profile's board can go in: the profile's, on a connected host.
pub fn task_projects(board: &Board, profile: &str) -> Vec<HostItem<Project>> {
    let ids = pens::profile_ids(board, profile);
    board
        .projects
        .iter()
        .filter(|p| {
            ids.contains(&format!("{}:{}", p.host_id, p.profile_id))
                && board
                    .hosts
                    .iter()
                    .any(|h| *h.id == *p.host_id && h.connected)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A task for the cases: in project `p` on host `h`, landing after `below` when given.
    pub fn task(id: &str, number: i64, status: &str, below: Option<&str>) -> T {
        let mut v: Value = serde_json::from_str(include_str!("../fixtures/task.json")).unwrap();
        v["id"] = json!(id);
        v["title"] = json!(id);
        v["number"] = json!(number);
        v["key"] = json!(format!("P-{number}"));
        v["status"] = json!(status);
        v["position"] = json!(number);
        if let Some(b) = below {
            v["start_from"] = json!({"type": "task", "task_id": b});
            v["use_worktree"] = json!(true);
        }
        HostItem {
            host_id: std::sync::Arc::from("h"),
            item: std::sync::Arc::new(serde_json::from_value(v).unwrap()),
        }
    }

    #[test]
    fn the_demo_snapshot_makes_a_board() {
        let demo: Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
        let board = Extras::board_of_snapshot(&demo["snapshot"]);
        assert!(board.loaded);
        let mut e = Extras::new(None, Some(0));
        e.board = board;
        assert_eq!(e.profile_name().as_deref(), Some("Default"));
        assert!(!e.board_tasks().is_empty());
        assert!(e.shows(e.board_tasks()[0].id.as_str()));
    }
}
