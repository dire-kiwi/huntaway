//! `tasks`, with the queue (`task_queue`) and steer (`task_steers`) rows that hang off a task: `TaskRepo` and
//! packages/contracts/src/task.ts.
//!
//! A [`TaskRow`] is the whole row. The wire `Task` is the row without `context_detail`, `stack_input` and
//! `lost_background`, plus its `key` (from its project's key and number), `queued_message` (the queue rows' texts joined
//! with a blank line) and `steering` (the steer rows): [`queued_message`] works the second out.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use super::json::*;
use super::{insert_sql, update_sql};
use crate::Result;
use crate::columns::{Unread, bit, to_json, to_json_or};

/// A `tasks` row: every column, in table order. It serializes as its columns by name, JSON columns as their values: the
/// wire `Task` is read from that (in huntaway-server).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TaskRow {
    // identity and placement
    pub id: String,
    pub profile_id: String,
    pub project_id: Option<String>,
    pub kind: TaskKind,
    pub parent_id: Option<String>,
    pub group_name: Option<String>,
    pub created_by: Option<String>,
    pub task_type: Option<TaskType>,
    pub labels: Vec<DocumentLabel>,
    pub work_dir: Option<String>,
    pub document_at: Option<String>,
    pub number: i64,
    pub pen_id: Option<String>,
    pub fanout_id: Option<String>,
    pub position: f64,
    // what the user sees
    pub title: String,
    pub title_pinned: bool,
    pub description: String,
    pub status: Status,
    pub resolution: Option<Resolution>,
    pub done_at: Option<String>,
    pub attention_reason: Option<String>,
    pub starred: bool,
    pub remind_at: Option<String>,
    pub reminder: Option<String>,
    pub preview_url: Option<String>,
    pub pr_url: Option<String>,
    pub pr_checks: Option<PrChecks>,
    /// The next four: None is a null column, which reads as an empty list (`JsonColumn(…, [])`), kept apart from an
    /// empty list (`'[]'`) so a row written back is the same.
    pub external_links: Option<Vec<ExternalLink>>,
    pub todos: Option<Vec<Todo>>,
    pub tracked: Option<Vec<TrackedItem>>,
    pub context: Option<Context>,
    /// The breakdown of the context window (`ContextStatsRepo`), text as stored; not on the wire.
    pub context_detail: Option<String>,
    pub cost_usd: f64,
    pub last_activity_at: String,
    pub created_at: String,
    pub updated_at: String,
    // git and merging
    pub use_worktree: bool,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub base_branch: Option<String>,
    pub worktree_state: WorktreeState,
    pub worktree_error: Option<String>,
    pub start_from: Option<StartFrom>,
    pub merges_into: Option<String>,
    pub carries: Option<Carries>,
    /// `due` or `conflict`; any other text reads as None.
    pub restack: Option<Restack>,
    pub github_stack: Option<i64>,
    pub stack_title: Option<String>,
    pub stack_description: Option<String>,
    pub stack_pinned: bool,
    /// What a stack's title and description were last written from (`StackTitleRepo`); not on the wire.
    pub stack_input: Option<String>,
    pub stack_run: Option<String>,
    pub merging: bool,
    pub remerge: bool,
    pub merge_approval: Option<MergeApproval>,
    pub depends_on: Vec<String>,
    pub waiting: bool,
    // the agent and its run
    pub session_id: Option<String>,
    pub running: bool,
    pub run_started_at: Option<String>,
    pub limit_reset_at: Option<String>,
    pub agent_wait: Option<AgentWait>,
    pub background_work: Option<BackgroundWork>,
    pub servers: Option<Vec<TaskServer>>,
    /// Background work lost with a run (`TaskRepo.lostBackground`, the latest ten), JSON as stored; not on the wire.
    pub lost_background: Option<Value>,
    pub steerable: bool,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub permission_mode: Option<PermissionMode>,
    pub claude_config_id: Option<String>,
    pub auto_allow: Vec<String>,
    pub review: Option<Review>,
    pub summaries: Vec<ChangeSummary>,
    pub rewind: Option<Rewind>,
    // added by later migrations
    pub model_fallback: Option<ModelFallback>,
    pub review_unread: bool,
    pub output_style: Option<String>,
    pub lead_id: Option<String>,
    pub set_branch: Option<String>,
    pub learning_subject_id: Option<String>,
    /// The JSON columns that didn't read, kept as stored when the row is written back (`columns::Unread`).
    #[serde(skip)]
    pub unread: Unread,
}

