//! The new task dialog (layout/NewTaskModal.tsx and newTask/): its description, whose tokens set its options
//! ([`crate::tokens`]: `/plan`, `in:IA`, `!opus`, `^high`, `#IA-2`, `from:`, `into:`, `/output-style`), with their
//! completion list and the `@` list of projects and tasks; the "Reads as" row of what it makes of them; the legend of
//! the prefixes; the toggles; the files attached (picked, pasted or dropped, uploaded to the host as they come); and
//! Create, which calls `tasks.create` as the React dialog does, a task for each model named.
//!
//! Not here yet (docs/plan/rust/04-milestones.md, G2.4): the Asana picker, dictation, a set across repositories
//! ("Also in other projects"), the group task, a Codex or ACP config's own models, and the options and drafts the
//! React dialog keeps in localStorage between dialogs.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, HighlightStyle, IntoElement, ParentElement,
    Render, SharedString, Styled, StyledText, WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::storage::Store;
use huntaway_editor::completion::{CompletionItem, Completions, ref_pick, ref_typed};
use huntaway_editor::{InputEvent, InputStyle, TextArea, TextInput};
use huntaway_protocol::domain::{Agent, Project, Status as WireStatus, Task, TaskKind, TaskType};
use huntaway_widgets::controls::{Button, Toggle, submit_keys};
use huntaway_widgets::modal::Modal;
use huntaway_widgets::status::icon_path;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, Status, icon};
use serde_json::{Map, Value, json};

use crate::extras::{Extras, task_projects};
use crate::stacks::{T, is_merged, status_of};
use crate::tokens::{
    self, STYLE_PREFIX, STYLE_WORD, Token, all_values, completion_at, find_tokens,
    insert_completion, last_value, resolve_tokens, strip_tokens, style_text,
};

/// Claude's model aliases (`MODEL_ALIASES`), offered by `!` for a Claude config.
const MODEL_ALIASES: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];
/// The board's efforts (`EFFORTS`).
/// The labels, which `/` names too.
const LABELS: [(&str, &str, Icon, &str); 3] = [
    (
        "plan",
        "Plan",
        Icon::ClipboardList,
        "A plan its agent publishes with docs, and you iterate on together",
    ),
    (
        "artifact",
        "Artifact",
        Icon::Sparkles,
        "A designed page published with docs: a document, explainer, dashboard or prototype",
    ),
    (
        "diagram",
        "Diagram",
        Icon::Workflow,
        "A diagram published with docs",
    ),
];
/// What the list of a prefix's tokens is named (Editor.tsx's listbox `aria-label`, TOKEN_HELP's `what`).
fn token_what(prefix: &str) -> &'static str {
    TOKEN_HELP
        .iter()
        .find(|(p, _, _)| *p == prefix)
        .map_or("", |(_, what, _)| what)
}

const DEFAULT_WORD: &str = "default";
const NONE_WORD: &str = "none";

/// The token prefixes, in the order the legend and the placeholder give them: `(prefix, what, asks)`.
const TOKEN_HELP: [(&str, &str, &str); 8] = [
    ("/", "type or label", "a type or label"),
    ("in:", "where", "where it goes"),
    ("!", "model", "a model (or several, for a task each)"),
    ("^", "effort", "effort"),
    ("#", "waits for", "a task to wait for"),
    ("from:", "starts from", "what its worktree starts from"),
    ("into:", "merges into", "a task it merges into"),
    (
        STYLE_PREFIX,
        "output style",
        "how its agent writes its replies",
    ),
];

/// A value offered for a token as it's typed.
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub value: String,
    pub label: String,
}

/// A file attached: uploaded to the host (`AttachmentRef`).
#[derive(Clone, Debug, PartialEq)]
pub struct Attached {
    pub id: String,
    pub name: String,
    pub path: String,
}

/// A file given to the dialog: picked, pasted or dropped.
#[derive(Clone, Debug)]
pub struct PickedFile {
    pub name: String,
    pub data: Vec<u8>,
}

/// What's called back with the files picked.
type Picked = Box<dyn FnOnce(Vec<PickedFile>)>;
/// The platform's picker: opens it, and calls back with what's picked.
type Picker = Rc<dyn Fn(Picked)>;

thread_local! {
    /// How the platform lets the user pick files (rust/web's hidden `<input type=file>`): it calls back with them.
    static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
}

/// Sets how files are picked: `pick` opens the platform's picker and calls back with what's picked.
pub fn set_file_picker(pick: impl Fn(Box<dyn FnOnce(Vec<PickedFile>)>) + 'static) {
    PICKER.with(|p| *p.borrow_mut() = Some(Rc::new(pick)));
}

/// Files pasted or dropped on the page (rust/web): attached to the new task dialog, if one is open.
pub fn attach_to_open(extras: &Entity<Extras>, files: Vec<PickedFile>, cx: &mut App) {
    if let Some(d) = extras.read(cx).new_task.clone() {
        d.update(cx, |d, cx| d.attach(files, cx));
    }
}

/// `text` with the attachments listed after it (`withAttachments`).
pub fn with_attachments(text: &str, files: &[Attached]) -> String {
    if files.is_empty() {
        return text.to_string();
    }
    let list = format!(
        "Attached files:\n{}",
        files
            .iter()
            .map(|f| format!("- {}", f.path))
            .collect::<Vec<_>>()
            .join("\n")
    );
    if text.trim().is_empty() {
        list
    } else {
        format!("{}\n\n{list}", text.trim_end())
    }
}

/// The models each of the configs offers (`ConfigsModels`): a Codex or ACP config's as its host lists them; those
/// still being listed (all of them, while any is: the client asks for them together) and those that couldn't be.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigModels {
    pub models: std::collections::HashMap<String, Vec<crate::harnesses::AgentModel>>,
    pub loading: Vec<String>,
    pub failed: Vec<(String, String)>,
}

/// What the dialog knows besides the board and the text: the configs' models as read, and what's left of a set.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub discovered: ConfigModels,
    pub pending: Option<Pending>,
}

/// A set of tasks from one prompt that only some of were made (`PendingFanout`): what the rest are made with.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pending {
    pub id: Option<String>,
    pub made: Vec<String>,
    pub efforts: Vec<String>,
}

/// Where the task goes without an `in:` is remembered here (`PROJECT_KEY`): a project's id, or `scratch:<host>:<profile>`.
const PROJECT_KEY: &str = "ia.newTask.project";
/// Add another, remembered between dialogs.
const ADD_ANOTHER_KEY: &str = "ia.newTask.addAnother";

/// The key a dialog starting at `pref` keeps its draft under (`draftKey`).
fn draft_key(pref: &str) -> String {
    format!("ia.newTask.draft.{pref}")
}

/// A kept draft (`loadDraft`): its text, its files, the Asana tasks it's for and what's left of a set.
struct Draft {
    text: String,
    files: Vec<Attached>,
    links: Vec<huntaway_protocol::contracts::ExternalLink>,
    pending: Option<Pending>,
}

fn load_draft(json: &str) -> Option<Draft> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = v["description"].as_str()?.to_string();
    let files = v["files"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    Some(Attached {
                        id: f["id"].as_str()?.into(),
                        name: f["name"].as_str()?.into(),
                        path: f["path"].as_str()?.into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Draft {
        text,
        files,
        links: serde_json::from_value(v["links"].clone()).unwrap_or_default(),
        pending: serde_json::from_value(v["fanout"].clone()).ok(),
    })
}

/// Where the dialog is opened from: a project's board (its project), else a profile's; and the page's storage.
#[derive(Clone, Default)]
pub struct Opened {
    pub project: Option<HostItem<Project>>,
    pub store: Option<Store>,
    /// A group's board (its host and name): it starts in the group's first project, and offers the group task.
    pub group: Option<(String, String)>,
}

/// What the description and where it goes make of the task (`useWhere`, `useAgentChoice`, `useTokens`).
pub struct Facts {
    /// The `in:` it goes by (what the text last settled on, while one is being typed).
    pub at: Option<String>,
    /// Where it goes, and the projects `in:` can name (with their words).
    pub project: Option<HostItem<Project>>,
    pub place_names: Vec<String>,
    pub projects: Vec<HostItem<Project>>,
    /// A scratch task in no project.
    pub no_project: bool,
    pub scratch_profile: Option<String>,
    pub at_vocab: Vec<String>,
    /// The types it can be: `None` code, `Some("scratch")`.
    pub type_tabs: Vec<Option<&'static str>>,
    pub task_type: Option<&'static str>,
    pub labels: Vec<String>,
    pub tokens: Vec<Token>,
    pub text: String,
    pub deps: bool,
    pub dep_tasks: Vec<T>,
    pub dep_key: String,
    pub depends_on: Vec<String>,
    pub from_tasks: Vec<T>,
    pub start_from: Option<String>,
    pub from_task: Option<T>,
    pub into_tasks: Vec<T>,
    pub into_key: Option<String>,
    pub merges_into: Option<T>,
    pub code_task: bool,
    pub noun: String,
    /// The config it runs with, and whether there are several to pick from.
    pub config_id: Option<String>,
    pub pick_config: bool,
    pub claude: bool,
    pub model_vocab: Vec<String>,
    pub named: Vec<String>,
    pub inherited: Option<String>,
    /// HE-141: the harnesses `!` names (layout/harnesses.ts), the configs' models as discovered, and those it makes a
    /// task with each of (`runs`); several, or what's left of a set (`pending`), make a fan-out.
    pub harness_configs: Vec<crate::harnesses::HarnessConfig>,
    pub vocab: Vec<crate::harnesses::HarnessWord>,
    pub runs: Vec<crate::harnesses::Harness>,
    pub many: bool,
    pub fanout: bool,
    pub pending: Option<Pending>,
    pub effort_list: Vec<String>,
    pub config_models: ConfigModels,
    pub configs_named: Vec<(String, String, Agent)>,
    pub inherits: Vec<Option<String>>,
    pub fanout_block: Option<String>,
    pub models_loading: bool,
    pub models_block: Option<String>,
    pub submit_block: Option<String>,
    /// The group task of the group the dialog's on (`in:group`).
    pub as_group: bool,
    pub group: Option<String>,
    pub effort: Option<String>,
    pub default_effort: Option<String>,
    pub style_ok: bool,
    pub output_style: Option<String>,
    pub host_agents: bool,
    pub linking: bool,
    pub host_id: String,
    pub profile_id: String,
}

fn str_of<S: serde::Serialize>(v: &S) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The profile a scratch task in no project goes to (`scratchHost`): on the board's own host if it runs agents,
/// else on the first connected host that does.
pub(crate) fn scratch_profile(board: &Board, profile: &str) -> Option<(String, String)> {
    let can = |h: &huntaway_protocol::host::Host| h.connected && h.agents != Some(false);
    let mut hosts: Vec<&str> = board
        .hosts
        .iter()
        .filter(|h| h.local && can(h))
        .map(|h| h.id.as_str())
        .collect();
    hosts.extend(board.hosts.iter().filter(|h| can(h)).map(|h| h.id.as_str()));
    hosts.iter().find_map(|h| {
        board
            .profiles
            .iter()
            .find(|p| &*p.host_id == *h && p.name == profile)
            .map(|p| (p.host_id.to_string(), p.id.clone()))
    })
}

/// Where the dialog was opened and where a task goes without an `in:` (`useOrigin`'s `base`): a project's board
/// offers that project alone; a profile's board its projects (`in:`) and a scratch task in no project.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    /// The project's board it was opened on, else a profile's.
    pub board_project: Option<HostItem<Project>>,
    /// Where it goes without an `in:`: a project (by id), or no project.
    pub base: Option<String>,
    pub no_project: bool,
    /// The group whose board it's opened on (`in:group`).
    pub group: Option<String>,
}

impl Facts {
    /// [`Facts::of`] on a profile's board, starting in `base`.
    pub fn new(
        board: &Board,
        profile: &str,
        base: Option<&HostItem<Project>>,
        text: &str,
    ) -> Facts {
        let origin = Origin {
            board_project: None,
            base: base.map(|p| p.id.clone()),
            no_project: false,
            group: None,
        };
        Facts::of(board, profile, &origin, text, None, None)
    }

    /// What the description makes of the task, opened at `origin`. `typing` is the start of the token the caret is
    /// in (`completing`): an `in:` there that could still become another waits (`heldBack`), the task staying where
    /// the text last settled (`settled`, the `at` of the facts before), so nothing moves on the way.
    pub fn of(
        board: &Board,
        profile: &str,
        origin: &Origin,
        text: &str,
        typing: Option<usize>,
        settled: Option<Option<String>>,
    ) -> Facts {
        Self::of_known(
            board,
            profile,
            origin,
            &Known::default(),
            text,
            typing,
            settled,
        )
    }

