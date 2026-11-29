//! The board's database, read: a narrow read-only module over rusqlite against the schema the TS server made and
//! migrated (apps/server/src/platform/Migrations.ts). It never migrates or writes (`query_only`).
//!
//! Stand-in: the store agent's crate `huntaway-store` (the schema, its migrations and the data folder's files,
//! byte-compatible with TS) replaces this module after merge. Until then it reads only what the RPCs the Rust server
//! answers need, the way the TS repositories read it: tasks (apps/server/src/tasks/TaskRepo.ts, TaskRefs.ts), pens
//! (PenRepo.ts), projects (projects/ProjectRepo.ts), profiles and agent configs (profiles/ProfileRepo.ts,
//! AgentConfigRepo.ts, AgentConfigs.ts), host settings (settings/HostSettings.ts), usage (profiles/Usage.ts) and the
//! board's approvals (permissions/PermissionRepo.ts, Permissions.ts), and the snapshot over them all (board/Board.ts).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use huntaway_protocol::domain::approval::fits;
use huntaway_protocol::domain::host_settings::{EXPERIMENTS, HOST_EFFORTS};
use huntaway_protocol::domain::task::{Status, key_letter};
use huntaway_protocol::domain::{
    AgentConfig, Approval, BoardSnapshot, HostEffort, HostRole, HostSettings, Pen, PenColor,
    Profile, Project, ProjectsGet, ProjectsList, StatusScripts, Steer, Task, TaskFilter,
    TaskRestack, TerminalTool, Usage, WatchPullRequests,
};
use huntaway_protocol::errors::RpcError;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OpenFlags, Row, params_from_iter};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Why a read failed: an error a method answers with (`NotFound`), or a defect (a database that can't be read, a row
/// that doesn't decode), which the RPC answers with as a `Die`.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    Error(RpcError),
    Defect(String),
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

impl From<RpcError> for Fail {
    fn from(e: RpcError) -> Self {
        Fail::Error(e)
    }
}

/// The board's database, read through one connection.
pub struct Db {
    conn: Mutex<Connection>,
    /// The home folder `~` in a config's folder stands for (`settings_api_url`); none for a test's database, which
    /// reads no config folder.
    home: Option<PathBuf>,
}

impl Db {
    /// The data folder's `board.db`, as the TS server left it. Fails if there is none: this never makes one.
    pub fn open(path: &Path) -> Result<Db, Fail> {
        if !path.is_file() {
            return Err(Fail::Defect(format!(
                "no database at {}: start the TS server on this data folder once to make it",
                path.display()
            )));
        }
        // Read-write flags so that WAL's shared memory works; `query_only` refuses any write.
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA query_only = ON;")?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Ok(Db {
            conn: Mutex::new(conn),
            home: Some(home),
        })
    }

    /// An in-memory database made from `sql` (a `sqlite3 .dump`), for tests. It reads no config folder: every
    /// `settings_api_url` is null.
    pub fn from_sql(sql: &str) -> Result<Db, Fail> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(sql)?;
        conn.execute_batch("PRAGMA query_only = ON;")?;
        Ok(Db {
            conn: Mutex::new(conn),
            home: None,
        })
    }

    fn read<A>(&self, f: impl FnOnce(&Connection) -> Result<A, Fail>) -> Result<A, Fail> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Fail::Defect("database: a read panicked".into()))?;
        f(&conn)
    }

    /// Everything the board holds for this host, read in one transaction, as at `seq` (`Board.snapshot`).
    pub fn snapshot(&self, seq: i64) -> Result<BoardSnapshot, Fail> {
        self.read(|c| {
            let tx = c.unchecked_transaction()?;
            let profiles = profiles(c)?;
            let mut projects = vec![];
            let mut archived_projects = vec![];
            for profile in &profiles {
                for project in projects_of(c, &profile.id)? {
                    if project.archived_at.is_some() {
                        archived_projects.push(project);
                    } else {
                        projects.push(project);
                    }
                }
            }
            let configs = configs(c, self.home.as_deref())?;
            let snapshot = BoardSnapshot {
                r#type: Default::default(),
                seq,
                profiles,
                usage: usage(c)?,
                configs,
                projects,
                archived_projects,
                tasks: tasks_where(
                    c,
                    "WHERE (t.project_id IS NOT NULL OR t.task_type IS NOT 'routine') ORDER BY t.project_id, t.position, t.created_at",
                    &[],
                )?,
                pens: pens(c)?,
                settings: settings(c)?,
                approvals: approvals(c)?,
            };
            tx.finish()?;
            Ok(snapshot)
        })
    }

    /// `tasks.list`: `NotFound("project", id)` for a project that isn't here.
    pub fn tasks_list(&self, filter: &TaskFilter) -> Result<Vec<Task>, Fail> {
        let bit = |b: &Option<bool>| SqlValue::Integer(i64::from(*b == Some(true)));
        self.read(|c| match filter {
            TaskFilter::ByProject { project_id, kind } => {
                if !exists(c, "SELECT 1 FROM projects WHERE id = ?1", project_id)? {
                    return Err(RpcError::not_found("project", project_id.as_str()).into());
                }
                let kind = serde_json::to_value(kind.unwrap_or(huntaway_protocol::domain::task::TaskKind::Task))
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "task".into());
                tasks_where(
                    c,
                    "WHERE t.project_id = ?1 AND t.kind = ?2 ORDER BY t.position, t.created_at",
                    &[SqlValue::Text(project_id.clone()), SqlValue::Text(kind)],
                )
            }
            TaskFilter::ByProfile { profile_id, include_assistant } => tasks_where(
                c,
                "WHERE t.profile_id = ?1 AND t.kind = 'task' AND (?2 OR t.task_type IS NOT 'assistant')
                   AND t.task_type IS NOT 'routine' AND t.task_type IS NOT 'pens' AND t.task_type IS NOT 'pen'
                 ORDER BY t.project_id, t.position",
                &[SqlValue::Text(profile_id.clone()), bit(include_assistant)],
            ),
            TaskFilter::Projectless { profile_id, include_assistant, include_pens, include_pen_threads } => tasks_where(
                c,
                "WHERE t.profile_id = ?1 AND t.project_id IS NULL AND t.kind = 'task'
                   AND (?2 OR t.task_type IS NOT 'assistant') AND t.task_type IS NOT 'routine'
                   AND (?3 OR t.task_type IS NOT 'pens') AND (?4 OR t.task_type IS NOT 'pen')
                 ORDER BY t.position",
                &[
                    SqlValue::Text(profile_id.clone()),
                    bit(include_assistant),
                    bit(include_pens),
                    bit(include_pen_threads),
                ],
            ),
        })
    }

    /// `tasks.get`: by id; by key (`HE-2`, any case), the project's or one it had before, or `G-n`, `S-n`, `A-n` for a
    /// profile's tasks in no project; either as `<profile>:<ref>` (`TaskRefs.resolve`). `NotFound("task", ref)` when
    /// none, or when a key names tasks on several boards.
    pub fn tasks_get(&self, reference: &str) -> Result<Task, Fail> {
        self.read(|c| resolve(c, reference))
    }

    /// `profiles.list`: oldest first.
    pub fn profiles_list(&self) -> Result<Vec<Profile>, Fail> {
        self.read(profiles)
    }

    /// `configs.list`: as the snapshot has them.
    pub fn configs_list(&self) -> Result<Vec<AgentConfig>, Fail> {
        self.read(|c| configs(c, self.home.as_deref()))
    }

    /// `host.settings`.
    pub fn host_settings(&self) -> Result<HostSettings, Fail> {
        self.read(settings)
    }

    /// `host.usage`: what is known without fetching.
    pub fn usage(&self) -> Result<Vec<Usage>, Fail> {
        self.read(usage)
    }

    /// `projects.list`: a profile's projects by name, its archived ones with `archived: true`. `NotFound("profile", id)`
    /// for a profile that isn't here.
    pub fn projects_list(&self, payload: &ProjectsList) -> Result<Vec<Project>, Fail> {
        self.read(|c| {
            if !exists(
                c,
                "SELECT 1 FROM profiles WHERE id = ?1",
                &payload.profile_id,
            )? {
                return Err(RpcError::not_found("profile", payload.profile_id.as_str()).into());
            }
            let archived = payload.archived == Some(true);
            Ok(projects_of(c, &payload.profile_id)?
                .into_iter()
                .filter(|p| p.archived_at.is_some() == archived)
                .collect())
        })
    }

    /// `projects.get`, as stored. (The TS server looks at the folder again first, `is_git` and `has_commits`, and writes
    /// a change; a read-only server can't.)
    pub fn projects_get(&self, payload: &ProjectsGet) -> Result<Project, Fail> {
        self.read(|c| {
            let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = ?1");
            let mut stmt = c.prepare(&sql)?;
            let mut rows = stmt.query([&payload.id])?;
            match rows.next()? {
                Some(row) => project(row),
                None => Err(RpcError::not_found("project", payload.id.as_str()).into()),
            }
        })
    }
}

