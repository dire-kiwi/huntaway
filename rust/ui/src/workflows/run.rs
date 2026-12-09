//! A task's workflow runs (task/Workflows.tsx): `workflows.runsOfTask` read while the task shows (and again on its
//! `workflow_runs_changed` and its project's `workflows_changed`), the tabs its steps show their output in
//! (`wf:<label>`), a tab's view (`WorkflowTabView`: each step's state, issues and text, Stop and Run again) and the
//! details' list (`WorkflowsList`: how each workflow last ran on the task, and Run).

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, Context, Entity, Hsla, IntoElement, ParentElement, SharedString, Styled,
    Task as GTask, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::query::{Query, QueryOptions};
use huntaway_client::route::Router;
use huntaway_protocol::contracts::{
    TaskKind, TaskWorkflowRuns, WorkflowNode, WorkflowNodeRun, WorkflowNodeState, WorkflowRun,
    WorkflowRunSource, WorkflowRunState,
};
use huntaway_protocol::domain::Task;
use huntaway_protocol::domain::workflow::workflow_waiting_at;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, Status, icon};
use serde_json::json;

/// A task's runs, held while it shows, and the Run and Stop on their way (by workflow or run id) with their failure.
pub struct RunsQuery {
    query: Query,
    busy: HashSet<String>,
    error: Option<String>,
    _watch: GTask<()>,
}

impl RunsQuery {
    fn new(client: &Client, host: &str, task: &str, cx: &mut Context<Self>) -> Self {
        let query = client.query(
            host,
            "workflows.runsOfTask",
            json!({"task_id": task}),
            QueryOptions::default(),
        );
        let changes = query.state.clone();
        let watch = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = changes.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            query,
            busy: HashSet::new(),
            error: None,
            _watch: watch,
        }
    }

    pub fn data(&self) -> Option<TaskWorkflowRuns> {
        match self.query.state.get().value {
            Some(Ok(v)) => serde_json::from_value(v).ok(),
            _ => None,
        }
    }
}

/// Whether a task has workflows: a project's own task.
pub fn has_workflows(task: &Task) -> bool {
    task.kind == TaskKind::Task && task.project_id.is_some()
}

