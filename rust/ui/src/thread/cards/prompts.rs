//! Prompts: a tool call asked about, Claude's questions, a plan, the board's own approvals and a Space's sign-ins
//! (items.tsx' `PromptCard`, `PermissionCard` and `PromptRule`; requestCards.tsx; approvalDetails.tsx; SignInsCard.tsx),
//! each answered with `permissions.answer`. The mail and event drafts of the "drafts" experiment (draftCards.tsx) are
//! drawn as the permission they are.

use gpui::{AnyElement, App, Context, IntoElement, ParentElement, Styled, Window};
use gpui::{div, prelude::*, px, rgb};
use huntaway_a11y::A11yExt as _;
use huntaway_editor::{InputStyle, Keys, TextArea, TextInput};
use huntaway_markdown::select::text as selectable;
use huntaway_widgets::controls::{Button, Checkbox};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::super::ThreadView;
use super::super::model::{PromptData, QUESTION_TOOLS, field, list_of, number_of, shown, str_of};
use super::super::tools::{tool_input, tool_meta};
use super::{
    Asked, OnPick, Pick, Tone, attention, choice, error_line, frame, given, header, id,
    other_style, outcome, t, tinted,
};

/// What the user said when dismissing Claude's questions.
const DISMISSED: &str = "The user dismissed these questions without answering them.";
/// The tool of a Space's sign-ins (signIns.ts' `SIGN_INS_TOOL`).
const SIGN_INS_TOOL: &str = "mcp__spaces__space_request_sign_ins";

/// A question as AskUserQuestion asks it (`questionsOf`).
#[derive(Clone, Debug)]
struct Question {
    question: String,
    header: Option<String>,
    options: Vec<Asked>,
    multi: bool,
    /// Codex's: whether it takes an answer of one's own.
    is_other: Option<bool>,
    secret: bool,
}

fn nonempty(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The questions of a question prompt, in a shape the card can trust whatever the agent sent.
fn questions_of(data: &PromptData) -> Vec<Question> {
    list_of(field(&data.input, "questions"))
        .iter()
        .filter(|q| q.is_object())
        .map(|q| Question {
            question: nonempty(field(q, "question")).unwrap_or_else(|| "(no question)".into()),
            header: nonempty(field(q, "header")),
            options: list_of(field(q, "options"))
                .iter()
                .map(|o| match o.as_str() {
                    Some(s) => Asked {
                        label: s.to_owned(),
                        description: None,
                        preview: None,
                    },
                    None => Asked {
                        label: str_of(o, "label").unwrap_or("").to_owned(),
                        description: nonempty(field(o, "description")),
                        preview: nonempty(field(o, "preview")),
                    },
                })
                .filter(|o| !o.label.is_empty())
                .collect(),
            multi: field(q, "multiSelect").and_then(Value::as_bool) == Some(true),
            is_other: field(q, "isOther").and_then(Value::as_bool),
            secret: field(q, "isSecret").and_then(Value::as_bool) == Some(true),
        })
        .collect()
}

/// Who asks: Codex, an ACP agent or Claude (`askerName`).
fn asker(agent: Option<&str>) -> &'static str {
    match agent {
        Some("codex") => "Codex",
        Some("acp") => "The agent",
        _ => "Claude",
    }
}

/// What a question prompt's card keeps: each question's picks, and the current question.
#[derive(Clone, Debug, Default)]
pub(in crate::thread) struct AskDraft {
    picked: Vec<Vec<String>>,
    current: usize,
}

/// What a plan's card keeps: whether it's shown (and for which state of the card), the feedback being written, the
/// mode picked.
#[derive(Clone, Debug, Default)]
pub(in crate::thread) struct PlanState {
    expanded: Option<(bool, bool)>,
    asking: bool,
    mode: Option<String>,
}

/// The modes a thread carries on in once its plan's approved.
const AFTER_PLAN: [&str; 4] = ["default", "acceptEdits", "auto", "bypassPermissions"];

/// A permission mode as the board names it (`PERMISSION_MODES`).
fn mode_label(m: &str) -> &str {
    match m {
        "default" => "Ask",
        "acceptEdits" => "Accept edits",
        "auto" => "Auto",
        "plan" => "Plan",
        "dontAsk" => "Don't ask",
        "bypassPermissions" => "Bypass",
        other => other,
    }
}

/// A plan's title: its first line if that's a heading, without a leading "Plan:".
fn plan_title(plan: &str) -> String {
    let first = plan
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if !first.starts_with('#') {
        return String::new();
    }
    let t = first.trim_start_matches('#').trim_start();
    let t = if t.len() >= 5 && t[..5].eq_ignore_ascii_case("plan:") {
        t[5..].trim_start()
    } else {
        t
    };
    t.trim().to_owned()
}

/// A plan without its title (shown above it).
fn without_title(plan: &str) -> String {
    let lines: Vec<&str> = plan.split('\n').collect();
    match lines.iter().position(|l| !l.trim().is_empty()) {
        Some(i) if !plan_title(plan).is_empty() => {
            let rest = lines[i + 1..].join("\n");
            // `.replace(/^\s*\n/, "")`: the blank lines after the title.
            match rest.find('\n') {
                Some(nl) if rest[..nl].trim().is_empty() => {
                    let mut r = &rest[..];
                    while let Some(nl) = r.find('\n') {
                        if r[..nl].trim().is_empty() {
                            r = &r[nl + 1..];
                        } else {
                            break;
                        }
                    }
                    r.to_owned()
                }
                _ => rest,
            }
        }
        _ => plan.to_owned(),
    }
}

impl ThreadView {
    /// A permission prompt (items.tsx' `PromptCard`): a question or a plan gets its own card, the board's approvals
    /// theirs, a Space's sign-ins theirs; anything else is a tool call to allow or deny.
    pub(super) fn render_prompt(
        &mut self,
        key: &str,
        data: &PromptData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match data.kind.as_deref() {
            Some("project") => return self.render_project_approval(key, data, cx),
            Some("delete_task") => return self.render_deletion(key, data, cx),
            Some("automation" | "workflow") if field(&data.input, "workflow").is_some() => {
                return self.render_workflow_approval(key, data, cx);
            }
            Some("automation") => {
                let title = if str_of(&data.input, "op") == Some("delete") {
                    "Delete an automation?"
                } else {
                    "Approve an automation?"
                };
                return self.approval_card(
                    key,
                    data,
                    div().child(huntaway_a11y::text(title)).into_any_element(),
                    None,
                    false,
                    None,
                    None,
                    cx,
                );
            }
            _ => {}
        }
        if QUESTION_TOOLS.contains(&data.tool_name.as_str()) && !questions_of(data).is_empty() {
            return self.render_ask(key, data, window, cx);
        }
        if data.tool_name == "ExitPlanMode" {
            return self.render_plan(key, data, window, cx);
        }
        if data.kind.is_none() && data.tool_name == SIGN_INS_TOOL {
            return self.render_sign_ins(key, data, cx);
        }
        // HE-23: with the experiment on, a mail to send or an event to make or change is shown as one.
        if data.kind.is_none()
            && self
                .client
                .board()
                .get()
                .experiments()
                .iter()
                .any(|e| e == "draft_cards")
            && let Some(draft) = super::drafts::draft_of(&data.tool_name, &data.input)
        {
            return self.render_draft(key, data, draft, window, cx);
        }
        self.render_permission(key, data, cx)
    }

