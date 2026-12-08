//! The thread's cards (HE-141, G3.3): what apps/web/src/components/task/thread draws for a thread's requests and the
//! replies that aren't text, and how each is answered (the RPCs the React cards call):
//!
//! - [`prompts`]: requestCards.tsx and items.tsx' prompts: a tool call asked about (`PermissionCard`: Allow, Always allow,
//!   Deny, with the call's input), Claude's questions (`AskCard`: options, several picks, an answer of one's own, keys
//!   1–9), a plan (`PlanCard`: Approve into a mode, or Keep planning with feedback), the board's own approvals (a
//!   project's change or creation, a task's deletion, an automation, a workflow) and a Space's sign-ins
//!   (`SignInsCard`), all answered with `permissions.answer`.
//! - [`questions`]: the board's own questions (`BoardQuestionCard`, `threads.answerQuestion`), a connection card
//!   (`threads.checkConnection`, `threads.skipConnection`) and a quiz question (`QuizCard`).
//! - [`suggestions`]: the assistant's suggestions (`SuggestionsCard`, `threads.actOnSuggestion`).
//! - [`a2ui`]: an interactive reply's `<a2ui>` blocks, drawn from the thread's `ThreadSurfaces` (huntaway-a2ui) with the
//!   basic catalog's components, a click sent to the agent as the user's message (`tasks.send`).
//! - [`html`]: an agent's HTML page, in a frame (crate::frames) as tall as the page says it is.
//! - [`unsaved`]: whether a card holds a draft that closing the task's side panel would lose.
//!
//! What each card keeps between frames (what's typed and picked, what's on its way, why it failed) is [`Cards`], the
//! thread view's.

mod a2ui;
mod drafts;
mod html;
mod prompts;
mod questions;
mod suggestions;
mod unsaved;

pub(super) use questions::QuizSummary;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, Hsla, IntoElement, ParentElement,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_markdown::select::text as selectable;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, Status, icon};
use serde_json::{Value, json};

use super::ThreadView;
use super::model::Row;
use crate::frames::{FrameEvent, FrameScope};

pub(super) use a2ui::A2ui;
pub(super) use html::Pages;