/// The task's runs query, kept while the task's view draws it.
pub fn runs_query(
    client: &Client,
    task: &HostItem<Task>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<RunsQuery>> {
    if !has_workflows(task) {
        return None;
    }
    let (client, host, id) = (client.clone(), task.host_id.to_string(), task.id.clone());
    Some(window.use_keyed_state(
        SharedString::from(format!("workflow-runs:{host}:{id}")),
        cx,
        move |_, cx| RunsQuery::new(&client, &host, &id, cx),
    ))
}

/// The task's latest runs and its project's workflows, or none until they're read.
pub fn runs_of(
    client: &Client,
    task: &HostItem<Task>,
    window: &mut Window,
    cx: &mut App,
) -> Option<TaskWorkflowRuns> {
    runs_query(client, task, window, cx).and_then(|q| q.read(cx).data())
}

/// The tabs the task's workflow steps show their output in, in the order their workflows' graphs have them.
pub fn workflow_tabs(data: Option<&TaskWorkflowRuns>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in data.map(|d| d.runs.as_slice()).unwrap_or(&[]).iter().rev() {
        for n in &r.graph.nodes {
            // A step its run skipped adds no tab.
            if let WorkflowNode::Agent(a) = n
                && let Some(tab) = a.tab.as_ref().filter(|t| !t.is_empty())
                && let Some(st) = r.nodes.get(&a.id)
                && st.state != WorkflowNodeState::Skipped
            {
                let t = format!("wf:{tab}");
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    }
    out
}

/// Whether any of the task's workflows is running, which Stop stops too.
pub fn workflow_running(data: Option<&TaskWorkflowRuns>) -> bool {
    data.is_some_and(|d| d.runs.iter().any(|r| r.state == WorkflowRunState::Running))
}

/// What a step's state reads as, e.g. "Running…" or "Found issues", with its icon and tone.
fn step_state(r: &WorkflowNodeRun) -> (&'static str, Icon, Hsla) {
    match r.state {
        WorkflowNodeState::Running => (
            if r.verdict.is_some() {
                "Finishing…"
            } else {
                "Running…"
            },
            Icon::Loader2,
            theme::status(Status::InReview).into(),
        ),
        WorkflowNodeState::Done if r.port.as_deref() == Some("issues") => (
            "Found issues",
            Icon::AlertTriangle,
            theme::status(Status::NeedsAttention).into(),
        ),
        WorkflowNodeState::Done => (
            if r.port.as_deref() == Some("pass") {
                "Passed"
            } else {
                "Done"
            },
            Icon::CheckCircle2,
            tw::emerald_400().into(),
        ),
        WorkflowNodeState::Failed => ("Failed", Icon::AlertTriangle, tw::red_400().into()),
        WorkflowNodeState::Stopped => ("Stopped", Icon::CircleSlash, theme::faint().into()),
        WorkflowNodeState::Skipped => ("Skipped", Icon::CircleSlash, theme::faint().into()),
        WorkflowNodeState::Pending => ("Waiting", Icon::CircleSlash, theme::faint().into()),
    }
}

fn ago(iso: &str) -> String {
    crate::settings::parts::time_ago(iso)
}

/// A run's state as a line, e.g. "Running · started 3 min ago".
fn run_line(r: &WorkflowRun) -> String {
    let how = if r.source == WorkflowRunSource::Manual {
        "run by hand"
    } else {
        "started"
    };
    let state = match r.state {
        WorkflowRunState::Running => "Running",
        WorkflowRunState::Stopped => "Stopped",
        WorkflowRunState::Done => "Finished",
    };
    format!(
        "{state} · {how} {}{}",
        ago(&r.created_at),
        r.head
            .as_ref()
            .map(|h| format!(" on {}", &h[..h.len().min(7)]))
            .unwrap_or_default()
    )
}

/// Whether run `r` ran step `id`.
fn ran(r: &WorkflowRun, id: &str) -> bool {
    r.nodes.get(id).is_some_and(|s| {
        !matches!(
            s.state,
            WorkflowNodeState::Pending | WorkflowNodeState::Skipped
        )
    })
}

/// Runs `method` for the task's view: `key` busy meanwhile, its failure under the runs.
fn act(
    q: &Entity<RunsQuery>,
    client: &Client,
    host: &str,
    key: String,
    method: &'static str,
    payload: serde_json::Value,
    cx: &mut App,
) {
    q.update(cx, |s, cx| {
        s.busy.insert(key.clone());
        s.error = None;
        cx.notify();
    });
    let (client, host, q) = (client.clone(), host.to_string(), q.downgrade());
    cx.spawn(async move |cx| {
        let r = client.mutate(&host, method, payload).await;
        let _ = q.update(cx, |s, cx| {
            s.busy.remove(&key);
            if let Err(e) = r {
                s.error = Some(e.to_string());
            }
            cx.notify();
        });
    })
    .detach();
}

/// Markdown (`<Markdown text>`: `prose-chat`, kept while it shows under `key`).
fn markdown(key: String, text: &str, window: &mut Window, cx: &mut App) -> AnyElement {
    let text = text.to_string();
    window
        .use_keyed_state(SharedString::from(key), cx, move |_, cx| {
            let options = crate::markdown::page_options(cx);
            crate::markdown::view(text, options, cx)
        })
        .into_any_element()
}

fn error_box(e: String) -> AnyElement {
    div()
        .rounded(px(4.))
        .bg(theme::alpha(tw::red_500(), 0.1))
        .p(px(8.))
        .text_px(11.5)
        .text_color(tw::red_300())
        .child(huntaway_a11y::text(e))
        .into_any_element()
}

/// A workflow tab (`WorkflowTabView`): the output of each step that shows in it, from the latest run of each workflow
/// that ran it, with how it went; in the tab's scrolling column (`mx-auto max-w-3xl px-5 py-5`).
pub fn tab_view(
    client: &Client,
    router: Option<&Router>,
    task: &HostItem<Task>,
    label: &str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let q = runs_query(client, task, window, cx);
    let data = q.as_ref().and_then(|q| q.read(cx).data());
    let inner: AnyElement = match (&q, data) {
        (Some(q), Some(data)) => {
            // Each step from its workflow's latest run that ran it, or else its latest.
            let mut shown: HashMap<String, Vec<String>> = HashMap::new();
            let mut placed: HashSet<String> = HashSet::new();
            for r in &data.runs {
                for n in &r.graph.nodes {
                    let WorkflowNode::Agent(a) = n else { continue };
                    let key = format!("{}|{}", r.workflow_id, a.id);
                    if a.tab.as_deref() != Some(label)
                        || !r.nodes.contains_key(&a.id)
                        || placed.contains(&key)
                    {
                        continue;
                    }
                    let pick = data
                        .runs
                        .iter()
                        .find(|x| x.workflow_id == r.workflow_id && ran(x, &a.id))
                        .unwrap_or(r);
                    placed.insert(key);
                    shown.entry(pick.id.clone()).or_default().push(a.id.clone());
                }
            }
            let runs: Vec<&WorkflowRun> = data
                .runs
                .iter()
                .filter(|r| shown.contains_key(&r.id))
                .collect();
            if runs.is_empty() {
                div()
                    .text_px(12.5)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("Nothing here yet: a workflow's steps show their output here once they run."))
                    .into_any_element()
            } else {
                let mut col = div().flex().flex_col().gap(px(20.)).text_px(12.5);
                for r in runs {
                    col = col.child(run_block(
                        q,
                        client,
                        router,
                        task,
                        r,
                        label,
                        shown.get(&r.id).map(Vec::as_slice).unwrap_or(&[]),
                        window,
                        cx,
                    ));
                }
                col.into_any_element()
            }
        }
        _ => div()
            .text_px(12.5)
            .text_color(theme::muted())
            .child(huntaway_a11y::text("Loading…"))
            .into_any_element(),
    };
    div()
        .id("workflow-tab")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .mx_auto()
                .w_full()
                .max_w(px(768.))
                .px(px(20.))
                .py(px(20.))
                .child(inner),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn run_block(
    q: &Entity<RunsQuery>,
    client: &Client,
    router: Option<&Router>,
    task: &HostItem<Task>,
    run: &WorkflowRun,
    label: &str,
    only: &[String],
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let steps: Vec<&huntaway_protocol::contracts::AgentNode> = run
        .graph
        .nodes
        .iter()
        .filter_map(|n| match n {
            WorkflowNode::Agent(a) if a.tab.as_deref() == Some(label) && only.contains(&a.id) => {
                Some(a)
            }
            _ => None,
        })
        .collect();
    let s = q.read(cx);
    let busy = s.busy.contains(&run.id) || s.busy.contains(&run.workflow_id);
    let error = s.error.clone();
    let host = task.host_id.to_string();
    let button: Option<AnyElement> = if run.state == WorkflowRunState::Running {
        let (q, client, host, id) = (q.clone(), client.clone(), host.clone(), run.id.clone());
        Some(
            Button::new(SharedString::from(format!("workflow-stop-{}", run.id)))
                .small()
                .ghost()
                .disabled(busy)
                .icon(Icon::Square, 10.)
                .label("Stop")
                .on_click(move |_, _, cx| {
                    act(
                        &q,
                        &client,
                        &host,
                        id.clone(),
                        "workflows.stopRun",
                        json!({"id": id}),
                        cx,
                    )
                })
                .into_any_element(),
        )
    } else if run.workflow_name.is_some() {
        let (q, client, host, wid, tid) = (
            q.clone(),
            client.clone(),
            host.clone(),
            run.workflow_id.clone(),
            task.id.clone(),
        );
        Some(
            Button::new(SharedString::from(format!("workflow-again-{}", run.id)))
                .small()
                .ghost()
                .disabled(busy || task.running)
                .title(if task.running {
                    "Wait for the agent to finish"
                } else {
                    "Run the workflow on this task again"
                })
                .icon(if busy { Icon::Loader2 } else { Icon::Play }, 11.)
                .label("Run again")
                .on_click(move |_, _, cx| {
                    act(
                        &q,
                        &client,
                        &host,
                        wid.clone(),
                        "workflows.run",
                        json!({"id": wid, "task_id": tid}),
                        cx,
                    )
                })
                .into_any_element(),
        )
    } else {
        None
    };
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .text_px(11.5)
        .text_color(theme::faint())
        .child(icon(Icon::Workflow, 12., theme::faint()))
        .child(
            div().medium().text_color(theme::muted()).child(
                run.workflow_name
                    .clone()
                    .unwrap_or_else(|| "A deleted workflow".into()),
            ),
        )
        .child(div().child(huntaway_a11y::text(format!("· {}", run_line(run)))))
        .when_some(
            run.detail
                .clone()
                .filter(|_| run.state == WorkflowRunState::Stopped),
            |d, detail| d.child(div().child(huntaway_a11y::text(format!("· {detail}")))),
        )
        .child(div().ml_auto().flex().gap(px(6.)).children(button));
    let several = steps.len() > 1;
    let mut col = div().flex().flex_col().gap(px(12.)).child(head);
    for a in steps {
        let Some(r) = run.nodes.get(&a.id) else {
            continue;
        };
        let (text, glyph, tone) = step_state(r);
        let mut step = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(several, |d| {
                d.rounded(px(6.))
                    .border_1()
                    .border_color(theme::line())
                    .p(px(10.))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(tone)
                    .child(icon(glyph, 12., tone))
                    .child(div().child(huntaway_a11y::text(text)))
                    .child(
                        div()
                            .medium()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(format!("· {}", a.name))),
                    )
                    .when_some(r.label.clone(), |d, l| {
                        d.child(
                            div()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(format!("· {l}"))),
                        )
                    }),
            );
        if let Some(issues) = r.issues.as_ref().filter(|i| !i.is_empty())
            && r.port.as_deref() != Some("pass")
        {
            let mut list = div().flex().flex_col().gap(px(6.)).pl(px(20.));
            for (i, issue) in issues.iter().enumerate() {
                list = list.child(
                    div()
                        .relative()
                        .child(
                            div()
                                .absolute()
                                .left(px(-20.))
                                .w(px(16.))
                                .text_right()
                                .child(huntaway_a11y::text(format!("{}.", i + 1))),
                        )
                        .child(markdown(
                            format!("wf-issue:{}:{}:{i}:{issue}", run.id, a.id),
                            issue,
                            window,
                            cx,
                        )),
                );
            }
            step = step.child(list);
        }
        if let Some(t) = r.text.as_ref().filter(|t| !t.is_empty())
            && !matches!(
                r.state,
                WorkflowNodeState::Running | WorkflowNodeState::Skipped
            )
        {
            // `prose-chat` sets its own colour (the page's text), whatever the step's.
            step = step.child(markdown(
                format!("wf-text:{}:{}:{t}", run.id, a.id),
                t,
                window,
                cx,
            ));
        }
        if let Some(thread) = r.thread_id.clone() {
            let router = router.cloned();
            step = step.child(
                div().flex().child(
                    Button::new(SharedString::from(format!("workflow-thread-{}", a.id)))
                        .small()
                        .ghost()
                        .icon(Icon::MessageSquareText, 12.)
                        .label("Thread")
                        .on_click(move |_, _, _| {
                            if let Some(r) = &router {
                                r.open_task(&thread, None, false);
                            }
                        }),
                ),
            );
        }
        col = col.child(step);
    }
    col.children(error.map(error_box)).into_any_element()
}

/// The task's workflows in its details (`WorkflowsList`): how each last ran on it, and Run to run one now. None when
/// the project has none.
pub fn workflows_list(
    client: &Client,
    task: &HostItem<Task>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let q = runs_query(client, task, window, cx)?;
    let data = q.read(cx).data()?;
    if data.workflows.is_empty() {
        return None;
    }
    let s = q.read(cx);
    let error = s.error.clone();
    let busy = s.busy.clone();
    let host = task.host_id.to_string();
    let mut col = div().flex().flex_col().gap(px(6.)).text_px(12.5);
    for w in &data.workflows {
        let last = data.runs.iter().find(|r| r.workflow_id == w.id);
        let running = last.is_some_and(|r| r.state == WorkflowRunState::Running);
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id(SharedString::from(format!("workflow-list-{}", w.id)))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(if w.enabled {
                        theme::muted()
                    } else {
                        theme::faint()
                    })
                    .when(!w.enabled, |d| {
                        d.tooltip(huntaway_widgets::tooltip::text("Off: it runs only by hand"))
                    })
                    .child(huntaway_a11y::text(w.name.clone())),
            )
            .when_some(last, |d, last| {
                d.child(
                    div()
                        .flex_none()
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(if last.state != WorkflowRunState::Running {
                            ago(&last.created_at)
                        } else if workflow_waiting_at(last).is_some() {
                            "waiting for the agent".into()
                        } else {
                            "running".into()
                        }),
                )
            });
        if running {
            row = row.child(icon(Icon::Loader2, 12., theme::status(Status::InReview)));
        } else {
            let on = busy.contains(&w.id);
            let (q, client, host, wid, tid, name) = (
                q.clone(),
                client.clone(),
                host.clone(),
                w.id.clone(),
                task.id.clone(),
                w.name.clone(),
            );
            row = row.child(
                Button::new(SharedString::from(format!("workflow-run-{}", w.id)))
                    .small()
                    .ghost()
                    .disabled(on || task.running)
                    .title(if task.running {
                        "Wait for the agent to finish"
                    } else {
                        "Run it on this task now"
                    })
                    .icon(if on { Icon::Loader2 } else { Icon::Play }, 11.)
                    .label("Run")
                    .aria_label(format!("Run {}", w.name))
                    .on_click(move |_, _, cx| {
                        let _ = &name;
                        act(
                            &q,
                            &client,
                            &host,
                            wid.clone(),
                            "workflows.run",
                            json!({"id": wid, "task_id": tid}),
                            cx,
                        )
                    }),
            );
        }
        col = col.child(row);
    }
    Some(col.children(error.map(error_box)).into_any_element())
}
