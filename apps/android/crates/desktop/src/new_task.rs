//! The New task dialog (apps/web/src/components/layout/NewTaskModal.tsx): what is written says all of the task, where it
//! goes and who works on it, and what is written for a place is kept until its task is made.

mod view;

use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::rc::Rc;

use huntaway_client::logic::board::projects_of;
use huntaway_client::logic::inbox::Only;
use huntaway_client::logic::kanban::{Scope, can_run_agents};
use huntaway_client::logic::message::{Attached, with_attachments};
use huntaway_client::logic::models::AgentModel;
use huntaway_client::logic::new_task::{Form, Harness, Key as Id, Listed, MOST_ALSO, Made, Offer, Picked, Place, Plan, Sends, Suggestion};
use huntaway_client::logic::sidebar::{group_projects, scratch_home};
use huntaway_client::logic::tokens::{self, Prefix, Token, Typed};
use huntaway_client::model::{Config, ExternalLink, Project, Status};
use rune::{Key, KeyEvent, TextEdit, Tx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::attach::{self, Files};
use crate::complete::{self, Picker, Step};
use crate::pick::{self, Choice, Pick};
use crate::reads::Got;
use crate::state::{Over, State, TaskRef};
use crate::{dictate, pens};

pub use view::view;

pub const DESCRIPTION: &str = "new/description";
const PLACE: &str = "new/place";

/// A new task that isn't made yet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    text: String,
    files: Vec<Attached>,
    links: Vec<ExternalLink>,
    /// The tasks that this prompt has made already.
    made: Option<Made>,
    /// Why its host didn't make it, when nobody saw that.
    refused: Option<String>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty() && self.links.is_empty() && self.made.is_none()
    }
}

/// What is written and picked for a new task.
#[derive(Default)]
pub struct Ui {
    offer: Offer,
    /// Where it goes unless it says otherwise.
    base: Place,
    /// What it is kept under, and what was kept there when it was opened.
    draft: String,
    had: Draft,
    pub description: TextEdit,
    refs: Picker,
    /// The description is typed in.
    typing: bool,
    /// Where the token is whose list was closed.
    closed: Option<usize>,
    /// The line of the list that Enter takes, and whether an arrow went there.
    at: usize,
    arrowed: bool,
    /// What `in:` said before the word that is typed now.
    settled: Option<String>,
    pub files: Files,
    links: Vec<ExternalLink>,
    made: Option<Made>,
    /// Where it goes by what is written now, and that place's host and profile.
    key: String,
    on: Id,
    picked: Picked,
    worktree: Option<bool>,
    /// The other projects of its set, by id.
    also: Vec<String>,
    sets: bool,
    title: TextEdit,
    status: Status,
    /// Its task is being made, by the call this stands for. What was sent isn't written on meanwhile.
    making: Option<Rc<()>>,
    /// It is made once the models that it may name are known.
    when_known: bool,
    error: Option<String>,
    /// What the dialog made last, while it is open for another.
    created: Option<String>,
    /// The description gets the keyboard once nothing is over it.
    refocus: bool,
    open: bool,
    /// A picture of its files is looked at.
    behind: bool,
    /// Those whose dialog was closed before their task was made.
    aside: Vec<Self>,
}

impl Ui {
    fn busy(&self) -> bool {
        self.making.is_some()
    }

    fn is_made_by(&self, call: &Rc<()>) -> bool {
        self.making.as_ref().is_some_and(|making| Rc::ptr_eq(making, call))
    }

    fn to_draft(&self) -> Draft {
        let (text, files, links) = (self.description.text.clone(), self.files.ready.clone(), self.links.clone());
        Draft { text, files, links, made: self.made.clone(), refused: None }
    }

    fn load(&mut self, had: Draft) {
        self.write(&had.text);
        self.files = self.files.next(had.files.clone());
        self.links.clone_from(&had.links);
        self.made.clone_from(&had.made);
        self.error.clone_from(&had.refused);
        self.had = had;
    }

    /// Has `text` as the description, which can be undone, with the caret at its end.
    fn write(&mut self, text: &str) {
        self.write_at(text, text.len());
    }