/// What the cards keep between frames, by each card's key.
pub(in crate::thread) struct Cards {
    /// The thread's frames (its HTML pages).
    pub frames: Rc<FrameScope>,
    /// The frame of a page shown full screen, over the thread.
    pub full_frames: Rc<FrameScope>,
    /// A card's call on its way, and which of its buttons made it.
    busy: HashMap<String, String>,
    /// Why a card's last call failed.
    errors: HashMap<String, String>,
    /// Claude's questions: what's picked in each, and which is current.
    asks: HashMap<String, prompts::AskDraft>,
    /// A board question's or a quiz's picks, a sign-ins card's sites.
    picks: HashMap<String, Vec<String>>,
    /// The cards' text fields, by card and field.
    inputs: HashMap<String, Entity<TextInput>>,
    /// Plans: shown or not, the feedback being written, the mode picked.
    plans: HashMap<String, prompts::PlanState>,
    /// Approvals opened to their detail; a delete asked to be confirmed.
    opened: HashSet<String>,
    /// What a connection's Check again found.
    checked: HashMap<String, Value>,
    /// The move a suggestion's row asks about first.
    move_ask: Option<suggestions::MoveAsk>,
    /// The connection card whose Set up dialog is open, and the Google card in it.
    setup: Option<(String, Entity<crate::settings::assistant::GoogleSetup>)>,
    /// The thread's interactive replies.
    pub a2ui: A2ui,
    /// The thread's HTML pages.
    pub pages: Pages,
    /// A quiz's subject's record (`learning.subject`), by the subject: the marks its cards show.
    records: HashMap<String, huntaway_client::query::Query>,
    /// What each quiz card's box held when its draft was last kept (`ia.quiz.draft.<question>`).
    drafted: HashMap<String, String>,
    _follows: Vec<gpui::Task<()>>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Cards {
    pub fn new(cx: &App) -> (Self, UnboundedReceiver<(SharedString, FrameEvent)>) {
        let (tx, events) = futures::channel::mpsc::unbounded();
        let frames = FrameScope::sending(cx, tx.clone());
        let full = FrameScope::sending(cx, tx);
        (
            Cards {
                frames,
                full_frames: full,
                busy: HashMap::new(),
                errors: HashMap::new(),
                asks: HashMap::new(),
                picks: HashMap::new(),
                inputs: HashMap::new(),
                plans: HashMap::new(),
                opened: HashSet::new(),
                checked: HashMap::new(),
                setup: None,
                move_ask: None,
                a2ui: A2ui::default(),
                pages: Pages::default(),
                records: HashMap::new(),
                drafted: HashMap::new(),
                _follows: Vec::new(),
                _subscriptions: Vec::new(),
            },
            events,
        )
    }
}

/// Text of `size` px on a line of `line` px.
fn t(size: f32, line: f32) -> Div {
    div().text_size(px(size)).line_height(px(line))
}

fn id(s: impl Into<SharedString>) -> ElementId {
    ElementId::Name(s.into())
}

/// `text-st-attention`.
fn attention() -> Hsla {
    theme::status(Status::NeedsAttention).into()
}

/// requestCards.tsx' `Frame`: `rounded-lg border p-3`, waiting `border-line border-l-[3px] border-l-st-attention
/// bg-panel`, else `border-line bg-panel/60`.
fn frame(pending: bool) -> Frame {
    let inner = div().p(px(12.)).border_color(theme::line());
    let inner = if pending {
        // GPUI draws a box's border in one colour: the wide left one is the box behind showing through.
        inner
            .rounded_l(px(5.))
            .rounded_r(px(8.))
            .border_t_1()
            .border_r_1()
            .border_b_1()
            .pl(px(12.))
            .bg(theme::panel())
    } else {
        inner
            .rounded(px(8.))
            .border_1()
            .bg(alpha(theme::panel(), 0.6))
    };
    Frame {
        pending,
        inner,
        label: None,
    }
}

/// [`frame`]'s box: its children go in the inner box.
#[derive(IntoElement)]
struct Frame {
    pending: bool,
    inner: Div,
    /// Its name, as requestCards.tsx' `Frame` (a `group` with this `aria-label`) has it.
    label: Option<SharedString>,
}

impl Frame {
    fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
}

impl ParentElement for Frame {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.inner.extend(elements)
    }
}

impl Styled for Frame {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        self.inner.style()
    }
}

impl RenderOnce for Frame {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let mut node = huntaway_a11y::Node::new(huntaway_a11y::Role::Group);
        if let Some(label) = self.label {
            node = node.name(label);
        }
        if self.pending {
            div()
                .rounded(px(8.))
                .bg(attention())
                .pl(px(3.))
                .child(self.inner)
                .a11y(node)
                .into_any_element()
        } else {
            self.inner.a11y(node).into_any_element()
        }
    }
}

