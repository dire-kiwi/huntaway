//! What is picked on the canvas, to be changed (apps/web/src/components/settings/workflows/NodeInspector.tsx).

use huntaway_client::logic::toolbox::OfProject;
use huntaway_client::logic::workflow::said::{CHECKS, column, port_label, share, value_label};
use huntaway_client::logic::workflow::shape::{MOST_WEIGHT, PATHS, ROUNDS};
use huntaway_client::logic::workflow::template;
use huntaway_client::logic::workflow::{Edge, Graph, Node};
use huntaway_client::model::{Config, Project};
use rune::tok::TextStyle;
use rune::{El, KeyEvent, Span, Tx, col, edit_access_opt, row, spacer, text};
use serde_json::{Value, json};

use super::{Editor, Field, LONG, Picked, number, write};
use crate::complete::{self, Step};
use crate::composer::growing;
use crate::form::{self, MONO};
use crate::reviewers::Place;
use crate::settings::{faint, field, help};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, reads};

const LABELS: [&str; 3] = ["plan", "artifact", "diagram"];
const STATUSES: [&str; 7] = ["backlog", "todo", "in_progress", "needs_attention", "in_review", "ready_for_merge", "done"];

macro_rules! templates {
    ($before:literal) => {
        concat!(
            $before,
            " Templates: {{task.key}}, {{task.title}}, {{task.description}}, {{branch}}, {{commit}}, {{workflow}}, {{issues}}, and {{<step id>.text}} or {{<step id>.issues}}."
        )
    };
}

impl Field {
    fn key(self) -> String {
        match self {
            Self::Id => "workflow/id".into(),
            Self::Said(key, ..) | Self::Count(key, ..) => format!("workflow/{key}"),
            Self::Weight(i) => format!("workflow/weight/{i}"),
            Self::Between => "workflow/separator".into(),
            Self::Skill => "workflow/skill".into(),
        }
    }
}

/// The values that can be written where the caret is.
struct Offered {
    start: usize,
    all: Vec<template::Named>,
    lit: usize,
}

fn offered(ed: &Editor, f: Field) -> Option<Offered> {
    let c = ed.completing;
    let edit = ed.texts.get(&f).filter(|_| c.of == Some(f))?;
    let typed = template::typed(&edit.text, edit.focus).filter(|t| c.closed != Some(t.start))?;
    let all = template::matches(template::values(&ed.graph, ed.at.as_deref()?), &typed.query);
    (!all.is_empty()).then(|| Offered { start: typed.start, lit: c.lit.min(all.len() - 1), all })
}

fn take(ed: &mut Editor, f: Field, start: usize, name: &str) {
    let Some(edit) = ed.texts.get_mut(&f) else { return };
    let (said, caret) = template::put(&edit.text, edit.focus, start, name);
    write(edit, &said);
    edit.set_caret(caret);
    ed.written(f);
}

fn on_key(s: &mut State, f: Field, k: &KeyEvent) -> bool {
    let ed = &mut s.workflow;
    let Some(of) = offered(ed, f) else { return false };
    match complete::step(k, of.lit, of.all.len()) {
        Some(Step::To(i)) => ed.completing.lit = i,
        Some(Step::Take) => take(ed, f, of.start, &of.all[of.lit].name),
        Some(Step::Close) => ed.completing.closed = Some(of.start),
        None => return false,
    }
    true
}

/// The inspector of a step: how it is drawn from the editor.
struct View<'a> {
    s: &'a State,
    ed: &'a Editor,
    n: &'a Node,
    p: Option<&'a Project>,
}

