//! The new task dialog (layout/NewTaskModal.tsx and newTask/): its description, whose tokens set its options
//! ([`crate::tokens`]: `/plan`, `in:IA`, `!opus`, `^high`, `#IA-2`, `from:`, `into:`, `/output-style`), with their
//! completion list and the `@` list of projects and tasks; the "Reads as" row of what it makes of them; the legend of
//! the prefixes; the toggles, the Asana tasks it's for, dictation, the files attached (picked, pasted or dropped,
//! uploaded to the host as they come) and the other projects a set is made in; and Create, which calls `tasks.create`
//! as the React dialog does, a task for each model named.
//!
//! What's kept between dialogs is under the React dialog's own `localStorage` keys (newTask/draft.ts): the draft where
//! the dialog starts, where the last task went, the model, effort, config and "Start agent now" last picked there, and
//! "Add another".
//!
//! - [`facts`]: what the text and where it goes make of the task (`useWhere`, `useAgentChoice`, `useTokens`), pure.
//! - `blocks`: what stops it being created, and the models it waits for (blocks.ts).
//! - `offer`: what's offered as a token is typed, the legend's examples and the placeholder (`useCompletion`).
//! - `dialog`: the dialog's state, its draft, its files and creating it (`useDraft`, `useOptions`, `useSubmit`).
//! - `view`, `reads`, `files`, `notes`: how it's drawn.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Entity};
use huntaway_client::board::HostItem;
use huntaway_client::storage::Store;
use huntaway_protocol::domain::Project;
use huntaway_widgets::{Icon, Status};
use serde_json::Value;

use crate::extras::Extras;
use crate::tokens::STYLE_PREFIX;

mod blocks;
mod dialog;
mod facts;
mod files;
mod notes;
mod offer;
mod reads;
#[cfg(test)]
mod tests;
mod view;

pub use dialog::{ALSO_IN_MAX, NewTask};
pub use facts::{Facts, scratch_profile};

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

/// What the two types are, as their chips say.
const TASK_HINT: &str = "Its agent works on the code";
const SCRATCH_HINT: &str = "Its agent works in its own folder, with no worktree, on whatever you ask: in a project it reads the repository, in no project it has none";

/// What the list of a prefix's tokens is named (Editor.tsx's listbox `aria-label`, TOKEN_HELP's `what`).
fn token_what(prefix: &str) -> &'static str {
    TOKEN_HELP
        .iter()
        .find(|(p, _, _)| *p == prefix)
        .map_or("", |(_, what, _)| what)
}

/// What leaves a model or effort to the project, profile and host.
const DEFAULT_WORD: &str = "default";
/// What `in:` takes besides project keys: a group task, and a scratch task in no project.
const GROUP_WORD: &str = "group";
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
    /// What it says when pointed at.
    pub hint: Option<String>,
}

impl Suggestion {
    fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            hint: None,
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

/// A file attached: uploaded to the host.
pub use huntaway_client::storage::AttachmentRef as Attached;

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

/// What the dialog knows besides the board and the text: the configs' models as read, what's left of a set, what was
/// last picked and the project's branches.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub discovered: ConfigModels,
    pub pending: Option<Pending>,
    /// What was last picked where it goes.
    pub picks: Picks,
    /// The project's branches, once a `from:` has asked for them.
    pub branches: Vec<Branch>,
}

/// A set of tasks from one prompt that only some of were made (`PendingFanout`): what the rest are made with.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pending {
    pub id: Option<String>,
    pub made: Vec<String>,
    pub efforts: Vec<String>,
}

/// Where the last task went (`PROJECT_KEY`): a project's id, [`group_target`] or [`scratch_target`].
const PROJECT_KEY: &str = "ia.newTask.project";
/// Add another, remembered between dialogs.
const ADD_ANOTHER_KEY: &str = "ia.newTask.addAnother";

/// The key a dialog starting at `pref` keeps its draft under (`draftKey`).
fn draft_key(pref: &str) -> String {
    format!("ia.newTask.draft.{pref}")
}

/// "Start agent now", and the model, effort and config last picked, for a task at `pref`.
fn start_key(pref: &str) -> String {
    format!("ia.startAgent.{pref}")
}
fn model_key(pref: &str) -> String {
    format!("ia.newTask.model.{pref}")
}
fn effort_key(pref: &str) -> String {
    format!("ia.newTask.effort.{pref}")
}
fn config_key(pref: &str) -> String {
    format!("ia.newTask.claudeConfig.{pref}")
}