/// items.tsx' prompt cards' box: `rounded-lg border p-3`, waiting `border-st-attention/50 bg-st-attention/[0.06]`
/// (or red for a deletion), else `border-line bg-panel/60`.
fn tinted(pending: bool, danger: bool) -> Div {
    let d = div().rounded(px(8.)).border_1().p(px(12.));
    match (pending, danger) {
        (true, false) => d
            .border_color(alpha(attention(), 0.5))
            .bg(alpha(attention(), 0.06)),
        (true, true) => d
            .border_color(alpha(tw::red_500(), 0.4))
            .bg(alpha(tw::red_500(), 0.05)),
        _ => d.border_color(theme::line()).bg(alpha(theme::panel(), 0.6)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Good,
    Bad,
    Plain,
}

/// requestCards.tsx' `Outcome`: what became of a card, at the end of its header.
fn outcome(tone: Tone, text: impl Into<SharedString>) -> AnyElement {
    let (bg, fg): (Hsla, Hsla) = match tone {
        Tone::Good => (alpha(tw::emerald_500(), 0.1), tw::emerald_300().into()),
        Tone::Bad => (alpha(tw::red_500(), 0.1), tw::red_300().into()),
        Tone::Plain => (white(0.05), theme::faint().into()),
    };
    t(11., 16.5)
        .ml_auto()
        .flex_none()
        .rounded(px(4.))
        .px(px(6.))
        .py(px(2.))
        .bg(bg)
        .text_color(fg)
        .child(huntaway_a11y::text(text))
        .into_any_element()
}

/// A card's header line: `flex items-center gap-2 text-[12px] text-faint`, its icon lit while it waits.
fn header(ico: Icon, lit: bool) -> Div {
    t(12., 18.)
        .flex()
        .items_center()
        .gap(px(8.))
        .text_color(theme::faint())
        .child(icon(
            ico,
            14.,
            if lit {
                attention()
            } else {
                theme::faint().into()
            },
        ))
}

/// A muted block of what was answered: `rounded-md border-l-2 border-line-strong bg-white/[0.03] px-3 py-1.5
/// text-[13px] whitespace-pre-wrap text-muted`.
fn given(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Div {
    t(13., 19.5)
        .rounded(px(6.))
        .border_l_2()
        .border_color(theme::line_strong())
        .bg(white(0.03))
        .px(px(12.))
        .py(px(6.))
        .text_color(theme::muted())
        .child(selectable(id, text))
}

/// An error under a card's buttons: `text-xs text-red-400`.
fn error_line(text: &str) -> AnyElement {
    div()
        .text_tw_xs()
        .text_color(tw::red_400())
        .child(huntaway_a11y::text(text.to_owned()))
        .into_any_element()
}

/// An option as a question's card shows it.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    label: String,
    description: Option<String>,
    preview: Option<String>,
}

/// requestCards.tsx' `Choice`: a numbered row (its number its key while keys pick in it), ticked when picked; not
/// clickable once the question's answered (`on_pick` none).
#[allow(clippy::too_many_arguments)]
fn choice(
    key: SharedString,
    option: &Asked,
    n: usize,
    picked: bool,
    multi: bool,
    keys: bool,
    disabled: bool,
    on_pick: OnPick,
) -> AnyElement {
    let clickable = on_pick.is_some() && !disabled;
    let mark = div()
        .mt(px(1.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(18.))
        .min_w(px(18.))
        .border_1()
        .mono()
        .text_size(px(11.))
        .line_height(px(16.5))
        .map(|d| {
            if multi {
                d.rounded(px(4.))
            } else {
                d.rounded_full()
            }
        })
        .map(|d| {
            if picked {
                d.border_color(theme::accent())
                    .bg(theme::accent())
                    .text_color(gpui::white())
                    .child(icon(Icon::Check, 11., gpui::white()))
            } else {
                d.border_color(theme::line_strong())
                    .text_color(theme::faint())
                    .when(keys && n <= 9, |d| {
                        d.child(huntaway_a11y::text(n.to_string()))
                    })
            }
        });
    let described = option
        .description
        .as_ref()
        .filter(|d| **d != option.label)
        .cloned();
    div()
        .id(id(key))
        .flex()
        .w_full()
        .items_start()
        .gap(px(10.))
        .rounded(px(6.))
        .border_1()
        .px(px(10.))
        .py(px(6.))
        .text_size(px(13.))
        .line_height(px(19.5))
        .map(|d| {
            if picked {
                d.border_color(alpha(theme::accent(), 0.6))
                    .bg(alpha(theme::accent(), 0.1))
            } else {
                d.border_color(theme::line()).bg(theme::panel_2())
            }
        })
        .when(clickable, |d| {
            d.hover(|s| s.border_color(theme::line_strong()).bg(theme::raised()))
        })
        .when(disabled, |d| d.opacity(0.5))
        .child(mark)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(option.label.clone())),
                )
                .when_some(described, |d, text| {
                    d.child(
                        t(12., 18.)
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(text)),
                    )
                }),
        )
        .when_some(on_pick.filter(|_| clickable), |d, f| {
            d.on_click(move |_, window, cx| f(window, cx))
        })
        // A button with the role of a radio or a checkbox, named by its option (the number beside it is aria-hidden).
        .a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                .name(match &option.description {
                    Some(d) if *d != option.label => format!("{} {d}", option.label),
                    _ => option.label.clone(),
                })
                .attr("role", if multi { "checkbox" } else { "radio" })
                .attr("aria-checked", if picked { "true" } else { "false" })
                .disabled(!clickable),
        )
        .into_any_element()
}