    fn write_at(&mut self, text: &str, caret: usize) {
        self.description.set_selection(0, self.description.text.len());
        self.description.insert(text);
        self.description.set_caret(caret);
        self.changed();
    }

    /// The description isn't what it was: a closed list may open again, and nothing waits to be made.
    fn changed(&mut self) {
        self.refs.reopen();
        (self.closed, self.at, self.arrowed, self.when_known) = (None, 0, false, false);
        if self.description.text.trim().is_empty() {
            self.made = None;
        }
    }

    /// The token at the caret.
    fn typed(&self) -> Option<Typed> {
        let edit = &self.description;
        let at = tokens::typed(&edit.text, edit.focus).filter(|_| self.typing && edit.focus == edit.anchor)?;
        (self.closed != Some(at.start)).then_some(at)
    }

    /// Takes `gone` out of the description.
    fn untoken(&mut self, gone: &[Token]) {
        let edit = &self.description;
        let before: usize = gone.iter().filter(|t| t.end <= edit.focus).map(|t| t.end - t.start).sum();
        let text = tokens::remove(&edit.text, &gone.iter().collect::<Vec<_>>());
        let caret = text.floor_char_boundary(edit.focus.saturating_sub(before));
        self.write_at(&text, caret);
    }
}

fn listed(s: &State, c: &Config) -> Listed {
    match s.read_as::<Vec<AgentModel>>(&c.host_id, "configs.models", json!({ "id": c.id }), None) {
        Got::Asking => Listed::Asking,
        Got::Refused(why) => Listed::Refused(why),
        Got::Is(all) => Listed::Is((*all).clone()),
    }
}

/// What the dialog makes of what is written now.
fn plan<R>(s: &State, then: impl FnOnce(&Plan) -> R) -> R {
    let n = &s.new_task;
    let typed = n.typed();
    let form = Form {
        text: &n.description.text,
        typed: typed.as_ref(),
        settled: n.settled.as_deref(),
        base: &n.base,
        model: &n.picked.model,
        effort: &n.picked.effort,
        config: &n.picked.config,
        worktree: n.worktree,
        made: n.made.as_ref(),
    };
    then(&Plan::new(&s.board, &n.offer, &form, |c| listed(s, c)))
}

/// The host and the profile of the task that is written.
pub fn owner(s: &State) -> (&String, &String) {
    (&s.new_task.on.0, &s.new_task.on.1)
}

pub fn links(s: &State) -> &[ExternalLink] {
    &s.new_task.links
}

/// Takes an Asana task for the one that is written, and what it is about when nothing is written yet.
pub fn linked(s: &mut State, link: ExternalLink, notes: &str) {
    let blank = plan(s, |p| p.text.trim().is_empty());
    let about: Vec<&str> = [link.title.trim(), notes.trim()].into_iter().filter(|a| !a.is_empty()).collect();
    let about = about.join("\n\n");
    let n = &mut s.new_task;
    if blank {
        let had = n.description.text.trim_end();
        let text = if had.is_empty() { about } else { format!("{had}\n\n{about}") };
        n.write(&text);
    }
    n.links.push(link);
    n.refocus = true;
}

fn key_of(p: &Project) -> Id {
    (p.host_id.clone(), p.id.clone())
}

/// Where a task can go from what is shown, and the place that was asked for by showing it.
fn offer(s: &State) -> (Offer, Option<Place>) {
    let connected = |p: &&Project| s.host(&p.host_id).is_some_and(|h| h.connected);
    if let Some(Scope::Group { host, name }) = s.scope().filter(|_| !s.prefs.threads) {
        let projects = group_projects(&s.board, &host, &name).into_iter().filter(connected).map(key_of).collect();
        return (Offer { projects, group: Some((host, name)), scratch: None }, None);
    }
    let Some(profile) = s.profile() else { return (Offer::default(), None) };
    let mut projects: Vec<Id> = projects_of(&s.board.profiles, &s.board.projects, Some(profile)).into_iter().filter(connected).map(key_of).collect();
    let asked = match (s.scope(), s.prefs.inbox_only.get(profile)) {
        (Some(Scope::Project { host, id }), _) => Some((host, id)),
        (_, Some(Only::Project(host, id))) if s.prefs.threads => Some((host.clone(), id.clone())).filter(|k| projects.contains(k)),
        _ => None,
    };
    let asked = asked.filter(|(host, id)| s.project(host, id).as_ref().is_some_and(connected));
    if let Some(own) = asked.as_ref().filter(|k| !projects.contains(k)) {
        projects.insert(0, own.clone());
    }
    let scratch = scratch_home(&s.board, profile).map(|p| (p.host_id.clone(), p.id.clone()));
    (Offer { projects, group: None, scratch }, asked.map(Place::Project))
}