// ---- columns ---------------------------------------------------------------------------------------------------

/// A JSON TEXT column read leniently (`JsonColumn`): null, text that does not parse, or a value that does not fit
/// reads as `fallback`. What fits is written back in the type's order, unknown keys dropped, as Effect re-encodes it.
fn json_col<T: DeserializeOwned>(text: Option<String>, fallback: T) -> T {
    text.and_then(|t| serde_json::from_str::<T>(&t).ok())
        .unwrap_or(fallback)
}

/// An INTEGER 0/1 column (`Bit`): anything but 0 is true.
fn bit(row: &Row, col: &str) -> Result<bool, Fail> {
    Ok(row.get::<_, i64>(col)? != 0)
}

/// A nullable INTEGER 0/1 column (`NullableBit`).
fn nullable_bit(row: &Row, col: &str) -> Result<Option<bool>, Fail> {
    Ok(row.get::<_, Option<i64>>(col)?.map(|n| n != 0))
}

/// A TEXT column of one of a contract's literals (`Status`, `PermissionMode`…): a value it doesn't list fails the row,
/// as decoding it does in TS.
fn literal<T: DeserializeOwned>(row: &Row, col: &str) -> Result<T, Fail> {
    let text: String = row.get(col)?;
    serde_json::from_value(Value::String(text.clone()))
        .map_err(|_| Fail::Defect(format!("{col}: unexpected value {text:?}")))
}

