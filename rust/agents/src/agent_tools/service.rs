//! The agent tools' service (`AgentTools.ts`): the host keeps skills (a `SKILL.md` each) and MCP servers outside any
//! repository, global ones (which each profile switches on by default and each project can override) and a
//! project's own. Before each run the skills that are on are written to a folder the agent gets with `--add-dir` and
//! the servers go into its `--mcp-config` ([`AgentTools::for_run`]); skills and servers from elsewhere a project turns
//! off go into `--disallowedTools`, and what each run had is recorded from its `init` line
//! ([`AgentTools::record_seen`]). A global skill can also come from a skill source, a git repository the host clones
//! ([`AgentTools::add_source`]), whose skills keep their switches across updates.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use huntaway_git::git::{Git, GitOptions};
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{
    Agent, AgentToolSwitch, GlobalAgentTools, McpServer, McpServerConfig, McpServerInput,
    ProjectAgentTools, ProjectAgentToolsPatch, SeenTools, Skill, SkillInput, SkillSource,
    SkillSourceSynced, SwitchScope, Switches, Task, TaskKind, TaskSkill, TaskSkills, TaskType,
    WorktreeState,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::columns::now_timestamp;
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::agent_tools::{self as rows, ServerRow, SourceRow, ToolTable};
use huntaway_store::rows::project;
use indexmap::IndexMap;
use rusqlite::Connection;
use serde_json::{Map, Value};

use super::builtin::{BuiltinSkills, LEARNING_SKILLS, is_builtin_id};
use super::effective::{
    GOOGLE_SERVER, InitTools, Inventory, SEEN_DAYS, SkillRow, board_skills_off, effective,
    forget_skill, merge_seen, reported_skills, with_board_skills,
};
use super::files::{SourceFailed, discover, sync_skills};
use super::output_styles::{ReportedStyles, file_styles, output_styles};
use super::source_plan::{plan_source, renaming};
use super::task_skills::claude_skills;
use super::validation::{
    ToolInvalid, check_disabled_skills, check_ref, check_server_config, check_server_name,
    check_skill, check_subdir, frontmatter, is_board_server, normalize_url, source_name,
    valid_other_skill,
};
use crate::claude::access::{RunTools, tool_prefix};
use crate::codex::queries::CodexQueries;
use crate::json::js_trim;

/// How long a clone may take.
pub const CLONE_TIMEOUT: Duration = Duration::from_secs(180);

/// What an agent tools call can fail with.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolError {
    /// A skill, server, source, project or profile that isn't there.
    NotFound {
        what: String,
        id: String,
    },
    Invalid(ToolInvalid),
    /// A name taken in its scope, or a source already added.
    Conflict(String),
    Source(SourceFailed),
    /// The task asked about isn't there (`tasks.skills`).
    TaskNotFound(String),
    Defect(String),
}

impl ToolError {
    /// The contract's error (rpc/agentTools.ts), or a defect.
    pub fn to_rpc(&self) -> Result<RpcError, String> {
        Ok(match self {
            ToolError::NotFound { what, id } => RpcError::NotFound {
                what: what.clone(),
                id: id.clone(),
            },
            ToolError::TaskNotFound(id) => RpcError::NotFound {
                what: "task".into(),
                id: id.clone(),
            },
            ToolError::Invalid(i) => RpcError::Invalid {
                field: i.field.clone(),
                reason: i.reason.clone(),
            },
            ToolError::Conflict(detail) => RpcError::Conflict {
                reason: huntaway_protocol::contracts::ConflictReason::DuplicateName,
                detail: detail.clone(),
            },
            ToolError::Source(s) => RpcError::External {
                service: "git".into(),
                reason: s.reason.clone(),
            },
            ToolError::Defect(d) => return Err(d.clone()),
        })
    }
}

impl From<rusqlite::Error> for ToolError {
    fn from(e: rusqlite::Error) -> Self {
        ToolError::Defect(e.to_string())
    }
}

impl From<huntaway_store::Error> for ToolError {
    fn from(e: huntaway_store::Error) -> Self {
        ToolError::Defect(e.to_string())
    }
}

impl From<ToolInvalid> for ToolError {
    fn from(e: ToolInvalid) -> Self {
        ToolError::Invalid(e)
    }
}

impl From<huntaway_board::Fail> for ToolError {
    fn from(e: huntaway_board::Fail) -> Self {
        ToolError::Defect(format!("{e:?}"))
    }
}

type R<A> = Result<A, ToolError>;

/// A project's lists of what it turns off from elsewhere, and what its runs had.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overrides {
    pub disabled_skills: Vec<String>,
    pub disabled_mcp_servers: Vec<String>,
    pub seen: IndexMap<String, SeenTools>,
}

/// Whose skills and servers a run gets: a project's (with a review thread's own, or a learning thread's built-in
/// ones), or a profile's, for its runs in no project (its assistant's, and a learning thread's in no project).
#[derive(Debug, Clone)]
enum Scope {
    Project {
        project: String,
        thread: Option<String>,
        learning: bool,
    },
    Profile {
        profile: String,
        learning: Option<String>,
    },
}

fn project_scope(project: &str) -> Scope {
    Scope::Project {
        project: project.to_owned(),
        thread: None,
        learning: false,
    }
}

/// Where a thread's own skills folder is: under its project's folder, or its profile's for a thread in no project.
#[derive(Debug, Clone)]
pub enum ThreadSkillsOwner {
    Project(String),
    Profile(String),
}

/// The thread kinds the agent tools tell apart (`threadKindOf`'s tags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Review,
    Learning,
    Assistant,
    Routine,
    Other,
}

fn kind_of(task: &Task) -> Kind {
    if task.kind == TaskKind::Review {
        return Kind::Review;
    }
    match task.task_type {
        Some(TaskType::Assistant) => Kind::Assistant,
        Some(TaskType::Routine) => Kind::Routine,
        Some(TaskType::Learning) if matches!(task.learning_subject_id, Some(Some(_))) => {
            Kind::Learning
        }
        _ => Kind::Other,
    }
}

