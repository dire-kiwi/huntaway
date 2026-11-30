//! A task's review, the summaries of its changes, rewinding and its context (HE-141, G3.5): apps/web/src/components/
//! task/Review.tsx, Rewind.tsx and Context.tsx in GPUI, on huntaway-client's board and queries.
//!
//! - [`ReviewView`] is the task's Review tab (`ReviewSummary` with no review thread beside it): the latest review's
//!   headline, each reviewer's part, what they found, the round of fixes it's on, Review again (`tasks.review`), more
//!   rounds of fixes (`tasks.extendReview`), and what each round of fixes changed (`checkpoints.turns`, each round's
//!   diff with `checkpoints.turnDiff` once opened).
//! - [`review_dot`] is the tab's dot; [`summary::SummaryBar`] the summaries over the thread's composer;
//!   [`context::ContextPill`] the header's context pill and its dialog; [`rewind`] the rewind dialog, `/rewind`'s list
//!   of messages and the note over the composer.
//! - [`model`] is what they work out with nothing drawn, with the TypeScript's cases.
//!
//! A review thread's own view (view/ReviewThreadView.tsx) is the task view's (`task::review_thread`), with
//! [`ReviewView::beside`] and `SummaryBar::beside` (`ChangeSummaryView`'s `threadId`) in the column beside it.
//!
//! Not here: `ReviewVerdict` (the fan-out compare view's).

pub mod context;
pub mod model;
pub mod rewind;
pub mod summary;

use std::collections::{HashMap, HashSet};

use futures::StreamExt;
use gpui::{
    AnyElement, App, Context, Entity, Hsla, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_client::route::Router;
use huntaway_markdown::{LinkTarget, Markdown, Options};
use huntaway_protocol::domain::{ReviewState, ReviewerRun, Task, TaskKind};
use huntaway_protocol::rpc::checkpoints::{TurnDiff, Turns};
use huntaway_widgets::controls::Button;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use crate::code::held::Held;
use model::{Described, Tone};

/// `text-st-review`.
pub fn st_review() -> Hsla {
    theme::status(huntaway_widgets::Status::InReview).into()
}

/// `text-st-attention`.
pub fn st_attention() -> Hsla {
    theme::status(huntaway_widgets::Status::NeedsAttention).into()
}

/// `TONE_TEXT`: a card's or a reviewer's part's colour.
pub fn tone_text(tone: Tone) -> Hsla {
    match tone {
        Tone::Running => st_review(),
        Tone::Ok => alpha(tw::emerald_400(), 0.9),
        Tone::Warn => st_attention(),
        Tone::Muted => theme::faint().into(),
    }
}

/// The review tab's headline's colour.
fn headline_color(tone: Tone) -> Hsla {
    match tone {
        Tone::Running => st_review(),
        Tone::Ok => tw::emerald_300().into(),
        Tone::Warn => st_attention(),
        Tone::Muted => theme::muted().into(),
    }
}

/// The finished part's icon: ticked, a warning, or a slashed circle.
fn tone_icon(tone: Tone) -> Icon {
    match tone {
        Tone::Ok => Icon::CheckCircle2,
        Tone::Warn => Icon::AlertTriangle,
        _ => Icon::CircleSlash,
    }
}

/// The review's threads on the board, in its parts' order (`useThreads`).
pub fn threads_of<'a>(board: &'a Board, parts: &[ReviewerRun]) -> Vec<Option<&'a Task>> {
    parts
        .iter()
        .map(|p| board.tasks.get(&p.thread_id).map(|t| &*t.item))
        .collect()
}

/// The review tab's dot (`ReviewDot`): pulsing in the review's colour while it runs, the attention colour when it found
/// something to look at; nothing otherwise.
pub fn review_dot(board: &Board, task: &Task) -> Option<(Tone, String)> {
    let parts = task.review.as_ref().map(model::review_parts)?;
    let threads = threads_of(board, &parts);
    model::review_dot(task, &threads)
}

/// [`review_dot`]'s dot, drawn.
pub fn dot(tone: Tone, title: String) -> AnyElement {
    let dot = div()
        .id("review-dot")
        .flex_none()
        .size(px(6.))
        .rounded_full()
        .tooltip(huntaway_widgets::tooltip::text(title));
    match tone {
        Tone::Running => pulse(dot.bg(st_review())),
        _ => dot.bg(st_attention()).into_any_element(),
    }
}