    /// Which subagent asked (its link opens its thread), unless its thread is the one shown (`PromptFrom`).
    pub(super) fn prompt_from(
        &self,
        data: &PromptData,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let from_id = self.model.call_parent.get(data.tool_use_id.as_deref()?)?;
        if self.viewing.as_ref() == Some(from_id) {
            return None;
        }
        let sub = self.model.subagents.get(from_id)?.clone();
        let show = from_id.clone();
        Some(
            div()
                .id(id(format!("from:{}", data.request_id)))
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(theme::faint())
                .hover(|s| s.text_color(theme::muted()))
                .on_click(cx.listener(move |v, _, _, cx| v.show_subagent(Some(show.clone()), cx)))
                .child(icon(Icon::Bot, 12., theme::faint()))
                .child(
                    div()
                        .truncate()
                        .child(huntaway_a11y::text(format!("from {}", sub.title()))),
                )
                .titled(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button),
                    "Open the subagent's thread",
                )
                .into_any_element(),
        )
    }

    /// `PermissionCard`: Allow, Always allow (in this thread) and Deny while it waits, the call's input shown.
    fn render_permission(
        &mut self,
        key: &str,
        data: &PromptData,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = data.status == "pending";
        let busy = self.busy(key).is_some();
        let m = tool_meta(&data.tool_name, &data.input, self.cwd.as_deref());
        let from = self.prompt_from(data, cx);
        let status_pill = (!pending).then(|| {
            let tone = match data.status.as_str() {
                "allowed" => Tone::Good,
                "denied" => Tone::Bad,
                _ => Tone::Plain,
            };
            outcome(tone, data.status.clone())
        });
        let head = t(13., 19.5)
            .mb(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(
                Icon::ShieldQuestion,
                15.,
                if pending {
                    attention()
                } else {
                    theme::faint().into()
                },
            ))
            .child(
                div()
                    .flex()
                    .text_color(if pending { theme::fg() } else { theme::muted() })
                    .child(huntaway_a11y::text(if pending {
                        format!("{} wants to use\u{a0}", asker(data.agent.as_deref()))
                    } else {
                        "Permission for\u{a0}".to_owned()
                    }))
                    .child(
                        div()
                            .mono()
                            .child(huntaway_a11y::text(data.tool_name.clone())),
                    ),
            )
            .children(from)
            .children(status_pill);
        let body = if pending {
            tool_input(
                &format!("prompt:{key}"),
                &data.tool_name,
                &data.input,
                &self.drift,
            )
        } else {
            t(12., 18.)
                .truncate()
                .mono()
                .text_color(theme::faint())
                .child(selectable("summary", m.summary))
                .into_any_element()
        };
        let buttons = pending.then(|| {
            let (allow, always, deny) = (
                self.decide(key, data, "allow"),
                self.decide(key, data, "allow_always"),
                self.decide(key, data, "deny"),
            );
            div()
                .mt(px(12.))
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    Button::new(id(format!("{key}:allow")))
                        .small()
                        .primary()
                        .disabled(busy)
                        .icon(Icon::Check, 13.)
                        .label("Allow")
                        .on_click(move |_, _, cx| allow(cx)),
                )
                .when(data.rule.is_none(), |d| {
                    d.child(
                        Button::new(id(format!("{key}:always")))
                            .small()
                            .disabled(busy)
                            .label(format!("Always allow {} for this thread", data.tool_name))
                            .on_click(move |_, _, cx| always(cx)),
                    )
                })
                .child(
                    Button::new(id(format!("{key}:deny")))
                        .small()
                        .danger()
                        .disabled(busy)
                        .label("Deny")
                        .on_click(move |_, _, cx| deny(cx)),
                )
                .children(self.cards.errors.get(key).map(|e| error_line(e)))
        });
        tinted(pending, false)
            .child(head)
            .child(body)
            .children(prompt_rule(data, pending))
            .children(skipped_line(&data.status))
            .children(buttons)
            .into_any_element()
    }

    /// A button's answer to a prompt with just a decision.
    fn decide(
        &self,
        key: &str,
        data: &PromptData,
        decision: &'static str,
    ) -> impl Fn(&mut App) + 'static {
        let this = self.entity.clone();
        let (key, request) = (key.to_owned(), data.request_id.clone());
        move |cx| {
            let _ = this.update(cx, |v, cx| {
                v.answer_prompt(
                    &key,
                    decision,
                    &request,
                    json!({ "decision": decision }),
                    cx,
                )
            });
        }
    }

    // ---------- AskUserQuestion, and Codex's questions ----------

    fn ask_state(&mut self, key: &str, n: usize) -> &mut AskDraft {
        let d = self.cards.asks.entry(key.to_owned()).or_default();
        if d.picked.len() != n {
            d.picked.resize(n, vec![]);
        }
        d
    }

    /// A question's answer as it stands: a typed answer goes with the options ticked, or in place of the one picked.
    fn ask_answers(&self, key: &str, questions: &[Question], cx: &App) -> Vec<Vec<String>> {
        let draft = self.cards.asks.get(key);
        questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let picked = draft
                    .and_then(|d| d.picked.get(i))
                    .cloned()
                    .unwrap_or_default();
                let other = self.input_text(&format!("{key}/other/{i}"), cx);
                let typed: Vec<String> = if other.trim().is_empty() {
                    vec![]
                } else {
                    vec![other.trim().to_owned()]
                };
                if q.multi {
                    picked.into_iter().chain(typed).collect()
                } else if !typed.is_empty() {
                    typed
                } else {
                    picked
                }
            })
            .collect()
    }

    fn ask_submit(
        &mut self,
        key: &str,
        data: &PromptData,
        answers: Vec<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let request = data.request_id.clone();
        self.answer_prompt(
            key,
            "submit",
            &request,
            json!({ "decision": "allow", "answers": answers }),
            cx,
        );
    }

    /// Picking `label` in question `i`: ticked or not in a question of several picks; else picked, which answers a lone
    /// question outright, and moves on to the next unanswered one.
    fn ask_pick(
        &mut self,
        key: &str,
        data: &PromptData,
        i: usize,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        let questions = questions_of(data);
        let Some(q) = questions.get(i) else { return };
        if self.busy(key).is_some() {
            return;
        }
        let n = questions.len();
        if q.multi {
            let d = self.ask_state(key, n);
            let p = &mut d.picked[i];
            if let Some(at) = p.iter().position(|x| x == label) {
                p.remove(at);
            } else {
                p.push(label.to_owned());
            }
            cx.notify();
            return;
        }
        self.ask_state(key, n).picked[i] = vec![label.to_owned()];
        if let Some(input) = self.cards.inputs.get(&format!("{key}/other/{i}")).cloned() {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        if n == 1 {
            self.ask_submit(key, data, vec![vec![label.to_owned()]], cx);
            return;
        }
        let answers = self.ask_answers(key, &questions, cx);
        let next = (i + 1..n).find(|&j| answers[j].is_empty()).unwrap_or(i);
        self.ask_state(key, n).current = next;
        cx.notify();
    }

    /// What key `n` does in a question prompt's card that waits.
    pub(super) fn ask_digit(&self, key: &str, data: &PromptData, n: usize) -> Option<Pick> {
        if !QUESTION_TOOLS.contains(&data.tool_name.as_str()) {
            return None;
        }
        let msg = key.parse::<i64>().unwrap_or(0);
        let open = data.status == "pending" || (data.status == "expired" && !self.moved_on(msg));
        if !open || self.busy(key).is_some() {
            return None;
        }
        let questions = questions_of(data);
        let current = self.cards.asks.get(key).map_or(0, |d| d.current);
        let label = questions
            .get(current)
            .and_then(|q| q.options.get(n.wrapping_sub(1)))
            .map(|o| o.label.clone());
        let (key, data) = (key.to_owned(), data.clone());
        Some(Box::new(move |v, _, cx| {
            if let Some(label) = label {
                v.ask_pick(&key, &data, current, &label, cx);
            }
        }))
    }

    /// `AskCard`: the questions of Claude's AskUserQuestion (or Codex's request_user_input).
    fn render_ask(
        &mut self,
        key: &str,
        data: &PromptData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let questions = questions_of(data);
        let msg = key.parse::<i64>().unwrap_or(0);
        let moved_on = self.moved_on(msg);
        let codex = matches!(data.agent.as_deref(), Some("codex" | "acp"))
            || data.tool_name == "request_user_input";
        let late = data.status == "expired" && !moved_on;
        let open = data.status == "pending" || late;
        let busy = self.busy(key).is_some();
        let n = questions.len();
        let draft = self.ask_state(key, n).clone();
        let answers = self.ask_answers(key, &questions, cx);
        let complete = answers.iter().all(|a| !a.is_empty());
        let who = if data.agent.as_deref() == Some("acp") {
            "The agent"
        } else if codex {
            "Codex"
        } else {
            "Claude"
        };
        let said = if open {
            if n == 1 {
                format!("{who} asks")
            } else {
                format!("{who} asks {n} questions")
            }
        } else if n == 1 {
            format!("{who} asked a question")
        } else {
            format!("{who} asked {n} questions")
        };
        let pill = (!open).then(|| match data.status.as_str() {
            "allowed" => outcome(
                Tone::Good,
                if data.late {
                    "answered by message"
                } else {
                    "answered"
                },
            ),
            "denied" => {
                let dismissed = data
                    .note
                    .as_deref()
                    .is_none_or(|n| n.starts_with("The user dismissed"));
                outcome(Tone::Bad, if dismissed { "dismissed" } else { "declined" })
            }
            s => outcome(
                Tone::Plain,
                if s == "expired" && moved_on {
                    "not answered".to_owned()
                } else {
                    s.to_owned()
                },
            ),
        });
        let head = header(Icon::MessageCircleQuestion, open)
            .mb(px(8.))
            .child(huntaway_a11y::text(said))
            .children(self.prompt_from(data, cx))
            .children(pill);
        let mut list = div().flex().flex_col().gap(px(12.));
        for (i, q) in questions.iter().enumerate() {
            self.line(20.25);
            let picked_now = draft.picked.get(i).cloned().unwrap_or_default();
            let other_name = format!("{key}/other/{i}");
            let other = self.input_text(&other_name, cx);
            let given_now = data.answers.as_ref().and_then(|a| a.get(i)).cloned();
            let active = open && i == draft.current && n > 1;
            let takes_other = !codex || q.is_other != Some(false) || q.options.is_empty();
            let picked: Vec<String> = if open {
                if q.multi || other.trim().is_empty() {
                    picked_now.clone()
                } else {
                    vec![]
                }
            } else {
                given_now.clone().unwrap_or_default()
            };
            let preview = q
                .options
                .iter()
                .find(|o| picked.contains(&o.label) && o.preview.is_some())
                .and_then(|o| o.preview.clone());
            let qline = div()
                .mb(px(4.))
                .flex()
                .items_baseline()
                .gap(px(8.))
                .when_some(q.header.clone(), |d, h| {
                    d.child(
                        t(11., 16.5)
                            .flex_none()
                            .rounded(px(4.))
                            .bg(white(0.06))
                            .px(px(6.))
                            .py(px(1.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(h)),
                    )
                })
                .child(
                    t(13.5, 20.25)
                        .semibold()
                        .text_color(if open { theme::fg() } else { theme::muted() })
                        .child(selectable("question", q.question.clone())),
                )
                .when(q.multi && open, |d| {
                    d.child(
                        t(11., 16.5)
                            .flex_none()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("pick any")),
                    )
                });
            let mut options = div().flex().flex_col().gap(px(6.));
            for (j, o) in q.options.iter().enumerate() {
                self.line(19.5);
                let on_pick: OnPick = open.then(|| {
                    let this = self.entity.clone();
                    let (key, data, label) = (key.to_owned(), data.clone(), o.label.clone());
                    Box::new(move |_: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |v, cx| v.ask_pick(&key, &data, i, &label, cx));
                    }) as Box<dyn Fn(&mut Window, &mut App)>
                });
                options = options.child(choice(
                    format!("{key}:q{i}:o{j}").into(),
                    o,
                    j + 1,
                    picked.contains(&o.label),
                    q.multi,
                    open && (i == draft.current || n == 1),
                    busy,
                    on_pick,
                ));
            }
            let other_field = (open && takes_other).then(|| {
                let placeholder = if q.options.is_empty() {
                    "Your answer"
                } else if q.multi {
                    "Something else too (optional)"
                } else {
                    "Other: your own answer"
                };
                let secret = q.secret;
                let label = format!("Your own answer to: {}", q.question);
                let input = self.card_input(other_name.clone(), window, cx, move |w, cx| {
                    TextInput::new(w, cx)
                        .with_style(other_style())
                        .with_placeholder(placeholder)
                        .with_password(secret)
                        .with_label(label)
                });
                div().mt(px(6.)).child(input)
            });
            let typed_given = (!open)
                .then_some(given_now.as_ref())
                .flatten()
                .map(|g| {
                    g.iter()
                        .filter(|a| !q.options.iter().any(|o| &o.label == *a))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .filter(|v| !v.is_empty());
            let none_given = !open && given_now.as_ref().is_some_and(Vec::is_empty);
            let this = self.entity.clone();
            let k = key.to_owned();
            list = list.child(
                div()
                    .id(id(format!("{key}:q{i}")))
                    .rounded(px(6.))
                    .when(n > 1, |d| {
                        d.border_l_2()
                            .py(px(2.))
                            .pl(px(10.))
                            .border_color(if active {
                                theme::accent()
                            } else {
                                theme::line()
                            })
                    })
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                        if open {
                            let _ = this.update(cx, |v, cx| {
                                if let Some(d) = v.cards.asks.get_mut(&k) {
                                    d.current = i;
                                }
                                cx.notify();
                            });
                        }
                    })
                    .child(qline)
                    .child(options)
                    .when_some(preview, |d, p| {
                        d.child(
                            t(12., 17.4)
                                .id("preview")
                                .mt(px(6.))
                                .max_h(px(240.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme::line())
                                .bg(rgb(0x0c0c10))
                                .p(px(8.))
                                .mono()
                                .text_color(rgb(0xc9c9d6))
                                .child(selectable("text", p)),
                        )
                    })
                    .children(other_field)
                    .when_some(typed_given, |d, g| {
                        d.child(given("answer", g.join(", ")).mt(px(6.)))
                    })
                    .when(none_given, |d| {
                        d.child(
                            t(12., 18.)
                                .mt(px(4.))
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("(no answer)")),
                        )
                    }),
            );
        }
        let keys_hint = questions
            .get(draft.current)
            .is_some_and(|q| !q.options.is_empty());
        let buttons = open.then(|| {
            let this = self.entity.clone();
            let (k, d) = (key.to_owned(), data.clone());
            let qs = questions.clone();
            let submit = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |v, cx| {
                    let answers = v.ask_answers(&k, &qs, cx);
                    v.ask_submit(&k, &d, answers, cx);
                });
            };
            let this = self.entity.clone();
            let (k2, req) = (key.to_owned(), data.request_id.clone());
            let dismiss = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |v, cx| {
                    v.answer_prompt(
                        &k2,
                        "dismiss",
                        &req,
                        json!({ "decision": "deny", "message": DISMISSED }),
                        cx,
                    )
                });
            };
            div()
                .mt(px(12.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new(id(format!("{key}:submit")))
                        .small()
                        .primary()
                        .disabled(busy || !complete)
                        .icon(Icon::Send, 13.)
                        .label(if late {
                            "Send answers"
                        } else if n == 1 {
                            "Answer"
                        } else {
                            "Submit answers"
                        })
                        .on_click(submit),
                )
                .when(!late, |d| {
                    d.child(
                        Button::new(id(format!("{key}:dismiss")))
                            .small()
                            .disabled(busy)
                            .icon(Icon::X, 13.)
                            .label("Dismiss")
                            .title("Tell the agent you won't answer these")
                            .on_click(dismiss),
                    )
                })
                .child(
                    t(11.5, 17.25)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(if keys_hint {
                            "Keys 1\u{2013}9 pick an answer."
                        } else {
                            ""
                        })),
                )
                .children(self.cards.errors.get(key).map(|e| error_line(e)))
        });
        frame(open).label(format!("Questions from {who}"))
            .child(head)
            .when(late, |d| {
                d.child(late_note(
                    "The agent's run ended before these were answered. Your answers go to it as your message.",
                ))
            })
            .child(list)
            .children(buttons)
            .into_any_element()
    }

    // ---------- ExitPlanMode ----------

    /// The mode the plan carries on in unless another's picked, and the modes offered, with the thread's own and the
    /// default it inherits.
    fn plan_modes(&self) -> (String, Option<String>, String) {
        let mode_str = |m: &huntaway_protocol::contracts::task::PermissionMode| {
            serde_json::to_value(m)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default()
        };
        let task = self.task.as_ref();
        let board = self.client.board().get();
        let project = task
            .and_then(|t| t.project_id.as_deref())
            .and_then(|pid| board.projects.iter().find(|p| p.item.id == pid))
            .and_then(|p| p.item.permission_mode.as_ref().map(mode_str));
        let host_mode = self
            .client
            .host_board(&self.host)
            .get()
            .and_then(|h| h.settings.default_permission_mode.as_ref().map(mode_str));
        let inherited = project.or(host_mode).unwrap_or_else(|| "default".into());
        let own = task
            .and_then(|t| t.permission_mode.as_ref().map(mode_str))
            .filter(|m| m != "plan");
        let start = own.clone().unwrap_or_else(|| {
            if inherited == "plan" {
                "default".into()
            } else {
                inherited.clone()
            }
        });
        (start, own, inherited)
    }

    /// `PlanCard`: the plan as Markdown; Approve (into the mode picked beside it) and Keep planning (with feedback).
    fn render_plan(
        &mut self,
        key: &str,
        data: &PromptData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plan = str_of(&data.input, "plan").unwrap_or("").to_owned();
        let msg = key.parse::<i64>().unwrap_or(0);
        let moved_on = self.moved_on(msg);
        let late = data.status == "expired" && !moved_on;
        let open = data.status == "pending" || late;
        let busy = self.busy(key).is_some();
        let (start, own, inherited) = self.plan_modes();
        let state = self.cards.plans.entry(key.to_owned()).or_default();
        // Shown while it waits, folded once answered (and again each time that changes).
        let expanded = match state.expanded {
            Some((was_open, shown)) if was_open == open => shown,
            _ => {
                state.expanded = Some((open, open));
                open
            }
        };
        let asking = state.asking;
        let mode = state.mode.clone().unwrap_or(start);
        let title = plan_title(&plan);
        let pill = (!open).then(|| match data.status.as_str() {
            "allowed" => outcome(
                Tone::Good,
                if data.late {
                    "approved by message"
                } else {
                    "approved"
                },
            ),
            "denied" => outcome(Tone::Plain, "kept planning"),
            s => outcome(
                Tone::Plain,
                if s == "expired" && moved_on {
                    "not answered".to_owned()
                } else {
                    s.to_owned()
                },
            ),
        });
        let head = header(Icon::Map, open)
            .mb(px(8.))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .truncate()
                    .child(huntaway_a11y::text(if open {
                        "Plan ready for approval"
                    } else {
                        "Plan"
                    }))
                    .when(!title.is_empty(), |d| {
                        d.child(
                            div()
                                .ml(px(6.))
                                .text_color(if open { theme::fg() } else { theme::muted() })
                                .child(huntaway_a11y::text(title.clone())),
                        )
                    }),
            )
            .children(self.prompt_from(data, cx))
            .children(pill);
        let toggle = |v: &mut ThreadView, k: &str, to: bool, cx: &mut Context<ThreadView>| {
            if let Some(s) = v.cards.plans.get_mut(k)
                && let Some((o, _)) = s.expanded
            {
                s.expanded = Some((o, to));
            }
            cx.notify();
        };
        let body = if expanded {
            let md = (!plan.is_empty())
                .then(|| self.markdown(&format!("{key}/plan"), &without_title(&plan), cx));
            let k = key.to_owned();
            div()
                .relative()
                .child(
                    div()
                        .id(id(format!("{key}:plan")))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(theme::panel_2())
                        .px(px(14.))
                        .py(px(10.))
                        .when(open, |d| d.max_h(px(448.)).overflow_y_scroll())
                        .map(|d| match md {
                            Some(md) => d.child(md),
                            None => d.child(
                                t(12., 18.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text("(The plan is empty.)")),
                            ),
                        }),
                )
                .when(!open, |d| {
                    d.child(
                        t(12., 18.)
                            .id(id(format!("{key}:hide")))
                            .mt(px(4.))
                            .text_color(theme::faint())
                            .hover(|s| s.text_color(theme::muted()))
                            .on_click(cx.listener(move |v, _, _, cx| toggle(v, &k, false, cx)))
                            .child(huntaway_a11y::text("Hide the plan")),
                    )
                })
                .into_any_element()
        } else {
            let k = key.to_owned();
            t(12., 18.)
                .id(id(format!("{key}:show")))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(theme::faint())
                .hover(|s| s.text_color(theme::muted()))
                .on_click(cx.listener(move |v, _, _, cx| toggle(v, &k, true, cx)))
                .child(icon(Icon::ChevronRight, 12., theme::faint()))
                .child(huntaway_a11y::text("Show the plan"))
                .into_any_element()
        };
        let feedback_given = (!open)
            .then(|| data.feedback.clone())
            .flatten()
            .map(|f| given("feedback", f).mt(px(8.)));
        let set_asking = |v: &mut ThreadView, k: &str, on: bool, cx: &mut Context<ThreadView>| {
            v.cards.plans.entry(k.to_owned()).or_default().asking = on;
            cx.notify();
        };
        let buttons = (open && !asking).then(|| {
            let mut modes: Vec<String> = AFTER_PLAN.iter().map(|m| (*m).to_owned()).collect();
            if !modes.contains(&mode) {
                modes.push(mode.clone());
            }
            let options = modes
                .iter()
                .map(|m| {
                    let suffix = if own.as_deref() == Some(m) {
                        " (this thread's)"
                    } else if *m == inherited {
                        " (thread default)"
                    } else {
                        ""
                    };
                    SelectOption::new(m.clone(), format!("{}{suffix}", mode_label(m)))
                })
                .collect();
            let (k, req, chosen) = (key.to_owned(), data.request_id.clone(), mode.clone());
            let k2 = key.to_owned();
            let k3 = key.to_owned();
            div()
                .mt(px(12.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new(id(format!("{key}:approve")))
                        .small()
                        .primary()
                        .disabled(busy)
                        .icon(Icon::Check, 13.)
                        .label("Approve")
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.answer_prompt(
                                &k,
                                "approve",
                                &req,
                                json!({ "decision": "allow", "mode": chosen }),
                                cx,
                            )
                        })),
                )
                .child(
                    t(12., 18.)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("and continue in"))
                        .child(
                            // `h-7 rounded-md border border-line bg-raised px-1.5 text-[12px] text-fg`.
                            Select::new(id(format!("{key}:mode")), mode.clone(), options)
                                .h(px(28.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme::line())
                                .bg(theme::raised())
                                .px(px(6.))
                                .text_px(12.)
                                .text_color(theme::fg())
                                .disabled(busy)
                                .aria_label("Mode to continue in")
                                .on_change({
                                    let this = self.entity.clone();
                                    move |m, _, cx| {
                                        let m = m.to_string();
                                        let _ = this.update(cx, |v, cx| {
                                            v.cards.plans.entry(k2.clone()).or_default().mode =
                                                Some(m);
                                            cx.notify();
                                        });
                                    }
                                }),
                        ),
                )
                .child(
                    Button::new(id(format!("{key}:keep")))
                        .small()
                        .disabled(busy)
                        .label("Keep planning")
                        .on_click(cx.listener(move |v, _, _, cx| set_asking(v, &k3, true, cx))),
                )
                .children(self.cards.errors.get(key).map(|e| error_line(e)))
        });
        let form = (open && asking).then(|| {
            let input = self.card_input(format!("{key}/feedback"), window, cx, |w, cx| {
                TextArea::new(w, cx)
                    .with_style(InputStyle {
                        min_lines: 3,
                        ..InputStyle::textarea()
                    })
                    .with_keys(Keys {
                        secondary_enter: huntaway_editor::EnterKey::Emit,
                        escape: huntaway_editor::EnterKey::Emit,
                        ..Keys::area()
                    })
                    .with_placeholder("What should change? (optional)")
                    .with_label("What should change in the plan")
            });
            input.update(cx, |i, cx| {
                if !i.is_focused(window) && i.text().is_empty() {
                    i.focus(window, cx);
                }
            });
            let k = key.to_owned();
            let k2 = key.to_owned();
            let req = data.request_id.clone();
            div()
                .mt(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(input)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Button::new(id(format!("{key}:send-feedback")))
                                .small()
                                .primary()
                                .disabled(busy)
                                .icon(Icon::Send, 13.)
                                .label("Keep planning")
                                .on_click(
                                    cx.listener(move |v, _, _, cx| v.keep_planning(&k, &req, cx)),
                                ),
                        )
                        .child(
                            Button::new(id(format!("{key}:cancel")))
                                .small()
                                .ghost()
                                .disabled(busy)
                                .label("Cancel")
                                .on_click(
                                    cx.listener(move |v, _, _, cx| set_asking(v, &k2, false, cx)),
                                ),
                        )
                        .children(self.cards.errors.get(key).map(|e| error_line(e))),
                )
        });
        let continued = (!open && data.status == "allowed")
            .then(|| data.mode.clone())
            .flatten()
            .map(|m| {
                t(12., 18.)
                    .mt(px(6.))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!(
                        "Continued in {}.",
                        mode_label(&m)
                    )))
            });
        frame(open).label("Plan from the agent")
            .child(head)
            .when(late, |d| {
                d.child(late_note(
                    "The agent's run ended before the plan was answered. Your answer goes to it as your message.",
                ))
            })
            .child(body)
            .children(feedback_given)
            .children(buttons)
            .children(form)
            .children(continued)
            .into_any_element()
    }

    /// Keep planning: the plan sent back with what the user wrote.
    fn keep_planning(&mut self, key: &str, request: &str, cx: &mut Context<Self>) {
        let feedback = self
            .input_text(&format!("{key}/feedback"), cx)
            .trim()
            .to_owned();
        self.answer_prompt(
            key,
            "keep",
            request,
            json!({ "decision": "deny", "feedback": feedback }),
            cx,
        );
    }

    /// A key pressed in a plan's feedback: Ctrl+Enter sends it, Escape goes back.
    pub(super) fn plan_key(&mut self, key: &str, submit: bool, cx: &mut Context<Self>) {
        if !submit {
            self.cards.plans.entry(key.to_owned()).or_default().asking = false;
            cx.notify();
            return;
        }
        let request = self.model.items.iter().find_map(|r| match &**r {
            super::super::model::Row::Permission { key: k, data } if k == key => {
                Some(data.request_id.clone())
            }
            _ => None,
        });
        if let Some(request) = request {
            self.keep_planning(key, &request, cx);
        }
    }

    /// Enter in a question's own answer: the answers sent, once each question has one.
    pub(super) fn ask_enter(&mut self, key: &str, cx: &mut Context<Self>) {
        let data = self.model.items.iter().find_map(|r| match &**r {
            super::super::model::Row::Permission { key: k, data } if k == key => Some(data.clone()),
            _ => None,
        });
        let Some(data) = data else { return };
        let questions = questions_of(&data);
        let answers = self.ask_answers(key, &questions, cx);
        if answers.iter().all(|a| !a.is_empty()) {
            self.ask_submit(key, &data, answers, cx);
        }
    }

    // ---------- the board's own approvals ----------

    /// `ApprovalCard`: what one of the board's own approvals asks (`detail` while it waits or once opened, else
    /// `summary`, which opens it), Approve and Deny while it waits, its answer once given.
    #[allow(clippy::too_many_arguments)]
    fn approval_card(
        &mut self,
        key: &str,
        data: &PromptData,
        title: AnyElement,
        ico: Option<Icon>,
        deletion: bool,
        detail: Option<AnyElement>,
        summary: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = data.status == "pending";
        let busy = self.busy(key).is_some();
        let opened = self.cards.opened.contains(key);
        let ico = ico.unwrap_or(if deletion {
            Icon::Trash2
        } else {
            Icon::ShieldAlert
        });
        let shortly = summary.or_else(|| nonempty(field(&data.input, "reason")));
        let has_detail = detail.is_some();
        let answer = (!pending).then(|| {
            let (tone, said) = match data.status.as_str() {
                "allowed" => (
                    Tone::Good,
                    if deletion { "confirmed" } else { "approved" }.to_owned(),
                ),
                "denied" if deletion => (Tone::Bad, "kept".to_owned()),
                "denied" => (Tone::Bad, "denied".to_owned()),
                s => (Tone::Plain, s.to_owned()),
            };
            outcome(tone, said)
        });
        let head = t(13., 19.5)
            .mb(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(
                ico,
                15.,
                match (pending, deletion) {
                    (true, true) => tw::red_400().into(),
                    (true, false) => attention(),
                    _ => theme::faint().into(),
                },
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(if pending { theme::fg() } else { theme::muted() })
                    .child(title),
            )
            .children(answer);
        let middle = match (detail, shortly) {
            (Some(d), _) if pending || opened => Some(d),
            (_, Some(s)) if !has_detail => Some(
                t(12., 18.)
                    .truncate()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(s))
                    .into_any_element(),
            ),
            (_, Some(s)) => {
                let k = key.to_owned();
                Some(
                    t(12., 18.)
                        .id(id(format!("{key}:open")))
                        .truncate()
                        .text_color(theme::faint())
                        .hover(|st| st.text_color(theme::muted()))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.cards.opened.insert(k.clone());
                            cx.notify();
                        }))
                        .child(huntaway_a11y::text(s))
                        .into_any_element(),
                )
            }
            _ => None,
        };
        let buttons = pending.then(|| {
            let (allow, deny) = (
                self.decide(key, data, "allow"),
                self.decide(key, data, "deny"),
            );
            div()
                .mt(px(12.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new(id(format!("{key}:allow")))
                        .small()
                        .variant(if deletion {
                            huntaway_widgets::controls::Variant::Danger
                        } else {
                            huntaway_widgets::controls::Variant::Primary
                        })
                        .disabled(busy)
                        .icon(Icon::Check, 13.)
                        .label(if deletion { "Delete" } else { "Approve" })
                        .on_click(move |_, _, cx| allow(cx)),
                )
                .child(
                    Button::new(id(format!("{key}:deny")))
                        .small()
                        .disabled(busy)
                        .label(if deletion { "Keep it" } else { "Deny" })
                        .on_click(move |_, _, cx| deny(cx)),
                )
                .children(self.cards.errors.get(key).map(|e| error_line(e)))
        });
        tinted(pending, deletion)
            .child(head)
            .children(middle)
            .children(skipped_line(&data.status))
            .children(buttons)
            .into_any_element()
    }

    fn render_project_approval(
        &mut self,
        key: &str,
        data: &PromptData,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let i = &data.input;
        let project_name = field(i, "project")
            .map(|p| shown(field(p, "name")))
            .unwrap_or_default();
        if data.tool_name == "create_project" {
            let readable = field(i, "repo_path").is_some() && field(i, "project").is_some();
            let title = titled("Add the project", &project_name);
            let detail = readable.then(|| creation_detail(i));
            let summary = str_of(i, "repo_path").map(str::to_owned);
            return self.approval_card(
                key,
                data,
                title,
                Some(Icon::FolderPlus),
                false,
                detail,
                summary,
                cx,
            );
        }
        let changes = list_of(field(i, "changes"));
        let readable =
            field(i, "project").is_some() && field(i, "changes").is_some_and(Value::is_array);
        let title = titled("Change the project", &project_name);
        let detail = readable.then(|| change_detail(i));
        let summary = Some(
            changes
                .iter()
                .map(|c| shown(field(c, "field")))
                .collect::<Vec<_>>()
                .join(", "),
        );
        self.approval_card(key, data, title, None, false, detail, summary, cx)
    }

    fn render_deletion(
        &mut self,
        key: &str,
        data: &PromptData,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = field(&data.input, "delete");
        let name = d
            .map(|d| {
                let (k, title) = (shown(field(d, "key")), shown(field(d, "title")));
                format!(
                    "{k}{}{title}",
                    if !k.is_empty() && !title.is_empty() {
                        " "
                    } else {
                        ""
                    }
                )
            })
            .unwrap_or_default();
        let title = titled("Delete the task", &name);
        let detail = d.map(|_| deletion_detail(&data.input));
        self.approval_card(key, data, title, None, true, detail, None, cx)
    }

    fn render_workflow_approval(
        &mut self,
        key: &str,
        data: &PromptData,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let i = &data.input;
        let op = str_of(i, "op").unwrap_or("create");
        let w = field(i, "workflow");
        let name = w.map(|w| shown(field(w, "name"))).unwrap_or_default();
        let project = field(i, "project")
            .map(|p| shown(field(p, "name")))
            .unwrap_or_default();
        let what = match op {
            "create" => "Add the workflow",
            "update" => "Change the workflow",
            "delete" => "Delete the workflow",
            _ => "Change the workflow",
        };
        let title = div()
            .flex()
            .child(huntaway_a11y::text(format!("{what}\u{a0}")))
            .child(div().medium().child(huntaway_a11y::text(name)))
            .child(huntaway_a11y::text(if op == "create" {
                format!(" to {project}")
            } else {
                format!(" in {project}")
            }))
            .into_any_element();
        // G5.3: the workflow's steps (`WorkflowChangeDetail`), and the reason or else what it does.
        let change = crate::workflows::steps::change_of(i);
        let summary = change
            .as_ref()
            .and_then(crate::workflows::steps::summary)
            .or_else(|| nonempty(field(i, "reason")));
        let detail = change.as_ref().map(crate::workflows::steps::change_detail);
        self.approval_card(
            key,
            data,
            title,
            Some(if op == "delete" {
                Icon::Trash2
            } else {
                Icon::Workflow
            }),
            op == "delete",
            detail,
            summary,
            cx,
        )
    }

    // ---------- a Space's sign-ins ----------

    /// `SignInsCard`: the sites offered with their cookie counts, ticked as the agent asked; the ticked ones go.
    fn render_sign_ins(
        &mut self,
        key: &str,
        data: &PromptData,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let i = &data.input;
        let s = |a: &str, b: &str| {
            nonempty(field(i, a))
                .or_else(|| nonempty(field(i, b)))
                .unwrap_or_default()
        };
        let (space, browser, profile) = (
            s("space_name", "space"),
            s("browser_label", "browser"),
            s("profile_label", "profile"),
        );
        let offered: Vec<(String, f64, f64, bool)> = list_of(field(i, "offered"))
            .iter()
            .filter_map(|o| {
                Some((
                    str_of(o, "site")?.to_owned(),
                    number_of(field(o, "cookie_count")).unwrap_or(0.),
                    number_of(field(o, "storage_count")).unwrap_or(0.),
                    field(o, "identity_provider").and_then(Value::as_bool) == Some(true),
                ))
            })
            .collect();
        let asked: Vec<String> = list_of(field(i, "sites"))
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| offered.iter().any(|o| o.0 == *s))
            .map(str::to_owned)
            .collect();
        let not_found: Vec<String> = list_of(field(i, "not_found"))
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let pending = data.status == "pending";
        let busy = self.busy(key).is_some();
        let ticked = self
            .cards
            .picks
            .entry(key.to_owned())
            .or_insert(asked.clone())
            .clone();
        let shown_sites: Vec<_> = offered
            .iter()
            .filter(|o| pending || asked.contains(&o.0))
            .cloned()
            .collect();
        let pill = (!pending).then(|| {
            let (tone, said) = match data.status.as_str() {
                "allowed" => (Tone::Good, "brought".to_owned()),
                "denied" => (Tone::Bad, "not brought".to_owned()),
                s => (Tone::Plain, s.to_owned()),
            };
            outcome(tone, said)
        });
        let mut rows = div().rounded(px(6.)).border_1().border_color(theme::line());
        for (n, (site, cookies, storage, identity)) in shown_sites.iter().enumerate() {
            let on = ticked.contains(site);
            let (k, site_c) = (key.to_owned(), site.clone());
            let this = self.entity.clone();
            rows = rows.child(
                t(12.5, 18.75)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(6.))
                    .when(n > 0, |d| d.border_t_1().border_color(theme::line()))
                    .when(pending, |d| {
                        d.child(
                            Checkbox::new(id(format!("{key}:site:{site}")), on).on_change(
                                move |_, _, cx| {
                                    let _ = this.update(cx, |v, cx| {
                                        let p = v.cards.picks.entry(k.clone()).or_default();
                                        if let Some(at) = p.iter().position(|s| *s == site_c) {
                                            p.remove(at);
                                        } else {
                                            p.push(site_c.clone());
                                        }
                                        cx.notify();
                                    });
                                },
                            ),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .medium()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(site.clone())),
                    )
                    .when(*identity, |d| {
                        d.child(
                            t(11., 16.5)
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.))
                                .text_color(tw::amber_400())
                                .child(icon(Icon::ShieldAlert, 12., tw::amber_400()))
                                .child(huntaway_a11y::text("identity")),
                        )
                    })
                    .child(t(11., 16.5).flex_none().text_color(theme::faint()).child(
                        huntaway_a11y::text(format!(
                            "{cookies} cookie{}{}",
                            if *cookies == 1. { "" } else { "s" },
                            if *storage > 0. {
                                format!(" \u{b7} {storage} storage")
                            } else {
                                String::new()
                            }
                        )),
                    ))
                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Label)),
            );
        }
        let count = ticked.len();
        let buttons = pending.then(|| {
            let (k, req, input) = (key.to_owned(), data.request_id.clone(), data.input.clone());
            let deny = self.decide(key, data, "deny");
            div()
                .mt(px(12.))
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    Button::new(id(format!("{key}:bring")))
                        .small()
                        .primary()
                        .disabled(busy || count == 0)
                        .icon(Icon::Check, 13.)
                        .label(format!(
                            "Bring {count} site{}",
                            if count == 1 { "" } else { "s" }
                        ))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            let mut answer = input.clone();
                            let sites = v.cards.picks.get(&k).cloned().unwrap_or_default();
                            if let Some(o) = answer.as_object_mut() {
                                o.insert("sites".into(), json!(sites));
                            } else {
                                answer = json!({ "sites": sites });
                            }
                            v.answer_prompt(
                                &k,
                                "allow",
                                &req,
                                json!({ "decision": "allow", "input": answer }),
                                cx,
                            )
                        })),
                )
                .child(
                    Button::new(id(format!("{key}:deny")))
                        .small()
                        .danger()
                        .disabled(busy)
                        .label("Deny")
                        .on_click(move |_, _, cx| deny(cx)),
                )
                .children(self.cards.errors.get(key).map(|e| error_line(e)))
        });
        tinted(pending, false)
            .child(
                t(13., 19.5)
                    .mb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(
                        Icon::KeyRound,
                        15.,
                        if pending { attention() } else { theme::faint().into() },
                    ))
                    .child(
                        div()
                            .flex()
                            .text_color(if pending { theme::fg() } else { theme::muted() })
                            .child(huntaway_a11y::text(if pending {
                                format!("{} asks to bring your sign-ins into\u{a0}", asker(data.agent.as_deref()))
                            } else {
                                "Sign-ins for\u{a0}".to_owned()
                            }))
                            .child(div().medium().child(huntaway_a11y::text(space))),
                    )
                    .children(self.prompt_from(data, cx))
                    .children(pill),
            )
            .child(t(12., 18.).mb(px(8.)).text_color(theme::muted()).child(huntaway_a11y::text(format!(
                "From {browser} ({profile}) on this host: cookies and local storage, not saved passwords. Anything that controls the Space can use them."
            ))))
            .child(rows)
            .when(!not_found.is_empty(), |d| {
                d.child(
                    t(11.5, 17.25)
                        .mt(px(6.))
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!("Not in this profile: {}", not_found.join(", ")))),
                )
            })
            .children(skipped_line(&data.status))
            .children(buttons)
            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).attr("data-card", "sign-ins"))
            .into_any_element()
    }
}

