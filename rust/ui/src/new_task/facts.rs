//! What the description and where it goes make of a new task (newTask/useWhere.tsx, useAgentChoice.ts and
//! useTokens.ts): its project, its type and labels, the tasks it waits for, what its worktree starts from, the harnesses
//! it runs with and its effort, and the text its agent is given without its tokens. Pure, worked out on each change.

use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::{Agent, Project, Status as WireStatus, TaskKind, TaskType};
use serde_json::{Map, Value, json};

use super::blocks::{self, Asked};
use super::{
    Attached, Branch, ConfigModels, DEFAULT_WORD, GROUP_WORD, Known, LABELS, NONE_WORD, Options,
    Origin, Pending, as_effort, group_target, scratch_target, with_attachments,
};
use crate::extras::task_projects;
use crate::settings::parts::{can_run_agents, default_agent_host};
use crate::stacks::{T, is_merged};
use crate::tokens::{
    self, STYLE_PREFIX, Token, all_values, find_tokens, last_value, resolve_tokens, strip_tokens,
};

/// What the description and where it goes make of the task (`useWhere`, `useAgentChoice`, `useTokens`).
pub struct Facts {
    /// The `in:` it goes by (what the text last settled on, while one is being typed).
    pub at: Option<String>,
    /// The project it's in, if it's in one; the one it would be in otherwise (`project`), which a group task's host and
    /// profile are from; and the projects `in:` can name (with their words).
    pub project: Option<HostItem<Project>>,
    pub place: Option<HostItem<Project>>,
    pub place_names: Vec<String>,
    /// Each one's host's name, where the board has several.
    pub place_hosts: Vec<Option<String>>,
    pub projects: Vec<HostItem<Project>>,
    /// A scratch task in no project.
    pub no_project: bool,
    pub scratch_profile: Option<String>,
    /// What stands for where it goes in the keys of what's remembered there (`prefId`).
    pub pref_id: String,
    /// Its host's name, and how many hosts the board has.
    pub host_name: String,
    pub hosts: usize,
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
    /// A `from:` is typed or being typed, which asks for the project's branches.
    pub from_typed: bool,
    pub branches: Vec<Branch>,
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
    /// Some `!` names a harness (the default model's too).
    pub named_any: bool,
    /// The model last picked, which it runs with where no `!` names one ("" for the default).
    pub model: String,
    pub inherited: Option<String>,
    /// HE-141: the harnesses `!` names (layout/harnesses.ts), the configs' models as discovered, and those it makes a
    /// task with each of (`runs`); several, or what's left of a set (`pending`), make a fan-out.
    pub harness_configs: Vec<crate::harnesses::HarnessConfig>,
    pub vocab: Vec<crate::harnesses::HarnessWord>,
    /// Those of them typed in full (`!claude-opus-5-5`), which aren't offered.
    pub specific: Vec<String>,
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
    /// The output style it has without one, and whose: the project's or the profile's.
    pub inherited_style: Option<(String, &'static str)>,
    pub host_agents: bool,
    pub linking: bool,
    pub host_id: String,
    pub profile_id: String,
}

/// Whether `word` is the key of a task of the project `key`, in any case (`HE-12`).
fn is_task_key(word: &str, key: &str) -> bool {
    word.get(..key.len())
        .is_some_and(|k| k.eq_ignore_ascii_case(key))
        && word[key.len()..]
            .strip_prefix('-')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn str_of<S: serde::Serialize>(v: &S) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The profile (its host and id) a scratch task in no project goes to (`scratchHost`): on the board's own host if it
/// runs agents, else the host picked for them in Settings, else the default one, else the first that has the profile.
pub fn scratch_profile(board: &Board, profile: &str) -> Option<(String, String)> {
    let hosts = &board.hosts;
    let local = hosts.iter().find(|h| h.local);
    let picked = local
        .and_then(|h| board.host_settings.get(&h.id))
        .and_then(|s| s.scratch_host.clone());
    let usable = || hosts.iter().filter(|h| can_run_agents(h));
    local
        .filter(|h| can_run_agents(h))
        .map(|h| h.id.clone())
        .into_iter()
        .chain(
            usable()
                .map(|h| h.id.clone())
                .filter(|id| picked.as_ref().is_some_and(|p| *p == *id)),
        )
        .chain(default_agent_host(board))
        .chain(usable().map(|h| h.id.clone()))
        .find_map(|h| {
            board
                .profiles
                .iter()
                .find(|p| *p.host_id == *h && p.name == profile)
                .map(|p| (p.host_id.to_string(), p.id.clone()))
        })
}

/// The projects a new task can go in from `origin` (TaskBoard's `choices`): the project's board's own, the group's, or
/// the profile's on connected hosts.
pub(super) fn choices(board: &Board, profile: &str, origin: &Origin) -> Vec<HostItem<Project>> {
    match (&origin.board_project, &origin.group) {
        (Some(p), _) => vec![p.clone()],
        (None, Some((host, name))) => board
            .projects
            .iter()
            .filter(|p| *p.host_id == **host && p.group_name.as_deref() == Some(name.as_str()))
            .cloned()
            .collect(),
        (None, None) => task_projects(board, profile),
    }
}

/// Where a scratch task in no project goes from `origin`, if it's offered there: on a profile's board only.
pub(super) fn scratch_of(
    board: &Board,
    profile: &str,
    origin: &Origin,
) -> Option<(String, String)> {
    (origin.board_project.is_none() && origin.group.is_none())
        .then(|| scratch_profile(board, profile))
        .flatten()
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
            base: base.map(|p| p.id.clone()),
            ..Origin::default()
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
        let picks = &known.picks;
        let all_projects = choices(board, profile, origin);
        // A group task goes on its first project's host and profile.
        let group = origin
            .group
            .as_ref()
            .filter(|_| !all_projects.is_empty())
            .map(|(_, name)| name.as_str());
        let scratch = scratch_of(board, profile, origin);
        // `in:` names the projects when there's a choice (TaskBoard's `projects`).
        let projects: Vec<HostItem<Project>> =
            if all_projects.len() > 1 || group.is_some() || scratch.is_some() {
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
                    profile: board
                        .profiles
                        .iter()
                        .find(|x| x.host_id == p.host_id && x.id == p.profile_id)
                        .map_or(p.profile_id.clone(), |x| x.name.clone()),
                })
                .collect::<Vec<_>>(),
            &[GROUP_WORD, NONE_WORD],
        );
        let mut at_vocab = place_names.clone();
        // The group task, on a group's board (`in:group`).
        if group.is_some() {
            at_vocab.push(GROUP_WORD.into());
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
        let mut as_group = at.as_deref() == Some(GROUP_WORD);
        if at.is_none() {
            // Without an `in:`, where the dialog starts; a scratch task starts out in no project where that's
            // offered, and another type in no project, or a scratch task in a group, goes in the project.
            no_project = origin.no_project;
            as_group = origin.as_group && group.is_some();
            let asked = type_asked.as_deref();
            let asks_scratch = asked == Some("scratch");
            if asks_scratch && scratch.is_some() && !no_project {
                (no_project, as_group) = (true, false);
            } else if asked.is_some() && no_project && !asks_scratch && project.is_some() {
                no_project = false;
            } else if asks_scratch && as_group {
                as_group = false;
            }
        }
        let no_project = scratch.is_some() && (no_project || project.is_none());
        let as_group = as_group && !no_project && group.is_some();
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
        // Where it goes: the project's host and profile, or the scratch task's in no project.
        let (host_id, profile_id) = match (&scratch, &project) {
            (Some((h, p)), _) if no_project => (h.clone(), p.clone()),
            (_, Some(p)) => (p.host_id.to_string(), p.profile_id.clone()),
            _ => (String::new(), String::new()),
        };
        let pref_id = match (&scratch, group) {
            (Some(s), _) if no_project => scratch_target(s),
            (_, Some(g)) if as_group => group_target(&host_id, g),
            _ => project.as_ref().map_or(String::new(), |p| p.id.clone()),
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
        // Not a scratch task, nor one that only writes documents (`documentsOnly`).
        let code_like = |t: &T| {
            (t.use_worktree || t.branch.is_some())
                && t.task_type != Some(TaskType::Scratch)
                && (t.task_type == Some(TaskType::Assistant) || t.work_dir.is_none())
        };
        let from_tasks: Vec<T> = dep_tasks.iter().filter(|t| code_like(t)).cloned().collect();
        let into_tasks: Vec<T> = from_tasks
            .iter()
            .filter(|t| t.status != WireStatus::Done)
            .cloned()
            .collect();
        let key_like = |w: &str| is_task_key(w, &dep_key);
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
        let from_typed = deps
            && (found.iter().any(|t| t.prefix == "from:")
                || typing.is_some_and(|at| text[at..].starts_with("from:")));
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
        let config = configs
            .iter()
            .find(|c| c.id == picks.config)
            .or(configs.first());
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
        let mut specific: Vec<String> = vec![];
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
                    specific.push(w.clone());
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
            // The model last picked there: not Claude's, for a config that lists its own and doesn't have it.
            let own = config.is_some_and(|c| hn::lists_models(c.agent));
            let model = if own {
                hn::own_model_pick(&picks.model, models_of(&config_id))
            } else {
                &picks.model
            };
            vec![Harness {
                config: config_id.clone(),
                model: model.to_owned(),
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
        // What it runs with on its default model, for what's offered and shown.
        let inherited = run_inherits(&Harness {
            config: config_id.clone(),
            model: String::new(),
        });
        let style_ok = runs
            .iter()
            .any(|h| agent_of(&h.config) == Some(Agent::Claude));
        // The style it has without one: its project's, else its profile's.
        let named_style = |s: Option<&String>, from: &'static str| {
            s.map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .map(|s| (s, from))
        };
        let inherited_style = named_style(
            in_project
                .as_ref()
                .and_then(|p| p.output_style.as_ref()?.as_ref()),
            "project",
        )
        .or_else(|| {
            named_style(
                profile_obj.and_then(|p| p.default_output_style.as_ref()?.as_ref()),
                "profile",
            )
        });
        let style_words: Vec<String> = if style_ok {
            let known: Vec<String> = huntaway_shared::output_styles::BUILT_IN_OUTPUT_STYLES
                .iter()
                .map(|s| s.name.to_string())
                .chain(inherited_style.iter().map(|s| s.0.clone()))
                .collect();
            tokens::style_vocab(&found, &known)
        } else {
            vec![]
        };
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
        let effort = last_value(&tokens, "^").map_or(picks.effort.clone(), |e| as_effort(&e));
        let effort = Some(effort).filter(|e| !e.is_empty());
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

        let worktree_wanted = in_project.as_ref().is_some_and(|_| code_task);
        let fanout_block = blocks::fanout(
            fanout,
            as_group && labels.is_empty(),
            in_project.as_ref().filter(|_| worktree_wanted),
        );
        let (models_loading, models_block) = blocks::models(&Asked {
            tokens: &tokens,
            effort: effort.as_deref(),
            runs: &runs,
            vocab: &hvocab,
            configs: &configs_named,
            config: &config_id,
            discovered,
        });
        let submit_block = fanout_block.clone().or(if models_loading {
            None
        } else {
            models_block.clone()
        });
        Facts {
            at,
            project: in_project.clone(),
            place: project,
            pref_id,
            host_name: host.map_or(String::new(), |h| h.name.clone()),
            hosts: board.hosts.len(),
            place_hosts: projects
                .iter()
                .map(|p| (board.hosts.len() > 1).then(|| host_name(&p.host_id)))
                .collect(),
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
            from_typed,
            branches: known.branches.clone(),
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
            named_any: !named_runs.is_empty(),
            model: picks.model.clone(),
            inherited,
            harness_configs,
            vocab: hvocab,
            specific,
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
            inherited_style,
            host_agents: host.is_some_and(|h| can_run_agents(h)),
            linking: profile_obj.is_none_or(|p| p.asana_enabled),
            host_id,
            profile_id,
        }
    }

    pub(super) fn key(&self, t: &T) -> String {
        format!("{}-{}", self.dep_key, t.number)
    }
}

impl Facts {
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

#[cfg(test)]
mod tests {
    use super::is_task_key;

    #[test]
    fn a_task_key_is_the_projects_key_and_a_number() {
        assert!(is_task_key("HE-12", "HE"));
        assert!(is_task_key("ké-1", "Ké"));
        for not in [
            "he-",
            "he",
            "h",
            "he-1a",
            "main",
            "",
            // The Kelvin sign, which is a `k` in lower case and three bytes long.
            "\u{212a}E-1",
            "\u{212a}",
            "hé-1",
        ] {
            assert!(!is_task_key(not, "HE"), "{not}");
            assert!(!is_task_key(not, "KE"), "{not}");
        }
    }
}