fn nullable_literal<T: DeserializeOwned>(row: &Row, col: &str) -> Result<Option<T>, Fail> {
    match row.get::<_, Option<String>>(col)? {
        None => Ok(None),
        Some(text) => serde_json::from_value(Value::String(text.clone()))
            .map(Some)
            .map_err(|_| Fail::Defect(format!("{col}: unexpected value {text:?}"))),
    }
}

fn exists(c: &Connection, sql: &str, id: &str) -> Result<bool, Fail> {
    Ok(c.prepare(sql)?.exists([id])?)
}

fn collect<A>(
    c: &Connection,
    sql: &str,
    params: &[SqlValue],
    f: impl Fn(&Row) -> Result<A, Fail>,
) -> Result<Vec<A>, Fail> {
    let mut stmt = c.prepare(sql)?;
    let mut rows = stmt.query(params_from_iter(params.iter()))?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        out.push(f(row)?);
    }
    Ok(out)
}

// ---- tasks -----------------------------------------------------------------------------------------------------

/// A task with its project's key and its queue and steer rows (TaskRepo's `SELECT_TASK`).
const SELECT_TASK: &str = "SELECT t.*, p.key AS project_key,
  (SELECT json_group_array(json_object('text', q.text, 'source', q.source, 'automation_run_id', q.automation_run_id))
     FROM (SELECT * FROM task_queue WHERE task_id = t.id ORDER BY seq) q) AS queue_rows,
  (SELECT json_group_array(json_object('id', s.id, 'run_id', s.run_id, 'text', s.text, 'source', s.source,
                                       'automation_run_id', s.automation_run_id, 'written', s.written))
     FROM (SELECT * FROM task_steers WHERE task_id = t.id ORDER BY seq) s) AS steer_rows
FROM tasks t LEFT JOIN projects p ON p.id = t.project_id";

#[derive(Deserialize)]
struct QueueRow {
    text: String,
}

#[derive(Deserialize)]
struct SteerRow {
    id: String,
    run_id: String,
    text: String,
    source: String,
    automation_run_id: Option<String>,
    written: i64,
}

/// Whether a message counts as another agent's rather than the user's (`fromAgent`).
fn from_agent(source: &str, text: &str) -> bool {
    source == "agent" || source == "routine" || (source == "automation" && !text.trim().is_empty())
}

fn tasks_where(c: &Connection, clause: &str, params: &[SqlValue]) -> Result<Vec<Task>, Fail> {
    collect(c, &format!("{SELECT_TASK} {clause}"), params, task)
}