/// The columns in table order.
pub const COLUMNS: &[&str] = &[
    "id",
    "profile_id",
    "project_id",
    "kind",
    "parent_id",
    "group_name",
    "created_by",
    "task_type",
    "labels",
    "work_dir",
    "document_at",
    "number",
    "pen_id",
    "fanout_id",
    "position",
    "title",
    "title_pinned",
    "description",
    "status",
    "resolution",
    "done_at",
    "attention_reason",
    "starred",
    "remind_at",
    "reminder",
    "preview_url",
    "pr_url",
    "pr_checks",
    "external_links",
    "todos",
    "tracked",
    "context",
    "context_detail",
    "cost_usd",
    "last_activity_at",
    "created_at",
    "updated_at",
    "use_worktree",
    "worktree_path",
    "branch",
    "base_branch",
    "worktree_state",
    "worktree_error",
    "start_from",
    "merges_into",
    "carries",
    "restack",
    "github_stack",
    "stack_title",
    "stack_description",
    "stack_pinned",
    "stack_input",
    "stack_run",
    "merging",
    "remerge",
    "merge_approval",
    "depends_on",
    "waiting",
    "session_id",
    "running",
    "run_started_at",
    "limit_reset_at",
    "agent_wait",
    "background_work",
    "servers",
    "lost_background",
    "steerable",
    "model",
    "effort",
    "permission_mode",
    "claude_config_id",
    "auto_allow",
    "review",
    "summaries",
    "rewind",
    "model_fallback",
    "review_unread",
    "output_style",
    "lead_id",
    "set_branch",
    "learning_subject_id",
];