/// `animate-pulse-dot`: from 35% to all and back every 1.4s, eased in and out (as `status::running_dot`).
pub fn pulse(el: gpui::Stateful<gpui::Div>) -> AnyElement {
    if huntaway_widgets::reduced_motion() {
        return el.into_any_element();
    }
    gpui::AnimationExt::with_animation(
        el,
        "pulse-dot",
        gpui::Animation::new(std::time::Duration::from_millis(1400)).repeat(),
        |d, t| {
            let x = if t < 0.5 { t * 2. } else { (1. - t) * 2. };
            d.opacity(0.35 + 0.65 * x * x * (3. - 2. * x))
        },
    )
    .into_any_element()
}

/// Opens a link of a review's Markdown: another page; a task or a document isn't opened from here yet.
fn open_link(target: &LinkTarget, cx: &mut App) {
    if let LinkTarget::Url(url) = target {
        huntaway_widgets::links::open_url(cx, url);
    }
}

/// Finds the task a key in a review's text names, on the board as it is when it's drawn: on the profile named before
/// it, else this profile's first (the thread's resolver, as taskRefs.ts' `resolveTaskRef` has it, simplified).
fn resolver(client: &Client, near: Option<String>) -> huntaway_markdown::ResolveTask {
    let board = client.board().clone();
    std::rc::Rc::new(move |key: &str, profile: &str| {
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
        let all: Vec<_> = b
            .tasks
            .values()
            .filter(|t| t.item.key.eq_ignore_ascii_case(key))
            .collect();
        let task = want
            .as_ref()
            .and_then(|p| all.iter().find(|t| &t.item.profile_id == p))
            .or(all.first())?;
        Some(huntaway_markdown::TaskLink {
            id: task.item.id.clone(),
            title: task.item.title.clone(),
            qualified: matches!(&profile_id, Some(Some(id)) if *id == task.item.profile_id),
        })
    })
}

/// A Markdown view kept by `key`, given the text it has now; task keys in it are linked as on `client`'s board, near
/// `profile`'s.
pub(crate) fn kept_markdown<V: 'static>(
    kept: &mut HashMap<String, Entity<Markdown>>,
    key: &str,
    text: &str,
    client: &Client,
    profile: Option<String>,
    cx: &mut Context<V>,
) -> Entity<Markdown> {
    if let Some(md) = kept.get(key) {
        if md.read(cx).source() != text {
            let text = SharedString::from(text.to_owned());
            md.update(cx, |md, cx| md.set_source(text, cx));
        }
        return md.clone();
    }
    let source = SharedString::from(text.to_owned());
    let options = Options {
        resolve_task: Some(resolver(client, profile)),
        ..Options::default()
    };
    let md = cx.new(|cx| {
        let mut md = Markdown::new(source, options, cx);
        md.on_link(|target, _, cx| open_link(target, cx));
        md
    });
    kept.insert(key.to_owned(), md.clone());
    md
}

/// A Markdown document in a box of its height as Chromium has it (to the nearest pixel), where GPUI gives its box the
/// next whole pixel and moves what's under it down a pixel; drawn again once it has been laid out.
pub(crate) fn md_block(md: &Entity<Markdown>, window: &mut Window, cx: &App) -> gpui::Div {
    match md.read(cx).laid_height() {
        Some(h) => div().h(px(h.round())).child(md.clone()),
        None => {
            window.request_animation_frame();
            div().child(md.clone())
        }
    }
}

/// The task's Review tab (Review.tsx's `ReviewSummary`): see the module.
pub struct ReviewView {
    client: Client,
    router: Option<Router>,
    host: String,
    task_id: String,
    busy: bool,
    err: Option<String>,
    extending: bool,
    turns: Option<Held<Turns>>,
    /// The rounds opened, and those whose diff has been asked for (kept for their line's stat once closed), by the
    /// round's first checkpoint.
    open: HashSet<i64>,
    diffs: HashMap<i64, Held<TurnDiff>>,
    markdowns: HashMap<String, Entity<Markdown>>,
    /// The task's profile, which the task keys in what the reviewers wrote are looked up near.
    profile: Option<String>,
    scroll: ScrollHandle,
    /// The review thread it's drawn beside (a review thread's view, `ReviewSummary`'s `threadId`): its part is marked,
    /// with no link to itself, and there's no Review thread button or rounds of fixes; nor a scroller of its own.
    beside: Option<String>,
    _follow: gpui::Task<()>,
}

