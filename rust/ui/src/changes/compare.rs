//! The compare view (HE-141, R7.14): apps/web/src/components/changes/Compare.tsx in GPUI. The tasks made from one prompt
//! (`fanout_id`, sets.rs's `fanout_of`), each with its model, state, cost, agent time, review and diff against its base
//! branch, side by side or one at a time, and "Pick this one", which keeps it and completes the others as not done,
//! removing their worktrees, and their branches and pull requests if asked. It opens over the whole page from the route
//! (`?task=<id>&compare`, `Router::open_compare`): a card's model badge or menu.
//!
//! The facts are a `tasks.fanout` query and each one's diff a `git.taskDiff` query (a bare [`ChangesView`] each), read
//! again as the tasks change on the board (the client's triggers); the pick is the `tasks.pickFanout` mutation, and
//! what it changes arrives as events.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, Hsla, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, Styled, StyledText, TextRun, Window, div, font,
    prelude::*, px, relative,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::Router;
use huntaway_client::storage::Store;
use huntaway_markdown::Markdown;
use huntaway_protocol::domain::{Resolution, ReviewState, ReviewerRun, Status, Task};
use huntaway_protocol::rpc::fanout::{
    FanoutFacts, PickOutcome, PickOutcomeBranch, PickOutcomePr, PickOutcomePushedBranch,
    PickOutcomeWorktree,
};
use huntaway_widgets::controls::{Button, Checkbox, IconButton};
use huntaway_widgets::links::pr_icon;
use huntaway_widgets::loading::{Loaded, spinner};
use huntaway_widgets::modal::{Modal, error_box};
use huntaway_widgets::status::{running_dot, status_icon};
use huntaway_widgets::text::{TextStyles, sized_text, text_width};
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::ChangesView;
use super::diffs::FileDiff;
use crate::code::held::Held;
use crate::model::{cost, status_label, ws};

/// Side by side or one at a time, kept in this browser (`ia.compare.mode`).
const MODE_KEY: &str = "ia.compare.mode";
/// Unified or split, as the Changes tab keeps it (one at a time follows it).
const LAYOUT_KEY: &str = "ia.changes.layout";

type T = HostItem<Task>;

