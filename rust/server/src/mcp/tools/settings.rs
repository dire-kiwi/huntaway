//! The settings server's tools: the host's, the profiles' and the projects' settings, for the profile's assistant alone.
//! What can hurt is asked about first.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::projects::{project_json, settings_json};
use super::reach::Reach;
use super::{asker, given, look};
use crate::agents::claude::launch::SETTINGS_SERVER;
use crate::agents::tools as agent_tools;
use crate::agents::{access::tool_of, approvals};
use crate::app::App;
use crate::contract::types::*;
use crate::mcp::calls::ask_rule;
use crate::mcp::{Caller, Told, Tool, missing, no};
use crate::permissions::changes::{self, Change, Creation};
use crate::platform::text::some;
use crate::profiles;
use crate::projects::repo;
use crate::prompts::project_defaults::{DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START};
use crate::settings::host;

const ASSISTANT_ONLY: &str = "The settings MCP server is only available to the profile's assistant. Ask the assistant for any Huntaway config changes.";
const RISKY_HOST: [&str; 5] = ["default_permission_mode", "terminal_tools", "public_url", "socks_proxy", "role"];
const RISKY_PROFILE: [&str; 7] =
    ["agent_access", "github_account", "claude_config_ids", "assistant_host", "assistant_config_id", "threads_config_id", "clone_dir"];

/// Fields of a change, as they are given: a text that is empty takes the setting away.
#[derive(Default)]
struct Patch(Map<String, Value>);
impl Patch {
    fn put(&mut self, name: &str, value: Value) {
        self.0.insert(name.to_owned(), value);
    }
    /// As it is given.
    fn copy(&mut self, args: &Value, names: &[&str]) {
        for name in names {
            if let Some(value) = args.get(name) {
                self.put(name, value.clone());
            }
        }
    }
    /// A text, or none when it is blank.
    fn clear(&mut self, args: &Value, names: &[&str]) {
        for name in names {
            if let Some(value) = args.get(name) {
                self.put(name, value.as_str().and_then(some).into());
            }
        }
    }
    /// A text that has to say something.
    fn needed(&mut self, args: &Value, names: &[&str]) -> Told<()> {
        for name in names {
            let Some(value) = args.get(name) else { continue };
            if value.as_str().is_none_or(|v| v.trim().is_empty()) {
                return Err(no(format!("{name} can't be blank")));
            }
            self.put(name, value.clone());
        }
        Ok(())
    }
    /// Reviewers or summarizers: null for none of its own.
    fn reviewers(&mut self, args: &Value, name: &str) {
        if let Some(given) = args.get(name) {
            self.put(name, given.as_array().into_iter().flatten().map(reviewer).collect());
        }
    }
    fn read<T: DeserializeOwned>(&self) -> Told<T> {
        if self.0.is_empty() {
            return Err(no("nothing to change"));
        }
        serde_json::from_value(Value::Object(self.0.clone())).map_err(|e| no(e.to_string()))
    }
}
fn reviewer(given: &Value) -> Value {
    let mut r = given.clone();
    for name in ["claude_config_id", "model", "effort"] {
        r[name] = r[name].clone();
    }
    r
}

/// Asks the user to approve a change: it is on the call's card, with why.
async fn approve(app: &App, caller: &Caller, tool: &str, mut input: Value, args: &Value) -> Told<()> {
    if let Some(reason) = args["reason"].as_str().and_then(some) {
        input["reason"] = reason.into();
    }
    ask_rule(app, caller, &tool_of(SETTINGS_SERVER, tool), &input, None).await
}
/// The same when a change has a field that can hurt.
async fn approve_risky(app: &App, caller: &Caller, tool: &str, patch: &Patch, risky: &[&str], mut input: Value, args: &Value) -> Told<()> {
    let fields: Vec<&String> = patch.0.keys().filter(|k| risky.contains(&k.as_str())).collect();
    if fields.is_empty() {
        return Ok(());
    }
    (input["changes"], input["risky_fields"]) = (patch.0.clone().into(), json!(fields));
    approve(app, caller, tool, input, args).await
}

