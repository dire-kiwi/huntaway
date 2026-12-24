//! What an assistant may do outside the board, asks first or never does, and the dialog that changes it
//! (apps/web/src/components/task/ApprovalRules.tsx).

use huntaway_client::logic::approval::{Decision, Rule, Rules, decide, expiry_said, repeated};
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{Color, El, Span, TextEdit, Tx, col, edit_access_opt, row, spacer, text};
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::icons;
use crate::reads::Answer;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

const WEEK: i64 = 7 * 24 * 60;

/// The rules as they are written in the open dialog.
#[derive(Default)]
pub struct Ui {
    was: Rules,
    rules: Vec<(TextEdit, Decision)>,
    expiry: TextEdit,
    /// A tool to try them on.
    tool: TextEdit,
    /// The defaults were asked for: once more has them back.
    resets: bool,
    action: Action,
}

fn ink(d: Decision) -> Color {
    match d {
        Decision::Allow => theme::green(),
        Decision::Ask => theme::amber_ink(),
        Decision::Never => theme::red(),
    }
}

fn read(s: &State, t: &Task) -> Answer {
    s.read(&t.host_id, "approvalRules.get", json!({ "profile_id": t.profile_id }), None)
}

pub fn section(s: &State, t: &TaskRef, task: &Task) -> Vec<El> {
    let small = |said: String| text(said).font(type_::SMALL).color(theme::muted()).w_full().wrap();
    let answer = match read(s, task) {
        Answer::Asking => return vec![small("Loading…".into())],
        Answer::Got(a) => a,
    };
    let rules: Rules = match answer.as_ref() {
        Err(why) => return vec![ui::error_text(&format!("Couldn't load the rules: {}", why.text))],
        Ok(v) => serde_json::from_value(v.clone()).unwrap_or_default(),
    };
    let mut said = "What the assistant may do outside the board, asks you first, or never does, whatever its thread's mode: ".to_owned();
    let mut spans = Vec::new();
    for (i, d) in Decision::ALL.into_iter().enumerate() {
        said += if i > 0 { ", " } else { "" };
        let at = said.len();
        said += &format!("{} {}", rules.rules.iter().filter(|r| r.decision == d).count(), d.name());
        spans.push(Span::new(at, said.len()).color(ink(d)));
    }
    said += if rules.is_default { " (the defaults, for Google)." } else { "." };
    let who = t.clone();
    let expiry = text(expiry_said(rules.expiry_minutes)).font(type_::SMALL).color(theme::faint()).w_full().wrap();
    let edit = ui::button("rules/open", "Edit rules…", Kind::Secondary, Look::default()).h(26.0).px(8.0);
    let edit = edit.on_press(move |s: &mut State| {
        s.rules = Ui::of(rules.clone());
        s.over = Some(Over::Rules(who.clone()));
    });
    vec![small(said).spans(spans), expiry, row().child(edit)]
}

impl Ui {
    pub fn of(was: Rules) -> Self {
        Self {
            rules: was.rules.iter().map(|r| (TextEdit::new(&r.tool), r.decision)).collect(),
            expiry: TextEdit::new(was.expiry_minutes.to_string()),
            was,
            ..Self::default()
        }
    }

    fn written(&self) -> Vec<Rule> {
        self.rules.iter().map(|(tool, decision)| Rule { tool: tool.text.clone(), decision: *decision }).collect()
    }

    fn minutes(&self) -> Option<i64> {
        self.expiry.text.trim().parse().ok().filter(|m| (0..=WEEK).contains(m))
    }

    fn dirty(&self) -> bool {
        self.written() != self.was.rules || self.expiry.text != self.was.expiry_minutes.to_string()
    }

    /// The rules that ask before the assistant makes a task.
    fn creates(&self) -> Vec<String> {
        self.was.create_task_tools.iter().map(|t| format!("mcp__{}__{t}", self.was.board_server)).collect()
    }
}

fn set(s: &mut State, t: &TaskRef, update: Value) {
    let Some(profile) = s.task(t).map(|t| t.profile_id.clone()) else { return };
    if s.rules.action.busy() {
        return;
    }
    let payload = json!({ "profile_id": profile, "update": update });
    let ask = Over::Rules(t.clone());
    action::run(
        s,
        &t.host,
        "approvalRules.set",
        payload,
        |s| &mut s.rules.action,
        move |s, answer, _| {
            if answer.is_some() {
                s.reread(&["approvalRules.get"]);
                if s.over.as_ref() == Some(&ask) {
                    s.over = None;
                }
            }
        },
    );
}