fn plural(n: i64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn not_done(t: &Task) -> bool {
    t.status == Status::Done && t.resolution == Some(Resolution::NotDone)
}

/// Its column, or how it ended once done (`statusLabel`).
fn status_text(t: &Task) -> String {
    match (t.status, t.resolution) {
        (Status::Done, Some(r)) => match r {
            Resolution::Done => "Done",
            Resolution::NotDone => "Not done",
            Resolution::WontFix => "Won't fix",
        }
        .into(),
        (s, _) => status_label(s).into(),
    }
}

/// How many files, lines added and lines removed (`stat`).
fn stat(files: &[FileDiff]) -> (usize, u32, u32) {
    files.iter().fold((files.len(), 0, 0), |(n, a, d), f| {
        (n, a + f.adds, d + f.dels)
    })
}

/// What a review (or a reviewer's part) reads as: a card's label, the review's headline, and its colour
/// (Review.tsx's `describe`, `TONE_TEXT`).
struct Described {
    label: String,
    headline: String,
    tone: Tone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Running,
    Ok,
    Warn,
    Muted,
}

impl Tone {
    fn color(self) -> Hsla {
        match self {
            Tone::Running => theme::status(huntaway_widgets::Status::InReview).into(),
            Tone::Ok => alpha(tw::emerald_400(), 0.9),
            Tone::Warn => theme::status(huntaway_widgets::Status::NeedsAttention).into(),
            Tone::Muted => theme::faint().into(),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Tone::Ok => Icon::CheckCircle2,
            Tone::Warn => Icon::AlertTriangle,
            _ => Icon::CircleSlash,
        }
    }
}

fn describe(state: ReviewState, issues: usize, waiting: bool, done: usize, of: usize) -> Described {
    match state {
        ReviewState::Running => {
            let progress = if of > 1 {
                format!(" {done}/{of}")
            } else {
                String::new()
            };
            if waiting {
                Described {
                    label: "review waiting".into(),
                    headline: "The reviewer is waiting for you".into(),
                    tone: Tone::Warn,
                }
            } else {
                Described {
                    label: format!("reviewing{progress}"),
                    headline: format!("Reviewing…{progress}"),
                    tone: Tone::Running,
                }
            }
        }
        ReviewState::Passed => Described {
            label: "reviewed".into(),
            headline: "No serious issues".into(),
            tone: Tone::Ok,
        },
        ReviewState::Issues => Described {
            label: plural(issues as i64, "issue"),
            headline: format!("Found {}", plural(issues as i64, "serious issue")),
            tone: Tone::Warn,
        },
        ReviewState::Failed => Described {
            label: "review failed".into(),
            headline: "Review failed".into(),
            tone: Tone::Muted,
        },
        ReviewState::Stopped => Described {
            label: "review stopped".into(),
            headline: "Review stopped".into(),
            tone: Tone::Muted,
        },
    }
}

/// What picking did with one of the others, in a line (`outcomeText`).
fn outcome_text(o: &PickOutcome) -> String {
    let mut parts = vec![
        if o.completed {
            "completed as Not done"
        } else if o.stopped {
            "stopped"
        } else {
            "left as it was"
        }
        .to_string(),
    ];
    if o.worktree != PickOutcomeWorktree::None {
        parts.push(format!("worktree {}", o.worktree.as_str()));
    }
    if o.branch != PickOutcomeBranch::None {
        parts.push(format!("branch {}", o.branch.as_str()));
    }
    if o.pushed_branch != PickOutcomePushedBranch::None {
        parts.push(format!("pushed branch {}", o.pushed_branch.as_str()));
    }
    if o.pr != PickOutcomePr::None {
        parts.push(format!(
            "pull request {}",
            if o.pr == PickOutcomePr::Closed {
                "closed"
            } else {
                "kept open"
            }
        ));
    }
    parts.join(" · ")
}

/// The pick being asked about, then what it did.
struct Picking {
    id: String,
    /// The facts read again as the dialog opened: what's uncommitted, running or pushed now.
    read: Held<Vec<FanoutFacts>>,
    discard: bool,
    delete_branches: bool,
    close_prs: bool,
    busy: bool,
    error: Option<String>,
    results: Option<Vec<PickOutcome>>,
}

pub struct CompareView {
    client: Client,
    router: Router,
    store: Option<Store>,
    /// The route's task, by id or key.
    task_id: String,
    focus: FocusHandle,
    focused: bool,
    /// The facts, for the route's task, and when the answer came.
    facts: Option<(String, Held<Vec<FanoutFacts>>)>,
    facts_at: Option<(Rc<Vec<FanoutFacts>>, i64)>,
    /// Each one's diff, by task id.
    diffs: HashMap<String, Entity<ChangesView>>,
    /// What the reviews found, as Markdown, by [`finding_key`].
    findings: HashMap<String, Entity<Markdown>>,
    shown: Option<String>,
    /// The overview of files opened or folded by hand.
    overview: Option<bool>,
    picking: Option<Picking>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    _follow: gpui::Task<()>,
    _tick: Option<gpui::Task<()>>,
}

fn now_ms() -> i64 {
    huntaway_widgets::time::now_ms()
}

impl CompareView {
    pub fn new(
        client: Client,
        router: Router,
        store: Option<Store>,
        task_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().clone();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = board.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            client,
            router,
            store,
            task_id,
            focus: cx.focus_handle(),
            focused: false,
            facts: None,
            facts_at: None,
            diffs: HashMap::new(),
            findings: HashMap::new(),
            shown: None,
            overview: None,
            picking: None,
            on_drawn: None,
            _follow: follow,
            _tick: None,
        }
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    /// Calls `f` once the facts and every diff have come (the web build marks the page for scripts/ui-compare.mjs).
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    fn mode_one(&self, narrow: bool) -> bool {
        narrow
            || self
                .store
                .as_ref()
                .and_then(|s| s.raw(MODE_KEY))
                .is_some_and(|m| m == "one")
    }

    fn set_mode(&mut self, one: bool, cx: &mut Context<Self>) {
        if let Some(s) = &self.store {
            s.set_raw(MODE_KEY, Some(if one { "one" } else { "side" }));
        }
        cx.notify();
    }

    fn split(&self) -> bool {
        self.store
            .as_ref()
            .and_then(|s| s.raw(LAYOUT_KEY))
            .is_some_and(|v| v == "split")
    }

    fn toggle_layout(&mut self, cx: &mut Context<Self>) {
        let split = !self.split();
        if let Some(s) = &self.store {
            s.set_raw(LAYOUT_KEY, Some(if split { "split" } else { "unified" }));
        }
        cx.notify();
    }

    fn close(&self) {
        self.router.close_compare();
    }

    /// "Load the diffs again": the facts too, as the old button did.
    fn load_again(&self, host: &str) {
        self.client.invalidate(host, &["tasks", "git"]);
    }

    fn start_pick(&mut self, host: &str, id: &str, cx: &mut Context<Self>) {
        let read = Held::new(
            &self.client,
            host,
            "tasks.fanout",
            json!({ "id": id }),
            Default::default(),
            cx,
        );
        // What's uncommitted, running or pushed now, not as of when the view opened.
        self.client.invalidate(host, &["tasks"]);
        self.picking = Some(Picking {
            id: id.to_owned(),
            read,
            discard: false,
            delete_branches: false,
            close_prs: false,
            busy: false,
            error: None,
            results: None,
        });
        cx.notify();
    }

    fn pick(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some(p) = self.picking.as_mut() else {
            return;
        };
        if p.busy || p.read.waiting() || p.read.value().is_none() {
            return;
        }
        p.busy = true;
        p.error = None;
        let payload = json!({
            "id": p.id,
            "pick": {
                "delete_branches": p.delete_branches,
                "close_prs": p.close_prs,
                "discard_uncommitted": p.discard,
            }
        });
        let (client, host) = (self.client.clone(), host.to_owned());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, "tasks.pickFanout", payload).await;
            this.update(cx, |v, cx| {
                let Some(p) = v.picking.as_mut() else { return };
                p.busy = false;
                match r {
                    Ok(value) => {
                        let results: Vec<PickOutcome> = value
                            .get("results")
                            .cloned()
                            .and_then(|r| serde_json::from_value(r).ok())
                            .unwrap_or_default();
                        if results.iter().any(|o| !o.notes.is_empty()) {
                            p.results = Some(results);
                        } else {
                            v.picking = None;
                        }
                    }
                    Err(e) => p.error = crate::task::model::error_text(&e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.control || k.modifiers.platform || k.modifiers.alt || self.picking.is_some()
        {
            return;
        }
        if k.key == "escape" {
            cx.stop_propagation();
            self.close();
            return;
        }
        if !self.mode_one(huntaway_widgets::narrow(window)) {
            return;
        }
        let Some((tasks, board)) = self.tasks() else {
            return;
        };
        if tasks.is_empty() {
            return;
        }
        let key = k.key_char.clone().unwrap_or_else(|| k.key.clone());
        // The one shown: the one picked, else the route's task (as the view draws it).
        let route = crate::task::model::find_task(&board, &self.task_id).map(|t| t.id.clone());
        let at = self
            .shown
            .as_ref()
            .or(route.as_ref())
            .and_then(|s| tasks.iter().position(|t| &t.id == s))
            .unwrap_or(0);
        let n = tasks.len();
        let (next, prev) = (
            shortcut(&self.store, "compare.next", "]"),
            shortcut(&self.store, "compare.previous", "["),
        );
        let to = if k.key == "right" || key == next {
            Some((at + 1) % n)
        } else if k.key == "left" || key == prev {
            Some((at + n - 1) % n)
        } else {
            key.parse::<usize>()
                .ok()
                .filter(|d| (1..=9).contains(d) && *d <= n)
                .map(|d| d - 1)
        };
        if let Some(i) = to {
            self.shown = Some(tasks[i].id.clone());
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The route's task and the tasks made from its prompt, it among them, in the order they were made; with the
    /// board's configs for their labels.
    fn tasks(&self) -> Option<(Vec<T>, Board)> {
        let board = self.client.board().get();
        let task = crate::task::model::find_task(&board, &self.task_id)?.clone();
        let tasks: Vec<T> = crate::sets::fanout_of(board.tasks.values(), &task)
            .into_iter()
            .cloned()
            .collect();
        Some((tasks, board))
    }

    fn labels(tasks: &[T], board: &Board) -> Vec<String> {
        let refs: Vec<&T> = tasks.iter().collect();
        crate::sets::harness_labels(&refs, |t: &Task| {
            let id = t.claude_config_id.as_deref()?;
            board
                .claude_configs
                .iter()
                .find(|c| c.id == id)
                .map(|c| (c.id.clone(), c.name.clone(), c.agent))
        })
    }

    /// A Markdown view of everything `t`'s review found, with the text it has now.
    fn keep_findings(&mut self, t: &T, cx: &mut Context<Self>) {
        let Some(r) = &t.review else { return };
        for p in crate::review::model::review_parts(r) {
            let issues = p.issues.iter().enumerate().map(|(i, s)| (Some(i), s));
            for (i, text) in p.summary.iter().map(|s| (None, s)).chain(issues) {
                crate::review::kept_markdown(
                    &mut self.findings,
                    &finding_key(&p.thread_id, i),
                    text,
                    &self.client,
                    &t.id,
                    cx,
                );
            }
        }
    }

    /// The bare diff view of `t`, made once.
    fn diff_view(
        &mut self,
        t: &T,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ChangesView> {
        if let Some(v) = self.diffs.get(&t.id) {
            let v = v.clone();
            v.update(cx, |v, cx| v.set_split(split, cx));
            return v;
        }
        let (client, host, id) = (self.client.clone(), t.host_id.to_string(), t.id.clone());
        let v = cx.new(|cx| ChangesView::bare(client, host, id, split, window, cx));
        // Its diff coming draws the view again (the stats, the overview).
        cx.observe(&v, |_, _, cx| cx.notify()).detach();
        self.diffs.insert(t.id.clone(), v.clone());
        v
    }
}

/// A shortcut's key: the one picked in Settings (`ia.shortcuts`), or its default.
fn shortcut(store: &Option<Store>, id: &str, default: &str) -> String {
    store
        .as_ref()
        .and_then(|s| s.raw("ia.shortcuts"))
        .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok())
        .and_then(|v| v.get(id).and_then(|k| k.as_str()).map(str::to_owned))
        .filter(|k| k.chars().count() == 1 && !k.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

/// Each task's diff as the view has it: none until it has come, or its files.
struct DiffOf {
    loaded: bool,
    available: bool,
    files: Vec<FileDiff>,
    commits: usize,
}

/// `+a −d`, a space apart, as parts of a line.
fn adds_dels(adds: u32, dels: u32) -> Vec<(String, Hsla)> {
    vec![
        (format!("+{adds}"), tw::emerald_400().into()),
        (" ".into(), theme::fg().into()),
        (format!("−{dels}"), tw::red_400().into()),
    ]
}

/// Parts of a line in their colours, in `family` at `size`, in a box as wide as Chromium makes the line (one text, so
/// GPUI rounds its width once, not once a part).
fn runs_line(
    window: &Window,
    parts: &[(String, Hsla)],
    family: &'static str,
    size: f32,
) -> gpui::Div {
    let text: String = parts.iter().map(|(t, _)| t.as_str()).collect();
    let w = text_width(window, &text, family, size, FontWeight::NORMAL);
    let runs: Vec<TextRun> = parts
        .iter()
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, c)| TextRun {
            len: t.len(),
            font: font(family),
            color: *c,
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    div()
        .flex_none()
        .w(w + px(0.001))
        .whitespace_nowrap()
        .font_family(family)
        .text_px(size)
        .child(StyledText::new(text).with_runs(runs))
}

impl Render for CompareView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let root = div()
            .id("compare")
            .track_focus(&self.focus)
            .key_context("Compare")
            .on_key_down(cx.listener(Self::on_key))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .bg(theme::bg())
            .text_color(theme::fg())
            .child(window_controls::no_drag());
        let this = cx.entity().downgrade();
        let found = self.tasks();
        let Some((tasks, board)) = found.filter(|(t, _)| !t.is_empty()) else {
            let loaded = self.client.board().with(|b| b.loaded);
            let on_board = self
                .client
                .board()
                .with(|b| crate::task::model::find_task(b, &self.task_id).is_some());
            if loaded && let Some(f) = self.on_drawn.take() {
                window.on_next_frame(move |_, _| f());
            }
            return root
                .child(header(
                    &this,
                    div().child(huntaway_a11y::text("Compare")),
                    Vec::new(),
                    narrow,
                ))
                .child(
                    div()
                        .p(px(24.))
                        .text_px(13.)
                        .text_color(theme::muted())
                        .when(loaded, |d| {
                            d.child(if on_board {
                                "This task wasn't made from one prompt with others."
                            } else {
                                "This task isn't on the board."
                            })
                        }),
                )
                .into_any_element();
        };
        let route_task = crate::task::model::find_task(&board, &self.task_id)
            .cloned()
            .expect("the route's task is on the board");
        let host = route_task.host_id.to_string();
        let labels = Self::labels(&tasks, &board);
        let one = self.mode_one(narrow);
        let split = self.split() && one && !narrow;

        // The facts, for the route's task.
        if self
            .facts
            .as_ref()
            .is_none_or(|(id, _)| *id != route_task.id)
        {
            let held = Held::new(
                &self.client,
                &host,
                "tasks.fanout",
                json!({ "id": route_task.id }),
                Default::default(),
                cx,
            );
            self.facts = Some((route_task.id.clone(), held));
        }
        let (facts_loaded, facts_error, facts) = {
            let held = &self.facts.as_ref().expect("made above").1;
            match held.loaded() {
                Loaded::Done(v) => (true, None, Some(v)),
                Loaded::Failed(e) => (true, Some(e), held.value()),
                Loaded::Waiting => (false, None, None),
            }
        };
        if let Some(f) = &facts
            && self
                .facts_at
                .as_ref()
                .is_none_or(|(was, _)| !Rc::ptr_eq(was, f))
        {
            self.facts_at = Some((f.clone(), now_ms()));
        }
        let facts_at = self.facts_at.as_ref().map_or(0, |(_, at)| *at);
        let facts_by: HashMap<String, FanoutFacts> = facts
            .iter()
            .flat_map(|f| f.iter())
            .map(|f| (f.id.clone(), f.clone()))
            .collect();

        // The diffs: a view each, the shown one's (one at a time) or every one's (side by side).
        let shown = self
            .shown
            .as_ref()
            .and_then(|s| tasks.iter().find(|t| &t.id == s))
            .unwrap_or_else(|| {
                tasks
                    .iter()
                    .find(|t| t.id == route_task.id)
                    .unwrap_or(&tasks[0])
            })
            .clone();
        let views: Vec<Entity<ChangesView>> = tasks
            .iter()
            .map(|t| {
                let s = if t.id == shown.id { split } else { false };
                self.diff_view(t, s, window, cx)
            })
            .collect();
        let diffs: HashMap<String, DiffOf> = tasks
            .iter()
            .zip(&views)
            .map(|(t, v)| {
                let d = v.update(cx, |v, _| {
                    let failed = matches!(v.diff.loaded(), Loaded::Failed(_));
                    match v.parsed() {
                        Some(p) => DiffOf {
                            loaded: true,
                            available: p.diff.available,
                            files: p.files.clone(),
                            commits: p
                                .diff
                                .commits
                                .as_deref()
                                .map(str::trim)
                                .filter(|c| !c.is_empty())
                                .map_or(0, |c| c.lines().count()),
                        },
                        None => DiffOf {
                            loaded: failed,
                            available: false,
                            files: Vec::new(),
                            commits: 0,
                        },
                    }
                });
                (t.id.clone(), d)
            })
            .collect();
        if self.on_drawn.is_some() && facts_loaded && diffs.values().all(|d| d.loaded) {
            let f = self.on_drawn.take();
            window.on_next_frame(move |_, _| {
                if let Some(f) = f {
                    f()
                }
            });
        }
        // A running agent's time goes on counting.
        let running = tasks.iter().any(|t| t.running);
        if running && self._tick.is_none() {
            self._tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        } else if !running {
            self._tick = None;
        }
        let now = now_ms();

        let label_of = |t: &T| -> String {
            tasks
                .iter()
                .position(|x| x.id == t.id)
                .and_then(|i| labels.get(i).cloned())
                .unwrap_or_default()
        };
        for t in &tasks {
            self.keep_findings(t, cx);
        }
        let findings = self.findings.clone();
        let summary = |t: &T, wide: bool, window: &Window| -> AnyElement {
            let picked = !not_done(t) && tasks.iter().all(|o| o.id == t.id || not_done(o));
            summary_view(
                &this,
                t,
                &label_of(t),
                facts_by.get(&t.id),
                facts_at,
                now,
                diffs.get(&t.id),
                picked,
                wide,
                &host,
                &board,
                &findings,
                window,
            )
        };

        // The header.
        let title = div()
            .flex()
            .min_w_0()
            .child(
                sized_text(
                    window,
                    format!("Compare {} tasks from one prompt", tasks.len()),
                    theme::SANS,
                    13.5,
                    FontWeight::BOLD,
                )
                .font_weight(FontWeight::BOLD),
            )
            .when(!narrow, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::muted())
                        .font_weight(FontWeight::NORMAL)
                        .child(huntaway_a11y::text(format!(" · {}", route_task.title))),
                )
            });
        let mut controls: Vec<AnyElement> = Vec::new();
        if !narrow {
            controls.push(mode_toggle(&this, one, window).into_any_element());
        }
        if one && !narrow {
            controls.push(layout_toggle(&this, split, window).into_any_element());
        }
        {
            let (w, host) = (this.clone(), host.clone());
            controls.push(
                IconButton::new("load-again", Icon::RefreshCw, 14.)
                    .title("Load the diffs again")
                    .on_click(move |_, _, cx| {
                        w.update(cx, |v, _| v.load_again(&host)).ok();
                    })
                    .into_any_element(),
            );
        }
        let mut out = root.child(header(&this, title, controls, narrow));
        if let Some(e) = facts_error {
            out = out.child(
                div()
                    .flex_none()
                    .border_b_1()
                    .border_color(theme::line())
                    .bg(alpha(tw::red_500(), 0.1))
                    .px(px(16.))
                    .py(px(6.))
                    .text_px(12.)
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e)),
            );
        }
        let files: HashMap<String, Vec<FileDiff>> = diffs
            .iter()
            .map(|(id, d)| (id.clone(), d.files.clone()))
            .collect();
        let overview = |current: Option<&str>, window: &Window| {
            files_overview(&this, &tasks, &files, current, self.overview, one, window)
        };

        if tasks.len() < 2 {
            out = out.child(
                div()
                    .p(px(24.))
                    .text_px(13.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(
                        "The other tasks made from this prompt aren't on the board any more.",
                    )),
            );
        } else if !one {
            let columns: Vec<AnyElement> = tasks
                .iter()
                .zip(&views)
                .enumerate()
                .map(|(i, (t, v))| {
                    div()
                        .id(("compare-column", i))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w(px(420.))
                        .min_h_0()
                        .when(i + 1 < tasks.len(), |d| {
                            d.border_r_1().border_color(theme::line())
                        })
                        .child(
                            div()
                                .id(("compare-summary", i))
                                .flex_none()
                                .max_h(relative(0.45))
                                .overflow_y_scroll()
                                .border_b_1()
                                .border_color(theme::line())
                                .child(summary(t, false, window)),
                        )
                        .child(
                            div().min_h_0().flex_1().child(v.clone()).a11y(
                                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                                    .attr("data-sibling", t.id.clone()),
                            ),
                        )
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Region)
                                .name(t.key.clone()),
                        )
                        .into_any_element()
                })
                .collect();
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_1()
                    .children(overview(None, window))
                    .child(
                        div()
                            .id("compare-columns")
                            .flex()
                            .min_h_0()
                            .flex_1()
                            .overflow_x_scroll()
                            .children(columns),
                    ),
            );
        } else {
            let tabs: Vec<AnyElement> = tasks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let on = t.id == shown.id;
                    let d = diffs.get(&t.id);
                    let (_, adds, dels) = stat(d.map_or(&[][..], |d| &d.files));
                    let w = this.clone();
                    let id = t.id.clone();
                    let title_node = format!(
                        "{} · {}{}",
                        t.key,
                        label_of(t),
                        if i < 9 {
                            format!(" ({})", i + 1)
                        } else {
                            String::new()
                        }
                    );
                    let title = format!(
                        "{} · {}{}",
                        t.key,
                        label_of(t),
                        if i < 9 {
                            format!(" ({})", i + 1)
                        } else {
                            String::new()
                        }
                    );
                    div()
                        .id(("compare-tab", i))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .h(px(if narrow { 36. } else { 32. }))
                        .px(px(12.))
                        .rounded_full()
                        .border_1()
                        .text_px(12.5)
                        .map(|d| {
                            if on {
                                d.border_color(alpha(theme::accent(), 0.5))
                                    .bg(alpha(theme::accent(), 0.1))
                                    .text_color(theme::fg())
                            } else {
                                d.border_color(theme::line())
                                    .text_color(theme::muted())
                                    .hover(|s| s.text_color(theme::fg()))
                            }
                        })
                        .tooltip(huntaway_widgets::tooltip::text(title.clone()))
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            w.update(cx, |v, cx| {
                                v.shown = Some(id);
                                cx.notify();
                            })
                            .ok();
                        })
                        .child(status_icon(ws(t.status), 12))
                        .child(
                            sized_text(window, t.key.clone(), theme::MONO, 11., FontWeight::NORMAL)
                                .mono()
                                .text_px(11.)
                                .text_color(theme::faint()),
                        )
                        .child(sized_text(
                            window,
                            label_of(t),
                            theme::SANS,
                            12.5,
                            FontWeight::NORMAL,
                        ))
                        .when(t.running, |d| d.child(running_dot()))
                        .when(d.is_some_and(|d| d.available), |d| {
                            d.child(runs_line(window, &adds_dels(adds, dels), theme::SANS, 11.))
                        })
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Tab)
                                .selected(on)
                                .title(title_node),
                        )
                        .into_any_element()
                })
                .collect();
            let diff = views[tasks.iter().position(|t| t.id == shown.id).unwrap_or(0)].clone();
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_1()
                    .child(
                        div()
                            .id("compare-tabs")
                            .flex()
                            .flex_none()
                            .gap(px(6.))
                            .overflow_x_scroll()
                            .border_b_1()
                            .border_color(theme::line())
                            .px(px(12.))
                            .py(px(8.))
                            .child(huntaway_a11y::open(
                                huntaway_a11y::Node::new(huntaway_a11y::Role::TabList)
                                    .name("Tasks"),
                            ))
                            .children(tabs)
                            .child(huntaway_a11y::close())
                            .when(!narrow, |d| {
                                d.child(
                                    div()
                                        .ml_auto()
                                        .flex_none()
                                        .self_center()
                                        .text_px(11.)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text("← → to switch")),
                                )
                            }),
                    )
                    .when(!narrow, |d| d.children(overview(Some(&shown.id), window)))
                    .child(
                        div()
                            .flex()
                            .min_h_0()
                            .flex_1()
                            .when(narrow, |d| d.flex_col())
                            .child(
                                div()
                                    .id("compare-one-summary")
                                    .flex_none()
                                    .overflow_y_scroll()
                                    .border_color(theme::line())
                                    .map(|d| {
                                        if narrow {
                                            d.border_b_1()
                                        } else {
                                            d.w(px(340.)).border_r_1()
                                        }
                                    })
                                    .child(summary(&shown, true, window)),
                            )
                            .child(
                                div().min_h_0().min_w_0().flex_1().child(diff).a11y(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                                        .attr("data-sibling", shown.id.clone()),
                                ),
                            ),
                    ),
            );
        }
        if let Some(p) = &self.picking {
            out = out.child(pick_dialog(&this, p, &tasks, &label_of, &host, window));
        }
        out.a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                .attr("data-modal", "")
                .attr("data-compare", ""),
        )
        .into_any_element()
    }
}