/// The wire `Task` of a row (`toTask`): its key from its project's key and number, `queued_message` the queue's texts
/// joined with a blank line, and `steering` the steer rows.
fn task(row: &Row) -> Result<Task, Fail> {
    let text = |col: &str| row.get::<_, Option<String>>(col);
    let kind = literal(row, "kind")?;
    let task_type = nullable_literal(row, "task_type")?;
    let project_id: Option<String> = text("project_id")?;
    let group_name: Option<String> = text("group_name")?;
    let work_dir: Option<String> = text("work_dir")?;
    let number: i64 = row.get("number")?;
    let project_key: Option<String> = text("project_key")?;
    let letter = match &project_key {
        Some(key) => key.clone(),
        None => key_letter(
            kind,
            task_type,
            work_dir.as_deref(),
            project_id.as_deref(),
            group_name.as_deref(),
        )
        .to_owned(),
    };
    let queued: Vec<String> = json_col::<Vec<QueueRow>>(text("queue_rows")?, vec![])
        .into_iter()
        .map(|q| q.text)
        .filter(|t| !t.is_empty())
        .collect();
    let steering = json_col::<Vec<SteerRow>>(text("steer_rows")?, vec![])
        .into_iter()
        .map(|s| Steer {
            from_agent: from_agent(&s.source, &s.text),
            routine_runs: s.automation_run_id.map(|r| vec![r]),
            routine: (s.source == "routine" || s.source == "automation").then_some(true),
            id: s.id,
            text: s.text,
            run_id: s.run_id,
            written: s.written != 0,
        })
        .collect();
    let restack = text("restack")?.and_then(|r| TaskRestack::parse(&r));
    Ok(Task {
        id: row.get("id")?,
        profile_id: row.get("profile_id")?,
        kind,
        parent_id: text("parent_id")?,
        task_type,
        labels: json_col(text("labels")?, vec![]),
        number,
        key: format!("{letter}-{number}"),
        pen_id: text("pen_id")?,
        fanout_id: text("fanout_id")?,
        created_by: text("created_by")?,
        lead_id: Some(text("lead_id")?),
        learning_subject_id: Some(text("learning_subject_id")?),
        position: row.get("position")?,
        title: row.get("title")?,
        title_pinned: bit(row, "title_pinned")?,
        description: row.get("description")?,
        status: literal(row, "status")?,
        resolution: nullable_literal(row, "resolution")?,
        done_at: text("done_at")?,
        attention_reason: text("attention_reason")?,
        starred: bit(row, "starred")?,
        remind_at: text("remind_at")?,
        reminder: text("reminder")?,
        preview_url: text("preview_url")?,
        pr_url: text("pr_url")?,
        pr_checks: json_col(text("pr_checks")?, None),
        external_links: json_col(text("external_links")?, vec![]),
        todos: json_col(text("todos")?, vec![]),
        tracked: json_col(text("tracked")?, vec![]),
        context: json_col(text("context")?, None),
        document_at: text("document_at")?,
        cost_usd: row.get("cost_usd")?,
        last_activity_at: row.get("last_activity_at")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        use_worktree: bit(row, "use_worktree")?,
        worktree_path: text("worktree_path")?,
        worktree_state: literal(row, "worktree_state")?,
        worktree_error: text("worktree_error")?,
        branch: text("branch")?,
        base_branch: text("base_branch")?,
        set_branch: Some(text("set_branch")?),
        start_from: json_col(text("start_from")?, None),
        merges_into: text("merges_into")?,
        carries: json_col(text("carries")?, None),
        restack,
        github_stack: row.get("github_stack")?,
        stack_title: text("stack_title")?,
        stack_description: text("stack_description")?,
        stack_pinned: bit(row, "stack_pinned")?,
        stack_run: text("stack_run")?,
        merging: bit(row, "merging")?,
        remerge: bit(row, "remerge")?,
        merge_approval: nullable_literal(row, "merge_approval")?,
        depends_on: json_col(text("depends_on")?, vec![]),
        waiting: bit(row, "waiting")?,
        session_id: text("session_id")?,
        running: bit(row, "running")?,
        run_started_at: text("run_started_at")?,
        steerable: bit(row, "steerable")?,
        limit_reset_at: text("limit_reset_at")?,
        model_fallback: Some(json_col(text("model_fallback")?, None)),
        agent_wait: json_col(text("agent_wait")?, None),
        background_work: json_col(text("background_work")?, None),
        servers: json_col(text("servers")?, vec![]),
        queued_message: if queued.is_empty() {
            None
        } else {
            Some(queued.join("\n\n"))
        },
        steering,
        model: text("model")?,
        effort: nullable_literal(row, "effort")?,
        permission_mode: nullable_literal(row, "permission_mode")?,
        output_style: Some(text("output_style")?),
        claude_config_id: text("claude_config_id")?,
        auto_allow: json_col(text("auto_allow")?, vec![]),
        review: json_col(text("review")?, None),
        review_unread: Some(bit(row, "review_unread")?),
        summaries: json_col(text("summaries")?, vec![]),
        rewind: json_col(text("rewind")?, None),
        project_id,
        group_name,
        work_dir,
    })
}