    /// As [`Facts::of`], with the configs' models as discovered and what's left of a set (`known`).
    pub fn of_known(
        board: &Board,
        profile: &str,
        origin: &Origin,
        known: &Known,
        text: &str,
        typing: Option<usize>,
        settled: Option<Option<String>>,
    ) -> Facts {
        let discovered = &known.discovered;
        let pending = known.pending.as_ref();
        let group = origin.group.as_deref();
        let on_project = origin.board_project.is_some();
        let all_projects = match &origin.board_project {
            Some(p) => vec![p.clone()],
            None => task_projects(board, profile),
        };
        let scratch = if on_project {
            None
        } else {
            scratch_profile(board, profile)
        };
        // `in:` names the profile's projects when there's a choice (TaskBoard's `projects`).
        let projects: Vec<HostItem<Project>> =
            if !on_project && (all_projects.len() > 1 || scratch.is_some()) {
                all_projects.clone()
            } else {
                vec![]
            };
        let host_name = |h: &str| {
            board
                .hosts
                .iter()
                .find(|x| x.id == h)
                .map_or(h.to_string(), |x| x.name.clone())
        };
        let place_names = tokens::place_words(
            &projects
                .iter()
                .map(|p| tokens::Place {
                    key: p.key.clone(),
                    host: host_name(&p.host_id),
                    profile: profile.to_string(),
                })
                .collect::<Vec<_>>(),
            &["group", NONE_WORD],
        );
        let mut at_vocab = place_names.clone();
        // The group task, on a group's board (`in:group`).
        if group.is_some() {
            at_vocab.push("group".into());
        }
        if scratch.is_some() {
            at_vocab.push(NONE_WORD.into());
        }
        let all_found = find_tokens(text);
        // An `in:` being typed that could still become another (`in:S` of `in:SD`) waits.
        let held = typing.and_then(|start| {
            all_found.iter().position(|t| {
                t.start == start
                    && t.prefix == "in:"
                    && at_vocab.iter().any(|v| {
                        v.len() > t.word.len()
                            && v.to_lowercase().starts_with(&t.word.to_lowercase())
                    })
            })
        });
        let found: Vec<Token> = all_found
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != held)
            .map(|(_, t)| t.clone())
            .collect();
        let resolve = |vocab: &dyn Fn(&str) -> Option<Vec<String>>| resolve_tokens(&found, vocab);
        let at_of = |tokens: &[Token]| {
            last_value(
                &resolve_tokens(tokens, &|p| (p == "in:").then(|| at_vocab.clone())),
                "in:",
            )
        };
        let at = match (held, settled) {
            (None, _) => at_of(&found),
            (Some(_), Some(at)) => at,
            (Some(_), None) => at_of(&all_found),
        };
        let at_project = at
            .as_ref()
            .and_then(|a| place_names.iter().position(|w| w == a))
            .map(|i| projects[i].clone());
        let base = origin
            .base
            .as_ref()
            .and_then(|id| all_projects.iter().find(|p| &p.id == id).cloned())
            .or_else(|| all_projects.first().cloned());
        let project = at_project.or(base);
        let type_tabs: Vec<Option<&'static str>> = project
            .iter()
            .map(|_| None)
            .chain((scratch.is_some() || project.is_some()).then_some(Some("scratch")))
            .collect();
        let type_words: Vec<String> = type_tabs
            .iter()
            .map(|t| t.unwrap_or("task").to_string())
            .collect();
        let type_asked = last_value(&resolve(&|p| (p == "/").then(|| type_words.clone())), "/");
        let mut no_project = at.as_deref() == Some(NONE_WORD);
        if at.is_none() {
            // Without an `in:`, where the dialog starts; a scratch task starts out in no project where that's
            // offered, and another type in no project goes in the project.
            no_project = origin.no_project;
            let asked = type_asked.as_deref();
            if asked == Some("scratch") && scratch.is_some() && !no_project {
                no_project = true;
            } else if asked.is_some() && asked != Some("scratch") && no_project && project.is_some()
            {
                no_project = false;
            }
        }
        let no_project = scratch.is_some() && (no_project || project.is_none());
        let as_group =
            group.is_some() && at.as_deref() == Some("group") && !no_project && project.is_some();
        let in_project = if no_project || as_group {
            None
        } else {
            project.clone()
        };
        let offered: Vec<Option<&'static str>> = if no_project {
            vec![Some("scratch")]
        } else if as_group {
            vec![None]
        } else {
            vec![None, Some("scratch")]
        };
        let offered_words: Vec<String> = offered
            .iter()
            .map(|t| t.unwrap_or("task").to_string())
            .collect();
        let pre = resolve(&|p| (p == "/").then(|| offered_words.clone()));
        let task_type = last_value(&pre, "/")
            .and_then(|w| offered.iter().find(|t| t.unwrap_or("task") == w).copied())
            .unwrap_or(offered[0]);
        let target_project = if as_group {
            project.as_ref()
        } else {
            in_project.as_ref()
        };
        let (host_id, profile_id) = match (target_project, &scratch) {
            (Some(p), _) => (p.host_id.to_string(), p.profile_id.clone()),
            (None, Some((h, p))) => (h.clone(), p.clone()),
            (None, None) => (String::new(), String::new()),
        };
        let deps = in_project.is_some() && task_type != Some("scratch");
        let dep_key = in_project.as_ref().map_or(String::new(), |p| p.key.clone());
        let key_of = |t: &T| format!("{dep_key}-{}", t.number);
        let mut dep_tasks: Vec<T> = match (&in_project, deps) {
            (Some(p), true) => board
                .tasks
                .values()
                .filter(|t| {
                    t.kind == TaskKind::Task
                        && t.parent_id.is_none()
                        && t.task_type != Some(TaskType::Learning)
                        && t.project_id.as_deref() == Some(p.id.as_str())
                        && *t.host_id == *p.host_id
                        && !is_merged(t)
                })
                .cloned()
                .collect(),
            _ => vec![],
        };
        dep_tasks.sort_by_key(|t| std::cmp::Reverse(t.number));
        let code_like = |t: &T| {
            (t.use_worktree || t.branch.is_some()) && t.task_type != Some(TaskType::Scratch)
        };
        let from_tasks: Vec<T> = dep_tasks.iter().filter(|t| code_like(t)).cloned().collect();
        let into_tasks: Vec<T> = from_tasks
            .iter()
            .filter(|t| t.status != WireStatus::Done)
            .cloned()
            .collect();
        let key_like = |w: &str| {
            w.to_lowercase()
                .starts_with(&format!("{}-", dep_key.to_lowercase()))
                && w[dep_key.len() + 1..].chars().all(|c| c.is_ascii_digit())
        };
        let from_words: Vec<String> = if deps {
            from_tasks
                .iter()
                .map(key_of)
                .chain(
                    found
                        .iter()
                        .filter(|t| t.prefix == "from:" && !key_like(&t.word))
                        .map(|t| t.word.clone()),
                )
                .collect()
        } else {
            vec![]
        };
        // The config: the project's own, else the profile's, the first unless there are several.
        let profile_obj = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *host_id && p.id == profile_id);
        let ids: Vec<String> = in_project
            .as_ref()
            .and_then(|p| p.claude_config_ids.clone().filter(|ids| !ids.is_empty()))
            .or_else(|| profile_obj.map(|p| p.claude_config_ids.clone()))
            .unwrap_or_default();
        let configs: Vec<_> = ids
            .iter()
            .filter_map(|id| {
                board
                    .claude_configs
                    .iter()
                    .find(|c| *c.host_id == *host_id && &c.id == id)
            })
            .collect();
        let config = configs.first();
        let config_id = config.map(|c| c.id.clone()).unwrap_or_default();
        let host = board.hosts.iter().find(|h| h.id == host_id);
        let settings = board.host_settings.get(&host_id);
        // HE-141: the harnesses (`useHarnesses`): every config's models, a listing one's as discovered.
        use crate::harnesses::{self as hn, Harness, HarnessConfig};
        let models_of = |id: &str| discovered.models.get(id).map(Vec::as_slice);
        let harness_configs: Vec<HarnessConfig> = if configs.is_empty() {
            vec![HarnessConfig {
                id: String::new(),
                name: String::new(),
                agent: Agent::Claude,
                models: hn::model_options(Agent::Claude, None),
            }]
        } else {
            configs
                .iter()
                .map(|c| HarnessConfig {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    agent: c.agent,
                    models: hn::model_options(c.agent, models_of(&c.id)),
                })
                .collect()
        };
        let configs_named: Vec<(String, String, Agent)> = configs
            .iter()
            .map(|c| (c.id.clone(), c.name.clone(), c.agent))
            .collect();
        let agent_of = |id: &str| {
            configs
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.agent)
                .or(if configs.is_empty() {
                    Some(Agent::Claude)
                } else {
                    None
                })
        };
        let claude_config = harness_configs
            .iter()
            .find(|c| c.id == config_id && c.agent == Agent::Claude)
            .or_else(|| harness_configs.iter().find(|c| c.agent == Agent::Claude))
            .map(|c| c.id.clone());
        let mut hvocab = hn::harness_words(&harness_configs, &config_id, DEFAULT_WORD);
        if let Some(cc) = &claude_config {
            for t in found.iter().filter(|t| t.prefix == "!") {
                let w = t.word.to_lowercase();
                let ok = w.starts_with("claude-")
                    && w.len() > 7
                    && w[7..]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
                if ok && !hvocab.iter().any(|x| x.word == w) {
                    hvocab.push(hn::HarnessWord {
                        word: w.clone(),
                        harness: Harness {
                            config: cc.clone(),
                            model: w.clone(),
                        },
                        label: w,
                    });
                }
            }
        }
        let model_vocab: Vec<String> = hvocab.iter().map(|w| w.word.clone()).collect();
        let named_runs = hn::harnesses_of(
            &hvocab,
            &all_values(&resolve(&|p| (p == "!").then(|| model_vocab.clone())), "!"),
        );
        let runs: Vec<Harness> = if named_runs.is_empty() {
            vec![Harness {
                config: config_id.clone(),
                model: String::new(),
            }]
        } else {
            named_runs.clone()
        };
        let many = runs.len() > 1;
        let pending = pending.cloned().filter(|_| !text.trim().is_empty());
        let fanout = many || pending.is_some();
        let project_model = in_project.as_ref().and_then(|p| p.model.clone());
        let profile_model = profile_obj.and_then(|p| p.default_model.clone());
        let host_model = settings.and_then(|s| s.default_model.clone());
        let run_inherits = |h: &Harness| {
            hn::inherited_model(
                agent_of(&h.config),
                models_of(&h.config),
                &[
                    project_model.clone(),
                    profile_model.clone(),
                    host_model.clone(),
                ],
            )
        };
        let run_efforts = |h: &Harness| {
            let m = if h.model.is_empty() {
                run_inherits(h).unwrap_or_default()
            } else {
                h.model.clone()
            };
            hn::effort_options(agent_of(&h.config), models_of(&h.config), &m)
        };
        let mut effort_list: Vec<String> = vec![];
        for e in runs
            .iter()
            .flat_map(run_efforts)
            .chain(pending.iter().flat_map(|p| p.efforts.clone()))
        {
            if !effort_list.contains(&e) {
                effort_list.push(e);
            }
        }
        let inherits: Vec<Option<String>> = runs.iter().map(run_inherits).collect();
        let claude = config.is_none_or(|c| c.agent == Agent::Claude);
        let inherited = run_inherits(&runs[0]).filter(|m| !m.trim().is_empty());
        let style_ok = claude;
        let mut style_words: Vec<String> = if style_ok {
            huntaway_shared::output_styles::BUILT_IN_OUTPUT_STYLES
                .iter()
                .map(|s| s.name.to_string())
                .collect()
        } else {
            vec![]
        };
        if style_ok {
            style_words = tokens::style_vocab(&found, &style_words);
        }
        let mut slash = offered_words.clone();
        slash.extend(LABELS.iter().map(|l| l.0.to_string()));
        let dep_keys: Vec<String> = dep_tasks.iter().map(key_of).collect();
        let into_keys: Vec<String> = into_tasks.iter().map(key_of).collect();
        let vocab = |p: &str| -> Option<Vec<String>> {
            match p {
                "in:" => Some(at_vocab.clone()),
                "/" => Some(slash.clone()),
                "!" => Some(model_vocab.clone()),
                "^" => Some(
                    std::iter::once(DEFAULT_WORD.to_string())
                        .chain(effort_list.iter().cloned())
                        .collect(),
                ),
                "#" if deps => Some(dep_keys.clone()),
                "from:" if deps => Some(from_words.clone()),
                "into:" if deps => Some(into_keys.clone()),
                STYLE_PREFIX if style_ok => Some(style_words.clone()),
                _ => None,
            }
        };
        let tokens = resolve(&vocab);
        let named: Vec<String> = all_values(&tokens, "!")
            .into_iter()
            .filter(|m| m != DEFAULT_WORD)
            .collect();
        let style_ok = runs
            .iter()
            .any(|h| agent_of(&h.config) == Some(Agent::Claude));
        let effort = last_value(&tokens, "^").filter(|e| e != DEFAULT_WORD);
        let mut depends_on: Vec<String> = Vec::new();
        for k in all_values(&tokens, "#") {
            depends_on.extend(
                dep_tasks
                    .iter()
                    .filter(|t| key_of(t) == k)
                    .map(|t| t.id.clone()),
            );
        }
        let start_from = last_value(&tokens, "from:");
        let from_task = start_from
            .as_ref()
            .and_then(|s| from_tasks.iter().find(|t| &key_of(t) == s).cloned());
        let into_key = last_value(&tokens, "into:");
        let into_task = into_key
            .as_ref()
            .and_then(|k| into_tasks.iter().find(|t| &key_of(t) == k).cloned());
        let labels: Vec<String> = LABELS
            .iter()
            .map(|l| l.0.to_string())
            .filter(|l| all_values(&tokens, "/").contains(l))
            .collect();
        let code_task = task_type.is_none();
        let noun = if task_type == Some("scratch") {
            "scratch task"
        } else if as_group {
            "group task"
        } else {
            "task"
        }
        .to_string();
        let text = strip_tokens(text, &tokens);
        let output_style = last_value(&tokens, STYLE_PREFIX);

        // What stops it being made as the text has it, and the models it waits for (`submitBlocks`).
        let worktree_wanted = in_project.as_ref().is_some_and(|_| code_task);
        let fanout_block = if fanout && as_group && labels.is_empty() {
            Some("A group task has one agent, so it takes one model.".to_string())
        } else {
            (fanout && worktree_wanted)
                .then(|| in_project.as_ref().filter(|p| !p.is_git))
                .flatten()
                .map(|p| format!("{} isn't a git repository, so its tasks can't each have their own worktree: pick one model, or make it a scratch task.", p.name))
        };
        let unknown: Vec<&Token> = tokens
            .iter()
            .filter(|t| t.prefix == "!" && t.value.is_none())
            .collect();
        let as_text = unknown
            .iter()
            .map(|t| format!("!{}", t.word))
            .collect::<Vec<_>>()
            .join(", ");
        let rank = |id: &str| {
            if id == config_id {
                -1
            } else {
                configs_named
                    .iter()
                    .position(|c| c.0 == id)
                    .map_or(-1, |i| i as i64)
            }
        };
        let harness_of = |v: &Option<String>| {
            v.as_ref()
                .and_then(|v| hvocab.iter().find(|w| &w.word == v))
        };
        let claimable = |c: &(String, String, Agent)| -> Vec<&Token> {
            tokens
                .iter()
                .filter(|t| {
                    let Some(w) = (t.prefix == "!").then(|| harness_of(&t.value)).flatten() else {
                        return false;
                    };
                    let agent = configs_named
                        .iter()
                        .find(|x| x.0 == w.harness.config)
                        .map(|x| x.2);
                    let plain = w.word.eq_ignore_ascii_case(&w.harness.model)
                        || hn::CODEX_MODEL_ALIASES.contains(&w.word.as_str());
                    !w.harness.model.is_empty()
                        && plain
                        && agent == Some(c.2)
                        && rank(&c.0) < rank(&w.harness.config)
                })
                .collect()
        };
        let effort_waits =
            |c: &(String, String, Agent)| effort.is_some() && runs.iter().any(|h| h.config == c.0);
        let waits_for = |c: &(String, String, Agent)| {
            !unknown.is_empty() || !claimable(c).is_empty() || effort_waits(c)
        };
        let loading_for: Vec<&(String, String, Agent)> = configs_named
            .iter()
            .filter(|c| discovered.loading.contains(&c.0) && waits_for(c))
            .collect();
        let failed_for: Vec<(&(String, String, Agent), String)> = discovered
            .failed
            .iter()
            .filter_map(|(id, e)| {
                configs_named
                    .iter()
                    .find(|c| &c.0 == id)
                    .filter(|c| waits_for(c))
                    .map(|c| (c, e.clone()))
            })
            .collect();
        let names = |cs: &[&(String, String, Agent)]| {
            cs.iter()
                .map(|c| c.1.clone())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let claimed = |cs: &[&(String, String, Agent)]| {
            let mut out: Vec<String> = vec![];
            for c in cs {
                for t in claimable(c) {
                    let w = format!("!{}", t.word);
                    if !out.contains(&w) {
                        out.push(w);
                    }
                }
            }
            out.join(", ")
        };
        let qualified = |cs: &[&(String, String, Agent)]| {
            let mut out: Vec<String> = vec![];
            for c in cs {
                for t in claimable(c) {
                    if let Some(h) = harness_of(&t.value)
                        && let Some(w) = hvocab.iter().find(|x| {
                            x.harness == h.harness && !x.word.eq_ignore_ascii_case(&h.harness.model)
                        })
                    {
                        let w = format!("!{}", w.word);
                        if !out.contains(&w) {
                            out.push(w);
                        }
                    }
                }
            }
            out.join(", ")
        };
        let unknown_words = |cs: &[&(String, String, Agent)]| {
            if !unknown.is_empty() {
                format!("which {as_text} is")
            } else if !claimed(cs).is_empty() {
                format!(
                    "whether {} {} too",
                    if cs.len() > 1 { "they have" } else { "it has" },
                    claimed(cs)
                )
            } else {
                format!(
                    "whether {} {} effort",
                    if cs.len() > 1 {
                        "they take"
                    } else {
                        "it takes"
                    },
                    effort.clone().unwrap_or_default()
                )
            }
        };
        let take_out = |cs: &[&(String, String, Agent)]| {
            if !unknown.is_empty() {
                "it out".to_string()
            } else if !claimed(cs).is_empty() {
                format!(
                    "{} out, or name its config ({})",
                    claimed(cs),
                    qualified(cs)
                )
            } else {
                "the effort out".to_string()
            }
        };
        let models_loading = !loading_for.is_empty();
        let models_block = if models_loading {
            Some(format!(
                "Loading {}'s models, to see {}…",
                names(&loading_for),
                unknown_words(&loading_for)
            ))
        } else if !failed_for.is_empty() {
            let cs: Vec<&(String, String, Agent)> = failed_for.iter().map(|(c, _)| *c).collect();
            Some(format!(
                "Couldn't load {}'s models ({}), so there's no telling {}: take {}, or open the dialog again to try again.",
                names(&cs),
                failed_for[0].1,
                unknown_words(&cs),
                take_out(&cs)
            ))
        } else {
            None
        };
        let submit_block = fanout_block.clone().or(if models_loading {
            None
        } else {
            models_block.clone()
        });
        Facts {
            at,
            project: in_project.clone(),
            place_names,
            projects,
            no_project,
            scratch_profile: scratch.map(|_| profile.to_string()),
            at_vocab,
            type_tabs,
            task_type,
            labels,
            tokens,
            text,
            deps,
            dep_tasks,
            dep_key,
            depends_on,
            from_tasks,
            start_from,
            from_task,
            into_tasks,
            into_key,
            merges_into: if code_task { into_task } else { None },
            code_task,
            noun,
            config_id: config.map(|c| c.id.clone()),
            pick_config: configs.len() > 1,
            claude,
            model_vocab,
            named,
            inherited,
            harness_configs,
            vocab: hvocab.clone(),
            runs: runs.clone(),
            many,
            fanout,
            pending,
            effort_list,
            config_models: discovered.clone(),
            configs_named: configs_named.clone(),
            inherits,
            fanout_block,
            models_loading,
            models_block,
            submit_block,
            as_group,
            group: group.map(str::to_owned),
            effort,
            default_effort: settings.and_then(|s| s.default_effort.as_ref().map(str_of)),
            style_ok,
            output_style,
            host_agents: host.is_some_and(|h| h.connected && h.agents != Some(false)),
            linking: profile_obj.is_none_or(|p| p.asana_enabled),
            host_id,
            profile_id,
        }
    }

    fn key(&self, t: &T) -> String {
        format!("{}-{}", self.dep_key, t.number)
    }

    /// What `prefix` offers as it's typed (`useCompletion`'s `suggestions`).
    pub fn suggestions(&self, prefix: &str) -> Vec<Suggestion> {
        let s = |value: &str, label: &str| Suggestion {
            value: value.into(),
            label: label.into(),
        };
        match prefix {
            "/" => {
                let mut out: Vec<Suggestion> = self
                    .type_tabs
                    .iter()
                    .map(|t| match t {
                        None => s("task", "Task"),
                        Some(_) => s("scratch", "Scratch"),
                    })
                    .collect();
                out.extend(LABELS.iter().map(|l| s(l.0, &format!("{} label", l.1))));
                if self.style_ok {
                    out.push(s(STYLE_WORD, "Output style"));
                }
                out
            }
            "in:" => {
                let mut out: Vec<Suggestion> = self
                    .projects
                    .iter()
                    .zip(&self.place_names)
                    .map(|(p, w)| s(w, &p.name))
                    .collect();
                if let Some(name) = &self.scratch_profile {
                    out.push(s(NONE_WORD, &format!("No project ({name})")));
                }
                out
            }
            "!" => self
                .vocab
                .iter()
                .map(|w| {
                    if w.word == DEFAULT_WORD {
                        s(
                            &w.word,
                            &match &self.inherited {
                                Some(m) => format!("{} ({m})", w.label),
                                None => w.label.clone(),
                            },
                        )
                    } else {
                        s(&w.word, &w.label)
                    }
                })
                .collect(),
            "^" => std::iter::once(s(
                DEFAULT_WORD,
                &match &self.default_effort {
                    Some(e) => format!("Default effort ({e})"),
                    None => "Default effort".into(),
                },
            ))
            .chain(
                self.effort_list
                    .iter()
                    .map(|e| s(e, &format!("{e} effort"))),
            )
            .collect(),
            "#" => self
                .dep_tasks
                .iter()
                .map(|t| s(&self.key(t), &t.title))
                .collect(),
            "from:" if self.deps => self
                .from_tasks
                .iter()
                .map(|t| s(&self.key(t), &t.title))
                .collect(),
            "into:" if self.deps => self
                .into_tasks
                .iter()
                .map(|t| s(&self.key(t), &t.title))
                .collect(),
            STYLE_PREFIX if self.style_ok => huntaway_shared::output_styles::BUILT_IN_OUTPUT_STYLES
                .iter()
                .map(|st| s(st.name, st.description))
                .collect(),
            _ => vec![],
        }
    }

    /// The prefixes that can set something here, with an example of each (`useCompletion`'s `example`).
    pub fn examples(&self) -> Vec<(&'static str, &'static str, &'static str, String)> {
        let ex = |prefix: &str| -> Option<String> {
            match prefix {
                "/" => Some("plan".into()),
                "in:" if !self.at_vocab.is_empty() => Some(
                    self.projects
                        .iter()
                        .position(|p| Some(&p.id) != self.project.as_ref().map(|x| &x.id))
                        .and_then(|i| self.place_names.get(i).cloned())
                        .unwrap_or_else(|| self.at_vocab[0].clone()),
                ),
                "!" => Some(
                    if self.claude {
                        MODEL_ALIASES[0]
                    } else {
                        DEFAULT_WORD
                    }
                    .into(),
                ),
                "^" => Some("high".into()),
                "#" if self.deps => Some(
                    self.dep_tasks
                        .first()
                        .map_or(format!("{}-1", self.dep_key), |t| self.key(t)),
                ),
                "from:" if self.deps => Some(
                    self.from_tasks
                        .first()
                        .map_or("feature-x".into(), |t| self.key(t)),
                ),
                "into:" if self.deps && !self.into_tasks.is_empty() => {
                    Some(self.key(&self.into_tasks[0]))
                }
                STYLE_PREFIX if self.style_ok => Some("Explanatory".into()),
                _ => None,
            }
        };
        TOKEN_HELP
            .iter()
            .filter_map(|&(p, what, asks)| ex(p).map(|e| (p, what, asks, e)))
            .collect()
    }

    /// The description's placeholder, with how to type each prefix.
    pub fn placeholder(&self) -> String {
        let base = if self.no_project {
            "Ask anything, or describe what to try out or look into (markdown). Its agent works in its own folder, with no repository, and can use the board."
        } else if self.task_type == Some("scratch") {
            "Ask anything about the project, or describe what to look into or try out (markdown). Its agent works in its own folder, reads the repository and can use the board."
        } else {
            "Describe the task. This becomes the agent's instructions (markdown), and a title is written from it."
        };
        let help = self.examples();
        let n = help.len();
        let hint = help
            .iter()
            .enumerate()
            .map(|(i, (p, _, asks, _))| {
                format!(
                    "{}{} for {asks}",
                    if i == n - 1 && i > 0 { "or " } else { "" },
                    p.trim()
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("{base} Type {hint}.")
    }

    /// The `tasks.create` payload for a task with harness `h` (its config and model, "" for the default), as the React
    /// dialog's `make`; `links` its Asana tasks.
    pub fn payload(
        &self,
        opts: &Options,
        h: &crate::harnesses::Harness,
        files: &[Attached],
        fanout: Option<&str>,
        links: &[huntaway_protocol::contracts::ExternalLink],
    ) -> Value {
        let model = h.model.as_str();
        let mut task = Map::new();
        if !self.labels.is_empty() {
            task.insert("labels".into(), json!(self.labels));
        }
        task.insert(
            "description".into(),
            json!(with_attachments(&self.text, files)),
        );
        task.insert("start".into(), json!(opts.start && self.host_agents));
        task.insert("status".into(), json!(opts.status.id()));
        if !model.is_empty() {
            task.insert("model".into(), json!(model));
        }
        // An effort only for a harness whose model takes it.
        if let Some(e) = self
            .effort
            .as_ref()
            .filter(|e| self.run_efforts(h).contains(e))
        {
            task.insert("effort".into(), json!(e));
        }
        let claude_run = self
            .configs_named
            .iter()
            .find(|c| c.0 == h.config)
            .is_none_or(|c| c.2 == Agent::Claude);
        if let Some(st) = self.output_style.as_ref().filter(|_| claude_run) {
            task.insert("output_style".into(), json!(st));
        }
        if self.pick_config {
            task.insert("claude_config_id".into(), json!(h.config));
        }
        if self.linking && !links.is_empty() {
            task.insert("external_links".into(), json!(links));
        }
        if let Some(f) = fanout {
            task.insert("fanout_id".into(), json!(f));
        }
        match &self.project {
            None => {
                task.insert("profile_id".into(), json!(self.profile_id));
                if self.as_group
                    && let Some(g) = &self.group
                {
                    task.insert("group".into(), json!(g));
                }
            }
            Some(p) => {
                task.insert("project_id".into(), json!(p.id));
                task.insert("use_worktree".into(), json!(self.worktree(opts)));
                if let Some(t) = self.task_type {
                    task.insert("task_type".into(), json!(t));
                }
                if self.deps && !self.depends_on.is_empty() {
                    task.insert("depends_on".into(), json!(self.depends_on));
                }
                if let Some(from) = self.start_from.as_ref().filter(|_| self.code_task) {
                    let v = match &self.from_task {
                        Some(t) => format!("task:{}", t.id),
                        None => from.clone(),
                    };
                    task.insert("start_from".into(), json!(v));
                }
                if let Some(into) = &self.merges_into {
                    task.insert("merges_into".into(), json!(into.id));
                }
            }
        }
        json!({ "task": task })
    }

    /// Whether it gets its own worktree: as the project has it unless changed, and always for one of several from a
    /// prompt, one that starts from somewhere or merges into a task.
    pub fn worktree(&self, opts: &Options) -> bool {
        let Some(p) = &self.project else { return false };
        let pref = opts.worktree.unwrap_or(p.use_worktrees && p.is_git);
        self.code_task
            && (pref || self.fanout || self.start_from.is_some() || self.merges_into.is_some())
    }

    /// The efforts harness `h` takes (`runEfforts`).
    pub fn run_efforts(&self, h: &crate::harnesses::Harness) -> Vec<String> {
        let agent = self
            .configs_named
            .iter()
            .find(|c| c.0 == h.config)
            .map(|c| c.2)
            .or(Some(Agent::Claude));
        let models = self.config_models.models.get(&h.config).map(Vec::as_slice);
        let i = self.runs.iter().position(|r| r == h);
        let m = if h.model.is_empty() {
            i.and_then(|i| self.inherits.get(i).cloned().flatten())
                .unwrap_or_default()
        } else {
            h.model.clone()
        };
        crate::harnesses::effort_options(agent, models, &m)
    }

    /// A harness as the "Reads as" row has it (`runLabel`): its model (or the one it inherits), and its config where
    /// there are several.
    pub fn run_label(&self, h: &crate::harnesses::Harness) -> String {
        let c = self.harness_configs.iter().find(|x| x.id == h.config);
        let inherits = self
            .runs
            .iter()
            .position(|r| r == h)
            .and_then(|i| self.inherits.get(i).cloned().flatten());
        let m = if !h.model.is_empty() {
            c.and_then(|c| {
                c.models
                    .iter()
                    .find(|(id, _)| *id == h.model)
                    .map(|(_, l)| l.clone())
            })
            .unwrap_or(h.model.clone())
        } else if let Some(i) = inherits {
            format!("default model ({i})")
        } else {
            "default model".into()
        };
        match c.filter(|_| self.pick_config) {
            Some(c) => format!("{m} · {}", c.name),
            None => m,
        }
    }

    /// The harness a `!` word names.
    pub fn harness_of(&self, word: Option<&str>) -> Option<&crate::harnesses::Harness> {
        let w = word?;
        self.vocab.iter().find(|x| x.word == w).map(|x| &x.harness)
    }
}

/// The dialog's toggles.
#[derive(Clone, Debug)]
pub struct Options {
    pub status: Status,
    pub worktree: Option<bool>,
    pub start: bool,
    pub add_another: bool,
}

/// What completion offers at the caret, from the facts as last worked out: the token's values, or `@`'s projects and
/// tasks.
struct Offer {
    facts: Option<Rc<Facts>>,
    refs: Vec<RefItem>,
}

/// A project or task `@` can put the key of (`RefItem`, on the profile's own board).
#[derive(Clone)]
struct RefItem {
    project: bool,
    value: String,
    title: String,
    status: Option<Status>,
    detail: String,
    done: bool,
    updated: String,
}

fn ref_items(board: &Board, profile: &str) -> Vec<RefItem> {
    let ids = crate::pens::profile_ids(board, profile);
    let mut out = Vec::new();
    for p in board.projects.iter() {
        if ids.contains(&format!("{}:{}", p.host_id, p.profile_id)) {
            out.push(RefItem {
                project: true,
                value: p.key.clone(),
                title: p.name.clone(),
                status: None,
                detail: "project".into(),
                done: false,
                updated: String::new(),
            });
        }
    }
    for t in board.tasks.values() {
        if !ids.contains(&format!("{}:{}", t.host_id, t.profile_id)) || t.kind != TaskKind::Task {
            continue;
        }
        let project = t.project_id.as_deref().and_then(|id| {
            board
                .projects
                .iter()
                .find(|p| p.host_id == t.host_id && p.id == id)
        });
        if t.project_id.is_some() && project.is_none() {
            continue;
        }
        let st = status_of(t);
        out.push(RefItem {
            project: false,
            value: t.key.clone(),
            title: t.title.clone(),
            status: Some(st),
            detail: [
                Some(st.label().to_string()),
                project.map(|p| p.name.clone()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · "),
            done: t.status == WireStatus::Done,
            updated: t.updated_at.clone(),
        });
    }
    out
}

/// The items matching what's typed after the `@`, best first (`refMatches`).
fn ref_matches(items: &[RefItem], query: &str) -> Vec<RefItem> {
    let q = query.to_lowercase();
    let tier = |i: &RefItem| -> Option<u8> {
        if q.is_empty() {
            return Some(1);
        }
        let key = i.value.to_lowercase();
        if key == q {
            return Some(0);
        }
        let texts = [key, i.title.to_lowercase()];
        if texts.iter().any(|s| {
            s.starts_with(&q)
                || s.split(|c: char| c.is_whitespace() || "/._:-".contains(c))
                    .any(|w| w.starts_with(&q))
        }) {
            return Some(1);
        }
        texts.iter().any(|s| s.contains(&q)).then_some(2)
    };
    let rank = |i: &RefItem| {
        if i.project {
            0
        } else if i.done {
            2
        } else {
            1
        }
    };
    let mut m: Vec<(u8, &RefItem)> = items
        .iter()
        .filter_map(|i| tier(i).map(|t| (t, i)))
        .collect();
    m.sort_by(|(ta, a), (tb, b)| {
        ta.cmp(tb)
            .then(rank(a).cmp(&rank(b)))
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| a.value.cmp(&b.value))
    });
    m.into_iter().take(30).map(|(_, i)| i.clone()).collect()
}

fn offer(o: &Offer, text: &str, caret: usize) -> Option<Completions> {
    if let Some((range, query)) = ref_typed(text, caret) {
        let items: Vec<CompletionItem> = ref_matches(&o.refs, &query)
            .into_iter()
            .map(|i| {
                let (insert, _) = ref_pick(text, &range, &i.value);
                let item = CompletionItem::new(i.value.clone(), i.title.clone(), insert)
                    .detail(i.detail.clone());
                match i.status {
                    Some(st) => item.icon(icon_path(st, 12), theme::status(st)),
                    None => item.icon(Icon::FolderGit2.path(), theme::faint()),
                }
            })
            .collect();
        return (!items.is_empty()).then(|| Completions {
            range,
            items,
            title: None,
            width: px(416.),
            caret: None,
            below_line: true,
            name: Some("Projects and tasks".into()),
            enter_breaks: false,
        });
    }
    let facts = o.facts.as_ref()?;
    let c = completion_at(text, caret)?;
    let q = c.query.to_lowercase();
    let all = facts.suggestions(c.prefix);
    let mut matches: Vec<&Suggestion> =
        all.iter().filter(|s| s.value.to_lowercase() == q).collect();
    matches.extend(
        all.iter()
            .filter(|s| s.value.to_lowercase() != q && s.value.to_lowercase().starts_with(&q)),
    );
    if !q.is_empty() && c.prefix != STYLE_PREFIX {
        matches.extend(all.iter().filter(|s| {
            !s.value.to_lowercase().starts_with(&q) && s.label.to_lowercase().contains(&q)
        }));
    }
    matches.truncate(8);
    if matches.is_empty() {
        return None;
    }
    let title = match c.prefix {
        "/" => "Type, label or command",
        "in:" => "Where it goes",
        "!" => "Model",
        "^" => "Effort",
        "#" => "Depends on",
        "from:" => "Starts from",
        "into:" => "Merges into",
        _ => "Output style",
    };
    let items = matches
        .into_iter()
        .map(|s| {
            let (next, caret_at) = insert_completion(text, c.start, c.end, c.prefix, &s.value);
            // What replaces the word: the token and the space after it, as insertCompletion puts them.
            let inserted = next[c.start..caret_at.min(next.len())].to_string();
            let shown = if c.prefix == STYLE_PREFIX {
                style_text(&s.value)
            } else {
                s.value.clone()
            };
            CompletionItem::new(format!("{}{shown}", c.prefix), s.label.clone(), inserted)
        })
        .collect();
    Some(Completions {
        range: c.start..c.end,
        items,
        title: Some(title.to_uppercase().into()),
        width: px(if c.prefix == STYLE_PREFIX { 416. } else { 288. }),
        caret: None,
        below_line: false,
        name: Some(token_what(c.prefix).into()),
        enter_breaks: c.prefix.ends_with(':') && c.query.is_empty(),
    })
}

/// The new task dialog.
pub struct NewTask {
    extras: WeakEntity<Extras>,
    input: Entity<TextInput>,
    offer: Rc<RefCell<Offer>>,
    /// Where it was opened and where it goes without an `in:` (`useOrigin`).
    origin: Origin,
    /// The page's storage: the drafts, where the last task went, Add another.
    store: Option<Store>,
    /// Where its draft is kept (`ia.newTask.draft.<where it starts>`), and what was last written there.
    draft_key: String,
    draft_saved: Option<String>,
    /// The `in:` the text last settled on (see [`Facts::of`]).
    settled: RefCell<Option<Option<String>>>,
    opts: Options,
    files: Vec<Attached>,
    /// Names of the files still uploading.
    uploading: Vec<String>,
    attach_err: Option<String>,
    err: Option<String>,
    busy: bool,
    created: Option<(String, String)>,
    /// The description's placeholder as last set.
    placeholder: String,
    /// The description has been given the keyboard.
    focused: bool,
    /// The description takes the keyboard back as the dialog is next drawn (after Add another created a task): in
    /// the frame that says so, as React's field has it at once.
    refocus: bool,
    /// HE-141: the Asana tasks it's for, what's left of a set after some of it was made, the Codex and ACP configs'
    /// models being read, and the description it was asked to be created with once they're in.
    links: Vec<huntaway_protocol::contracts::ExternalLink>,
    pending: Option<Pending>,
    model_reads: Vec<(String, ModelRead)>,
    when_loaded: Option<String>,
    /// What `!` and `^` offered when completion was last asked: models coming in ask it again.
    offered: String,
    /// The pen it goes in: opened on a pen's tab or row (`pen`).
    pen: Option<String>,
    /// HE-120: the other projects it's made in too, as a set across repositories (`AlsoIn`): the list is open, the
    /// projects picked (by id), and the set's title.
    also_open: bool,
    also_in: Vec<String>,
    set_title: Entity<TextInput>,
    _subs: Vec<gpui::Subscription>,
}

/// A config's `configs.models` read: its answer once it has come, or why it couldn't be listed.
type ModelRead = Rc<RefCell<Option<Result<Value, String>>>>;

/// How many other projects a set across repositories takes (the server's `SET_OTHERS_MAX`).
pub const ALSO_IN_MAX: usize = 7;

impl NewTask {
    pub fn new(
        extras: WeakEntity<Extras>,
        status: Status,
        opened: Opened,
        pen: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shared = Rc::new(RefCell::new(Offer {
            facts: None,
            refs: vec![],
        }));
        let source = shared.clone();
        let input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_label("Description")
                .with_style(InputStyle::description())
                .with_label("Description")
                .with_completions(Box::new(move |text, caret| {
                    offer(&source.borrow(), text, caret)
                }))
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        let mut subs = vec![cx.subscribe(&input, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Changed) {
                cx.notify();
            }
        })];
        if let Some(e) = extras.upgrade() {
            subs.push(cx.observe(&e, |_, _, cx| cx.notify()));
        }
        let store = opened.store.clone();
        let raw = |k: &str| store.as_ref().and_then(|s| s.raw(k));
        // Where it starts (TaskBoard's `project`, `useOrigin`'s `base`): the project's board's project; on a profile's
        // board the project the last task went in (or no project), else its first.
        let (origin, draft_key) = extras
            .upgrade()
            .and_then(|e| {
                let e = e.read(cx);
                let profile = e.profile_name()?;
                let board = &e.board;
                let scratch = opened
                    .project
                    .is_none()
                    .then(|| scratch_profile(board, &profile))
                    .flatten();
                let choices = match &opened.project {
                    Some(p) => vec![p.clone()],
                    None => task_projects(board, &profile),
                };
                let last = raw(PROJECT_KEY);
                // On a group's board, the group's first project.
                let in_group = opened.group.as_ref().and_then(|(host, name)| {
                    choices.iter().find(|p| {
                        *p.host_id == **host && p.group_name.as_deref() == Some(name.as_str())
                    })
                });
                let initial = in_group
                    .or_else(|| {
                        (choices.len() > 1)
                            .then(|| choices.iter().find(|p| Some(&p.id) == last.as_ref()))
                            .flatten()
                    })
                    .or(choices.first())
                    .cloned();
                let scratch_target = scratch.as_ref().map(|(h, p)| format!("scratch:{h}:{p}"));
                let no_project = scratch_target.is_some()
                    && opened.group.is_none()
                    && (initial.is_none() || last.is_some() && last == scratch_target);
                let pref = if no_project {
                    scratch_target.unwrap_or_default()
                } else {
                    initial.as_ref().map_or(String::new(), |p| p.id.clone())
                };
                Some((
                    Origin {
                        board_project: opened.project.clone(),
                        base: initial.map(|p| p.id.clone()),
                        no_project,
                        group: opened.group.as_ref().map(|(_, name)| name.clone()),
                    },
                    draft_key(&pref),
                ))
            })
            .unwrap_or_else(|| (Origin::default(), draft_key("")));
        // Its draft there comes back: the text, tokens and all, and the files.
        let saved = raw(&draft_key).and_then(|t| load_draft(&t));
        let mut files = vec![];
        if let Some(d) = &saved {
            input.update(cx, |i, cx| i.set_text(&d.text, cx));
            files = d.files.clone();
        }
        let set_title = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("The set's title")
                .with_label("Set title")
        });
        subs.push(cx.observe(&set_title, |_, _, cx| cx.notify()));
        Self {
            extras,
            input,
            offer: shared,
            origin,
            draft_saved: raw(&draft_key),
            draft_key,
            settled: RefCell::new(None),
            opts: Options {
                status,
                worktree: None,
                start: false,
                add_another: raw(ADD_ANOTHER_KEY).as_deref() == Some("1"),
            },
            store,
            files,
            uploading: vec![],
            attach_err: None,
            err: None,
            busy: false,
            created: None,
            placeholder: String::new(),
            focused: false,
            refocus: false,
            links: saved.as_ref().map_or(vec![], |d| d.links.clone()),
            pending: saved.as_ref().and_then(|d| d.pending.clone()),
            model_reads: vec![],
            when_loaded: None,
            offered: String::new(),
            pen,
            also_open: false,
            also_in: vec![],
            set_title,
            _subs: subs,
        }
    }

    /// What it knows besides the board and the text (see [`Facts::of_known`]).
    fn known(&self) -> Known {
        Known {
            discovered: self.discovered(),
            pending: self.pending.clone(),
        }
    }

    /// The models of the configs that list theirs, as read so far (`useConfigsModels`): while any is being read, all are.
    fn discovered(&self) -> ConfigModels {
        let mut out = ConfigModels::default();
        let waiting = self.model_reads.iter().any(|(_, r)| r.borrow().is_none());
        if waiting {
            out.loading = self.model_reads.iter().map(|(id, _)| id.clone()).collect();
            return out;
        }
        for (id, r) in &self.model_reads {
            match &*r.borrow() {
                Some(Ok(v)) => {
                    let models = v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|m| crate::harnesses::AgentModel {
                            id: m["id"].as_str().unwrap_or_default().into(),
                            name: m["name"].as_str().unwrap_or_default().into(),
                            is_default: m["is_default"].as_bool() == Some(true),
                            efforts: m["efforts"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|e| e.as_str().map(str::to_owned))
                                .collect(),
                        })
                        .collect();
                    out.models.insert(id.clone(), models);
                }
                Some(Err(e)) => out.failed.push((id.clone(), e.clone())),
                None => {}
            }
        }
        out
    }

    /// Reads the models of the configs that list theirs (`configs.models`), once each: their answer, or why they
    /// couldn't be listed as the React dialog says it (`configModelsAtom`: the error's reason, else its tag).
    fn read_models(&mut self, facts: &Facts, cx: &mut Context<Self>) {
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            return;
        };
        for (id, _, agent) in &facts.configs_named {
            if crate::harnesses::lists_models(*agent)
                && !self.model_reads.iter().any(|(x, _)| x == id)
            {
                let read: ModelRead = Rc::default();
                let call = client.call(&facts.host_id, "configs.models", json!({ "id": id }));
                let into = read.clone();
                cx.spawn(async move |this, cx| {
                    let answer = call.await.map_err(|e| match &e {
                        huntaway_client::CallError::Failed(v) => v
                            .get("reason")
                            .and_then(Value::as_str)
                            .or_else(|| v.get("_tag").and_then(Value::as_str))
                            .map_or_else(|| e.to_string(), str::to_owned),
                        _ => e.to_string(),
                    });
                    *into.borrow_mut() = Some(answer);
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
                self.model_reads.push((id.clone(), read));
            }
        }
    }

    /// The projects a set across repositories can take besides this one (`setProjects`): the profile's others on its
    /// host, with worktrees, for a code task with a worktree that isn't one of several, starts from nowhere and merges
    /// into nothing.
    fn set_projects(&self, facts: &Facts, cx: &App) -> Vec<HostItem<Project>> {
        let Some(project) = &facts.project else {
            return vec![];
        };
        let ok = facts.code_task
            && facts.worktree(&self.opts)
            && !facts.fanout
            && facts.start_from.is_none()
            && facts.merges_into.is_none();
        let Some(e) = self.extras.upgrade().filter(|_| ok) else {
            return vec![];
        };
        e.read(cx)
            .board
            .projects
            .iter()
            .filter(|p| {
                p.host_id == project.host_id
                    && p.profile_id == project.profile_id
                    && p.id != project.id
                    && p.use_worktrees
                    && p.is_git
            })
            .cloned()
            .collect()
    }

    /// The projects picked that it can still take (a `from:` or a scratch task takes them all out).
    fn also_in(&self, facts: &Facts, cx: &App) -> Vec<String> {
        let ok = self.set_projects(facts, cx);
        self.also_in
            .iter()
            .filter(|id| ok.iter().any(|p| p.id == **id))
            .cloned()
            .collect()
    }

    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// The files attached, and how many are still uploading.
    pub fn files(&self) -> (&[Attached], usize) {
        (&self.files, self.uploading.len())
    }

    /// Sets the description (and the caret at its end), as a test or a page switch does.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        // What completion offers, ready for the text's token.
        if let Some(e) = self.extras.upgrade() {
            let e = e.read(cx);
            if let Some(profile) = e.profile_name() {
                let facts = Facts::of(&e.board, &profile, &self.origin, text, None, None);
                let mut o = self.offer.borrow_mut();
                o.facts = Some(Rc::new(facts));
                o.refs = ref_items(&e.board, &profile);
            }
        }
        self.input.update(cx, |i, cx| i.set_text(text, cx));
        cx.notify();
    }

    fn facts(&self, cx: &App) -> Option<Facts> {
        let e = self.extras.upgrade()?;
        let e = e.read(cx);
        let profile = e.profile_name()?;
        let text = self.input.read(cx).text();
        // The token the caret is in (`completing`).
        let caret = self.input.read(cx).selection().head;
        let typing = completion_at(&text, caret).map(|c| c.start);
        let settled = self.settled.borrow().clone();
        let facts = Facts::of_known(
            &e.board,
            &profile,
            &self.origin,
            &self.known(),
            &text,
            typing,
            settled,
        );
        *self.settled.borrow_mut() = Some(facts.at.clone());
        Some(facts)
    }

    /// The facts as Ctrl+Enter takes them: an `in:` being typed is taken as it is.
    fn facts_now(&self, cx: &App) -> Option<Facts> {
        let e = self.extras.upgrade()?;
        let e = e.read(cx);
        let profile = e.profile_name()?;
        let text = self.input.read(cx).text();
        Some(Facts::of_known(
            &e.board,
            &profile,
            &self.origin,
            &self.known(),
            &text,
            None,
            None,
        ))
    }

    /// Takes the tokens `which` picks out of the text (`untoken`), the caret staying where it was among the rest.
    fn untoken(&mut self, which: impl Fn(&Token) -> bool, cx: &mut Context<Self>) {
        let Some(facts) = self.facts_now(cx) else {
            return;
        };
        let gone: Vec<Token> = facts
            .tokens
            .iter()
            .filter(|t| t.value.is_some() && which(t))
            .cloned()
            .collect();
        let (text, caret) = {
            let i = self.input.read(cx);
            (i.text(), i.selection().head)
        };
        let next = tokens::remove_tokens(&text, &gone);
        let before: usize = gone
            .iter()
            .filter(|t| t.end <= caret)
            .map(|t| t.end - t.start)
            .sum();
        let at = caret.saturating_sub(before).min(next.len());
        self.input.update(cx, |i, cx| {
            i.set_text(&next, cx);
            i.select(
                huntaway_editor::Selection {
                    anchor: at,
                    head: at,
                },
                cx,
            );
        });
        cx.notify();
    }

    /// Keeps the draft (`useDraft`): the text, tokens and all, the files uploaded, the Asana tasks it's for and what's
    /// left of a set; none once it's empty.
    fn save_draft(&mut self, cx: &App) {
        let Some(store) = &self.store else { return };
        let text = self.input.read(cx).text();
        let kept = !text.trim().is_empty()
            || !self.files.is_empty()
            || !self.links.is_empty()
            || self.pending.is_some();
        let json = kept.then(|| {
            let files: Vec<Value> = self
                .files
                .iter()
                .map(|f| json!({"id": f.id, "name": f.name, "path": f.path}))
                .collect();
            let mut v = json!({"v": 2, "description": text, "files": files, "links": self.links});
            if let Some(p) = &self.pending {
                v["fanout"] = json!(p);
            }
            v.to_string()
        });
        if json != self.draft_saved {
            store.set_raw(&self.draft_key, json.as_deref());
            self.draft_saved = json;
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.extras.upgrade() {
            e.update(cx, |e, cx| {
                e.new_task = None;
                cx.notify();
            });
        }
    }

    /// Uploads files to the host the task goes on (`attachments.upload`), each as it comes.
    pub fn attach(&mut self, files: Vec<PickedFile>, cx: &mut Context<Self>) {
        let Some(facts) = self.facts(cx) else { return };
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            self.attach_err = Some("Not connected to a server".into());
            cx.notify();
            return;
        };
        self.attach_err = None;
        for f in files {
            if f.data.len() > 10 << 20 {
                self.attach_err = Some(format!("{} is larger than 10 MB", f.name));
                continue;
            }
            use base64::Engine as _;
            let data = base64::engine::general_purpose::STANDARD.encode(&f.data);
            // A pasted picture comes as "image.png" (`fileName`).
            let name = crate::composer::model::file_name(&f.name, huntaway_widgets::time::now_ms());
            let bytes = crate::composer::model::is_image(&name).then(|| f.data.clone());
            self.uploading.push(name.clone());
            let (client, host) = (client.clone(), facts.host_id.clone());
            let host_id = host.clone();
            cx.spawn(async move |this, cx| {
                let r = client
                    .mutate(
                        &host,
                        "attachments.upload",
                        json!({"name": name, "data": data}),
                    )
                    .await;
                let _ = this.update(cx, |d, cx| {
                    if let Some(i) = d.uploading.iter().position(|n| *n == name) {
                        d.uploading.remove(i);
                    }
                    match r.map(serde_json::from_value::<Value>) {
                        Ok(Ok(v)) => {
                            let file = Attached {
                                id: v["id"].as_str().unwrap_or_default().into(),
                                name: v["name"].as_str().unwrap_or_default().into(),
                                path: v["path"].as_str().unwrap_or_default().into(),
                            };
                            // This page has the picture: its thumbnail needn't be fetched.
                            if let Some(bytes) = bytes {
                                crate::composer::draft::keep_image(
                                    &host_id, &file.id, &file.name, bytes,
                                );
                            }
                            d.files.push(file);
                        }
                        Ok(Err(e)) => d.attach_err = Some(e.to_string()),
                        Err(e) => d.attach_err = Some(e.to_string()),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let Some(pick) = PICKER.with(|p| p.borrow().clone()) else {
            return;
        };
        let this = cx.entity().downgrade();
        let async_cx = cx.to_async();
        pick(Box::new(move |files| {
            let _ = this.update(&mut async_cx.clone(), |d, cx| d.attach(files, cx));
        }));
    }

    /// Creates the task, or a task for each harness named (each waits for the one before, so a failure leaves the rest
    /// to try again, as part of the same set).
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(facts) = self.facts_now(cx) else {
            return;
        };
        let has_content = !facts.text.trim().is_empty() || !self.files.is_empty();
        if !has_content || self.busy || !self.uploading.is_empty() || facts.submit_block.is_some() {
            return;
        }
        // Created once the models it waits for are in.
        if facts.models_loading {
            self.when_loaded = Some(self.input.read(cx).text());
            cx.notify();
            return;
        }
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            self.err = Some("Not connected to a server".into());
            cx.notify();
            return;
        };
        if facts.project.is_none() && facts.profile_id.is_empty() {
            self.err = Some("Pick a project for it".into());
            cx.notify();
            return;
        }
        let runs = facts.runs.clone();
        let fanout = match &self.pending {
            Some(p) => p.id.clone(),
            None => facts.fanout.then(new_fanout_id),
        };
        let links = if facts.linking {
            self.links.clone()
        } else {
            vec![]
        };
        let also_in = self.also_in(&facts, cx);
        let set_title = self.set_title.read(cx).text().trim().to_string();
        if !also_in.is_empty() && set_title.is_empty() {
            return;
        }
        let pen = self.pen.clone();
        let payloads: Vec<Value> = runs
            .iter()
            .map(|h| {
                let mut p = facts.payload(&self.opts, h, &self.files, fanout.as_deref(), &links);
                // HE-120: a set across repositories, this one its lead, in the pen it's opened in (else the server's
                // pen named after its title).
                if !also_in.is_empty() && facts.project.is_some() {
                    let t = &mut p["task"];
                    t["also_in"] = json!(also_in);
                    t["title"] = json!(set_title);
                    if let Some(pen) = &pen {
                        t["pen"] = json!(pen);
                    }
                }
                p
            })
            .collect();
        let host = facts.host_id.clone();
        let description = self.input.read(cx).text();
        // Where it goes (`prefId`), and whether the dialog offered a choice (`projects`).
        let offered = !facts.projects.is_empty();
        let no_project = facts.no_project;
        let project_id = facts.project.as_ref().map(|p| p.id.clone());
        let pref = if no_project {
            self.extras
                .upgrade()
                .and_then(|e| {
                    let e = e.read(cx);
                    scratch_profile(&e.board, &e.profile_name()?)
                })
                .map_or(String::new(), |(h, p)| format!("scratch:{h}:{p}"))
        } else {
            project_id.clone().unwrap_or_default()
        };
        let kept = facts
            .tokens
            .iter()
            .filter(|t| t.value.is_some())
            .map(|t| description[t.start..t.end].to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let prefix = facts.project.as_ref().map(|p| p.key.clone());
        let key_of = move |t: &Value| match (&prefix, t["number"].as_i64()) {
            (Some(k), Some(n)) => format!("{k}-{n}"),
            _ => t["key"].as_str().unwrap_or_default().to_owned(),
        };
        let facts = Rc::new(facts);
        self.busy = true;
        self.err = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut made: Vec<Value> = Vec::new();
            let mut failed = None;
            for p in payloads {
                match client.mutate(&host, "tasks.create", p).await {
                    Ok(t) => made.push(t),
                    Err(e) => {
                        failed = Some(
                            crate::task::model::error_text(&e).unwrap_or_else(|| e.to_string()),
                        );
                        break;
                    }
                }
            }
            let _ = this.update(cx, |d, cx| {
                d.busy = false;
                // Made on a pen's tab or row, it goes in the pen (the board says why, if it can't).
                if let (Some(pen), Some(e)) = (d.pen.clone(), d.extras.upgrade())
                    && !made.is_empty()
                {
                    let tasks: Vec<HostItem<Task>> = made
                        .iter()
                        .filter_map(|v| serde_json::from_value::<Task>(v.clone()).ok())
                        .map(|t| HostItem {
                            host_id: std::sync::Arc::from(host.as_str()),
                            item: std::sync::Arc::new(t),
                        })
                        .collect();
                    e.update(cx, |e, cx| e.move_to_pen(tasks, Some(pen), cx));
                }
                if let Some(err) = failed {
                    if made.is_empty() {
                        d.err = Some(err);
                    } else {
                        // Those made are taken out of the text, so trying again makes the others, as part of the set.
                        let done = &runs[..made.len()];
                        let gone: Vec<Token> = facts
                            .tokens
                            .iter()
                            .filter(|t| t.prefix == "!" && t.value.is_some())
                            .filter(|t| {
                                facts
                                    .harness_of(t.value.as_deref())
                                    .is_some_and(|h| done.contains(h))
                            })
                            .cloned()
                            .collect();
                        let next = tokens::remove_tokens(&description, &gone);
                        d.input.update(cx, |i, cx| {
                            i.set_text(&next, cx);
                            i.select(huntaway_editor::Selection::caret(next.len()), cx);
                        });
                        let keys: Vec<String> = made.iter().map(&key_of).collect();
                        let mut all = d
                            .pending
                            .as_ref()
                            .map(|p| p.made.clone())
                            .unwrap_or_default();
                        all.extend(keys.iter().cloned());
                        d.pending = Some(Pending {
                            id: fanout.clone(),
                            made: all,
                            efforts: facts.effort_list.clone(),
                        });
                        d.err = Some(format!(
                            "Made {}, but not the one with {}: {err}",
                            keys.join(", "),
                            facts.run_label(&runs[made.len()])
                        ));
                    }
                    cx.notify();
                    return;
                }
                d.pending = None;
                d.links.clear();
                // Where it went is where the next one starts, where there's a choice; its draft is gone.
                if let Some(store) = &d.store {
                    if offered {
                        store.set_raw(PROJECT_KEY, Some(&pref));
                    }
                    store.set_raw(&d.draft_key, None);
                }
                d.draft_saved = None;
                if !d.opts.add_another {
                    d.input.update(cx, |i, cx| i.set_text("", cx));
                    d.close(cx);
                    return;
                }
                d.created = Some((
                    made.iter().map(&key_of).collect::<Vec<_>>().join(", "),
                    made[0]["title"].as_str().unwrap_or_default().into(),
                ));
                // The dialog starts there now too, so the next one's draft is kept there; a draft already there comes
                // back rather than being written over.
                let there = if offered {
                    draft_key(&pref)
                } else {
                    d.draft_key.clone()
                };
                let theirs = (there != d.draft_key)
                    .then(|| d.store.as_ref().and_then(|s| s.raw(&there)))
                    .flatten()
                    .and_then(|t| load_draft(&t));
                if offered {
                    d.origin.base = project_id;
                    d.origin.no_project = no_project;
                    d.draft_saved = d.store.as_ref().and_then(|s| s.raw(&there));
                    d.draft_key = there;
                }
                d.files.clear();
                // The description has the keyboard again, for the next one.
                d.refocus = true;
                match theirs {
                    Some(t) => {
                        d.files = t.files;
                        d.links = t.links;
                        d.pending = t.pending;
                        d.input.update(cx, |i, cx| i.set_text(&t.text, cx));
                    }
                    None => {
                        let next = if kept.is_empty() {
                            String::new()
                        } else {
                            format!("{kept} ")
                        };
                        d.input.update(cx, |i, cx| i.set_text(&next, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Picks an Asana task for it (`AsanaPicker`): linked, and its name and notes say what to do when nothing's written
    /// yet.
    fn pick_asana(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(facts) = self.facts(cx) else { return };
        let Some(client) = self
            .extras
            .upgrade()
            .and_then(|e| e.read(cx).client.clone())
        else {
            return;
        };
        let this = cx.entity().downgrade();
        crate::asana::open_picker(
            &client,
            &facts.host_id,
            &facts.profile_id,
            self.links.clone(),
            move |t, window, cx| {
                this.update(cx, |d, cx| {
                    d.links.push(crate::asana::asana_link(&t));
                    let description = d.input.read(cx).text();
                    let text = d.facts(cx).map(|f| f.text).unwrap_or_default();
                    let about = [t.name.clone(), t.notes.trim().to_owned()]
                        .into_iter()
                        .filter(|x| !x.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let next = if description.trim().is_empty() {
                        about
                    } else {
                        format!("{}\n\n{about}", description.trim_end())
                    };
                    if text.trim().is_empty() {
                        d.input.update(cx, |i, cx| {
                            i.set_text(&next, cx);
                            i.select(huntaway_editor::Selection::caret(next.len()), cx);
                        });
                    }
                    d.input.update(cx, |i, cx| i.focus(window, cx));
                    cx.notify();
                })
                .ok();
            },
            |_, _| {},
            window,
            cx,
        );
    }
}

/// An id for the tasks made from one prompt (`newFanoutId`): the time in base 36 and eight random base-36 chars.
fn new_fanout_id() -> String {
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let to36 = |mut n: u64| {
        let mut s = String::new();
        loop {
            s.insert(0, std::char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
            n /= 36;
            if n == 0 {
                return s;
            }
        }
    };
    let random = now
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407)
        ^ (now >> 7);
    let tail: String = to36(random).chars().take(8).collect();
    format!("{}-{tail}", to36(now))
}

/// What takes a chip's token out: its title (`removeTitle`) and what it does.
type Remove = (&'static str, Rc<dyn Fn(&mut Window, &mut App)>);

/// A value of the "Reads as" row (`ReadsChip`): one a token set has an × that takes the token out (`remove`); a
/// dashed one is the default.
fn chip(window: &Window, icon_of: Option<Icon>, label: String, dashed: bool) -> gpui::Div {
    chip_x(window, icon_of, label, dashed, None)
}

fn chip_x(
    window: &Window,
    icon_of: Option<Icon>,
    label: String,
    dashed: bool,
    remove: Option<Remove>,
) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .max_w(px(256.))
        .px(px(6.))
        .rounded(px(6.))
        .border_1()
        .text_px(12.)
        .line_height(px(18.))
        .when(dashed, |d| {
            d.border_dashed()
                .border_color(theme::line_strong())
                .pr(px(8.))
                .text_color(theme::faint())
        })
        .when(!dashed, |d| {
            d.border_color(theme::line())
                .bg(theme::panel_2())
                .text_color(theme::fg())
        })
        .children(icon_of.map(|i| icon(i, 12., theme::accent())))
        // As wide as Chromium makes it (GPUI rounds a text's width up).
        .child(
            huntaway_widgets::text::sized_text(window, label, theme::SANS, 12., FontWeight::NORMAL)
                .flex_shrink(1.)
                .min_w_0()
                .truncate(),
        )
        .when_some(remove, |d, (title, f)| {
            d.mr(px(-2.)).child(
                div()
                    .id(title)
                    .flex_none()
                    .rounded(px(4.))
                    .p(px(2.))
                    .cursor_pointer()
                    .hover(|s| s.bg(white(0.05)))
                    .on_click(move |_, window, cx| f(window, cx))
                    .child(icon(Icon::X, 11., theme::faint()))
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                            .name(title)
                            .title(title),
                    ),
            )
        })
}

impl Render for NewTask {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(facts) = self.facts(cx) else {
            return div().into_any_element();
        };
        // HE-141: the configs' models read, the draft kept, and a create asked for while they were read made now.
        self.read_models(&facts, cx);
        if let Some(asked) = self.when_loaded.clone() {
            if self.input.read(cx).text() != asked {
                self.when_loaded = None;
            } else if !facts.models_loading {
                self.when_loaded = None;
                let this = cx.entity().downgrade();
                window.defer(cx, move |_, cx| {
                    this.update(cx, |d, cx| d.submit(cx)).ok();
                });
            }
        }
        let facts = Rc::new(facts);
        {
            let refs = self.extras.upgrade().map_or(vec![], |e| {
                let e = e.read(cx);
                e.profile_name().map_or(vec![], |p| ref_items(&e.board, &p))
            });
            let mut o = self.offer.borrow_mut();
            let first = o.facts.is_none();
            o.facts = Some(facts.clone());
            o.refs = refs;
            drop(o);
            // The board came in after the text (a page switch's), or a config's models did: what's offered at the caret
            // is asked again.
            let offered = format!(
                "{}|{}",
                facts.model_vocab.join(","),
                facts.effort_list.join(",")
            );
            let again = !first && self.offered != offered;
            self.offered = offered;
            if first || again {
                let source = self.offer.clone();
                self.input.update(cx, |i, cx| {
                    i.set_completions(
                        Some(Box::new(move |text, caret| {
                            offer(&source.borrow(), text, caret)
                        })),
                        cx,
                    )
                });
            }
        }
        // The description has the keyboard as the dialog opens (`autoFocus`): once it's drawn, after the dialog has
        // taken the focus for itself (which it does when nothing in it had it as it was first drawn).
        if self.refocus {
            self.refocus = false;
            self.input.update(cx, |i, cx| i.focus(window, cx));
        }
        if !self.focused {
            self.focused = true;
            let input = self.input.clone();
            window.on_next_frame(move |window, cx| input.update(cx, |i, cx| i.focus(window, cx)));
        }
        // The tokens marked behind the text (Editor.tsx's `highlighted`): a known one in the accent, one that isn't
        // (`in:XYZ`) in amber.
        let marks: Vec<huntaway_editor::Mark> = {
            let text = self.input.read(cx).text();
            find_tokens(&text)
                .iter()
                .filter_map(|t| {
                    let known = facts.tokens.iter().find(|k| k.start == t.start)?;
                    Some(if known.value.is_some() {
                        huntaway_editor::Mark {
                            range: t.start..t.end,
                            text: Some(gpui::rgb(0xc8c8ff).into()),
                            background: Some(theme::alpha(theme::accent(), 0.2)),
                            ring: Some(theme::alpha(theme::accent(), 0.3)),
                            class: "rounded-[3px] bg-accent/20 text-[#c8c8ff] ring-1 ring-accent/30".into(),
                        }
                    } else {
                        huntaway_editor::Mark {
                            range: t.start..t.end,
                            text: Some(theme::tw::amber_300().into()),
                            background: Some(theme::alpha(theme::tw::amber_500(), 0.1)),
                            ring: Some(theme::alpha(theme::tw::amber_500(), 0.3)),
                            class: "rounded-[3px] bg-amber-500/10 text-amber-300 ring-1 ring-amber-500/30".into(),
                        }
                    })
                })
                .collect()
        };
        self.input.update(cx, |i, cx| i.set_marks(marks, cx));
        self.save_draft(cx);
        let placeholder = facts.placeholder();
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.input
                .update(cx, |i, cx| i.set_placeholder(placeholder, cx));
        }
        let narrow = huntaway_widgets::narrow(window);
        let where_ = if facts.no_project {
            facts.scratch_profile.clone().unwrap_or_default()
        } else {
            // With its host's name where the projects offered are on several hosts.
            let hosts = self
                .extras
                .upgrade()
                .map_or(0, |e| e.read(cx).board.hosts.len());
            facts.project.as_ref().map_or(String::new(), |p| {
                let elsewhere = facts.projects.iter().any(|q| q.host_id != p.host_id);
                let host = self.extras.upgrade().and_then(|e| {
                    e.read(cx)
                        .board
                        .hosts
                        .iter()
                        .find(|h| *h.id == *p.host_id)
                        .map(|h| h.name.clone())
                });
                match host {
                    Some(h) if hosts > 1 && elsewhere => format!("{} ({h})", p.name),
                    _ => p.name.clone(),
                }
            })
        };
        let head = format!("New {}", facts.noun);
        let title_text = format!("{head} in {where_}");
        let title = StyledText::new(title_text.clone()).with_highlights([(
            head.len()..title_text.len(),
            HighlightStyle {
                font_weight: Some(FontWeight::NORMAL),
                color: Some(theme::muted().into()),
                ..Default::default()
            },
        )]);
        let this = cx.entity().downgrade();
        let on = |f: fn(&mut NewTask, &mut Context<NewTask>)| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, f);
            }
        };
        let close = on(|d, cx| d.close(cx));
        let submit = on(|d, cx| d.submit(cx));
        let worktree = facts.worktree(&self.opts);
        let has_content = !facts.text.trim().is_empty() || !self.files.is_empty();

        // Reads as.
        let untoken = |title: &'static str, which: Rc<dyn Fn(&Token) -> bool>| -> Remove {
            let this = this.clone();
            (
                title,
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let which = which.clone();
                    let _ = this.update(cx, |d, cx| d.untoken(|t| which(t), cx));
                }),
            )
        };
        let set_by = |prefix: &str| {
            facts
                .tokens
                .iter()
                .any(|t| t.prefix == prefix && t.value.is_some())
        };
        let is_label = |v: &Option<String>| {
            v.as_deref()
                .is_some_and(|v| LABELS.iter().any(|l| l.0 == v))
        };
        let mut reads: Vec<AnyElement> = vec![
            div()
                .mr(px(2.))
                .child(huntaway_a11y::text("Reads as"))
                .into_any_element(),
        ];
        if let Some(t) = facts.type_tabs.iter().find(|t| **t == facts.task_type) {
            let type_set = facts
                .tokens
                .iter()
                .any(|t| t.prefix == "/" && t.value.is_some() && !is_label(&t.value));
            reads.push(
                chip_x(
                    window,
                    Some(if t.is_some() {
                        Icon::NotebookPen
                    } else {
                        Icon::FolderGit2
                    }),
                    if t.is_some() { "Scratch" } else { "Task" }.into(),
                    false,
                    type_set.then(|| {
                        untoken(
                            "Remove the type",
                            Rc::new(|t: &Token| {
                                t.prefix == "/"
                                    && !t
                                        .value
                                        .as_deref()
                                        .is_some_and(|v| LABELS.iter().any(|l| l.0 == v))
                            }),
                        )
                    }),
                )
                .into_any_element(),
            );
        }
        for l in &facts.labels {
            if let Some(info) = LABELS.iter().find(|x| x.0 == l) {
                let l = l.clone();
                reads.push(
                    chip_x(
                        window,
                        Some(info.2),
                        info.1.into(),
                        false,
                        Some(untoken(
                            "Remove the label",
                            Rc::new(move |t: &Token| {
                                t.prefix == "/" && t.value.as_deref() == Some(&l)
                            }),
                        )),
                    )
                    .into_any_element(),
                );
            }
        }
        reads.push(
            chip_x(
                window,
                Some(if facts.no_project {
                    Icon::NotebookPen
                } else {
                    Icon::FolderGit2
                }),
                if facts.no_project {
                    format!("No project ({where_})")
                } else {
                    where_.clone()
                },
                false,
                set_by("in:").then(|| {
                    untoken(
                        "Go back to where it started",
                        Rc::new(|t: &Token| t.prefix == "in:"),
                    )
                }),
            )
            .into_any_element(),
        );
        let default_run =
            facts.runs.len() == 1 && facts.runs[0].model.is_empty() && facts.named.is_empty();
        if default_run {
            reads
                .push(chip(window, None, facts.run_label(&facts.runs[0]), true).into_any_element());
        } else {
            for h in &facts.runs {
                // The `!` words that name this one, which its x takes out.
                let words: Vec<String> = facts
                    .tokens
                    .iter()
                    .filter(|t| t.prefix == "!" && facts.harness_of(t.value.as_deref()) == Some(h))
                    .filter_map(|t| t.value.clone())
                    .collect();
                reads.push(
                    chip_x(
                        window,
                        Some(Icon::Cpu),
                        facts.run_label(h),
                        false,
                        (!words.is_empty()).then(|| {
                            untoken(
                                if facts.fanout {
                                    "Don't make a task with this model"
                                } else {
                                    "Remove the model"
                                },
                                Rc::new(move |t: &Token| {
                                    t.prefix == "!"
                                        && t.value.as_ref().is_some_and(|v| words.contains(v))
                                }),
                            )
                        }),
                    )
                    .into_any_element(),
                );
            }
        }
        reads.push(match &facts.effort {
            Some(e) => chip_x(
                window,
                Some(Icon::Gauge),
                format!("{e} effort"),
                false,
                Some(untoken(
                    "Remove the effort",
                    Rc::new(|t: &Token| t.prefix == "^"),
                )),
            )
            .into_any_element(),
            None => chip_x(
                window,
                None,
                match &facts.default_effort {
                    Some(e) => format!("default effort ({e})"),
                    None => "default effort".into(),
                },
                true,
                set_by("^").then(|| untoken("Remove", Rc::new(|t: &Token| t.prefix == "^"))),
            )
            .into_any_element(),
        });
        if let Some(st) = &facts.output_style {
            reads.push(
                chip_x(
                    window,
                    Some(Icon::Feather),
                    format!("{st} style"),
                    false,
                    Some(untoken(
                        "Use Claude Code's output style",
                        Rc::new(|t: &Token| t.prefix == STYLE_PREFIX),
                    )),
                )
                .into_any_element(),
            );
        }
        if let Some(from) = facts.start_from.as_ref().filter(|_| facts.code_task) {
            reads.push(
                chip_x(
                    window,
                    Some(Icon::GitBranch),
                    format!("from {from}"),
                    false,
                    Some(untoken(
                        "Start from the base branch",
                        Rc::new(|t: &Token| t.prefix == "from:"),
                    )),
                )
                .into_any_element(),
            );
        }
        if let (Some(_), Some(k)) = (&facts.merges_into, &facts.into_key) {
            reads.push(
                chip_x(
                    window,
                    Some(Icon::GitMerge),
                    format!("into {k}"),
                    false,
                    Some(untoken(
                        "Merge into the base branch",
                        Rc::new(|t: &Token| t.prefix == "into:"),
                    )),
                )
                .into_any_element(),
            );
        }
        for id in &facts.depends_on {
            if let Some(t) = facts.dep_tasks.iter().find(|t| &t.id == id) {
                let key = facts.key(t);
                let k = key.clone();
                reads.push(
                    chip_x(
                        window,
                        Some(Icon::Link2),
                        format!("after {key}"),
                        false,
                        Some(untoken(
                            "Remove",
                            Rc::new(move |t: &Token| {
                                t.prefix == "#" && t.value.as_deref() == Some(k.as_str())
                            }),
                        )),
                    )
                    .into_any_element(),
                );
            }
        }

        // The legend: a click types the prefix at the caret.
        let legend_item = |id: String, code: String, what: String, prefix: String| {
            let this = this.clone();
            // As wide as Chromium makes "<code> <what>": GPUI rounds each text's width up, which wraps the row sooner.
            let w = huntaway_widgets::text::text_width(
                window,
                &code,
                theme::MONO,
                11.5,
                FontWeight::NORMAL,
            ) + huntaway_widgets::text::text_width(
                window,
                &format!(" {what}"),
                theme::SANS,
                11.5,
                FontWeight::NORMAL,
            );
            let text = format!("{code} {what}");
            let run = |len: usize, family: &'static str, color: gpui::Rgba| gpui::TextRun {
                len,
                font: gpui::font(family),
                color: color.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let runs = vec![
                run(code.len(), theme::MONO, theme::muted()),
                run(what.len() + 1, theme::SANS, theme::faint()),
            ];
            div()
                .id(SharedString::from(id))
                .flex_none()
                .w(w + px(0.001))
                // The `<button>`'s line: the mono `<code>` in it makes it 18.25px, not 11.5px's 17.25.
                .h(px(18.25))
                .whitespace_nowrap()
                .cursor_pointer()
                .child(huntaway_a11y::styled(StyledText::new(text).with_runs(runs)))
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |d, cx| {
                        d.input.update(cx, |i, cx| {
                            let text = i.text();
                            let caret = i.selection().head.min(text.len());
                            let space =
                                if caret > 0 && !text[..caret].ends_with(char::is_whitespace) {
                                    " "
                                } else {
                                    ""
                                };
                            i.replace(caret..caret, &format!("{space}{prefix}"), cx);
                            i.focus(window, cx);
                        });
                    });
                })
        };
        let mut legend: Vec<AnyElement> = facts
            .examples()
            .into_iter()
            .map(|(p, what, _, ex)| {
                legend_item(
                    format!("legend-{}", p.trim()),
                    format!("{p}{ex}"),
                    what.into(),
                    p.into(),
                )
                .into_any_element()
            })
            .collect();
        legend.push(
            legend_item(
                "legend-at".into(),
                "@".into(),
                "mentions a task".into(),
                "@".into(),
            )
            .into_any_element(),
        );

        let toggle =
            |id: &'static str, checked: bool, label: &'static str, set: fn(&mut NewTask, bool)| {
                let this = this.clone();
                Toggle::new(id, checked, huntaway_a11y::text(label)).on_change(move |v, _, cx| {
                    let _ = this.update(cx, |d, cx| {
                        set(d, v);
                        cx.notify();
                    });
                })
            };
        let show_worktree = facts.project.is_some()
            && facts.code_task
            && !facts.fanout
            && facts.start_from.is_none()
            && facts.merges_into.is_none();
        let ghost = |id: &'static str, ic: Icon, label: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .text_px(12.)
                .line_height(px(18.))
                .text_color(theme::faint())
                .cursor_pointer()
                .hover(|s| s.bg(white(0.05)).text_color(theme::fg()))
                .child(match ic {
                    Icon::Mic => icon(ic, 14., theme::faint()).into_any_element(),
                    Icon::Paperclip => icon(ic, 14., theme::faint()).into_any_element(),
                    _ => huntaway_widgets::agent::asana_mark(13.).into_any_element(),
                })
                .when(!label.is_empty(), |d| d.child(huntaway_a11y::text(label)))
        };
        let attach_click = {
            let this = this.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |d, cx| d.pick_files(cx));
            }
        };
        let label = if facts.many {
            if self.opts.start && facts.host_agents {
                format!("Create & start {}", facts.runs.len())
            } else {
                format!("Create {} {}s", facts.runs.len(), facts.noun)
            }
        } else if self.opts.start && facts.host_agents {
            if facts.deps && !facts.depends_on.is_empty() {
                "Create & queue".into()
            } else {
                "Create & start".into()
            }
        } else {
            format!("Create {}", facts.noun)
        };
        let set_projects = self.set_projects(&facts, cx);
        let also_in = self.also_in(&facts, cx);
        // Cleared once it can't be a set (a `from:`, a scratch task, no worktree), and of a project it can't take, so
        // taking that out again doesn't bring them back.
        if also_in.len() != self.also_in.len() {
            self.also_in = also_in.clone();
        }
        // A set's tasks, branch and pen are named after its title, so it needs one.
        let set_blocked = !also_in.is_empty() && self.set_title.read(cx).text().trim().is_empty();
        let also_open = !set_projects.is_empty() && (self.also_open || !also_in.is_empty());
        let also_group = (also_open && facts.project.is_some()).then(|| {
            let full = also_in.len() >= ALSO_IN_MAX;
            let picked: Vec<&HostItem<Project>> = set_projects
                .iter()
                .filter(|p| also_in.contains(&p.id))
                .collect();
            let here = facts.project.as_ref().map(|p| p.name.clone()).unwrap_or_default();
            let names = picked.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(", ");
            let pen_words = match &self.pen {
                Some(p) => format!("the {p} pen"),
                None => "a pen named after it".into(),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .px(px(10.))
                .py(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .mr(px(4.))
                                .text_px(12.)
                                .text_color(theme::muted())
                                .child(huntaway_a11y::text("Also in")),
                        )
                        .children(set_projects.iter().map(|p| {
                            let on = also_in.contains(&p.id);
                            let off = !on && full;
                            let title = if off {
                                format!("A set takes {ALSO_IN_MAX} other projects at most")
                            } else {
                                p.repo_path.clone()
                            };
                            let (this, id) = (this.clone(), p.id.clone());
                            div()
                                .id(SharedString::from(format!("also-{}", p.id)))
                                .child(huntaway_a11y::open(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                        .pressed(on)
                                        .disabled(off)
                                        .title(title.clone()),
                                ))
                                .tooltip(huntaway_widgets::tooltip::text(title))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .h(px(24.))
                                .max_w(px(224.))
                                .px(px(6.))
                                .rounded(px(6.))
                                .border_1()
                                .text_px(12.)
                                .map(|d| {
                                    if on {
                                        d.border_color(theme::alpha(theme::accent(), 0.5))
                                            .bg(theme::alpha(theme::accent(), 0.15))
                                            .text_color(theme::fg())
                                    } else {
                                        d.border_color(theme::line()).text_color(theme::muted())
                                    }
                                })
                                .when(off, |d| d.opacity(0.4))
                                .when(!off, |d| d.cursor_pointer())
                                .when(on, |d| d.child(icon(Icon::Check, 11., theme::accent())))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(theme::MONO)
                                        .text_px(11.)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(p.key.clone())),
                                )
                                .child(div().truncate().child(huntaway_a11y::text(p.name.clone())))
                                .on_click(move |_, _, cx| {
                                    let id = id.clone();
                                    let _ = this.update(cx, |d, cx| {
                                        if let Some(i) = d.also_in.iter().position(|x| *x == id) {
                                            d.also_in.remove(i);
                                        } else if d.also_in.len() < ALSO_IN_MAX {
                                            d.also_in.push(id);
                                        }
                                        cx.notify();
                                    });
                                })
                        })),
                )
                .when(!picked.is_empty(), |d| {
                    d.child(self.set_title.clone()).child(
                        div()
                            .text_px(12.)
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!(
                                "Makes a task in {here} and in {names}, with this title and description, all on one branch and in {pen_words}. This one leads: only its agent starts, and it works in all of their worktrees."
                            ))),
                    )
                })
                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Also in"))
        });
        let busy = self.busy || !self.uploading.is_empty();
        let has_content = has_content && !set_blocked;
        let submit_click = submit.clone();
        let cancel = close.clone();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .relative()
                    .child(self.input.clone())
                    .child(huntaway_editor::marks_a11y(&self.input)),
            )
            .when(!self.files.is_empty() || !self.uploading.is_empty() || self.attach_err.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div().flex().flex_wrap().gap(px(8.)).children(
                                self.files
                                    .iter()
                                    .map(|f| (f.name.clone(), false, crate::composer::draft::image(&facts.host_id, &f.id)))
                                    .chain(self.uploading.iter().map(|n| (n.clone(), true, None)))
                                    .map(|(name, pending, image)| {
                                        // A picture's thumbnail (`Thumb`), another file's chip.
                                        if let Some(image) = image {
                                            return div()
                                                .size(px(64.))
                                                .overflow_hidden()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(theme::line())
                                                .bg(theme::panel())
                                                .child(
                                                    gpui::img(image)
                                                        .size_full()
                                                        .object_fit(gpui::ObjectFit::Cover)
                                                        .a11y(
                                                            huntaway_a11y::Node::new(huntaway_a11y::Role::Img)
                                                                .attr("alt", name.clone()),
                                                        ),
                                                )
                                                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title(name))
                                                .into_any_element();
                                        }
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .h(px(32.))
                                            .max_w(px(220.))
                                            .px(px(8.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(theme::line())
                                            .bg(theme::panel())
                                            .text_px(12.)
                                            .line_height(px(18.))
                                            .text_color(theme::muted())
                                            .child(icon(
                                                if pending { Icon::Loader2 } else { Icon::FileText },
                                                13.,
                                                theme::muted(),
                                            ))
                                            .child(div().truncate().child(huntaway_a11y::text(name)))
                                            .into_any_element()
                                    }),
                            ),
                        )
                        .when_some(self.attach_err.clone(), |d, e| {
                            d.child(div().text_tw_xs().text_color(theme::tw::red_400()).child(e))
                        }),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .text_px(12.)
                    .line_height(px(18.))
                    .text_color(theme::faint())
                    .children(reads)
                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).name("Reads as")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(14.))
                    .gap_y(px(4.))
                    .text_px(11.5)
                    // The mono's taller line in Chromium's line box: 19px rows, not 17.25.
                    .line_height(px(19.))
                    .text_color(theme::faint())
                    .children(legend),
            )
            // HE-141: how many tasks it makes, and what it waits for (newTask/Notes.tsx).
            .when(facts.fanout, |d| {
                let worktree = facts.worktree(&self.opts);
                let text = facts.fanout_block.clone().unwrap_or_else(|| {
                    if facts.many {
                        format!(
                            "Makes {} {}s from this prompt, one with each model{}{}. Their cards say which is which.",
                            facts.runs.len(),
                            facts.noun,
                            if worktree { ", each in its own worktree" } else { "" },
                            match &facts.pending {
                                Some(p) => format!(", with {}", p.made.join(", ")),
                                None => ", so you can compare what they do".into(),
                            }
                        )
                    } else {
                        format!(
                            "Makes the {} left from this prompt, with {}{}. Their cards say which is which.",
                            facts.noun,
                            facts.pending.as_ref().map(|p| p.made.join(", ")).unwrap_or_default(),
                            if worktree { ", in its own worktree" } else { "" }
                        )
                    }
                });
                d.child(
                    div()
                        .text_px(12.)
                        .line_height(px(18.))
                        .text_color(if facts.fanout_block.is_some() { theme::tw::amber_300() } else { theme::muted() })
                        .child(huntaway_a11y::text(text)),
                )
            })
            .when_some(facts.models_block.clone(), |d, b| {
                let waiting = self.when_loaded.is_some();
                d.child(
                    div()
                        .text_px(12.)
                        .line_height(px(18.))
                        .text_color(if facts.models_loading { theme::muted() } else { theme::tw::amber_300() })
                        .child(huntaway_a11y::text(if waiting { format!("{b} It's created once they're in.") } else { b })),
                )
            })
            .when(facts.task_type == Some("scratch") && facts.project.is_some(), |d| {
                d.child(div().text_px(12.).line_height(px(18.)).text_color(theme::muted()).child(
                    huntaway_a11y::text("Its agent works in the task's own folder and reads the repository without changing it, and can look across the board and create and start tasks. There's no worktree, review or merge."),
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(20.))
                    .gap_y(px(12.))
                    .pt(px(4.))
                    .when(show_worktree, |d| {
                        d.child(toggle("own-worktree", worktree, "Own git worktree", |d, v| d.opts.worktree = Some(v)))
                    })
                    .when(facts.host_agents, |d| {
                        d.child(toggle("start-now", self.opts.start, "Start agent now", |d, v| d.opts.start = v))
                    })
                    // HE-120: a task in other projects too, as a set across repositories.
                    .when(!set_projects.is_empty(), |d| {
                        d.child(toggle("also-in", also_open, "Also in other projects", |d, v| {
                            d.also_open = v;
                            if !v {
                                d.also_in.clear();
                            }
                        }))
                    })
                    .child(
                        div()
                            // `-my-1`; on a line of its own (a phone), Chromium gives it its whole 28px line under the toggles.
                            .mt(px(if narrow { 0. } else { -4. }))
                            .mb(px(if narrow { 0. } else { -4. }))
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when(facts.linking, |d| {
                                let this = this.clone();
                                d.child(
                                    ghost("link-asana", Icon::X, "Link Asana task")
                                        .tooltip(huntaway_widgets::tooltip::text("Link the Asana task this is for"))
                                        .on_click(move |_, window, cx| {
                                            this.update(cx, |d, cx| d.pick_asana(window, cx)).ok();
                                        })
                                        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title("Link the Asana task this is for")),
                                )
                            })
                            .child(ghost("dictate", Icon::Mic, "").w(px(28.)).px(px(0.)))
                            .child(ghost("attach", Icon::Paperclip, "Attach files").on_click(attach_click))
                            // The form's `<input type="file">` (hidden in React's, nothing here): files given to it
                            // in the page are attached as picked ones are.
                            .child(div().size_0().a11y({
                                let this = this.clone();
                                huntaway_a11y::Node::new(huntaway_a11y::Role::FileInput).handler(
                                    move |request, _, cx| {
                                        if let huntaway_a11y::Request::File { name, data } = request {
                                            let file = PickedFile {
                                                name: name.clone(),
                                                data: data.clone(),
                                            };
                                            let _ = this.update(cx, |d, cx| d.attach(vec![file], cx));
                                        }
                                    },
                                )
                            })),
                    ),
            )
            .when(facts.linking && !self.links.is_empty(), |d| {
                let this = this.clone();
                d.child(crate::asana::link_list(
                    &self.links,
                    true,
                    Rc::new(move |i, _, cx| {
                        this.update(cx, |d, cx| {
                            if i < d.links.len() {
                                d.links.remove(i);
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
                ))
            })
            .children(also_group);
        // Its buttons stay at its foot (`ModalFooter`, sticky): a dialog taller than the window scrolls under them.
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when_some(self.err.clone(), |d, e| {
                d.child(
                    div()
                        .text_tw_xs()
                        .text_color(theme::tw::red_400())
                        .child(huntaway_a11y::text(e)),
                )
            })
            .child(
                div()
                    .mx(px(-16.))
                    .px(px(16.))
                    .pt(px(16.))
                    .border_t_1()
                    .border_color(theme::line())
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .mr_auto()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(12.))
                            .child(toggle(
                                "add-another",
                                self.opts.add_another,
                                "Add another",
                                |d, v| {
                                    d.opts.add_another = v;
                                    if let Some(s) = &d.store {
                                        s.set_raw(ADD_ANOTHER_KEY, Some(if v { "1" } else { "0" }));
                                    }
                                },
                            ))
                            .when_some(self.created.clone(), |d, (key, title)| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_tw_xs()
                                        .text_color(theme::muted())
                                        .id("created")
                                        .tooltip(huntaway_widgets::tooltip::text(title))
                                        .child(huntaway_a11y::text(format!("Created {key}"))),
                                )
                            }),
                    )
                    .child(
                        Button::new("cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(move |_, w, cx| cancel(w, cx)),
                    )
                    .child(
                        Button::new("create")
                            .primary()
                            .a11y_attr("type", "submit")
                            .disabled(busy || !has_content || facts.submit_block.is_some())
                            // Faded by hand while disabled: GPUI's opacity doesn't reach the text on the web.
                            .child(
                                huntaway_widgets::text::sized_text(
                                    window,
                                    label,
                                    theme::SANS,
                                    13.,
                                    FontWeight::NORMAL,
                                )
                                .when(busy || !has_content || facts.submit_block.is_some(), |d| {
                                    d.text_color(gpui::white().opacity(0.5))
                                }),
                            )
                            // The keys, but on a touch screen (`touch:hidden`).
                            .when(!huntaway_widgets::touch(), |b| {
                                b.child(
                                    div()
                                        .text_px(11.)
                                        .line_height(px(16.5))
                                        .text_color(
                                            gpui::white().opacity(if busy || !has_content {
                                                0.3
                                            } else {
                                                0.6
                                            }),
                                        )
                                        .child(submit_keys()),
                                )
                            })
                            .on_click(move |_, w, cx| submit_click(w, cx)),
                    ),
            );

        // Chromium's line of 14px text, which places it in the header's row.
        let title = div()
            .line_height(px(21.))
            .child(huntaway_a11y::styled(title));
        Modal::new("new-task", title, close)
            .max_width(576.)
            .footer(footer, 12.)
            .keep_on_backdrop(has_content)
            .on_submit(submit)
            .child(body)
            .into_any_element()
    }
}

/// The ids of the profile's board's tasks a new task's `#` can name, for tests.
pub fn dep_keys(board: &Board, profile: &str) -> HashSet<String> {
    let f = Facts::new(board, profile, None, "");
    f.dep_tasks.iter().map(|t| f.key(t)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extras::Extras;

    fn demo() -> Board {
        let demo: Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
        Extras::board_of_snapshot(&demo["snapshot"])
    }

    #[test]
    fn a_plain_task_is_created_as_the_react_dialog_creates_it() {
        let board = demo();
        let f = Facts::new(&board, "Default", None, "Fix the login page");
        let opts = Options {
            status: Status::Todo,
            worktree: None,
            start: false,
            add_another: false,
        };
        let p = f.payload(&opts, &f.runs[0], &[], None, &[]);
        let project = f.project.as_ref().unwrap();
        assert_eq!(
            p,
            json!({"task": {
                "description": "Fix the login page",
                "start": false,
                "status": "todo",
                "project_id": project.id,
                "use_worktree": project.use_worktrees && project.is_git,
            }})
        );
        assert_eq!(f.noun, "task");
    }

    #[test]
    fn tokens_set_options_and_leave_the_text() {
        let board = demo();
        let any = dep_keys(&board, "Default").into_iter().next().unwrap();
        let f = Facts::new(
            &board,
            "Default",
            None,
            &format!("/plan Fix it !opus ^high #{any}"),
        );
        assert_eq!(f.text, "Fix it");
        assert_eq!(f.labels, ["plan"]);
        assert_eq!(f.named, ["opus"]);
        assert_eq!(f.effort.as_deref(), Some("high"));
        assert_eq!(f.depends_on.len(), 1);
        let p = f.payload(
            &Options {
                status: Status::Backlog,
                worktree: Some(true),
                start: false,
                add_another: false,
            },
            &f.runs[0],
            &[Attached {
                id: "a".into(),
                name: "n.txt".into(),
                path: "/d/attachments/a/n.txt".into(),
            }],
            None,
            &[],
        );
        assert_eq!(p["task"]["labels"], json!(["plan"]));
        assert_eq!(
            p["task"]["description"],
            json!("Fix it\n\nAttached files:\n- /d/attachments/a/n.txt")
        );
        assert_eq!(p["task"]["model"], json!("opus"));
        assert_eq!(p["task"]["effort"], json!("high"));
        assert_eq!(p["task"]["status"], json!("backlog"));
        assert_eq!(p["task"]["depends_on"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn offers_the_tokens_values_and_the_at_list() {
        let board = demo();
        let o = Offer {
            facts: Some(Rc::new(Facts::new(&board, "Default", None, "/"))),
            refs: ref_items(&board, "Default"),
        };
        assert!(offer(&o, "Fix it /", 8).is_some());
        let c = offer(&o, "/", 1).unwrap();
        assert_eq!(c.title.as_deref(), Some("TYPE, LABEL OR COMMAND"));
        assert_eq!(c.items[0].code.as_ref(), "/task");
        assert_eq!(c.items[0].insert, "/task ");
        let at = offer(&o, "see @DEM", 8).unwrap();
        assert_eq!(at.range, 4..8);
        assert!(at.items.iter().any(|i| i.code.as_ref() == "DEMO"));
    }
}