/// The bar over the view: its icon, title, controls, and the close button (`Header`).
fn header(
    this: &gpui::WeakEntity<CompareView>,
    title: impl IntoElement,
    controls: Vec<AnyElement>,
    narrow: bool,
) -> impl IntoElement {
    let w = this.clone();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme::line())
        .px(px(if narrow { 8. } else { 16. }))
        .py(px(8.))
        // Over the whole window, so its top row is the desktop app's title bar too (HE-140).
        .child(window_controls::space(window_controls::Side::Left, 16.).margin_y(8.))
        .child(icon(Icon::GitCompareArrows, 15., theme::accent()))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .text_px(13.5)
                .semibold()
                .child(title),
        )
        .children(controls)
        .child(
            IconButton::new("close-compare", Icon::X, 16.)
                .title("Close (Esc)")
                .on_click(move |_, _, cx| {
                    w.update(cx, |v, _| v.close()).ok();
                }),
        )
        .child(window_controls::bar())
        .child(window_controls::space(window_controls::Side::Right, 16.).margin_y(8.))
}

/// Side by side or one at a time.
fn mode_toggle(
    this: &gpui::WeakEntity<CompareView>,
    one: bool,
    window: &Window,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .p(px(2.))
        .text_px(12.)
        .children(
            [
                (false, "Side by side", Icon::Columns3),
                (true, "One at a time", Icon::PanelTop),
            ]
            .map(|(m, label, i)| {
                let on = one == m;
                let w = this.clone();
                let color: Hsla = if on {
                    theme::fg().into()
                } else {
                    theme::muted().into()
                };
                div()
                    .id(label)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(4.))
                    .px(px(8.))
                    .py(px(2.))
                    .text_color(color)
                    .when(on, |d| d.bg(white(0.1)))
                    .when(!on, |d| d.hover(|s| s.text_color(theme::fg())))
                    .on_click(move |_, _, cx| {
                        w.update(cx, |v, cx| v.set_mode(m, cx)).ok();
                    })
                    .child(icon(i, 13., color))
                    .child(sized_text(
                        window,
                        label,
                        theme::SANS,
                        12.,
                        FontWeight::NORMAL,
                    ))
                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button).pressed(on))
            }),
        )
        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("How to show them"))
}

