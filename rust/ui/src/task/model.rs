//! What the task view works out from a task and the board, with no drawing: which tabs it has and which it opens on
//! (TaskView.tsx, openingTab.ts), what kind of task it is (details/taskFacts.ts), its key, labels, config, checks and
//! dependencies (packages/client's logic/tasks.ts and misc.ts, boardHelpers.ts), and how a failed call reads
//! (state/mutation.ts's `errorText`). The cases of their TypeScript are the tests below.

use huntaway_client::CallError;
use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::{
    AgentConfig, DocumentLabel, PrChecks, PrChecksOutcome, Project, Resolution, Status, Task,
    TaskKind, TaskType,
};
use serde_json::Value;

/// A tab of the task view: "thread", "changes", "code", "review", "terminal", "details", a label's document ("plan"…),
/// the assistant's ("brief", "memory", "routines", "actions"), a workflow's (`wf:<label>`), `tool:<id>`.
pub type Tab = String;

/// "page": the whole screen. "expanded": a dialog over the board, as a task opens (HE-30). "panel": collapsed beside
/// it. "modal": a dialog over any page, apart from the side panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Page,
    Panel,
    Expanded,
    Modal,
}

/// Below this width the key items beside the thread are left to the Details tab, which is then one list rather than
/// two columns, and the header's controls move into a second row (layout.tsx's `WIDE`).
pub const WIDE: f32 = 880.;

/// How wide the title stays beside the header's controls before they go to a row of their own (`TITLE_MIN`).
pub const TITLE_MIN: f32 = 120.;

/// The labels, in the order a task shows them (`LABELS`).
pub const LABELS: [DocumentLabel; 3] = [
    DocumentLabel::Plan,
    DocumentLabel::Artifact,
    DocumentLabel::Diagram,
];

pub fn label_id(l: DocumentLabel) -> &'static str {
    match l {
        DocumentLabel::Plan => "plan",
        DocumentLabel::Artifact => "artifact",
        DocumentLabel::Diagram => "diagram",
    }
}

/// A label's name and what it is (documentInfo.tsx's `LABEL_INFO`).
pub fn label_info(l: DocumentLabel) -> (&'static str, &'static str) {
    match l {
        DocumentLabel::Plan => (
            "Plan",
            "A plan its agent publishes with docs, and you iterate on together",
        ),
        DocumentLabel::Artifact => (
            "Artifact",
            "A designed page published with docs: a document, explainer, dashboard or prototype",
        ),
        DocumentLabel::Diagram => ("Diagram", "A diagram published with docs"),
    }
}

/// A task's labels, in that order (none for a review thread).
pub fn task_labels(t: &Task) -> Vec<DocumentLabel> {
    if t.kind != TaskKind::Task {
        return vec![];
    }
    LABELS
        .into_iter()
        .filter(|l| t.labels.contains(l))
        .collect()
}

fn is_type(t: &Task, ty: TaskType) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(ty)
}

pub fn is_scratch(t: &Task) -> bool {
    is_type(t, TaskType::Scratch)
}
pub fn is_assistant(t: &Task) -> bool {
    is_type(t, TaskType::Assistant)
}
pub fn is_routine(t: &Task) -> bool {
    is_type(t, TaskType::Routine)
}
pub fn is_pens_thread(t: &Task) -> bool {
    is_type(t, TaskType::Pens)
}
pub fn is_pen_thread(t: &Task) -> bool {
    is_type(t, TaskType::Pen)
}
pub fn is_stack_thread(t: &Task) -> bool {
    is_type(t, TaskType::Stack)
}
pub fn is_learning_thread(t: &Task) -> bool {
    is_type(t, TaskType::Learning)
}
pub fn is_group_task(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.project_id.is_none() && t.group_name.is_some()
}

/// A task that makes only its documents, in its own folder, rather than changing code.
pub fn documents_only(t: &Task) -> bool {
    t.kind == TaskKind::Task
        && t.task_type != Some(TaskType::Scratch)
        && t.task_type != Some(TaskType::Assistant)
        && t.work_dir.as_deref().is_some_and(|w| !w.is_empty())
}