pub fn open(s: &mut State, status: Status, tx: &mut Tx) {
    let asked = begin(s, status);
    let choices = plan(s, |p| p.choices());
    if asked || choices.len() < 2 || !s.new_task.description.text.is_empty() {
        return tx.focus_when_shown(DESCRIPTION, false);
    }
    s.new_task.refocus = true;
    pick::open_list(s, Pick::Of(places(s, &choices)), tx);
}

/// Opens the dialog on the place that is shown, else where the last task went, with what was written for it before. Says
/// whether that is the place that was asked for.
pub fn begin(s: &mut State, status: Status) -> bool {
    shelve(s);
    let (offer, asked) = offer(s);
    let last = s.prefs.new_task.place.as_deref();
    let mut all: Vec<Place> = offer.projects.iter().cloned().map(Place::Project).collect();
    all.extend(offer.group.as_ref().map(|_| Place::Group));
    all.extend(offer.scratch.as_ref().map(|_| Place::Scratch));
    let last = all.iter().find(|p| Some(offer.key(p).as_str()) == last);
    let base = asked.clone().or_else(|| last.cloned()).or_else(|| all.first().cloned()).unwrap_or_default();
    let draft = offer.key(&base);
    let had = take(&mut s.new_drafts, &draft);
    let n = &mut s.new_task;
    let (files, aside) = (n.files.next(Vec::new()), std::mem::take(&mut n.aside));
    *n = Ui { offer, base, draft, status, files, aside, open: true, ..Ui::default() };
    n.load(had);
    // Undoing doesn't empty what was opened with something in it.
    n.description = TextEdit::new(&n.description.text);
    s.over = Some(Over::NewTask);
    settle(s);
    asked.is_some()
}

/// The draft for a place, one that was refused before all.
fn take(drafts: &mut Vec<(String, Draft)>, key: &str) -> Draft {
    let refused = drafts.iter().position(|(k, d)| k == key && d.refused.is_some());
    refused.or_else(|| drafts.iter().position(|(k, _)| k == key)).map(|at| drafts.remove(at).1).unwrap_or_default()
}

/// Everything that is written and not made, to be kept.
pub fn drafts(s: &State) -> Vec<(String, Draft)> {
    let written = std::iter::once(&s.new_task).chain(&s.new_task.aside).map(|n| (n.draft.clone(), n.to_draft()));
    written.filter(|(_, d)| !d.is_empty()).chain(s.new_drafts.iter().cloned()).collect()
}

/// Puts what is written away: with the drafts, or with those that are being made.
fn shelve(s: &mut State) {
    if s.dictation.is_for(&attach::Place::NewTask) {
        dictate::cancel(s);
    }
    let n = &mut s.new_task;
    let mut last = Ui { files: n.files.next(Vec::new()), aside: std::mem::take(&mut n.aside), ..Ui::default() };
    std::mem::swap(n, &mut last);
    if last.busy() {
        n.aside.push(last);
    } else if !last.to_draft().is_empty() {
        s.new_drafts.insert(0, (last.draft.clone(), last.to_draft()));
    }
}