impl View<'_> {
    fn graph(&self) -> &Graph {
        &self.ed.graph
    }

    fn input(&self, f: Field, label: &str, hint: &str) -> El {
        self.area(f, label, hint).single_line()
    }

    fn area(&self, f: Field, label: &str, hint: &str) -> El {
        ui::input(f.key(), label, hint, &self.ed.edit(f))
            .on_edit_opt(edit_access_opt(move |s: &mut State| s.workflow.edit_of(f)))
            .on_input_change(move |s: &mut State, _: &mut Tx| s.workflow.written(f))
            .on_focus_change(move |s: &mut State, on, _: &mut Tx| if on { s.workflow.completing.of = Some(f) } else { s.workflow.left(f) })
    }

    fn count(&self, f: Field, label: &str, hint: &str) -> El {
        row().child(self.input(f, label, hint).w(88.0))
    }

    /// A text that can have values in it, of several lines when it is `tall`.
    fn template(&self, key: &'static str, label: &str, hint: &str, tall: Option<f32>) -> El {
        let f = Field::Said(key, LONG, false);
        let edit = if tall.is_some() { self.area(f, label, hint) } else { self.input(f, label, hint) };
        let edit = edit.font(MONO).on_key_preview(move |s: &mut State, k, _: &mut Tx| on_key(s, f, k));
        let edit = match tall {
            Some(least) => growing(edit.min_h(least), 8.0, 260.0).w_full(),
            None => edit.w_full(),
        };
        let list = offered(self.ed, f).map(|of| {
            let start = of.start;
            let line = |(i, v): (usize, &template::Named)| {
                let name = v.name.clone();
                complete::option(format!("value/{name}"), v.label.clone(), i == of.lit)
                    .px(8.0)
                    .py(4.0)
                    .child(text(format!("{{{{{name}}}}}")).font(MONO).color(theme::accent()).nowrap())
                    .child(text(v.label.clone()).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).truncate())
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        take(&mut s.workflow, f, start, &name);
                        tx.focus(f.key(), false);
                    })
            };
            let lines = of.all.iter().enumerate().map(line);
            let list = ui::scroller("workflow/values").role("listbox").label("Template values").max_h(200.0).padding(4.0);
            list.w_full().radius(8.0).fill(theme::panel2()).border(1.0, theme::line_strong()).children(lines)
        });
        col().w_full().gap(4.0).child(edit).children(list)
    }

    fn select(&self, key: &'static str, label: &str, lines: Vec<(String, String)>, now: &str, then: impl Fn(&mut Editor, &str) + 'static) -> El {
        form::select(&format!("workflow/{key}"), label, lines, now, move |s, id| then(&mut s.workflow, id)).w_full()
    }

    fn toggle(&self, key: &'static str, label: &str) -> El {
        let on = self.n.flag(key);
        form::switch(format!("workflow/{key}"), label, on, true).on_press(move |s: &mut State| s.workflow.set(key, (!on).then_some(Value::Bool(true))))
    }

    /// Where the value of an input comes from, or `own` when nothing is wired into it.
    fn wired(&self, input: &str, own: impl FnOnce() -> El) -> El {
        let Some(w) = self.graph().wire(&self.n.id, input) else { return own() };
        let from = self.graph().node(&w.from).map_or_else(|| w.from.clone(), Node::title);
        let (id, to) = (self.n.id.clone(), input.to_owned());
        let off = ui::icon_button(format!("workflow/unwire/{input}"), "Unwire it, to use its own text", &icons::UNPLUG, 24.0)
            .on_press(move |s: &mut State| s.workflow.change(|g| g.unwire(&id, &to)));
        row()
            .key(format!("wired/{input}"))
            .w_full()
            .items_center()
            .gap(8.0)
            .pl(10.0)
            .pr(4.0)
            .py(3.0)
            .radius(6.0)
            .fill(theme::amber().alpha(0.08))
            .border(1.0, theme::amber().alpha(0.3))
            .child(ui::dot(6.0, theme::amber()))
            .child(text(format!("From {from} · {}", value_label(&w.port))).font(type_::SMALL).color(theme::fg()).w(0.0).grow(1.0).truncate())
            .child(off)
    }

    fn checks(&self, label: &str, of: &[&str]) -> Vec<El> {
        let now = self.n.said("check");
        let lines = CHECKS.iter().filter(|(id, _)| of.contains(id)).map(|(id, l)| ((*id).to_owned(), (*l).to_owned())).collect();
        let check = self.select("check", label, lines, now, |ed, id| {
            ed.set(
                "value",
                match id {
                    "task_type" => Some("code".into()),
                    "label" => Some(LABELS[0].into()),
                    _ => None,
                },
            );
            ed.set("check", Some(id.into()));
        });
        let value = |label: &str, lines: Vec<(String, String)>| {
            let now = self.n.said("value");
            let now = if now.is_empty() { lines[0].0.clone() } else { now.to_owned() };
            form::field(label, None, self.select("value", label, lines, &now, |ed, id| ed.set("value", Some(id.into()))))
        };
        let more = match now {
            "task_type" => Some(value("Type", form::lines(&[("code", "Code"), ("scratch", "Scratch")]))),
            "label" => Some(value("Label", form::lines(&LABELS.map(|l| (l, l))))),
            _ => None,
        };
        std::iter::once(form::field(label, None, check)).chain(more).collect()
    }

    fn column(&self) -> Vec<El> {
        let (n, g) = (self.n, self.graph());
        let status = n.said("status");
        let (starts, merge) = (status == "in_progress", status == "ready_for_merge");
        let taken = |st: &str| g.nodes.iter().any(|x| x.id != n.id && x.is_column(st));
        let lines = STATUSES.iter().filter(|st| !taken(st)).map(|st| ((*st).to_owned(), column(st))).collect();
        let which = self.select("status", "Column", lines, status, |ed, id| {
            let none = matches!(id, "needs_attention" | "done");
            if none {
                ed.set("prompt", Some("".into()));
            }
            if none || id == "ready_for_merge" {
                ed.set("done_when", None);
            }
            ed.set("status", Some(id.into()));
        });
        let mut all = vec![field("Column", "A workflow has one step for each column.", which)];
        if !n.ins().is_empty() {
            let (label, about) = if starts {
                ("Start prompt", templates!("What the task's agent starts with, after the task's title and description. Blank is the project's start prompt."))
            } else if merge {
                ("How to merge", templates!("The agent's merge instructions, in place of the project's. Blank is the project's."))
            } else {
                ("Prompt", templates!("Sent to the task's agent when the task enters the column. Blank sends nothing, and what comes after runs at once."))
            };
            all.push(field(label, about, self.wired("prompt", || self.template("prompt", label, "", Some(90.0)))));
        }
        let waits = g.waits(n);
        if waits && !merge {
            let lines = form::lines(&[("run_end", "The agent's turn ends (not asking you anything)"), ("finish", "The agent says so, with finish_work")]);
            let now = if n.said("done_when") == "finish" { "finish" } else { "run_end" };
            let when = self.select("done_when", "Done when", lines, now, |ed, id| ed.set("done_when", (id == "finish").then(|| id.into())));
            all.push(form::field("Done when", None, when));
        }
        if starts && g.edges.iter().any(|e| e.input.is_none() && e.to == n.id) {
            let about = "A line back into In progress gives the agent its work again. How many times in a row it can before the task moves to Needs attention instead (3 when blank).";
            all.push(field("Rounds", about, self.count(Field::Count("max_rounds", 20, true), "Rounds", &ROUNDS.to_string())));
        }
        all.extend(self.sent(waits));
        all.push(faint(format!("{} A line into it moves the task here.", self.ends(waits, &g.merge_note(&n.id)))).key("ends"));
        all
    }

    /// What a column's agent is sent, as far as that is known here.
    fn sent(&self, waits: bool) -> Option<El> {
        let (n, g) = (self.n, self.graph());
        let merge = n.said("status") == "ready_for_merge";
        let note = if merge { g.merge_note(&n.id) } else { g.done_note(&n.id) };
        let placed = g.edges.iter().any(|e| e.input.is_some() && e.from == n.id && e.port == "next");
        let boxed = |title: &str, body: Vec<El>| {
            let body = col().w_full().gap(8.0).padding(10.0).radius(6.0).fill(theme::panel2()).children(body);
            col().key("sent").w_full().gap(4.0).child(text(title.to_owned()).font(type_::SMALL).color(theme::muted())).child(body)
        };
        let said = |said: &str| text(said.to_owned()).font(type_::SMALL.lh(17.0)).color(theme::fg()).w_full().wrap();
        if !waits {
            return (placed && !note.is_empty()).then(|| boxed("What happens next, as its value gives it", vec![said(&note)]));
        }
        let own = n.said("prompt").trim();
        let theirs = self.p.and_then(|p| if merge { p.merge_prompt.as_deref() } else { p.start_prompt.as_deref() }).map(str::trim).unwrap_or_default();
        let inherits = merge || n.said("status") == "in_progress";
        let mut all = Vec::new();
        all.extend(merge.then(|| faint("The board's merge message first: which branch to merge into which, and that the task is merged.")));
        if g.wire(&n.id, "prompt").is_some() {
            all.push(faint("The value wired into its prompt."));
        } else if !own.is_empty() {
            all.push(said(own));
        } else if inherits && !theirs.is_empty() {
            all.push(faint(if merge { "The project's merge prompt:" } else { "The project's start prompt:" }));
            all.push(said(theirs));
        } else if inherits {
            all.push(faint(if merge { "The board's default merge prompt." } else { "The board's default start prompt." }));
        }
        all.extend(merge.then(|| {
            faint(if note.is_empty() {
                "Then what to do if it can't merge, and to set the task to Done once it is."
            } else {
                "Then what to do if it can't merge, and how to say it's merged:"
            })
        }));
        if !note.is_empty() {
            all.extend(placed.then(|| faint("What happens next, where it's wired:")));
            all.push(said(&note));
        }
        (!all.is_empty()).then(|| boxed("What the agent is sent", all))
    }

    /// When a column's work is done.
    fn ends(&self, waits: bool, merge_note: &str) -> &'static str {
        if self.n.said("status") == "ready_for_merge" {
            if merge_note.is_empty() {
                "Its done comes once the task is merged: its agent sets it done. A line from its done into Done (directly, or after steps) has the workflow move it there instead, once the agent says it's merged."
            } else {
                "Its done comes once the agent says the task is merged (with finish_work), and the line into Done moves it there."
            }
        } else if !waits {
            "Its done comes as soon as a task moves here."
        } else if self.n.said("done_when") == "finish" {
            "Its done comes once the agent calls finish_work and ends its turn: a turn that ends without it, or with a question for you, leaves the task in Needs attention until the agent is done. Meanwhile the task stays in In progress rather than going to In review."
        } else {
            "Its done comes once the agent's turn ends: one that asks you something leaves the task in Needs attention until the agent is done. Meanwhile the task stays in In progress rather than going to In review: with nothing after done, it goes there then."
        }
    }

    fn value(&self) -> Vec<El> {
        let (n, g) = (self.n, self.graph());
        let name = self.input(Field::Said("label", 60, true), "Name", &n.kind_title());
        let mut all = vec![field("Name", "What the canvas and the wires from it call it.", name)];
        match n.kind.as_str() {
            "text" => all.push(field("Text", templates!("What it gives, as it is written."), self.template("text", "Text", "", Some(108.0)))),
            "task" => all.push(faint("The task's title, description, key, branch, commit, pull request and labels, as values.").key("about")),
            "project_prompt" => {
                let lines = form::lines(&[("start", "Starting a task"), ("review", "Reviewing its changes"), ("merge", "Merging it")]);
                let which = self.select("which", "Prompt", lines, n.said("which"), |ed, id| ed.set("which", Some(id.into())));
                all.push(field("Prompt", "The project's own, from its Prompts settings, or the board's if it has none.", which));
            }
            "compose" => {
                let about = templates!(
                    "Each {{name}} without a dot is an input to wire a value into; unwired, it's the template's own value (such as {{issues}}) or left as it is."
                );
                all.push(field("Template", about, self.template("template", "Template", "", Some(108.0))));
            }
            "join" => {
                all.push(form::field("Inputs", None, self.count(Field::Count("count", 8, false), "Inputs", "")));
                let between = self.input(Field::Between, "Between them", "").font(MONO);
                all.push(field("Between them", "\\n is a new line. The inputs without text are left out.", between));
            }
            _ => all.extend(self.checks("Gives its yes input when", &["has_pr", "task_type", "label"])),
        }
        let input = |k: String| {
            let none = || text("Nothing wired").font(type_::SMALL).color(theme::faint());
            let name = text(value_label(&k).to_owned()).font(MONO).color(theme::muted()).w(56.0).truncate();
            row().key(format!("input/{k}")).w_full().min_h(26.0).items_center().gap(8.0).child(name).child(col().w(0.0).grow(1.0).child(self.wired(&k, none)))
        };
        let ins: Vec<El> = n.ins().into_iter().map(input).collect();
        if !ins.is_empty() {
            let title = text("Inputs").font(type_::SMALL).color(theme::muted());
            all.push(col().key("inputs").w_full().gap(4.0).child(title).children(ins));
        }
        let uses = g.edges.iter().filter(|e| e.input.is_some() && e.from == n.id).count();
        let used = match uses {
            0 => "Wire it into an input to use it.".to_owned(),
            1 => "It goes into 1 input.".to_owned(),
            n => format!("It goes into {n} inputs."),
        };
        let read = "A value is read when the step it goes into runs: a step's output is from its run, or the workflow's last run on the task that ran it.";
        all.push(faint(format!("{read} {used}")).key("used"));
        all
    }

    fn agent(&self) -> Vec<El> {
        let (s, n) = (self.s, self.n);
        let output = form::lines(&[("text", "Text: its last message"), ("verdict", "Verdict: pass, or the serious issues it found")]);
        let mut all = vec![
            form::field("Name", None, self.input(Field::Said("name", 60, false), "Name", "")),
            form::field("Output", None, self.select("output", "Output", output, n.said("output"), |ed, id| ed.set("output", Some(id.into())))),
            field("Tab", "The task panel tab its output shows in. Steps can share one.", self.input(Field::Said("tab", 30, true), "Tab", "No tab")),
        ];
        if let (Some(p), Some(who)) = (self.p, &self.ed.who) {
            let configs: Vec<&Config> = s.board.configs.iter().filter(|c| c.host_id == p.host_id).collect();
            let theirs = s.board.profiles.iter().find(|x| x.host_id == p.host_id && x.id == p.profile_id).and_then(|x| x.default_model.as_deref());
            let inherits = [p.model.as_deref(), theirs];
            let place =
                Place { key: "workflow/who", host: &p.host_id, configs: &configs, inherits: &inherits, extras: None, list: |s| s.workflow.who.as_mut() };
            all.extend(place.one(s, who).map(|one| form::field("Agent", None, one)));
        }
        let about = templates!("Blank is the review instructions for a verdict, or \"report on the work\" for text.");
        all.push(field("Instructions", about, self.wired("prompt", || self.template("prompt", "Instructions", "", Some(108.0)))));
        all.extend(self.tools());
        all.push(self.toggle("input_only", "Work only on what the steps before it wrote"));
        all.push(self.toggle("keep_conversation", "Keep its conversation from one run to the next"));
        let how = if n.flag("keep_conversation") {
            "and each run goes on from the conversation it had the last time (a reviewer remembers what it found in the rounds before), while its agent, model and effort stay the same"
        } else {
            "in a fresh conversation each run"
        };
        let told = if n.flag("input_only") { ", and isn't told where the task's work is" } else { "" };
        let said = format!(
            "It runs in a thread of its own on the task's worktree, with read-only tools, {how}. It's given the output of the agent steps before it{told}."
        );
        all.push(faint(said).key("how"));
        all
    }

    /// The skills it is asked to use, and the servers it doesn't have.
    fn tools(&self) -> Vec<El> {
        let Some(p) = self.p else { return Vec::new() };
        let (skills, off) = (self.n.list("skills"), self.n.list("disabled_mcp_servers"));
        let got: reads::Got<OfProject> = self.s.read_as(&p.host_id, "agentTools.project", json!({ "project_id": p.id }), None);
        let config = Some(self.n.said("claude_config_id")).filter(|c| !c.is_empty());
        let [mut known, mut servers] = got.is().map(|t| t.choices(config)).unwrap_or_default();
        let none = got.is().is_some() && known.is_empty();
        known.extend(skills.iter().filter(|k| !known.contains(k)).cloned().collect::<Vec<_>>());
        servers.extend(off.iter().filter(|k| !servers.contains(k)).cloned().collect::<Vec<_>>());
        let toggled = |of: &[String], name: &str| -> Vec<String> {
            if of.iter().any(|x| x == name) {
                of.iter().filter(|x| *x != name).cloned().collect()
            } else {
                of.iter().cloned().chain([name.to_owned()]).collect()
            }
        };
        let skill = |name: &String| {
            let to = toggled(&skills, name);
            chip(format!("workflow/skill/{name}"), &format!("/{name}"), skills.contains(name))
                .on_press(move |s: &mut State| s.workflow.set("skills", Some(json!(to))))
        };
        let server = |name: &String| {
            let to = toggled(&off, name);
            chip(format!("workflow/server/{name}"), name, !off.contains(name))
                .on_press(move |s: &mut State| s.workflow.set("disabled_mcp_servers", (!to.is_empty()).then(|| json!(to))))
        };
        let adds =
            self.input(Field::Skill, "Another skill", "Another skill").w(116.0).h(24.0).font(MONO).on_submit(|s: &mut State, _: &mut Tx| s.workflow.finish());
        let wrap = |key: &str| row().key(key.to_owned()).w_full().flex_wrap().items_center().gap(4.0);
        let used = "It's asked to use the ones picked, as a message naming them asks a thread's agent.";
        let had = "It has the project's servers, as its threads do: click one to turn it off for this step.";
        let all = col().w_full().gap(4.0).child(wrap("skills").children(known.iter().map(skill)).child(adds));
        let all = all.children(none.then(|| faint("The project's agents have no skills from the board yet.")));
        let theirs = if !servers.is_empty() {
            wrap("servers").children(servers.iter().map(server))
        } else {
            faint(match &got {
                reads::Got::Asking => "…",
                reads::Got::Refused(_) => "Couldn't read the project's MCP servers.",
                reads::Got::Is(_) => "The project's agents have none.",
            })
        };
        vec![field("Skills", used, all), field("MCP servers", had, theirs)]
    }

    fn split(&self) -> Vec<El> {
        let (n, g) = (self.n, self.graph());
        let weights = n.weights();
        let path = |(i, port): (usize, &&str)| {
            let to: Vec<String> = g
                .edges
                .iter()
                .filter(|e| e.input.is_none() && e.from == n.id && e.port == **port)
                .map(|e| g.node(&e.to).map_or_else(|| "?".to_owned(), Node::title))
                .collect();
            let (to, letter) = (if to.is_empty() { "Nothing connected".to_owned() } else { to.join(", ") }, port.to_uppercase());
            let id = n.id.clone();
            let gone = (weights.len() > 2).then(|| {
                ui::icon_button(format!("workflow/path/{port}/remove"), &format!("Remove path {letter}"), &icons::TRASH_2, 24.0).on_press(
                    move |s: &mut State| {
                        s.workflow.finish();
                        s.workflow.change(|g| g.remove_path(&id, i));
                    },
                )
            });
            let small = |said: String, ink| text(said).font(type_::SMALL).color(ink);
            row()
                .key(format!("path/{port}"))
                .w_full()
                .items_center()
                .gap(8.0)
                .child(text(letter.clone()).font(MONO).color(theme::fg()).w(12.0))
                .child(self.input(Field::Weight(i), &format!("Weight of path {letter}"), "").w(64.0))
                .child(small(format!("{}%", share(&weights, i)), theme::muted()).w(34.0))
                .child(small(format!("→ {to}"), theme::faint()).w(0.0).grow(1.0).truncate().help(to))
                .children(gone)
        };
        let paths = PATHS.iter().take(weights.len()).enumerate().map(path);
        let more: Value = weights.iter().copied().chain([50.0]).map(number).collect();
        let add = (weights.len() < PATHS.len()).then(|| {
            let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
            let add =
                ui::button("workflow/path/add", "Add a path", Kind::Ghost, look).on_press(move |s: &mut State| s.workflow.set("weights", Some(more.clone())));
            row().key("more").child(add)
        });
        let none = (weights.iter().sum::<f64>() <= 0.0).then(|| ui::error_text("Give a path a weight above 0."));
        let title = row()
            .items_center()
            .gap(4.0)
            .child(text("Paths").font(type_::SMALL).color(theme::muted()))
            .child(help("Paths", format!("How likely each is, by its weight of up to {MOST_WEIGHT} out of all of them.")));
        let again = if n.flag("each_run") {
            "Each run picks again."
        } else {
            "A task keeps the path it took the first time, so the same reviewer sees all of its rounds."
        };
        let said = format!(
            "A run takes one of its paths at random, each as likely as its weight says (out of all of them), to compare two reviewers on the same kind of work, say. {again} Its path value (and {{{{{}.path}}}}) is the path it took: A, B…",
            n.id
        );
        vec![
            col().key("paths").w_full().gap(6.0).child(title).children(paths).children(add).children(none),
            self.toggle("each_run", "Pick again each run"),
            faint(said).key("how"),
        ]
    }

    fn message(&self) -> Vec<El> {
        let about = templates!("Blank sends the serious issues the verdict steps found.");
        let rounds = "How many times in a row it sends before its out of rounds outcome runs (or, with nothing connected, the task moves to Needs attention).";
        vec![
            field("Message", about, self.wired("message", || self.template("message", "Message", "", Some(90.0)))),
            field("Rounds", rounds, self.count(Field::Count("max_rounds", 20, false), "Rounds", "")),
        ]
    }

    fn pull_request(&self) -> Vec<El> {
        let title = templates!("Blank is the task's key and title.");
        let body = "Blank is the task's agent's last message (or else the task's description), written by the board, not an agent. An agent step before it can write one: {{<step id>.text}}, or wire its text in.";
        vec![
            field("Title", title, self.wired("title", || self.template("title", "Title", "{{task.key}}: {{task.title}}", None))),
            field("Body", body, self.wired("body", || self.template("body", "Body", "", Some(90.0)))),
            self.toggle("draft", "Open it as a draft"),
            faint("The board pushes the task's branch and opens its pull request into the branch it started from, as the project's GitHub account. Had one when the task has a pull request already; failed when its branch has no commits of its own, or GitHub refused.").key("how"),
        ]
    }

    fn all(&self) -> Vec<El> {
        let (n, g) = (self.n, self.graph());
        let (glyph, ink) = super::canvas::mark(&n.kind);
        let id = n.id.clone();
        let can = g.can_remove(n);
        let gone =
            can.then(|| ui::icon_button("workflow/remove", "Remove this step", &icons::TRASH_2, 24.0).on_press(move |s: &mut State| s.workflow.remove(&id)));
        let title = text(n.title()).role("heading").font(TextStyle::new(13.0, 600.0)).color(theme::fg()).w(0.0).grow(1.0).truncate();
        let head = row().key("head").w_full().min_h(24.0).items_center().gap(6.0).child(ui::icon(glyph, 12.0, ink)).child(title).children(gone);
        let mut all = vec![head, field("Id", "How templates name its output, e.g. {{reviewer.text}}.", self.input(Field::Id, "Id", "").font(MONO))];
        match n.kind.as_str() {
            "trigger" => all.push(faint("Where a run you start from the task's details begins. Without a start, a workflow run by hand begins at its column for the task's column. Runs of their own begin at the columns.").key("about")),
            "column" => all.extend(self.column()),
            "condition" => {
                all.extend(self.checks("Checks whether", &CHECKS.map(|(id, _)| id)));
                all.extend((n.said("check") == "changed").then(|| {
                    faint("Yes when the task's branch or its agent's last run differ from the workflow's last finished run on it, and always when it's run by hand.").key("how")
                }));
            }
            "agent" => all.extend(self.agent()),
            "split" => all.extend(self.split()),
            "send_to_task" => all.extend(self.message()),
            "open_pr" => all.extend(self.pull_request()),
            _ => all.extend(self.value()),
        }
        if n.kind != "trigger" && g.edges.iter().filter(|e| e.to == n.id).count() > 1 {
            let lines = form::lines(&[("any", "Any of its inputs arrives"), ("all", "All of its inputs arrive")]);
            let now = if n.said("join") == "all" { "all" } else { "any" };
            let when = self.select("join", "Runs when", lines, now, |ed, id| ed.set("join", (id == "all").then(|| id.into())));
            all.push(form::field("Runs when", None, when));
        }
        all.extend((!can).then(|| {
            row()
                .key("needed")
                .items_center()
                .gap(6.0)
                .child(ui::icon(&icons::FLAG, 11.0, theme::faint()))
                .child(faint("A workflow needs a start or a column.").w(0.0).grow(1.0))
                .w_full()
        }));
        all
    }
}

