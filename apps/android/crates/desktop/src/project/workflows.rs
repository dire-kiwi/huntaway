//! A project's workflows: which there are, and changing one on a canvas
//! (apps/web/src/components/settings/Workflows.tsx and settings/workflows/WorkflowEditor.tsx).

mod canvas;
mod inspector;

use std::collections::HashMap;
use std::rc::Rc;

use huntaway_client::logic::workflow::edit::{self, MOST_NODES, New, STEPS, VALUES};
use huntaway_client::logic::workflow::presets::{PRESETS, Preset, Source};
use huntaway_client::logic::workflow::shape::MOST_WEIGHT;
use huntaway_client::logic::workflow::{Edge, Graph, Node, Workflow};
use huntaway_client::model::{Profile, Project, Reviewer};
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, row, spacer, text};
use rune_kit::NodeGraphState;
use serde_json::{Value, json};

use crate::confirm::{self, Confirm};
use crate::reads::Got;
use crate::reviewers::List;
use crate::settings::{self, Dialog, boxed, entry_line, faint, help};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

const LIST: &str = "workflows.list";
/// What saving one is named in [`settings::act`].
const SAVE: &str = "workflow";

/// What is written in a field of the picked step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Id,
    /// A text, how long it can be and whether it can be left out.
    Said(&'static str, usize, bool),
    /// A whole number from 1, the most it can be and whether it can be left out.
    Count(&'static str, u32, bool),
    Weight(usize),
    /// What a join has between its texts, its new lines written out.
    Between,
    /// A skill that isn't in the list.
    Skill,
}

const LONG: usize = usize::MAX;

/// Where the values that can be written after `{{` are listed.
#[derive(Clone, Copy, Debug, Default)]
struct Completing {
    of: Option<Field>,
    lit: usize,
    /// The `{{` whose list was closed.
    closed: Option<usize>,
}

/// A workflow as it is changed, and all there is to its canvas.
#[derive(Default)]
pub struct Editor {
    /// Its project, by its host and id.
    of: (String, String),
    /// The one that is changed: a new one has none.
    id: Option<String>,
    /// What it is called where it is saved, for the dialog's title.
    called: String,
    replaces_board: bool,
    was: (String, bool, Graph),
    name: TextEdit,
    on: bool,
    graph: Rc<Graph>,
    canvas: NodeGraphState,
    /// Where the canvas has its middle, so that all is in sight before anything is known of its size.
    middle: (f64, f64),
    fitted: bool,
    /// The step whose fields are written.
    at: Option<String>,
    texts: HashMap<Field, TextEdit>,
    /// The login, the model and the effort of its agent.
    who: Option<List>,
    completing: Completing,
    error: Option<String>,
}

/// What is picked on the canvas, when that is one thing.
enum Picked<'a> {
    Step(&'a Node),
    Line(&'a Edge),
}

fn line_id(e: &Edge) -> String {
    let base = format!("{}.{}->{}", e.from, e.port, e.to);
    e.input.as_ref().map_or(base.clone(), |k| format!("{base}.{k}"))
}

fn or_none(said: &str) -> Option<Value> {
    (!said.is_empty()).then(|| said.into())
}

/// A number as it is sent: a whole one without a point.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 { json!(n as i64) } else { json!(n) }
}

impl Editor {
    fn new(p: &Project, had: Option<&Workflow>, name: &str, graph: Graph, replaces_board: bool) -> Self {
        let on = had.is_none_or(|w| w.enabled);
        let first = graph.nodes.iter().find(|n| matches!(n.kind.as_str(), "trigger" | "column")).map(|n| n.id.clone());
        let mut made = Self {
            of: (p.host_id.clone(), p.id.clone()),
            id: had.map(|w| w.id.clone()),
            called: had.map(|w| w.name.clone()).unwrap_or_default(),
            replaces_board,
            was: (name.to_owned(), on, graph.clone()),
            name: TextEdit::new(name),
            on,
            middle: canvas::middle(&graph),
            graph: Rc::new(graph),
            canvas: canvas::empty(),
            ..Self::default()
        };
        made.mirror();
        if let Some(id) = first {
            made.pick(&id);
        }
        made
    }

    fn picked(&self) -> Option<Picked<'_>> {
        let (steps, lines) = (self.canvas.selected_nodes(), self.canvas.selected_edges());
        match (steps.len(), lines.len()) {
            (1, 0) => Some(Picked::Step(self.graph.node(steps.first()?.as_str())?)),
            (0, 1) => {
                let id = lines.first()?.as_str();
                self.graph.edges.iter().find(|e| line_id(e) == id).map(Picked::Line)
            }
            _ => None,
        }
    }

    fn step(&self) -> Option<&Node> {
        self.graph.node(self.at.as_deref()?)
    }

    fn change(&mut self, with: impl FnOnce(&mut Graph)) {
        with(Rc::make_mut(&mut self.graph));
        self.mirror();
    }

    /// Changes the picked step otherwise than by what is written.
    fn set(&mut self, key: &str, to: Option<Value>) {
        self.finish();
        let Some(id) = self.at.clone() else { return };
        self.change(|g| g.set(&id, key, to));
    }

    fn pick(&mut self, id: &str) {
        self.canvas.select_node(&id.into(), false);
        self.follow();
    }

    /// Has the fields be those of the step that is picked now.
    fn follow(&mut self) {
        let now = if let Some(Picked::Step(n)) = self.picked() { Some(n.id.clone()) } else { None };
        if now == self.at {
            return;
        }
        self.finish();
        self.at = now;
        self.completing = Completing::default();
        self.who = self.step().filter(|n| n.kind == "agent").map(|n| {
            let own = |key: &str| Some(n.said(key)).filter(|s| !s.is_empty()).map(str::to_owned);
            let who = Reviewer { claude_config_id: own("claude_config_id"), model: own("model"), effort: own("effort"), ..Reviewer::default() };
            List::of(false, &[who])
        });
    }

    /// Puts what the fields have, and the graph hasn't yet, into it.
    fn finish(&mut self) {
        let Some(id) = self.at.clone() else { return };
        if let Some(who) = self.who.as_ref().and_then(|w| w.value().into_iter().next()) {
            let graph = Rc::make_mut(&mut self.graph);
            for (key, own) in [("claude_config_id", who.claude_config_id), ("model", who.model), ("effort", who.effort)] {
                graph.set(&id, key, own.map(Value::from));
            }
        }
        if let Some(skill) = self.texts.get(&Field::Skill).map(|t| t.text.trim().trim_start_matches(['/', '$']).to_owned()) {
            let mut all = self.step().map(|n| n.list("skills")).unwrap_or_default();
            if !skill.is_empty() && !all.contains(&skill) {
                all.push(skill);
                self.change(|g| g.set(&id, "skills", Some(json!(all))));
            }
        }
        let to = self.texts.get(&Field::Id).map(|t| edit::id_of(&t.text)).unwrap_or_default();
        self.texts.clear();
        if Rc::make_mut(&mut self.graph).rename(&id, &to) {
            let picked = self.canvas.is_node_selected(&id.as_str().into());
            self.at = Some(to.clone());
            self.mirror();
            if picked {
                self.canvas.select_node(&to.as_str().into(), false);
            }
        }
    }

    /// What a field shows until it is written in.
    fn has(&self, f: Field) -> String {
        let Some(n) = self.step() else { return String::new() };
        let number = |n: f64| if n == 0.0 { String::new() } else { n.to_string() };
        match f {
            Field::Id => n.id.clone(),
            Field::Said(key, ..) => n.said(key).to_owned(),
            Field::Count(key, ..) => number(n.num(key)),
            Field::Weight(i) => n.weights().get(i).copied().unwrap_or_default().to_string(),
            Field::Between => n.said("separator").replace('\n', "\\n"),
            Field::Skill => String::new(),
        }
    }

    fn edit(&self, f: Field) -> TextEdit {
        self.texts.get(&f).cloned().unwrap_or_else(|| TextEdit::new(self.has(f)))
    }

    fn edit_of(&mut self, f: Field) -> Option<&mut TextEdit> {
        self.step()?;
        let has = self.has(f);
        Some(self.texts.entry(f).or_insert_with(|| TextEdit::new(has)))
    }

    /// Something was written in a field.
    fn written(&mut self, f: Field) {
        (self.completing.lit, self.completing.closed) = (0, None);
        let Some(edit) = self.texts.get_mut(&f) else { return };
        let kept: String = match f {
            Field::Id => edit::id_of(&edit.text),
            Field::Said(_, most, _) => edit.text.chars().take(most).collect(),
            _ => edit.text.clone(),
        };
        if kept != edit.text {
            write(edit, &kept);
        }
        let Some(n) = self.step() else { return };
        let count = |most: u32| json!(kept.trim().parse::<f64>().map_or(1, |n| n.clamp(1.0, f64::from(most)) as u32));
        let (key, to) = match f {
            Field::Id | Field::Skill => return,
            Field::Said(key, _, true) => (key, or_none(&kept)),
            Field::Said(key, _, false) => (key, Some(kept.into())),
            Field::Count(key, _, true) if kept.trim().is_empty() => (key, None),
            Field::Count(key, most, _) => (key, Some(count(most))),
            Field::Weight(i) => {
                let mut all = n.weights();
                if let Some(w) = all.get_mut(i) {
                    *w = kept.trim().parse::<f64>().ok().filter(|w| w.is_finite()).map_or(0.0, |w| w.clamp(0.0, MOST_WEIGHT));
                }
                ("weights", Some(all.into_iter().map(number).collect()))
            }
            Field::Between => ("separator", Some(kept.replace("\\n", "\n").into())),
        };
        let id = n.id.clone();
        self.change(|g| g.set(&id, key, to));
    }

    /// A field isn't written in any more: a number shows as it was taken.
    fn left(&mut self, f: Field) {
        match f {
            Field::Id | Field::Skill => self.finish(),
            Field::Count(..) | Field::Weight(_) => _ = self.texts.remove(&f),
            Field::Said(..) | Field::Between => {}
        }
    }

    fn is_changed(&self) -> bool {
        self.name.text != self.was.0 || self.on != self.was.1 || *self.graph != self.was.2
    }

    fn add(&mut self, new: &New) {
        if self.graph.nodes.len() >= MOST_NODES {
            return;
        }
        self.finish();
        let area = self.seen();
        let id = Rc::make_mut(&mut self.graph).add(new, area);
        self.mirror();
        self.pick(&id);
    }

    fn remove(&mut self, id: &str) {
        if self.graph.node(id).is_some_and(|n| self.graph.can_remove(n)) {
            self.change(|g| g.remove(id));
        }
        self.follow();
    }

    fn cut(&mut self, id: &str) {
        self.change(|g| g.edges.retain(|e| line_id(e) != id));
        self.follow();
    }

    /// Removes what is picked.
    fn remove_picked(&mut self) {
        let steps: Vec<String> = self.canvas.selected_nodes().iter().map(|n| n.as_str().to_owned()).collect();
        let lines: Vec<String> = self.canvas.selected_edges().iter().map(|e| e.as_str().to_owned()).collect();
        lines.iter().for_each(|id| self.cut(id));
        steps.iter().for_each(|id| self.remove(id));
    }
}