impl ReviewView {
    pub fn new(
        client: Client,
        router: Option<Router>,
        host: String,
        task_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().clone();
        let follow = cx.spawn(async move |this, cx| {
            let mut changes = board.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        ReviewView {
            client,
            router,
            host,
            task_id,
            busy: false,
            err: None,
            extending: false,
            turns: None,
            open: HashSet::new(),
            diffs: HashMap::new(),
            markdowns: HashMap::new(),
            profile: None,
            scroll: ScrollHandle::new(),
            beside: None,
            _follow: follow,
        }
    }

    /// Drawn beside review thread `thread` (see `beside`).
    pub fn beside(mut self, thread: String) -> Self {
        self.beside = Some(thread);
        self
    }

    fn open_task(&self, id: &str) {
        if let Some(r) = &self.router {
            r.open_task(id, None, false);
        }
    }

    /// `tasks.review` (Review now, Review again).
    fn review_now(&mut self, cx: &mut Context<Self>) {
        self.call("tasks.review", false, cx);
    }

    /// `tasks.extendReview` (more rounds of fixes).
    fn extend(&mut self, cx: &mut Context<Self>) {
        self.call("tasks.extendReview", true, cx);
    }

    fn call(&mut self, method: &'static str, extend: bool, cx: &mut Context<Self>) {
        if extend {
            self.extending = true;
        } else {
            self.busy = true;
        }
        self.err = None;
        let (client, host) = (self.client.clone(), self.host.clone());
        let payload = json!({ "id": self.task_id });
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, method, payload).await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                v.extending = false;
                if let Err(e) = r {
                    v.err = crate::task::model::error_text(&e);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_round(
        &mut self,
        first: i64,
        from: Option<i64>,
        to: i64,
        can: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.open.remove(&first) {
            self.open.insert(first);
            if can
                && let Some(from) = from
                && !self.diffs.contains_key(&first)
            {
                let held = Held::new(
                    &self.client,
                    &self.host,
                    "checkpoints.turnDiff",
                    json!({ "task_id": self.task_id, "from": from, "to": to }),
                    QueryOptions::default(),
                    cx,
                );
                self.diffs.insert(first, held);
            }
        }
        cx.notify();
    }

    /// What a review (or a reviewer) reported: its summary and the serious issues it found (`Findings`).
    fn findings(
        &mut self,
        key: &str,
        summary: Option<&str>,
        issues: &[String],
        running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(AnyElement, Option<f32>)> {
        let mut out = vec![];
        if let Some(s) = summary.filter(|s| !s.is_empty() && !running) {
            let md = kept_markdown(
                &mut self.markdowns,
                &format!("{key}:summary"),
                s,
                &self.client,
                self.profile.clone(),
                cx,
            );
            let h = md.read(cx).laid_height();
            out.push((md_block(&md, window, cx).into_any_element(), h));
        }
        if !issues.is_empty() {
            // `space-y-1.5` between the items.
            let mut height = Some(6. * (issues.len() - 1) as f32);
            let mut ol = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_color(theme::muted());
            for (i, issue) in issues.iter().enumerate() {
                let md = kept_markdown(
                    &mut self.markdowns,
                    &format!("{key}:issue:{i}"),
                    issue,
                    &self.client,
                    self.profile.clone(),
                    cx,
                );
                height = height.zip(md.read(cx).laid_height()).map(|(a, b)| a + b);
                ol = ol.child(list_item(
                    i + 1,
                    md_block(&md, window, cx).into_any_element(),
                ));
            }
            out.push((ol.into_any_element(), height));
        }
        out
    }

    /// One reviewer's part of a review with several (`ReviewerPart`).
    fn reviewer_part(
        &mut self,
        part: &ReviewerRun,
        thread: Option<&Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = model::describe_part(part, thread);
        let running = part.state == ReviewState::Running;
        let label = if part.label.is_empty() {
            "Reviewer".to_owned()
        } else {
            part.label.clone()
        };
        let id = part.thread_id.clone();
        let current = self.beside.as_deref() == Some(part.thread_id.as_str());
        let this = cx.entity().downgrade();
        let head = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(if running {
                spinner(11., st_review())
            } else {
                icon(tone_icon(d.tone), 11., tone_text(d.tone)).into_any_element()
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .medium()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(label)),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(tone_text(d.tone))
                    .child(huntaway_a11y::text(d.label)),
            )
            .when(!current, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("part-thread-{id}")))
                        .ml_auto()
                        .flex_none()
                        .text_color(theme::faint())
                        .hover(|s| s.text_color(theme::fg()))
                        .tooltip(huntaway_widgets::tooltip::text(
                            "Open this reviewer's thread",
                        ))
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |v, _| v.open_task(&id));
                        })
                        .child(icon(Icon::MessageSquareText, 12., theme::faint())),
                )
            });
        let key = format!("part:{}", part.thread_id);
        let findings = self.findings(
            &key,
            part.summary.as_deref(),
            &part.issues,
            running,
            window,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(if current {
                alpha(st_review(), 0.4)
            } else {
                theme::line().into()
            })
            .p(px(10.))
            .child(head)
            .children(findings.into_iter().map(|(el, _)| el))
            .into_any_element()
    }

    /// What each round of fixes changed (`FixRounds`).
    fn fix_rounds(&mut self, task: &Task, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !model::has_turns(task) {
            return None;
        }
        if self.turns.is_none() {
            self.turns = Some(Held::new(
                &self.client,
                &self.host,
                "checkpoints.turns",
                json!({ "task_id": self.task_id }),
                QueryOptions::default(),
                cx,
            ));
        }
        let turns = self.turns.as_ref()?.value()?;
        let list = match &*turns {
            Turns::Available(t) => &t.turns,
            Turns::NotAvailable(t) => &t.turns,
        };
        let rounds = model::fix_rounds(list);
        if rounds.is_empty() {
            return None;
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .border_t_1()
            .border_color(theme::line())
            .pt(px(12.))
            .child(
                div()
                    .text_px(11.5)
                    .medium()
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("What each round of fixes changed")),
            );
        for r in rounds {
            col = col.child(self.fix_round(&r, cx));
        }
        Some(col.into_any_element())
    }

    fn fix_round(&mut self, r: &model::Round, cx: &mut Context<Self>) -> AnyElement {
        let first = r.first.n;
        let open = self.open.contains(&first);
        let from = r.first.before_n;
        let can = from.is_some() && r.first.diff && r.last.diff;
        let diff = self.diffs.get(&first).map(Held::loaded);
        let stat = match &diff {
            Some(huntaway_widgets::loading::Loaded::Done(d)) => {
                let mut last = r.last.clone();
                last.stats = Some(d.stats.clone());
                model::turn_stat(&last)
            }
            _ if r.turns == 1 => model::turn_stat(&r.last),
            _ => format!("{} turns", r.turns),
        };
        let stat = if r.last.stale {
            format!("{stat} · rewound")
        } else {
            stat
        };
        let to = r.last.n;
        let this = cx.entity().downgrade();
        let button = div()
            .id(SharedString::from(format!("round-{first}")))
            .flex()
            .w_full()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(6.))
            .when(can, |d| d.hover(|s| s.bg(white(0.03))))
            .when(!can, |d| {
                d.tooltip(huntaway_widgets::tooltip::text(
                    "There are no checkpoints from around this round",
                ))
            })
            .on_click(move |_, _, cx| {
                if can {
                    let _ = this.update(cx, |v, cx| v.toggle_round(first, from, to, can, cx));
                }
            })
            .child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                12.,
                theme::faint(),
            ))
            .child(
                div()
                    .flex_none()
                    .medium()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(format!("Round {}", r.round))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(stat)),
            )
            .child(
                div()
                    .flex_none()
                    .text_px(11.)
                    .text_color(theme::faint())
                    .child(crate::automations::text::locale_string(&r.last.at)),
            );
        let body = open.then(|| {
            let inner: AnyElement = match diff {
                None | Some(huntaway_widgets::loading::Loaded::Waiting) => {
                    spinner(12., theme::faint())
                }
                Some(huntaway_widgets::loading::Loaded::Failed(e)) => div()
                    .text_px(11.5)
                    .text_color(tw::red_300())
                    .child(e)
                    .into_any_element(),
                Some(huntaway_widgets::loading::Loaded::Done(d)) => {
                    let mut col = div().flex().flex_col();
                    if !d.excluded.is_empty() {
                        let n = d.excluded.len();
                        col = col.child(
                            div()
                                .id("excluded")
                                .mb(px(6.))
                                .text_px(11.5)
                                .text_color(theme::faint())
                                .tooltip(huntaway_widgets::tooltip::text(d.excluded.join("\n")))
                                .child(huntaway_a11y::text(format!(
                                    "Left out: {n} file{} git brought in (a merge, pull or rebase).",
                                    if n == 1 { "" } else { "s" }
                                ))),
                        );
                    }
                    col = col.child(if d.too_large {
                        div()
                            .text_px(11.5)
                            .text_color(tw::amber_300())
                            .child(huntaway_a11y::text("The diff is too big to show here: see the Changes tab's Turns."))
                            .into_any_element()
                    } else {
                        patch_box(&d.patch, "No changes in this round")
                    });
                    col.into_any_element()
                }
            };
            div().px(px(10.)).pb(px(10.)).child(inner)
        });
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .child(button)
            .children(body)
            .into_any_element()
    }
}