/// What kind of task it is, for which parts of its details it has (taskFacts.ts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub group_task: bool,
    pub docs_only: bool,
    pub scratch: bool,
    pub pens_thread: bool,
    pub pen_thread: bool,
    pub stack_thread: bool,
    pub learning_thread: bool,
    pub assistant: bool,
    /// A thread that lasts: not moved between columns, reviewed or merged.
    pub lasting: bool,
    /// It works on code in its project's repository: it has a branch, a pull request and a worktree.
    pub code: bool,
    pub show_merges_into: bool,
}

pub fn facts(t: &Task) -> Facts {
    let group_task = is_group_task(t);
    let docs_only = documents_only(t);
    let scratch = is_scratch(t);
    let pens_thread = is_pens_thread(t);
    let pen_thread = is_pen_thread(t);
    let assistant = is_assistant(t);
    let stack_thread = is_stack_thread(t);
    let learning_thread = is_learning_thread(t);
    let lasting = assistant || pens_thread || pen_thread || stack_thread || learning_thread;
    let code = !group_task && !docs_only && !scratch && !lasting;
    let mergeable =
        t.kind == TaskKind::Task && t.project_id.is_some() && code && t.parent_id.is_none();
    let show_merges_into = mergeable
        && (t.use_worktree || t.branch.is_some() || t.merges_into.is_some())
        && (t.status != Status::Done || t.merges_into.is_some());
    Facts {
        group_task,
        docs_only,
        scratch,
        pens_thread,
        pen_thread,
        stack_thread,
        learning_thread,
        assistant,
        lasting,
        code,
        show_merges_into,
    }
}

/// A task's documents are ready once there is one and its agent isn't working on them or waiting on them.
pub fn document_ready(t: &Task) -> bool {
    t.document_at.is_some()
        && !t.running
        && t.status != Status::InProgress
        && t.status != Status::NeedsAttention
}

/// The tab a task opens on (openingTab.ts).
pub fn opening_tab(t: Option<&Task>) -> Tab {
    let Some(t) = t else {
        return "thread".into();
    };
    if let Some(&label) = task_labels(t).first()
        && document_ready(t)
    {
        return label_id(label).into();
    }
    if documents_only(t) {
        return "thread".into();
    }
    if t.kind == TaskKind::Task
        && matches!(
            t.task_type,
            Some(
                TaskType::Assistant
                    | TaskType::Pens
                    | TaskType::Pen
                    | TaskType::Stack
                    | TaskType::Learning
            )
        )
    {
        return "thread".into();
    }
    if matches!(t.status, Status::Todo | Status::Backlog) {
        "details".into()
    } else {
        "thread".into()
    }
}

/// What the tabs depend on besides the task.
#[derive(Clone, Debug, Default)]
pub struct TabsOf<'a> {
    pub project: Option<&'a Project>,
    /// A tab of the caller's own, first.
    pub extra: Option<&'a str>,
    /// The aside's own tab where there's no room for its column.
    pub aside_tab: bool,
    /// The workflows' tabs (`wf:<label>`).
    pub workflow_tabs: Vec<String>,
}

/// The task's tabs, in order (TaskView.tsx).
pub fn tabs(t: &Task, of: &TabsOf<'_>) -> Vec<Tab> {
    let f = facts(t);
    let labels = if t.document_at.is_some() {
        task_labels(t)
    } else {
        vec![]
    };
    let mut tabs: Vec<Tab> = of.extra.iter().map(|s| s.to_string()).collect();
    tabs.extend(labels.iter().map(|l| label_id(*l).to_string()));
    let routine = is_routine(t);
    let pens = f.pens_thread || f.pen_thread || f.stack_thread;
    if f.group_task
        || f.scratch
        || f.assistant
        || routine
        || pens
        || f.learning_thread
        || f.docs_only
    {
        tabs.push("thread".into());
    } else {
        tabs.extend(["thread", "changes", "code"].map(String::from));
    }
    if of.aside_tab {
        tabs.push("objectives".into());
    }
    if f.assistant {
        tabs.extend(["brief", "memory", "routines"].map(String::from));
    }
    let board_reviews = !of.project.is_some_and(|p| p.use_workflows)
        || t.review
            .as_ref()
            .is_some_and(|r| r.state == huntaway_protocol::domain::ReviewState::Running);
    let reviews = t.kind == TaskKind::Task
        && !f.group_task
        && !f.docs_only
        && !f.scratch
        && !f.assistant
        && !routine
        && !pens
        && !f.learning_thread
        && board_reviews;
    if reviews {
        tabs.push("review".into());
    }
    if t.kind == TaskKind::Task {
        tabs.extend(of.workflow_tabs.iter().cloned());
    }
    if f.assistant {
        tabs.push("actions".into());
    }
    tabs.extend(["terminal", "details"].map(String::from));
    tabs
}