/// Writes over a field that may be typed in: another [`TextEdit`] in its place would take the keyboard from it.
fn write(edit: &mut TextEdit, said: &str) {
    edit.set_selection(0, edit.text.len());
    edit.insert(said);
}

/// Picks a step, for what is drawn without a person.
pub fn pick(s: &mut State, id: &str) {
    s.workflow.pick(id);
}

/// Has the canvas be of other steps.
pub fn put(s: &mut State, graph: Value) {
    let ed = &mut s.workflow;
    ed.graph = Rc::new(serde_json::from_value(graph).unwrap_or_default());
    ed.middle = canvas::middle(&ed.graph);
    ed.mirror();
}

/// Writes a text of the picked step, as whoever is at the keyboard would.
pub fn write_in(s: &mut State, key: &'static str, said: &str) {
    let f = Field::Said(key, LONG, false);
    if let Some(edit) = s.workflow.edit_of(f) {
        write(edit, said);
        s.workflow.completing.of = Some(f);
        s.workflow.written(f);
    }
}

/// Has all of a workflow be seen as it opens.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.workflow.fitted || !settings::is_open(s, &Dialog::Workflow) {
        return false;
    }
    s.workflow.fitted = s.workflow.fit(tx);
    s.workflow.fitted
}

pub fn open(s: &mut State, made: Editor) {
    s.workflow = made;
    s.settings.acts.remove(SAVE);
    settings::open(s, Dialog::Workflow);
}