/// A title with a name in it, the name `font-medium`.
fn titled(what: &str, name: &str) -> AnyElement {
    div()
        .flex()
        .child(huntaway_a11y::text(format!("{what}\u{a0}")))
        .child(div().medium().child(huntaway_a11y::text(name.to_owned())))
        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic))
        .into_any_element()
}

/// The line over an answer that goes as a message (`The agent's run ended before…`).
fn late_note(text: &str) -> AnyElement {
    t(12., 18.)
        .mb(px(8.))
        .rounded(px(6.))
        .bg(white(0.03))
        .px(px(10.))
        .py(px(6.))
        .text_color(theme::muted())
        .child(huntaway_a11y::text(text.to_owned()))
        .into_any_element()
}

/// A prompt the user skipped by sending a message instead (`SkippedLine`).
pub(super) fn skipped_line(status: &str) -> Option<AnyElement> {
    (status == "skipped").then(|| {
        t(12., 18.)
            .mt(px(6.))
            .text_color(theme::faint())
            .child(huntaway_a11y::text("Skipped: you sent a message"))
            .into_any_element()
    })
}

/// Why a prompt asks (an approval rule), and when one from a routine run is denied if nobody answers it (`PromptRule`).
pub(super) fn prompt_rule(data: &PromptData, pending: bool) -> Option<AnyElement> {
    let expires = data.expires_at.as_deref();
    if data.rule.is_none() && expires.is_none() {
        return None;
    }
    let at = expires.map(clock_time).unwrap_or_default();
    Some(
        t(11.5, 17.25)
            .mt(px(8.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_color(theme::muted())
            .when_some(data.rule.clone(), |d, rule| {
                d.child(
                    div()
                        .flex()
                        .child(huntaway_a11y::text("Your approval rule\u{a0}"))
                        .child(div().mono().child(huntaway_a11y::text(rule)))
                        .child(huntaway_a11y::text("\u{a0}asks first, whatever the thread's mode.")),
                )
            })
            .when(expires.is_some() && pending, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(icon(Icon::Clock, 11., theme::muted()))
                        .child(huntaway_a11y::text(format!(
                            "From a routine run: denied at {at} if nobody answers, and the agent carries on without it."
                        ))),
                )
            })
            .when(expires.is_some() && data.status == "expired" && data.note.is_some(), |d| {
                d.child(huntaway_a11y::text("Nobody answered in time, so it was denied."))
            })
            .into_any_element(),
    )
}