/// The tab shown for `tab`: the thread in place of a label taken off or a tab this task hasn't got.
pub fn shown_tab(t: &Task, tabs: &[Tab], tab: &str) -> Tab {
    let is_label = LABELS.iter().any(|l| label_id(*l) == tab);
    let has_label = task_labels(t).iter().any(|l| label_id(*l) == tab);
    if (is_label && !has_label) || (!tabs.iter().any(|x| x == tab) && !tab.starts_with("tool:")) {
        "thread".into()
    } else {
        tab.into()
    }
}

/// A terminal or a terminal tool: shown expanded, without the details column.
pub fn is_terminal_tab(t: &str) -> bool {
    t == "terminal" || t.starts_with("tool:")
}

/// Whether the column beside the main area is shown (TaskView.tsx's `side`).
pub fn has_side(wide: bool, pane_open: bool, shown: &str, doc_shown: bool, tab: &str) -> bool {
    wide && !pane_open
        && !doc_shown
        && !matches!(shown, "changes" | "code" | "memory" | "brief")
        && !is_terminal_tab(tab)
}

/// The project's key, or the letter a task in no project has (`keyPrefix`).
pub fn key_prefix<'a>(t: &Task, project: Option<&'a Project>) -> std::borrow::Cow<'a, str> {
    if let Some(p) = project {
        return p.key.as_str().into();
    }
    let letter = if t.project_id.is_some() {
        "T"
    } else if t.group_name.is_some() {
        "G"
    } else if is_scratch(t) || is_pens_thread(t) || is_pen_thread(t) || is_learning_thread(t) {
        "S"
    } else if is_assistant(t) || is_routine(t) {
        "A"
    } else {
        "T"
    };
    letter.into()
}

/// The task's key as the header shows it: `<prefix>-<number>`.
pub fn task_key(t: &Task, project: Option<&Project>) -> String {
    format!("{}-{}", key_prefix(t, project), t.number)
}

/// Merged: done, as done.
pub fn is_merged(t: &Task) -> bool {
    t.status == Status::Done && t.resolution.unwrap_or(Resolution::Done) == Resolution::Done
}

/// Queued in In progress until the tasks it depends on are merged.
pub fn dependency_queued(t: &Task) -> bool {
    t.waiting && t.status == Status::InProgress && !t.running && t.limit_reset_at.is_none()
}

/// Its merge waits for the user's approval.
pub fn merge_awaits_approval(t: &Task) -> bool {
    t.merging && t.merge_approval == Some(huntaway_protocol::domain::TaskMergeApproval::Pending)
}

/// Waiting in Ready for merge for another task in its project to finish merging.
pub fn merge_queued(t: &Task) -> bool {
    t.merging && t.status == Status::ReadyForMerge && !t.running && !merge_awaits_approval(t)
}

/// Stepped out of the merge queue to make changes.
pub fn rejoins_merge(t: &Task) -> bool {
    t.remerge && matches!(t.status, Status::InProgress | Status::NeedsAttention)
}

/// It came into In review and the user hasn't opened it since.
pub fn unread_in_review(t: &Task) -> bool {
    t.status == Status::InReview && t.review_unread == Some(true)
}

/// Its agent's turn has ended and only background work it doesn't wait on goes on.
pub fn background_idle(t: &Task) -> bool {
    t.running && t.background_work.as_ref().is_some_and(|w| w.idle)
}

