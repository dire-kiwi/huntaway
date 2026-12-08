//! The board's own questions (requestCards.tsx' `BoardQuestionCard`: request_user_input and a merge approval,
//! answered with `threads.answerQuestion`), a connection card (ConnectionCard.tsx: `threads.checkConnection`,
//! `threads.skipConnection`) and a quiz question (QuizCard.tsx: `threads.answerQuestion` with the pick, the text, Hint or
//! I don't know). Each card's data is read from its request as itemModel.ts reads it.

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, Styled, Window, div, prelude::*,
    px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::storage::Store;
use huntaway_editor::{InputStyle, TextArea, TextInput};
use huntaway_markdown::select::text as selectable;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::super::ThreadView;
use super::super::model::{field, list_of, shown, str_of};
use super::{
    Asked, OnPick, Pick, Tone, choice, error_line, frame, given, header, id, other_style, outcome,
    t,
};

/// The answer that asks a quiz's agent for a hint, and the one that says the user doesn't know (contracts' learning.ts).
const QUIZ_HINT: &str = "Hint";
const QUIZ_DONT_KNOW: &str = "I don't know";

pub(super) fn meta(r: &Value) -> &Value {
    field(r, "metadata").unwrap_or(&Value::Null)
}

/// Where what's typed or picked on a quiz question is kept until it's answered (state/drafts.ts' `quizDraftAtom`): by
/// the question, so the card opened again with a hint, or drawn again, starts from it.
fn draft_key(question: &str) -> String {
    format!("ia.quiz.draft.{question}")
}

fn read_draft(store: Option<&Store>, question: &str) -> Option<String> {
    let raw = store?.raw(&draft_key(question))?;
    huntaway_protocol::json_text::from_str::<Option<String>>(&raw)
        .ok()
        .flatten()
}

fn write_draft(store: Option<&Store>, question: &str, draft: Option<&str>) {
    let Some(store) = store else { return };
    let want = serde_json::to_string(&draft).unwrap_or_else(|_| "null".into());
    if store.raw(&draft_key(question)).as_deref() != Some(want.as_str()) {
        store.set_raw(&draft_key(question), Some(&want));
    }
}

/// `threads.answerQuestion`'s payload for question `id` of `task`.
fn answer_payload(task: &str, id: i64, choices: Vec<String>, text: Option<String>) -> Value {
    json!({ "task_id": task, "request_id": format!("legacy:{id}"), "choices": choices, "text": text })
}

/// A quiz card the thread's list doesn't draw, as the mirror has it (see `ThreadView::quiz_summary`).
pub(in crate::thread) struct QuizSummary {
    /// Waiting for its answer.
    pub(in crate::thread) open: bool,
    /// Its group's name, `Question N`.
    pub label: String,
    /// What its pill says.
    pub said: Option<String>,
    /// The hint the agent gave (`quiz-hint`).
    pub hint: Option<String>,
    /// Once it's marked, the mark's feedback (`quiz-marked`).
    pub feedback: Option<String>,
}

/// A mark as the card says it, and its tone (`MARK_SAID`, `MarkPill`): `None` tone is "partly", amber.
/// Where a quiz card is (see `ThreadView::quiz_state`).
struct QuizState {
    /// `pending`, `answered`, `hinted`, `replied`, `unanswered`, `replaced` or `expired`.
    status: String,
    /// What was answered: the choices picked and what was typed.
    answer: Option<(Vec<String>, Option<String>)>,
    moved_on: bool,
    pending: bool,
    asked_hint: bool,
    /// The subject's record of it, once marked.
    marked: Option<Value>,
}

fn mark_said(mark: &str, hinted: bool) -> (String, Option<Tone>) {
    match mark {
        "correct" if hinted => ("correct, with a hint".into(), Some(Tone::Good)),
        "correct" => ("correct".into(), Some(Tone::Good)),
        "partly" => ("partly right".into(), None),
        "wrong" => ("wrong".into(), Some(Tone::Bad)),
        _ => ("not answered".into(), Some(Tone::Plain)),
    }
}

/// A board question as its card reads it (itemModel.ts' `QuestionData`).
#[derive(Clone, Debug, Default)]
struct BoardQuestion {
    question: String,
    options: Vec<Asked>,
    multi: bool,
    other: bool,
    status: String,
    choices: Vec<String>,
    text: Option<String>,
    merge: bool,
}

fn options_of(v: Option<&Value>) -> Vec<Asked> {
    list_of(v)
        .iter()
        .map(|o| match o.as_str() {
            Some(s) => Asked {
                label: s.to_owned(),
                description: None,
                preview: None,
            },
            None => Asked {
                label: shown(field(o, "label")),
                description: str_of(o, "description").map(str::to_owned),
                preview: None,
            },
        })
        .collect()
}

