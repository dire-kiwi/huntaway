//! The assistant's approval rules in its details (`task/ApprovalRules.tsx`): what they come to, and a dialog to change
//! them (`approvalRules.get`, `approvalRules.set`), read again on the profile's `approval_rules` events.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::storage::Store;
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_protocol::contracts::{ApprovalRule, ApprovalRulesView, RuleDecision};
use huntaway_protocol::domain::{Status, Task};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, IconButton, Toggle};
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use serde_json::{Value, json};

use super::{Reads, decoded};
use crate::settings::parts::Rich;
use crate::task::section::collapsible_heading;

const COLLAPSED_KEY: &str = "ia.details.collapsed";

/// The tools questions and plans go to the user with, which no rule holds for (`QUESTION_TOOLS`, `EXIT_PLAN_TOOL`).
const UNRULED: [&str; 3] = ["AskUserQuestion", "request_user_input", "ExitPlanMode"];

fn rank(d: RuleDecision) -> u8 {
    match d {
        RuleDecision::Allow => 0,
        RuleDecision::Ask => 1,
        RuleDecision::Never => 2,
    }
}

/// `*` matches any run of characters, everything else itself (approvalRules.ts' `glob`).
fn glob(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None::<usize>, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether `pattern` matches tool `tool` (approvalRules.ts' `matches`).
pub fn matches(pattern: &str, tool: &str) -> bool {
    let p = pattern.trim().to_lowercase();
    let t = tool.to_lowercase();
    if p.is_empty() {
        return false;
    }
    if !p.contains('*') {
        return t == p
            || (p.starts_with("mcp__")
                && !p[5..].contains("__")
                && t.starts_with(&p)
                && t[p.len()..].starts_with("__"));
    }
    let (p, t): (Vec<char>, Vec<char>) = (p.chars().collect(), t.chars().collect());
    glob(&p, &t)
}

/// `ruleFor`: the rule of `rules` that decides `tool`, the strongest that matches it, the first of equals.
pub fn rule_for<'a>(rules: &'a [ApprovalRule], tool: &str) -> Option<&'a ApprovalRule> {
    if UNRULED.contains(&tool) {
        return None;
    }
    let mut best: Option<&ApprovalRule> = None;
    for r in rules {
        if matches(&r.tool, tool) && best.is_none_or(|b| rank(r.decision) > rank(b.decision)) {
            best = Some(r);
        }
    }
    best
}

fn decision_color(d: RuleDecision) -> Hsla {
    match d {
        RuleDecision::Allow => tw::emerald_300().into(),
        RuleDecision::Ask => crate::board::status_color(Status::NeedsAttention).into(),
        RuleDecision::Never => tw::red_300().into(),
    }
}

/// How long prompts from routines wait, in words (`expiryText`).
pub fn expiry_text(minutes: i64) -> String {
    if minutes <= 0 {
        return "Prompts from routines wait until they're answered.".into();
    }
    let n = if minutes % 60 == 0 {
        format!(
            "{} hour{}",
            minutes / 60,
            if minutes == 60 { "" } else { "s" }
        )
    } else {
        format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
    };
    format!("Prompts from routines are denied after {n} unanswered.")
}

/// What asks the user to confirm a question.
type Confirm = Rc<dyn Fn(&str) -> bool>;

thread_local! {
    /// How the platform asks the user to confirm (rust/web: the browser's `confirm`); none goes ahead.
    static CONFIRM: RefCell<Option<Confirm>> = const { RefCell::new(None) };
}

/// Sets how the board asks to confirm something (`window.confirm` on the web).
pub fn set_confirm(f: impl Fn(&str) -> bool + 'static) {
    CONFIRM.with(|c| *c.borrow_mut() = Some(Rc::new(f)));
}

/// Asks the user to confirm `question`, as the React page's `window.confirm` does.
pub fn confirm(question: &str) -> bool {
    let f = CONFIRM.with(|c| c.borrow().clone());
    f.is_none_or(|f| f(question))
}

/// The assistant's Rules section in its details (`<Section title="Rules" collapsible="rules">` round `RulesSection`).
pub struct RulesSection {
    client: Client,
    store: Option<Store>,
    reads: Reads,
    host: String,
    profile_id: String,
    open: bool,
    /// What a save gave back, until the rules are read again: (the read it was saved over, what it gave).
    saved: Option<(Option<ApprovalRulesView>, ApprovalRulesView)>,
    dialog: Option<Entity<RulesDialog>>,
}