fn task_by_id(c: &Connection, id: &str) -> Result<Option<Task>, Fail> {
    Ok(
        tasks_where(c, "WHERE t.id = ?1", &[SqlValue::Text(id.to_owned())])?
            .into_iter()
            .next(),
    )
}

/// `TaskRefs.resolve` with no caller's profile (every board reached, the RPC's case).
fn resolve(c: &Connection, reference: &str) -> Result<Task, Fail> {
    let not_found = || Fail::Error(RpcError::not_found("task", reference));
    let text = reference.trim();
    // The boards: every profile, oldest first, or the one named before a colon.
    let all: Vec<(String, String)> = collect(
        c,
        "SELECT id, name FROM profiles ORDER BY created_at",
        &[],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut boards = all.clone();
    let mut rest = text;
    if let Some(colon) = text.find(':').filter(|&i| i > 0) {
        let name = &text[..colon];
        if let Some(named) = all.iter().find(|(id, n)| same_text(n, name) || id == name) {
            rest = text[colon + 1..].trim();
            boards.retain(|(id, _)| id == &named.0);
        }
    }
    if let Some(t) = task_by_id(c, rest)?
        && boards.iter().any(|(id, _)| id == &t.profile_id)
    {
        return Ok(t);
    }
    let Some(dash) = rest.rfind('-').filter(|&d| d > 0) else {
        return Err(not_found());
    };
    let (key, n) = (&rest[..dash], &rest[dash + 1..]);
    let Some(n) = js_integer(n) else {
        return Err(not_found());
    };
    let mut found = vec![];
    for (board, _) in &boards {
        if let Some(t) = on_board(c, board, key, n)? {
            found.push(t);
        }
    }
    if found.len() == 1 {
        Ok(found.remove(0))
    } else {
        Err(not_found())
    }
}

/// What `Number(n)` gives for text matching `/^[+-]?\d+$/`, as a whole number.
fn js_integer(n: &str) -> Option<f64> {
    let digits = n.strip_prefix(['+', '-']).unwrap_or(n);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<f64>().ok()
}

fn same_text(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The task with key `key-n` on board `profile` (`TaskRefs.onBoard`). Two found by a key two projects once shared are
/// a guess either way: none.
fn on_board(c: &Connection, profile: &str, key: &str, n: f64) -> Result<Option<Task>, Fail> {
    let number = SqlValue::Real(n);
    let projectless = |types: &str| {
        tasks_where(
            c,
            &format!("WHERE t.profile_id = ?1 AND t.project_id IS NULL AND t.kind = 'task' AND {types} AND t.number = ?2"),
            &[SqlValue::Text(profile.to_owned()), number.clone()],
        )
        .map(|v| v.into_iter().next())
    };
    if same_text(key, "G") {
        return projectless("t.group_name IS NOT NULL");
    }
    if same_text(key, "S") {
        return projectless("t.task_type IN ('scratch', 'pens', 'pen', 'learning')");
    }
    if same_text(key, "A") {
        return projectless("t.task_type IN ('assistant', 'routine')");
    }
    let projects: Vec<(String, String, String)> = collect(
        c,
        "SELECT id, key, former_keys FROM projects WHERE profile_id = ?1 ORDER BY created_at",
        &[SqlValue::Text(profile.to_owned())],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        },
    )?;
    let mut here = vec![];
    for (id, project_key, former) in projects {
        let former: Vec<String> = json_col(Some(former), vec![]);
        if !same_text(&project_key, key) && !former.iter().any(|f| same_text(f, key)) {
            continue;
        }
        let found = tasks_where(
            c,
            "WHERE t.project_id = ?1 AND t.kind = 'task' AND t.number = ?2 ORDER BY t.position, t.created_at LIMIT 1",
            &[SqlValue::Text(id), number.clone()],
        )?;
        here.extend(found);
    }
    if here.len() > 1 {
        return Err(Fail::Error(RpcError::not_found(
            "task",
            format!("{key}-{}", js_number_text(n)),
        )));
    }
    Ok(here.into_iter().next())
}

/// A whole number as JavaScript writes it in a template string.
fn js_number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

// ---- projects --------------------------------------------------------------------------------------------------

const PROJECT_COLUMNS: &str = "id, profile_id, name, key, former_keys, repo_path, scratch_path, worktrees_root, base_branch,
  setup_script, teardown_script, copy_files, link_folders, status_script, status_scripts, use_worktrees, is_git, has_commits,
  setup_task_id, permission_mode, model, output_style, claude_config_ids, auto_review, done_when_merged, use_workflows,
  pull_requests, review_rounds, reviewers, auto_summary, summarizers, merge_approval, require_pr_approval, start_prompt,
  review_prompt, merge_prompt, group_name, archived_at, github_account, watch_pull_requests, pr_preview_url, created_at";

/// A profile's projects, archived ones too, by name whatever its case (`ProjectRepo.list`).
fn projects_of(c: &Connection, profile_id: &str) -> Result<Vec<Project>, Fail> {
    collect(
        c,
        &format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE profile_id = ?1 ORDER BY name COLLATE NOCASE, rowid"
        ),
        &[SqlValue::Text(profile_id.to_owned())],
        project,
    )
}

