//! What the New task dialog makes of its description, where it was opened and what was picked before
//! (apps/web/src/components/layout/newTask/useNewTask.ts, harnesses.ts): where the task goes, what kind it is, which
//! agents run it, and the calls that make it.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::details::label_id;
use super::models::{self, AgentModel};
use super::query::{Kind as Label, documents_only, is_merged};
use super::sidebar::group_projects;
use super::tokens::{self, Prefix, Token, Typed, all_values, last_value, resolve};
use crate::api::Board;
use crate::model::{Config, ExternalLink, Project, Status, Task};

/// The most other projects that a set has.
pub const MOST_ALSO: usize = 7;
const GROUP: &str = "group";
const NONE: &str = "none";
const DEFAULT: &str = "default";
const SCRATCH: &str = "scratch";
const CODEX_ALIASES: [&str; 4] = ["sol", "astra", "terra", "luna"];
const STYLES: [(&str, &str); 5] = [
    ("default", "Claude Code's own: completes coding tasks efficiently"),
    ("Proactive", "Claude executes immediately, minimizes interruptions, and prefers action over planning"),
    ("Concise", "Claude responds tersely, leading with results and skipping preamble and narration"),
    ("Explanatory", "Claude explains its implementation choices and codebase patterns"),
    ("Learning", "Claude pauses and asks you to write small pieces of code for hands-on practice"),
];
const LABELS: [(Label, &str); 3] = [
    (Label::Plan, "Its agent writes a plan for you to agree on first"),
    (Label::Artifact, "Its agent publishes a page of its own"),
    (Label::Diagram, "Its agent publishes a diagram"),
];

/// By its host and id.
pub type Key = (String, String);

/// Where a task can go.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Project(Key),
    /// The group of projects that is offered: its task plans for them.
    Group,
    /// No project.
    #[default]
    Scratch,
}

/// What the dialog was opened with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub projects: Vec<Key>,
    pub group: Option<Key>,
    /// The profile whose board a task without a project goes on.
    pub scratch: Option<Key>,
}

impl Offer {
    /// What was picked last for a place, and what is written for it, is kept under.
    pub fn key(&self, place: &Place) -> String {
        let of = |what: &str, k: &Option<Key>| k.as_ref().map(|(host, id)| format!("{what}:{host}:{id}")).unwrap_or_default();
        match place {
            Place::Project((host, id)) => format!("{host}/{id}"),
            Place::Group => of("group", &self.group),
            Place::Scratch => of("scratch", &self.scratch),
        }
    }
}

/// The models that a login's agent says it has.
#[derive(Clone, Debug, PartialEq)]
pub enum Listed {
    /// Claude's aren't listed.
    Not,
    Asking,
    Refused(String),
    Is(Vec<AgentModel>),
}

impl Listed {
    fn all(&self) -> &[AgentModel] {
        if let Self::Is(all) = self { all } else { &[] }
    }
}

/// An agent to make a task for: a login and a model, empty for its default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Harness {
    pub config: String,
    pub model: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub word: String,
    pub harness: Harness,
    pub label: String,
    /// It was written in full rather than listed.
    own: bool,
}

/// The tasks that one prompt has made so far, while others are left.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Made {
    pub id: Option<String>,
    pub keys: Vec<String>,
    pub efforts: Vec<String>,
}

/// What is written and picked.
#[derive(Clone, Copy, Debug)]
pub struct Form<'a> {
    pub text: &'a str,
    /// The token at the caret, which may not be whole yet.
    pub typed: Option<&'a Typed>,
    /// What `in:` said before that was typed.
    pub settled: Option<&'a str>,
    pub base: &'a Place,
    pub model: &'a str,
    pub effort: &'a str,
    pub config: &'a str,
    pub worktree: Option<bool>,
    pub made: Option<&'a Made>,
}

/// A line of the list that completes a token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub value: String,
    pub label: String,
    pub hint: Option<String>,
}

fn suggestion(value: impl Into<String>, label: impl Into<String>, hint: Option<&str>) -> Suggestion {
    Suggestion { value: value.into(), label: label.into(), hint: hint.map(str::to_owned) }
}

struct Login<'a> {
    config: Option<&'a Config>,
    id: String,
    name: String,
    listed: Listed,
    models: Vec<(String, String)>,
}

impl Login<'_> {
    fn agent(&self) -> &str {
        self.config.map(|c| c.agent.as_str()).filter(|a| !a.is_empty()).unwrap_or("claude")
    }

    fn is_claude(&self) -> bool {
        self.agent() == "claude"
    }
}

/// The newest model of Codex's called `alias`.
fn newest<'a>(models: &'a [(String, String)], alias: &str) -> Option<&'a (String, String)> {
    let version = |id: &str| -> Option<Vec<u32>> {
        let id = id.to_lowercase();
        id.strip_prefix("gpt-")?.strip_suffix(alias)?.strip_suffix('-')?.split('.').map(|n| n.parse().ok()).collect()
    };
    models.iter().filter_map(|m| Some((version(&m.0)?, m))).max_by(|a, b| a.0.cmp(&b.0)).map(|(_, m)| m)
}

/// Each model as the word that names it, its id and what it is called.
fn model_words(l: &Login) -> Vec<(String, String, String)> {
    let mut out: Vec<_> = l.models.iter().map(|(id, label)| (id.clone(), id.clone(), label.clone())).collect();
    for alias in CODEX_ALIASES.iter().filter(|_| l.agent() == "codex") {
        if let Some((id, _)) = newest(&l.models, alias).filter(|_| !out.iter().any(|(word, ..)| word.eq_ignore_ascii_case(alias))) {
            out.push(((*alias).to_owned(), id.clone(), format!("{}{} (latest · {id})", alias[..1].to_uppercase(), &alias[1..])));
        }
    }
    out
}

/// What `!` can name: the models of every login, the picked one's first, and each login by its name.
fn words(logins: &[Login], picked: &str) -> Vec<Word> {
    let Some(first) = logins.iter().position(|l| l.id == picked).or(if logins.is_empty() { None } else { Some(0) }) else { return Vec::new() };
    let many = logins.len() > 1;
    let order: Vec<usize> = std::iter::once(first).chain((0..logins.len()).filter(|i| *i != first)).collect();
    let slugs: Vec<String> = logins.iter().map(|l| tokens::slug(&l.name, "config")).collect();
    let own = |i: usize| if slugs.iter().filter(|s| **s == slugs[i]).count() > 1 { format!("{}-{}", slugs[i], i + 1) } else { slugs[i].clone() };
    let named = |i: usize, what: &str| if many { format!("{what} · {}", logins[i].name) } else { what.to_owned() };
    let of = |i: usize, model: &str| Harness { config: logins[i].id.clone(), model: model.to_owned() };
    let mut out: Vec<Word> = Vec::new();
    let mut add = |word: String, harness: Harness, label: String| {
        if !out.iter().any(|w| w.word.eq_ignore_ascii_case(&word)) {
            out.push(Word { word, harness, label, own: false });
        }
    };
    add(DEFAULT.into(), of(first, ""), named(first, "Default model"));
    for i in &order {
        for (word, id, label) in model_words(&logins[*i]) {
            add(word, of(*i, &id), named(*i, &label));
        }
    }
    if many {
        for i in &order {
            for (word, id, label) in model_words(&logins[*i]) {
                let elsewhere =
                    |(j, o): (usize, &Login)| j != *i && (o.agent() == logins[*i].agent() || o.models.iter().any(|(other, _)| other.eq_ignore_ascii_case(&id)));
                if logins.iter().enumerate().any(elsewhere) {
                    add(format!("{word}.{}", own(*i)), of(*i, &id), named(*i, &label));
                }
            }
        }
        for i in &order {
            add(own(*i), of(*i, ""), named(*i, "Default model"));
        }
    }
    out
}

