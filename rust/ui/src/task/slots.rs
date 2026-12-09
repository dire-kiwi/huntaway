//! What the task view shows of parts other tasks build: the thread (G3.2, `rust/ui/src/thread/`), the composer under
//! every tab (G3.4), the Changes and Code tabs (G4.1, G4.2: [`tab_view`], rust/ui/src/changes/ and code/), the
//! review (G3.5). (The terminal, the browser and the desktop view, G3.6, are `terminal.rs`, `crate::browser` and
//! `crate::desktop`.) The rest is a placeholder here, behind the function the task view calls
//! ([`super::thread_view`]; [`super::composer_view`] is rust/ui/src/composer/'s) or the element it draws
//! ([`tab_placeholder`]), for its task to replace.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::HostItem;
use huntaway_protocol::domain::Task;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;

/// The empty thread's notice (TabContent.tsx's `NOT_STARTED` and the others), for a thread with nothing in it yet.
pub fn empty_notice(text: Vec<(bool, &'static str)>) -> impl IntoElement {
    div()
        .rounded(px(12.))
        .border_1()
        .border_dashed()
        .border_color(theme::line())
        .p(px(24.))
        .text_center()
        .text_px(13.)
        .line_height(px(19.5))
        .text_color(theme::muted())
        .child(runs(&text, theme::muted(), theme::fg()))
}

/// A paragraph in the sans, its `(strong, text)` parts in `color` or `strong` (`<span className="text-fg">`).
fn runs(
    parts: &[(bool, &str)],
    color: impl Into<gpui::Hsla>,
    strong: impl Into<gpui::Hsla>,
) -> huntaway_a11y::Semantic {
    let (color, strong) = (color.into(), strong.into());
    let text: String = parts.iter().map(|(_, t)| *t).collect();
    let runs = parts
        .iter()
        .map(|(s, t)| gpui::TextRun {
            len: t.len(),
            font: gpui::font(theme::SANS),
            color: if *s { strong } else { color },
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    huntaway_a11y::styled(gpui::StyledText::new(text).with_runs(runs))
}

/// The thread's place until G3.2's `ThreadView`: the notice an empty thread shows, over the composer.
pub struct ThreadPlaceholder {
    pub notice: Vec<(bool, &'static str)>,
    pub composer: gpui::AnyView,
    /// The task's thread (G3.2), once it has one; until then the notice.
    pub thread: Option<gpui::Entity<crate::thread::ThreadView>>,
    /// G3.5: the summaries of the task's changes, folded over the composer (`SummaryBar`), and whether the task has
    /// the board's reviews (its Review tab: the task view sets it each frame).
    pub summaries: gpui::Entity<crate::review::summary::SummaryBar>,
    pub reviews: bool,
    /// What the agent left going, and the servers its processes listen on (`BackgroundBanner`).
    pub background: Option<gpui::Entity<crate::thread::background::BackgroundBanner>>,
}

impl Render for ThreadPlaceholder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let task = self
            .thread
            .as_ref()
            .and_then(|t| t.read(cx).task().cloned());
        let summaries = task
            .filter(|t| crate::review::summary::SummaryBar::shows(t, self.reviews))
            .map(|_| self.summaries.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(match &self.thread {
                Some(thread) if !thread.read(cx).is_empty() => div()
                    .min_h_0()
                    .flex_1()
                    .child(thread.clone())
                    .into_any_element(),
                // Nothing in it yet: the notice (Thread.tsx's `empty`, in its loaded thread).
                _ => div()
                    .min_h_0()
                    .flex_1()
                    .child(
                        div()
                            .mx_auto()
                            .w_full()
                            .max_w(px(768.))
                            .px(px(if narrow { 12. } else { 20. }))
                            .py(px(if narrow { 16. } else { 24. }))
                            .child(empty_notice(self.notice.clone())),
                    )
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                            .key("thread")
                            .attr("data-thread", "items"),
                    )
                    .into_any_element(),
            })
            .children(summaries)
            .children(self.background.clone())
            .child(self.composer.clone())
    }
}

thread_local! {
    /// The tab a task opens on, asked by the page (rust/web's `?page=task&tab=…`, for comparing a tab's screen).
    static ASKED_TAB: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Opens the next task on `tab` rather than on the one it would (once).
pub fn ask_tab(tab: Option<String>) {
    ASKED_TAB.with(|t| *t.borrow_mut() = tab);
}

/// The tab asked for, taken.
pub(super) fn asked_tab() -> Option<String> {
    ASKED_TAB.with(|t| t.borrow_mut().take())
}

/// The content of a tab that isn't the thread or the details: the Changes tab (G4.1) and the Code tab (G4.2), kept
/// while they're shown (`use_keyed_state`: left and come back to, they're made again, and where they were is kept by
/// code::state), else [`tab_placeholder`].
pub(super) fn tab_view(
    view: &mut super::TaskView,
    tab: &str,
    task: &HostItem<Task>,
    window: &mut Window,
    cx: &mut Context<super::TaskView>,
) -> AnyElement {
    let (host, id) = (task.host_id.to_string(), task.item.id.clone());
    let key = format!("{host}:{id}");
    match tab {
        "changes" => {
            let (client, store) = (view.client.clone(), view.store.clone());
            let me = cx.entity().downgrade();
            let changes = window.use_keyed_state(
                SharedString::from(format!("changes:{key}")),
                cx,
                move |window, cx| {
                    // A file opened from here goes to the Code tab.
                    let to_code = std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                        me.update(cx, |v, cx| v.select_tab("code".into(), cx)).ok();
                    });
                    crate::changes::ChangesView::new(client, store, host, id, to_code, window, cx)
                },
            );
            let facts = crate::changes::TaskFacts {
                running: task.item.running,
                steerable: task.item.steerable,
                queued: task.item.queued_message.is_some(),
            };
            changes.update(cx, |c, _| c.set_facts(facts));
            changes.into_any_element()
        }
        "code" => {
            let (client, store) = (view.client.clone(), view.store.clone());
            window
                .use_keyed_state(
                    SharedString::from(format!("code:{key}")),
                    cx,
                    move |window, cx| {
                        crate::code::CodeView::new(client, store, host, id, window, cx)
                    },
                )
                .into_any_element()
        }
        // G3.7: the assistant's memory, brief, routines and action log.
        "memory" | "brief" | "routines" | "actions" => {
            let me = cx.entity().downgrade();
            let to_thread = std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                me.update(cx, |v, cx| v.select_tab("thread".into(), cx))
                    .ok();
            });
            let (client, router, store) =
                (view.client.clone(), view.router.clone(), view.store.clone());
            crate::assistant::tab_view(
                tab,
                &client,
                router.as_ref(),
                store.as_ref(),
                task,
                to_thread,
                window,
                cx,
            )
            .unwrap_or_else(|| tab_placeholder(tab))
        }
        // G3.5: the review (TabContent.tsx's `<div className="h-full overflow-y-auto p-4"><ReviewSummary/>`).
        "review" => {
            let (client, router) = (view.client.clone(), view.router.clone());
            window
                .use_keyed_state(
                    SharedString::from(format!("review:{key}")),
                    cx,
                    move |_, cx| crate::review::ReviewView::new(client, router, host, id, cx),
                )
                .into_any_element()
        }
        // R7.2/G3.5: a label's document.
        "plan" | "artifact" | "diagram" => {
            let label = match tab {
                "plan" => huntaway_protocol::contracts::DocumentLabel::Plan,
                "artifact" => huntaway_protocol::contracts::DocumentLabel::Artifact,
                _ => huntaway_protocol::contracts::DocumentLabel::Diagram,
            };
            let client = view.client.clone();
            let me = cx.entity().downgrade();
            let item = task.item.clone();
            window
                .use_keyed_state(
                    SharedString::from(format!("doc:{key}:{tab}")),
                    cx,
                    move |window, cx| {
                        let to_thread =
                            std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                                me.update(cx, |v, cx| v.select_tab("thread".into(), cx))
                                    .ok();
                            });
                        crate::documents::DocumentView::new(
                            client, host, &item, label, to_thread, window, cx,
                        )
                    },
                )
                .into_any_element()
        }
        // G5.3: a workflow's tab, its steps' output.
        t if t.starts_with("wf:") => crate::workflows::run::tab_view(
            &view.client,
            view.router.as_ref(),
            task,
            &t[3..],
            window,
            cx,
        ),
        _ => tab_placeholder(tab),
    }
}

/// A tab another task builds, until then: its name and which task it is.
pub fn tab_placeholder(tab: &str) -> AnyElement {
    let (what, by) = match tab {
        "changes" => ("The Changes tab", "G4.1"),
        "code" => ("The Code tab", "G4.2"),
        "brief" | "memory" | "routines" | "actions" => ("The assistant's pages", "G3.7"),
        _ => ("This tab", "a later task"),
    };
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(32.))
        .child(
            huntaway_widgets::loading::not_yet(format!("{what} isn't drawn in GPUI yet ({by})."))
                .max_w(px(420.)),
        )
        .into_any_element()
}