/// How a resolved question settled: answered (the picks, then what was typed), or why it was closed.
fn settled(r: &Value, options: &[Asked]) -> (String, Vec<String>, Option<String>) {
    let Some(res) = field(r, "resolution").filter(|v| !v.is_null()) else {
        return ("pending".into(), vec![], None);
    };
    if str_of(res, "outcome") == Some("answer") {
        let given: Vec<String> = field(res, "answers")
            .and_then(Value::as_object)
            .and_then(|a| a.values().next())
            .map(|v| {
                list_of(Some(v))
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let (choices, typed): (Vec<String>, Vec<String>) = given
            .into_iter()
            .partition(|a| options.iter().any(|o| &o.label == a));
        let text = (!typed.is_empty()).then(|| typed.join("\n"));
        return ("answered".into(), choices, text);
    }
    let why = str_of(res, "message").unwrap_or("");
    let status = if why.starts_with("Replaced") {
        "replaced"
    } else if why.starts_with("Expired") {
        "expired"
    } else {
        "replied"
    };
    (status.into(), vec![], None)
}

fn board_question(r: &Value) -> BoardQuestion {
    let md = meta(r);
    if md.is_object() {
        let options = options_of(field(md, "options"));
        let (status, choices, text) = match str_of(md, "status") {
            Some(s) => {
                let a = field(md, "answer").filter(|a| !a.is_null());
                (
                    s.to_owned(),
                    a.map(|a| {
                        list_of(field(a, "choices"))
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
                    a.and_then(|a| str_of(a, "text")).map(str::to_owned),
                )
            }
            None => settled(r, &options),
        };
        return BoardQuestion {
            question: shown(field(md, "question")),
            options,
            multi: field(md, "multi_select").and_then(Value::as_bool) == Some(true),
            other: field(md, "allow_other").and_then(Value::as_bool) != Some(false),
            status,
            choices,
            text,
            merge: field(md, "merge_approval").and_then(Value::as_bool) == Some(true),
        };
    }
    let q = list_of(field(r, "questions"))
        .first()
        .cloned()
        .unwrap_or(Value::Null);
    let options = options_of(field(&q, "options"));
    let (status, choices, text) = settled(r, &options);
    BoardQuestion {
        question: shown(field(&q, "question")),
        options,
        multi: field(&q, "multi_select").and_then(Value::as_bool) == Some(true),
        other: field(&q, "allow_other").and_then(Value::as_bool) != Some(false),
        status,
        choices,
        text,
        merge: false,
    }
}

impl ThreadView {
    /// The board's answer to a question card (`threads.answerQuestion`).
    #[allow(clippy::too_many_arguments)]
    fn answer_question(
        &mut self,
        card: &str,
        what: &str,
        id: i64,
        choices: Vec<String>,
        text: Option<String>,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let Some(task) = self.task.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        let payload = answer_payload(&task, id, choices, text);
        self.act(
            card,
            what,
            "threads.answerQuestion",
            payload,
            cx,
            move |v, _, cx| done(v, cx),
        );
    }

    /// Picking `label`: the answer at once, unless the question takes several picks (then it's ticked).
    fn question_pick(
        &mut self,
        key: &str,
        id: i64,
        multi: bool,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        if self.busy(key).is_some() {
            return;
        }
        if !multi {
            self.answer_question(key, "pick", id, vec![label.to_owned()], None, cx, |_, _| {});
            return;
        }
        let p = self.cards.picks.entry(key.to_owned()).or_default();
        if let Some(at) = p.iter().position(|x| x == label) {
            p.remove(at);
        } else {
            p.push(label.to_owned());
        }
        cx.notify();
    }

    /// Send (or Enter): the picks and what's typed.
    fn question_send(&mut self, key: &str, id: i64, picks: bool, cx: &mut Context<Self>) {
        let typed = self.input_text(&format!("{key}/own"), cx).trim().to_owned();
        let picked = if picks {
            self.cards.picks.get(key).cloned().unwrap_or_default()
        } else {
            vec![]
        };
        let text = (!typed.is_empty()).then_some(typed);
        self.answer_question(key, "send", id, picked, text, cx, |_, _| {});
    }

    /// Enter in a board question's own answer.
    pub(super) fn question_enter(&mut self, key: &str, cx: &mut Context<Self>) {
        let found = self.model.items.iter().find_map(|r| match &**r {
            super::super::model::Row::Question {
                key: k,
                id,
                request,
            } if k == key => Some((*id, board_question(request))),
            _ => None,
        });
        let Some((id, q)) = found else { return };
        let typed = !self.input_text(&format!("{key}/own"), cx).trim().is_empty();
        let picked = self.cards.picks.get(key).is_some_and(|p| !p.is_empty());
        if if q.multi { picked || typed } else { typed } {
            self.question_send(key, id, q.multi, cx);
        }
    }

    /// What key `n` does in a board question's card that waits.
    pub(super) fn question_digit(
        &self,
        key: &str,
        id: i64,
        request: &Value,
        n: usize,
    ) -> Option<Pick> {
        let q = board_question(request);
        let pending = q.status == "pending" && !self.moved_on(id);
        let options: Vec<Asked> = q
            .options
            .into_iter()
            .filter(|o| !o.label.is_empty())
            .collect();
        if !pending || options.is_empty() || self.busy(key).is_some() {
            return None;
        }
        let label = options.get(n.wrapping_sub(1)).map(|o| o.label.clone());
        let (key, multi) = (key.to_owned(), q.multi);
        Some(Box::new(move |v, _, cx| {
            if let Some(label) = label {
                v.question_pick(&key, id, multi, &label, cx);
            }
        }))
    }

    /// `BoardQuestionCard`: a question an agent asked with request_user_input, or the board's merge approval.
    pub(super) fn render_board_question(
        &mut self,
        key: &str,
        id_: i64,
        request: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let q = board_question(request);
        let options: Vec<Asked> = q
            .options
            .iter()
            .filter(|o| !o.label.is_empty())
            .cloned()
            .collect();
        let moved_on = self.moved_on(id_);
        let pending = q.status == "pending" && !moved_on;
        let busy = self.busy(key).is_some();
        let picked_now = self.cards.picks.get(key).cloned().unwrap_or_default();
        let shown_picks = if pending {
            picked_now.clone()
        } else {
            q.choices.clone()
        };
        let typed = self.input_text(&format!("{key}/own"), cx);
        let can_send = if q.multi {
            !picked_now.is_empty() || !typed.trim().is_empty()
        } else {
            !typed.trim().is_empty()
        };
        let pill = match q.status.as_str() {
            "answered" if q.merge => {
                let ok = q.choices.iter().any(|c| c == "Approve");
                Some(outcome(
                    if ok { Tone::Good } else { Tone::Bad },
                    if ok { "approved" } else { "denied" },
                ))
            }
            "answered" => Some(outcome(Tone::Good, "answered")),
            "replied" => Some(outcome(
                Tone::Plain,
                if q.merge {
                    "not answered"
                } else {
                    "answered in the thread"
                },
            )),
            "replaced" | "expired" => Some(outcome(Tone::Plain, "not answered")),
            "pending" if moved_on => Some(outcome(Tone::Plain, "not answered")),
            _ => None,
        };
        let head = header(Icon::MessageCircleQuestion, pending)
            .mb(px(6.))
            .child(huntaway_a11y::text(if q.merge {
                "Merge approval"
            } else if pending {
                "The agent asks"
            } else {
                "The agent asked"
            }))
            .children(pill);
        self.line(20.25);
        let question = t(13.5, 20.25)
            .semibold()
            .text_color(if pending { theme::fg() } else { theme::muted() })
            .child(selectable("question", q.question.clone()));
        let list = (!options.is_empty()).then(|| {
            let mut list = div().mt(px(8.)).flex().flex_col().gap(px(6.));
            for (i, o) in options.iter().enumerate() {
                self.line(19.5);
                let on_pick: OnPick = pending.then(|| {
                    let this = self.entity.clone();
                    let (key, label, multi) = (key.to_owned(), o.label.clone(), q.multi);
                    Box::new(move |_: &mut Window, cx: &mut App| {
                        let _ =
                            this.update(cx, |v, cx| v.question_pick(&key, id_, multi, &label, cx));
                    }) as Box<dyn Fn(&mut Window, &mut App)>
                });
                list = list.child(choice(
                    format!("{key}:o{i}").into(),
                    o,
                    i + 1,
                    shown_picks.contains(&o.label),
                    q.multi,
                    pending,
                    busy,
                    on_pick,
                ));
            }
            list
        });
        let own = (pending && !options.is_empty() && q.other).then(|| {
            let placeholder = if q.multi {
                "Something else (optional)"
            } else {
                "Or write your own answer"
            };
            let input = self.card_input(format!("{key}/own"), window, cx, move |w, cx| {
                TextInput::new(w, cx)
                    .with_style(other_style())
                    .with_placeholder(placeholder)
                    .with_label("Your own answer")
            });
            let k = key.to_owned();
            div()
                .mt(px(6.))
                .flex()
                .gap(px(8.))
                .child(div().flex_1().child(input))
                .when(!q.multi, |d| {
                    d.child(
                        Button::new(id(format!("{key}:send")))
                            .disabled(busy || typed.trim().is_empty())
                            .icon(Icon::Send, 13.)
                            .label("Send")
                            .title("Send your answer")
                            .on_click(
                                cx.listener(move |v, _, _, cx| v.question_send(&k, id_, false, cx)),
                            ),
                    )
                })
        });
        let send_multi = (pending && q.multi).then(|| {
            let k = key.to_owned();
            div().mt(px(10.)).child(
                Button::new(id(format!("{key}:send-answer")))
                    .small()
                    .primary()
                    .disabled(busy || !can_send)
                    .icon(Icon::Send, 13.)
                    .label("Send answer")
                    .on_click(cx.listener(move |v, _, _, cx| v.question_send(&k, id_, true, cx))),
            )
        });
        let answered_text = (!pending)
            .then(|| q.text.clone())
            .flatten()
            .map(|text| given("answer", text).mt(px(8.)));
        let hint = pending.then(|| {
            t(11.5, 17.25).mt(px(8.)).text_color(theme::faint()).child(huntaway_a11y::text(if q.merge {
                "Pick one (keys 1\u{2013}2). To ask the agent about the merge first, reply below: you're asked again once it answers."
            } else if !options.is_empty() {
                "Pick an answer (keys 1\u{2013}9), or reply below in your own words."
            } else {
                "Reply below to answer it."
            }))
        });
        frame(pending)
            .label(if q.merge {
                "Merge approval"
            } else {
                "Question from the agent"
            })
            .child(head)
            .child(question)
            .children(list)
            .children(own)
            .children(send_multi)
            .children(answered_text)
            .children(hint)
            .children(
                self.cards
                    .errors
                    .get(key)
                    .map(|e| div().mt(px(6.)).child(error_line(e))),
            )
            .into_any_element()
    }

    // ---------- a connection ----------

    /// `ConnectionCard`: the assistant asked to connect something (Google); Check again, Skip, or a reply settles it.
    pub(super) fn render_connection(
        &mut self,
        key: &str,
        id_: i64,
        request: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let md = meta(request);
        let connection = shown(field(md, "connection"));
        let label = if connection == "google" {
            "Google".to_owned()
        } else {
            connection
        };
        let reason = str_of(md, "reason").unwrap_or("").to_owned();
        let res = field(request, "resolution").filter(|v| !v.is_null());
        let answers = res.and_then(|r| field(r, "answers"));
        let first = |k: &str| {
            answers
                .and_then(|a| list_of(field(a, k)).first())
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let status = match res {
            None => "pending",
            Some(r) if str_of(r, "outcome") == Some("answer") => {
                if first("q").as_deref() == Some("connected") {
                    "connected"
                } else {
                    "skipped"
                }
            }
            Some(r) => {
                let why = str_of(r, "message").unwrap_or("");
                if why.starts_with("Replaced") {
                    "replaced"
                } else if why.starts_with("Expired") {
                    "expired"
                } else {
                    "replied"
                }
            }
        };
        let moved_on = self.moved_on(id_);
        let pending = status == "pending" && !moved_on;
        let doing = self.busy(key).map(str::to_owned);
        let checked = self.cards.checked.get(key).cloned();
        let problem = checked
            .as_ref()
            .and_then(|c| str_of(c, "problem").map(str::to_owned))
            .or_else(|| str_of(md, "problem").map(str::to_owned));
        let still = checked
            .as_ref()
            .is_some_and(|c| field(c, "connected").and_then(Value::as_bool) != Some(true));
        let pill = match status {
            "connected" => Some(outcome(Tone::Good, "connected")),
            "skipped" => Some(outcome(Tone::Plain, "skipped")),
            "replied" => Some(outcome(Tone::Plain, "answered in the thread")),
            "replaced" | "expired" => Some(outcome(Tone::Plain, "not answered")),
            _ if moved_on => Some(outcome(Tone::Plain, "not answered")),
            _ => None,
        };
        let task = self.task.as_ref().map(|t| t.id.clone()).unwrap_or_default();
        let request_payload = json!({ "task_id": task, "request_id": format!("legacy:{id_}") });
        let spinner = |on: bool| on.then(|| huntaway_widgets::loading::spinner(12., theme::fg()));
        let profile_id = self.task.as_ref().map(|t| t.profile_id.clone());
        let setup_open = self
            .cards
            .setup
            .as_ref()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone());
        let buttons = pending.then(|| {
            let (k1, p1) = (key.to_owned(), request_payload.clone());
            let (k2, p2) = (key.to_owned(), request_payload.clone());
            let k3 = key.to_owned();
            div()
                .mt(px(10.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .when_some(profile_id.clone(), |d, pid| {
                    d.child(
                        Button::new(id(format!("{key}:setup")))
                            .small()
                            .primary()
                            .disabled(doing.is_some())
                            .icon(Icon::Settings, 13.)
                            .label(format!("Set up {label}"))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let (client, host) = (v.client.clone(), v.host.clone());
                                let pid = pid.clone();
                                let setup = cx.new(|cx| {
                                    crate::settings::assistant::GoogleSetup::new(
                                        client, host, pid, cx,
                                    )
                                });
                                v.cards.setup = Some((k3.clone(), setup));
                                cx.notify();
                            })),
                    )
                })
                .child(
                    Button::new(id(format!("{key}:check")))
                        .small()
                        .disabled(doing.is_some())
                        .title(format!("Look again whether {label} is connected"))
                        .children(spinner(doing.as_deref() == Some("check")))
                        .label("Check again")
                        .on_click(cx.listener(move |v, _, _, cx| {
                            let k = k1.clone();
                            v.act(
                                &k1,
                                "check",
                                "threads.checkConnection",
                                p1.clone(),
                                cx,
                                move |v, answer, _| {
                                    v.cards.checked.insert(k, answer);
                                },
                            );
                        })),
                )
                .child(
                    Button::new(id(format!("{key}:skip")))
                        .small()
                        .ghost()
                        .disabled(doing.is_some())
                        .title(format!("The assistant carries on without {label}"))
                        .children(spinner(doing.as_deref() == Some("skip")))
                        .label("Skip")
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.act(
                                &k2,
                                "skip",
                                "threads.skipConnection",
                                p2.clone(),
                                cx,
                                |_, _, _| {},
                            );
                        })),
                )
        });
        frame(pending).label(format!("Connect {label}"))
            .child(
                header(Icon::PlugZap, pending)
                    .mb(px(6.))
                    .child(huntaway_a11y::text(if pending {
                        format!("The assistant asks to connect {label}")
                    } else {
                        format!("The assistant asked to connect {label}")
                    }))
                    .children(pill),
            )
            .child(
                t(13.5, 20.25)
                    .semibold()
                    .text_color(if pending { theme::fg() } else { theme::muted() })
                    .child(huntaway_a11y::text(format!("Connect {label}"))),
            )
            .when(!reason.is_empty(), |d| d.child(t(13., 19.5).mt(px(4.)).text_color(theme::muted()).child(selectable("reason", reason))))
            .when(status == "connected", |d| {
                d.child(
                    t(12.5, 18.75)
                        .mt(px(8.))
                        .text_color(tw::emerald_300())
                        .child(huntaway_a11y::text(format!("Connected as {}", first("account").unwrap_or_else(|| "?".into())))),
                )
            })
            .when(pending, |d| {
                d.when_some(problem, |d, p| d.child(t(12.5, 18.75).mt(px(8.)).text_color(tw::amber_300()).child(huntaway_a11y::text(p))))
                    .children(buttons)
                    .child(t(11.5, 17.25).mt(px(8.)).text_color(theme::faint()).child(huntaway_a11y::text(format!(
                        "{}The board also looks every 30 seconds while this is open, and tells the assistant to carry on once it's connected.",
                        if still { "Still not connected. " } else { "" }
                    ))))
            })
            .children(self.cards.errors.get(key).map(|e| div().mt(px(6.)).child(error_line(e))))
            .children(setup_open.map(|view| self.setup_dialog(key, &label, pending, request_payload.clone(), view)))
            .into_any_element()
    }

    /// A connection card's Set up: Settings → Assistant's card for it in a dialog; closed, the card looks again.
    fn setup_dialog(
        &mut self,
        key: &str,
        label: &str,
        pending: bool,
        payload: Value,
        view: Entity<crate::settings::assistant::GoogleSetup>,
    ) -> AnyElement {
        let this = self.entity.clone();
        let k = key.to_owned();
        let close = move |_: &mut Window, cx: &mut gpui::App| {
            let (k, payload) = (k.clone(), payload.clone());
            let _ = this.update(cx, |v, cx| {
                v.cards.setup = None;
                // Whatever was done there is looked at straight away.
                if pending {
                    let k2 = k.clone();
                    v.act(
                        &k,
                        "check",
                        "threads.checkConnection",
                        payload,
                        cx,
                        move |v, answer, _| {
                            v.cards.checked.insert(k2, answer);
                        },
                    );
                }
                cx.notify();
            });
        };
        let close = std::rc::Rc::new(close);
        let (c1, c2) = (close.clone(), close.clone());
        huntaway_widgets::modal::Modal::new(
            id(format!("{key}:setup-dialog")),
            huntaway_a11y::text(format!("Settings \u{2192} Assistant \u{2192} {label}")),
            move |w, cx| c1(w, cx),
        )
        .max_width(576.)
        .child(view)
        .child(
            div()
                .mt(px(16.))
                .flex()
                .justify_between()
                .gap(px(8.))
                .child(
                    Button::new(id(format!("{key}:open-settings")))
                        .small()
                        .ghost()
                        .label("Open Settings \u{2192} Assistant")
                        .on_click(|_, _, cx| crate::app::navigate("/settings/assistant", cx)),
                )
                .child(
                    Button::new(id(format!("{key}:setup-done")))
                        .small()
                        .primary()
                        .label("Done")
                        .on_click(move |_, w, cx| c2(w, cx)),
                ),
        )
        .into_any_element()
    }

    // ---------- a quiz question ----------

    /// Sends a quiz's answer: the pick, the text, or Hint or I don't know.
    fn quiz_send(
        &mut self,
        key: &str,
        id_: i64,
        choices: Vec<String>,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let hint = choices.iter().any(|c| c == QUIZ_HINT);
        let k = key.to_owned();
        // The question and its starter: an answer ends the draft, and the box shows the starter again.
        let card = self.model.items.iter().find_map(|r| match &**r {
            super::super::model::Row::Quiz {
                key: rk, request, ..
            } if rk == key => field(meta(request), "quiz").cloned(),
            _ => None,
        });
        let question = card
            .as_ref()
            .and_then(|c| str_of(c, "question_id"))
            .unwrap_or("")
            .to_owned();
        let starter = card
            .as_ref()
            .and_then(|c| str_of(c, "starter"))
            .unwrap_or("")
            .to_owned();
        let Some(task) = self.task.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        let payload = answer_payload(&task, id_, choices, text);
        let kept = move |cx: &mut App| {
            if !hint {
                write_draft(crate::app::page_store(cx).as_ref(), &question, None);
            }
        };
        self.act_then(
            key,
            "answer",
            "threads.answerQuestion",
            payload,
            cx,
            kept,
            move |v, _, cx| {
                if !hint {
                    v.cards.picks.remove(&k);
                    v.cards.drafted.insert(format!("{k}/quiz"), starter.clone());
                    if let Some(input) = v.cards.inputs.get(&format!("{k}/quiz")).cloned() {
                        input.update(cx, |i, cx| i.set_text(&starter, cx));
                    }
                }
            },
        );
    }

    fn quiz_answer(&mut self, key: &str, id_: i64, request: &Value, cx: &mut Context<Self>) {
        let card = field(meta(request), "quiz").cloned().unwrap_or(Value::Null);
        let options: Vec<String> = list_of(field(&card, "options"))
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let starter = str_of(&card, "starter").unwrap_or("").to_owned();
        let code = is_code(&card);
        if !options.is_empty() {
            if let Some(p) = self.cards.picks.get(key).and_then(|p| p.first()).cloned() {
                self.quiz_send(key, id_, vec![p], None, cx);
            }
            return;
        }
        let text = self.input_text(&format!("{key}/quiz"), cx);
        let typed = if code { text } else { text.trim().to_owned() };
        if !typed.trim().is_empty() && typed != starter {
            self.quiz_send(key, id_, vec![], Some(typed), cx);
        }
    }

    /// The question `question` of subject `subject` as its record has it (`learning.subject`, read once per subject
    /// and followed), once it's read.
    fn quiz_record(
        &mut self,
        subject: &str,
        question: &str,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        if !self.cards.records.contains_key(subject) {
            let q = self.client.query(
                &self.host,
                "learning.subject",
                json!({ "id": subject }),
                huntaway_client::query::QueryOptions::default(),
            );
            let state = q.state.clone();
            self.cards._follows.push(cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = state.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
            self.cards.records.insert(subject.to_owned(), q);
        }
        let value = self.cards.records.get(subject)?.state.get().value?.ok()?;
        list_of(field(&value, "questions"))
            .iter()
            .find(|q| str_of(q, "id") == Some(question))
            .cloned()
    }

    /// Ctrl+Enter in a quiz's answer.
    pub(super) fn quiz_enter(&mut self, key: &str, cx: &mut Context<Self>) {
        let found = self.model.items.iter().find_map(|r| match &**r {
            super::super::model::Row::Quiz {
                key: k,
                id,
                request,
            } if k == key => Some((*id, request.clone())),
            _ => None,
        });
        if let Some((id_, request)) = found {
            self.quiz_answer(key, id_, &request, cx);
        }
    }

    /// `QuizCard`: a quiz question in a learning thread, its options as chips, or a text or code box; Answer, Hint and
    /// I don't know. The mark the agent gives it later (`learning.subject`) isn't shown yet.
    /// Where a quiz card is: answered or not and how, and the agent's mark once it has given one.
    fn quiz_state(
        &mut self,
        id_: i64,
        request: &Value,
        subject_id: &str,
        question_id: &str,
        cx: &mut Context<Self>,
    ) -> QuizState {
        let res = field(request, "resolution").filter(|v| !v.is_null());
        let labels: Vec<String> = list_of(field(request, "questions"))
            .first()
            .map(|q| {
                list_of(field(q, "options"))
                    .iter()
                    .map(|o| shown(field(o, "label")))
                    .collect()
            })
            .unwrap_or_default();
        let (status, answer) = match res {
            None => ("pending".to_owned(), None),
            Some(r) if str_of(r, "outcome") == Some("answer") => {
                let given: Vec<String> = field(r, "answers")
                    .and_then(Value::as_object)
                    .and_then(|a| a.values().next())
                    .map(|v| {
                        list_of(Some(v))
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let (choices, typed): (Vec<String>, Vec<String>) =
                    given.into_iter().partition(|a| labels.contains(a));
                (
                    "answered".to_owned(),
                    Some((choices, (!typed.is_empty()).then(|| typed.join("\n")))),
                )
            }
            Some(r) => {
                let why = str_of(r, "message").unwrap_or("");
                let s = if why.starts_with("A hint was given") {
                    "hinted"
                } else if why == "Not answered" {
                    "unanswered"
                } else if why.starts_with("Replaced") {
                    "replaced"
                } else if why.starts_with("Expired") {
                    "expired"
                } else {
                    "replied"
                };
                (s.to_owned(), None)
            }
        };
        let moved_on = self.moved_on(id_);
        let pending = status == "pending" && !moved_on;
        let asked_hint = answer
            .as_ref()
            .is_some_and(|(c, _)| c.iter().any(|c| c == QUIZ_HINT));
        // Once the agent has marked it, the record gives the mark, the feedback and the answer it expected; the
        // hinted card's mark is the card opened again under it.
        let settled = status == "hinted" || asked_hint;
        let marked = (!pending && !settled && !subject_id.is_empty())
            .then(|| self.quiz_record(subject_id, question_id, cx))
            .flatten()
            .filter(|q| str_of(q, "mark").is_some_and(|m| m != "unanswered"));
        QuizState {
            status,
            answer,
            moved_on,
            pending,
            asked_hint,
            marked,
        }
    }

    /// A quiz card as the mirror has it while the thread's list doesn't draw it (scrolled out): the group it is
    /// (`Question N`), what its pill says, and its hint and its mark's feedback, as the drawn card's.
    pub(in crate::thread) fn quiz_summary(
        &mut self,
        id_: i64,
        request: &Value,
        cx: &mut Context<Self>,
    ) -> QuizSummary {
        let card = field(meta(request), "quiz").cloned().unwrap_or(Value::Null);
        let number = shown(field(&card, "number"));
        let question_id = str_of(&card, "question_id").unwrap_or("").to_owned();
        let subject_id = str_of(&card, "subject_id").unwrap_or("").to_owned();
        let s = self.quiz_state(id_, request, &subject_id, &question_id, cx);
        let said = match &s.marked {
            Some(q) => Some(
                mark_said(
                    str_of(q, "mark").unwrap_or(""),
                    field(q, "hinted").and_then(Value::as_bool) == Some(true),
                )
                .0,
            ),
            None => match s.status.as_str() {
                "answered" if s.asked_hint => Some("hint asked for".to_owned()),
                "answered" => Some("waiting for the mark".to_owned()),
                "hinted" => Some("hint given below".to_owned()),
                "replied" => Some("answered in the thread".to_owned()),
                "unanswered" | "replaced" | "expired" => Some("not answered".to_owned()),
                "pending" if s.moved_on => Some("not answered".to_owned()),
                _ => None,
            },
        };
        QuizSummary {
            open: s.marked.is_none() && s.status == "pending" && !s.moved_on,
            label: format!("Question {number}"),
            said,
            hint: str_of(&card, "hint").map(str::to_owned),
            feedback: s
                .marked
                .as_ref()
                .map(|q| str_of(q, "feedback").unwrap_or("").to_owned()),
        }
    }

    pub(super) fn render_quiz(
        &mut self,
        key: &str,
        id_: i64,
        request: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let card = field(meta(request), "quiz").cloned().unwrap_or(Value::Null);
        let number = shown(field(&card, "number"));
        let kind = match str_of(&card, "kind").unwrap_or("") {
            "pick" => "Pick",
            "find" => "Find",
            "read" => "Read",
            "explain" => "Explain",
            "predict" => "Predict",
            "fix" => "Fix",
            "write" => "Write",
            other => other,
        }
        .to_owned();
        let objectives: Vec<String> = list_of(field(&card, "objectives"))
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let is_final = field(&card, "final").and_then(Value::as_bool) == Some(true);
        let hint = str_of(&card, "hint").map(str::to_owned);
        let options: Vec<String> = list_of(field(&card, "options"))
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let starter = str_of(&card, "starter").map(str::to_owned);
        let code = is_code(&card);
        let question_id = str_of(&card, "question_id").unwrap_or("").to_owned();
        let subject_id = str_of(&card, "subject_id").unwrap_or("").to_owned();
        let store = crate::app::page_store(cx);
        // The prompt without the hint the server writes under it.
        let text = list_of(field(request, "questions"))
            .first()
            .map(|q| shown(field(q, "question")))
            .unwrap_or_default();
        let hint_tail = hint
            .as_ref()
            .map(|h| format!("\n\n**Hint:** {h}"))
            .unwrap_or_default();
        let prompt = if !hint_tail.is_empty() && text.ends_with(&hint_tail) {
            text[..text.len() - hint_tail.len()].to_owned()
        } else {
            text
        };
        let QuizState {
            status,
            answer,
            moved_on,
            pending,
            asked_hint,
            marked,
        } = self.quiz_state(id_, request, &subject_id, &question_id, cx);
        let busy = self.busy(key).is_some();
        let mark_pill = marked.as_ref().map(|q| {
            let hinted = field(q, "hinted").and_then(Value::as_bool) == Some(true);
            let (said, tone) = mark_said(str_of(q, "mark").unwrap_or(""), hinted);
            match tone {
                Some(tone) => outcome(tone, said),
                None => t(11., 16.5)
                    .ml_auto()
                    .flex_none()
                    .rounded(px(4.))
                    .px(px(6.))
                    .py(px(2.))
                    .bg(alpha(tw::amber_500(), 0.1))
                    .text_color(tw::amber_300())
                    .child(huntaway_a11y::text(said))
                    .into_any_element(),
            }
        });
        let pill = if mark_pill.is_some() {
            mark_pill
        } else {
            match status.as_str() {
                "answered" => Some(outcome(
                    Tone::Plain,
                    if asked_hint {
                        "hint asked for"
                    } else {
                        "waiting for the mark"
                    },
                )),
                "hinted" => Some(outcome(Tone::Plain, "hint given below")),
                "replied" => Some(outcome(Tone::Plain, "answered in the thread")),
                "unanswered" | "replaced" | "expired" => Some(outcome(Tone::Plain, "not answered")),
                "pending" if moved_on => Some(outcome(Tone::Plain, "not answered")),
                _ => None,
            }
        };
        let head = header(Icon::GraduationCap, pending)
            .mb(px(6.))
            .child(
                div()
                    .mono()
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(format!("Q{number}"))),
            )
            .child(huntaway_a11y::text(format!("\u{b7} {kind}")))
            .map(|d| {
                if is_final {
                    d.child(
                        t(11., 16.5)
                            .rounded(px(4.))
                            .bg(alpha(theme::accent(), 0.15))
                            .px(px(6.))
                            .py(px(2.))
                            .text_color(theme::accent())
                            .child(huntaway_a11y::text("Final task")),
                    )
                } else if !objectives.is_empty() {
                    d.child(
                        div()
                            .id(id(format!("{key}:objectives")))
                            .child(huntaway_a11y::text(format!(
                                "\u{b7} {}",
                                objectives.join(", ")
                            )))
                            .titled(
                                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic),
                                "The objectives it tests",
                            ),
                    )
                } else {
                    d
                }
            })
            .children(pill);
        let prompt_md = self.markdown_code(&format!("{key}/prompt"), &prompt, cx);
        let hint_md = hint
            .as_ref()
            .map(|h| self.markdown_code(&format!("{key}/hint"), h, cx));
        let feedback_md = marked.as_ref().and_then(|q| {
            str_of(q, "feedback")
                .filter(|f| !f.is_empty())
                .map(|f| self.markdown_code(&format!("{key}/feedback"), f, cx))
        });
        let expected_md = marked.as_ref().and_then(|q| {
            str_of(q, "expected").filter(|e| !e.is_empty()).map(|e| {
                let text = if code && !e.contains("```") {
                    let lang = str_of(q, "language").unwrap_or("");
                    format!("```{lang}\n{e}\n```")
                } else {
                    e.to_owned()
                };
                self.markdown_code(&format!("{key}/expected"), &text, cx)
            })
        });
        // What's picked: this card's, else the question's draft.
        if pending
            && !options.is_empty()
            && !self.cards.picks.contains_key(key)
            && let Some(d) =
                read_draft(store.as_ref(), &question_id).filter(|d| options.contains(d))
        {
            self.cards.picks.insert(key.to_owned(), vec![d]);
        }
        let picked = self.cards.picks.get(key).and_then(|p| p.first()).cloned();
        let answer_box = pending.then(|| {
            let field_el = if options.is_empty() {
                let rows = if code { 6 } else { 3 };
                let starter_c = read_draft(store.as_ref(), &question_id)
                    .unwrap_or_else(|| starter.clone().unwrap_or_default());
                self.cards
                    .drafted
                    .entry(format!("{key}/quiz"))
                    .or_insert_with(|| starter_c.clone());
                let input = self.card_input(format!("{key}/quiz"), window, cx, move |w, cx| {
                    let style = if code {
                        InputStyle {
                            font_family: theme::MONO.into(),
                            font_size: px(12.5),
                            line_height: px(18.75),
                            min_lines: rows,
                            ..InputStyle::textarea()
                        }
                    } else {
                        InputStyle {
                            min_lines: rows,
                            ..InputStyle::textarea()
                        }
                    };
                    TextArea::new(w, cx)
                        .with_style(style)
                        .with_keys(huntaway_editor::Keys {
                            secondary_enter: huntaway_editor::EnterKey::Emit,
                            ..huntaway_editor::Keys::area()
                        })
                        .with_placeholder(if code { "Your code" } else { "Your answer" })
                        .with_aria_label(if code { "Your code" } else { "Your answer" })
                        // A code box: Tab indents, Shift+Tab takes an indent off (QuizCard.tsx's `indented`).
                        .with_tab_indent(code)
                        .with_text(&starter_c)
                });
                input.into_any_element()
            } else {
                let mut chips = div().flex().flex_wrap().gap(px(6.));
                for (i, o) in options.iter().enumerate() {
                    let on = picked.as_deref() == Some(o.as_str());
                    let (k, label, q) = (key.to_owned(), o.clone(), question_id.clone());
                    chips = chips.child(
                        t(13., 19.5)
                            .id(id(format!("{key}:chip{i}")))
                            .rounded_full()
                            .border_1()
                            .px(px(12.))
                            .py(px(4.))
                            .map(|d| {
                                if on {
                                    d.border_color(theme::accent())
                                        .bg(alpha(theme::accent(), 0.15))
                                        .text_color(theme::fg())
                                } else {
                                    d.border_color(theme::line())
                                        .bg(theme::raised())
                                        .text_color(theme::muted())
                                }
                            })
                            .when(!busy, |d| {
                                d.hover(|s| {
                                    s.border_color(theme::line_strong()).text_color(theme::fg())
                                })
                                .on_click(cx.listener(
                                    move |v, _, _, cx| {
                                        let p = v.cards.picks.entry(k.clone()).or_default();
                                        if p.first() == Some(&label) {
                                            p.clear();
                                        } else {
                                            *p = vec![label.clone()];
                                        }
                                        let draft = p.first().cloned();
                                        write_draft(
                                            crate::app::page_store(cx).as_ref(),
                                            &q,
                                            draft.as_deref(),
                                        );
                                        cx.notify();
                                    },
                                ))
                            })
                            .child(o.clone())
                            .a11y(
                                huntaway_a11y::button(o.clone())
                                    .attr("role", "radio")
                                    .checked(on)
                                    .disabled(busy),
                            ),
                    );
                }
                chips
                    .a11y(
                        Node::new(Role::Group)
                            .attr("role", "radiogroup")
                            .name(format!("Q{number}'s options")),
                    )
                    .into_any_element()
            };
            let typed = self.input_text(&format!("{key}/quiz"), cx);
            // What's typed is kept as the question's draft (none while it's the starter).
            if options.is_empty() && !busy {
                let field_key = format!("{key}/quiz");
                if self.cards.drafted.get(&field_key) != Some(&typed) {
                    self.cards.drafted.insert(field_key, typed.clone());
                    let draft =
                        (typed != starter.clone().unwrap_or_default()).then_some(typed.as_str());
                    write_draft(store.as_ref(), &question_id, draft);
                }
            }
            let typed = if code { typed } else { typed.trim().to_owned() };
            let can_answer = !busy
                && if options.is_empty() {
                    !typed.trim().is_empty() && Some(&typed) != starter.as_ref()
                } else {
                    picked.is_some()
                };
            let (k1, r1) = (key.to_owned(), request.clone());
            let k2 = key.to_owned();
            let k3 = key.to_owned();
            div()
                .mt(px(12.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(field_el)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Button::new(id(format!("{key}:answer")))
                                .small()
                                .primary()
                                .disabled(!can_answer)
                                .icon(Icon::Send, 12.)
                                .label("Answer")
                                .title(format!(
                                    "Send your answer ({})",
                                    huntaway_widgets::controls::submit_keys()
                                ))
                                .on_click(
                                    cx.listener(move |v, _, _, cx| {
                                        v.quiz_answer(&k1, id_, &r1, cx)
                                    }),
                                ),
                        )
                        .child(
                            Button::new(id(format!("{key}:hint")))
                                .small()
                                .disabled(busy)
                                .icon(Icon::Lightbulb, 12.)
                                .label("Hint")
                                .title(
                                    "The agent gives a hint; a right answer then counts as hinted",
                                )
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.quiz_send(&k2, id_, vec![QUIZ_HINT.into()], None, cx)
                                })),
                        )
                        .child(
                            Button::new(id(format!("{key}:dunno")))
                                .small()
                                .ghost()
                                .disabled(busy)
                                .label("I don't know")
                                .title("The agent explains, and asks it again later")
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.quiz_send(&k3, id_, vec![QUIZ_DONT_KNOW.into()], None, cx)
                                })),
                        ),
                )
        });
        let given_answer = (!pending && !asked_hint)
            .then(|| answer.clone())
            .flatten()
            .and_then(|(choices, text)| {
                if choices.iter().any(|c| c == QUIZ_DONT_KNOW) {
                    return Some(
                        t(13., 19.5)
                            .mt(px(8.))
                            .italic()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("I don't know."))
                            .into_any_element(),
                    );
                }
                let all: Vec<String> = choices.into_iter().chain(text).collect();
                let g = all.join("\n");
                (!g.is_empty()).then(|| {
                    div()
                        .mt(px(8.))
                        .child(
                            t(11.5, 17.25)
                                .mb(px(4.))
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("Your answer")),
                        )
                        .child(given("answer", g))
                        .into_any_element()
                })
            });
        let marked_box = marked.as_ref().map(|_| {
            let open_key = format!("{key}:expected");
            let open = self.cards.opened.contains(&open_key);
            div()
                .mt(px(10.))
                .pt(px(10.))
                .border_t_1()
                .border_color(theme::line())
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(feedback_md.map(|f| t(13., 19.5).child(f)))
                .children(expected_md.map(|e| {
                    t(12.5, 18.75)
                        .child(
                            div()
                                .id(id(format!("{key}:expected-toggle")))
                                .cursor_pointer()
                                .text_color(theme::faint())
                                .hover(|s| s.text_color(theme::muted()))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if !v.cards.opened.remove(&open_key) {
                                        v.cards.opened.insert(open_key.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(huntaway_a11y::text(if open {
                                    "\u{25be} The answer it expected"
                                } else {
                                    "\u{25b8} The answer it expected"
                                })),
                        )
                        .when(open, |d| d.child(div().mt(px(6.)).child(e)))
                }))
                .a11y(Node::new(Role::Generic).attr("data-testid", "quiz-marked"))
        });
        frame(pending)
            .label(format!("Question {number}"))
            .child(head)
            .child(div().when(!pending, |d| d.opacity(0.9)).child(prompt_md))
            .when_some(hint_md, |d, h| {
                d.child(
                    t(13., 19.5)
                        .mt(px(8.))
                        .flex()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(alpha(tw::amber_500(), 0.25))
                        .bg(alpha(tw::amber_500(), 0.06))
                        .px(px(12.))
                        .py(px(8.))
                        .child(div().mt(px(2.)).flex_none().child(icon(
                            Icon::Lightbulb,
                            14.,
                            tw::amber_300(),
                        )))
                        .child(div().min_w_0().flex_1().child(h))
                        .a11y(Node::new(Role::Generic).attr("data-testid", "quiz-hint")),
                )
            })
            .children(answer_box)
            .children(given_answer)
            .children(marked_box)
            .children(
                self.cards
                    .errors
                    .get(key)
                    .map(|e| div().mt(px(6.)).child(error_line(e))),
            )
            .into_any_element()
    }
}