/// A time as `localeTimeString(…, {hour: "numeric", minute: "2-digit"})` writes it in English: `3:05 PM`. The page's
/// time zone isn't known here, so it's the time as the host wrote it (UTC).
fn clock_time(iso: &str) -> String {
    let hm = iso.split('T').nth(1).unwrap_or("");
    let (h, m) = (
        hm.get(0..2).and_then(|h| h.parse::<u32>().ok()),
        hm.get(3..5),
    );
    match (h, m) {
        (Some(h), Some(m)) => format!(
            "{}:{m} {}",
            if h % 12 == 0 { 12 } else { h % 12 },
            if h < 12 { "AM" } else { "PM" }
        ),
        _ => iso.to_owned(),
    }
}

// ---------- approvalDetails.tsx ----------

/// Project settings as the project's settings page names them.
fn setting_label(f: &str) -> &str {
    match f {
        "name" => "Name",
        "key" => "Key",
        "base_branch" => "Base branch",
        "model" => "Model",
        "start_prompt" => "In progress prompt",
        "review_prompt" => "In review prompt",
        "merge_prompt" => "Ready for merge prompt",
        "auto_review" => "Review each task's changes",
        "review_rounds" => "Fix rounds",
        "reviewers" => "Reviewers",
        "auto_summary" => "Summarise each task's changes",
        "summarizers" => "Summarizers",
        "use_workflows" => "Workflows take its tasks across the board",
        "group_name" => "Group",
        "permission_mode" => "Permission mode",
        "setup_script" => "Setup script",
        "teardown_script" => "Teardown script",
        "copy_files" => "Files to copy",
        "link_folders" => "Folders to link",
        "status_script" => "Status script (any column)",
        "status_scripts" => "Column scripts",
        "repo_path" => "Repository path",
        "move_repo" => "Move the folder there",
        "use_worktrees" => "New tasks use their own git worktree",
        "worktrees_root" => "Worktrees folder",
        other => other,
    }
}