fn profile(app: &App, caller: &Caller, name: Option<&str>) -> Told<Profile> {
    look(app, |c| {
        let reach = Reach::of(c, app, caller);
        let found = match name {
            None => reach.boards()?.into_iter().find(|p| caller.is_own(p)),
            Some("all") => None,
            Some(_) => reach.pick_boards(name)?.into_iter().next(),
        };
        found.ok_or_else(|| missing(name.map_or_else(|| "profile".into(), |n| format!("profile {n}"))))
    })
}
fn project(app: &App, caller: &Caller, args: &Value) -> Told<Project> {
    look(app, |c| Reach::of(c, app, caller).project(args["project_id"].as_str().unwrap_or_default(), given(args, "profile")))
}
/// The project whose skills and servers a call is about; none for the host's.
fn owner(app: &App, caller: &Caller, args: &Value) -> Told<Option<String>> {
    given(args, "project_id").map(|_| Ok(project(app, caller, args)?.id)).transpose()
}
fn json_of(value: &impl serde::Serialize) -> Told<Value> {
    serde_json::to_value(value).map_err(|e| no(e.to_string()))
}
fn settled(app: &App, p: &Project) -> Told<Value> {
    look(app, |c| {
        let board = profiles::get(c, &p.profile_id)?.ok_or_else(|| missing("profile"))?;
        Ok(settings_json(app, p, &board, None)?)
    })
}

fn host_settings(app: &App) -> Told<Value> {
    let about: Value = serde_json::from_str(EXPERIMENTS_TOLD).unwrap_or_default();
    Ok(json!({
        "settings": app.read(|t| host::get(t))?,
        "available_experiments": about,
        "default_prompts": {"start_prompt": DEFAULT_START, "review_prompt": DEFAULT_REVIEW, "merge_prompt": DEFAULT_MERGE},
        "agent_configs": profiles::configs::list(app)?,
    }))
}
async fn update_host(app: &App, caller: &Caller, tool: &str, args: &Value) -> Told<Value> {
    let mut patch = Patch::default();
    let texts = ["default_model", "public_url", "socks_proxy", "default_effort", "default_permission_mode", "image_generator", "scratch_host"];
    patch.clear(args, &texts);
    patch.copy(args, &["terminal_tools", "release_prereleases", "settings_sync", "role", "experiments"]);
    let named = |list: &str, id: &str| args[list].as_array().is_some_and(|l| l.iter().any(|e| e == id));
    if args["experiments"].is_null() && (args["enable_experiments"].is_array() || args["disable_experiments"].is_array()) {
        let now = app.read(|t| host::get(t))?.experiments.unwrap_or_default();
        let is_on = |id: &&&str| !named("disable_experiments", id) && (named("enable_experiments", id) || now.iter().any(|e| e == **id));
        patch.put("experiments", EXPERIMENTS.iter().filter(is_on).copied().collect());
    }
    let change: HostSettingsPatch = patch.read()?;
    approve_risky(app, caller, tool, &patch, &RISKY_HOST, json!({}), args).await?;
    json_of(&host::update(app, &change)?)
}

async fn update_profile(app: &App, caller: &Caller, tool: &str, args: &Value) -> Told<Value> {
    let target = profile(app, caller, given(args, "profile"))?;
    let mut patch = Patch::default();
    patch.needed(args, &["name"])?;
    let texts = ["default_model", "default_output_style", "github_account", "clone_dir", "tint", "assistant_host", "assistant_config_id", "threads_config_id"];
    patch.clear(args, &texts);
    patch.copy(
        args,
        &[
            "agent_access",
            "asana_enabled",
            "limit_wait",
            "limit_switch",
            "merge_approval",
            "require_pr_approval",
            "telemetry",
            "telemetry_titles",
            "claude_config_ids",
        ],
    );
    patch.reviewers(args, "reviewers");
    patch.reviewers(args, "summarizers");
    let change: ProfilePatch = patch.read()?;
    let whose = json!({"profile": {"id": target.id, "name": target.name}});
    approve_risky(app, caller, tool, &patch, &RISKY_PROFILE, whose, args).await?;
    json_of(&profiles::update(app, &target.id, &change).await?)
}

