//! `TaskColumns` (apps/server/src/tasks/decide.ts): the columns a change writes, as the task's fields. Every field of
//! the wire [`Task`] but what no change sets (`id`, `profile_id`, `project_id`, `kind`, `number`, `key`,
//! `queued_message`, `steering`, `created_at`, `updated_at`), each `None` when the change leaves it.
//!
//! A field is the column's value: `Some(None)` writes null. The TypeScript asks `Object.hasOwn(columns, f)`; here that
//! is `columns.f.is_some()`, and `delete columns.f` is `columns.f = None`. A change whose columns are all `None`
//! ([`TaskColumns::is_empty`]) writes nothing. [`TaskColumns::json`] is the columns as the wire has them, which is what
//! `TaskRepo.write` stores (booleans as 0/1, lists and objects as JSON text: `huntaway_board::tasks::repo`).

use huntaway_protocol::contracts::{
    AgentWait, BackgroundWork, Carries, ChangeSummary, Context, DocumentLabel, Effort,
    ExternalLink, ModelFallback, PermissionMode, PrChecks, Resolution, Review, Rewind, StartFrom,
    Status, Task, TaskMergeApproval, TaskRestack, TaskServer, TaskType, Todo, TrackedItem,
    WorktreeState,
};
use serde::Serialize;
use serde_json::{Map, Value};

macro_rules! columns {
    (
        plain { $($p:ident: $pt:ty),* $(,)? }
        wrapped { $($w:ident: $wt:ty),* $(,)? }
    ) => {
        /// The columns a change writes; see the module's documentation.
        #[derive(Debug, Clone, Default, PartialEq, Serialize)]
        pub struct TaskColumns {
            $(#[serde(skip_serializing_if = "Option::is_none")] pub $p: Option<$pt>,)*
            $(#[serde(skip_serializing_if = "Option::is_none")] pub $w: Option<$wt>,)*
        }

        impl TaskColumns {
            /// Whether it writes nothing (`Object.keys(columns).length === 0`).
            pub fn is_empty(&self) -> bool {
                true $(&& self.$p.is_none())* $(&& self.$w.is_none())*
            }

            /// `{ ...self, ...other }`: what `other` sets, over what `self` does.
            pub fn merge(&mut self, other: TaskColumns) {
                $(if other.$p.is_some() { self.$p = other.$p; })*
                $(if other.$w.is_some() { self.$w = other.$w; })*
            }

            /// `Object.assign({}, task, columns)`: `task` with these columns written over it.
            pub fn apply(&self, task: &mut Task) {
                $(if let Some(v) = &self.$p { task.$p = v.clone(); })*
                $(if let Some(v) = &self.$w { task.$w = Some(v.clone()); })*
            }

            /// The names of the columns it writes, in the order of the wire's fields.
            pub fn names(&self) -> Vec<&'static str> {
                let mut out = vec![];
                $(if self.$p.is_some() { out.push(stringify!($p)); })*
                $(if self.$w.is_some() { out.push(stringify!($w)); })*
                out
            }
        }
    };
}

columns! {
    plain {
        parent_id: Option<String>,
        task_type: Option<TaskType>,
        labels: Vec<DocumentLabel>,
        group_name: Option<String>,
        pen_id: Option<String>,
        fanout_id: Option<String>,
        created_by: Option<String>,
        position: f64,
        work_dir: Option<String>,
        title: String,
        title_pinned: bool,
        description: String,
        status: Status,
        resolution: Option<Resolution>,
        done_at: Option<String>,
        attention_reason: Option<String>,
        starred: bool,
        remind_at: Option<String>,
        reminder: Option<String>,
        preview_url: Option<String>,
        pr_url: Option<String>,
        pr_checks: Option<PrChecks>,
        external_links: Vec<ExternalLink>,
        todos: Vec<Todo>,
        tracked: Vec<TrackedItem>,
        context: Option<Context>,
        document_at: Option<String>,
        cost_usd: f64,
        last_activity_at: String,
        use_worktree: bool,
        worktree_path: Option<String>,
        worktree_state: WorktreeState,
        worktree_error: Option<String>,
        branch: Option<String>,
        base_branch: Option<String>,
        start_from: Option<StartFrom>,
        merges_into: Option<String>,
        carries: Option<Carries>,
        restack: Option<TaskRestack>,
        github_stack: Option<i64>,
        stack_title: Option<String>,
        stack_description: Option<String>,
        stack_pinned: bool,
        stack_run: Option<String>,
        merging: bool,
        remerge: bool,
        merge_approval: Option<TaskMergeApproval>,
        depends_on: Vec<String>,
        waiting: bool,
        session_id: Option<String>,
        running: bool,
        run_started_at: Option<String>,
        steerable: bool,
        limit_reset_at: Option<String>,
        agent_wait: Option<AgentWait>,
        background_work: Option<BackgroundWork>,
        servers: Vec<TaskServer>,
        model: Option<String>,
        effort: Option<Effort>,
        permission_mode: Option<PermissionMode>,
        claude_config_id: Option<String>,
        auto_allow: Vec<String>,
        review: Option<Review>,
        summaries: Vec<ChangeSummary>,
        rewind: Option<Rewind>,
    }
    // Optional on the wire (absent from older servers), so `Option<…>` in `Task`: written as `Some(value)`.
    wrapped {
        lead_id: Option<String>,
        learning_subject_id: Option<String>,
        set_branch: Option<String>,
        model_fallback: Option<ModelFallback>,
        output_style: Option<String>,
        review_unread: bool,
    }
}

impl TaskColumns {
    /// The columns as JSON, by name: the wire's values.
    pub fn json(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }
}

/// `before` with `columns` written over it (`withColumns`).
pub fn with_columns(before: &Task, columns: &TaskColumns) -> Task {
    let mut t = before.clone();
    columns.apply(&mut t);
    t
}

/// A task's `lead_id`, absent and null alike.
pub fn lead_id(t: &Task) -> Option<&str> {
    t.lead_id.as_ref().and_then(|l| l.as_deref())
}

/// A task's `set_branch`, absent and null alike.
pub fn set_branch(t: &Task) -> Option<&str> {
    t.set_branch.as_ref().and_then(|l| l.as_deref())
}

/// A task's `review_unread`, absent as false.
pub fn review_unread(t: &Task) -> bool {
    t.review_unread == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_writes_nothing_and_merge_overrides() {
        let mut a = TaskColumns::default();
        assert!(a.is_empty());
        a.title = Some("A".into());
        a.resolution = Some(None);
        let b = TaskColumns {
            title: Some("B".into()),
            lead_id: Some(Some("l".into())),
            ..Default::default()
        };
        a.merge(b);
        assert_eq!(a.names(), ["title", "resolution", "lead_id"]);
        assert_eq!(
            serde_json::to_string(&a.json()).unwrap(),
            r#"{"title":"B","resolution":null,"lead_id":"l"}"#
        );
    }
}