/// Settings shown as blocks of text rather than inline.
const LONG: [&str; 11] = [
    "start_prompt",
    "review_prompt",
    "merge_prompt",
    "setup_script",
    "teardown_script",
    "copy_files",
    "link_folders",
    "status_script",
    "status_scripts",
    "reviewers",
    "summarizers",
];

/// `toJson`: JSON.stringify's compact form.
fn json_text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn value_text(f: &str, v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => if f == "group_name" {
            "(none)"
        } else {
            "(default)"
        }
        .into(),
        Some(Value::Bool(b)) => if *b { "On" } else { "Off" }.into(),
        Some(Value::String(s)) if f == "permission_mode" => mode_label(s).to_owned(),
        Some(Value::Object(o)) if f == "status_scripts" => o
            .iter()
            .map(|(status, script)| {
                format!(
                    "# {status}\n{}",
                    script
                        .as_str()
                        .map_or_else(|| json_text(script), str::to_owned)
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        Some(Value::Array(a)) => a.iter().map(json_text).collect::<Vec<_>>().join("\n"),
        Some(Value::String(s)) => s.clone(),
        Some(other) => json_text(other),
    }
}

fn reason(v: Option<&Value>) -> Option<AnyElement> {
    let text = nonempty(v)?;
    Some(
        div()
            .rounded(px(6.))
            .border_l_2()
            .border_color(theme::line_strong())
            .bg(white(0.03))
            .px(px(12.))
            .py(px(8.))
            .text_color(theme::muted())
            .child(selectable("reason", text))
            .into_any_element(),
    )
}

fn block(own: String, text: String, to: bool) -> AnyElement {
    t(12., 17.4)
        .id(id(own))
        .max_h(px(192.))
        .overflow_y_scroll()
        .rounded(px(6.))
        .border_1()
        .border_color(if to {
            alpha(super::attention(), 0.3)
        } else {
            theme::line().into()
        })
        .bg(rgb(0x0c0c10))
        .p(px(8.))
        .mono()
        .text_color(if to { rgb(0xc9c9d6) } else { theme::faint() })
        .map(|d| {
            if text.is_empty() {
                d.text_color(theme::faint())
                    .child(huntaway_a11y::text("(empty)"))
            } else {
                d.child(selectable("text", text))
            }
        })
        .into_any_element()
}

/// `ProjectChangeDetail`: what an agent asked to change about a project, setting by setting.
fn change_detail(i: &Value) -> AnyElement {
    let mut list = div().flex().flex_col().gap(px(12.));
    for c in list_of(field(i, "changes")) {
        let f = shown(field(c, "field"));
        let (from, to) = (
            value_text(&f, field(c, "from")),
            value_text(&f, field(c, "to")),
        );
        let needs = field(c, "needs_approval").and_then(Value::as_bool) == Some(true);
        list = list.child(
            div()
                .child(
                    t(12., 18.)
                        .mb(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .medium()
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(setting_label(&f).to_owned())),
                        )
                        .when(needs, |d| {
                            d.child(
                                t(11., 16.5)
                                    .rounded(px(4.))
                                    .bg(alpha(super::attention(), 0.15))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .text_color(super::attention())
                                    .child(huntaway_a11y::text("needs approval")),
                            )
                        }),
                )
                .child(if LONG.contains(&f.as_str()) {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(block(format!("{f}:from"), from, false))
                        .child(block(format!("{f}:to"), to, true))
                        .into_any_element()
                } else {
                    t(12., 18.)
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .mono()
                        .child(
                            div()
                                .truncate()
                                .text_color(theme::faint())
                                .line_through()
                                .child(selectable(id(format!("{f}:from")), from)),
                        )
                        .child(icon(Icon::ArrowRight, 12., theme::faint()))
                        .child(
                            div()
                                .truncate()
                                .text_color(theme::fg())
                                .child(selectable(id(format!("{f}:to")), to)),
                        )
                        .into_any_element()
                }),
        );
    }
    t(13., 19.5)
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(reason(field(i, "reason")))
        .child(list)
        .into_any_element()
}

fn detail_row(label: &str, value: AnyElement) -> AnyElement {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .child(
            t(12., 18.)
                .w(px(120.))
                .flex_none()
                .text_color(theme::faint())
                .child(huntaway_a11y::text(label.to_owned())),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_color(theme::fg())
                .child(value),
        )
        .into_any_element()
}

/// `ProjectCreationDetail`: a project an agent asked to add: where it is, and what its agents could do there.
fn creation_detail(i: &Value) -> AnyElement {
    let exists = field(i, "exists").and_then(Value::as_bool) == Some(true);
    let git = field(i, "git").and_then(Value::as_bool) == Some(true);
    let project = field(i, "project");
    let mode = mode_label(str_of(i, "permission_mode").unwrap_or("")).to_owned();
    let folder =
        div()
            .child(
                t(12., 18.)
                    .mono()
                    .child(selectable("folder", shown(field(i, "repo_path")))),
            )
            .when(!exists, |d| {
                d.child(t(12., 18.).text_color(alpha(tw::amber_200(), 0.9)).child(
                    huntaway_a11y::text(
                        "Doesn't exist yet: it's created, as a git repository with a README.",
                    ),
                ))
            })
            .when(exists && !git, |d| {
                d.child(
                    t(12., 18.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Not a git repository.")),
                )
            })
            .into_any_element();
    t(13., 19.5)
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(reason(field(i, "reason")))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(super::attention(), 0.3))
                .bg(rgb(0x0c0c10))
                .px(px(12.))
                .py(px(8.))
                .child(detail_row("Folder", folder))
                .child(detail_row(
                    "Name",
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(selectable("name", project.map(|p| shown(field(p, "name"))).unwrap_or_default()))
                        .child(t(12., 18.).mono().text_color(theme::faint()).child(selectable("key", project.map(|p| shown(field(p, "key"))).unwrap_or_default())))
                        .into_any_element(),
                ))
                .child(detail_row("Board", div().child(huntaway_a11y::text(shown(field(i, "board")))).into_any_element()))
                .child(detail_row("Permission mode", div().child(huntaway_a11y::text(format!("{mode} (the host's default)"))).into_any_element())),
        )
        .child(div().text_color(theme::muted()).child(
            huntaway_a11y::text("Its tasks' agents work in this folder, and can read and change what's in it. Agents can start them straight away, with that permission mode."),
        ))
        .into_any_element()
}