/// What `update_project` changes.
fn project_patch(args: &Value) -> Told<ProjectPatch> {
    let mut patch = Patch::default();
    patch.needed(args, &["name", "key", "repo_path"])?;
    patch.clear(args, &["base_branch", "model", "output_style", "github_account", "pr_preview_url", "permission_mode"]);
    patch.copy(
        args,
        &[
            "claude_config_ids",
            "start_prompt",
            "review_prompt",
            "merge_prompt",
            "setup_script",
            "teardown_script",
            "status_script",
            "group_name",
            "copy_files",
            "link_folders",
            "worktrees_root",
            "auto_review",
            "auto_summary",
            "use_workflows",
            "use_worktrees",
            "move_repo",
            "pull_requests",
            "done_when_merged",
            "archived",
            "watch_pull_requests",
            "merge_approval",
            "require_pr_approval",
            "review_rounds",
            "status_scripts",
        ],
    );
    patch.reviewers(args, "reviewers");
    patch.reviewers(args, "summarizers");
    if args.get("summarizers").is_none()
        && let Some(one) = args.get("summarizer")
    {
        patch.put("summarizers", if one.is_null() { json!([]) } else { json!([reviewer(one)]) });
    }
    for status in args["status_scripts"].as_object().into_iter().flat_map(Map::keys) {
        if Status::read(status).is_none() {
            let all: Vec<String> = Status::ALL.iter().map(|s| format!("\"{s}\"")).collect();
            return Err(no(format!("unknown status \"{status}\" in status_scripts; statuses are [{}]", all.join(", "))));
        }
    }
    patch.read()
}
fn reason(args: &Value) -> Option<String> {
    given(args, "reason").and_then(some)
}

fn list_projects(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    look(app, |c| {
        let mut out = vec![];
        for b in Reach::of(c, app, caller).pick_boards(given(args, "profile"))? {
            let all = repo::of_profile(c, &b.id)?;
            for p in all.iter().filter(|p| args["include_archived"] == true || p.archived_at.is_none()) {
                let mut told = project_json(app, p, &b);
                told["archived"] = p.archived_at.is_some().into();
                told["group_name"] = json!(p.group_name);
                told["model"] = json!(p.model);
                told["permission_mode"] = json!(p.permission_mode);
                out.push(told);
            }
        }
        Ok(out.into())
    })
}
async fn create_project(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let wanted = || {
        let board = profile(app, caller, given(args, "profile"))?;
        let repo_path = args["repo_path"].as_str().unwrap_or_default().to_owned();
        Ok(Creation { board, name: given(args, "name").map(str::to_owned), repo_path, reason: reason(args) })
    };
    let p = changes::create_project(app, asker(caller).as_ref(), wanted).await?;
    let board = app.read(|t| profiles::need(t, &p.profile_id))?;
    Ok(project_json(app, &p, &board))
}
async fn update_project(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let wanted = || {
        let patch = project_patch(args)?;
        let project = look(app, |c| Reach::of(c, app, caller).project_or_own(given(args, "project_id"), given(args, "profile")))?;
        Ok(Change { project, patch, reason: reason(args) })
    };
    settled(app, &changes::update_project(app, asker(caller).as_ref(), wanted).await?)
}

async fn set_switch(app: &App, caller: &Caller, tool: &str, args: &Value) -> Told<Value> {
    let scope: SwitchScope = json_read(&args["scope"])?;
    let named = given(args, "scope_id").ok_or_else(|| no("scope_id is required"))?;
    let scope_id = match scope {
        SwitchScope::Profile => profile(app, caller, Some(named))?.id,
        SwitchScope::Project => look(app, |c| Reach::of(c, app, caller).project(named, given(args, "profile")))?.id,
    };
    let (item, source, enabled) = (given(args, "item_id").and_then(some), given(args, "source_id").and_then(some), args["enabled"].as_bool());
    if enabled == Some(true)
        && let Some(id) = &item
        && let Some(server) = agent_tools::global(app)?.mcp_servers.into_iter().find(|s| s.id == *id)
    {
        let input = json!({"scope": scope, "scope_id": scope_id, "mcp_server": {"id": server.id, "name": server.name}, "enabled": true});
        approve(app, caller, tool, input, args).await?;
    }
    let switch = AgentToolSwitch { scope, scope_id: scope_id.clone(), item_id: item.clone(), source_id: source.clone(), enabled };
    agent_tools::set_switch(app, &switch)?;
    Ok(json!({"ok": true, "scope": scope, "scope_id": scope_id, "item_id": item, "source_id": source, "enabled": enabled}))
}
fn json_read<T: DeserializeOwned>(value: &Value) -> Told<T> {
    serde_json::from_value(value.clone()).map_err(|e| no(e.to_string()))
}