fn save(s: &mut State, t: &TaskRef) {
    let mut rules = s.rules.written();
    let Some(minutes) = s.rules.minutes().filter(|_| repeated(&rules).is_none()) else { return };
    rules.retain(|r| !r.tool.trim().is_empty());
    set(s, t, json!({ "rules": rules, "expiry_minutes": minutes }));
}

fn ask_to_create(s: &mut State, on: bool) {
    let creates = s.rules.creates();
    s.rules.rules.retain(|(tool, _)| !creates.contains(&tool.text));
    if on {
        s.rules.rules.extend(creates.iter().map(|tool| (TextEdit::new(tool), Decision::Ask)));
    }
}

fn line(s: &State, i: usize, twice: bool) -> El {
    let (tool, decision) = &s.rules.rules[i];
    let field = ui::input(format!("rules/{i}/tool"), &format!("Rule {}'s tool", i + 1), "mcp__server__tool, or a pattern with *", tool)
        .single_line()
        .font(TextStyle::new(12.0, 400.0).lh(20.0).mono())
        .on_edit_opt(edit_access_opt(move |s: &mut State| s.rules.rules.get_mut(i).map(|r| &mut r.0)));
    let field = if twice { field.border(1.0, theme::red()) } else { field };
    let ways = Decision::ALL.map(|d| {
        let on = d == *decision;
        ui::tap(format!("rules/{i}/{}", d.name()), d.name())
            .role("radio")
            .a11y_selected(on)
            .h(24.0)
            .px(8.0)
            .radius(4.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(text(d.name()).font(type_::SMALL).color(if on { ink(d) } else { theme::faint() }))
            .on_press(move |s: &mut State| {
                if let Some(rule) = s.rules.rules.get_mut(i) {
                    rule.1 = d;
                }
            })
    });
    let drop = ui::icon_button(format!("rules/{i}/drop"), &format!("Remove rule {}", i + 1), &icons::X, 26.0).on_press(move |s: &mut State| {
        if i < s.rules.rules.len() {
            s.rules.rules.remove(i);
        }
    });
    row().w_full().items_center().gap(6.0).child(field.w(0.0).grow(1.0)).child(row().gap(1.0).children(ways)).child(drop)
}

pub fn view(s: &State, t: &TaskRef) -> El {
    let ui_ = &s.rules;
    let (written, google) = (ui_.written(), &ui_.was.google_server);
    let twice = repeated(&written).map(str::to_owned);
    let prose = |said: String| text(said).font(type_::SMALL).color(theme::muted()).w_full().wrap();
    let faint = |said: &str| text(said.to_owned()).font(type_::SMALL).color(theme::faint()).w_full().wrap();
    let lead = format!(
        "For each tool or MCP server, the assistant may use it (allow), asks you first each time (ask) or never does (never), whatever its thread's mode. \
         Name a tool (mcp__{google}__send_gmail_message), a server for all its tools (mcp__{google}) or a pattern (mcp__{google}__*delete*). When several \
         match, never beats ask, and ask beats allow. They hold from the assistant's next run."
    );
    let is_twice = |i: usize| twice.as_ref().is_some_and(|t| written[i].tool.trim().eq_ignore_ascii_case(t));
    let lines = ui::scroller("rules/list").max_h(220.0).gap(6.0).children((0..written.len()).map(|i| line(s, i, is_twice(i)).key(format!("rule/{i}"))));
    let small =
        |key: &str, label: &str, glyph, off| ui::button(key, label, Kind::Ghost, Look { icon: Some(glyph), disabled: off, ..Look::default() }).h(26.0).px(8.0);
    let add = small("rules/add", "Add a rule", &icons::PLUS, false).on_press(|s: &mut State| s.rules.rules.push((TextEdit::default(), Decision::Ask)));
    let who = t.clone();
    let again = if ui_.resets { "Drop my rules for the defaults" } else { "Defaults" };
    let reset = small("rules/reset", again, &icons::ROTATE_CCW, ui_.was.is_default && !ui_.dirty()).help("Go back to the default rules").on_press(
        move |s: &mut State| {
            if std::mem::replace(&mut s.rules.resets, true) {
                set(s, &who, json!({ "reset": true }));
            }
        },
    );
    let creates = ui_.creates();
    let asks = creates.iter().all(|t| written.iter().any(|r| r.tool == *t && r.decision == Decision::Ask));
    let expiry = ui::input("rules/expiry", "Minutes until a prompt from a routine is denied", "0", &ui_.expiry)
        .single_line()
        .w(76.0)
        .on_edit(|s: &mut State| &mut s.rules.expiry);
    let tool = ui::input("rules/try", "A tool name to try the rules on", &format!("mcp__{google}__send_gmail_message"), &ui_.tool)
        .single_line()
        .font(TextStyle::new(12.0, 400.0).lh(20.0).mono())
        .on_edit(|s: &mut State| &mut s.rules.tool);
    let tried = (!ui_.tool.text.trim().is_empty()).then(|| match decide(&written, ui_.tool.text.trim()) {
        Some(r) => text(format!("{} ({})", r.decision.name(), r.tool.trim())).font(type_::SMALL).color(ink(r.decision)),
        None => text("no rule: the thread's mode decides").font(type_::SMALL).color(theme::faint()),
    });
    let label = |said: &str| text(said.to_owned()).font(type_::SMALL).color(theme::muted());
    let server = &ui_.was.board_server;
    let about = col()
        .key("about")
        .w_full()
        .gap(6.0)
        .child(faint("Claude: ask and never hold in every mode, Bypass included; in Don't ask, what a rule asks about is denied."))
        .child(faint(
            "Codex: for MCP tools, you answer its approvals yourself in Auto (not its reviewer); in Bypass and Don't ask it can't ask, so what a rule asks \
             about is refused, as is a tool that only a pattern allows. For its own tools (Bash, ApplyPatch), an ask rule makes it ask about every command \
             and file change in any mode, except commands it takes as safe. It can't be kept from its own tools, so with a never rule on them (or *) the \
             assistant won't run on Codex.",
        ))
        .child(faint(&format!(
            "The board's tools (mcp__{server}__…) are held by the board, for both. Deleting tasks, adding projects and changing automations always ask you, \
             so an ask rule doesn't ask about them twice."
        )));
    let mut body = vec![prose(lead), lines];
    if written.is_empty() {
        body.push(faint("No rules: the thread's mode decides everything.").key("none"));
    }
    if let Some(twice) = &twice {
        body.push(ui::error_text(&format!("\"{twice}\" has more than one rule: keep one for each tool or pattern.")).key("twice"));
    }
    body.push(row().key("more").w_full().gap(6.0).child(add).child(reset));
    let asking = ui::check_box("rules/creates", "Ask before the assistant creates a task on the board", asks);
    body.push(asking.on_press(move |s: &mut State| ask_to_create(s, !asks)));
    body.push(row().key("expiry").w_full().items_center().gap(8.0).child(label("Prompts from routines expire after")).child(expiry).child(label("minutes")));
    body.push(if ui_.minutes().is_some() {
        faint("0: never. Unanswered, the prompt is denied and the routine carries on without it.").key("rule-expiry")
    } else {
        ui::error_text("The expiry is a whole number of minutes, at most a week (10080).").key("rule-expiry-bad")
    });
    body.push(row().key("try").w_full().items_center().gap(8.0).child(label("Try a tool")).child(tool.w(0.0).grow(1.0)).children(tried));
    body.push(about);
    let go = t.clone();
    let look = Look { busy: ui_.action.busy(), disabled: !ui_.dirty() || twice.is_some() || ui_.minutes().is_none(), ..Look::default() };
    let foot = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .children(ui_.action.error.as_deref().map(|why| ui::error_text(why).key("why").w(0.0).grow(1.0)))
        .child(spacer().key("space"))
        .child(ui::button("rules/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("rules/save", "Save rules", Kind::Primary, look).on_press(move |s: &mut State, _: &mut Tx| save(s, &go)));
    ui::dialog("rules", "Approval rules", 672.0, body, foot, State::close_over)
}