/// The Stop button's title for the task's running agent (`stopTitle`).
pub fn stop_title(t: &Task) -> &'static str {
    if t.queued_message.is_some() {
        "Stop and send the queued message now"
    } else if !t.steerable {
        "Stop the agent"
    } else if !t.steering.is_empty() {
        "Stop: the agent ends its turn, then reads your message"
    } else {
        "Stop: the agent ends its turn, and you can reply to carry on"
    }
}

/// `owner/repo#n` of a pull request's URL, lowercased, for telling two URLs of one pull request.
fn pr_key(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() < 5 || !parts[3].eq_ignore_ascii_case("pull") {
        return None;
    }
    let n: String = parts[4].chars().take_while(char::is_ascii_digit).collect();
    if n.is_empty() || parts[..3].iter().any(|p| p.is_empty()) {
        return None;
    }
    Some(format!("{}/{}/{}#{n}", parts[0], parts[1], parts[2]).to_ascii_lowercase())
}

/// How the checks of the task's pull request stood at the board's latest read, if it read the one the task has now.
pub fn pr_checks(t: &Task) -> Option<&PrChecks> {
    let c = t.pr_checks.as_ref()?;
    let url = t.pr_url.as_deref()?;
    let key = pr_key(url)?;
    (pr_key(&c.url).as_deref() == Some(key.as_str())).then_some(c)
}

/// The failed checks of an open task's pull request, if the board's latest read found some.
pub fn failed_checks(t: &Task) -> Option<&PrChecks> {
    pr_checks(t).filter(|c| c.outcome == PrChecksOutcome::Failed && t.status != Status::Done)
}

/// What its agent has cost: "<$0.01", "$1.23", or None for nothing (`cost`).
pub fn cost(usd: f64) -> Option<String> {
    if usd == 0. {
        None
    } else if usd < 0.01 {
        Some("<$0.01".into())
    } else {
        Some(format!("${usd:.2}"))
    }
}

/// A task of the board by its id, or by its key (`DEMO-2`), as `tasks.get` takes either.
pub fn find_task<'a>(board: &'a Board, id_or_key: &str) -> Option<&'a HostItem<Task>> {
    board.tasks.get(id_or_key).or_else(|| {
        board
            .tasks
            .values()
            .find(|t| t.key.eq_ignore_ascii_case(id_or_key))
    })
}

/// The task's project on the board.
pub fn project_of<'a>(board: &'a Board, host: &str, t: &Task) -> Option<&'a HostItem<Project>> {
    let id = t.project_id.as_deref()?;
    board
        .projects
        .iter()
        .chain(board.archived.iter())
        .find(|p| &*p.host_id == host && p.id == id)
}

/// The configs the task's project (or else its profile) offers, in its order (`availableConfigs`).
pub fn available_configs<'a>(
    board: &'a Board,
    host: &str,
    profile_id: &str,
    project: Option<&Project>,
) -> Vec<&'a HostItem<AgentConfig>> {
    let ids: Vec<String> = match project
        .and_then(|p| p.claude_config_ids.as_ref())
        .filter(|ids| !ids.is_empty())
    {
        Some(ids) => ids.clone(),
        None => board
            .profiles
            .iter()
            .find(|p| &*p.host_id == host && p.id == profile_id)
            .map(|p| p.claude_config_ids.clone())
            .unwrap_or_default(),
    };
    ids.iter()
        .filter_map(|id| {
            board
                .claude_configs
                .iter()
                .find(|c| &*c.host_id == host && &c.id == id)
        })
        .collect()
}

/// The config the task's agent runs with: its own, else the first its project or profile offers; none for one that
/// started with none (`taskConfig`).
pub fn task_config<'a>(
    board: &'a Board,
    host: &str,
    t: &Task,
) -> Option<&'a HostItem<AgentConfig>> {
    if let Some(own) = board
        .claude_configs
        .iter()
        .find(|c| &*c.host_id == host && Some(&c.id) == t.claude_config_id.as_ref())
    {
        return Some(own);
    }
    if t.claude_config_id.is_none() && t.session_id.is_some() {
        return None;
    }
    let project = project_of(board, host, t).map(|p| &*p.item);
    available_configs(board, host, &t.profile_id, project)
        .into_iter()
        .next()
}