/// Unified or side-by-side diffs (`LayoutToggle`), in the header's `font-mono text-[11.5px]`.
fn layout_toggle(
    this: &gpui::WeakEntity<CompareView>,
    split: bool,
    window: &Window,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .mono()
        .text_px(11.5)
        .children([("unified", false), ("split", true)].map(|(label, is)| {
            let on = split == is;
            let w = this.clone();
            div()
                .id(label)
                .rounded(px(4.))
                .px(px(4.))
                .when(on, |d| d.bg(white(0.1)).text_color(theme::fg()))
                .when(!on, |d| {
                    d.text_color(theme::faint())
                        .hover(|s| s.text_color(theme::muted()))
                })
                .tooltip(huntaway_widgets::tooltip::text(
                    "Unified or split diffs (|)",
                ))
                .on_click(move |_, _, cx| {
                    if !on {
                        w.update(cx, |v, cx| v.toggle_layout(cx)).ok();
                    }
                })
                .child(sized_text(
                    window,
                    label,
                    theme::MONO,
                    11.5,
                    FontWeight::NORMAL,
                ))
        }))
}

/// The files any of them changed, and how much each one changed them; a click goes to that diff. Folded away once there
/// are many (`FilesOverview`).
fn files_overview(
    this: &gpui::WeakEntity<CompareView>,
    tasks: &[T],
    files: &HashMap<String, Vec<FileDiff>>,
    current: Option<&str>,
    open: Option<bool>,
    one: bool,
    window: &Window,
) -> Option<AnyElement> {
    let paths: BTreeSet<&str> = tasks
        .iter()
        .flat_map(|t| {
            files
                .get(&t.id)
                .into_iter()
                .flatten()
                .map(|f| f.path.as_str())
        })
        .collect();
    if paths.is_empty() {
        return None;
    }
    let is_open = open.unwrap_or(paths.len() <= 12);
    let w = this.clone();
    let toggle = div()
        .id("overview-toggle")
        .flex()
        .w_full()
        .items_center()
        .gap(px(6.))
        .px(px(16.))
        .py(px(6.))
        .text_px(12.)
        .text_color(theme::muted())
        .hover(|s| s.text_color(theme::fg()))
        .on_click(move |_, _, cx| {
            w.update(cx, |v, cx| {
                v.overview = Some(!is_open);
                cx.notify();
            })
            .ok();
        })
        .child(icon(
            if is_open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            12.,
            theme::muted(),
        ))
        .child(huntaway_a11y::text(format!(
            "{} changed between them",
            plural(paths.len() as i64, "file")
        )))
        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button));
    let mut el = div()
        .flex_none()
        .border_b_1()
        .border_color(theme::line())
        .child(toggle);
    if is_open {
        // A table in the mono at 11.5px: each column as wide as its widest cell.
        let ch = crate::code::file_view::ch(window, 11.5);
        let vw = f32::from(window.viewport_size().width);
        let longest = paths
            .iter()
            .map(|p| p.chars().count())
            .max()
            .unwrap_or(0)
            .max(4);
        let path_w = (longest as f32 * ch).min(vw * 0.4 - 16.) + 16.;
        let cell = |t: &T, p: &str| -> Option<(u32, u32)> {
            files
                .get(&t.id)?
                .iter()
                .find(|f| f.path == p)
                .map(|f| (f.adds, f.dels))
        };
        let col_w: Vec<f32> = tasks
            .iter()
            .map(|t| {
                let widest = paths
                    .iter()
                    .filter_map(|p| cell(t, p))
                    .map(|(a, d)| format!("+{a} −{d}").chars().count())
                    .chain([t.key.chars().count(), 1])
                    .max()
                    .unwrap_or(1);
                widest as f32 * ch + 16.01
            })
            .collect();
        // Chromium lays the table's 17.25px rows out at their fractions; GPUI rounds each box, so each row is as tall
        // as the whole pixels it ends on say.
        let row_h = |k: usize| ((k + 1) as f32 * 17.25).round() - (k as f32 * 17.25).round();
        let head = div()
            .flex()
            .h(px(row_h(0)))
            .text_color(theme::faint())
            .child(
                div()
                    .flex_none()
                    .w(px(path_w))
                    .pr(px(16.))
                    .child(huntaway_a11y::text("File")),
            )
            .children(tasks.iter().zip(&col_w).map(|(t, w)| {
                div()
                    .flex_none()
                    .w(px(*w))
                    .px(px(8.))
                    .whitespace_nowrap()
                    .when(current == Some(t.id.as_str()), |d| {
                        d.text_color(theme::fg())
                    })
                    .child(huntaway_a11y::text(t.key.clone()))
            }));
        let rows = paths.iter().enumerate().map(|(r, p)| {
            div()
                .id(("overview-row", r))
                .flex()
                .h(px(row_h(r + 1)))
                .hover(|s| s.bg(white(0.03)))
                .child(
                    div()
                        .flex_none()
                        .w(px(path_w))
                        .pr(px(16.))
                        .truncate()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(p.to_string())),
                )
                .children(tasks.iter().zip(&col_w).enumerate().map(|(i, (t, w))| {
                    let c = div().flex_none().w(px(*w)).px(px(8.)).whitespace_nowrap();
                    match cell(t, p) {
                        Some((a, d)) => {
                            let (wv, id, path) = (this.clone(), t.id.clone(), p.to_string());
                            c.child(
                                div()
                                    .id(("overview-cell", r * 64 + i))
                                    .hover(|s| s.underline())
                                    .tooltip(huntaway_widgets::tooltip::text(format!(
                                        "{}: go to its diff of {p}",
                                        t.key
                                    )))
                                    .on_click(move |_, _, cx| {
                                        let (id, path) = (id.clone(), path.clone());
                                        wv.update(cx, |v, cx| {
                                            if one {
                                                v.shown = Some(id.clone());
                                            }
                                            if let Some(d) = v.diffs.get(&id).cloned() {
                                                d.update(cx, |d, cx| d.go_to_file(&path, cx));
                                            }
                                            cx.notify();
                                        })
                                        .ok();
                                    })
                                    .child(runs_line(window, &adds_dels(a, d), theme::MONO, 11.5))
                                    .a11y(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                            .title(format!("{}: go to its diff of {p}", t.key)),
                                    ),
                            )
                            .into_any_element()
                        }
                        None => c
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("·"))
                            .into_any_element(),
                    }
                }))
        });
        el = el.child(
            div()
                .id("overview-table")
                .max_h(px(192.))
                .overflow_y_scroll()
                .px(px(16.))
                .pb(px(8.))
                .mono()
                .text_px(11.5)
                .child(head)
                .children(rows),
        );
    }
    Some(el.into_any_element())
}