/// `status_scripts`: a script per status; a stored value that isn't one (a script that isn't text) reads as `{}`, and
/// keys that aren't statuses are dropped.
fn status_scripts(text: Option<String>) -> StatusScripts {
    let stored: Map<String, Value> = json_col(text, Map::new());
    let mut out = Map::new();
    for (k, v) in stored {
        if Status::parse(&k).is_none() {
            continue;
        }
        if !v.is_string() {
            out = Map::new();
            break;
        }
        out.insert(k, v);
    }
    serde_json::from_value(Value::Object(out)).unwrap_or_else(|_| {
        serde_json::from_value(Value::Object(Map::new())).expect("an empty StatusScripts")
    })
}

fn project(row: &Row) -> Result<Project, Fail> {
    let text = |col: &str| row.get::<_, Option<String>>(col);
    let watch: WatchPullRequests = literal(row, "watch_pull_requests")?;
    Ok(Project {
        id: row.get("id")?,
        profile_id: row.get("profile_id")?,
        name: row.get("name")?,
        key: row.get("key")?,
        former_keys: json_col(text("former_keys")?, vec![]),
        repo_path: row.get("repo_path")?,
        scratch_path: row.get("scratch_path")?,
        worktrees_root: row.get("worktrees_root")?,
        base_branch: text("base_branch")?,
        setup_script: row.get("setup_script")?,
        teardown_script: row.get("teardown_script")?,
        copy_files: row.get("copy_files")?,
        link_folders: row.get("link_folders")?,
        status_script: row.get("status_script")?,
        status_scripts: status_scripts(text("status_scripts")?),
        use_worktrees: bit(row, "use_worktrees")?,
        is_git: bit(row, "is_git")?,
        has_commits: bit(row, "has_commits")?,
        setup_task_id: text("setup_task_id")?,
        permission_mode: nullable_literal(row, "permission_mode")?,
        model: text("model")?,
        output_style: Some(text("output_style")?),
        claude_config_ids: json_col(text("claude_config_ids")?, None),
        auto_review: bit(row, "auto_review")?,
        done_when_merged: bit(row, "done_when_merged")?,
        use_workflows: bit(row, "use_workflows")?,
        pull_requests: bit(row, "pull_requests")?,
        review_rounds: row.get("review_rounds")?,
        reviewers: json_col(text("reviewers")?, vec![]),
        auto_summary: bit(row, "auto_summary")?,
        summarizers: json_col(text("summarizers")?, vec![]),
        merge_approval: nullable_bit(row, "merge_approval")?,
        require_pr_approval: nullable_bit(row, "require_pr_approval")?,
        start_prompt: text("start_prompt")?,
        review_prompt: text("review_prompt")?,
        merge_prompt: text("merge_prompt")?,
        group_name: text("group_name")?,
        archived_at: text("archived_at")?,
        github_account: text("github_account")?,
        watch_pull_requests: watch,
        pr_preview_url: text("pr_preview_url")?,
        created_at: row.get("created_at")?,
    })
}

// ---- profiles and agent configs --------------------------------------------------------------------------------

