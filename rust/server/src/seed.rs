//! Boards made for trying the server: the demo board `--demo` seeds (apps/server/src/lifecycle/Demo.ts), the profiles
//! `--profile NAME=DIR` asks for (`Profiles.ensureFromConfig`), and the test board `huntaway-rs seed` makes for
//! `scripts/test-server.sh --seed` (which the TS server's test servers make with `configs.create`, `profiles.create`
//! and `projects.create`).
//!
//! The TS server makes these through its areas' methods; this server doesn't have those writes yet (R2), so the few
//! steps they take for these boards are here, writing the same rows (checked against the TS server's in
//! tests/seed.rs) and publishing the same events. They move to the areas' crates as those are ported.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use huntaway_platform::DataDir;
use huntaway_platform::db::{Db, Tx};
use huntaway_platform::events::Events;
use huntaway_platform::proc::{Proc, RunOptions};
use huntaway_store::columns::{now_timestamp, timestamp};
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::document::{self, DocumentRow};
use huntaway_store::rows::json::{DocumentLabel, Status, Todo, TodoStatus, WatchPullRequests};
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::project::{self, ProjectRow};
use huntaway_store::rows::task::{self, Family, TaskRow};

use crate::board::{Board, Fail};

/// The demo project's README.
pub const DEMO_README: &str = "# Demo\n\nA scratch folder for the demo project that this preview creates on its first start.\n";

/// The demo project's tasks: title, description, status.
const TASKS: &[(&str, &str, Status)] = &[
    (
        "Try dragging this card to another column",
        "Cards can be dragged between columns and reordered within one.",
        Status::Todo,
    ),
    (
        "Edit this task's title and description",
        "Open the card and change it. Everything here is scratch data.",
        Status::Todo,
    ),
    (
        "Something being worked on",
        "A task with an agent at work sits here.",
        Status::InProgress,
    ),
    (
        "A task waiting on an answer",
        "The agent asked a question and the task needs attention.",
        Status::NeedsAttention,
    ),
    (
        "Finished work to look over",
        "The agent is done and the change is ready for review.",
        Status::InReview,
    ),
    ("Merged and closed", "", Status::Done),
    (
        "An idea for later",
        "Backlog items come first on the board, in a column that starts collapsed.",
        Status::Backlog,
    ),
];

/// The todo list of the task at work, as its agent's latest TodoWrite left it.
const DEMO_TODOS: &[(&str, TodoStatus)] = &[
    ("Read how the board stores tasks", TodoStatus::Completed),
    (
        "Add the new column and its migration",
        TodoStatus::Completed,
    ),
    ("Show it on the task's card", TodoStatus::InProgress),
    ("Push it to clients as it changes", TodoStatus::Pending),
    ("Add it to the demo board", TodoStatus::Pending),
    ("Write the tests", TodoStatus::Pending),
    ("Open a pull request", TodoStatus::Pending),
];

/// Tasks with a label that asks for a document, each with one version of it: label, title, description, the file it
/// is written to, the document.
const DOCUMENTS: &[(DocumentLabel, &str, &str, &str, &str)] = &[
    (
        DocumentLabel::Diagram,
        "How a task moves across the board",
        "Draw the columns a task goes through and what moves it between them.",
        "diagram.mmd",
        include_str!("demo/diagram.mmd"),
    ),
    (
        DocumentLabel::Plan,
        "Plan a dark mode for the demo site",
        "Plan how to add a dark mode that follows the system setting, with a toggle to override it.",
        "plan.html",
        include_str!("demo/plan.html"),
    ),
    (
        DocumentLabel::Artifact,
        "A release notes card",
        "Make a small card announcing this release's three main changes.",
        "artifact.html",
        include_str!("demo/artifact.html"),
    ),
];

/// What a seed step can fail with: the database, or a folder it can't make.
pub type SeedResult<A> = Result<A, String>;

fn sql(e: impl std::fmt::Display) -> String {
    format!("database: {e}")
}