fn or_default(what: &str, of: Option<&str>) -> String {
    of.map_or_else(|| what.to_owned(), |of| format!("{what} ({of})"))
}

/// All there is to know of the task that would be made.
pub struct Plan<'a> {
    board: &'a Board,
    offer: &'a Offer,
    pub place: Place,
    /// The project it is in, or the one that a group's task was opened from.
    project: Option<&'a Project>,
    pub host: String,
    pub profile: String,
    /// What the last picks for this place are kept under.
    pub key: String,
    /// What `in:` says, and whether the word at the caret may become another.
    pub at: Option<String>,
    pub held: Option<Token>,
    /// It has a folder of its own and no worktree.
    pub scratch: bool,
    pub tokens: Vec<Token>,
    /// The description without what was read of it.
    pub text: String,
    pub labels: Vec<Label>,
    logins: Vec<Login<'a>>,
    /// The login that is picked.
    pub config: String,
    words: Vec<Word>,
    /// `!` said which.
    pub named: bool,
    pub runs: Vec<Harness>,
    made: Option<&'a Made>,
    pub effort: String,
    pub efforts: Vec<String>,
    pub style: Option<String>,
    /// The style it has when none is named, and whose that is.
    pub inherits_style: Option<(String, &'static str)>,
    takes_style: bool,
    /// The tasks of its project, the newest first.
    neighbours: Vec<&'a Arc<Task>>,
    pub start_from: Option<String>,
    pub worktree: bool,
    places: Vec<String>,
}

fn code_of(t: &Task) -> bool {
    (t.use_worktree || t.branch.is_some()) && t.task_type.as_deref() != Some(SCRATCH) && !documents_only(t)
}

fn find<'a>(board: &'a Board, (host, id): &Key) -> Option<&'a Project> {
    board.projects.iter().find(|p| p.host_id == *host && p.id == *id)
}

fn key_of(p: &Project) -> Key {
    (p.host_id.clone(), p.id.clone())
}

fn worktrees(p: &Project) -> bool {
    p.use_worktrees && p.is_git
}