impl TaskRow {
    /// A new task with the table's defaults.
    pub fn new(
        id: impl Into<String>,
        profile_id: impl Into<String>,
        title: impl Into<String>,
        now: impl Into<String>,
    ) -> Self {
        let now = now.into();
        TaskRow {
            id: id.into(),
            profile_id: profile_id.into(),
            project_id: None,
            kind: TaskKind::Task,
            parent_id: None,
            group_name: None,
            created_by: None,
            task_type: None,
            labels: Vec::new(),
            work_dir: None,
            document_at: None,
            number: 0,
            pen_id: None,
            fanout_id: None,
            position: 0.0,
            title: title.into(),
            title_pinned: false,
            description: String::new(),
            status: Status::Todo,
            resolution: None,
            done_at: None,
            attention_reason: None,
            starred: false,
            remind_at: None,
            reminder: None,
            preview_url: None,
            pr_url: None,
            pr_checks: None,
            external_links: None,
            todos: None,
            tracked: None,
            context: None,
            context_detail: None,
            cost_usd: 0.0,
            last_activity_at: now.clone(),
            created_at: now.clone(),
            updated_at: now,
            use_worktree: false,
            worktree_path: None,
            branch: None,
            base_branch: None,
            worktree_state: WorktreeState::None,
            worktree_error: None,
            start_from: None,
            merges_into: None,
            carries: None,
            restack: None,
            github_stack: None,
            stack_title: None,
            stack_description: None,
            stack_pinned: false,
            stack_input: None,
            stack_run: None,
            merging: false,
            remerge: false,
            merge_approval: None,
            depends_on: Vec::new(),
            waiting: false,
            session_id: None,
            running: false,
            run_started_at: None,
            limit_reset_at: None,
            agent_wait: None,
            background_work: None,
            servers: None,
            lost_background: None,
            steerable: false,
            model: None,
            effort: None,
            permission_mode: None,
            claude_config_id: None,
            auto_allow: Vec::new(),
            review: None,
            summaries: Vec::new(),
            rewind: None,
            model_fallback: None,
            review_unread: false,
            output_style: None,
            lead_id: None,
            set_branch: None,
            learning_subject_id: None,
            unread: Unread::default(),
        }
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let restack: Option<String> = row.get("restack")?;
        let mut unread = Unread::default();
        Ok(TaskRow {
            id: row.get("id")?,
            profile_id: row.get("profile_id")?,
            project_id: row.get("project_id")?,
            kind: row.get("kind")?,
            parent_id: row.get("parent_id")?,
            group_name: row.get("group_name")?,
            created_by: row.get("created_by")?,
            task_type: row.get("task_type")?,
            labels: unread.json(row, "labels")?,
            work_dir: row.get("work_dir")?,
            document_at: row.get("document_at")?,
            number: row.get("number")?,
            pen_id: row.get("pen_id")?,
            fanout_id: row.get("fanout_id")?,
            position: row.get("position")?,
            title: row.get("title")?,
            title_pinned: bit(row, "title_pinned")?,
            description: row.get("description")?,
            status: row.get("status")?,
            resolution: row.get("resolution")?,
            done_at: row.get("done_at")?,
            attention_reason: row.get("attention_reason")?,
            starred: bit(row, "starred")?,
            remind_at: row.get("remind_at")?,
            reminder: row.get("reminder")?,
            preview_url: row.get("preview_url")?,
            pr_url: row.get("pr_url")?,
            pr_checks: unread.json_or(row, "pr_checks")?,
            external_links: unread.json_or(row, "external_links")?,
            todos: unread.json_or(row, "todos")?,
            tracked: unread.json_or(row, "tracked")?,
            context: unread.json_or(row, "context")?,
            context_detail: row.get("context_detail")?,
            cost_usd: row.get("cost_usd")?,
            last_activity_at: row.get("last_activity_at")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            use_worktree: bit(row, "use_worktree")?,
            worktree_path: row.get("worktree_path")?,
            branch: row.get("branch")?,
            base_branch: row.get("base_branch")?,
            worktree_state: row.get("worktree_state")?,
            worktree_error: row.get("worktree_error")?,
            start_from: unread.json_or(row, "start_from")?,
            merges_into: row.get("merges_into")?,
            carries: unread.json_or(row, "carries")?,
            restack: restack.as_deref().and_then(Restack::parse),
            github_stack: row.get("github_stack")?,
            stack_title: row.get("stack_title")?,
            stack_description: row.get("stack_description")?,
            stack_pinned: bit(row, "stack_pinned")?,
            stack_input: row.get("stack_input")?,
            stack_run: row.get("stack_run")?,
            merging: bit(row, "merging")?,
            remerge: bit(row, "remerge")?,
            merge_approval: row.get("merge_approval")?,
            depends_on: unread.json(row, "depends_on")?,
            waiting: bit(row, "waiting")?,
            session_id: row.get("session_id")?,
            running: bit(row, "running")?,
            run_started_at: row.get("run_started_at")?,
            limit_reset_at: row.get("limit_reset_at")?,
            agent_wait: unread.json_or(row, "agent_wait")?,
            background_work: unread.json_or(row, "background_work")?,
            servers: unread.json_or(row, "servers")?,
            lost_background: unread.json_or(row, "lost_background")?,
            steerable: bit(row, "steerable")?,
            model: row.get("model")?,
            effort: row.get("effort")?,
            permission_mode: row.get("permission_mode")?,
            claude_config_id: row.get("claude_config_id")?,
            auto_allow: unread.json(row, "auto_allow")?,
            review: unread.json_or(row, "review")?,
            summaries: unread.json(row, "summaries")?,
            rewind: unread.json_or(row, "rewind")?,
            model_fallback: unread.json_or(row, "model_fallback")?,
            review_unread: bit(row, "review_unread")?,
            output_style: row.get("output_style")?,
            lead_id: row.get("lead_id")?,
            set_branch: row.get("set_branch")?,
            learning_subject_id: row.get("learning_subject_id")?,
            unread,
        })
    }