/// A paragraph of runs in the sans: `(text, colour)`.
fn runs_text(parts: &[(String, Hsla)]) -> huntaway_a11y::Semantic {
    let text: String = parts.iter().map(|(t, _)| t.as_str()).collect();
    let runs: Vec<TextRun> = parts
        .iter()
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, c)| TextRun {
            len: t.len(),
            font: font(theme::SANS),
            color: *c,
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    huntaway_a11y::styled(StyledText::new(text).with_runs(runs))
}

/// A fact's name and value in the summary's grid (`Fact`).
fn fact(label: &str, value: AnyElement) -> (String, AnyElement) {
    (label.to_owned(), value)
}

/// One of them: what it ran with, where it is, what it cost and took, what it changed, its review, and its buttons
/// (`Summary`).
#[allow(clippy::too_many_arguments)]
fn summary_view(
    this: &gpui::WeakEntity<CompareView>,
    t: &T,
    label: &str,
    facts: Option<&FanoutFacts>,
    facts_at: i64,
    now: i64,
    diff: Option<&DiffOf>,
    picked: bool,
    wide: bool,
    host: &str,
    board: &Board,
    findings: &HashMap<String, Entity<Markdown>>,
    window: &Window,
) -> AnyElement {
    let secs = facts.map(|f| {
        f.run_secs
            + if t.running {
                ((now - facts_at).max(0) as f64) / 1000.
            } else {
                0.
            }
    });
    let mut facts_list: Vec<(String, AnyElement)> = vec![
        fact("Status", div().child(status_text(t)).into_any_element()),
        fact(
            "Cost",
            div()
                .child(cost(t.cost_usd).unwrap_or_else(|| "—".into()))
                .into_any_element(),
        ),
        fact(
            "Agent time",
            match secs {
                None => div().child(huntaway_a11y::text("…")).into_any_element(),
                Some(s) => div()
                    .flex()
                    .child(if s >= 1. {
                        huntaway_widgets::time::duration((s * 1000.) as i64)
                    } else if s > 0. {
                        "<1s".into()
                    } else {
                        "—".into()
                    })
                    .when(facts.is_some_and(|f| f.runs > 1), |d| {
                        d.child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                            format!(" · {}", plural(facts.map_or(0, |f| f.runs), "run")),
                        )))
                    })
                    .into_any_element(),
            },
        ),
        fact(
            "Changes",
            match diff {
                Some(d) if d.loaded && !d.available => div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("none to show"))
                    .into_any_element(),
                Some(d) if d.loaded => {
                    let (n, a, del) = stat(&d.files);
                    let mut parts =
                        vec![(format!("{} ", plural(n as i64, "file")), theme::fg().into())];
                    parts.extend(adds_dels(a, del));
                    if d.commits > 0 {
                        parts.push((
                            format!(" · {}", plural(d.commits as i64, "commit")),
                            theme::faint().into(),
                        ));
                    }
                    runs_line(window, &parts, theme::SANS, 12.5).into_any_element()
                }
                _ => div().child(huntaway_a11y::text("…")).into_any_element(),
            },
        ),
    ];
    if let Some(f) = facts.filter(|f| f.uncommitted_count > 0) {
        facts_list.push(fact(
            "Uncommitted",
            div()
                .text_color(tw::amber_300())
                .child(plural(f.uncommitted_count, "file"))
                .into_any_element(),
        ));
    }
    if let Some(url) = &t.pr_url {
        facts_list.push(fact(
            "Pull request",
            pr_icon(url.clone(), true, theme::muted()).into_any_element(),
        ));
    }
    // The grid: `auto 1fr` (wide) or `auto 1fr auto 1fr`, each `auto` column as wide as its widest name.
    let per_row = if wide { 1 } else { 2 };
    let name_w = |col: usize| -> f32 {
        facts_list
            .iter()
            .enumerate()
            .filter(|(i, _)| i % per_row == col)
            .map(|(_, (l, _))| {
                f32::from(text_width(window, l, theme::SANS, 12.5, FontWeight::NORMAL))
            })
            .fold(0., f32::max)
    };
    let widths: Vec<f32> = (0..per_row).map(name_w).collect();
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut items = facts_list.into_iter().enumerate().peekable();
    while items.peek().is_some() {
        let mut row = div().flex().gap(px(12.));
        for _ in 0..per_row {
            match items.next() {
                Some((i, (l, v))) => {
                    row = row
                        .child(
                            div()
                                .flex_none()
                                .w(px(widths[i % per_row] + 0.001))
                                .whitespace_nowrap()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(l)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex_basis(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(theme::fg())
                                .child(v),
                        );
                }
                None => {
                    row = row
                        .child(div().flex_none().w(px(widths[1] + 0.001)))
                        .child(div().flex_1().flex_basis(px(0.)));
                }
            }
        }
        rows.push(row.into_any_element());
    }
    let (wo, wp) = (this.clone(), this.clone());
    let (open_id, pick_id, pick_host) = (t.id.clone(), t.id.clone(), host.to_owned());
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(12.))
        .text_px(12.5)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(status_icon(ws(t.status), 14))
                .child(
                    div()
                        .flex_none()
                        .mono()
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(t.key.clone())),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_px(13.5)
                        .semibold()
                        .text_color(theme::fg())
                        .child(label.to_owned()),
                )
                .when(t.running, |d| d.child(running_dot()))
                .when(picked, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .rounded_full()
                            .bg(alpha(tw::emerald_500(), 0.15))
                            .px(px(8.))
                            .text_px(11.)
                            .text_color(tw::emerald_300())
                            .child(huntaway_a11y::text("Picked")),
                    )
                }),
        )
        .child(div().flex().flex_col().gap(px(4.)).children(rows))
        .child(
            div()
                .child(
                    div()
                        .mb(px(4.))
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("REVIEW")),
                )
                .child(review_verdict(this, t, board, findings)),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .pt(px(2.))
                .child(
                    Button::new(SharedString::from(format!("open-{}", t.id)))
                        .small()
                        .ghost()
                        .label("Open")
                        .on_click(move |_, _, cx| {
                            wo.update(cx, |v, _| v.router.open_task(&open_id, None, false))
                                .ok();
                        }),
                )
                .when(!not_done(t), |d| {
                    d.child(
                        Button::new(SharedString::from(format!("pick-{}", t.id)))
                            .small()
                            .primary()
                            .label("Pick this one")
                            .title(format!(
                                "Keep {}, and complete the others as Not done",
                                t.key
                            ))
                            .on_click(move |_, _, cx| {
                                let (host, id) = (pick_host.clone(), pick_id.clone());
                                wp.update(cx, |v, cx| v.start_pick(&host, &id, cx)).ok();
                            }),
                    )
                }),
        )
        .into_any_element()
}