impl<'a> Plan<'a> {
    /// `listed` says which models a login has. It is only asked of those that list them.
    pub fn new(board: &'a Board, offer: &'a Offer, form: &Form<'a>, listed: impl Fn(&Config) -> Listed) -> Self {
        let found = tokens::find_tokens(form.text);
        let projects: Vec<&Project> = offer.projects.iter().filter_map(|k| find(board, k)).collect();
        let base = match form.base {
            Place::Project(k) => find(board, k),
            _ => None,
        };
        let base = base.or_else(|| projects.first().copied());

        // Where it goes.
        let host_name = |id: &str| board.hosts.iter().find(|h| h.id == id).map_or_else(|| id.to_owned(), |h| h.name.clone());
        let profile_name = |p: &Project| super::sidebar::profile_of(board, &p.host_id, &p.profile_id).unwrap_or(&p.profile_id).to_owned();
        let place = |p: &&Project| tokens::Place { key: p.key.clone(), host: host_name(&p.host_id), profile: profile_name(p) };
        let places = tokens::place_words(&projects.iter().map(place).collect::<Vec<_>>(), &[GROUP, NONE]);
        let own = offer.group.iter().map(|_| GROUP).chain(offer.scratch.iter().map(|_| NONE)).map(str::to_owned);
        let ins = [(Prefix::In, places.iter().cloned().chain(own).collect::<Vec<_>>())];
        let longer = |word: &str| {
            let word = word.to_lowercase();
            ins[0].1.iter().any(|v| v.len() > word.len() && v.to_lowercase().starts_with(&word))
        };
        let held = form.typed.filter(|t| t.prefix == Prefix::In).and_then(|at| found.iter().find(|t| t.start == at.start)).filter(|t| longer(&t.word)).cloned();
        let at = if held.is_some() { form.settled.map(str::to_owned) } else { last_value(&resolve(&found, &ins), Prefix::In).map(str::to_owned) };
        let found: Vec<Token> = found.into_iter().filter(|t| Some(t) != held.as_ref()).collect();
        let named = at.as_ref().and_then(|at| places.iter().position(|p| p == at)).and_then(|i| projects.get(i).copied());
        let project = named.or(base);
        let scratch_asked = |vocab: &[&str]| {
            let vocab = [(Prefix::Slash, vocab.iter().map(|w| (*w).to_owned()).collect())];
            last_value(&resolve(&found, &vocab), Prefix::Slash).map(|w| w == SCRATCH)
        };
        let asked = scratch_asked(if project.is_some() { &["task", SCRATCH] } else { &[SCRATCH] });
        let (mut no_project, mut group) = match at.as_deref() {
            Some(at) => (at == NONE, at == GROUP),
            None => match (form.base, asked) {
                (Place::Scratch, Some(false)) if project.is_some() => (false, false),
                (Place::Scratch, _) => (true, false),
                (_, Some(true)) => (offer.scratch.is_some(), false),
                (base, _) => (false, *base == Place::Group),
            },
        };
        no_project = offer.scratch.is_some() && (no_project || project.is_none());
        group = group && !no_project && offer.group.is_some();
        let (host, profile) = match (&offer.scratch, project) {
            (Some(home), _) if no_project => home.clone(),
            (_, Some(p)) => (p.host_id.clone(), p.profile_id.clone()),
            _ => Key::default(),
        };
        let place = match project {
            _ if no_project => Place::Scratch,
            _ if group => Place::Group,
            Some(p) => Place::Project(key_of(p)),
            None => Place::Scratch,
        };
        let key = offer.key(&place);
        let inside = project.filter(|_| matches!(place, Place::Project(_)));
        let scratch = match &place {
            Place::Scratch => true,
            Place::Group => false,
            Place::Project(_) => scratch_asked(&["task", SCRATCH]) == Some(true),
        };
        let deps = inside.filter(|_| !scratch);

        // Its project's tasks, and where its branch comes from and goes.
        let is_neighbour = |t: &&Arc<Task>, p: &Project| {
            t.kind == "task"
                && t.parent_id.is_none()
                && t.host_id == p.host_id
                && t.project_id.as_ref() == Some(&p.id)
                && t.task_type.as_deref() != Some("learning")
        };
        let mut neighbours: Vec<&Arc<Task>> = deps.map(|p| board.tasks.values().filter(|t| is_neighbour(t, p) && !is_merged(t)).collect()).unwrap_or_default();
        neighbours.sort_by_key(|t| std::cmp::Reverse(t.number));
        let called = |t: &Task| format!("{}-{}", deps.map_or("", |p| &p.key), t.number);
        let afters: Vec<String> = neighbours.iter().map(|t| called(t)).collect();
        let key_like = |w: &str| {
            let number = deps.and_then(|p| w.get(..p.key.len()).filter(|k| k.eq_ignore_ascii_case(&p.key)).map(|k| &w[k.len()..]));
            number.and_then(|n| n.strip_prefix('-')).is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        };
        let others = found.iter().filter(|t| t.prefix == Prefix::From && !key_like(&t.word)).map(|t| t.word.clone());
        let froms: Vec<String> = neighbours.iter().filter(|t| code_of(t)).map(|t| called(t)).chain(others).collect();
        let intos: Vec<String> = neighbours.iter().filter(|t| code_of(t) && t.status != Status::Done).map(|t| called(t)).collect();

        // Who works on it.
        let configs = models::available(board, &host, &profile, inside);
        let mut logins: Vec<Login> = configs
            .iter()
            .map(|c| {
                let listed = if models::lists(Some(c)) { listed(c) } else { Listed::Not };
                Login { config: Some(c), id: c.id.clone(), name: c.name.clone(), models: models::options(Some(c), listed.all()), listed }
            })
            .collect();
        if logins.is_empty() {
            logins.push(Login { config: None, id: String::new(), name: String::new(), listed: Listed::Not, models: models::options(None, &[]) });
        }
        let config = logins.iter().find(|l| l.id == form.config).unwrap_or(&logins[0]).id.clone();
        let mut words = words(&logins, &config);
        if let Some(claude) = logins.iter().find(|l| l.id == config && l.is_claude()).or_else(|| logins.iter().find(|l| l.is_claude())) {
            for t in found.iter().filter(|t| t.prefix == Prefix::Model) {
                let word = t.word.to_lowercase();
                if word.strip_prefix("claude-").is_some_and(|rest| !rest.is_empty()) && !words.iter().any(|w| w.word.eq_ignore_ascii_case(&word)) {
                    words.push(Word { word: word.clone(), harness: Harness { config: claude.id.clone(), model: word.clone() }, label: word, own: true });
                }
            }
        }
        let vocab = [(Prefix::Model, words.iter().map(|w| w.word.clone()).collect::<Vec<_>>())];
        let mut runs: Vec<Harness> = Vec::new();
        for given in all_values(&resolve(&found, &vocab), Prefix::Model) {
            if let Some(w) = words.iter().find(|w| w.word == given).filter(|w| !runs.contains(&w.harness)) {
                runs.push(w.harness.clone());
            }
        }
        let named = !runs.is_empty();
        let picked = logins.iter().find(|l| l.id == config);
        if !named {
            // A Claude model that was picked before isn't one that another agent can run.
            let foreign = picked.is_some_and(|l| models::lists(l.config) && models::claudes(form.model) && !l.listed.all().iter().any(|m| m.id == form.model));
            runs.push(Harness { config: config.clone(), model: if foreign { String::new() } else { form.model.to_owned() } });
        }

        let mut plan = Self {
            board,
            offer,
            place,
            project,
            host,
            profile,
            key,
            at,
            held,
            scratch,
            tokens: Vec::new(),
            text: String::new(),
            labels: Vec::new(),
            logins,
            config,
            words,
            named,
            runs,
            made: form.made,
            effort: String::new(),
            efforts: Vec::new(),
            style: None,
            inherits_style: None,
            takes_style: false,
            neighbours,
            start_from: None,
            worktree: false,
            places,
        };
        for e in plan.runs.iter().flat_map(|h| plan.efforts_of(h)).chain(form.made.iter().flat_map(|m| m.efforts.clone())).collect::<Vec<_>>() {
            if !plan.efforts.contains(&e) {
                plan.efforts.push(e);
            }
        }
        plan.takes_style = plan.runs.iter().any(|h| plan.is_claude(h));
        let said = |style: Option<&String>, from| style.map(|s| s.trim()).filter(|s| !s.is_empty()).map(|s| (s.to_owned(), from));
        let owner = board.profiles.iter().find(|p| p.host_id == plan.host && p.id == plan.profile);
        plan.inherits_style =
            said(inside.and_then(|p| p.output_style.as_ref()), "project").or_else(|| said(owner.and_then(|p| p.default_output_style.as_ref()), "profile"));

        let types: &[&str] = match plan.place {
            Place::Scratch => &[SCRATCH],
            Place::Group => &["task"],
            Place::Project(_) => &["task", SCRATCH],
        };
        let slash = types.iter().copied().chain(LABELS.iter().map(|(l, _)| label_id(*l))).map(str::to_owned).collect();
        let efforts = std::iter::once(DEFAULT.to_owned()).chain(plan.efforts.iter().cloned()).collect();
        let [ins] = ins;
        let [models] = vocab;
        let mut vocab = vec![ins, models, (Prefix::Slash, slash), (Prefix::Effort, efforts)];
        if deps.is_some() {
            vocab.extend([(Prefix::After, afters), (Prefix::From, froms), (Prefix::Into, intos)]);
        }
        if plan.takes_style {
            let own = found.iter().filter(|t| t.prefix == Prefix::Style && (t.quoted || t.word.contains(':'))).map(|t| t.word.clone());
            let known = STYLES.iter().map(|(name, _)| (*name).to_owned()).chain(plan.inherits_style.iter().map(|(s, _)| s.clone()));
            vocab.push((Prefix::Style, known.chain(own).collect()));
        }
        plan.tokens = resolve(&found, &vocab);
        plan.text = tokens::strip(form.text, &plan.tokens);
        let slashes = all_values(&plan.tokens, Prefix::Slash);
        plan.labels = LABELS.iter().map(|(l, _)| *l).filter(|l| slashes.iter().any(|s| s == label_id(*l))).collect();
        plan.effort = match last_value(&plan.tokens, Prefix::Effort) {
            Some(DEFAULT) => String::new(),
            Some(e) => e.to_owned(),
            None => form.effort.to_owned(),
        };
        plan.style = last_value(&plan.tokens, Prefix::Style).map(str::to_owned);
        plan.start_from = last_value(&plan.tokens, Prefix::From).map(str::to_owned);
        plan.worktree = plan.inside().is_some_and(|p| {
            !scratch && (form.worktree.unwrap_or_else(|| worktrees(p)) || plan.fans_out() || plan.start_from.is_some() || plan.merges_into().is_some())
        });
        plan
    }