/// Whether a quiz question is answered in code: a Write or Fix question, or one with starter code.
fn is_code(card: &Value) -> bool {
    field(card, "starter").is_some_and(|s| !s.is_null())
        || matches!(str_of(card, "kind"), Some("write" | "fix"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_board_question_and_how_it_was_answered() {
        let r = json!({
            "id": "legacy:7", "type": "question",
            "questions": [{ "question": "Which?", "options": [{ "label": "A" }, { "label": "B" }] }],
            "metadata": { "question": "Which?", "options": [{ "label": "A" }, { "label": "B", "description": "the other" }], "multi_select": true },
            "resolution": { "outcome": "answer", "answers": { "q": ["B", "my own"] } }
        });
        let q = board_question(&r);
        assert_eq!(q.status, "answered");
        assert_eq!(q.choices, vec!["B"]);
        assert_eq!(q.text.as_deref(), Some("my own"));
        assert!(q.multi && q.other);
        let replied = json!({ "metadata": { "question": "Q" }, "resolution": { "outcome": "cancel", "message": "Replaced by a newer question" } });
        assert_eq!(board_question(&replied).status, "replaced");
        let pending = json!({ "metadata": { "question": "Q", "allow_other": false } });
        let q = board_question(&pending);
        assert_eq!(q.status, "pending");
        assert!(!q.other);
    }
}