/// Begins one from a preset.
pub fn begin(s: &mut State, host: &str, id: &str, preset: &Preset) {
    let Some(p) = s.project(host, id) else { return };
    let profile = s.board.profiles.iter().find(|x| x.host_id == p.host_id && x.id == p.profile_id);
    let own = |own: &[Reviewer], theirs: Option<&Vec<Reviewer>>| if own.is_empty() { theirs.cloned().unwrap_or_default() } else { own.to_vec() };
    let source = Source {
        reviewers: own(&p.reviewers, profile.map(|x| &x.reviewers)),
        summarizers: own(&p.summarizers, profile.map(|x| &x.summarizers)),
        auto_review: p.auto_review,
        auto_summary: p.auto_summary.unwrap_or_default(),
        review_rounds: p.review_rounds.unwrap_or_default(),
    };
    let made = Editor::new(p, None, preset.title, (preset.graph)(&source), preset.replaces_board);
    open(s, made);
}

fn change(s: &mut State, w: &Workflow, host: &str, id: &str) {
    let Some(p) = s.project(host, id) else { return };
    let made = Editor::new(p, Some(w), &w.name, w.graph.clone(), false);
    open(s, made);
}

fn shut(s: &mut State) {
    settings::shut(s, &Dialog::Workflow);
    s.workflow = Editor::default();
}