/// Follows what is written to where it goes: what was picked there before is picked, and what only fits the last place
/// is let go. True when something changed.
fn settle(s: &mut State) -> bool {
    let (key, on, at, held, others) = plan(s, |p| {
        (p.key.clone(), (p.host.clone(), p.profile.clone()), p.at.clone(), p.held.is_some(), p.others().iter().map(|p| p.id.clone()).collect::<Vec<_>>())
    });
    let n = &mut s.new_task;
    if !held {
        n.settled = at;
    }
    n.also.retain(|id| others.contains(id));
    if n.key == key && n.on == on {
        return false;
    }
    if !n.key.is_empty() {
        n.made = None;
        if n.on != on {
            n.links.clear();
        }
        if n.on.0 != on.0 {
            n.files = n.files.next(Vec::new());
        }
    }
    (n.worktree, n.created) = (None, None);
    n.also.clear();
    n.picked = s.prefs.new_task.of.get(&key).cloned().unwrap_or_default();
    (n.key, n.on) = (key, on);
    true
}

pub fn follow(s: &mut State, tx: &mut Tx) -> bool {
    if !s.new_task.open {
        return false;
    }
    match &s.over {
        Some(Over::NewTask) => {}
        Some(Over::Picture(..)) => {
            s.new_task.behind = true;
            return false;
        }
        None if std::mem::take(&mut s.new_task.behind) => s.over = Some(Over::NewTask),
        _ => {
            shelve(s);
            return true;
        }
    }
    let changed = settle(s);
    if s.new_task.refocus && s.top.is_empty() {
        s.new_task.refocus = false;
        tx.focus_when_shown(DESCRIPTION, false);
    }
    if s.new_task.when_known && plan(s, |p| p.waits()).is_none() {
        s.new_task.when_known = false;
        create(s, tx);
        return true;
    }
    changed
}

fn id_of(p: &Place) -> String {
    match p {
        Place::Project((host, id)) => format!("{host}/{id}"),
        Place::Group => "group".into(),
        Place::Scratch => "none".into(),
    }
}

/// The list of places that a task can go to.
fn places(s: &State, choices: &[(Place, String)]) -> Choice {
    let now = plan(s, |p| id_of(&p.place));
    let all: Vec<(String, Place)> = choices.iter().map(|(p, _)| (id_of(p), p.clone())).collect();
    let lines = choices.iter().map(|(p, label)| (id_of(p), label.clone())).collect();
    let then = move |s: &mut State, id: &str| {
        if let Some((_, place)) = all.iter().find(|(of, _)| of == id) {
            go_to(s, place.clone());
        }
    };
    Choice { key: PLACE.into(), lines: Rc::new(lines), now, then: Rc::new(then) }
}

/// Has the task go to `place`. What is written comes along, unless it is only what was kept for the last place.
fn go_to(s: &mut State, place: Place) {
    let ins = plan(s, |p| p.tokens.iter().filter(|t| t.prefix == Prefix::In && t.value.is_some()).cloned().collect::<Vec<_>>());
    let n = &mut s.new_task;
    n.refocus = true;
    if n.busy() {
        return;
    }
    let to = n.offer.key(&place);
    n.base = place;
    let is = Draft { refused: n.had.refused.clone(), ..n.to_draft() };
    if to != n.draft && ins.is_empty() && is == n.had {
        if !is.is_empty() {
            s.new_drafts.insert(0, (n.draft.clone(), is));
        }
        let theirs = take(&mut s.new_drafts, &to);
        n.draft = to;
        n.load(theirs);
        // What came with the last place goes before what is kept with this one is put there.
        (n.key, n.on) = Default::default();
    } else {
        if to != n.draft && !s.new_drafts.iter().any(|(k, _)| *k == to) {
            n.draft = to;
        }
        if !ins.is_empty() {
            n.untoken(&ins);
        }
    }
    settle(s);
}

fn pick_start(s: &mut State) {
    let on = !s.new_task.picked.start;
    s.new_task.picked.start = on;
    let key = s.new_task.key.clone();
    s.prefer(|p| p.new_task.of.entry(key).or_default().start = on);
}