/// A task's review: its headline, which opens its thread, and what it found (`ReviewVerdict`), in the Markdown views
/// [`CompareView::keep_findings`] made.
fn review_verdict(
    this: &gpui::WeakEntity<CompareView>,
    t: &T,
    board: &Board,
    findings: &HashMap<String, Entity<Markdown>>,
) -> AnyElement {
    let Some(r) = &t.review else {
        return div()
            .text_color(theme::faint())
            .child(huntaway_a11y::text("Not reviewed yet"))
            .into_any_element();
    };
    // Each reviewer's part: a review from before there could be several has just its own.
    let parts = crate::review::model::review_parts(r);
    let waiting = |id: &str| {
        board
            .tasks
            .get(id)
            .is_some_and(|th| th.running && th.attention_reason.is_some())
    };
    let running_waiting = parts
        .iter()
        .any(|p| p.state == ReviewState::Running && waiting(&p.thread_id));
    let done = parts
        .iter()
        .filter(|p| p.state != ReviewState::Running)
        .count();
    let d = describe(r.state, r.issues.len(), running_waiting, done, parts.len());
    // The thread a click opens: the first reviewer that found issues, else one still at it.
    let open = parts
        .iter()
        .find(|p| p.state == ReviewState::Issues)
        .or_else(|| parts.iter().find(|p| p.state == ReviewState::Running))
        .or(parts.first())
        .map_or(r.thread_id.clone(), |p| p.thread_id.clone());
    let findings = |p: &ReviewerRun| -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(md) = findings.get(&finding_key(&p.thread_id, None))
            && p.state != ReviewState::Running
            && p.summary.as_deref().is_some_and(|s| !s.is_empty())
        {
            out.push(md.clone().into_any_element());
        }
        if !p.issues.is_empty() {
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .text_color(theme::muted())
                    .children((0..p.issues.len()).filter_map(|i| {
                        let md = findings.get(&finding_key(&p.thread_id, Some(i)))?;
                        Some(crate::review::list_item(
                            i + 1,
                            md.clone().into_any_element(),
                        ))
                    }))
                    .into_any_element(),
            );
        }
        out
    };
    let title = {
        let threads: Vec<_> = parts
            .iter()
            .map(|p| board.tasks.get(&p.thread_id).map(|t| &*t.item))
            .collect();
        crate::review::model::describe_review(r, &threads).title
    };
    let w = this.clone();
    let color = d.tone.color();
    let mut out = div().flex().flex_col().gap(px(6.)).child(
        div()
            .id(SharedString::from(format!("review-{}", t.id)))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(color)
            .hover(|s| s.underline())
            .on_click(move |_, _, cx| {
                let open = open.clone();
                w.update(cx, |v, _| v.router.open_task(&open, None, false))
                    .ok();
            })
            .child(if r.state == ReviewState::Running {
                spinner(12., color)
            } else {
                icon(Icon::ScanSearch, 12., color).into_any_element()
            })
            .child(huntaway_a11y::text(d.headline))
            .titled(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Button),
                format!("{title}\n\nClick to open the review thread."),
            ),
    );
    if parts.len() > 1 {
        for (i, p) in parts.iter().enumerate() {
            let pd = describe(p.state, p.issues.len(), waiting(&p.thread_id), 0, 1);
            let c = pd.tone.color();
            let (w, thread) = (this.clone(), p.thread_id.clone());
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .p(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(if p.state == ReviewState::Running {
                                spinner(11., theme::status(huntaway_widgets::Status::InReview))
                            } else {
                                icon(pd.tone.icon(), 11., c).into_any_element()
                            })
                            .child(div().min_w_0().truncate().text_color(theme::fg()).child(
                                if p.label.is_empty() {
                                    "Reviewer".to_string()
                                } else {
                                    p.label.clone()
                                },
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(c)
                                    .child(huntaway_a11y::text(pd.label)),
                            )
                            .child(
                                div()
                                    .id(("reviewer-thread", i))
                                    .ml_auto()
                                    .flex_none()
                                    .on_click(move |_, _, cx| {
                                        let thread = thread.clone();
                                        w.update(cx, |v, _| {
                                            v.router.open_task(&thread, None, false)
                                        })
                                        .ok();
                                    })
                                    .child(icon(Icon::MessageSquareText, 12., theme::faint()))
                                    .titled(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button),
                                        "Open this reviewer's thread",
                                    ),
                            ),
                    )
                    .children(findings(p)),
            );
        }
    } else {
        out = out.children(parts.first().map(findings).into_iter().flatten());
    }
    out.into_any_element()
}