/// A numbered item of a list (`<ol className="list-decimal pl-4"><li>`): the number outside its 16px of padding.
/// Boxes stacked 10px apart as Chromium places them: each starts where the fractional heights above it add up to,
/// snapped to the nearest pixel (where GPUI rounds each box's own height). Once a box's height isn't known, the rest
/// are left as GPUI lays them out.
#[derive(Default)]
struct Snap {
    y: f32,
    placed: f32,
    lost: bool,
    started: bool,
}

impl Snap {
    /// The height to give a box of Chromium's height `h` (None: not known).
    fn take(&mut self, h: Option<f32>) -> Option<f32> {
        if self.started {
            self.y += 10.;
            self.placed += 10.;
        }
        self.started = true;
        let h = h.filter(|_| !self.lost);
        let Some(h) = h else {
            self.lost();
            return None;
        };
        let top = self.placed;
        self.y += h;
        self.placed = (self.y + 0.001).round();
        Some(self.placed - top)
    }

    fn lost(&mut self) {
        self.lost = true;
    }
}

/// The number takes no height (an outside marker): on the first line of the Markdown's 22.4px lines.
fn list_item(n: usize, body: AnyElement) -> AnyElement {
    div()
        .relative()
        .pl(px(16.))
        .child(body)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(16.))
                .flex()
                .justify_end()
                .pr(px(3.5))
                .text_px(12.5)
                .line_height(px(22.4))
                .child(huntaway_a11y::text(format!("{n}."))),
        )
        .into_any_element()
}