/// The section of assistant `task`'s details, kept while the details show.
pub fn section_of(
    task: &HostItem<Task>,
    client: &Client,
    store: Option<&Store>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (client, store) = (client.clone(), store.cloned());
    window
        .use_keyed_state(
            SharedString::from(format!("assistant-rules:{}:{}", task.host_id, task.id)),
            cx,
            |_, _| {
                let open = store
                    .as_ref()
                    .and_then(|s| s.raw(COLLAPSED_KEY))
                    .and_then(|v| serde_json::from_str::<Value>(&v).ok())
                    .and_then(|v| v.get("rules").and_then(Value::as_bool))
                    .is_some_and(|collapsed| !collapsed);
                RulesSection {
                    reads: Reads::new(client.clone()),
                    client,
                    store,
                    host: task.host_id.to_string(),
                    profile_id: task.profile_id.clone(),
                    open,
                    saved: None,
                    dialog: None,
                }
            },
        )
        .into_any_element()
}

impl RulesSection {
    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        if let Some(s) = &self.store {
            let mut kept = s
                .raw(COLLAPSED_KEY)
                .and_then(|v| serde_json::from_str::<serde_json::Map<String, Value>>(&v).ok())
                .unwrap_or_default();
            kept.insert("rules".into(), json!(!self.open));
            s.set_raw(COLLAPSED_KEY, Some(&Value::Object(kept).to_string()));
        }
        cx.notify();
    }

    fn edit(
        &mut self,
        rules: ApprovalRulesView,
        over: Option<ApprovalRulesView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let me = cx.entity().downgrade();
        let (client, host, profile) = (
            self.client.clone(),
            self.host.clone(),
            self.profile_id.clone(),
        );
        let dialog =
            cx.new(|cx| RulesDialog::new(client, host, profile, rules, over, me, window, cx));
        self.dialog = Some(dialog);
        cx.notify();
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let read = self.reads.get(
            &self.host.clone(),
            "approvalRules.get",
            json!({"profile_id": self.profile_id}),
            cx,
        );
        let (read, error) = decoded::<ApprovalRulesView>(&read);
        if let Some(e) = error {
            return div()
                .text_px(12.)
                .text_color(tw::red_400())
                .child(huntaway_a11y::text(format!("Couldn't load the rules: {e}")))
                .into_any_element();
        }
        let rules = match &self.saved {
            Some((over, rules)) if *over == read => Some(rules.clone()),
            _ => read.clone(),
        };
        let Some(rules) = rules else {
            return div()
                .text_px(12.)
                .text_color(theme::faint())
                .child(huntaway_a11y::text("Loading…"))
                .into_any_element();
        };
        let mut words = Rich::new().sans(
            "What the assistant may do outside the board, asks you first, or never does, whatever its thread's mode: ",
            theme::muted(),
        );
        for (i, d) in RuleDecision::ALL.into_iter().enumerate() {
            if i > 0 {
                words = words.sans(", ", theme::muted());
            }
            let n = rules.rules.iter().filter(|r| r.decision == d).count();
            words = words.sans(&format!("{n} {}", d.as_str()), decision_color(d));
        }
        if rules.is_default {
            words = words.sans(" (the defaults, for Google)", theme::muted());
        }
        words = words.sans(".", theme::muted());
        let this = cx.entity();
        let _ = window;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_px(12.5)
            .line_height(px(12.5 * 1.5))
            .text_color(theme::muted())
            .child(div().child(words.build()))
            .child(
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(expiry_text(rules.expiry_minutes))),
            )
            .child(
                div().flex().child(
                    Button::new("rules-edit")
                        .small()
                        .label("Edit rules…")
                        .on_click(move |_, window, cx| {
                            let (rules, over) = (rules.clone(), read.clone());
                            this.update(cx, |s, cx| s.edit(rules, over, window, cx))
                        }),
                ),
            )
            .into_any_element()
    }
}

impl Render for RulesSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reads.begin();
        let open = self.open;
        let body = open.then(|| self.body(window, cx));
        self.reads.end();
        let this = cx.entity();
        div()
            .flex_none()
            .border_b_1()
            .border_color(theme::line())
            .px(px(16.))
            .py(px(16.))
            .child(huntaway_a11y::open(Node::new(Role::Region)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(17.))
                    .when(open, |d| d.mb(px(10.)))
                    .child(
                        div()
                            .id("rules-toggle")
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme::muted()))
                            .child(collapsible_heading("Rules", open))
                            .on_click(move |_, _, cx| this.update(cx, |s, cx| s.toggle(cx))),
                    ),
            )
            .children(body)
            .children(self.dialog.clone())
            .child(huntaway_a11y::close())
    }
}