/// The tasks a task depends on that are still on the board, in its order.
pub fn dependencies<'a>(board: &'a Board, t: &Task) -> Vec<&'a HostItem<Task>> {
    t.depends_on
        .iter()
        .filter_map(|id| board.tasks.get(id))
        .collect()
}

/// Tasks in the same project it could depend on: not itself, not already listed, not merged; newest first.
pub fn dependency_candidates<'a>(board: &'a Board, t: &Task) -> Vec<&'a HostItem<Task>> {
    let mut out: Vec<_> = board
        .tasks
        .values()
        .filter(|x| {
            x.kind == TaskKind::Task
                && x.parent_id.is_none()
                && !is_learning_thread(x)
                && x.project_id == t.project_id
                && x.id != t.id
                && !is_merged(x)
                && !t.depends_on.contains(&x.id)
        })
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.number));
    out
}

/// A failed call as the page says it (`errorText` of the squashed cause); None for an interruption.
pub fn error_text(e: &CallError) -> Option<String> {
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    match e {
        CallError::Interrupted => None,
        CallError::Failed(v) | CallError::Died(v) => {
            let Some(tag) = v.get("_tag").and_then(Value::as_str) else {
                return Some(
                    text(v, "message")
                        .or_else(|| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| v.to_string()),
                );
            };
            let (what, id, field, reason, detail) = (
                text(v, "what"),
                text(v, "id"),
                text(v, "field"),
                text(v, "reason"),
                text(v, "detail"),
            );
            Some(match tag {
                "NotFound" => format!(
                    "No {}{} here.",
                    what.as_deref().unwrap_or("such thing"),
                    id.map(|i| format!(" {i}")).unwrap_or_default()
                ),
                // An empty field is none (the web's `field ? …`).
                "Invalid" => match field.filter(|f| !f.is_empty()) {
                    Some(f) => format!("{f}: {}", reason.as_deref().unwrap_or("not valid")),
                    None => reason.unwrap_or_else(|| "Not valid.".into()),
                },
                "Conflict" => detail
                    .or(reason)
                    .unwrap_or_else(|| "It conflicts with the board as it is now.".into()),
                "Unavailable" => {
                    let what = what
                        .map(|w| {
                            let mut c = w.chars();
                            match c.next() {
                                Some(f) => format!("{}{}: ", f.to_uppercase(), c.as_str()),
                                None => String::new(),
                            }
                        })
                        .unwrap_or_default();
                    format!("{what}{}", reason.as_deref().unwrap_or("not available"))
                }
                _ => text(v, "message")
                    .or(reason)
                    .or(detail)
                    .unwrap_or_else(|| tag.to_owned()),
            })
        }
        CallError::Disconnected(m) | CallError::Decode(m) => Some(m.clone()),
    }
}

/// The board's columns as a host has them, in the Status section's order (`hostStatuses`).
pub const STATUSES: [(Status, &str); 7] = [
    (Status::Todo, "To do"),
    (Status::InProgress, "In progress"),
    (Status::NeedsAttention, "Needs attention"),
    (Status::InReview, "In review"),
    (Status::ReadyForMerge, "Ready for merge"),
    (Status::Done, "Done"),
    (Status::Backlog, "Backlog"),
];

pub fn status_label(s: Status) -> &'static str {
    STATUSES
        .iter()
        .find(|(x, _)| *x == s)
        .map_or("", |(_, l)| l)
}

/// huntaway-widgets' status (its icons and colours) for the contract's.
pub fn widget_status(s: Status) -> huntaway_widgets::Status {
    use huntaway_widgets::Status as W;
    match s {
        Status::Backlog => W::Backlog,
        Status::Todo => W::Todo,
        Status::InProgress => W::InProgress,
        Status::NeedsAttention => W::NeedsAttention,
        Status::InReview => W::InReview,
        Status::ReadyForMerge => W::ReadyForMerge,
        Status::Done => W::Done,
    }
}