fn scope_of(task: &Task) -> Option<Scope> {
    let kind = kind_of(task);
    if let Some(project) = &task.project_id {
        let learning = kind == Kind::Learning;
        return Some(Scope::Project {
            project: project.clone(),
            thread: (task.kind == TaskKind::Review || learning).then(|| task.id.clone()),
            learning,
        });
    }
    match kind {
        Kind::Learning => Some(Scope::Profile {
            profile: task.profile_id.clone(),
            learning: Some(task.id.clone()),
        }),
        Kind::Assistant | Kind::Routine => Some(Scope::Profile {
            profile: task.profile_id.clone(),
            learning: None,
        }),
        _ => None,
    }
}

fn learning_skills() -> Vec<String> {
    LEARNING_SKILLS.iter().map(|s| s.to_string()).collect()
}

/// `[...new Set(v.map(trim).filter(nonEmpty))].toSorted()`.
fn tidy(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in v.iter().map(|n| js_trim(n)).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o == n) {
            out.push(n.to_owned());
        }
    }
    out.sort_by(|a, b| super::validation::js_cmp(a, b));
    out
}

fn skill_of(r: rows::SkillRow) -> SkillRow {
    SkillRow {
        description: frontmatter(&r.content)
            .map(|f| f.description)
            .unwrap_or_default(),
        id: r.id,
        project_id: r.project_id,
        name: r.name,
        content: r.content,
        enabled: r.enabled,
        source_id: r.source_id,
        source_path: r.source_path,
        builtin: false,
        dir: None,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }
}

/// A server's row on the wire: its config as `JsonColumn(McpServerConfig, {})` reads it.
fn server_of(r: ServerRow) -> McpServer {
    let config = serde_json::from_value::<McpServerConfig>(r.config).unwrap_or_else(|_| {
        serde_json::from_value(Value::Object(Map::new())).expect("an empty config reads")
    });
    McpServer {
        id: r.id,
        project_id: r.project_id,
        name: r.name,
        config,
        enabled: r.enabled,
        auto_allow: r.auto_allow,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }
}

fn source_of(r: SourceRow) -> SkillSource {
    SkillSource {
        id: r.id,
        url: r.url,
        r#ref: r.git_ref,
        subdir: r.subdir,
        name: r.name,
        commit: r.commit_sha,
        synced_at: r.synced_at,
        error: r.error,
        notes: r.notes,
        created_at: r.created_at,
    }
}

fn switches_of(v: Vec<(String, bool)>) -> Switches {
    v.into_iter().collect()
}