    /// The project it goes in.
    pub fn inside(&self) -> Option<&'a Project> {
        self.project.filter(|_| matches!(self.place, Place::Project(_)))
    }

    /// Its worktree, its branch and the tasks it waits for can be said.
    fn has_code(&self) -> bool {
        self.inside().is_some() && !self.scratch
    }

    fn login(&self, id: &str) -> Option<&Login<'a>> {
        self.logins.iter().find(|l| l.id == id)
    }

    fn is_claude(&self, h: &Harness) -> bool {
        self.login(&h.config).is_some_and(Login::is_claude)
    }

    /// The model a login runs with when none is picked.
    fn inherited(&self, login: &Login) -> Option<String> {
        let project = self.inside().and_then(|p| p.model.as_deref());
        let profile = self.board.profiles.iter().find(|p| p.host_id == self.host && p.id == self.profile).and_then(|p| p.default_model.as_deref());
        let host = self.board.hosts.iter().find(|h| h.id == self.host).and_then(|h| h.settings.default_model.as_deref());
        models::inherited(login.config, login.listed.all(), [project, profile, host]).map(str::to_owned)
    }

    fn efforts_of(&self, h: &Harness) -> Vec<String> {
        let Some(login) = self.login(&h.config) else { return Vec::new() };
        let model = if h.model.is_empty() { self.inherited(login).unwrap_or_default() } else { h.model.clone() };
        models::efforts(login.config, login.listed.all(), &model)
    }

    /// One of its agents writes in an output style.
    pub fn takes_style(&self) -> bool {
        self.takes_style
    }

    /// More than one task comes of it.
    pub fn many(&self) -> bool {
        self.runs.len() > 1
    }

    pub fn fans_out(&self) -> bool {
        self.many() || self.made.is_some()
    }

    fn picks_config(&self) -> bool {
        self.logins.len() > 1
    }

    pub fn default_model(&self) -> String {
        or_default("default model", self.login(&self.config).and_then(|l| self.inherited(l)).as_deref())
    }

    pub fn run_label(&self, h: &Harness) -> String {
        let Some(login) = self.login(&h.config) else { return h.model.clone() };
        let model = if h.model.is_empty() {
            or_default("default model", self.inherited(login).as_deref())
        } else {
            login.models.iter().find(|(id, _)| *id == h.model).map_or_else(|| h.model.clone(), |(_, label)| label.clone())
        };
        if self.picks_config() { format!("{model} · {}", login.name) } else { model }
    }

    /// The tokens that named `h`.
    pub fn names(&self, t: &Token, h: &Harness) -> bool {
        t.prefix == Prefix::Model && t.value.as_ref().is_some_and(|v| self.words.iter().any(|w| w.word == *v && w.harness == *h))
    }

    fn called(&self, t: &Task) -> String {
        format!("{}-{}", self.inside().map_or("", |p| &p.key), t.number)
    }

    fn neighbour(&self, key: &str) -> Option<&'a Arc<Task>> {
        self.neighbours.iter().find(|t| self.called(t) == key).copied()
    }

    /// The tasks it waits for, by their keys.
    pub fn depends_on(&self) -> Vec<(String, &'a Arc<Task>)> {
        all_values(&self.tokens, Prefix::After).into_iter().filter_map(|k| self.neighbour(&k).map(|t| (k, t))).collect()
    }

    pub fn from_task(&self) -> Option<&'a Arc<Task>> {
        self.start_from.as_ref().and_then(|k| self.neighbour(k))
    }

    pub fn merges_into(&self) -> Option<(String, &'a Arc<Task>)> {
        let key = last_value(&self.tokens, Prefix::Into).filter(|_| self.has_code())?;
        self.neighbour(key).map(|t| (key.to_owned(), t))
    }

    pub fn noun(&self) -> &'static str {
        match self.place {
            Place::Group => "group task",
            _ if self.scratch => "scratch task",
            _ => "task",
        }
    }

    fn scratch_name(&self) -> &str {
        self.offer.scratch.as_ref().and_then(|(host, id)| super::sidebar::profile_of(self.board, host, id)).unwrap_or_default()
    }

    fn group_name(&self) -> &str {
        self.offer.group.as_ref().map_or("", |(_, name)| name)
    }

    /// Where it goes, for the title.
    pub fn whereto(&self) -> String {
        match self.place {
            Place::Scratch => self.scratch_name().to_owned(),
            Place::Group => self.group_name().to_owned(),
            Place::Project(_) => {
                let Some(p) = self.project else { return String::new() };
                let elsewhere = self.offer.projects.iter().any(|(host, _)| *host != p.host_id);
                let host = self.board.hosts.iter().find(|h| h.id == p.host_id).filter(|_| elsewhere);
                host.map_or_else(|| p.name.clone(), |h| format!("{} ({})", p.name, h.name))
            }
        }
    }

    /// Every place there is, by what it is called and what is kept under it.
    pub fn choices(&self) -> Vec<(Place, String)> {
        let several = self.board.hosts.len() > 1;
        let project = |k: &Key| {
            let p = find(self.board, k)?;
            let host = self.board.hosts.iter().find(|h| h.id == p.host_id).filter(|_| several).map(|h| h.name.clone());
            let more: Vec<String> = p.group_name.clone().into_iter().chain(host).collect();
            let more = if more.is_empty() { String::new() } else { format!(" · {}", more.join(" · ")) };
            Some((Place::Project(k.clone()), format!("{} · {}{more}", p.key, p.name)))
        };
        let mut all: Vec<_> = self.offer.projects.iter().filter_map(project).collect();
        all.extend(self.offer.group.as_ref().map(|_| (Place::Group, format!("Group task ({}): plans across the group", self.group_name()))));
        all.extend(self.offer.scratch.as_ref().map(|_| (Place::Scratch, format!("No project ({}): a scratch task", self.scratch_name()))));
        all
    }

    /// The other projects that a set of tasks can have one in.
    pub fn others(&self) -> Vec<&'a Project> {
        let lone = self.worktree && !self.fans_out() && self.start_from.is_none() && self.merges_into().is_none();
        let Some(own) = self.inside().filter(|_| lone) else { return Vec::new() };
        let fits = |p: &&Project| p.host_id == own.host_id && p.profile_id == own.profile_id && p.id != own.id && worktrees(p);
        self.board.projects.iter().filter(fits).collect()
    }

    pub fn placeholder(&self) -> &'static str {
        match self.place {
            Place::Scratch => {
                "Ask anything, or describe what to try out or look into (markdown). Its agent works in its own folder, with no repository, and can use the board."
            }
            _ if self.scratch => {
                "Ask anything about the project, or describe what to look into or try out (markdown). Its agent works in its own folder, reads the repository and can use the board."
            }
            Place::Group => "Describe the work. Its agent plans it across the group's projects and creates their tasks (markdown).",
            Place::Project(_) => "Describe the task. This becomes the agent's instructions (markdown), and a title is written from it.",
        }
    }

    /// What there is to know of where it goes and what comes of it.
    pub fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        match self.place {
            Place::Group => {
                let of = self.offer.group.as_ref().map(|(host, name)| group_projects(self.board, host, name)).unwrap_or_default();
                let names: Vec<&str> = of.iter().map(|p| p.name.as_str()).collect();
                out.push(format!(
                    "In no project: it shows on this group's board, and its agent breaks the work into tasks in {} and follows them. It doesn't change the repositories itself.",
                    names.join(", ")
                ));
            }
            Place::Scratch => {
                let host = self.board.hosts.iter().find(|h| h.id == self.host).filter(|_| self.board.hosts.len() > 1);
                let runs = host.map(|h| format!(" and runs on {}", h.name)).unwrap_or_default();
                out.push(format!(
                    "In no project: it shows on the {} board{runs}. Its agent works in the task's own folder, with no repository, and can look across the board and create and start tasks.",
                    self.scratch_name()
                ));
            }
            Place::Project(_) if self.scratch => out.push(
                "Its agent works in the task's own folder and reads the repository without changing it, and can look across the board and create and start tasks. There's no worktree, review or merge.".into(),
            ),
            Place::Project(_) => {}
        }
        if !self.labels.is_empty() {
            let a = |l: &Label| match l {
                Label::Plan => "a plan",
                Label::Artifact => "an artifact",
                _ => "a diagram",
            };
            let all: Vec<&str> = self.labels.iter().map(a).collect();
            let list = match all.split_last() {
                Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
                _ => all.join(""),
            };
            let it = if all.len() == 1 { "it" } else { "each" };
            let first = if self.labels.contains(&Label::Plan) { " It publishes the plan first, for you to agree on before it starts the work." } else { "" };
            out.push(format!("Besides its other work, its agent makes {list}, publishes {it} with docs and links it in the thread.{first}"));
        }
        if let Some((key, _)) = self.merges_into() {
            out.push(format!(
                "Merges into {key}: its worktree starts from {key}'s branch unless from: says otherwise, its pull request targets it, and Ready for merge merges it there."
            ));
        }
        out.extend(self.start_note());
        if self.fans_out() && self.blocked_fanout().is_none() {
            let made = self.made.map(|m| m.keys.join(", "));
            let (noun, tree) = (self.noun(), if self.worktree { ", each in its own worktree" } else { "" });
            out.push(match (self.many(), made) {
                (true, made) => format!(
                    "Makes {} {noun}s from this prompt, one with each model{tree}{}. Their cards say which is which.",
                    self.runs.len(),
                    made.map_or_else(|| ", so you can compare what they do".into(), |made| format!(", with {made}"))
                ),
                (false, made) => format!(
                    "Makes the {noun} left from this prompt, with {}{}. Their cards say which is which.",
                    made.unwrap_or_default(),
                    if self.worktree { ", in its own worktree" } else { "" }
                ),
            });
        }
        out
    }

    fn start_note(&self) -> Option<String> {
        let from = self.start_from.as_ref().filter(|_| self.has_code())?;
        if let Some(t) = self.from_task() {
            let branch = t.branch.as_ref().map_or_else(|| " (set up first if it has none yet)".to_owned(), |b| format!(" {b}"));
            return Some(format!(
                "Lands after {from}: its worktree starts from {from}'s branch{branch}, which its pull request targets and its changes are compared with. Once {from} is merged, it merges where that went. Once both have pull requests on GitHub, the board stacks this one on {from}'s there (GitHub's stacked pull requests) if it can."
            ));
        }
        let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let pull = from.strip_prefix('#').filter(|n| !n.is_empty() && digits(n) == n.len()).or_else(|| from.split_once("/pull/").map(|(_, n)| &n[..digits(n)]));
        if let Some(n) = pull.filter(|n| !n.is_empty()) {
            return Some(format!("Its worktree starts from pull request #{n}'s branch, which its pull request targets and its changes are compared with."));
        }
        let commit = from.strip_prefix("commit:").unwrap_or(from);
        if (7..=40).contains(&commit.len()) && commit.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Some(format!("Its worktree starts from commit {commit}, and it merges into the base branch."));
        }
        let branch = from.strip_prefix("branch:").unwrap_or(from);
        Some(format!("Its worktree starts from {branch}, which its pull request targets and its changes are compared with."))
    }

    fn blocked_fanout(&self) -> Option<String> {
        if !self.fans_out() {
            return None;
        }
        if self.place == Place::Group && self.labels.is_empty() {
            return Some("A group task has one agent, so it takes one model.".into());
        }
        let p = self.inside().filter(|p| self.worktree && !p.is_git)?;
        Some(format!("{} isn't a git repository, so its tasks can't each have their own worktree: pick one model, or make it a scratch task.", p.name))
    }

    /// Why it can't be made as it is.
    pub fn blocked(&self) -> Option<String> {
        self.blocked_fanout().or_else(|| self.models().and_then(|(waits, why)| (!waits).then_some(why)))
    }

    /// The models of a login are on their way, and what is written could be one of them.
    pub fn waits(&self) -> Option<String> {
        self.models().and_then(|(waits, why)| waits.then_some(why))
    }

    /// What isn't known while models aren't: whether that will pass, and what it is.
    fn models(&self) -> Option<(bool, String)> {
        let unknown: Vec<String> = self.tokens.iter().filter(|t| t.prefix == Prefix::Model && t.value.is_none()).map(|t| format!("!{}", t.word)).collect();
        let rank = |id: &str| if id == self.config { 0 } else { 1 + self.logins.iter().position(|l| l.id == id).unwrap_or(usize::MAX - 1) };
        // The words that `l` could have too, and would then take.
        let claims = |l: &Login| -> Vec<(String, Harness)> {
            let word = |t: &Token| {
                let w = self.words.iter().find(|w| t.prefix == Prefix::Model && Some(&w.word) == t.value.as_ref())?;
                let plain = w.word.eq_ignore_ascii_case(&w.harness.model) || CODEX_ALIASES.contains(&w.word.as_str());
                let same = self.login(&w.harness.config).is_some_and(|o| o.agent() == l.agent());
                let takes = !w.harness.model.is_empty() && plain && same && rank(&l.id) < rank(&w.harness.config);
                takes.then(|| (format!("!{}", t.word), w.harness.clone()))
            };
            self.tokens.iter().filter_map(word).collect()
        };
        let matters = |l: &&Login| !unknown.is_empty() || !claims(l).is_empty() || (!self.effort.is_empty() && self.runs.iter().any(|h| h.config == l.id));
        let loading: Vec<&Login> = self.logins.iter().filter(|l| l.listed == Listed::Asking).filter(matters).collect();
        let failed: Vec<&Login> = self.logins.iter().filter(|l| matches!(l.listed, Listed::Refused(_))).filter(matters).collect();
        let all = |of: &[&Login]| -> Vec<(String, Harness)> { of.iter().flat_map(|l| claims(l)).collect() };
        let distinct = |mut words: Vec<String>| {
            let mut seen = Vec::new();
            words.retain(|w| {
                !seen.contains(w) && {
                    seen.push(w.clone());
                    true
                }
            });
            words.join(", ")
        };
        let claimed = |of: &[&Login]| distinct(all(of).into_iter().map(|(w, _)| w).collect());
        let what = |of: &[&Login]| {
            let (they, claimed) = (of.len() > 1, claimed(of));
            match () {
                () if !unknown.is_empty() => format!("which {} is", unknown.join(", ")),
                () if !claimed.is_empty() => format!("whether {} {claimed} too", if they { "they have" } else { "it has" }),
                () => format!("whether {} {} effort", if they { "they take" } else { "it takes" }, self.effort),
            }
        };
        let names = |of: &[&Login]| of.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ");
        if !loading.is_empty() {
            return Some((true, format!("Loading {}'s models, to see {}…", names(&loading), what(&loading))));
        }
        let Listed::Refused(why) = &failed.first()?.listed else { return None };
        let claimed = claimed(&failed);
        let out = match () {
            () if !unknown.is_empty() => "it out".to_owned(),
            () if !claimed.is_empty() => {
                let long = |h: &Harness| self.words.iter().find(|w| w.harness == *h && !w.word.eq_ignore_ascii_case(&h.model)).map(|w| format!("!{}", w.word));
                format!("{claimed} out, or name its config ({})", distinct(all(&failed).iter().filter_map(|(_, h)| long(h)).collect()))
            }
            () => "the effort out".to_owned(),
        };
        Some((
            false,
            format!(
                "Couldn't load {}'s models ({why}), so there's no telling {}: take {out}, or open the dialog again to try again.",
                names(&failed),
                what(&failed)
            ),
        ))
    }

    /// What a word after `prefix` could be.
    pub fn suggestions(&self, prefix: Prefix, branches: &[(String, bool)]) -> Vec<Suggestion> {
        let titled = |t: &&Arc<Task>, hint: Option<&str>| suggestion(self.called(t), t.title.clone(), hint);
        match prefix {
            Prefix::Slash => {
                let task = self.project.map(|_| suggestion("task", "Task", Some("Its agent works on the code")));
                let scratch = suggestion(SCRATCH, "Scratch", Some("Its agent works in a folder of its own"));
                let labels = LABELS.iter().map(|(l, hint)| suggestion(label_id(*l), format!("{} label", l.label()), Some(hint)));
                let style = self.takes_style.then(|| suggestion(tokens::STYLE_WORD, "Output style", Some("How its Claude agent writes its replies")));
                task.into_iter().chain([scratch]).chain(labels).chain(style).collect()
            }
            Prefix::In => {
                let several = self.board.hosts.len() > 1;
                let one = |(k, word): (&Key, &String)| {
                    let p = find(self.board, k)?;
                    let host = self.board.hosts.iter().find(|h| h.id == p.host_id).filter(|_| several).map(|h| h.name.as_str());
                    Some(suggestion(word.clone(), p.name.clone(), host))
                };
                // A word for each project that is still there.
                let there = self.offer.projects.iter().filter(|k| find(self.board, k).is_some());
                let mut all: Vec<_> = there.zip(&self.places).filter_map(one).collect();
                all.extend(
                    self.offer
                        .group
                        .as_ref()
                        .map(|_| suggestion(GROUP, format!("Group task ({})", self.group_name()), Some("Plans the work across the group's projects"))),
                );
                all.extend(
                    self.offer
                        .scratch
                        .as_ref()
                        .map(|_| suggestion(NONE, format!("No project ({})", self.scratch_name()), Some("A scratch task, with no repository"))),
                );
                all
            }
            Prefix::Model => {
                let another = self.named.then_some("Another ! makes another task from this prompt, with that model");
                let said = |w: &Word| if w.word == DEFAULT && !self.picks_config() { capital(&self.default_model()) } else { w.label.clone() };
                self.words.iter().filter(|w| !w.own).map(|w| suggestion(w.word.clone(), said(w), another)).collect()
            }
            Prefix::Effort => {
                let first = suggestion(DEFAULT, capital(&self.default_effort()), None);
                std::iter::once(first).chain(self.efforts.iter().map(|e| suggestion(e.clone(), format!("{e} effort"), None))).collect()
            }
            Prefix::After => self.neighbours.iter().map(|t| titled(t, None)).collect(),
            Prefix::From if self.has_code() => {
                let tasks = self.neighbours.iter().filter(|t| code_of(t));
                let is_tasks = |b: &str| self.neighbours.iter().any(|t| code_of(t) && t.branch.as_deref() == Some(b));
                let branches = branches.iter().filter(|(b, _)| !is_tasks(b));
                let branches = branches.map(|(b, remote)| suggestion(b.clone(), if *remote { "remote branch" } else { "branch" }, None));
                tasks.map(|t| titled(t, Some("Stacks it on this task's branch, which its pull request targets"))).chain(branches).collect()
            }
            Prefix::Into => {
                let open = self.neighbours.iter().filter(|t| code_of(t) && t.status != Status::Done);
                open.map(|t| titled(t, Some("Its work merges into this task's branch, which its pull request targets"))).collect()
            }
            Prefix::Style if self.takes_style => {
                let own = self.inherits_style.as_ref();
                let extra = own.filter(|(name, _)| !STYLES.iter().any(|(s, _)| s == name)).map(|(name, _)| (name.as_str(), ""));
                let all = extra.into_iter().chain(STYLES).filter(|(name, _)| tokens::holds_style(name));
                all.map(|(name, about)| {
                    let whose = own.filter(|(own, _)| own == name).map(|(_, from)| format!("The {from}'s"));
                    let label: Vec<&str> = whose.as_deref().into_iter().chain((!about.is_empty()).then_some(about)).collect();
                    suggestion(name, label.join(" · "), (!about.is_empty()).then_some(about))
                })
                .collect()
            }
            Prefix::From | Prefix::Style => Vec::new(),
        }
    }

    /// The lines that complete `at`: the word itself, then what starts with it, then what is called something with it.
    pub fn completes(&self, at: &Typed, branches: &[(String, bool)]) -> Vec<Suggestion> {
        const MOST: usize = 8;
        let query = at.query.to_lowercase();
        let rank = |s: &Suggestion| {
            let value = s.value.to_lowercase();
            match () {
                () if value == query => Some(0),
                () if value.starts_with(&query) => Some(1),
                () if !query.is_empty() && at.prefix != Prefix::Style && s.label.to_lowercase().contains(&query) => Some(2),
                () => None,
            }
        };
        let mut all: Vec<_> = self.suggestions(at.prefix, branches).into_iter().filter_map(|s| Some((rank(&s)?, s))).collect();
        all.sort_by_key(|(rank, _)| *rank);
        all.into_iter().take(MOST).map(|(_, s)| s).collect()
    }

    pub fn default_effort(&self) -> String {
        let host = self.board.hosts.iter().find(|h| h.id == self.host).and_then(|h| h.settings.default_effort.as_deref());
        or_default("default effort", host)
    }

    /// What can be said of it, with an example of each.
    pub fn legend(&self) -> Vec<(Prefix, String, &'static str)> {
        let all = Prefix::ALL.into_iter().filter_map(|prefix| {
            let (example, what) = match prefix {
                Prefix::Slash => ("plan".to_owned(), "type or label"),
                Prefix::In => {
                    let words = self.suggestions(Prefix::In, &[]);
                    let own = self.offer.projects.iter().position(|k| self.project.is_some_and(|p| key_of(p) == *k));
                    let other = self.places.iter().enumerate().find(|(i, _)| Some(*i) != own).map(|(_, w)| w.clone());
                    (other.or_else(|| words.first().map(|w| w.value.clone()))?, "where")
                }
                Prefix::Model => (self.login(&self.config).and_then(|l| l.models.first()).map_or_else(|| DEFAULT.to_owned(), |(id, _)| id.clone()), "model"),
                Prefix::Effort => {
                    let high = self.efforts.iter().find(|e| *e == "high").or_else(|| self.efforts.first());
                    (high.cloned().unwrap_or_else(|| DEFAULT.to_owned()), "effort")
                }
                Prefix::After => {
                    let p = self.inside().filter(|_| self.has_code())?;
                    (self.neighbours.first().map_or_else(|| format!("{}-1", p.key), |t| self.called(t)), "waits for")
                }
                Prefix::From if self.has_code() => {
                    (self.neighbours.iter().find(|t| code_of(t)).map_or_else(|| "feature-x".to_owned(), |t| self.called(t)), "starts from")
                }
                Prefix::Into => (self.suggestions(Prefix::Into, &[]).first()?.value.clone(), "merges into"),
                Prefix::Style if self.takes_style => ("Explanatory".to_owned(), "output style"),
                Prefix::From | Prefix::Style => return None,
            };
            Some((prefix, example, what))
        });
        all.collect()
    }

    /// The payload of `tasks.create` for `h`.
    pub fn payload(&self, h: &Harness, sends: &Sends) -> Value {
        let mut task = json!({ "description": sends.description, "status": sends.status, "start": sends.start });
        let mut put = |key: &str, value: Value| task[key] = value;
        if !self.labels.is_empty() {
            put("labels", self.labels.iter().map(|l| label_id(*l)).collect());
        }
        if !h.model.is_empty() {
            put("model", h.model.as_str().into());
        }
        if !self.effort.is_empty() && self.efforts_of(h).contains(&self.effort) {
            put("effort", self.effort.as_str().into());
        }
        if let Some(style) = self.style.as_ref().filter(|_| self.is_claude(h)) {
            put("output_style", style.as_str().into());
        }
        if self.picks_config() {
            put("claude_config_id", h.config.as_str().into());
        }
        if !sends.links.is_empty() {
            put("external_links", json!(sends.links));
        }
        if let Some(id) = &sends.fanout {
            put("fanout_id", id.as_str().into());
        }
        let Some(p) = self.inside() else {
            put("profile_id", self.profile.as_str().into());
            if self.place == Place::Group {
                put("group", self.group_name().into());
            }
            return json!({ "task": task });
        };
        put("project_id", p.id.as_str().into());
        put("use_worktree", self.worktree.into());
        if self.scratch {
            put("task_type", SCRATCH.into());
        }
        let after = self.depends_on();
        if !after.is_empty() {
            put("depends_on", after.iter().map(|(_, t)| t.id.as_str()).collect());
        }
        if let Some(from) = self.start_from.as_ref().filter(|_| self.has_code()) {
            put("start_from", self.from_task().map_or_else(|| from.clone(), |t| format!("task:{}", t.id)).into());
        }
        if let Some((_, t)) = self.merges_into() {
            put("merges_into", t.id.as_str().into());
        }
        if let Some((also, title)) = &sends.also {
            put("also_in", also.iter().map(String::as_str).collect());
            put("title", title.trim().into());
            if let Some(pen) = &sends.pen {
                put("pen", pen.as_str().into());
            }
        }
        json!({ "task": task })
    }
}