/// Finds the task a key in Markdown names, on the board as it is when it's drawn (taskRefs.ts's `resolveTaskRef`,
/// simplified: the key on profile `near` first, or in the profile named before it).
pub fn task_resolver(
    board: huntaway_client::Observable<huntaway_client::board::Board>,
    near: Option<String>,
) -> huntaway_markdown::ResolveTask {
    std::rc::Rc::new(move |key: &str, profile: &str| {
        let b = board.get();
        let profile_id = (!profile.is_empty()).then(|| {
            b.profiles
                .iter()
                .find(|p| p.item.name.eq_ignore_ascii_case(profile) || p.item.id == profile)
                .map(|p| p.item.id.clone())
        });
        let want = match &profile_id {
            Some(Some(id)) => Some(id.clone()),
            Some(None) => None,
            None => near.clone(),
        };
        let mut found = b
            .tasks
            .values()
            .filter(|t| t.item.key.eq_ignore_ascii_case(key));
        let task = match &want {
            Some(p) => {
                let all: Vec<_> = found.collect();
                all.iter()
                    .find(|t| &t.item.profile_id == p)
                    .or(all.first())
                    .map(|t| t.item.clone())
            }
            None => found.next().map(|t| t.item.clone()),
        }?;
        Some(huntaway_markdown::TaskLink {
            id: task.id.clone(),
            title: task.title.clone(),
            qualified: matches!(&profile_id, Some(Some(id)) if *id == task.profile_id),
        })
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// A task as the demo board has one, with `patch` over it.
    pub(crate) fn task(patch: Value) -> Task {
        let demo: Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
        let mut t = demo["snapshot"]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["key"] == "DEMO-2")
            .unwrap()
            .clone();
        for (k, v) in patch.as_object().unwrap() {
            t[k] = v.clone();
        }
        serde_json::from_value(t).unwrap()
    }

    #[test]
    fn opens_on_the_tab_openingtab_picks() {
        // openingTab.test.ts's cases.
        assert_eq!(opening_tab(None), "thread");
        assert_eq!(
            opening_tab(Some(&task(json!({"status": "todo"})))),
            "details"
        );
        assert_eq!(
            opening_tab(Some(&task(json!({"status": "backlog"})))),
            "details"
        );
        assert_eq!(
            opening_tab(Some(&task(json!({"status": "in_review"})))),
            "thread"
        );
        let plan =
            json!({"labels": ["diagram", "plan"], "document_at": "2026-01-01T00:00:00.000Z"});
        let mut ready = plan.clone();
        ready["status"] = json!("in_review");
        assert_eq!(opening_tab(Some(&task(ready))), "plan");
        let mut working = plan.clone();
        working["status"] = json!("in_progress");
        assert_eq!(opening_tab(Some(&task(working))), "thread");
        let mut running = plan;
        running["status"] = json!("todo");
        running["running"] = json!(true);
        assert_eq!(opening_tab(Some(&task(running))), "details");
        assert_eq!(
            opening_tab(Some(&task(json!({"work_dir": "docs/x", "status": "todo"})))),
            "thread"
        );
        for ty in ["assistant", "pens", "pen", "stack", "learning"] {
            assert_eq!(
                opening_tab(Some(&task(json!({"task_type": ty, "status": "todo"})))),
                "thread",
                "{ty}"
            );
        }
        assert_eq!(
            opening_tab(Some(&task(
                json!({"task_type": "scratch", "status": "todo"})
            ))),
            "details"
        );
    }

    #[test]
    fn has_the_tabs_its_kind_has() {
        let of = TabsOf::default();
        assert_eq!(
            tabs(&task(json!({})), &of),
            ["thread", "changes", "code", "review", "terminal", "details"]
        );
        assert_eq!(
            tabs(&task(json!({"task_type": "scratch"})), &of),
            ["thread", "terminal", "details"]
        );
        assert_eq!(
            tabs(
                &task(json!({"task_type": "assistant", "project_id": null})),
                &of
            ),
            [
                "thread", "brief", "memory", "routines", "actions", "terminal", "details"
            ]
        );
        let doc = task(json!({"labels": ["plan"], "document_at": "2026-01-01T00:00:00.000Z"}));
        assert_eq!(
            tabs(&doc, &of),
            [
                "plan", "thread", "changes", "code", "review", "terminal", "details"
            ]
        );
        // A label without a document yet has no tab, and a missing tab shows the thread.
        let t = task(json!({"labels": ["plan"]}));
        let ts = tabs(&t, &of);
        assert_eq!(shown_tab(&t, &ts, "plan"), "thread");
        assert_eq!(shown_tab(&t, &ts, "brief"), "thread");
        assert_eq!(shown_tab(&t, &ts, "tool:x"), "tool:x");
        assert_eq!(shown_tab(&t, &ts, "details"), "details");
    }

    #[test]
    fn knows_what_kind_of_task_it_is() {
        let f = facts(&task(json!({})));
        assert!(f.code && !f.lasting && !f.scratch);
        let f = facts(&task(json!({"task_type": "pens", "project_id": null})));
        assert!(f.lasting && f.pens_thread && !f.code);
        let f = facts(&task(json!({"project_id": null, "group_name": "web"})));
        assert!(f.group_task && !f.code);
        let f = facts(&task(json!({"use_worktree": true})));
        assert!(f.show_merges_into);
        let f = facts(&task(json!({"use_worktree": true, "status": "done"})));
        assert!(!f.show_merges_into);
    }

    #[test]
    fn keys_and_costs() {
        let t = task(json!({"project_id": null, "task_type": "scratch", "number": 4}));
        assert_eq!(task_key(&t, None), "S-4");
        let t = task(json!({"project_id": null, "task_type": "assistant", "number": 1}));
        assert_eq!(task_key(&t, None), "A-1");
        let t = task(json!({"project_id": null, "group_name": "g", "number": 2}));
        assert_eq!(task_key(&t, None), "G-2");
        assert_eq!(cost(0.), None);
        assert_eq!(cost(0.004).as_deref(), Some("<$0.01"));
        assert_eq!(cost(1.234).as_deref(), Some("$1.23"));
    }

    #[test]
    fn reads_the_checks_of_the_pull_request_the_task_has() {
        let checks = json!({"url": "https://github.com/Dire-Kiwi/Huntaway/pull/42", "head": "abcdef0123", "outcome": "failed",
            "failed": [{"name": "CI / test", "conclusion": "failure", "url": null}], "more_failed": 0, "pending": 1, "passed": 3,
            "since": "2026-01-01T00:00:00.000Z"});
        let t = task(
            json!({"pr_url": "https://www.github.com/dire-kiwi/huntaway/pull/42/files", "pr_checks": checks}),
        );
        assert!(failed_checks(&t).is_some());
        let t = task(
            json!({"pr_url": "https://github.com/dire-kiwi/huntaway/pull/43", "pr_checks": checks}),
        );
        assert!(pr_checks(&t).is_none());
        let t = task(
            json!({"pr_url": "https://github.com/dire-kiwi/huntaway/pull/42", "pr_checks": checks, "status": "done"}),
        );
        assert!(pr_checks(&t).is_some() && failed_checks(&t).is_none());
    }

    #[test]
    fn says_why_a_call_failed_as_the_page_does() {
        let f = |v: Value| error_text(&CallError::Failed(v)).unwrap();
        assert_eq!(
            f(json!({"_tag": "NotFound", "what": "task", "id": "x"})),
            "No task x here."
        );
        assert_eq!(
            f(json!({"_tag": "Invalid", "field": "title", "reason": "blank"})),
            "title: blank"
        );
        assert_eq!(f(json!({"_tag": "Invalid"})), "Not valid.");
        assert_eq!(
            f(json!({"_tag": "Unavailable", "what": "the host"})),
            "The host: not available"
        );
        assert_eq!(f(json!({"_tag": "Forbidden"})), "Forbidden");
        assert_eq!(error_text(&CallError::Interrupted), None);
    }
}