/// The names of the branches there are, once a word asks for one.
fn branches(s: &State, plan: &Plan, typed: Option<&Typed>) -> Vec<(String, bool)> {
    let asked = typed.is_some_and(|t| t.prefix == Prefix::From);
    let Some(p) = plan.inside().filter(|_| asked) else { return Vec::new() };
    let answer = s.read(&p.host_id, "projects.branches", json!({ "id": p.id }), None);
    let all = answer.value().and_then(Value::as_array).into_iter().flatten();
    all.filter_map(|b| Some((b["name"].as_str()?.to_owned(), b["remote"] == true))).collect()
}

/// The token that is typed, with what could complete it.
fn offered(s: &State, plan: &Plan) -> Option<(Typed, Vec<Suggestion>)> {
    let typed = s.new_task.typed()?;
    let all = plan.completes(&typed, &branches(s, plan, Some(&typed)));
    (!all.is_empty()).then_some((typed, all))
}

fn complete_with(s: &mut State, typed: &Typed, value: &str) {
    let (text, caret) = tokens::insert(&s.new_task.description.text, typed, value);
    s.new_task.write_at(&text, caret);
}

/// Starts a word with `what` at the caret.
fn start_word(s: &mut State, what: &str, tx: &mut Tx) {
    let edit = &s.new_task.description;
    let (before, after) = edit.text.split_at(edit.focus);
    let space = if before.is_empty() || before.ends_with(char::is_whitespace) { "" } else { " " };
    let (text, caret) = (format!("{before}{space}{what}{after}"), edit.focus + space.len() + what.len());
    s.new_task.write_at(&text, caret);
    s.new_task.typing = true;
    tx.focus(DESCRIPTION, false);
}

/// A key while the description is typed in: true when it was for a list or to be spoken to.
fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    if dictate::on_key(s, &attach::Place::NewTask, k) {
        return true;
    }
    let (edit, mut picker) = (s.new_task.description.clone(), s.new_task.refs.clone());
    let mut next = edit;
    let own = s.new_task.on.clone();
    if complete::refs_key(s, &own, &mut next, &mut picker, k, tx) {
        (s.new_task.description, s.new_task.refs) = (next, picker);
        return true;
    }
    let Some((typed, all)) = plan(s, |p| offered(s, p)) else { return false };
    let n = &mut s.new_task;
    let at = n.at.min(all.len() - 1);
    // Enter after `in:` ends a line of prose until something was picked.
    if k.key == Key::Enter && typed.query.is_empty() && typed.prefix.written().ends_with(':') && !n.arrowed {
        return false;
    }
    match complete::step(k, at, all.len()) {
        None => return false,
        Some(Step::Close) => n.closed = Some(typed.start),
        Some(Step::To(to)) => {
            (n.at, n.arrowed) = (to, true);
            tx.scroll_into_view(format!("new/word/{}", all[to].value));
        }
        Some(Step::Take) => complete_with(s, &typed, &all[at].value),
    }
    true
}

/// One task that is to be made.
struct Run {
    payload: Value,
    label: String,
    /// The words that asked for it.
    tokens: Vec<Token>,
}

/// The tasks of one prompt, made one after another.
struct Job {
    call: Rc<()>,
    host: String,
    runs: VecDeque<Run>,
    /// The ids and keys of those that are made, and the words that asked for them.
    made: Vec<(String, String)>,
    done: Vec<Token>,
    /// What is on the keys of the tasks of this place, before their number.
    key: String,
    before: Made,
    /// What is kept as picked for the next one, and under what.
    of: String,
    picked: Picked,
    /// The pen that is shown, which they go in.
    pen: Option<String>,
    /// What the description starts with for another one.
    keeps: String,
}

/// Tells the tasks of one prompt from all others.
fn new_fanout() -> String {
    format!("{:x}-{:08x}", crate::now(), RandomState::new().build_hasher().finish() >> 32)
}

/// Why it can't be made as it is.
fn blocked(s: &State, p: &Plan) -> Option<String> {
    let untitled = !s.new_task.also.is_empty() && s.new_task.title.text.trim().is_empty();
    p.blocked().or_else(|| untitled.then(|| "A set needs a title.".to_owned()))
}

fn written(s: &State, p: &Plan) -> bool {
    !p.text.trim().is_empty() || !s.new_task.files.is_empty()
}