fn leave(s: &mut State, _: &mut Tx) {
    s.workflow.finish();
    if !s.workflow.is_changed() {
        return shut(s);
    }
    let asked = Confirm {
        title: "Discard changes".into(),
        body: "Close the workflow without saving your changes?".into(),
        does: "Discard",
        host: String::new(),
        method: "",
        payload: Value::Null,
        then: Box::new(|s, _| shut(s)),
    };
    confirm::ask(s, asked);
}

fn save(s: &mut State) {
    let ed = &mut s.workflow;
    ed.finish();
    ed.error = None;
    let name = ed.name.text.trim().to_owned();
    if name.is_empty() {
        ed.error = Some("Give it a name.".into());
        return;
    }
    let (on, graph, (host, project)) = (ed.on, json!(*ed.graph), ed.of.clone());
    let (method, payload) = match &ed.id {
        Some(id) => ("workflows.update", json!({ "id": id, "patch": { "name": name, "graph": graph, "enabled": on } })),
        None => ("workflows.create", json!({ "workflow": { "project_id": project, "name": name, "graph": graph, "enabled": on } })),
    };
    let takes_over = ed.replaces_board && ed.id.is_none() && on;
    let of = host.clone();
    let its = settings::opening(s, &Dialog::Workflow);
    settings::act(s, SAVE, &host, method, payload, move |s, answer, _| {
        s.reread(&[LIST]);
        if answer.is_none() {
            return;
        }
        // Another may be open by the time it answers.
        if settings::opening(s, &Dialog::Workflow) == its {
            shut(s);
        }
        if takes_over && s.project(&of, &project).is_some_and(|p| !p.use_workflows) {
            use_them(s, &of, &project, true);
        }
    });
}

/// Has the project's tasks go by its workflows, or by the board.
fn use_them(s: &mut State, host: &str, id: &str, on: bool) {
    settings::change(s, "workflows/use", host, "projects.update", json!({ "id": id, "patch": { "use_workflows": on } }), &[]);
}