/// Every profile, oldest first, those made in the same millisecond in the order they were added (`ProfileRepo.list`).
fn profiles(c: &Connection) -> Result<Vec<Profile>, Fail> {
    collect(
        c,
        "SELECT id, name, claude_config_ids, default_model, default_output_style, agent_access, github_account, clone_dir,
           asana_user, asana_enabled, limit_wait, limit_switch, reviewers, summarizers, merge_approval, require_pr_approval,
           assistant_host, assistant_config_id, threads_config_id, telemetry, telemetry_titles, tint, created_at
         FROM profiles ORDER BY created_at, rowid",
        &[],
        |row| {
            let text = |col: &str| row.get::<_, Option<String>>(col);
            Ok(Profile {
                id: row.get("id")?,
                name: row.get("name")?,
                claude_config_ids: json_col(text("claude_config_ids")?, vec![]),
                default_model: text("default_model")?,
                default_output_style: Some(text("default_output_style")?),
                agent_access: json_col(text("agent_access")?, vec![]),
                github_account: text("github_account")?,
                clone_dir: text("clone_dir")?,
                asana_user: text("asana_user")?,
                asana_enabled: bit(row, "asana_enabled")?,
                limit_wait: bit(row, "limit_wait")?,
                limit_switch: bit(row, "limit_switch")?,
                reviewers: json_col(text("reviewers")?, vec![]),
                summarizers: json_col(text("summarizers")?, vec![]),
                merge_approval: bit(row, "merge_approval")?,
                require_pr_approval: bit(row, "require_pr_approval")?,
                assistant_host: text("assistant_host")?,
                assistant_config_id: text("assistant_config_id")?,
                threads_config_id: text("threads_config_id")?,
                telemetry: bit(row, "telemetry")?,
                telemetry_titles: bit(row, "telemetry_titles")?,
                tint: text("tint")?,
                created_at: row.get("created_at")?,
            })
        },
    )
}

/// Every agent config by name whatever its case, then age, as the wire has it (`AgentConfigs.list`): a command only
/// for an ACP config, the proxy URL only for Claude Code's, and its folder's settings.json's `ANTHROPIC_BASE_URL`.
fn configs(c: &Connection, home: Option<&Path>) -> Result<Vec<AgentConfig>, Fail> {
    collect(
        c,
        "SELECT id, name, config_dir, agent, command, show_usage, restart_window, api_url, api_key IS NOT NULL AS has_api_key,
           management_key IS NOT NULL AS has_management_key, created_at
         FROM agent_configs ORDER BY name COLLATE NOCASE, created_at",
        &[],
        |row| {
            let agent: huntaway_protocol::domain::profile::Agent = literal(row, "agent")?;
            let claude = agent == huntaway_protocol::domain::profile::Agent::Claude;
            let acp = agent == huntaway_protocol::domain::profile::Agent::Acp;
            let config_dir: String = row.get("config_dir")?;
            Ok(AgentConfig {
                id: row.get("id")?,
                name: row.get("name")?,
                settings_api_url: if claude { home.and_then(|h| settings_base_url(&config_dir, h)) } else { None },
                config_dir,
                agent,
                command: Some(if acp { row.get("command")? } else { None }),
                show_usage: bit(row, "show_usage")?,
                restart_window: bit(row, "restart_window")?,
                api_url: if claude { row.get("api_url")? } else { None },
                has_api_key: bit(row, "has_api_key")?,
                has_management_key: bit(row, "has_management_key")?,
                created_at: row.get("created_at")?,
            })
        },
    )
}

/// `~` and `~/…` as the home folder (`expandTilde`).
fn expand_tilde(path: &str, home: &Path) -> PathBuf {
    let p = path.trim();
    if p == "~" {
        return home.to_path_buf();
    }
    match p.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(p),
    }
}