/// The look of a card's own-answer field (`OtherField`): `h-8 rounded-md border bg-panel-2 px-2.5 text-[13px]`, its
/// border lit while it has text.
fn other_style() -> InputStyle {
    InputStyle {
        background: Some(theme::panel_2().into()),
        filled_border: Some(alpha(theme::accent(), 0.6)),
        ..InputStyle::field()
    }
}

impl ThreadView {
    /// The card for a row that is one (a request, a reply with `<a2ui>`, an HTML page, suggestions).
    pub(super) fn render_card(
        &mut self,
        key: &str,
        row: &Row,
        running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card = match row {
            Row::Permission { data, .. } => self.render_prompt(key, data, window, cx),
            Row::Question { id, request, .. } => {
                self.render_board_question(key, *id, request, window, cx)
            }
            Row::Quiz { id, request, .. } => self.render_quiz(key, *id, request, window, cx),
            Row::Connection { id, request, .. } => self.render_connection(key, *id, request, cx),
            Row::Suggestions { item_id, data, .. } => {
                self.render_suggestions(key, item_id, data, cx)
            }
            Row::Text { key, text } if text.contains("<a2ui>") => {
                self.render_reply(key, text, window, cx)
            }
            Row::Html { call, .. } => self.render_html(key, call, running, window, cx)?,
            _ => return None,
        };
        // Its texts' ids are their own in it.
        let own = id(format!("card:{key}"));
        Some(div().id(own).child(card).into_any_element())
    }

    /// A line of `line` px in the card, stacked over the next: what GPUI's whole-pixel line leaves out of Chromium's
    /// (19.5 is 19 here), told to the row's drift so the rows after it land where Chromium's do.
    fn line(&self, line: f32) {
        let gpui = if line.fract() == 0.5 {
            line.floor()
        } else {
            line.round()
        };
        if gpui != line {
            self.drift.add(line - gpui);
        }
    }

    /// Whether a message has been sent to the agent since message `id` (the card isn't answered any more).
    fn moved_on(&self, id: i64) -> bool {
        self.model.last_sent > id
    }

    fn busy(&self, card: &str) -> Option<&str> {
        self.cards.busy.get(card).map(String::as_str)
    }

    /// Runs `method` with `payload` on the task's host for card `card` (its button `what`): the card waits while it
    /// runs, says why if it fails, and `done` has the answer if it doesn't.
    fn act(
        &mut self,
        card: &str,
        what: &str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
    ) {
        self.act_then(card, what, method, payload, cx, |_| {}, done);
    }

