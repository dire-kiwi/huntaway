//! What the task view shows of parts other tasks build: the thread (G3.2, `rust/ui/src/thread/`), the composer under
//! every tab (G3.4), the Changes and Code tabs (G4.1, G4.2: [`tab_view`], rust/ui/src/changes/ and code/), the
//! terminal and the browser (G3.6), the review (G3.5). The rest is a placeholder here, behind the function the task
//! view calls ([`super::thread_view`], [`super::composer_view`]) or the element it draws ([`tab_placeholder`],
//! [`browser_pane`]), for its task to replace.
//!
//! The composer's placeholder draws the empty composer as the React one looks with nothing typed, so the screens that
//! show it compare; it does nothing.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, prelude::*, px,
};
use huntaway_client::board::HostItem;
use huntaway_protocol::domain::Task;
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, icon};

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
) -> gpui::StyledText {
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
    gpui::StyledText::new(text).with_runs(runs)
}

/// The thread's place until G3.2's `ThreadView`: the notice an empty thread shows, over the composer.
pub struct ThreadPlaceholder {
    pub notice: Vec<(bool, &'static str)>,
    pub composer: gpui::AnyView,
    /// The task's thread (G3.2), once it has one; until then the notice.
    pub thread: Option<gpui::Entity<crate::thread::ThreadView>>,
}

impl Render for ThreadPlaceholder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(match &self.thread {
                Some(thread) => div().min_h_0().flex_1().child(thread.clone()),
                None => div().min_h_0().flex_1().child(
                    div()
                        .mx_auto()
                        .w_full()
                        .max_w(px(768.))
                        .px(px(20.))
                        .py(px(24.))
                        .child(empty_notice(self.notice.clone())),
                ),
            })
            .child(self.composer.clone())
    }
}

/// The composer's place until G3.4's: the empty composer, `placeholder` in its field.
pub struct ComposerPlaceholder {
    pub placeholder: SharedString,
    pub session: SharedString,
}

/// `pickerClass`: `h-6 rounded-md border border-line px-1 text-[11.5px] text-muted`, its value and a chevron, `width`
/// wide (a Select is as wide as its widest option: these are the React page's with the demo's options).
fn picker(label: &'static str, width: f32) -> impl IntoElement {
    // `min-w-0 max-w-40 shrink`: narrower, truncated, where the row hasn't the room (a phone).
    div()
        .flex()
        .w(px(width))
        .min_w_0()
        .flex_shrink_1()
        .overflow_hidden()
        .justify_between()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .px(px(4.))
        .text_px(11.5)
        .text_color(theme::muted())
        .child(div().min_w_0().flex_1().truncate().child(label))
        .child(icon(
            Icon::ChevronDown,
            13.,
            theme::alpha(theme::muted(), 0.6),
        ))
}

impl Render for ComposerPlaceholder {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let round = if narrow { 36. } else { 28. };
        div()
            .flex_none()
            .px(px(if narrow { 8. } else { 20. }))
            .pb(px(if narrow { 8. } else { 16. }))
            .child(
                div().mx_auto().w_full().max_w(px(768.)).child(
                    div()
                        .rounded(px(16.))
                        .border_1()
                        .border_color(theme::line_strong())
                        .bg(theme::panel_2())
                        .child(
                            div()
                                .px(px(16.))
                                .pt(px(12.))
                                .pb(px(4.))
                                .text_px(13.5)
                                .line_height(px(20.25))
                                .text_color(theme::faint())
                                .truncate()
                                .child(self.placeholder.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(12.))
                                .pb(px(8.))
                                .child(
                                    // ModeSelect: Ask.
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(4.))
                                        .h(px(24.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(theme::line())
                                        .px(px(6.))
                                        .text_px(11.5)
                                        .text_color(theme::muted())
                                        .child(icon(Icon::ShieldQuestion, 12., theme::muted()))
                                        .child(sized_text(
                                            window,
                                            "Ask",
                                            theme::SANS,
                                            11.5,
                                            FontWeight::NORMAL,
                                        ))
                                        .child(icon(Icon::ChevronDown, 11., theme::faint())),
                                )
                                .child(picker("Default model", 112.))
                                .child(picker("Default effort", 97.))
                                .when(!narrow, |d| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_px(11.)
                                            .text_color(theme::faint())
                                            .child(self.session.clone()),
                                    )
                                })
                                .child(
                                    div()
                                        .ml_auto()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .size(px(round))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon(Icon::Mic, 14., theme::faint())),
                                        )
                                        .child(
                                            div()
                                                .size(px(28.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon(Icon::Paperclip, 14., theme::faint())),
                                        )
                                        .child(
                                            div()
                                                .size(px(round))
                                                .rounded_full()
                                                .bg(theme::accent_strong())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon(Icon::ArrowUp, 15., gpui::white())),
                                        ),
                                ),
                        ),
                ),
            )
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
        _ => tab_placeholder(tab),
    }
}

/// A tab another task builds, until then: its name and which task it is.
pub fn tab_placeholder(tab: &str) -> AnyElement {
    let (what, by) = match tab {
        "changes" => ("The Changes tab", "G4.1"),
        "code" => ("The Code tab", "G4.2"),
        "terminal" => ("The terminal", "G3.6"),
        "review" => ("The review", "G3.5"),
        "brief" | "memory" | "routines" | "actions" => ("The assistant's pages", "G3.7"),
        _ if tab.starts_with("tool:") => ("A terminal tool", "G3.6"),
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

/// The task's browser beside the main area (HE-62), until G3.6 streams the page: its bar's close button and the
/// pane's empty look.
pub fn browser_pane(on_close: impl Fn(&mut Window, &mut gpui::App) + 'static) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(40.))
                .px(px(8.))
                .border_b_1()
                .border_color(theme::line())
                .child(
                    div()
                        .flex_1()
                        .h(px(28.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(theme::panel()),
                )
                .child(
                    huntaway_widgets::controls::IconButton::new("close-browser", Icon::X, 15.)
                        .title("Close the browser")
                        .on_click(move |_, w, cx| on_close(w, cx)),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .p(px(24.))
                .text_center()
                .text_px(13.)
                .text_color(theme::muted())
                .child(icon(Icon::Globe, 22., theme::faint()))
                .child("The browser's stream isn't drawn in GPUI yet (G3.6)."),
        )
        .hover(|s| s.bg(white(0.)))
        .into_any_element()
}