fn chip(key: String, label: &str, on: bool) -> El {
    let ink = if on { theme::fg() } else { theme::faint() };
    ui::tap(key, label)
        .a11y_selected(on)
        .h(24.0)
        .px(8.0)
        .gap(4.0)
        .radius(12.0)
        .fill(if on { theme::accent().alpha(0.15) } else { rune::Color::TRANSPARENT })
        .border(1.0, if on { theme::accent().alpha(0.5) } else { theme::line() })
        .children(on.then(|| ui::icon(&icons::CHECK, 11.0, theme::accent())))
        .child(text(label.to_owned()).font(MONO).color(ink).nowrap())
}

fn line(ed: &Editor, e: &Edge) -> Vec<El> {
    let title = |id: &str| ed.graph.node(id).map_or_else(|| id.to_owned(), Node::title);
    let (from, to) = (title(&e.from), title(&e.to));
    // What stands out of each part.
    let parts = match &e.input {
        Some(k) => [(from, true), (format!("'s {} goes into ", value_label(&e.port)), false), (to, true), (format!("'s {}.", value_label(k)), false)],
        None => {
            let port = ed.graph.node(&e.from).map_or_else(|| port_label(&e.port).to_owned(), |n| n.port_said(&e.port));
            [(format!("When {from}"), true), (format!(" ends with {port}, "), false), (to, true), (" runs.".to_owned(), false)]
        }
    };
    let mut said = String::new();
    let mut spans = Vec::new();
    for (part, strong) in parts {
        let from = said.len();
        said += &part;
        if strong {
            spans.push(Span::new(from, said.len()).color(theme::fg()));
        }
    }
    let id = super::line_id(e);
    let look = Look { icon: Some(&icons::TRASH_2), ..Look::default() };
    let gone = ui::button("workflow/cut", "Remove", Kind::Ghost, look).on_press(move |s: &mut State| s.workflow.cut(&id));
    let title = if e.input.is_some() { "Wire" } else { "Connection" };
    vec![
        text(title).key("title").role("heading").font(TextStyle::new(13.0, 600.0)).color(theme::fg()),
        text(said).key("said").spans(spans).font(type_::NAV.lh(19.0)).color(theme::muted()).w_full().wrap(),
        row().key("gone").child(gone).child(spacer().key("space")),
    ]
}

pub fn view(s: &State) -> Vec<El> {
    let ed = &s.workflow;
    match ed.picked() {
        Some(Picked::Step(n)) => {
            let (host, id) = &ed.of;
            View { s, ed, n, p: s.project(host, id) }.all()
        }
        Some(Picked::Line(e)) => line(ed, e),
        None => vec![
            faint("Click a step to change it.").key("click"),
            faint("A step runs once a step before it ends on an outcome connected to it, or once all of them have (all inputs). One whose inputs can't come is skipped.").key("runs"),
            faint("A line into a column moves the task there, and the run goes on from that column once its work is done: what comes after a column is the next run's. Send to the task's agent ends the run too: the agent's work then goes on from In progress. After its rounds, its out of rounds outcome runs instead, or the task moves to Needs attention.").key("columns"),
        ],
    }
}