    /// [`Self::act`], with `kept` run once it's done whether or not the thread still shows: for what the page keeps.
    #[allow(clippy::too_many_arguments)]
    fn act_then(
        &mut self,
        card: &str,
        what: &str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
        kept: impl FnOnce(&mut App) + 'static,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
    ) {
        if self.cards.busy.contains_key(card) {
            return;
        }
        let card = card.to_owned();
        self.cards.busy.insert(card.clone(), what.to_owned());
        self.cards.errors.remove(&card);
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            let result = client.mutate(&host, method, payload).await;
            if result.is_ok() {
                cx.update(kept);
            }
            let _ = this.update(cx, |v, cx| {
                v.cards.busy.remove(&card);
                match result {
                    Ok(answer) => done(v, answer, cx),
                    Err(e) => {
                        if let Some(why) = crate::task::model::error_text(&e) {
                            v.cards.errors.insert(card, why);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Answers prompt `request_id` (`permissions.answer`, promptAnswers.ts' `answerPrompt`).
    fn answer_prompt(
        &mut self,
        card: &str,
        what: &str,
        request_id: &str,
        answer: Value,
        cx: &mut Context<Self>,
    ) {
        let payload = json!({ "id": request_id, "answer": answer });
        self.act(card, what, "permissions.answer", payload, cx, |_, _, _| {});
    }

    /// A card's text field `name`, made the first time with `make` (its changes redraw the thread).
    fn card_input(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        make: impl FnOnce(&mut Window, &mut Context<TextInput>) -> TextInput,
    ) -> Entity<TextInput> {
        if let Some(input) = self.cards.inputs.get(&name) {
            return input.clone();
        }
        let input = cx.new(|cx| make(window, cx));
        let field = name.clone();
        let sub = cx.subscribe(&input, move |v, _, e: &InputEvent, cx| match e {
            InputEvent::Changed => {
                if field.starts_with("a2ui|") {
                    v.a2ui_input_changed(&field, cx);
                }
                cx.notify()
            }
            InputEvent::Submit(how) => v.input_submit(&field, *how, cx),
            InputEvent::Escape => v.input_escape(&field, cx),
            _ => {}
        });
        self.cards._subscriptions.push(sub);
        self.cards.inputs.insert(name, input.clone());
        input
    }

    /// Enter (or Ctrl+Enter) in card field `name` (`<card>/<field>[/<n>]`).
    fn input_submit(&mut self, name: &str, how: huntaway_editor::Submit, cx: &mut Context<Self>) {
        let mut parts = name.splitn(3, '/');
        let (card, field) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        match field {
            "feedback" if how == huntaway_editor::Submit::SecondaryEnter => {
                self.plan_key(card, true, cx)
            }
            "other" => self.ask_enter(card, cx),
            "own" => self.question_enter(card, cx),
            "quiz" => self.quiz_enter(card, cx),
            _ => {}
        }
    }

    /// Escape in card field `name`.
    fn input_escape(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(card) = name.strip_suffix("/feedback") {
            self.plan_key(card, false, cx);
        }
    }

    /// The text in a card's field (empty before it's made).
    fn input_text(&self, name: &str, cx: &App) -> String {
        self.cards
            .inputs
            .get(name)
            .map(|i| i.read(cx).text())
            .unwrap_or_default()
    }

    /// What a frame said: an HTML page's height, a link it asks to open, Escape in it.
    pub(super) fn frame_event(&mut self, id: &str, event: FrameEvent, cx: &mut Context<Self>) {
        self.page_event(id, event, cx);
    }

    /// Keys 1–9 pick in the latest card waiting for one (requestCards.tsx' `useDigitKeys`).
    pub(super) fn digit(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let latest = self
            .model
            .items
            .iter()
            .rev()
            .find_map(|row| self.digit_card(row, n));
        match latest {
            Some(pick) => {
                pick(self, window, cx);
                true
            }
            None => false,
        }
    }
}

/// What clicking a choice does (none once its question is answered).
type OnPick = Option<Box<dyn Fn(&mut Window, &mut App)>>;

/// What a key pressed in a card does to the thread.
type Pick = Box<dyn FnOnce(&mut ThreadView, &mut Window, &mut Context<ThreadView>)>;

impl ThreadView {
    /// What key `n` does in `row`'s card, if it's one that takes keys and waits.
    fn digit_card(&self, row: &Row, n: usize) -> Option<Pick> {
        match row {
            Row::Permission { key, data } => self.ask_digit(key, data, n),
            Row::Question { key, id, request } => self.question_digit(key, *id, request, n),
            _ => None,
        }
    }
}