/// The http(s) `env.ANTHROPIC_BASE_URL` of the config folder's settings.json, without trailing slashes
/// (`settingsBaseUrl`); null when there is none or the file doesn't read.
fn settings_base_url(config_dir: &str, home: &Path) -> Option<String> {
    let dir = if config_dir.trim().is_empty() {
        "~/.claude"
    } else {
        config_dir
    };
    let text = std::fs::read_to_string(expand_tilde(dir, home).join("settings.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let env = value.get("env")?;
    let url = match env.get("ANTHROPIC_BASE_URL") {
        Some(Value::String(s)) => s.trim(),
        _ => return None,
    };
    let lower = url.to_ascii_lowercase();
    let after = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    if after.is_empty() || after.starts_with('/') {
        return None;
    }
    Some(url.trim_end_matches('/').to_owned())
}

/// What is known of usage without fetching (`Usage.snapshot`): this server fetches none, so an empty entry for each
/// config that shows its usage (an ACP agent's never does).
fn usage(c: &Connection) -> Result<Vec<Usage>, Fail> {
    collect(
        c,
        "SELECT id FROM agent_configs WHERE show_usage != 0 AND agent != 'acp' ORDER BY name COLLATE NOCASE, created_at",
        &[],
        |row| Ok(Usage::empty(&row.get::<_, String>(0)?)),
    )
}

// ---- pens, settings, approvals ---------------------------------------------------------------------------------

/// Every pen, by profile and place (`PenRepo.all`), with how many tasks it holds.
fn pens(c: &Connection) -> Result<Vec<Pen>, Fail> {
    collect(
        c,
        "SELECT p.id, p.profile_id, p.name, p.position, p.active, p.thread_id, p.color, p.created_at, p.updated_at,
           (SELECT COUNT(*) FROM tasks t WHERE t.pen_id = p.id AND t.kind = 'task') AS task_count
         FROM pens p ORDER BY p.profile_id, p.position, p.created_at",
        &[],
        |row| {
            let color: String = row.get("color")?;
            let color = PenColor::parse(&color).unwrap_or(PenColor::ALL[0]);
            Ok(Pen {
                id: row.get("id")?,
                profile_id: row.get("profile_id")?,
                name: row.get("name")?,
                position: row.get("position")?,
                active: bit(row, "active")?,
                thread_id: row.get("thread_id")?,
                color,
                created_at: row.get("created_at")?,
                updated_at: row.get("updated_at")?,
                task_count: row.get("task_count")?,
            })
        },
    )
}

/// The host's settings (`HostSettings.get`): stored values read leniently, one that doesn't fit ignored.
fn settings(c: &Connection) -> Result<HostSettings, Fail> {
    let rows: Vec<(String, String)> = collect(c, "SELECT key, value FROM settings", &[], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    let text = |key: &str| rows.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let one_of = |key: &str, allowed: &[&str]| text(key).filter(|v| allowed.contains(&v.as_str()));
    Ok(HostSettings {
        default_model: text("default_model"),
        default_effort: one_of("default_effort", &HOST_EFFORTS).and_then(|e| HostEffort::parse(&e)),
        default_permission_mode: text("default_permission_mode")
            .and_then(|v| serde_json::from_value(Value::String(v)).ok()),
        scratch_host: text("scratch_host"),
        terminal_tools: json_col::<Vec<TerminalTool>>(text("terminal_tools"), vec![]),
        public_url: text("public_url"),
        release_prereleases: text("release_prereleases").as_deref() == Some("true"),
        socks_proxy: Some(text("socks_proxy")),
        settings_sync: text("settings_sync").as_deref() != Some("false"),
        experiments: Some(
            EXPERIMENTS
                .iter()
                .filter(|e| text(&format!("experiment_{e}")).as_deref() == Some("true"))
                .map(|e| (*e).to_owned())
                .collect(),
        ),
        role: Some(
            text("host_role")
                .and_then(|r| HostRole::parse(&r))
                .unwrap_or(HostRole::Projects),
        ),
    })
}

/// The board's own approvals (not tool prompts) still pending, oldest first (`Permissions.approvals`). A workflow's is
/// stored as an `automation` whose input names a workflow. One whose input doesn't read as an object, or whose tool
/// doesn't fit its kind, is left out, as the contract's decoding leaves it out.
fn approvals(c: &Connection) -> Result<Vec<Approval>, Fail> {
    let rows = collect(
        c,
        "SELECT id, task_id, tool_name, input, status, kind, note, created_at FROM permission_requests
         WHERE kind != 'tool' AND status = 'pending' ORDER BY created_at, rowid",
        &[],
        |row| {
            let input_text: String = row.get("input")?;
            let input: Value = serde_json::from_str(&input_text).unwrap_or(Value::String(input_text));
            let kind: String = row.get("kind")?;
            let shown = if kind == "automation" && input.get("workflow").is_some_and(|w| !w.is_null()) {
                "workflow".to_owned()
            } else {
                kind
            };
            let mut a = Map::new();
            a.insert("request_id".into(), Value::String(row.get("id")?));
            a.insert("status".into(), Value::String(row.get("status")?));
            a.insert("note".into(), row.get::<_, Option<String>>("note")?.map_or(Value::Null, Value::String));
            a.insert("task_id".into(), Value::String(row.get("task_id")?));
            a.insert("created_at".into(), Value::String(row.get("created_at")?));
            a.insert("kind".into(), Value::String(shown));
            a.insert("tool_name".into(), Value::String(row.get("tool_name")?));
            a.insert("input".into(), input);
            Ok(Value::Object(a))
        },
    )?;
    // One whose kind is a tool's, whose input isn't an object or doesn't read as its kind's, is left out.
    Ok(rows
        .into_iter()
        .filter(|a| {
            a.get("kind").and_then(Value::as_str) != Some("tool")
                && a.get("input").is_some_and(Value::is_object)
        })
        .filter(|a| {
            let kind = a.get("kind").and_then(Value::as_str).unwrap_or("");
            let tool = a.get("tool_name").and_then(Value::as_str).unwrap_or("");
            fits(kind, tool)
        })
        .filter_map(|a| serde_json::from_value::<Approval>(a).ok())
        .collect())
}