/// A patch shown as the Changes tab shows one, for elsewhere (git/Patches.tsx's `PatchBox`): each file's header and its
/// lines, unified.
pub fn patch_box(patch: &str, empty: &str) -> AnyElement {
    let files = crate::changes::diffs::parse_diff(patch);
    let mut col = div()
        .id("patch-box")
        .max_h(px(480.))
        .overflow_y_scroll()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::bg())
        .py(px(6.))
        .font_family(theme::MONO)
        .text_px(12.)
        .line_height(px(18.));
    if files.is_empty() {
        return col
            .child(
                div()
                    .px(px(6.))
                    .text_color(theme::faint())
                    .child(empty.to_owned()),
            )
            .into_any_element();
    }
    for f in files {
        let label = match (&f.old_path, &f.new_path) {
            (Some(a), Some(b)) if a != b => format!("{a} → {b}"),
            (None, _) => format!("{} (new)", f.path),
            (_, None) => format!("{} (deleted)", f.path),
            _ => f.path.clone(),
        };
        col = col.child(
            div()
                .flex()
                .gap(px(8.))
                .border_y_1()
                .border_color(theme::line())
                .bg(theme::panel_2())
                .px(px(6.))
                .child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("▼")),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(label)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(tw::emerald_400())
                        .child(huntaway_a11y::text(format!("+{}", f.adds))),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(format!("−{}", f.dels))),
                ),
        );
        for h in &f.hunks {
            col = col.child(
                div()
                    .px(px(6.))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!("{}{}", h.header(), h.heading))),
            );
            for l in &h.lines {
                let (fg, bg): (Hsla, Hsla) = match l.kind {
                    '+' => (tw::emerald_300().into(), alpha(tw::emerald_500(), 0.1)),
                    '-' => (tw::red_300().into(), alpha(tw::red_500(), 0.1)),
                    _ => (theme::muted().into(), gpui::transparent_black()),
                };
                col = col.child(
                    div()
                        .px(px(6.))
                        .whitespace_nowrap()
                        .text_color(fg)
                        .bg(bg)
                        .child(huntaway_a11y::text(format!("{}{}", l.kind, l.text))),
                );
            }
        }
    }
    col.into_any_element()
}

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().get();
        let Some(task) = board.tasks.get(&self.task_id).map(|t| t.item.clone()) else {
            return div().into_any_element();
        };
        let rounds = review_rounds(&board, &task);
        self.profile = Some(task.profile_id.clone());
        let r = task.review.clone();
        let parts = r.as_ref().map(model::review_parts).unwrap_or_default();
        let threads: Vec<Option<Task>> = threads_of(&board, &parts)
            .into_iter()
            .map(|t| t.cloned())
            .collect();
        let thread_refs: Vec<Option<&Task>> = threads.iter().map(Option::as_ref).collect();
        let d: Option<Described> = r.as_ref().map(|r| model::describe_review(r, &thread_refs));

        let mut col = div().flex().flex_col().gap(px(10.)).text_px(12.5);
        // Where Chromium has each box (`space-y-2.5` of fractional lines), so each starts on the pixel it paints on.
        let mut snap = Snap::default();
        match (&r, &d) {
            (Some(r), Some(d)) => {
                let running = r.state == ReviewState::Running;
                col = col.child(
                    div()
                        .h(px(snap.take(Some(18.75)).unwrap_or(19.)))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(headline_color(d.tone))
                        .child(if running {
                            spinner(12., headline_color(d.tone))
                        } else {
                            icon(Icon::ScanSearch, 12., headline_color(d.tone)).into_any_element()
                        })
                        .child(div().child(huntaway_a11y::text(d.headline.clone())))
                        .when_some(r.head.clone(), |el, head| {
                            el.child(
                                div()
                                    .ml_auto()
                                    .mono()
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(head.chars().take(7).collect::<String>()),
                            )
                        }),
                );
                if parts.len() > 1 {
                    // Boxed parts of their own heights: what follows is laid out as GPUI does.
                    snap.lost();
                    for (p, t) in parts.iter().zip(threads.iter()) {
                        let part = self.reviewer_part(p, t.as_ref(), window, cx);
                        col = col.child(part);
                    }
                } else {
                    let f = self.findings(
                        "review",
                        r.summary.as_deref(),
                        &r.issues,
                        running,
                        window,
                        cx,
                    );
                    for (el, h) in f {
                        col = col.child(match snap.take(h) {
                            Some(h) => div().h(px(h)).child(el).into_any_element(),
                            None => el,
                        });
                    }
                }
                if r.state == ReviewState::Issues && r.fixes > 0 {
                    let of = rounds
                        .map(|n| format!(" of {}", model::rounds_of(r, n)))
                        .unwrap_or_default();
                    col = col.child(
                        div()
                            .when_some(snap.take(Some(17.25)), |d, h| d.h(px(h)))
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!(
                                "Sent to the agent to fix (round {}{of}).",
                                r.fixes
                            ))),
                    );
                }
            }
            _ => {
                col = col.child(div().text_color(theme::muted()).child(huntaway_a11y::text(
                    "Not reviewed yet. The task's changes are reviewed when its agent finishes.",
                )));
            }
        }
        // The buttons.
        let mut buttons = div().flex().flex_wrap().gap(px(8.)).pt(px(4.));
        let this = cx.entity().downgrade();
        if let Some(r) = &r
            && parts.len() == 1
            && self.beside.is_none()
        {
            let id = r.thread_id.clone();
            let this = this.clone();
            buttons = buttons.child(
                Button::new("review-thread")
                    .small()
                    .ghost()
                    .icon(Icon::MessageSquareText, 12.)
                    .label("Review thread")
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |v, _| v.open_task(&id));
                    }),
            );
        }
        if r.as_ref().is_none_or(|r| r.state != ReviewState::Running) && task.kind == TaskKind::Task
        {
            let this = this.clone();
            let b = Button::new("review-now")
                .small()
                .disabled(self.busy || task.running)
                .label(if r.is_some() {
                    "Review again"
                } else {
                    "Review now"
                })
                .when(task.running, |b| b.title("Wait for the agent to finish"))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |v, cx| v.review_now(cx));
                });
            buttons = buttons.child(if self.busy {
                b.child(spinner(12., theme::fg()))
            } else {
                b.icon(Icon::ScanSearch, 12.)
            });
        }
        if let Some((more, title)) = model::more_fix_rounds(&task, rounds) {
            let this = this.clone();
            let b = Button::new("more-rounds")
                .small()
                .disabled(self.extending)
                .title(title)
                .label(model::more_rounds_label(more))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |v, cx| v.extend(cx));
                });
            buttons = buttons.child(if self.extending {
                b.child(spinner(12., theme::fg()))
            } else {
                b.icon(Icon::RotateCw, 12.)
            });
        }
        col = col.child(buttons);
        if let Some(e) = &self.err {
            col = col.child(error_line(e.clone()));
        }
        if task.kind == TaskKind::Task
            && self.beside.is_none()
            && let Some(rounds) = self.fix_rounds(&task, cx)
        {
            col = col.child(rounds);
        }
        if self.beside.is_some() {
            return col.into_any_element();
        }
        div()
            .id("review-tab")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(16.))
            .child(col)
            .into_any_element()
    }
}