/// A rule being edited, with its tool's field.
struct DraftRule {
    tool: Entity<TextInput>,
    decision: RuleDecision,
    _sub: Subscription,
}

/// `RulesDialog`: the rules as a draft of their own, the create-task switch, the expiry, and trying a tool.
pub struct RulesDialog {
    client: Client,
    host: String,
    profile_id: String,
    rules: ApprovalRulesView,
    over: Option<ApprovalRulesView>,
    owner: gpui::WeakEntity<RulesSection>,
    draft: Vec<DraftRule>,
    expiry: Entity<TextInput>,
    try_tool: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    /// The rules' list, scrolled to a rule as it's added.
    scroll: gpui::ScrollHandle,
    _subs: Vec<Subscription>,
}

impl RulesDialog {
    #[allow(clippy::too_many_arguments)]
    fn new(
        client: Client,
        host: String,
        profile_id: String,
        rules: ApprovalRulesView,
        over: Option<ApprovalRulesView>,
        owner: gpui::WeakEntity<RulesSection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |text: &str,
                     label: &str,
                     placeholder: &str,
                     mono: bool,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            let (text, label, placeholder) =
                (text.to_owned(), label.to_owned(), placeholder.to_owned());
            cx.new(|cx| {
                let mut style = InputStyle::field();
                style.font_size = px(12.);
                if mono {
                    style.font_family = theme::MONO.into();
                }
                TextInput::new(window, cx)
                    .with_text(&text)
                    .with_aria_label(label)
                    .with_placeholder(placeholder)
                    .with_style(style)
            })
        };
        let expiry = field(
            &rules.expiry_minutes.to_string(),
            "Minutes until a prompt from a routine is denied",
            "",
            false,
            window,
            cx,
        );
        let try_tool = field(
            "",
            "A tool name to try the rules on",
            &format!("mcp__{}__send_gmail_message", rules.google_server),
            true,
            window,
            cx,
        );
        let subs = vec![
            cx.observe(&expiry, |_, _, cx| cx.notify()),
            cx.observe(&try_tool, |_, _, cx| cx.notify()),
        ];
        let mut d = Self {
            client,
            host,
            profile_id,
            rules: rules.clone(),
            over,
            owner,
            draft: Vec::new(),
            expiry,
            try_tool,
            busy: false,
            error: None,
            scroll: gpui::ScrollHandle::new(),
            _subs: subs,
        };
        for r in &rules.rules {
            d.push_rule(&r.tool, r.decision, window, cx);
        }
        d
    }

    fn push_rule(
        &mut self,
        tool: &str,
        decision: RuleDecision,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = tool.to_owned();
        let input = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_size = px(12.);
            style.font_family = theme::MONO.into();
            TextInput::new(window, cx)
                .with_text(&text)
                .with_placeholder("mcp__server__tool, or a pattern with *")
                .with_style(style)
        });
        let sub = cx.subscribe(&input, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Changed) {
                cx.notify();
            }
        });
        self.draft.push(DraftRule {
            tool: input,
            decision,
            _sub: sub,
        });
    }

    fn plain(&self, cx: &App) -> Vec<ApprovalRule> {
        self.draft
            .iter()
            .map(|r| ApprovalRule {
                tool: r.tool.read(cx).text(),
                decision: r.decision,
            })
            .collect()
    }

    fn creates(&self) -> Vec<String> {
        self.rules
            .create_task_tools
            .iter()
            .map(|t| format!("mcp__{}__{}", self.rules.board_server, t))
            .collect()
    }

    fn close(&self, cx: &mut App) {
        let _ = self.owner.update(cx, |s, cx| {
            s.dialog = None;
            cx.notify();
        });
    }

    fn set_creates(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let creates = self.creates();
        self.draft
            .retain(|r| !creates.contains(&r.tool.read(cx).text()));
        if on {
            for t in &creates {
                self.push_rule(t, RuleDecision::Ask, window, cx);
            }
        }
        cx.notify();
    }

    /// What two rules for one tool or pattern have in common (`patternKey`), and those that more than one has.
    fn repeated(&self, cx: &App) -> Vec<String> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for r in &self.draft {
            let k = r.tool.read(cx).text().trim().to_lowercase();
            if !k.is_empty() {
                *counts.entry(k).or_default() += 1;
            }
        }
        counts
            .into_iter()
            .filter(|(_, n)| *n > 1)
            .map(|(k, _)| k)
            .collect()
    }

    fn save_rules(&mut self, update: Result<Value, String>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let update = match update {
            Ok(u) => u,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error = None;
        let payload = json!({"profile_id": self.profile_id, "update": update});
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, "approvalRules.set", payload).await;
            this.update(cx, |d, cx| {
                d.busy = false;
                match r {
                    Ok(v) => {
                        if let Ok(saved) = serde_json::from_value::<ApprovalRulesView>(v) {
                            let over = d.over.clone();
                            let _ = d.owner.update(cx, |s, cx| {
                                s.saved = Some((over, saved));
                                cx.notify();
                            });
                        }
                        d.close(cx);
                    }
                    Err(e) => d.error = crate::task::model::error_text(&e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn expiry_ok(&self, cx: &App) -> Option<i64> {
        let e = self.expiry.read(cx).text();
        let t = e.trim();
        if t.is_empty() || t != e {
            return None;
        }
        t.parse::<i64>()
            .ok()
            .filter(|m| (0..=7 * 24 * 60).contains(m))
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let first = self.first_repeated(cx);
        let update = match (self.expiry_ok(cx), first) {
            (None, _) => {
                Err("The expiry is a whole number of minutes, at most a week (10080)".to_owned())
            }
            (_, Some(t)) => Err(format!(
                "\"{t}\" has more than one rule: keep one for each tool or pattern"
            )),
            (Some(m), None) => {
                let rules: Vec<ApprovalRule> = self
                    .plain(cx)
                    .into_iter()
                    .filter(|r| !r.tool.trim().is_empty())
                    .collect();
                Ok(json!({"rules": rules, "expiry_minutes": m}))
            }
        };
        self.save_rules(update, cx);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        if !self.busy && confirm("Go back to the default rules? Your own rules are dropped.") {
            self.save_rules(Ok(json!({"reset": true})), cx);
        }
    }

    fn first_repeated(&self, cx: &App) -> Option<String> {
        let repeated = self.repeated(cx);
        self.draft
            .iter()
            .map(|r| r.tool.read(cx).text())
            .find(|t| repeated.contains(&t.trim().to_lowercase()))
            .map(|t| t.trim().to_owned())
    }
}

impl Render for RulesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let plain = self.plain(cx);
        let creates = self.creates();
        let asks_to_create = creates.iter().all(|t| {
            plain
                .iter()
                .any(|r| &r.tool == t && r.decision == RuleDecision::Ask)
        });
        let expiry_text = self.expiry.read(cx).text();
        let expiry_ok = self.expiry_ok(cx).is_some();
        let dirty =
            plain != self.rules.rules || expiry_text != self.rules.expiry_minutes.to_string();
        let try_tool = self.try_tool.read(cx).text();
        let repeated = self.repeated(cx);
        let first_repeated = self.first_repeated(cx);
        for (i, r) in self.draft.iter().enumerate() {
            let bad = repeated.contains(&r.tool.read(cx).text().trim().to_lowercase());
            r.tool.update(cx, |input, cx| {
                input.set_a11y_attr("aria-invalid", bad.then_some("true"), cx);
                input.set_aria_label(format!("Rule {}'s tool", i + 1), cx);
            });
        }
        let g = self.rules.google_server.clone();
        let b = self.rules.board_server.clone();

        let mut rows = div()
            .id("rules-list")
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(px(4.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .pr(px(4.));
        for (i, r) in self.draft.iter().enumerate() {
            let n = i + 1;
            let options = RuleDecision::ALL
                .iter()
                .map(|d| SelectOption::new(d.as_str(), d.as_str()))
                .collect();
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().h(px(28.)).child(r.tool.clone()))
                    .child(
                        Select::new(
                            SharedString::from(format!("rule-decision-{i}")),
                            r.decision.as_str(),
                            options,
                        )
                        .aria_label(format!("Rule {n}'s decision"))
                        .h(px(28.))
                        .text_px(12.)
                        .text_color(decision_color(r.decision))
                        .on_change({
                            let this = this.clone();
                            move |v, _, cx| {
                                let d = RuleDecision::ALL
                                    .into_iter()
                                    .find(|d| d.as_str() == v.as_ref())
                                    .unwrap_or(RuleDecision::Ask);
                                this.update(cx, |s, cx| {
                                    if let Some(r) = s.draft.get_mut(i) {
                                        r.decision = d;
                                    }
                                    cx.notify();
                                })
                            }
                        }),
                    )
                    .child(
                        IconButton::new(
                            SharedString::from(format!("rule-remove-{i}")),
                            Icon::X,
                            13.,
                        )
                        .title(format!("Remove rule {n}"))
                        .on_click({
                            let this = this.clone();
                            move |_, _, cx| {
                                this.update(cx, |s, cx| {
                                    if i < s.draft.len() {
                                        s.draft.remove(i);
                                    }
                                    cx.notify();
                                })
                            }
                        }),
                    ),
            );
        }
        if self.draft.is_empty() {
            rows = rows.child(div().py(px(8.)).text_color(theme::faint()).child(
                huntaway_a11y::text("No rules: the thread's mode decides everything."),
            ));
        }
        // The rules' rows carry the names their decisions' selects and fields have: React's list is `aria-label="Rules"`.
        let rows = rows.a11y(Node::new(Role::Generic).name("Rules"));

        let decided = (!try_tool.trim().is_empty()).then(|| {
            let words = match rule_for(&plain, try_tool.trim()) {
                Some(r) => {
                    let text = format!("{} ({})", r.decision.as_str(), r.tool);
                    div()
                        .flex()
                        .child(
                            div()
                                .text_color(decision_color(r.decision))
                                .child(r.decision.as_str()),
                        )
                        .child(" (")
                        .child(div().mono().child(r.tool.clone()))
                        .child(")")
                        .a11y(Node::new(Role::Text).text(text))
                        .into_any_element()
                }
                None => {
                    huntaway_a11y::text("no rule: the thread's mode decides").into_any_element()
                }
            };
            div().text_color(theme::muted()).child(words)
        });

        let intro = Rich::new()
            .sans("For each tool or MCP server, the assistant may use it (", theme::muted())
            .sans("allow", decision_color(RuleDecision::Allow))
            .sans("), asks you first each time (", theme::muted())
            .sans("ask", decision_color(RuleDecision::Ask))
            .sans(") or never does (", theme::muted())
            .sans("never", decision_color(RuleDecision::Never))
            .sans("), whatever its thread's mode. Name a tool (", theme::muted())
            .mono(&format!("mcp__{g}__send_gmail_message"), theme::fg())
            .sans("), a server for all its tools (", theme::muted())
            .mono(&format!("mcp__{g}"), theme::fg())
            .sans(") or a pattern (", theme::muted())
            .mono(&format!("mcp__{g}__*delete*"), theme::fg())
            .sans("). When several match, never beats ask, and ask beats allow. They hold from the assistant's next run.", theme::muted())
            .build();

        let note = |label: &str| {
            Rich::new()
                .sans(label, theme::muted())
                .sans(" ", theme::faint())
        };
        let notes = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel_2(), 0.6))
            .p(px(10.))
            .text_px(11.5)
            .line_height(px(11.5 * 1.5))
            .text_color(theme::faint())
            .child(
                note("Claude:").sans("ask and never hold in every mode, Bypass included; in Don't ask, what a rule asks about is denied.", theme::faint())
                    .build(),
            )
            .child(
                note("Codex:")
                    .sans("for MCP tools, you answer its approvals yourself in Auto (not its reviewer); in Bypass and Don't ask it can't ask, so what a rule asks about is refused, as is a tool that only a pattern allows. For its own tools (", theme::faint())
                    .mono("Bash", theme::faint())
                    .sans(", ", theme::faint())
                    .mono("ApplyPatch", theme::faint())
                    .sans("), an ask rule makes it ask about every command and file change in any mode, except commands it takes as safe (reading files, listing them), which it runs without asking. It can't be kept from its own tools, so with a never rule on them (or ", theme::faint())
                    .mono("*", theme::faint())
                    .sans(") the assistant won't run on Codex.", theme::faint())
                    .build(),
            )
            .child(
                note("The board's tools")
                    .sans("(", theme::faint())
                    .mono(&format!("mcp__{b}__…"), theme::faint())
                    .sans(") are held by the board, for both. Deleting tasks, adding projects and changing automations always ask you, so an ask rule doesn't ask about them twice.", theme::faint())
                    .build(),
            );

        let footer = modal_footer().child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .children(self.error.clone().map(|e| {
                    div()
                        .mr_auto()
                        .text_tw_xs()
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(e))
                }))
                .child(Button::new("rules-cancel").label("Cancel").on_click({
                    let this = this.clone();
                    move |_, _, cx| this.update(cx, |d, cx| d.close(cx))
                }))
                .child(
                    Button::new("rules-save")
                        .primary()
                        .disabled(self.busy || !dirty || first_repeated.is_some())
                        .label("Save rules")
                        .on_click({
                            let this = this.clone();
                            move |_, _, cx| this.update(cx, |d, cx| d.submit(cx))
                        }),
                ),
        );
        let close = this.clone();
        let submit = this.clone();
        Modal::new("approval-rules", huntaway_a11y::text("Approval rules"), move |_, cx| {
            close.update(cx, |d, cx| d.close(cx))
        })
        .max_width(672.)
        .keep_on_backdrop(dirty)
        .on_submit(move |_, cx| submit.update(cx, |d, cx| d.submit(cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .text_px(12.5)
                .line_height(px(12.5 * 1.5))
                .child(div().child(intro))
                .child(rows)
                .children(first_repeated.map(|t| {
                    div()
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(format!(
                            "\"{t}\" has more than one rule: keep one for each tool or pattern."
                        )))
                        .a11y(Node::new(Role::Alert))
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Button::new("rules-add")
                                .small()
                                .icon(Icon::Plus, 13.)
                                .label("Add a rule")
                                .on_click({
                                    let this = this.clone();
                                    move |_, window, cx| {
                                        this.update(cx, |d, cx| {
                                            d.push_rule("", RuleDecision::Ask, window, cx);
                                            d.scroll.scroll_to_bottom();
                                            cx.notify();
                                        })
                                    }
                                }),
                        )
                        .child(
                            Button::new("rules-defaults")
                                .small()
                                .ghost()
                                .disabled(self.rules.is_default && !dirty)
                                .title("Go back to the default rules")
                                .icon(Icon::RotateCcw, 13.)
                                .label("Defaults")
                                .on_click({
                                    let this = this.clone();
                                    move |_, _, cx| this.update(cx, |d, cx| d.reset(cx))
                                }),
                        ),
                )
                .child(
                    div().flex().child(
                        Toggle::new(
                            "rules-creates",
                            asks_to_create,
                            huntaway_a11y::text("Ask before the assistant creates a task on the board"),
                        )
                        .on_change({
                            let this = this.clone();
                            move |on, window, cx| this.update(cx, |d, cx| d.set_creates(on, window, cx))
                        }),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text("Prompts from routines expire after")),
                        )
                        .child(
                            div()
                                .w(px(80.))
                                .h(px(28.))
                                .flex_none()
                                .when(!expiry_ok, |d| d.border_1().border_color(alpha(tw::red_500(), 0.6)).rounded(px(6.)))
                                .child(self.expiry.clone()),
                        )
                        .child(div().text_color(theme::muted()).child(huntaway_a11y::text(
                            "minutes (0: never). Unanswered, the prompt is denied and the routine carries on without it.",
                        ))),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(div().text_color(theme::fg()).child(huntaway_a11y::text("Try a tool")))
                        .child(div().flex_1().min_w(px(160.)).h(px(28.)).child(self.try_tool.clone()))
                        .children(decided),
                )
                .child(notes),
        )
        .footer(footer, 16.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(tool: &str, decision: RuleDecision) -> ApprovalRule {
        ApprovalRule {
            tool: tool.into(),
            decision,
        }
    }

    #[test]
    fn matches_as_the_host_does() {
        assert!(matches("Bash", "bash"));
        assert!(matches("mcp__google", "mcp__google__send_gmail_message"));
        assert!(!matches("mcp__google", "mcp__googlex__a"));
        assert!(matches(
            "mcp__google__*delete*",
            "mcp__google__trash_delete_it"
        ));
        assert!(!matches("mcp__google__*delete*", "mcp__google__send"));
        assert!(!matches("  ", "x"));
    }

    #[test]
    fn the_strongest_rule_decides() {
        let rules = [
            rule("Bash", RuleDecision::Allow),
            rule("bash", RuleDecision::Never),
        ];
        assert_eq!(
            rule_for(&rules, "Bash").map(|r| r.tool.as_str()),
            Some("bash")
        );
        assert!(rule_for(&rules, "AskUserQuestion").is_none());
    }

    #[test]
    fn expiry_in_words() {
        assert_eq!(
            expiry_text(0),
            "Prompts from routines wait until they're answered."
        );
        assert_eq!(
            expiry_text(60),
            "Prompts from routines are denied after 1 hour unanswered."
        );
        assert_eq!(
            expiry_text(90),
            "Prompts from routines are denied after 90 minutes unanswered."
        );
    }
}