/// What one of a reviewer's findings is kept by: its summary, or an issue.
fn finding_key(thread: &str, issue: Option<usize>) -> String {
    match issue {
        None => format!("{thread}:summary"),
        Some(i) => format!("{thread}:issue:{i}"),
    }
}

/// A tick box with its label and what it does under it (`Check`).
fn check(
    id: &'static str,
    checked: bool,
    label: &str,
    text: String,
    on: impl Fn(&mut Picking, bool) + 'static,
    this: &gpui::WeakEntity<CompareView>,
) -> impl IntoElement {
    let w = this.clone();
    let on = Rc::new(on);
    let set = move |v: bool, cx: &mut App| {
        let on = on.clone();
        w.update(cx, |c, cx| {
            if let Some(p) = c.picking.as_mut() {
                on(p, v);
            }
            cx.notify();
        })
        .ok();
    };
    let set2 = set.clone();
    div()
        .id(id)
        .flex()
        .gap(px(10.))
        .cursor_pointer()
        .on_click(move |_, _, cx| set2(!checked, cx))
        .child(
            // Stretched to the label's height by the row, Chromium's box sits in the middle of it.
            div().mt(px(2.)).flex().items_center().child(
                Checkbox::new(SharedString::from(format!("{id}-box")), checked)
                    .on_change(move |v, _, cx| set(v, cx)),
            ),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(label.to_owned())),
                )
                .child(
                    div()
                        .text_px(12.)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(text)),
                ),
        )
}