/// The rounds of fixes the task's project gives a review.
fn review_rounds(board: &Board, task: &Task) -> Option<i64> {
    let pid = task.project_id.as_deref()?;
    board
        .projects
        .iter()
        .find(|p| p.item.id == pid)
        .map(|p| p.item.review_rounds)
}

/// [`more_fix_rounds`]'s call: whether it's under way, and why it failed.
#[derive(Default)]
struct Extending {
    busy: bool,
    err: Option<String>,
}

/// A task whose review still found serious issues after its rounds of fixes (`MoreFixRounds`, in the Status section of a
/// task that needs attention): a button that sends them to its agent and gives it as many rounds again
/// (`tasks.extendReview`). None otherwise.
pub fn more_fix_rounds(
    client: &Client,
    task: &huntaway_client::board::HostItem<Task>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let board = client.board().get();
    let (more, title) = model::more_fix_rounds(task, review_rounds(&board, task))?;
    let state = window.use_keyed_state(
        SharedString::from(format!("extend-review:{}:{}", task.host_id, task.id)),
        cx,
        |_, _| Extending::default(),
    );
    let (busy, err) = {
        let s = state.read(cx);
        (s.busy, s.err.clone())
    };
    let (client, host, id) = (client.clone(), task.host_id.to_string(), task.id.clone());
    let b = Button::new("more-fix-rounds")
        .small()
        .disabled(busy)
        .title(title)
        .label(model::more_rounds_label(more))
        .on_click(move |_, _, cx| {
            state.update(cx, |s, cx| {
                s.busy = true;
                s.err = None;
                cx.notify();
            });
            let (client, host, state) = (client.clone(), host.clone(), state.clone());
            let payload = json!({ "id": id });
            cx.spawn(async move |cx| {
                let r = client.mutate(&host, "tasks.extendReview", payload).await;
                state.update(cx, |s, cx| {
                    s.busy = false;
                    s.err = r.err().and_then(|e| crate::task::model::error_text(&e));
                    cx.notify();
                });
            })
            .detach();
        });
    Some(
        div()
            .mt(px(8.))
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(if busy {
                b.child(spinner(12., theme::fg()))
            } else {
                b.icon(Icon::RotateCw, 12.)
            })
            .when_some(err, |d, e| d.child(div().w_full().child(error_line(e))))
            .into_any_element(),
    )
}

/// `rounded bg-red-500/10 p-2 text-[11.5px] whitespace-pre-wrap text-red-300`.
pub fn error_line(text: String) -> AnyElement {
    div()
        .rounded(px(4.))
        .bg(alpha(tw::red_500(), 0.1))
        .p(px(8.))
        .text_px(11.5)
        .text_color(tw::red_300())
        .child(huntaway_a11y::text(text))
        .into_any_element()
}