    fn write(&self, conn: &Connection, sql: &str) -> Result<()> {
        conn.prepare_cached(sql)?.execute(params![
            self.id,
            self.profile_id,
            self.project_id,
            self.kind,
            self.parent_id,
            self.group_name,
            self.created_by,
            self.task_type,
            self.unread.keep("labels", Some(to_json(&self.labels))),
            self.work_dir,
            self.document_at,
            self.number,
            self.pen_id,
            self.fanout_id,
            self.position,
            self.title,
            self.title_pinned,
            self.description,
            self.status,
            self.resolution,
            self.done_at,
            self.attention_reason,
            self.starred,
            self.remind_at,
            self.reminder,
            self.preview_url,
            self.pr_url,
            self.unread.keep("pr_checks", to_json_or(&self.pr_checks)),
            self.unread
                .keep("external_links", to_json_or(&self.external_links)),
            self.unread.keep("todos", to_json_or(&self.todos)),
            self.unread.keep("tracked", to_json_or(&self.tracked)),
            self.unread.keep("context", to_json_or(&self.context)),
            self.context_detail,
            self.cost_usd,
            self.last_activity_at,
            self.created_at,
            self.updated_at,
            self.use_worktree,
            self.worktree_path,
            self.branch,
            self.base_branch,
            self.worktree_state,
            self.worktree_error,
            self.unread.keep("start_from", to_json_or(&self.start_from)),
            self.merges_into,
            self.unread.keep("carries", to_json_or(&self.carries)),
            self.restack,
            self.github_stack,
            self.stack_title,
            self.stack_description,
            self.stack_pinned,
            self.stack_input,
            self.stack_run,
            self.merging,
            self.remerge,
            self.merge_approval,
            self.unread
                .keep("depends_on", Some(to_json(&self.depends_on))),
            self.waiting,
            self.session_id,
            self.running,
            self.run_started_at,
            self.limit_reset_at,
            self.unread.keep("agent_wait", to_json_or(&self.agent_wait)),
            self.unread
                .keep("background_work", to_json_or(&self.background_work)),
            self.unread.keep("servers", to_json_or(&self.servers)),
            self.unread
                .keep("lost_background", to_json_or(&self.lost_background)),
            self.steerable,
            self.model,
            self.effort,
            self.permission_mode,
            self.claude_config_id,
            self.unread
                .keep("auto_allow", Some(to_json(&self.auto_allow))),
            self.unread.keep("review", to_json_or(&self.review)),
            self.unread
                .keep("summaries", Some(to_json(&self.summaries))),
            self.unread.keep("rewind", to_json_or(&self.rewind)),
            self.unread
                .keep("model_fallback", to_json_or(&self.model_fallback)),
            self.review_unread,
            self.output_style,
            self.lead_id,
            self.set_branch,
            self.learning_subject_id,
        ])?;
        Ok(())
    }
}