/// Whether its agent starts: a host that runs none would make the task and then refuse to start it.
fn starts(s: &State, p: &Plan) -> bool {
    s.new_task.picked.start && runs_agents(s, p)
}

fn runs_agents(s: &State, p: &Plan) -> bool {
    s.host(&p.host).is_some_and(can_run_agents)
}

fn job(s: &State, p: &Plan) -> Job {
    let n = &s.new_task;
    let linking = crate::links::uses_asana(s, &crate::links::Of::New);
    let fanout = if p.fans_out() { n.made.as_ref().map_or_else(|| Some(new_fanout()), |m| m.id.clone()) } else { None };
    let pen = pens::shown_name(s).filter(|_| !s.prefs.threads);
    let sends = Sends {
        description: with_attachments(&p.text, &n.files.paths()),
        status: n.status,
        start: starts(s, p),
        links: if linking { n.links.clone() } else { Vec::new() },
        fanout: fanout.clone(),
        also: (!n.also.is_empty()).then(|| (n.also.clone(), n.title.text.clone())),
        pen: pen.clone(),
    };
    let run = |h: &Harness| Run { payload: p.payload(h, &sends), label: p.run_label(h), tokens: p.tokens.iter().filter(|t| p.names(t, h)).cloned().collect() };
    let only = p.runs.first().filter(|_| !p.fans_out());
    let model = only.filter(|_| p.named).map_or_else(|| n.picked.model.clone(), |h| h.model.clone());
    let config = only.filter(|h| h.config != p.config || !n.picked.config.is_empty()).map_or_else(|| n.picked.config.clone(), |h| h.config.clone());
    let said = p.tokens.iter().filter(|t| t.value.is_some()).filter_map(|t| n.description.text.get(t.start..t.end));
    let keeps = said.map(|t| format!("{t} ")).collect();
    let before = Made { id: fanout, keys: n.made.as_ref().map(|m| m.keys.clone()).unwrap_or_default(), efforts: p.efforts.clone() };
    Job {
        call: Rc::new(()),
        host: p.host.clone(),
        runs: p.runs.iter().map(run).collect(),
        made: Vec::new(),
        done: Vec::new(),
        key: p.inside().map_or_else(|| if p.place == Place::Group { "G" } else { "S" }.to_owned(), |p| p.key.clone()),
        before,
        of: p.key.clone(),
        picked: Picked { model, config, effort: p.effort.clone(), start: n.picked.start },
        pen,
        keeps,
    }
}

fn create(s: &mut State, tx: &mut Tx) {
    if s.new_task.busy() || s.new_task.files.uploading() || s.client.is_none() {
        return;
    }
    // A word that could still become another is what it is now, and may take the task elsewhere.
    if let Some(held) = plan(s, |p| p.held.as_ref().map(|t| t.start)) {
        s.new_task.closed = Some(held);
        settle(s);
    }
    let (can, waits) = plan(s, |p| (written(s, p) && blocked(s, p).is_none(), p.waits().is_some()));
    if !can {
        return;
    }
    if waits {
        s.new_task.when_known = true;
        return;
    }
    let job = plan(s, |p| job(s, p));
    let n = &mut s.new_task;
    (n.making, n.error) = (Some(job.call.clone()), None);
    make(s, job, tx);
}

fn make(s: &mut State, mut job: Job, tx: &mut Tx) {
    let Some(run) = job.runs.pop_front() else { return made(s, &job, tx) };
    let Some(client) = &s.client else { return };
    let pending = client.call(&job.host, "tasks.create", run.payload);
    s.when(pending, move |s, answer, tx| match answer {
        Ok(it) => {
            job.made.push((it["id"].as_str().unwrap_or_default().to_owned(), format!("{}-{}", job.key, it["number"])));
            job.done.extend(run.tokens);
            make(s, job, tx);
        }
        Err(why) => failed(s, &job, &run.label, &why.text),
    });
}