fn fail(e: Fail) -> String {
    match e {
        Fail::Error(e) => format!("{e:?}"),
        Fail::Defect(d) => d,
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A new task, as `Tasks.create` takes the fields the boards here give.
pub struct NewTask<'a> {
    /// The project, or None for a scratch task on `profile_id`'s board.
    pub project_id: Option<&'a str>,
    pub profile_id: Option<&'a str>,
    pub title: &'a str,
    pub description: &'a str,
    pub status: Status,
    pub labels: Vec<DocumentLabel>,
}

/// Writes a board's rows as the TS server's areas write them, and publishes their events.
pub struct Seeder {
    db: Arc<Db>,
    board: Board,
    events: Arc<Events>,
    data: DataDir,
    home: PathBuf,
    proc: Proc,
}

impl Seeder {
    pub fn new(db: Arc<Db>, data: DataDir, home: PathBuf) -> Seeder {
        Seeder {
            board: Board::new(db.clone(), Some(home.clone())),
            events: db.events().clone(),
            db,
            data,
            home,
            proc: Proc::new(),
        }
    }

    fn emit(&self, kind: &str, field: &str, value: impl serde::Serialize) -> SeedResult<()> {
        let value = serde_json::to_value(value).map_err(|e| e.to_string())?;
        self.events.emit(kind, [(field.to_owned(), value)]);
        Ok(())
    }

    /// `profiles_changed`, with every profile and config as they are now (`AgentConfigs.emitChanged`).
    fn profiles_changed(&self) -> SeedResult<()> {
        let profiles = self.board.profiles_list().map_err(fail)?;
        let configs = self.board.configs_list().map_err(fail)?;
        self.events.emit(
            "profiles_changed",
            [
                (
                    "profiles".to_owned(),
                    serde_json::to_value(profiles).map_err(|e| e.to_string())?,
                ),
                (
                    "configs".to_owned(),
                    serde_json::to_value(configs).map_err(|e| e.to_string())?,
                ),
            ],
        );
        Ok(())
    }

    fn task_changed(&self, id: &str) -> SeedResult<()> {
        let task = self.board.tasks_get(id).map_err(fail)?;
        self.emit("task", "task", task)
    }

    fn make_scratch(&self, profile_id: &str) {
        // Best effort, as the TS's (`Effect.ignore`).
        let _ = std::fs::create_dir_all(self.data.profile_dir(profile_id).join("scratch"));
    }

    /// Every profile's scratch folder, made at the start (`Profiles.folders`).
    pub fn profile_folders(&self) -> SeedResult<()> {
        let all = self.db.read(profile::list).map_err(sql)?;
        for p in all {
            self.make_scratch(&p.id);
        }
        Ok(())
    }

    /// `configs.create` for a Claude Code config: `name` on `config_dir`.
    pub fn create_config(&self, name: &str, config_dir: &str) -> SeedResult<String> {
        let id = new_id();
        self.db
            .tx(|tx| {
                let row = AgentConfigRow::new(&id, name.trim(), config_dir.trim(), now_timestamp());
                agent_config::insert(tx, &row)
            })
            .map_err(sql)?;
        self.profiles_changed()?;
        Ok(id)
    }

    /// `profiles.create` with a name, configs and a default model, the rest the defaults.
    pub fn create_profile(
        &self,
        name: &str,
        config_ids: &[String],
        default_model: Option<&str>,
    ) -> SeedResult<String> {
        let id = new_id();
        self.db
            .tx(|tx| {
                let mut row = ProfileRow::new(&id, name.trim(), now_timestamp());
                row.claude_config_ids = config_ids.to_vec();
                row.default_model = default_model
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned);
                profile::insert(tx, &row)
            })
            .map_err(sql)?;
        self.profiles_changed()?;
        self.make_scratch(&id);
        Ok(id)
    }

    /// The oldest Claude Code config on `dir`, made (named `name`) if there is none (`AgentConfigs.forDir`).
    fn config_for_dir(tx: &Tx<'_>, name: &str, dir: &str) -> Result<String, huntaway_store::Error> {
        let found: Option<String> = tx
            .query_row(
                "SELECT id FROM agent_configs WHERE config_dir = ?1 AND agent = 'claude' ORDER BY created_at LIMIT 1",
                [dir.trim()],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        if let Some(id) = found {
            return Ok(id);
        }
        let id = new_id();
        agent_config::insert(
            tx,
            &AgentConfigRow::new(&id, name, dir.trim(), now_timestamp()),
        )?;
        Ok(id)
    }

    /// A profile named `name` on the Claude config `dir`, unless one has that name in any case (`Profiles.ensure`).
    /// The profile it made, if it made one.
    pub fn ensure_profile(&self, name: &str, dir: &str) -> SeedResult<Option<String>> {
        let made = self
            .db
            .tx(|tx| {
                let taken = profile::list(tx)?
                    .iter()
                    .any(|p| p.name.eq_ignore_ascii_case(name));
                if taken {
                    return Ok::<_, huntaway_store::Error>(None);
                }
                let config = Seeder::config_for_dir(tx, name, dir)?;
                let id = new_id();
                let mut row = ProfileRow::new(&id, name, now_timestamp());
                row.claude_config_ids = vec![config];
                profile::insert(tx, &row)?;
                Ok(Some(id))
            })
            .map_err(sql)?;
        if let Some(id) = &made {
            self.profiles_changed()?;
            self.make_scratch(id);
        }
        Ok(made)
    }

    /// Git in `dir`, with its output; a git that can't run is a failed command (`Projects.git`).
    async fn git(&self, dir: &Path, args: &[&str]) -> (i32, String, String) {
        let mut all = vec!["-C", dir.to_str().unwrap_or("")];
        all.extend_from_slice(args);
        let options = RunOptions {
            timeout: Some(std::time::Duration::from_secs(20)),
            ..Default::default()
        };
        match self.proc.run("git", &all, options).await {
            Ok(r) => (r.code, r.stdout, r.stderr),
            Err(_) => (-1, String::new(), String::new()),
        }
    }

    /// A folder made for a new project becomes a repository on `branch`, with a placeholder README as its first commit
    /// (HE-94). Best effort.
    async fn init_repository(&self, dir: &Path, name: &str, branch: &str) {
        let steps = async {
            let step = |args: Vec<String>| async move {
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                let (code, _, err) = self.git(dir, &refs).await;
                if code == 0 {
                    Ok(())
                } else {
                    Err(format!("git {}: {}", args.join(" "), err.trim()))
                }
            };
            step(vec!["init".into(), "-q".into(), "-b".into(), branch.into()]).await?;
            std::fs::write(dir.join("README.md"), format!("# {name}\n"))
                .map_err(|e| format!("writing README.md: {e}"))?;
            step(vec!["add".into(), "README.md".into()]).await?;
            let mut commit = vec![];
            for (key, default) in [
                ("user.name", "Huntaway"),
                ("user.email", "huntaway@localhost"),
            ] {
                let (code, out, _) = self.git(dir, &["config", key]).await;
                if code != 0 || out.trim().is_empty() {
                    commit.extend(["-c".to_owned(), format!("{key}={default}")]);
                }
            }
            commit.extend(["commit", "-q", "-m", "Initial commit"].map(String::from));
            step(commit).await
        };
        if let Err(why) = steps.await {
            tracing::warn!("couldn't make {} a git repository: {why}", dir.display());
        }
    }

    /// `projects.create` (`Projects.create`): the folder made if it isn't there (a repository with a first commit),
    /// what git says of it, its scratch folder, and the row.
    pub async fn create_project(
        &self,
        profile_id: &str,
        name: &str,
        key: &str,
        repo_path: &Path,
        base_branch: Option<&str>,
        use_worktrees: Option<bool>,
    ) -> SeedResult<ProjectRow> {
        let expanded = huntaway_platform::config::expand_tilde(repo_path, &self.home);
        let made = !expanded.exists();
        if made {
            if !expanded.is_absolute() {
                return Err(format!("{} does not exist", expanded.display()));
            }
            std::fs::create_dir_all(&expanded)
                .map_err(|e| format!("creating {}: {e}", expanded.display()))?;
        }
        if !expanded.is_dir() {
            return Err(format!("{} is not a directory", expanded.display()));
        }
        let repo = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        let name = match name.trim() {
            "" => repo
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Project".into()),
            n => n.to_owned(),
        };
        if made {
            self.init_repository(&repo, &name, base_branch.unwrap_or("main"))
                .await;
        }
        let is_git = repo.join(".git").exists();
        let has_commits = is_git
            && self
                .git(
                    &repo,
                    &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
                )
                .await
                .0
                == 0;
        let (code, current, _) = self.git(&repo, &["symbolic-ref", "--short", "HEAD"]).await;
        let base = base_branch.map(str::to_owned).or_else(|| {
            (code == 0 && !current.trim().is_empty()).then(|| current.trim().to_owned())
        });
        // What tells the repository apart after a move: its root commits, `git` for one without commits.
        let repo_root = if !is_git {
            String::new()
        } else {
            let (code, out, _) = self
                .git(&repo, &["rev-list", "--max-parents=0", "HEAD"])
                .await;
            let mut roots: Vec<&str> = out.split_whitespace().collect();
            roots.sort_unstable();
            if code == 0 && !roots.is_empty() {
                roots.join(" ")
            } else {
                "git".into()
            }
        };
        let id = new_id();
        let dir = self.data.project_dir(&id);
        let scratch = dir.join("scratch");
        std::fs::create_dir_all(&scratch)
            .map_err(|e| format!("creating {}: {e}", scratch.display()))?;
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let row = self
            .db
            .tx(|tx| {
                let mut row = ProjectRow::new(
                    &id,
                    profile_id,
                    &name,
                    key.trim().to_uppercase(),
                    text(&repo),
                    text(&scratch),
                    text(&dir.join("worktrees")),
                    now_timestamp(),
                );
                row.base_branch = base.clone();
                row.use_worktrees = use_worktrees.unwrap_or(true);
                row.is_git = is_git;
                row.has_commits = has_commits;
                row.repo_root = Some(repo_root.clone());
                row.watch_pull_requests = WatchPullRequests::Failures;
                project::insert(tx, &row)?;
                Ok::<_, huntaway_store::Error>(row)
            })
            .map_err(sql)?;
        let wire = self
            .board
            .projects_get(&huntaway_protocol::domain::ProjectsGet { id: id.clone() })
            .map_err(fail)?;
        self.emit("project", "project", wire)?;
        Ok(row)
    }

    /// `Tasks.create` for the boards here: numbered, at the end of its column, on its profile's (or project's) first
    /// config, done ones resolved.
    pub fn create_task(&self, new: NewTask<'_>) -> SeedResult<String> {
        let id = new_id();
        self.db
            .tx(|tx| {
                let now = now_timestamp();
                let place = match new.project_id {
                    Some(p) => project::get(tx, p)?.map(|p| (p.profile_id.clone(), Some(p))),
                    None => new.profile_id.map(|p| (p.to_owned(), None)),
                };
                let Some((profile_id, project)) = place else {
                    return Err(huntaway_store::Error::Startup(
                        "no such project or profile".into(),
                    ));
                };
                let mut row = TaskRow::new(&id, &profile_id, new.title.trim(), &now);
                row.description = new.description.to_owned();
                row.status = new.status;
                if new.status == Status::Done {
                    row.resolution = Some(huntaway_store::rows::json::Resolution::Done);
                    row.done_at = Some(now.clone());
                }
                row.labels = DocumentLabel::ALL
                    .iter()
                    .copied()
                    .filter(|l| new.labels.contains(l))
                    .collect();
                row.external_links = Some(vec![]);
                // The project's configs, else the profile's, that are still there: the first.
                let own = project
                    .as_ref()
                    .and_then(|p| p.claude_config_ids.clone())
                    .unwrap_or_default();
                let ids = if own.is_empty() {
                    profile::get(tx, &profile_id)?
                        .map(|p| p.claude_config_ids)
                        .unwrap_or_default()
                } else {
                    own
                };
                row.claude_config_id = ids
                    .into_iter()
                    .find(|c| agent_config::get(tx, c).ok().flatten().is_some());
                match &project {
                    Some(p) => {
                        row.project_id = Some(p.id.clone());
                        row.use_worktree = p.use_worktrees && p.is_git;
                        row.number = project::take_number(tx, &p.id)?;
                    }
                    None => {
                        row.task_type = Some(huntaway_store::rows::json::TaskType::Scratch);
                        row.number =
                            task::next_projectless_number(tx, &profile_id, Family::Scratch)?;
                    }
                }
                row.position = task::end_position(tx, row.project_id.as_deref(), row.status)?;
                task::insert(tx, &row)
            })
            .map_err(sql)?;
        self.task_changed(&id)?;
        Ok(id)
    }

    /// `Tasks.change`: `change` applied to the row, which is written with a new `updated_at`.
    pub fn change_task(&self, id: &str, change: impl FnOnce(&mut TaskRow)) -> SeedResult<()> {
        self.db
            .tx(|tx| {
                let Some(mut row) = task::get(tx, id)? else {
                    return Err(huntaway_store::Error::Startup(format!("no task {id}")));
                };
                change(&mut row);
                row.updated_at = now_timestamp();
                task::update(tx, &row)
            })
            .map_err(sql)?;
        self.task_changed(id)
    }

    /// A task's document file kept as its first version, closed, as a turn's end keeps it (`TaskDocuments.turnEnded`).
    pub fn keep_document(
        &self,
        id: &str,
        label: DocumentLabel,
        file: &str,
        content: &str,
    ) -> SeedResult<()> {
        let folder = self.data.documents(id);
        std::fs::create_dir_all(&folder)
            .map_err(|e| format!("creating {}: {e}", folder.display()))?;
        std::fs::write(folder.join(file), content).map_err(|e| format!("writing {file}: {e}"))?;
        self.db
            .tx(|tx| {
                let now = now_timestamp();
                document::insert(
                    tx,
                    &DocumentRow {
                        task_id: id.to_owned(),
                        label: label.as_str().to_owned(),
                        version: 1,
                        content: content.to_owned(),
                        open: false,
                        created_at: now.clone(),
                        updated_at: now,
                    },
                )?;
                let Some(mut row) = task::get(tx, id)? else {
                    return Err(huntaway_store::Error::Startup(format!("no task {id}")));
                };
                let now = now_timestamp();
                row.document_at = Some(now.clone());
                row.updated_at = now;
                task::update(tx, &row)
            })
            .map_err(sql)?;
        self.task_changed(id)
    }

    /// The demo board (`seedDemo`), unless this host has profiles already: a "Default" profile on the `~/.claude`
    /// config, a "Demo" project (key `DEMO`) in `<data dir>/demo` with its README, its sample tasks in each column (the
    /// one at work with its todo list, and one done a week ago, so archived), a plan, a diagram and an artifact with a
    /// version of each, and a scratch task.
    pub async fn demo(&self) -> SeedResult<()> {
        if !self.db.read(profile::list).map_err(sql)?.is_empty() {
            return Ok(());
        }
        let Some(profile) = self.ensure_profile("Default", "~/.claude")? else {
            return Ok(());
        };
        let repo = self.data.root.join("demo");
        std::fs::create_dir_all(&repo).map_err(|e| format!("creating {}: {e}", repo.display()))?;
        std::fs::write(repo.join("README.md"), DEMO_README).map_err(|e| e.to_string())?;
        let project = self
            .create_project(&profile, "Demo", "DEMO", &repo, None, Some(false))
            .await?;
        let in_project = |title, description, status, labels| NewTask {
            project_id: Some(&project.id),
            profile_id: None,
            title,
            description,
            status,
            labels,
        };
        let mut working = None;
        for (title, description, status) in TASKS {
            let id = self.create_task(in_project(title, description, *status, vec![]))?;
            if *status == Status::InProgress && working.is_none() {
                working = Some(id);
            }
        }
        if let Some(id) = working {
            self.change_task(&id, |t| {
                t.todos = Some(
                    DEMO_TODOS
                        .iter()
                        .map(|(text, status)| Todo {
                            text: (*text).to_owned(),
                            status: *status,
                            extra: Default::default(),
                        })
                        .collect(),
                )
            })?;
        }
        // Done for longer than the board keeps it in Done, so it's archived.
        let old = self.create_task(in_project(
            "Shipped last week",
            "Tasks done for two days are archived: they leave the board for the list view's Archived section.",
            Status::Done,
            vec![],
        ))?;
        let week_ago = timestamp(chrono::Utc::now() - chrono::Duration::days(7));
        self.change_task(&old, |t| t.done_at = Some(week_ago))?;
        for (label, title, description, file, document) in DOCUMENTS {
            let id = self.create_task(in_project(
                title,
                description,
                Status::InReview,
                vec![*label],
            ))?;
            self.keep_document(&id, *label, file, document)?;
        }
        // A scratch task, in no project, on the profile's board.
        self.create_task(NewTask {
            project_id: None,
            profile_id: Some(&profile),
            title: "Try a scratch task",
            description: "A scratch task isn't in a project: its agent works in its own folder, with no repository. Ask it anything, or have it look across the board.",
            status: Status::Todo,
            labels: vec![],
        })?;
        tracing::info!("seeded the demo project in {}", repo.display());
        Ok(())
    }

    /// The test board of `scripts/test-server.sh --seed`: an agent config "test" on `config_dir`, a "test" profile on
    /// it with `model` as its default, and a project "Test" (key `TES`) on `repo`. Gives the profile and the project.
    pub async fn test_board(
        &self,
        config_dir: &str,
        model: &str,
        repo: &Path,
    ) -> SeedResult<(String, String)> {
        let config = self.create_config("test", config_dir)?;
        let profile = self.create_profile("test", &[config], Some(model))?;
        let project = self
            .create_project(&profile, "Test", "TES", repo, None, None)
            .await?;
        Ok((profile, project.id))
    }

    /// The profiles `--profile NAME=DIR` asks for, made if missing (`Profiles.ensureFromConfig`).
    pub fn ensure_profiles(&self, profiles: &[(String, PathBuf)]) -> SeedResult<()> {
        for (name, dir) in profiles {
            let dir_text = dir.to_string_lossy();
            if self.ensure_profile(name, &dir_text)?.is_none() {
                continue;
            }
            tracing::info!("made profile {name} with the Claude config in {dir_text}");
            if !dir.is_dir() {
                tracing::warn!("profile {name}'s Claude config {dir_text} isn't a directory here");
            }
        }
        Ok(())
    }
}