fn select(filter: &str) -> String {
    format!("SELECT {} FROM tasks {filter}", COLUMNS.join(", "))
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<TaskRow>> {
    Ok(conn
        .prepare_cached(&select("WHERE id = ?1"))?
        .query_row([id], TaskRow::from_row)
        .optional()?)
}

/// A project's tasks of a kind, in board order (`TaskRepo.list` `ByProject`).
pub fn of_project(conn: &Connection, project_id: &str, kind: TaskKind) -> Result<Vec<TaskRow>> {
    let mut statement = conn.prepare_cached(&select(
        "WHERE project_id = ?1 AND kind = ?2 ORDER BY position, created_at",
    ))?;
    let rows = statement
        .query_map(params![project_id, kind], TaskRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Every task, review threads too, by project and board order.
pub fn all(conn: &Connection) -> Result<Vec<TaskRow>> {
    let mut statement =
        conn.prepare_cached(&select("ORDER BY project_id, position, created_at"))?;
    let rows = statement
        .query_map([], TaskRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn query(conn: &Connection, filter: &str, params: impl rusqlite::Params) -> Result<Vec<TaskRow>> {
    let mut statement = conn.prepare_cached(&select(filter))?;
    let rows = statement
        .query_map(params, TaskRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The tasks the board's snapshot has (`Board.snapshot`): every one but the routines of no project, by project and
/// board order.
pub fn on_board(conn: &Connection) -> Result<Vec<TaskRow>> {
    query(
        conn,
        "WHERE (project_id IS NOT NULL OR task_type IS NOT 'routine') ORDER BY project_id, position, created_at",
        [],
    )
}

/// A profile's tasks across its projects and none (`TaskRepo.list` `ByProfile`): no review threads, routines, pens
/// threads or pen threads, and the assistant only with `assistant`.
pub fn of_profile(conn: &Connection, profile_id: &str, assistant: bool) -> Result<Vec<TaskRow>> {
    query(
        conn,
        "WHERE profile_id = ?1 AND kind = 'task' AND (?2 OR task_type IS NOT 'assistant')
           AND task_type IS NOT 'routine' AND task_type IS NOT 'pens' AND task_type IS NOT 'pen'
         ORDER BY project_id, position",
        params![profile_id, assistant],
    )
}

/// A profile's tasks in no project (`TaskRepo.list` `Projectless`): no routines; the assistant, the pens thread and
/// pen threads only when asked for.
pub fn projectless(
    conn: &Connection,
    profile_id: &str,
    assistant: bool,
    pens: bool,
    pen_threads: bool,
) -> Result<Vec<TaskRow>> {
    query(
        conn,
        "WHERE profile_id = ?1 AND project_id IS NULL AND kind = 'task'
           AND (?2 OR task_type IS NOT 'assistant') AND task_type IS NOT 'routine'
           AND (?3 OR task_type IS NOT 'pens') AND (?4 OR task_type IS NOT 'pen')
         ORDER BY position",
        params![profile_id, assistant, pens, pen_threads],
    )
}

/// The review, summary and workflow-step threads under a task (`TaskRepo.reviewThreads`), oldest first.
pub fn review_threads(conn: &Connection, id: &str) -> Result<Vec<TaskRow>> {
    query(
        conn,
        "WHERE parent_id = ?1 AND kind = 'review' ORDER BY created_at",
        [id],
    )
}

/// HE-118: the set's lead whose live run was given `task`'s worktree as it started (`TaskRepo.heldBy`).
pub fn held_by(conn: &Connection, task: &str) -> Result<Option<TaskRow>> {
    Ok(query(
        conn,
        "WHERE id = (SELECT r.task_id FROM run_grants g JOIN runs r ON r.id = g.run_id
           WHERE g.task_id = ?1 AND r.status != 'exited' ORDER BY r.seq LIMIT 1)",
        [task],
    )?
    .into_iter()
    .next())
}

/// The tasks whose worktree a stopped server left half set up or half removed (`TaskRepo.worktreesInFlux`), in
/// [`all`]'s order but the routines of no project.
pub fn worktrees_in_flux(conn: &Connection) -> Result<Vec<TaskRow>> {
    query(
        conn,
        "WHERE worktree_state IN ('setting_up', 'tearing_down')
           AND (project_id IS NOT NULL OR task_type IS NOT 'routine') ORDER BY project_id, position, created_at",
        [],
    )
}

/// 4.8: the tasks not done with a restack due (`TaskRepo.restacksDue`, `Restack.resume`), in [`all`]'s order.
pub fn restacks_due(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare_cached(
        "SELECT t.id FROM tasks t WHERE t.kind = 'task' AND t.restack = 'due' AND t.status != 'done'
           AND (t.project_id IS NOT NULL OR t.task_type IS NOT 'routine') ORDER BY t.project_id, t.position, t.created_at",
    )?;
    let rows = statement
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// 4.8: the projects with an open task whose pull request isn't in a GitHub stack (`TaskRepo.unstackedPrProjects`,
/// `GhStacks.linkAll`).
pub fn unstacked_pr_projects(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare_cached(
        "SELECT DISTINCT t.project_id AS id FROM tasks t WHERE t.project_id IS NOT NULL AND t.kind = 'task'
           AND t.status != 'done' AND t.github_stack IS NULL AND t.pr_url IS NOT NULL ORDER BY t.project_id",
    )?;
    let rows = statement
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// How many of a project's tasks (`ProjectRepo.running`), or a profile's (`ProfileRepo.running`), have an agent
/// running.
pub fn running(conn: &Connection, project: Option<&str>, profile: Option<&str>) -> Result<i64> {
    Ok(conn
        .prepare_cached(
            "SELECT COUNT(*) FROM tasks WHERE (?1 IS NULL OR project_id = ?1) AND (?2 IS NULL OR profile_id = ?2)
               AND running = 1",
        )?
        .query_row(params![project, profile], |r| r.get(0))?)
}

/// Which family of a profile's tasks in no project a key letter names (`TaskRefs.onBoard`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// `G-n`: group tasks.
    Group,
    /// `S-n`: scratch tasks, the pens thread and pen threads, learning threads.
    Scratch,
    /// `A-n`: the assistant and its routines.
    Assistant,
}

/// The task numbered `number` (compared as JavaScript's `Number`) among a profile's tasks in no project of `family`.
pub fn numbered_projectless(
    conn: &Connection,
    profile_id: &str,
    family: Family,
    number: f64,
) -> Result<Option<TaskRow>> {
    let which = match family {
        Family::Group => "group_name IS NOT NULL",
        Family::Scratch => "task_type IN ('scratch', 'pens', 'pen', 'learning')",
        Family::Assistant => "task_type IN ('assistant', 'routine')",
    };
    let found = query(
        conn,
        &format!(
            "WHERE profile_id = ?1 AND project_id IS NULL AND kind = 'task' AND {which} AND number = ?2"
        ),
        params![profile_id, number],
    )?;
    Ok(found.into_iter().next())
}

/// The task numbered `number` of a project, the first in board order if two have it.
pub fn numbered(conn: &Connection, project_id: &str, number: f64) -> Result<Option<TaskRow>> {
    let found = query(
        conn,
        "WHERE project_id = ?1 AND kind = 'task' AND number = ?2 ORDER BY position, created_at LIMIT 1",
        params![project_id, number],
    )?;
    Ok(found.into_iter().next())
}

/// The next number of a task in no project of `family` (the profile's highest and one; a deleted highest number is
/// used again, as `TaskRepo.nextNumber` does).
pub fn next_projectless_number(conn: &Connection, profile_id: &str, family: Family) -> Result<i64> {
    let which = match family {
        Family::Group => "group_name IS NOT NULL",
        Family::Scratch => "task_type IN ('scratch', 'pens', 'pen', 'learning')",
        Family::Assistant => "task_type IN ('assistant', 'routine')",
    };
    Ok(conn.query_row(
        &format!(
            "SELECT COALESCE(MAX(number), 0) + 1 AS n FROM tasks WHERE profile_id = ?1 AND project_id IS NULL AND kind = 'task' AND {which}"
        ),
        [profile_id],
        |r| r.get(0),
    )?)
}

/// Where a new task goes in its column: after the last (`TaskRepo.endPosition`).
pub fn end_position(conn: &Connection, project_id: Option<&str>, status: Status) -> Result<f64> {
    Ok(conn
        .prepare_cached(
            "SELECT COALESCE(MAX(position), 0) + 1 AS n FROM tasks WHERE project_id IS ?1 AND status = ?2 AND kind = 'task'",
        )?
        .query_row(params![project_id, status], |r| r.get(0))?)
}

pub fn insert(conn: &Connection, task: &TaskRow) -> Result<()> {
    task.write(conn, &insert_sql("tasks", COLUMNS))
}

/// Writes every column of the task.
pub fn update(conn: &Connection, task: &TaskRow) -> Result<()> {
    task.write(conn, &update_sql("tasks", COLUMNS))
}

/// The task's key (`HE-2`), as the TypeScript's `keyLetter(threadKindOf(task), project_key)` and number make it: its
/// project's key (`project_key`, None for a task in no project, or one whose project row is gone), else by its kind:
/// `G` a group task, `S` a scratch task, the pens threads and a learning thread, `A` the assistant and its routines, `T`
/// anything else.
pub fn key(task: &TaskRow, project_key: Option<&str>) -> String {
    let letter = project_key.unwrap_or(match (task.kind, task.task_type) {
        (TaskKind::Review, _) => "T",
        (_, Some(TaskType::Assistant | TaskType::Routine)) => "A",
        (_, Some(TaskType::Pens | TaskType::Pen | TaskType::Learning | TaskType::Scratch)) => "S",
        (_, Some(TaskType::Stack)) => "T",
        _ if task.work_dir.is_some() => "T",
        _ if task.project_id.is_none() => {
            if task.group_name.is_some() {
                "G"
            } else {
                "S"
            }
        }
        _ => "T",
    });
    format!("{letter}-{}", task.number)
}

super::text_enum!(
    /// Who sent a message for a task's agent.
    MessageSource { User = "user", Agent = "agent", Routine = "routine", Automation = "automation", Board = "board" }
);

/// A `task_queue` row: a message waiting for the task's next run.
#[derive(Debug, Clone, PartialEq)]
pub struct QueueRow {
    pub seq: i64,
    pub task_id: String,
    /// '' for an automation run parked with no text.
    pub text: String,
    pub source: MessageSource,
    pub automation_run_id: Option<String>,
    pub hops: i64,
    pub created_at: String,
}

/// The task's queue, in order.
pub fn queued(conn: &Connection, task_id: &str) -> Result<Vec<QueueRow>> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, task_id, text, source, automation_run_id, hops, created_at FROM task_queue WHERE task_id = ?1 ORDER BY seq",
    )?;
    let rows = statement
        .query_map([task_id], queue_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn queue_row(row: &Row) -> rusqlite::Result<QueueRow> {
    Ok(QueueRow {
        seq: row.get("seq")?,
        task_id: row.get("task_id")?,
        text: row.get("text")?,
        source: row.get("source")?,
        automation_run_id: row.get("automation_run_id")?,
        hops: row.get("hops")?,
        created_at: row.get("created_at")?,
    })
}

/// Every task's queue, by task, each in order: for reading many tasks at once.
pub fn all_queued(conn: &Connection) -> Result<std::collections::HashMap<String, Vec<QueueRow>>> {
    let mut statement = conn.prepare_cached(
        "SELECT seq, task_id, text, source, automation_run_id, hops, created_at FROM task_queue ORDER BY task_id, seq",
    )?;
    let mut by_task: std::collections::HashMap<String, Vec<QueueRow>> = Default::default();
    for row in statement.query_map([], queue_row)? {
        let row = row?;
        by_task.entry(row.task_id.clone()).or_default().push(row);
    }
    Ok(by_task)
}

/// Queues a message (its `seq` is the table's next).
pub fn enqueue(
    conn: &Connection,
    task_id: &str,
    text: &str,
    source: MessageSource,
    automation_run_id: Option<&str>,
    hops: i64,
    now: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO task_queue (task_id, text, source, automation_run_id, hops, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![task_id, text, source, automation_run_id, hops, now])?;
    Ok(())
}

/// The wire's `queued_message`: the queue's texts that aren't empty, joined with a blank line; None for none.
pub fn queued_message(queue: &[QueueRow]) -> Option<String> {
    let texts: Vec<&str> = queue
        .iter()
        .map(|q| q.text.as_str())
        .filter(|t| !t.is_empty())
        .collect();
    if texts.is_empty() {
        None
    } else {
        Some(texts.join("\n\n"))
    }
}

/// A `task_steers` row: a message written to a live run's input and not yet taken in.
#[derive(Debug, Clone, PartialEq)]
pub struct SteerRow {
    /// Also the uuid of the stream-json line.
    pub id: String,
    pub seq: i64,
    pub task_id: String,
    pub run_id: String,
    pub text: String,
    pub source: MessageSource,
    pub automation_run_id: Option<String>,
    pub hops: i64,
    pub written: bool,
    pub created_at: String,
}

/// The task's steers, in order of sending.
pub fn steers(conn: &Connection, task_id: &str) -> Result<Vec<SteerRow>> {
    let mut statement = conn.prepare_cached(
        "SELECT id, seq, task_id, run_id, text, source, automation_run_id, hops, written, created_at FROM task_steers
          WHERE task_id = ?1 ORDER BY seq",
    )?;
    let rows = statement
        .query_map([task_id], steer_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn steer_row(row: &Row) -> rusqlite::Result<SteerRow> {
    Ok(SteerRow {
        id: row.get("id")?,
        seq: row.get("seq")?,
        task_id: row.get("task_id")?,
        run_id: row.get("run_id")?,
        text: row.get("text")?,
        source: row.get("source")?,
        automation_run_id: row.get("automation_run_id")?,
        hops: row.get("hops")?,
        written: bit(row, "written")?,
        created_at: row.get("created_at")?,
    })
}

/// Every task's steers, by task, each in order of sending: for reading many tasks at once.
pub fn all_steers(conn: &Connection) -> Result<std::collections::HashMap<String, Vec<SteerRow>>> {
    let mut statement = conn.prepare_cached(
        "SELECT id, seq, task_id, run_id, text, source, automation_run_id, hops, written, created_at FROM task_steers
          ORDER BY task_id, seq",
    )?;
    let mut by_task: std::collections::HashMap<String, Vec<SteerRow>> = Default::default();
    for row in statement.query_map([], steer_row)? {
        let row = row?;
        by_task.entry(row.task_id.clone()).or_default().push(row);
    }
    Ok(by_task)
}

/// Adds a steer after the task's others, not yet written (`TaskRepo.addSteer`).
#[allow(clippy::too_many_arguments)]
pub fn add_steer(
    conn: &Connection,
    task_id: &str,
    id: &str,
    run_id: &str,
    text: &str,
    source: MessageSource,
    automation_run_id: Option<&str>,
    hops: i64,
    now: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO task_steers (id, seq, task_id, run_id, text, source, automation_run_id, hops, written, created_at)
          VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM task_steers WHERE task_id = ?2), ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
    )?
    .execute(params![id, task_id, run_id, text, source, automation_run_id, hops, now])?;
    Ok(())
}

/// A message as the queue keeps it (`QueuedRow`): what `enqueue_row` writes and `take_queued` gives back.
#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub text: String,
    pub source: MessageSource,
    pub automation_run_id: Option<String>,
    pub hops: i64,
}

impl From<&QueueRow> for Queued {
    fn from(q: &QueueRow) -> Self {
        Queued {
            text: q.text.clone(),
            source: q.source,
            automation_run_id: q.automation_run_id.clone(),
            hops: q.hops,
        }
    }
}

/// Queues `row` (`TaskRepo.enqueue`).
pub fn enqueue_row(conn: &Connection, task_id: &str, row: &Queued, now: &str) -> Result<()> {
    enqueue(
        conn,
        task_id,
        &row.text,
        row.source,
        row.automation_run_id.as_deref(),
        row.hops,
        now,
    )
}

/// The task's queue, emptied (`TaskRepo.takeQueued`).
pub fn take_queued(conn: &Connection, task_id: &str) -> Result<Vec<Queued>> {
    let rows = queued(conn, task_id)?;
    if !rows.is_empty() {
        conn.prepare_cached("DELETE FROM task_queue WHERE task_id = ?1")?
            .execute([task_id])?;
    }
    Ok(rows.iter().map(Queued::from).collect())
}

/// `rows` queued ahead of what is queued now (`TaskRepo.queueAhead`): what is queued goes back behind them.
pub fn queue_ahead(conn: &Connection, task_id: &str, rows: &[Queued], now: &str) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let later = take_queued(conn, task_id)?;
    for row in rows.iter().chain(later.iter()) {
        enqueue_row(conn, task_id, row, now)?;
    }
    Ok(())
}

/// The task's steers for run `run` (all of them for None), in order of sending (`TaskRepo.steers`).
pub fn steers_of(conn: &Connection, task_id: &str, run: Option<&str>) -> Result<Vec<SteerRow>> {
    Ok(steers(conn, task_id)?
        .into_iter()
        .filter(|s| run.is_none_or(|r| s.run_id == r))
        .collect())
}

/// The steer is written to its run's input (`TaskRepo.steerWritten`).
pub fn steer_written(conn: &Connection, id: &str) -> Result<()> {
    conn.prepare_cached("UPDATE task_steers SET written = 1 WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

/// The task's steer `id`, removed (`TaskRepo.takeSteer`); None when it has none by that id.
pub fn take_steer(conn: &Connection, task_id: &str, id: &str) -> Result<Option<SteerRow>> {
    let found = steers(conn, task_id)?.into_iter().find(|s| s.id == id);
    if found.is_some() {
        conn.prepare_cached("DELETE FROM task_steers WHERE id = ?1")?
            .execute([id])?;
    }
    Ok(found)
}

/// The task's steers for `run` (all of them for None), removed (`TaskRepo.takeSteers`).
pub fn take_steers(conn: &Connection, task_id: &str, run: Option<&str>) -> Result<Vec<SteerRow>> {
    let rows = steers_of(conn, task_id, run)?;
    for row in &rows {
        conn.prepare_cached("DELETE FROM task_steers WHERE id = ?1")?
            .execute([&row.id])?;
    }
    Ok(rows)
}

/// Whether a message counts as another agent's rather than the user's (`fromAgent`): another agent's, a routine's, and
/// an automation's with text (one with none only starts the task it made).
pub fn from_agent(source: MessageSource, text: &str) -> bool {
    matches!(source, MessageSource::Agent | MessageSource::Routine)
        || (source == MessageSource::Automation && !text.trim().is_empty())
}