/// The form of a call, wherever it is by now, and whether the person sees it.
fn form_of<'a>(s: &'a mut State, call: &Rc<()>) -> Option<(&'a mut Ui, bool)> {
    let shown = matches!(s.over, Some(Over::NewTask | Over::Picture(..)));
    if s.new_task.open && !shown {
        shelve(s);
    }
    let n = &mut s.new_task;
    if n.is_made_by(call) {
        return Some((n, shown));
    }
    n.aside.iter_mut().find(|n| n.is_made_by(call)).map(|n| (n, false))
}

fn failed(s: &mut State, job: &Job, label: &str, why: &str) {
    let Some((n, shown)) = form_of(s, &job.call) else { return };
    n.making = None;
    let mut said = why.to_owned();
    if !job.made.is_empty() {
        let keys: Vec<String> = job.made.iter().map(|(_, key)| key.clone()).collect();
        said = format!("Made {}, but not the one with {label}: {why}", keys.join(", "));
        n.untoken(&job.done);
        n.made = Some(Made { keys: [job.before.keys.clone(), keys].concat(), ..job.before.clone() });
    }
    n.error = Some(said.clone());
    if shown {
        return;
    }
    s.kanban.error = Some(if job.made.is_empty() { format!("The new task wasn't made: {why}") } else { said.clone() });
    // Closed since: it waits with the drafts, ahead of what was written there meanwhile.
    let n = &mut s.new_task;
    if let Some(at) = n.aside.iter().position(|n| n.making.is_none()) {
        let of = n.aside.remove(at);
        s.new_drafts.insert(0, (of.draft.clone(), Draft { refused: Some(said), ..of.to_draft() }));
    }
}

/// All of its tasks are made.
fn made(s: &mut State, job: &Job, tx: &mut Tx) {
    let shown = form_of(s, &job.call).is_some_and(|(_, shown)| shown);
    let (of, picked) = (job.of.clone(), job.picked.clone());
    s.prefer(|p| {
        p.new_task.place = Some(of.clone());
        p.new_task.of.insert(of, picked);
    });
    let all: Vec<TaskRef> = job.made.iter().map(|(id, _)| TaskRef { host: job.host.clone(), id: id.clone() }).collect();
    if let Some(pen) = &job.pen {
        for t in &all {
            s.update_task(t, json!({ "pen": pen }));
        }
    }
    s.new_task.aside.retain(|n| !n.is_made_by(&job.call));
    if s.new_task.is_made_by(&job.call) {
        if shown && s.prefs.new_task.another {
            another(s, job);
            tx.focus(DESCRIPTION, false);
            return;
        }
        let n = &mut s.new_task;
        *n = Ui { files: n.files.next(Vec::new()), aside: std::mem::take(&mut n.aside), ..Ui::default() };
        if shown {
            tx.blur();
            s.over = None;
        }
    }
    if let Some(first) = all.into_iter().next().filter(|_| shown && s.prefs.threads) {
        s.open_task(first);
    }
}

/// Goes on with the next task in the same place: what is kept for it, or the words that said where it goes and who
/// works on it.
fn another(s: &mut State, job: &Job) {
    let place = plan(s, |p| p.place.clone());
    let had = if job.of == s.new_task.draft { Draft::default() } else { take(&mut s.new_drafts, &job.of) };
    let n = &mut s.new_task;
    let had = if had.is_empty() { Draft { text: job.keeps.clone(), ..Draft::default() } } else { had };
    n.making = None;
    n.title = TextEdit::default();
    n.also.clear();
    n.sets = false;
    n.picked = job.picked.clone();
    (n.base, n.draft) = (place, job.of.clone());
    n.load(had);
    let keys: Vec<&str> = job.made.iter().map(|(_, key)| key.as_str()).collect();
    settle(s);
    s.new_task.created = Some(keys.join(", "));
}

/// Writes `text`, as if it were typed, for a scene, and picks another project and a title for a set.
pub fn fill(s: &mut State, text: &str, set: Option<(&str, &str)>) {
    s.new_task.write(text);
    s.new_task.typing = true;
    settle(s);
    if let Some((other, title)) = set {
        s.new_task.also.push(other.into());
        s.new_task.title = TextEdit::new(title);
    }
}