/// Asks before picking one: what happens to each of the others, with what would be lost said, and whether to discard
/// uncommitted changes, delete their branches and close their pull requests; then says what was done, if anything
/// didn't go as asked (`PickDialog`).
fn pick_dialog(
    this: &gpui::WeakEntity<CompareView>,
    p: &Picking,
    tasks: &[T],
    label_of: &dyn Fn(&T) -> String,
    host: &str,
    window: &Window,
) -> AnyElement {
    let Some(picked) = tasks.iter().find(|t| t.id == p.id) else {
        return div().into_any_element();
    };
    let others: Vec<&T> = tasks.iter().filter(|t| t.id != p.id).collect();
    let name = format!("{} ({})", picked.key, label_of(picked));
    let w = this.clone();
    let close = move |_: &mut Window, cx: &mut App| {
        w.update(cx, |v, cx| {
            v.picking = None;
            cx.notify();
        })
        .ok();
    };
    if let Some(results) = &p.results {
        let w = this.clone();
        let done = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            w.update(cx, |v, cx| {
                v.picking = None;
                cx.notify();
            })
            .ok();
        };
        return Modal::new(
            "picked",
            huntaway_a11y::text(format!("Picked {name}")),
            close,
        )
        .max_width(512.)
        .footer(
            div()
                .flex()
                .justify_end()
                .child(Button::new("done").primary().label("Done").on_click(done)),
            12.,
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .text_px(13.)
                .children(results.iter().map(|o| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_color(theme::fg()).child(runs_text(&[
                            (o.key.clone(), theme::faint().into()),
                            (format!(" {}", outcome_text(o)), theme::fg().into()),
                        ])))
                        .children(o.notes.iter().map(|n| {
                            div()
                                .flex()
                                .gap(px(6.))
                                .text_px(12.)
                                .text_color(tw::amber_300())
                                .child(div().mt(px(2.)).flex_none().child(icon(
                                    Icon::AlertTriangle,
                                    12.,
                                    tw::amber_300(),
                                )))
                                .child(div().child(huntaway_a11y::text(n.clone())))
                        }))
                })),
        )
        .into_any_element();
    }
    let fresh = (!p.read.waiting()).then(|| p.read.value()).flatten();
    let load_err = match p.read.loaded() {
        Loaded::Failed(e) => Some(e),
        _ => None,
    };
    let facts: Option<HashMap<String, FanoutFacts>> =
        fresh.map(|v| v.iter().map(|f| (f.id.clone(), f.clone())).collect());
    let f = |t: &T| facts.as_ref().and_then(|m| m.get(&t.id));
    let dirty: Vec<&T> = others
        .iter()
        .copied()
        .filter(|t| f(t).is_some_and(|x| x.uncommitted_count > 0))
        .collect();
    let branches: Vec<&T> = others
        .iter()
        .copied()
        .filter(|t| f(t).is_some_and(|x| x.branch.is_some()))
        .collect();
    let prs: Vec<&T> = others
        .iter()
        .copied()
        .filter(|t| t.pr_url.is_some())
        .collect();
    let n = others.len();
    let muted: Hsla = theme::muted().into();
    let intro = runs_text(&[
        (
            format!(
                "{} stays as it is. {} completed as ",
                picked.key,
                if n == 1 {
                    "The other one is".to_string()
                } else {
                    format!("The other {n} are")
                }
            ),
            muted,
        ),
        ("Not done".into(), theme::fg().into()),
        (
            format!(
                ", and {} removed:",
                if n == 1 {
                    "its worktree is"
                } else {
                    "their worktrees are"
                }
            ),
            muted,
        ),
    ]);
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .text_px(13.)
        .child(div().child(intro));
    if facts.is_none() && load_err.is_none() {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(theme::faint())
                .child(spinner(13., theme::faint()))
                .child(huntaway_a11y::text("Checking their worktrees…")),
        );
    }
    if let Some(e) = &load_err {
        body = body.child(error_box(format!("Couldn't check their worktrees: {e}")).text_px(12.));
    }
    if facts.is_some() {
        body = body.child(div().flex().flex_col().gap(px(8.)).children(others.iter().map(|t| {
            let x = f(t);
            let amber: Hsla = tw::amber_300().into();
            let mut notes: Vec<(String, Hsla)> = Vec::new();
            if x.is_some_and(|x| x.working) || t.running {
                notes.push(("Its agent is at work: it's stopped.".into(), amber));
            }
            if t.status == Status::Done {
                notes.push((
                    format!("Done already ({}): it stays so, and is cleaned up.", status_text(t)),
                    muted,
                ));
            }
            if let Some(x) = x.filter(|x| x.uncommitted_count > 0) {
                let first: Vec<String> = x
                    .uncommitted
                    .iter()
                    .take(3)
                    .map(|l| l.chars().skip(3).collect())
                    .collect();
                notes.push((
                    format!(
                        "{} in its worktree: {}{}",
                        plural(x.uncommitted_count, "uncommitted change"),
                        first.join(", "),
                        if x.uncommitted_count > 3 { "…" } else { "" }
                    ),
                    amber,
                ));
            }
            if let Some(x) = x.filter(|x| x.stray_commits > 0) {
                notes.push((
                    format!(
                        "{} in its worktree on no branch (a detached HEAD): its worktree is kept, so they aren't lost.",
                        plural(x.stray_commits, "commit")
                    ),
                    amber,
                ));
            }
            if let Some(e) = x.and_then(|x| x.uncommitted_error.clone()) {
                notes.push((format!("Its worktree couldn't be checked: {e}"), amber));
            }
            if t.worktree_path.is_none() {
                notes.push(("It has no worktree.".into(), muted));
            }
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(status_icon(ws(t.status), 13))
                        .child(
                            div()
                                .mono()
                                .text_px(12.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(t.key.clone())),
                        )
                        .child(div().min_w_0().truncate().text_color(theme::fg()).child(label_of(t))),
                )
                .when(!notes.is_empty(), |d| {
                    d.child(
                        div()
                            .mt(px(4.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .text_px(12.)
                            .children(notes.into_iter().map(|(n, c)| div().text_color(c).child(huntaway_a11y::text(n)))),
                    )
                })
        })));
        let keys = |ts: &[&T]| {
            ts.iter()
                .map(|t| t.key.clone())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut checks = div().flex().flex_col().gap(px(10.));
        if !dirty.is_empty() {
            checks = checks.child(check(
                "discard",
                p.discard,
                "Discard their uncommitted changes",
                if p.discard {
                    format!("The uncommitted changes in {} are lost.", keys(&dirty))
                } else {
                    format!(
                        "Unticked, {} {} with the changes in, to look at later.",
                        keys(&dirty),
                        if dirty.len() == 1 {
                            "keeps its worktree"
                        } else {
                            "keep their worktrees"
                        }
                    )
                },
                |p, v| p.discard = v,
                this,
            ));
        }
        if !branches.is_empty() {
            let names: Vec<String> = branches
                .iter()
                .map(|t| f(t).and_then(|x| x.branch.clone()).unwrap_or_default())
                .collect();
            let pushed = branches
                .iter()
                .any(|t| f(t).is_some_and(|x| x.pushed.is_some()));
            checks = checks.child(check(
                "delete-branches",
                p.delete_branches,
                if branches.len() == 1 {
                    "Delete its branch"
                } else {
                    "Delete their branches"
                },
                format!(
                    "{}{}. Commits on them that aren't merged anywhere are lost. A branch is kept while its worktree is, while a pull request kept open has it, or if its pushed copy can't be deleted: picking again deletes it.",
                    names.join(", "),
                    if pushed { ", here and where they're pushed" } else { "" }
                ),
                |p, v| p.delete_branches = v,
                this,
            ));
        }
        if !prs.is_empty() {
            checks = checks.child(check(
                "close-prs",
                p.close_prs,
                if prs.len() == 1 {
                    "Close its pull request"
                } else {
                    "Close their pull requests"
                },
                prs.iter()
                    .map(|t| format!("{}: {}", t.key, t.pr_url.clone().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join(", "),
                |p, v| p.close_prs = v,
                this,
            ));
        }
        body = body.child(checks);
    }
    if let Some(e) = &p.error {
        body = body.child(error_box(e.clone()).text_px(12.));
    }
    let ready = !p.busy && facts.is_some();
    let (w1, w2, h1, h2) = (this.clone(), this.clone(), host.to_owned(), host.to_owned());
    let (w3, busy) = (this.clone(), p.busy);
    let footer = div()
        .flex()
        .justify_end()
        .gap(px(8.))
        .child(
            Button::new("cancel-pick")
                .ghost()
                .label("Cancel")
                .on_click(move |_, _, cx| {
                    w3.update(cx, |v, cx| {
                        v.picking = None;
                        cx.notify();
                    })
                    .ok();
                }),
        )
        .child(
            Button::new("do-pick")
                .primary()
                .disabled(!ready)
                .when(busy, |b| b.child(spinner(13., gpui::white())))
                .child(sized_text(
                    window,
                    format!("Pick {}", picked.key),
                    theme::SANS,
                    13.,
                    FontWeight::NORMAL,
                ))
                .on_click(move |_, _, cx| {
                    let h = h1.clone();
                    w1.update(cx, |v, cx| v.pick(&h, cx)).ok();
                }),
        );
    Modal::new("pick", huntaway_a11y::text(format!("Pick {name}?")), close)
        .max_width(512.)
        .on_submit(move |_, cx| {
            let h = h2.clone();
            w2.update(cx, |v, cx| v.pick(&h, cx)).ok();
        })
        .footer(footer, 16.)
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(completed: bool, stopped: bool) -> PickOutcome {
        PickOutcome {
            id: "t".into(),
            key: "T-1".into(),
            stopped,
            completed,
            worktree: PickOutcomeWorktree::Removed,
            branch: PickOutcomeBranch::Kept,
            pushed_branch: PickOutcomePushedBranch::None,
            pr: PickOutcomePr::Kept,
            notes: vec![],
        }
    }

    #[test]
    fn an_outcome_reads_as_one_line() {
        assert_eq!(
            outcome_text(&outcome(true, false)),
            "completed as Not done · worktree removed · branch kept · pull request kept open"
        );
        assert!(outcome_text(&outcome(false, true)).starts_with("stopped · "));
        assert!(outcome_text(&outcome(false, false)).starts_with("left as it was · "));
    }

    #[test]
    fn a_review_is_described_as_the_cards_describe_it() {
        let d = describe(ReviewState::Running, 0, false, 1, 3);
        assert_eq!(
            (d.label.as_str(), d.headline.as_str()),
            ("reviewing 1/3", "Reviewing… 1/3")
        );
        assert!(describe(ReviewState::Running, 0, true, 0, 1).tone == Tone::Warn);
        let d = describe(ReviewState::Issues, 1, false, 0, 1);
        assert_eq!(
            (d.label.as_str(), d.headline.as_str()),
            ("1 issue", "Found 1 serious issue")
        );
        assert_eq!(
            describe(ReviewState::Passed, 0, false, 0, 1).headline,
            "No serious issues"
        );
    }
}