fn capital(said: &str) -> String {
    let mut chars = said.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// What goes with every task that a prompt makes.
#[derive(Clone, Debug, Default)]
pub struct Sends {
    /// With its files.
    pub description: String,
    pub status: Status,
    pub start: bool,
    pub links: Vec<ExternalLink>,
    pub fanout: Option<String>,
    /// The other projects of its set by id, and the set's title.
    pub also: Option<(Vec<String>, String)>,
    pub pen: Option<String>,
}

/// What was picked last for each place, for the next task there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Last {
    /// Where the last task went.
    pub place: Option<String>,
    pub another: bool,
    pub of: BTreeMap<String, Picked>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picked {
    pub model: String,
    pub effort: String,
    pub config: String,
    pub start: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        let tasks: Vec<Task> = serde_json::from_value(json!([
            { "host_id": "h", "id": "t1", "kind": "task", "project_id": "a", "number": 1, "title": "One", "use_worktree": true, "branch": "ia/1", "status": "in_progress" },
            { "host_id": "h", "id": "t2", "kind": "task", "project_id": "a", "number": 2, "title": "Two", "use_worktree": true, "status": "done" },
            { "host_id": "h", "id": "t3", "kind": "task", "project_id": "a", "number": 3, "title": "Three", "use_worktree": true, "status": "done", "resolution": "not_done" },
        ]))
        .unwrap();
        Board {
            hosts: serde_json::from_value(json!([{ "id": "h", "name": "Studio", "local": true }])).unwrap(),
            profiles: serde_json::from_value(json!([{ "host_id": "h", "id": "p", "name": "Work", "claude_config_ids": ["c", "x"], "default_model": "opus" }])).unwrap(),
            configs: serde_json::from_value(json!([
                { "host_id": "h", "id": "c", "name": "Main", "agent": "claude" }, { "host_id": "h", "id": "x", "name": "Codex", "agent": "codex" },
            ]))
            .unwrap(),
            projects: serde_json::from_value(json!([
                { "host_id": "h", "id": "a", "profile_id": "p", "key": "API", "name": "Api", "is_git": true, "has_commits": true, "use_worktrees": true, "group_name": "Services" },
                { "host_id": "h", "id": "b", "profile_id": "p", "key": "APIDOCS", "name": "Docs", "is_git": true, "has_commits": true, "use_worktrees": true, "group_name": "Services", "output_style": "Terse" },
            ]))
            .unwrap(),
            tasks: tasks.into_iter().map(|t| ((t.host_id.clone(), t.id.clone()), Arc::new(t))).collect(),
            ..Board::default()
        }
    }

    fn k(id: &str) -> Key {
        ("h".into(), id.into())
    }

    fn offer() -> Offer {
        Offer { projects: vec![k("a"), k("b")], group: Some(k("Services")), scratch: Some(k("p")) }
    }

    fn sol() -> Listed {
        let model = |id: &str| AgentModel { id: id.into(), name: String::new(), efforts: vec!["low".into(), "high".into()], ..AgentModel::default() };
        Listed::Is(vec![AgentModel { is_default: true, ..model("gpt-6.1-sol") }, model("gpt-6.10-sol"), model("gpt-6.2-sol")])
    }

    const BASE: fn() -> Place = || Place::Project(k("a"));

    struct With<'a> {
        board: &'a Board,
        offer: &'a Offer,
        base: &'a Place,
        listed: Listed,
    }

    impl<'a> With<'a> {
        fn form(&self, text: &'a str) -> Form<'a> {
            Form { text, typed: None, settled: None, base: self.base, model: "", effort: "", config: "", worktree: None, made: None }
        }

        fn plan(&self, text: &'a str) -> Plan<'a> {
            Plan::new(self.board, self.offer, &self.form(text), |_| self.listed.clone())
        }
    }

    fn sent(plan: &Plan, at: usize) -> Value {
        plan.payload(&plan.runs[at], &Sends { description: plan.text.clone(), ..Sends::default() })["task"].clone()
    }

    #[test]
    fn a_plain_description_is_a_task_of_the_project_it_was_opened_in() {
        let (board, offer, base) = (board(), offer(), BASE());
        let with = With { board: &board, offer: &offer, base: &base, listed: sol() };
        let plan = with.plan("Fix it");
        assert_eq!(
            sent(&plan, 0),
            json!({ "description": "Fix it", "status": "backlog", "start": false, "project_id": "a", "use_worktree": true, "claude_config_id": "c" })
        );
        assert_eq!((plan.whereto().as_str(), plan.noun(), plan.run_label(&plan.runs[0]).as_str()), ("Api", "task", "default model (opus) · Main"));
        assert_eq!(plan.others().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn in_says_where_and_waits_for_the_whole_word() {
        let (board, offer, base) = (board(), offer(), BASE());
        let with = With { board: &board, offer: &offer, base: &base, listed: sol() };
        assert_eq!(with.plan("x in:apidocs").place, Place::Project(k("b")));
        assert_eq!((with.plan("x in:group").place.clone(), with.plan("x in:none").place.clone()), (Place::Group, Place::Scratch));
        // `in:API` could become `in:APIDOCS`, so what was said before holds while it is typed.
        let text = "in:none in:API";
        let typed = tokens::typed(text, text.len());
        let form = Form { typed: typed.as_ref(), settled: Some("none"), ..with.form(text) };
        let plan = Plan::new(&board, &offer, &form, |_| sol());
        assert!(plan.held.is_some() && plan.place == Place::Scratch);
        let group = with.plan("Plan it in:group");
        assert_eq!(
            (sent(&group, 0)["group"].clone(), sent(&group, 0)["profile_id"].clone(), group.key.as_str()),
            (json!("Services"), json!("p"), "group:h:Services")
        );
    }

    #[test]
    fn a_scratch_task_is_in_no_project_unless_the_dialog_offers_only_those() {
        let (board, all, base) = (board(), offer(), BASE());
        let with = With { board: &board, offer: &all, base: &base, listed: sol() };
        assert_eq!(with.plan("/scratch look").place, Place::Scratch);
        assert!(with.plan("/scratch in:API look").scratch);
        let task = sent(&with.plan("/scratch in:API look"), 0);
        assert_eq!((task["task_type"].clone(), task["use_worktree"].clone()), (json!("scratch"), json!(false)));
        let base = Place::Scratch;
        let with = With { base: &base, ..with };
        assert_eq!(with.plan("/task do").place, Place::Project(k("a")), "a task needs a project");
        assert_eq!(with.plan("do").place, Place::Scratch);
    }

    #[test]
    fn tasks_are_waited_for_started_from_and_merged_into_by_key() {
        let (board, offer, base) = (board(), offer(), BASE());
        let with = With { board: &board, offer: &offer, base: &base, listed: sol() };
        let plan = with.plan("Go #API-3 #API-2 from:API-1 into:api-1 into:API-3");
        let task = sent(&plan, 0);
        assert_eq!((task["depends_on"].clone(), task["start_from"].clone(), task["merges_into"].clone()), (json!(["t3"]), json!("task:t1"), json!("t1")));
        assert_eq!(plan.text, "Go #API-2 into:API-3", "one is merged, and work doesn't go into a closed task");
        assert!(plan.others().is_empty(), "a set starts from the base branch");
        let note = |text: &'static str| with.plan(text).start_note().unwrap();
        assert!(note("from:API-1").starts_with("Lands after API-1: its worktree starts from API-1's branch ia/1,"));
        assert!(note("from:#12").contains("pull request #12's branch") && note("from:https://github.com/o/r/pull/7").contains("#7"));
        assert!(note("from:commit:abc1234").contains("commit abc1234,") && note("from:release/2").contains("from release/2,"));
        assert_eq!(with.plan("from:API-9").start_from, None, "a key of no task is no branch");
    }

    #[test]
    fn several_models_make_a_task_each() {
        let (board, offer, base) = (board(), offer(), BASE());
        let with = With { board: &board, offer: &offer, base: &base, listed: sol() };
        let plan = with.plan("Try !opus !sol !claude-opus-5 ^high");
        let models: Vec<Value> = (0..3).map(|i| sent(&plan, i)["model"].clone()).collect();
        assert_eq!(models, ["opus", "gpt-6.10-sol", "claude-opus-5"], "the alias is the newest of them");
        assert_eq!((sent(&plan, 1)["claude_config_id"].clone(), sent(&plan, 1)["effort"].clone()), (json!("x"), json!("high")));
        assert!(plan.notes()[0].starts_with("Makes 3 tasks from this prompt, one with each model, each in its own worktree"));
        assert_eq!(with.plan("!opus !sol in:group").blocked().as_deref(), Some("A group task has one agent, so it takes one model."));
        let max = with.plan("!opus !sol ^max");
        assert_eq!((sent(&max, 0)["effort"].clone(), sent(&max, 1).get("effort")), (json!("max"), None), "one that it can't take isn't asked for");
    }

    #[test]
    fn a_word_that_could_be_a_model_waits_for_the_list() {
        let (board, offer, base) = (board(), offer(), BASE());
        let mut with = With { board: &board, offer: &offer, base: &base, listed: Listed::Asking };
        assert_eq!(with.plan("!sol x").waits().as_deref(), Some("Loading Codex's models, to see which !sol is…"));
        assert_eq!((with.plan("!opus x").waits(), with.plan("!opus x").blocked()), (None, None));
        with.listed = Listed::Refused("it isn't signed in".into());
        assert_eq!(
            with.plan("!sol x").blocked().as_deref(),
            Some("Couldn't load Codex's models (it isn't signed in), so there's no telling which !sol is: take it out, or open the dialog again to try again.")
        );
    }

    #[test]
    fn styles_are_claudes() {
        let (board, offer, base) = (board(), offer(), BASE());
        let with = With { board: &board, offer: &offer, base: &base, listed: sol() };
        assert_eq!(sent(&with.plan("x /output-style concise"), 0)["output_style"], "Concise");
        assert_eq!(with.plan("x in:APIDOCS").inherits_style, Some(("Terse".into(), "project")));
        let codex = with.plan("x !sol /output-style concise");
        assert_eq!((codex.style.clone(), codex.text.as_str()), (None, "x /output-style concise"));
    }

    #[test]
    fn what_is_typed_is_offered_its_words() {
        let (board, offer, base) = (board(), offer(), BASE());
        let with = With { board: &board, offer: &offer, base: &base, listed: sol() };
        let offered = |text: &'static str| -> Vec<String> {
            let plan = with.plan(text);
            let at = tokens::typed(text, text.len()).unwrap();
            plan.completes(&at, &[("main".into(), false), ("ia/1".into(), false)]).into_iter().map(|s| s.value).collect()
        };
        assert_eq!(offered("in:"), ["API", "APIDOCS", "group", "none"]);
        assert_eq!(offered("in:doc"), ["APIDOCS"], "by its name");
        assert_eq!(offered("from:"), ["API-3", "API-1", "main"], "a task's branch is the task");
        assert_eq!(offered("into:"), ["API-1"]);
        assert_eq!(offered("/pl"), ["plan"]);
        assert_eq!(offered("^h"), ["high", "xhigh"]);
        assert_eq!(offered("!s"), ["sonnet", "sol", "opus", "gpt-6.1-sol", "gpt-6.10-sol", "gpt-6.2-sol"], "what starts so, then what has it");
        let legend: Vec<String> = with.plan("").legend().into_iter().map(|(p, example, _)| format!("{}{example}", p.written())).collect();
        assert_eq!(legend, ["/plan", "in:APIDOCS", "!fable", "^high", "#API-3", "from:API-3", "into:API-1", "/output-style Explanatory"]);
    }
}