const USES: &str = "Off: the board handles this project's tasks itself (the start and merge prompts, and the Review tab's reviews, fix rounds and summaries). Workflows only run when you run one from a task.\nOn: tasks entering a column start the workflows that are on, which take them across the board. Columns no workflow has a step for keep the board's handling, but the Review tab's reviews and summaries become a workflow (unless one that's on reviews in In review already).";

fn line(s: &State, p: &Project, w: &Workflow) -> El {
    let key = format!("workflows/{}", w.id);
    let (host, id, on) = (p.host_id.clone(), w.id.clone(), w.enabled);
    let act = key.clone();
    let switch = form::switch(format!("{key}/on"), &format!("Use {}", w.name), on, false).on_press(move |s: &mut State| {
        settings::change(s, act.clone(), &host, "workflows.update", json!({ "id": id, "patch": { "enabled": !on } }), &[LIST]);
    });
    let edits = |s: &mut State, of: &(String, String, Workflow)| change(s, &of.2, &of.0, &of.1);
    let of = (p.host_id.clone(), p.id.clone(), w.clone());
    let again = of.clone();
    let title = row()
        .items_center()
        .gap(6.0)
        .child(ui::icon(&icons::WORKFLOW, 13.0, theme::accent()))
        .child(text(w.name.clone()).font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }).truncate());
    let words = ui::tap(format!("{key}/name"), format!("Edit {}", w.name))
        .w(0.0)
        .grow(1.0)
        .child(col().w_full().gap(2.0).child(title).child(text(w.graph.about()).font(type_::SMALL).color(theme::faint()).w_full().truncate()))
        .on_press(move |s: &mut State| edits(s, &of));
    let edit = ui::button(format!("{key}/edit"), "Edit", Kind::Ghost, Look::default()).on_press(move |s: &mut State| edits(s, &again));
    let (host, id, name) = (p.host_id.clone(), w.id.clone(), w.name.clone());
    let gone = ui::icon_button(format!("{key}/delete"), &format!("Delete {}", w.name), &icons::TRASH_2, 28.0).on_press(move |s: &mut State| {
        let asked = Confirm {
            title: format!("Delete workflow {name}"),
            body: format!("Delete the workflow \"{name}\"? Its runs stop, and their output goes from the tasks' tabs."),
            does: "Delete workflow",
            host: host.clone(),
            method: "workflows.delete",
            payload: json!({ "id": id }),
            then: Box::new(|s, _| s.reread(&[LIST])),
        };
        confirm::ask(s, asked);
    });
    let both = col().w_full().gap(4.0).children(settings::refused(s, &key));
    let words = row().w_full().items_center().gap(12.0).child(switch).child(words);
    entry_line(format!("{key}/line"), words, None, vec![edit, gone]).children(settings::refused(s, &key).map(|_| both))
}

pub fn view(s: &State, p: &Project, _: Option<&Profile>) -> Vec<El> {
    let (host, id, on) = (p.host_id.clone(), p.id.clone(), p.use_workflows);
    let uses = settings::switched("workflows/use", "Use workflows instead of the board's default", on, USES, move |s| use_them(s, &host, &id, !on));
    let one = |(i, preset): (usize, &'static Preset)| {
        let (host, id) = (p.host_id.clone(), p.id.clone());
        let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
        let button = ui::button(format!("workflows/new/{i}"), preset.name, Kind::Secondary, look);
        let button = if preset.hint.is_empty() { button } else { button.help(preset.hint) };
        button.on_press(move |s: &mut State| begin(s, &host, &id, preset))
    };
    let new = row().key("make").w_full().flex_wrap().gap(8.0).children(PRESETS.iter().enumerate().map(one));
    let got: Got<Vec<Workflow>> = s.read_as(&p.host_id, LIST, json!({ "project_id": p.id }), None);
    let list = match &got {
        Got::Asking => ui::spinner(14.0, theme::faint()),
        Got::Refused(why) => ui::error_text(&format!("Couldn't read the workflows: {why}")),
        Got::Is(all) if all.is_empty() => faint("No workflows yet."),
        Got::Is(all) => boxed("workflows", all.iter().map(|w| line(s, p, w)).collect()),
    };
    std::iter::once(uses).chain(settings::refused(s, "workflows/use")).chain([new, col().key("list").w_full().child(list)]).collect()
}