/// A task's status as the board names it.
fn status_label(s: &str) -> String {
    crate::task::model::STATUSES
        .iter()
        .find(|(st, _)| {
            serde_json::to_value(st)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .as_deref()
                == Some(s)
        })
        .map_or_else(|| s.to_owned(), |(_, label)| (*label).to_owned())
}

/// `TaskDeletionDetail`: what deleting a task an agent asked to delete would delete.
fn deletion_detail(i: &Value) -> AnyElement {
    let d = field(i, "delete").cloned().unwrap_or(Value::Null);
    let running = field(&d, "running").and_then(Value::as_bool) == Some(true);
    let branch = nonempty(field(&d, "branch"));
    let delete_branch = field(i, "delete_branch").and_then(Value::as_bool) == Some(true);
    t(13., 19.5)
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(reason(field(i, "reason")))
        .child(
            div()
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(tw::red_500(), 0.3))
                .bg(rgb(0x0c0c10))
                .px(px(12.))
                .py(px(8.))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .child(t(12., 18.).flex_none().mono().text_color(theme::faint()).child(shown(field(&d, "key"))))
                        .child(div().truncate().text_color(theme::fg()).child(shown(field(&d, "title"))))
                        .child(
                            t(11., 16.5)
                                .ml_auto()
                                .flex_none()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(status_label(&shown(field(&d, "status"))))),
                        ),
                ),
        )
        .child(
            div()
                .text_color(theme::muted())
                .child(huntaway_a11y::text("This stops any running agent, deletes the thread, and removes its worktree, discarding any uncommitted changes."))
                .when(running, |p| p.child(div().text_color(alpha(tw::amber_200(), 0.9)).child(huntaway_a11y::text(" Its agent is running now.")))),
        )
        .when_some(branch, |p, b| {
            p.child(
                div()
                    .flex()
                    .flex_wrap()
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("The branch\u{a0}"))
                    .child(div().mono().text_color(theme::fg()).child(huntaway_a11y::text(b)))
                    .child(huntaway_a11y::text(if delete_branch { "\u{a0}is deleted too." } else { "\u{a0}is kept." })),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_plans_title() {
        let plan = "# Plan: Cache the columns\n\n1. Read them.\n2. Keep them.";
        assert_eq!(plan_title(plan), "Cache the columns");
        assert_eq!(without_title(plan), "1. Read them.\n2. Keep them.");
        assert_eq!(plan_title("1. No heading"), "");
        assert_eq!(without_title("1. No heading"), "1. No heading");
    }

    #[test]
    fn reads_questions_whatever_the_agent_sent() {
        let data = PromptData {
            tool_name: "AskUserQuestion".into(),
            input: json!({ "questions": [
                { "question": "Which?", "header": "Pick", "options": ["A", { "label": "B", "description": "the second" }, { "label": "" }], "multiSelect": true },
                "not a question",
                { "options": [] }
            ] }),
            ..PromptData::default()
        };
        let qs = questions_of(&data);
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].options.len(), 2);
        assert_eq!(qs[0].options[1].description.as_deref(), Some("the second"));
        assert!(qs[0].multi);
        assert_eq!(qs[1].question, "(no question)");
    }

    #[test]
    fn says_what_a_setting_was_and_is() {
        assert_eq!(value_text("group_name", None), "(none)");
        assert_eq!(value_text("model", Some(&Value::Null)), "(default)");
        assert_eq!(value_text("auto_review", Some(&json!(true))), "On");
        assert_eq!(
            value_text("permission_mode", Some(&json!("acceptEdits"))),
            "Accept edits"
        );
        assert_eq!(
            value_text("copy_files", Some(&json!([".env", "a"]))),
            "\".env\"\n\"a\""
        );
    }
}