fn json(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn remove_dir(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

pub struct AgentTools {
    db: Arc<Db>,
    data: DataDir,
    home: String,
    git: Git,
    builtins: BuiltinSkills,
    /// `GIT_SSH_COMMAND` or `GIT_SSH` is set: ssh is left as the environment says.
    own_ssh: bool,
    /// One source operation at a time: they clone, swap folders and write skills.
    busy: tokio::sync::Mutex<()>,
    /// HE-102: what each task's last Claude run listed of output styles (lost on a restart).
    styles: Mutex<HashMap<String, ReportedStyles>>,
    /// What lists a Codex config's skills in a folder.
    codex: OnceLock<Arc<CodexQueries>>,
}

impl AgentTools {
    pub fn new(
        db: Arc<Db>,
        data_root: impl Into<PathBuf>,
        home: impl AsRef<Path>,
        git: Git,
        builtins: BuiltinSkills,
    ) -> AgentTools {
        let own_ssh =
            std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some();
        AgentTools {
            db,
            data: DataDir::at(data_root.into()),
            home: home.as_ref().display().to_string(),
            git,
            builtins,
            own_ssh,
            busy: tokio::sync::Mutex::new(()),
            styles: Mutex::new(HashMap::new()),
            codex: OnceLock::new(),
        }
    }

    /// Gives the tools what asks a config's Codex for its skills (once): without it a Codex task's menu has the board's
    /// alone.
    pub fn set_codex(&self, codex: Arc<CodexQueries>) {
        let _ = self.codex.set(codex);
    }

    pub fn builtins(&self) -> &BuiltinSkills {
        &self.builtins
    }

    fn sources_root(&self) -> PathBuf {
        self.data.file("skill-sources")
    }

    fn expand(&self, path: &str) -> String {
        if path == "~" {
            self.home.clone()
        } else if let Some(rest) = path.strip_prefix("~/") {
            format!("{}/{rest}", self.home)
        } else {
            path.to_owned()
        }
    }

    /// The host's global skills and servers changed: its settings read them again (and settings sync passes them on).
    fn changed(&self) {
        self.db
            .events()
            .emit("agent_tools_changed", std::iter::empty());
    }

    // ---- reading ----

    /// The host's global skills: its own and its sources', then the built-in ones whose names those don't have.
    fn global_skills(&self, c: &Connection) -> R<Vec<SkillRow>> {
        let mut own: Vec<SkillRow> = rows::skills(c, None)?.into_iter().map(skill_of).collect();
        let extra: Vec<SkillRow> = self
            .builtins
            .skills
            .iter()
            .filter(|b| !own.iter().any(|s| s.name == b.name))
            .cloned()
            .collect();
        own.extend(extra);
        Ok(own)
    }

    fn servers(c: &Connection, owner: Option<&str>) -> R<Vec<McpServer>> {
        Ok(rows::servers(c, owner)?
            .into_iter()
            .map(server_of)
            .collect())
    }

    fn own_skills(c: &Connection, owner: Option<&str>) -> R<Vec<SkillRow>> {
        Ok(rows::skills(c, owner)?.into_iter().map(skill_of).collect())
    }

    fn sources(c: &Connection) -> R<Vec<SkillSource>> {
        Ok(rows::sources(c)?.into_iter().map(source_of).collect())
    }

    fn overrides(c: &Connection, project: &str) -> R<Overrides> {
        let Some(r) = rows::overrides(c, project)? else {
            return Ok(Overrides::default());
        };
        let seen = r
            .seen
            .into_iter()
            .filter_map(|(k, v)| serde_json::from_value::<SeenTools>(v).ok().map(|s| (k, s)))
            .collect();
        Ok(Overrides {
            disabled_skills: r.disabled_skills,
            disabled_mcp_servers: r.disabled_mcp_servers,
            seen,
        })
    }

    fn save_overrides(c: &Connection, project: &str, o: &Overrides) -> R<()> {
        rows::save_overrides(
            c,
            project,
            &json(&o.disabled_skills),
            &json(&o.disabled_mcp_servers),
            &json(&o.seen),
        )?;
        Ok(())
    }

    fn inventory(&self, c: &Connection, scope: &Scope) -> R<Inventory> {
        let (profile, project) = match scope {
            Scope::Profile { profile, .. } => (Some(profile.clone()), None),
            Scope::Project { project, .. } => (rows::project_profile(c, project)?, Some(project)),
        };
        Ok(Inventory {
            project: project.is_some(),
            own_skills: match project {
                Some(p) => Self::own_skills(c, Some(p))?,
                None => vec![],
            },
            own_servers: match project {
                Some(p) => Self::servers(c, Some(p))?,
                None => vec![],
            },
            global_skills: self.global_skills(c)?,
            global_servers: Self::servers(c, None)?,
            profile_switches: match &profile {
                Some(p) => switches_of(rows::switches(c, "profile", p)?),
                None => Switches::new(),
            },
            project_switches: match project {
                Some(p) => switches_of(rows::switches(c, "project", p)?),
                None => Switches::new(),
            },
        })
    }

    fn check_project(c: &Connection, id: Option<&str>) -> R<Option<String>> {
        let Some(id) = id else { return Ok(None) };
        match rows::project_profile(c, id)? {
            Some(p) => Ok(Some(p)),
            None => Err(ToolError::NotFound {
                what: "project".into(),
                id: id.into(),
            }),
        }
    }

    fn overview(&self, c: &Connection, id: &str) -> R<ProjectAgentTools> {
        let profile = Self::check_project(c, Some(id))?;
        let o = Self::overrides(c, id)?;
        Ok(ProjectAgentTools {
            skills: Self::own_skills(c, Some(id))?
                .iter()
                .map(SkillRow::wire)
                .collect(),
            mcp_servers: Self::servers(c, Some(id))?,
            disabled_skills: o.disabled_skills,
            disabled_mcp_servers: o.disabled_mcp_servers,
            seen: o.seen,
            global_skills: self.global_skills(c)?.iter().map(SkillRow::wire).collect(),
            global_mcp_servers: Self::servers(c, None)?,
            skill_sources: Self::sources(c)?,
            profile_switches: match &profile {
                Some(p) => switches_of(rows::switches(c, "profile", p)?),
                None => Switches::new(),
            },
            project_switches: switches_of(rows::switches(c, "project", id)?),
        })
    }

    /// The host's global skills and servers, its sources, and every profile's defaults.
    pub fn global(&self) -> R<GlobalAgentTools> {
        self.db.read(|c| {
            Ok(GlobalAgentTools {
                skills: self.global_skills(c)?.iter().map(SkillRow::wire).collect(),
                mcp_servers: Self::servers(c, None)?,
                skill_sources: Self::sources(c)?,
                profile_switches: rows::profile_switches(c)?
                    .into_iter()
                    .map(|(p, s)| (p, switches_of(s)))
                    .collect(),
            })
        })
    }

    pub fn project(&self, id: &str) -> R<ProjectAgentTools> {
        self.db.read(|c| self.overview(c, id))
    }

    // ---- changing ----

    /// Turn skills and servers from outside the board off (or back on) in a project.
    pub fn update_project(&self, id: &str, patch: &ProjectAgentToolsPatch) -> R<ProjectAgentTools> {
        self.db.read(|c| Self::check_project(c, Some(id)))?;
        self.db.tx(|tx| -> R<()> {
            let mut o = Self::overrides(tx, id)?;
            if let Some(skills) = &patch.disabled_skills {
                o.disabled_skills = check_disabled_skills(&o.disabled_skills, tidy(skills))?;
            }
            if let Some(servers) = &patch.disabled_mcp_servers {
                if servers.iter().any(|n| is_board_server(js_trim(n))) {
                    return Err(ToolInvalid {
                        field: "disabled_mcp_servers".into(),
                        reason: "huntaway can't be turned off".into(),
                    }
                    .into());
                }
                o.disabled_mcp_servers = tidy(servers);
            }
            Self::save_overrides(tx, id, &o)
        })?;
        self.project(id)
    }

    /// Switch a global skill or server (or every skill of a source) on or off for a profile or a project.
    pub fn set_switch(&self, input: &AgentToolSwitch) -> R<()> {
        let scope = match input.scope {
            SwitchScope::Profile => "profile",
            SwitchScope::Project => "project",
        };
        let exists = self.db.read(|c| -> R<bool> {
            Ok(match input.scope {
                SwitchScope::Profile => rows::profile_exists(c, &input.scope_id)?,
                SwitchScope::Project => rows::project_profile(c, &input.scope_id)?.is_some(),
            })
        })?;
        if !exists {
            return Err(ToolError::NotFound {
                what: scope.into(),
                id: input.scope_id.clone(),
            });
        }
        let item = input.item_id.clone().flatten();
        let source = input.source_id.clone().flatten();
        self.db.tx(|tx| -> R<()> {
            let items: Vec<String> = if let Some(id) = item {
                let builtin =
                    is_builtin_id(&id) && self.global_skills(tx)?.iter().any(|s| s.id == id);
                if !builtin
                    && rows::skill(tx, None, &id)?.is_none()
                    && rows::server(tx, None, &id)?.is_none()
                {
                    return Err(ToolError::NotFound {
                        what: "global skill or MCP server".into(),
                        id,
                    });
                }
                vec![id]
            } else if let Some(source) = source {
                if rows::source(tx, &source)?.is_none() {
                    return Err(ToolError::NotFound {
                        what: "skill source".into(),
                        id: source,
                    });
                }
                rows::skills_of_source(tx, &source)?
                    .into_iter()
                    .map(|s| s.id)
                    .collect()
            } else {
                return Err(ToolInvalid {
                    field: "item_id".into(),
                    reason: "item_id or source_id is needed".into(),
                }
                .into());
            };
            for item in items {
                rows::set_switch(tx, scope, &input.scope_id, &item, input.enabled)?;
            }
            Ok(())
        })?;
        // A profile's switches sync by name; a project's stay with it.
        if input.scope == SwitchScope::Profile {
            self.changed();
        }
        Ok(())
    }

    fn unique(
        c: &Connection,
        table: ToolTable,
        owner: Option<&str>,
        name: &str,
        except: Option<&str>,
    ) -> R<()> {
        if rows::name_taken(c, table, owner, name, except)? {
            let place = if owner.is_some() {
                "in this project"
            } else {
                "on this host"
            };
            return Err(ToolError::Conflict(format!(
                "there's already one named {name} {place}"
            )));
        }
        Ok(())
    }

    /// A board skill was renamed or deleted: runs that had it reported it by its old name, which mustn't stay in the
    /// `/` menu, so it's forgotten wherever no skill of the board's has that name now. In the change's transaction.
    fn forget_board_skill(&self, c: &Connection, owner: Option<&str>, name: &str) -> R<()> {
        let ids = match owner {
            Some(o) => vec![o.to_owned()],
            None => rows::projects_with_overrides(c)?,
        };
        for id in ids {
            if rows::project_profile(c, &id)?.is_none() {
                continue;
            }
            let inv = self.inventory(c, &project_scope(&id))?;
            if effective(&inv, &[]).skills.iter().any(|s| s.name == name) {
                continue;
            }
            let mut o = Self::overrides(c, &id)?;
            o.seen = forget_skill(&o.seen, name);
            Self::save_overrides(c, &id, &o)?;
        }
        Ok(())
    }

    fn load_skill(c: &Connection, owner: Option<&str>, id: &str) -> R<SkillRow> {
        rows::skill(c, owner, id)?
            .map(skill_of)
            .ok_or_else(|| ToolError::NotFound {
                what: "skill".into(),
                id: id.into(),
            })
    }

    fn load_server(c: &Connection, owner: Option<&str>, id: &str) -> R<McpServer> {
        rows::server(c, owner, id)?
            .map(server_of)
            .ok_or_else(|| ToolError::NotFound {
                what: "MCP server".into(),
                id: id.into(),
            })
    }

    fn not_builtin(owner: Option<&str>, id: &str) -> R<()> {
        if owner.is_none() && is_builtin_id(id) {
            return Err(ToolInvalid {
                field: "id".into(),
                reason: "this skill is built into the board, so it can't be changed or deleted: add a skill of the same name to use your own instead".into(),
            }
            .into());
        }
        Ok(())
    }

    fn announced<A>(&self, owner: Option<&str>, result: R<A>) -> R<A> {
        if result.is_ok() && owner.is_none() {
            self.changed();
        }
        result
    }

    pub fn add_skill(&self, owner: Option<&str>, input: &SkillInput) -> R<Skill> {
        let done = (|| {
            self.db.read(|c| Self::check_project(c, owner))?;
            let content = input.content.clone().unwrap_or_default();
            let f = check_skill(&content)?;
            let id = new_id();
            let at = now_timestamp();
            self.db.tx(|tx| -> R<()> {
                Self::unique(tx, ToolTable::Skills, owner, &f.name, None)?;
                rows::insert_skill(
                    tx,
                    &id,
                    owner,
                    &f.name,
                    &content,
                    input.enabled.unwrap_or(true),
                    &at,
                )?;
                Ok(())
            })?;
            Ok(self.db.read(|c| Self::load_skill(c, owner, &id))?.wire())
        })();
        self.announced(owner, done)
    }

    pub fn update_skill(&self, owner: Option<&str>, id: &str, input: &SkillInput) -> R<Skill> {
        let done = (|| {
            Self::not_builtin(owner, id)?;
            let at = now_timestamp();
            self.db.tx(|tx| -> R<()> {
                let skill = Self::load_skill(tx, owner, id)?;
                if skill.source_id.is_some() && input.content.is_some() {
                    return Err(ToolInvalid {
                        field: "content".into(),
                        reason: "this skill comes from a skill source: change it in its repository, then update the source".into(),
                    }
                    .into());
                }
                let mut name = skill.name.clone();
                let mut content = skill.content.clone();
                if let Some(c) = &input.content {
                    name = check_skill(c)?.name;
                    Self::unique(tx, ToolTable::Skills, owner, &name, Some(id))?;
                    content = c.clone();
                }
                rows::update_skill(
                    tx,
                    id,
                    &name,
                    &content,
                    input.enabled.unwrap_or(skill.enabled),
                    &at,
                )?;
                if name != skill.name {
                    self.forget_board_skill(tx, owner, &skill.name)?;
                }
                Ok(())
            })?;
            Ok(self.db.read(|c| Self::load_skill(c, owner, id))?.wire())
        })();
        self.announced(owner, done)
    }

    pub fn remove_skill(&self, owner: Option<&str>, id: &str) -> R<()> {
        let done = (|| {
            Self::not_builtin(owner, id)?;
            self.db.tx(|tx| -> R<()> {
                let skill = Self::load_skill(tx, owner, id)?;
                if skill.source_id.is_some() {
                    return Err(ToolInvalid {
                        field: "id".into(),
                        reason: "this skill comes from a skill source: remove the source to delete its skills".into(),
                    }
                    .into());
                }
                rows::remove(tx, ToolTable::Skills, owner, id)?;
                self.forget_board_skill(tx, owner, &skill.name)
            })
        })();
        self.announced(owner, done)
    }

    pub fn add_server(&self, owner: Option<&str>, input: &McpServerInput) -> R<McpServer> {
        let done = (|| {
            self.db.read(|c| Self::check_project(c, owner))?;
            let name = check_server_name(js_trim(input.name.as_deref().unwrap_or("")))?;
            let config = check_server_config(input.config.as_ref().unwrap_or(&Value::Null))?;
            let id = new_id();
            let at = now_timestamp();
            self.db.tx(|tx| -> R<()> {
                Self::unique(tx, ToolTable::Servers, owner, &name, None)?;
                rows::insert_server(
                    tx,
                    &id,
                    owner,
                    &name,
                    &json(&config),
                    input.enabled.unwrap_or(true),
                    input.auto_allow.unwrap_or(false),
                    &at,
                )?;
                Ok(())
            })?;
            self.db.read(|c| Self::load_server(c, owner, &id))
        })();
        self.announced(owner, done)
    }

    pub fn update_server(
        &self,
        owner: Option<&str>,
        id: &str,
        input: &McpServerInput,
    ) -> R<McpServer> {
        let done = (|| {
            let at = now_timestamp();
            self.db.tx(|tx| -> R<()> {
                let server = Self::load_server(tx, owner, id)?;
                let mut name = server.name.clone();
                if let Some(n) = &input.name {
                    name = check_server_name(js_trim(n))?;
                    Self::unique(tx, ToolTable::Servers, owner, &name, Some(id))?;
                }
                let config = match &input.config {
                    Some(c) if !c.is_null() => check_server_config(c)?,
                    _ => server.config.clone(),
                };
                rows::update_server(
                    tx,
                    id,
                    &name,
                    &json(&config),
                    input.enabled.unwrap_or(server.enabled),
                    input.auto_allow.unwrap_or(server.auto_allow),
                    &at,
                )?;
                Ok(())
            })?;
            self.db.read(|c| Self::load_server(c, owner, id))
        })();
        self.announced(owner, done)
    }

    pub fn remove_server(&self, owner: Option<&str>, id: &str) -> R<()> {
        let done = (|| {
            let removed = self
                .db
                .tx(|tx| -> R<bool> { Ok(rows::remove(tx, ToolTable::Servers, owner, id)?) })?;
            if !removed {
                return Err(ToolError::NotFound {
                    what: "MCP server".into(),
                    id: id.into(),
                });
            }
            Ok(())
        })();
        self.announced(owner, done)
    }

    // ---- skill sources ----

    /// Shallow-clones `url` into `dest` (which mustn't exist), and returns the commit it's at.
    async fn clone(
        &self,
        url: &str,
        git_ref: Option<&str>,
        dest: &str,
    ) -> Result<String, SourceFailed> {
        let mut args: Vec<&str> = vec![
            "clone",
            "--depth",
            "1",
            "--single-branch",
            "--no-tags",
            "--quiet",
        ];
        if let Some(r) = git_ref {
            args.extend(["--branch", r]);
        }
        args.extend(["--", url, dest]);
        // Only the transports we accept (not `ext::`, which runs commands).
        let mut env = vec![(
            "GIT_ALLOW_PROTOCOL".to_owned(),
            Some("https:http:ssh:git:file".to_owned()),
        )];
        if !self.own_ssh {
            env.push((
                "GIT_SSH_COMMAND".to_owned(),
                Some("ssh -o BatchMode=yes".to_owned()),
            ));
        }
        let root = self.sources_root().display().to_string();
        let out = self
            .git
            .run_with(
                &root,
                &args,
                GitOptions {
                    env,
                    timeout: Some(CLONE_TIMEOUT),
                    ..GitOptions::default()
                },
            )
            .await
            .map_err(|e| SourceFailed {
                reason: if e.reason.starts_with("timed out") {
                    format!("cloning {url} took more than 180 seconds")
                } else {
                    e.reason
                },
            })?;
        if !out.ok {
            let lines: Vec<&str> = out
                .stderr
                .split('\n')
                .map(js_trim)
                .filter(|l| !l.is_empty())
                .collect();
            let why = lines[lines.len().saturating_sub(3)..].join(" ");
            let hint = if why.contains("terminal prompts disabled") {
                " (the repository may not exist, or it's private and this host has no git credentials for it)"
            } else {
                ""
            };
            let at = git_ref.map(|r| format!(" at {r}")).unwrap_or_default();
            return Err(SourceFailed {
                reason: format!("couldn't clone {url}{at}: {why}{hint}"),
            });
        }
        let head = self
            .git
            .run(dest, &["rev-parse", "HEAD"])
            .await
            .map(|o| o.stdout)
            .unwrap_or_default();
        Ok(js_trim(&head).to_owned())
    }

    /// A fresh clone of a source and the skills in it, in a folder beside where it will go.
    async fn fetch(
        &self,
        id: &str,
        url: &str,
        git_ref: Option<&str>,
        subdir: Option<&str>,
    ) -> Result<(String, String, Vec<super::files::Found>, Vec<String>), SourceFailed> {
        let root = self.sources_root();
        let _ = std::fs::create_dir_all(&root);
        let dir = format!("{}/{id}.new", root.display());
        remove_dir(Path::new(&dir));
        let fetched = async {
            let commit = self.clone(url, git_ref, &dir).await?;
            let (found, notes) = discover(&dir, subdir)?;
            Ok((commit, found, notes))
        }
        .await;
        match fetched {
            Ok((commit, found, notes)) => Ok((dir, commit, found, notes)),
            Err(e) => {
                remove_dir(Path::new(&dir));
                Err(e)
            }
        }
    }

    /// Puts a fetched clone where the source's is, in place of the one before (swapped by renames).
    fn install(&self, id: &str, dir: &str) -> Result<(), SourceFailed> {
        let root = self.sources_root();
        let live = root.join(id);
        let old = root.join(format!("{id}.old"));
        remove_dir(&old);
        if live.exists() {
            let _ = std::fs::rename(&live, &old);
        }
        if let Err(e) = std::fs::rename(dir, &live) {
            let _ = std::fs::rename(&old, &live);
            return Err(SourceFailed {
                reason: format!("couldn't put the clone in place: {e}"),
            });
        }
        remove_dir(&old);
        Ok(())
    }

    /// Brings a source's skills in line with a fresh clone, all or nothing: what was left out.
    fn apply(&self, id: &str, found: &[super::files::Found], notes: &[String]) -> R<Vec<String>> {
        let at = now_timestamp();
        let fresh: Vec<String> = found.iter().map(|_| new_id()).collect();
        self.db.tx(|tx| {
            let existing = Self::own_skills_of_source(tx, id)?;
            let others: Vec<String> = rows::skills(tx, None)?
                .into_iter()
                .filter(|s| s.source_id.as_deref() != Some(id))
                .map(|s| s.name)
                .collect();
            let plan = plan_source(&existing, found, notes, |name| {
                others.iter().any(|n| n == name)
            });
            for s in &plan.remove {
                rows::delete_skill(tx, s)?;
            }
            for s in &plan.rename {
                rows::rename_skill(tx, s, &renaming(s))?;
            }
            for (s, f) in &plan.update {
                rows::update_found(tx, s, &f.name, &f.content, &f.path, &at)?;
            }
            for (f, fresh) in plan.insert.iter().zip(&fresh) {
                rows::insert_found(tx, id, fresh, &f.name, &f.content, &f.path, &at)?;
            }
            for name in &plan.forget {
                self.forget_board_skill(tx, None, name)?;
            }
            Ok(plan.notes)
        })
    }

    fn own_skills_of_source(c: &Connection, id: &str) -> R<Vec<SkillRow>> {
        Ok(rows::skills_of_source(c, id)?
            .into_iter()
            .map(skill_of)
            .collect())
    }

    fn synced(&self, id: &str) -> R<SkillSourceSynced> {
        self.db.read(|c| {
            let source = rows::source(c, id)?
                .map(source_of)
                .ok_or_else(|| ToolError::Defect(format!("skill source {id} went")))?;
            Ok(SkillSourceSynced {
                source,
                skills: Self::own_skills_of_source(c, id)?
                    .iter()
                    .map(SkillRow::wire)
                    .collect(),
            })
        })
    }

    /// Clones a repository and adds its skills, off for every profile and project until switched on.
    pub async fn add_source(
        &self,
        url: &str,
        git_ref: Option<&str>,
        subdir: Option<&str>,
    ) -> R<SkillSourceSynced> {
        let done = async {
            let url = normalize_url(url)?;
            let git_ref = check_ref(git_ref)?;
            let subdir = check_subdir(subdir)?;
            let _busy = self.busy.lock().await;
            let all = self.db.read(Self::sources)?;
            if all
                .iter()
                .any(|o| o.url == url && o.r#ref == git_ref && o.subdir == subdir)
            {
                return Err(ToolError::Conflict(
                    "that repository is already added: update it instead".into(),
                ));
            }
            let id = new_id();
            let (dir, commit, found, notes) = self
                .fetch(&id, &url, git_ref.as_deref(), subdir.as_deref())
                .await
                .map_err(ToolError::Source)?;
            self.install(&id, &dir).map_err(ToolError::Source)?;
            let at = now_timestamp();
            self.db.tx(|tx| -> R<()> {
                rows::insert_source(
                    tx,
                    &id,
                    &url,
                    git_ref.as_deref(),
                    subdir.as_deref(),
                    &source_name(&url),
                    &commit,
                    &at,
                )?;
                Ok(())
            })?;
            let notes = self.apply(&id, &found, &notes)?;
            let count = self
                .db
                .read(|c| -> R<usize> { Ok(rows::skills_of_source(c, &id)?.len()) })?;
            if count == 0 {
                self.db
                    .tx(|tx| -> R<()> { Ok(rows::remove_source(tx, &id)?) })?;
                remove_dir(&self.sources_root().join(&id));
                let why = if notes.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", notes.join("; "))
                };
                let sub = subdir.as_ref().map(|s| format!("/{s}")).unwrap_or_default();
                return Err(ToolInvalid {
                    field: "url".into(),
                    reason: format!(
                        "no skills found in {url}{sub}: a skill is a folder with a SKILL.md{why}"
                    ),
                }
                .into());
            }
            self.db
                .tx(|tx| -> R<()> { Ok(rows::source_notes(tx, &id, &json(&notes))?) })?;
            self.synced(&id)
        }
        .await;
        self.announced(None, done)
    }

    async fn update_source_inner(&self, id: &str) -> R<SkillSourceSynced> {
        let _busy = self.busy.lock().await;
        let Some(source) = self.db.read(|c| -> R<_> { Ok(rows::source(c, id)?) })? else {
            return Err(ToolError::NotFound {
                what: "skill source".into(),
                id: id.into(),
            });
        };
        let fetched = self
            .fetch(
                &source.id,
                &source.url,
                source.git_ref.as_deref(),
                source.subdir.as_deref(),
            )
            .await;
        let (dir, commit, found, notes) = match fetched {
            Ok(f) => f,
            Err(e) => {
                self.db
                    .tx(|tx| -> R<()> { Ok(rows::source_failed(tx, &source.id, &e.reason)?) })?;
                return Err(ToolError::Source(e));
            }
        };
        self.install(&source.id, &dir).map_err(ToolError::Source)?;
        let notes = self.apply(&source.id, &found, &notes)?;
        let at = now_timestamp();
        self.db.tx(|tx| -> R<()> {
            Ok(rows::source_synced(
                tx,
                &source.id,
                &commit,
                &json(&notes),
                &at,
            )?)
        })?;
        self.synced(&source.id)
    }

    /// Clones it again and brings its skills up to date; a failure keeps them and says why on the source.
    pub async fn update_source(&self, id: &str) -> R<SkillSourceSynced> {
        let done = self.update_source_inner(id).await;
        self.announced(None, done)
    }

    /// Forgets a source, its clone and its skills.
    pub async fn remove_source(&self, id: &str) -> R<()> {
        let done = async {
            let _busy = self.busy.lock().await;
            if self
                .db
                .read(|c| -> R<_> { Ok(rows::source(c, id)?) })?
                .is_none()
            {
                return Err(ToolError::NotFound {
                    what: "skill source".into(),
                    id: id.into(),
                });
            }
            self.db.tx(|tx| -> R<()> {
                let skills = rows::skills_of_source(tx, id)?;
                rows::remove_source(tx, id)?;
                for s in skills {
                    self.forget_board_skill(tx, None, &s.name)?;
                }
                Ok(())
            })?;
            remove_dir(&self.sources_root().join(id));
            Ok(())
        }
        .await;
        self.announced(None, done)
    }

    /// Settings sync's sources (HE-46): those it added, which have no clone yet, are cloned (one that fails says why
    /// on the source, and is tried again next time), and the clones of sources it removed are deleted.
    pub async fn catch_up(&self) {
        let Ok(sources) = self.db.read(Self::sources) else {
            return;
        };
        for s in sources {
            if s.commit.as_deref() == Some("") && self.update_source_inner(&s.id).await.is_ok() {
                self.changed();
            }
        }
        let Ok(sources) = self.db.read(Self::sources) else {
            return;
        };
        let root = self.sources_root();
        for dir in super::files::list(&root.display().to_string()) {
            // `<id>.new` and `<id>.old` are a clone being swapped in, under the lock.
            if !dir.contains('.') && !sources.iter().any(|s| s.id == dir) {
                let _busy = self.busy.lock().await;
                remove_dir(&root.join(&dir));
            }
        }
    }

    /// `catch_up` at the start, and after every change to the host's skills and servers.
    pub fn spawn_catching_up(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let tools = self.clone();
        tokio::spawn(async move {
            loop {
                let mut watch = tools.db.events().watch(None);
                tools.catch_up().await;
                while let Some(e) = watch.live.recv().await {
                    if e.kind() == "agent_tools_changed" {
                        tools.catch_up().await;
                    }
                }
            }
        })
    }

    // ---- runs ----

    /// Where a review or summary thread with skills of its own, or a learning thread, has them.
    pub fn thread_skills_root(&self, owner: &ThreadSkillsOwner, thread: &str) -> PathBuf {
        match owner {
            ThreadSkillsOwner::Project(p) => self.data.project_dir(p),
            ThreadSkillsOwner::Profile(p) => self.data.profile_dir(p),
        }
        .join("agent-threads")
        .join(thread)
    }

    /// A deleted review or summary thread's skills folder goes with it, and a learning thread's.
    pub fn remove_thread_skills(&self, owner: &ThreadSkillsOwner, thread: &str) {
        remove_dir(&self.thread_skills_root(owner, thread));
    }

    fn run_tools(&self, scope: &Scope, sync: bool) -> R<RunTools> {
        let (skills, servers, o, root) = self.db.read(|c| -> R<_> {
            let inv = self.inventory(c, scope)?;
            let Effective {
                mut skills,
                mut servers,
            } = effective(&inv, &[]);
            let mut o = Overrides::default();
            let root: PathBuf = match scope {
                Scope::Project {
                    project,
                    thread,
                    learning,
                } => {
                    let tools = match thread {
                        Some(t) => Some(rows::thread_tools(c, t)?),
                        None => None,
                    };
                    let extra: Vec<String> = if *learning {
                        learning_skills()
                    } else {
                        tools.as_ref().map(|t| t.skills.clone()).unwrap_or_default()
                    };
                    if !extra.is_empty() {
                        skills = effective(&inv, &extra).skills;
                    }
                    o = Self::overrides(c, project)?;
                    let off = tools.map(|t| t.disabled_mcp_servers).unwrap_or_default();
                    if !off.is_empty() {
                        servers.retain(|s| !off.contains(&s.name));
                        o.disabled_mcp_servers.extend(off);
                    }
                    match thread {
                        Some(t) if !extra.is_empty() => {
                            self.thread_skills_root(&ThreadSkillsOwner::Project(project.clone()), t)
                        }
                        _ => self.data.project_dir(project).join("agent"),
                    }
                }
                Scope::Profile {
                    profile,
                    learning: Some(thread),
                } => {
                    skills = effective(&inv, &learning_skills()).skills;
                    servers.retain(|s| s.name != GOOGLE_SERVER);
                    self.thread_skills_root(&ThreadSkillsOwner::Profile(profile.clone()), thread)
                }
                Scope::Profile { profile, .. } => self.data.profile_dir(profile).join("agent"),
            };
            Ok((skills, servers, o, root))
        })?;
        let root = root.display().to_string();
        if sync {
            sync_skills(
                &format!("{root}/.claude/skills"),
                &skills,
                &self.sources_root().display().to_string(),
            );
        }
        let mut mcp_servers = Map::new();
        for s in &servers {
            mcp_servers.insert(
                s.name.clone(),
                serde_json::to_value(&s.config).unwrap_or(Value::Null),
            );
        }
        Ok(RunTools {
            skills_dir: (!skills.is_empty()).then_some(root),
            mcp_servers,
            allowed: servers
                .iter()
                .filter(|s| s.auto_allow)
                .map(|s| tool_prefix(&s.name))
                .collect(),
            // Lists saved before names were checked may have bad ones.
            disallowed: o
                .disabled_skills
                .iter()
                .filter(|n| valid_other_skill(n))
                .map(|n| format!("Skill({n})"))
                .chain(o.disabled_mcp_servers.iter().map(|n| tool_prefix(n)))
                .collect(),
        })
    }

    fn for_task(&self, task: &Task, sync: bool) -> RunTools {
        let Some(scope) = scope_of(task) else {
            return RunTools::default();
        };
        match self.run_tools(&scope, sync) {
            Ok(t) => t,
            Err(e) => {
                tracing::error!(module = "agents", "task={} its agent tools: {e:?}", task.id);
                RunTools::default()
            }
        }
    }

    /// The skills and servers a run of `task` gets, its skills written to their folder first.
    pub fn for_run(&self, task: &Task) -> RunTools {
        self.for_task(task, true)
    }

    /// The same, without writing the skills (what a run would get, for its prompts).
    pub fn preview(&self, task: &Task) -> RunTools {
        self.for_task(task, false)
    }

    /// The skills a thread has on top of its project's: a review thread's own, a learning thread's built-in ones.
    fn extra_of(c: &Connection, task: &Task) -> R<Vec<String>> {
        Ok(match kind_of(task) {
            Kind::Learning => learning_skills(),
            _ if task.kind == TaskKind::Review => rows::thread_tools(c, &task.id)?.skills,
            _ => vec![],
        })
    }

    /// A run's `init` line: what its agent had, kept per config for the project's settings. In the line's
    /// transaction.
    pub fn record_seen(&self, c: &Connection, id: &str, init: &InitTools) -> R<()> {
        let Some(task) = huntaway_board::tasks::repo::get(c, id)? else {
            return Ok(());
        };
        let Some(project) = task.project_id.clone() else {
            return Ok(());
        };
        if rows::project_profile(c, &project)?.is_none() {
            return Ok(());
        }
        let extra = Self::extra_of(c, &task)?;
        let skills = match &init.skills {
            Some(Value::Array(a)) => Some(Value::Array(
                a.iter()
                    .filter(|s| !s.as_str().is_some_and(|s| extra.iter().any(|e| e == s)))
                    .cloned()
                    .collect(),
            )),
            other => other.clone(),
        };
        let now = chrono::Utc::now();
        let at = huntaway_store::columns::timestamp(now);
        let cutoff = huntaway_store::columns::timestamp(now - chrono::Duration::days(SEEN_DAYS));
        let inv = self.inventory(c, &project_scope(&project))?;
        let board: Vec<String> = effective(&inv, &[])
            .skills
            .into_iter()
            .map(|s| s.name)
            .collect();
        let key = task.claude_config_id.clone().unwrap_or_default();
        let mut o = Self::overrides(c, &project)?;
        let seen = merge_seen(
            o.seen.get(&key),
            &InitTools {
                skills,
                mcp_servers: init.mcp_servers.clone(),
            },
            &board,
            &at,
            &cutoff,
        );
        o.seen.insert(key, seen);
        Self::save_overrides(c, &project, &o)
    }

    /// HE-102: the output styles a Claude run's `initialize` answer listed, kept (in memory) for its task's menu.
    pub fn record_output_styles(&self, task: &str, reported: ReportedStyles) {
        self.styles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(task.to_owned(), reported);
    }

    /// The config a thread runs on: its own, else (with no conversation yet) its first available.
    fn config_of(c: &Connection, task: &Task) -> R<Option<AgentConfigRow>> {
        if let Some(own) = &task.claude_config_id {
            if let Some(row) = agent_config::get(c, own)? {
                return Ok(Some(row));
            }
        } else if task.session_id.is_some() {
            return Ok(None);
        }
        let project = match &task.project_id {
            Some(p) => huntaway_board::tasks::repo::project(c, p)?,
            None => None,
        };
        let ids = huntaway_board::tasks::repo::configs(c, &task.profile_id, project.as_ref())?;
        match ids.first() {
            Some(id) => Ok(agent_config::get(c, id)?),
            None => Ok(None),
        }
    }

    /// Where a task's agent runs and the folders it's given, for the skills it finds there.
    fn skill_places(
        &self,
        c: &Connection,
        task: &Task,
        repo: Option<&str>,
    ) -> R<(String, Vec<String>)> {
        let ready = |t: &Task| {
            (t.worktree_state == WorktreeState::Ready)
                .then(|| t.worktree_path.clone())
                .flatten()
        };
        let parent = match (&task.kind, &task.parent_id) {
            (TaskKind::Review, Some(p)) => huntaway_board::tasks::repo::get(c, p)?,
            _ => None,
        };
        let cwd = match repo {
            Some(repo) => match &parent {
                Some(p) => ready(p),
                None => ready(task),
            }
            .unwrap_or_else(|| repo.to_owned()),
            None => format!(
                "{}/scratch",
                self.data.profile_dir(&task.profile_id).display()
            ),
        };
        let mut add_dirs: Vec<String> = vec![];
        if task.kind == TaskKind::Task && !task.labels.is_empty() {
            add_dirs.push(self.data.documents(&task.id).display().to_string());
        }
        if let Some(group) = &task.group_name
            && task.project_id.is_none()
            && task.kind == TaskKind::Task
        {
            for p in project::list(c, &task.profile_id)? {
                if p.group_name.as_ref() == Some(group) && p.archived_at.is_none() {
                    add_dirs.push(p.repo_path);
                }
            }
        }
        Ok((
            self.expand(&cwd),
            add_dirs.iter().map(|d| self.expand(d)).collect(),
        ))
    }

    /// The skills a task's agent can be asked to use, for the composer's `/` menu (a Claude task's output styles too).
    pub async fn task_skills(&self, id: &str) -> R<TaskSkills> {
        let (task, cfg, repo, board, off, o, cwd, add_dirs) = self.db.read(|c| -> R<_> {
            let task = huntaway_board::tasks::repo::get(c, id)?
                .ok_or_else(|| ToolError::TaskNotFound(id.into()))?;
            let cfg = Self::config_of(c, &task)?;
            let project = match &task.project_id {
                Some(p) => project::get(c, p)?,
                None => None,
            };
            let (cwd, add_dirs) =
                self.skill_places(c, &task, project.as_ref().map(|p| p.repo_path.as_str()))?;
            let mut board: Vec<SkillRow> = vec![];
            let mut off: Vec<String> = vec![];
            let mut o = Overrides::default();
            let scope = scope_of(&task);
            if let (Some(project), Some(_)) = (&project, &scope) {
                let inv = self.inventory(c, &project_scope(&project.id))?;
                board = effective(&inv, &Self::extra_of(c, &task)?).skills;
                off = board_skills_off(&inv, &board);
                o = Self::overrides(c, &project.id)?;
            } else if let Some(scope) = &scope {
                let inv = self.inventory(c, scope)?;
                board = effective(&inv, &Self::extra_of(c, &task)?).skills;
                off = inv
                    .global_skills
                    .iter()
                    .map(|s| s.name.clone())
                    .filter(|n| !board.iter().any(|s| s.name == *n))
                    .collect();
            }
            Ok((
                task,
                cfg,
                project.map(|p| p.repo_path),
                board,
                off,
                o,
                cwd,
                add_dirs,
            ))
        })?;
        let agent = cfg.as_ref().map(|c| c.agent);
        use huntaway_store::rows::json::Agent as StoredAgent;
        if agent == Some(StoredAgent::Acp) {
            // HE-69: an ACP agent is given no skills.
            return Ok(TaskSkills {
                agent: Agent::Acp,
                skills: vec![],
                output_styles: None,
                output_style: None,
            });
        }
        if let Some(cfg) = cfg.as_ref().filter(|c| c.agent == StoredAgent::Codex) {
            // Codex finds a repository's skills from where it runs; it doesn't read added folders.
            let found = match self.codex.get() {
                Some(codex) => codex.skills(cfg, Some(&cwd)).await.unwrap_or_else(|e| {
                    tracing::warn!("listing Codex skills: {e}");
                    vec![]
                }),
                None => vec![],
            };
            let found: Vec<TaskSkill> = found
                .into_iter()
                .map(|s| TaskSkill {
                    name: s.name,
                    description: s.description,
                })
                .collect();
            return Ok(TaskSkills {
                agent: Agent::Codex,
                skills: with_board_skills(&found, &board, true, &o.disabled_skills),
                output_styles: None,
                output_style: None,
            });
        }
        let dir = self.expand(
            cfg.as_ref()
                .map(|c| js_trim(&c.config_dir))
                .filter(|d| !d.is_empty())
                .unwrap_or("~/.claude"),
        );
        let key = cfg.as_ref().map(|c| c.id.clone()).unwrap_or_default();
        let seen = reported_skills(o.seen.get(&key), &board, &off);
        let mut dirs = vec![cwd.clone()];
        dirs.extend(add_dirs);
        let found: Vec<TaskSkill> =
            claude_skills(&dir, &dirs, repo.map(|r| self.expand(&r)).as_deref(), &seen);
        let reported = self
            .styles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&task.id)
            .cloned();
        let files = file_styles(&[
            format!("{dir}/output-styles"),
            format!("{cwd}/.claude/output-styles"),
        ]);
        Ok(TaskSkills {
            agent: Agent::Claude,
            skills: with_board_skills(&found, &board, false, &o.disabled_skills),
            output_styles: Some(output_styles(reported.as_ref(), &files)),
            output_style: Some(reported.and_then(|r| r.current)),
        })
    }
}

use super::effective::Effective;

#[cfg(test)]
mod tests;