/// The buttons that add one of `all`.
fn toolbar(ed: &Editor, label: &'static str, all: &'static [New], hint: &'static str) -> El {
    let full = ed.graph.nodes.len() >= MOST_NODES;
    let one = |new: &'static New| {
        let (glyph, ink) = canvas::mark(new.kind);
        let button = ui::tap(format!("workflow/add/{}", new.label), format!("Add {}", new.label))
            .h(26.0)
            .px(8.0)
            .gap(6.0)
            .radius(6.0)
            .hover(theme::hover())
            .child(ui::icon(glyph, 12.0, ink))
            .child(text(new.label).font(type_::SMALL).color(theme::muted()));
        if full { button.disabled(true).opacity(0.5) } else { button.on_press(move |s: &mut State| s.workflow.add(new)) }
    };
    row()
        .key(format!("toolbar/{label}"))
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(4.0)
        .child(text(label).font(type_::SMALL).color(theme::faint()))
        .children(all.iter().map(one))
        .child(help(label, hint))
}

const STEPS_HELP: &str = "Drag from a step's outcome to the dot at the left of another step to connect them. Delete or X removes what's selected.\nDrag the background to pan, scroll to zoom, and Shift+drag to pick several.";
const VALUES_HELP: &str = "Drag from a value (the diamond on the right) to an input (the diamond on the left) to build a prompt.";
const SIDE: f32 = 320.0;

pub fn editor(s: &State, width: f32, height: f32) -> El {
    let ed = &s.workflow;
    let wide = (width - 48.0).clamp(480.0, 1400.0);
    let tall = (height - 330.0).clamp(220.0, 640.0);
    let name = form::input("workflow/name", "Name", "Review and summarise", &ed.name).on_edit(|s: &mut State| &mut s.workflow.name);
    let name = if ed.id.is_none() { name.autofocus() } else { name };
    let on = form::switch("workflow/on", "On", ed.on, true).on_press(|s: &mut State| s.workflow.on = !s.workflow.on);
    let first = row().key("first").w_full().items_end().gap(16.0).child(col().w(0.0).grow(1.0).child(form::field("Name", None, name))).child(on.h(32.0));
    let side = ui::scroller("workflow/inspector").w(SIDE).h(tall).child(col().w(SIDE - 10.0).gap(12.0).children(inspector::view(s)));
    let both = row().key("both").w_full().items_start().gap(12.0).child(canvas::view(ed, [wide - 40.0 - 12.0 - SIDE, tall])).child(side);
    let submits = |el: El| {
        el.on_key_preview(|s: &mut State, k: &KeyEvent, _: &mut Tx| {
            let submits = k.key == Key::Enter && k.mods.cmd;
            if submits {
                save(s);
            }
            submits
        })
    };
    let body = col()
        .key("body")
        .w_full()
        .gap(10.0)
        .child(first)
        .child(col().key("toolbars").w_full().gap(2.0).child(toolbar(ed, "Add a step:", &STEPS, STEPS_HELP)).child(toolbar(
            ed,
            "Add a value:",
            &VALUES,
            VALUES_HELP,
        )))
        .child(both);
    let look = Look { busy: settings::busy(s, SAVE), ..Look::default() };
    let does = if ed.id.is_some() { "Save" } else { "Create workflow" };
    let buttons = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(spacer().key("space"))
        .child(ui::button("workflow/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(leave))
        .child(ui::button("workflow/go", does, Kind::Primary, look).help("Ctrl+Enter").on_press(save));
    let why = ed.error.as_deref().map(|why| ui::error_text(why).key("why"));
    let foot = col().w_full().gap(8.0).children(why).children(settings::refused(s, SAVE)).child(buttons);
    let title = if ed.id.is_some() { format!("Edit {}", ed.called) } else { "New workflow".to_owned() };
    ui::dialog("workflow", &title, wide, vec![submits(body)], submits(foot), leave)
}