/// Stands in for a project's id in those keys for a group's group tasks (`groupTarget`).
fn group_target(host: &str, group: &str) -> String {
    format!("group:{host}:{group}")
}
/// And for a profile's scratch tasks (`scratchTarget`).
fn scratch_target((host, profile): &(String, String)) -> String {
    format!("scratch:{host}:{profile}")
}

/// An effort as kept or typed: one of the efforts, or "" (the default) for anything else (`asEffort`).
fn as_effort(v: &str) -> String {
    let known = huntaway_protocol::domain::Effort::ALL
        .iter()
        .any(|e| e.as_str() == v);
    if known { v.to_owned() } else { String::new() }
}

/// A kept draft (`loadDraft`): its text, its files, the Asana tasks it's for and what's left of a set.
struct Draft {
    text: String,
    files: Vec<Attached>,
    links: Vec<huntaway_protocol::contracts::ExternalLink>,
    pending: Option<Pending>,
}

/// A draft's text from before HA-303 with its `@` tokens (where it goes) as `in:` ones, outside code
/// (`upgradeDescription`).
fn upgrade_description(text: &str) -> String {
    let code = crate::tokens::code_ranges(text);
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut before: Option<char> = None;
    for (at, c) in text.char_indices() {
        // A word (`[\w.-]*\w`) after it, which something that isn't a path's, a mention's or a link's follows.
        let token =
            c == '@' && before.is_none_or(char::is_whitespace) && {
                let run: Vec<char> = text[at + 1..]
                    .chars()
                    .take_while(|c| word(*c) || matches!(c, '.' | '-'))
                    .collect();
                let after = text[at + 1 + run.len()..].chars().next();
                (1..=run.len()).any(|n| {
                    word(run[n - 1])
                        && !run.get(n).copied().or(after).is_some_and(|c| {
                            word(c) || matches!(c, '/' | '@' | '#' | '^' | '[' | '-')
                        })
                })
            };
        if token && !code.iter().any(|&(s, e)| at >= s && at < e) {
            out.push_str("in:");
        } else {
            out.push(c);
        }
        before = Some(c);
    }
    out
}

fn load_draft(json: &str) -> Option<Draft> {
    let v: Value = huntaway_protocol::json_text::from_str(json).ok()?;
    let text = v["description"].as_str()?;
    // 2 since HA-303, which moved where it goes from `@IA` to `in:IA`.
    let text = if v["v"].as_f64() == Some(2.) {
        text.to_string()
    } else {
        upgrade_description(text)
    };
    let files = v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| serde_json::from_value(f.clone()).ok())
        .collect();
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
    /// A group's board (its host and name), which offers its projects and the group task.
    pub group: Option<(String, String)>,
}

/// Where the dialog was opened and where a task goes without an `in:` (`useOrigin`'s `base`): a project's board
/// offers that project alone; a group's its projects (`in:`) and the group task; a profile's its projects and a scratch
/// task in no project.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    /// The project's board it was opened on.
    pub board_project: Option<HostItem<Project>>,
    /// The group (its host and name) whose board it was opened on.
    pub group: Option<(String, String)>,
    /// Where it goes without an `in:`: a project (by id), no project or the group task.
    pub base: Option<String>,
    pub no_project: bool,
    pub as_group: bool,
}

/// The dialog's toggles.
#[derive(Clone, Debug)]
pub struct Options {
    pub status: Status,
    pub worktree: Option<bool>,
    pub start: bool,
    pub add_another: bool,
}

/// What was last picked for a task where it goes (`useAgentChoice`), which tokens override: "" is the default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picks {
    pub model: String,
    pub effort: String,
    pub config: String,
}

impl Picks {
    /// Those kept for `pref`, and whether "Start agent now" is on there.
    fn load(store: Option<&Store>, pref: &str) -> (Picks, bool) {
        let raw = |k: String| store.and_then(|s| s.raw(&k)).unwrap_or_default();
        (
            Picks {
                model: raw(model_key(pref)),
                effort: as_effort(&raw(effort_key(pref))),
                config: raw(config_key(pref)),
            },
            raw(start_key(pref)) == "1",
        )
    }
}

/// A branch of the project (`projects.branches`), which `from:` offers.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
}