pub async fn run(app: &App, tool: &Tool, args: Value, caller: &Caller) -> Told<Value> {
    let name = tool.name.as_str();
    let (_, task) = caller.local(name)?;
    if task.kind != TaskKind::Task || task.task_type != Some(TaskType::Assistant) {
        return Err(no(ASSISTANT_ONLY));
    }
    if caller.mode == PermissionMode::Plan && !tool.planning {
        return Err(no(format!("{name} isn't available in plan mode: until the user approves your plan, you can only inspect settings.")));
    }
    let args = &args;
    let id = args["id"].as_str().unwrap_or_default();
    let removed = || json!({"ok": true, "removed": id});
    let mut some_of = Patch::default();
    match name {
        "get_host_settings" => host_settings(app),
        "update_host_settings" => update_host(app, caller, name, args).await,
        "list_profiles" => {
            let mut all = vec![];
            for p in look(app, |c| Ok(Reach::of(c, app, caller).boards()?))? {
                let mut told = json_of(&p)?;
                told["is_own"] = caller.is_own(&p).into();
                all.push(told);
            }
            Ok(all.into())
        }
        "update_profile" => update_profile(app, caller, name, args).await,
        "get_approval_rules" => json_of(&approvals::get(app, &profile(app, caller, given(args, "profile"))?.id)?),
        "set_approval_rules" => {
            let target = profile(app, caller, given(args, "profile"))?;
            some_of.copy(args, &["rules", "expiry_minutes", "reset"]);
            let update: ApprovalRulesUpdate = some_of.read()?;
            let input = json!({"profile": {"id": target.id, "name": target.name}, "update": some_of.0});
            approve(app, caller, name, input, args).await?;
            json_of(&approvals::set(app, &target.id, &update)?)
        }
        "list_projects" => list_projects(app, caller, args),
        "get_project" => settled(app, &project(app, caller, args)?),
        "update_project" => update_project(app, caller, args).await,
        "create_project" => create_project(app, caller, args).await,
        "get_agent_tools" => match owner(app, caller, args)? {
            None => json_of(&agent_tools::global(app)?),
            Some(project) => json_of(&agent_tools::project(app, &project)?),
        },
        "update_project_agent_tools" => {
            let project = project(app, caller, args)?.id;
            some_of.copy(args, &["disabled_skills", "disabled_mcp_servers"]);
            json_of(&agent_tools::update_project(app, &project, &some_of.read()?)?)
        }
        "set_agent_tool_switch" => set_switch(app, caller, name, args).await,
        "add_skill" | "update_skill" => {
            let owner = owner(app, caller, args)?;
            some_of.copy(args, &["content", "enabled"]);
            let input: SkillInput = some_of.read()?;
            let done = if name == "add_skill" {
                agent_tools::add_skill(app, owner.as_deref(), &input)
            } else {
                agent_tools::update_skill(app, owner.as_deref(), id, &input)
            };
            json_of(&done?)
        }
        "remove_skill" => {
            agent_tools::remove_skill(app, owner(app, caller, args)?.as_deref(), id)?;
            Ok(removed())
        }
        "add_mcp_server" | "update_mcp_server" | "remove_mcp_server" => {
            let owner = owner(app, caller, args)?;
            let mut asked = json!({"scope": owner.as_deref().unwrap_or("global")});
            if name != "add_mcp_server" {
                asked["id"] = id.into();
            }
            if name == "remove_mcp_server" {
                approve(app, caller, name, asked, args).await?;
                agent_tools::remove_server(app, owner.as_deref(), id)?;
                return Ok(removed());
            }
            some_of.copy(args, &["name", "config", "enabled", "auto_allow"]);
            let input: McpServerInput = some_of.read()?;
            asked["server"] = some_of.0.into();
            approve(app, caller, name, asked, args).await?;
            let done = if name == "add_mcp_server" {
                agent_tools::add_server(app, owner.as_deref(), &input)
            } else {
                agent_tools::update_server(app, owner.as_deref(), id, &input)
            };
            json_of(&done?)
        }
        _ => Err(no(format!("unknown tool {name}"))),
    }
}
