//! A task as an agent is told of it: in short in a list, and with everything it has, in bounded pages.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::{Map, Value, json};

use super::reach::Reach;
use crate::contract::types::*;
use crate::error::Res;
use crate::mcp::{Told, no};
use crate::profiles::{self, configs};
use crate::tasks::lanes::{self, Link, is_merged};
use crate::tasks::{pens, repo};
use crate::threads::readers;
use crate::workflows::state::latest_runs;
use crate::workflows::store as workflow_runs;

pub const FIELD_LIMIT: usize = 2000;
const FIELD_MAX: usize = 4000;
const OVERVIEW: usize = 6000;
const FIELD_INLINE: usize = 1000;
const CLOSED: &str = "the task it lands after was closed without being merged: ask the user where it merges now";
const DELETED: &str = "the task it landed after was deleted: ask the user where it merges now";

fn sorted(v: &Value) -> Value {
    match v {
        Value::Array(list) => list.iter().map(sorted).collect(),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            keys.into_iter().map(|k| (k.clone(), sorted(&map[k]))).collect::<Map<_, _>>().into()
        }
        other => other.clone(),
    }
}
fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(&sorted(v)).unwrap_or_default()
}
fn text_of(v: &Value) -> String {
    v.as_str().map_or_else(|| pretty(v), str::to_owned)
}

/// All a task has, with what is too long only named: `field` reads those.
pub fn overview(details: &Map<String, Value>) -> Value {
    let (mut out, mut lengths, mut omitted, mut left) = (Map::new(), Map::new(), vec![], OVERVIEW);
    let mut names: Vec<&String> = details.keys().collect();
    names.sort();
    for name in names {
        let value = &details[name];
        lengths.insert(name.clone(), text_of(value).chars().count().into());
        let size = pretty(value).len();
        if size <= FIELD_INLINE && size <= left {
            left -= size;
            out.insert(name.clone(), value.clone());
        } else {
            omitted.push(name);
        }
    }
    out.insert("omitted_fields".into(), json!(omitted));
    out.insert("field_lengths".into(), lengths.into());
    out.into()
}

pub fn field(details: &Map<String, Value>, name: &str, offset: usize, limit: usize) -> Told<Value> {
    let Some(value) = details.get(name) else {
        let mut names: Vec<&str> = details.keys().map(String::as_str).collect();
        names.sort_unstable();
        return Err(no(format!("unknown task field {}; available fields: {} (see get_task's field_lengths)", json!(name), names.join(", "))));
    };
    if limit == 0 || limit > FIELD_MAX {
        return Err(no(format!("limit must be between 1 and {FIELD_MAX}")));
    }
    let text = text_of(value);
    let total = text.chars().count();
    let content: String = text.chars().skip(offset).take(limit).collect();
    let length = content.chars().count();
    Ok(json!({
        "task_id": details["id"],
        "field": name,
        "format": if value.is_string() { "text" } else { "json" },
        "offset": offset,
        "limit": limit,
        "length": length,
        "total_length": total,
        "next_offset": Some(offset + length).filter(|next| *next < total),
        "content": content,
    }))
}

fn brief(t: &Task) -> Value {
    json!({"key": t.key, "title": t.title, "status": t.status, "merged": is_merged(t)})
}
fn starts_from(from: &StartFrom, siblings: &[Task]) -> String {
    match from {
        StartFrom::Branch { branch } => format!("branch {branch}"),
        StartFrom::Task { task_id } => siblings.iter().find(|t| t.id == *task_id).map_or_else(|| "a deleted task".into(), |t| format!("task {}", t.key)),
        StartFrom::PullRequest { number, repo } => format!("pull request {}#{number}", repo.as_deref().unwrap_or_default()),
        StartFrom::Commit { commit } => format!("commit {}", crate::platform::text::head(commit, 12)),
    }
}

const SUMMARY: [&str; 11] = ["id", "key", "title", "status", "resolution", "running", "attention_reason", "branch", "preview_url", "pr_url", "project_id"];

/// Tells of tasks, keeping the projects' others it has read.
pub struct Teller<'a> {
    pub reach: &'a Reach<'a>,
    projects: RefCell<HashMap<String, Rc<Vec<Task>>>>,
}
impl<'a> Teller<'a> {
    pub fn new(reach: &'a Reach<'a>) -> Self {
        Self { reach, projects: RefCell::default() }
    }
    fn siblings(&self, t: &Task) -> Res<Rc<Vec<Task>>> {
        let Some(project) = &t.project_id else { return Ok(Rc::default()) };
        if let Some(known) = self.projects.borrow().get(project) {
            return Ok(known.clone());
        }
        let read = Rc::new(repo::project_tasks(self.reach.c, project)?);
        self.projects.borrow_mut().insert(project.clone(), read.clone());
        Ok(read)
    }

    pub fn summary(&self, t: &Task) -> Res<Map<String, Value>> {
        let c = self.reach.c;
        let all = serde_json::to_value(t)?;
        let mut v: Map<String, Value> = SUMMARY.iter().map(|k| ((*k).to_owned(), all[*k].clone())).collect();
        let mut set = |k: &str, x: Value| drop(v.insert(k.into(), x));
        set("review", t.review.as_ref().map_or(Value::Null, |r| json!({"state": r.state, "summary": r.summary, "issues": r.issues})));
        set("profile", json!(profiles::get(c, &t.profile_id)?.map(|p| p.name)));
        set("host", self.reach.app.identity.host_name.clone().into());
        if !t.external_links.is_empty() {
            set("external_links", json!(t.external_links));
        }
        if t.starred {
            set("starred", true.into());
        }
        if let Some(id) = &t.claude_config_id {
            set("claude_config_id", id.clone().into());
            if let Some(config) = configs::get(c, id)? {
                set("agent", json!(config.agent));
            }
        }
        if let Some(model) = t.model.as_ref().filter(|m| !m.is_empty()) {
            set("model", model.clone().into());
        }
        if let Some(effort) = t.effort {
            set("effort", json!(effort));
        }
        if let Some(at) = &t.remind_at {
            set("remind_at", at.clone().into());
            set("reminder", json!(t.reminder));
        }
        Ok(v)
    }

    /// Where it merges, and what it waits for.
    fn lanes(&self, t: &Task, siblings: &[Task], v: &mut Map<String, Value>) {
        let mut set = |k: &str, x: Value| drop(v.insert(k.into(), x));
        if let Some(into) = &t.merges_into {
            let target = siblings.iter().find(|x| x.id == *into);
            set("merges_into", target.map_or_else(|| json!({"key": null, "title": null, "status": "deleted", "merged": false}), brief));
            if lanes::target_state(siblings, t).is_broken() {
                set("merge_held", "the task it merges into was closed without being merged, or deleted: ask the user where it merges now".into());
            }
        }
        if t.status != Status::Done {
            let on_github = t.github_stack;
            let said = match lanes::stack_state(siblings, t) {
                Link::None | Link::Merged => None,
                Link::Open => Some("waits for the task it lands after to be merged before it merges"),
                Link::Restack if on_github.is_some() => Some("GitHub is restacking it onto where the task it lands after went"),
                Link::Restack => Some("the board is restacking it onto where the task it lands after went"),
                Link::Conflict => Some("it couldn't be restacked onto where the task it lands after went: its agent rebases it"),
                Link::Closed => Some(CLOSED),
                Link::Deleted => Some(DELETED),
            };
            if let Some(said) = said {
                set("stack", said.into());
                if said == CLOSED || said == DELETED {
                    set("merge_held", said.into());
                } else {
                    set("github_stack", json!(on_github.map(|n| format!("its pull request is in stack #{n} on GitHub, with the one below's"))));
                }
            }
            if t.stack_run.is_some() {
                set("stack_merge", "merging with its stack as one run: its levels merge bottom first, and nothing else merges between them".into());
            }
            if let Some(carries) = &t.carries {
                let whose = carries.key.as_deref().unwrap_or("a deleted task");
                let said = format!(
                    "its branch may still have the commits of {whose}, which was closed without being merged: its merge asks the user whether to keep them"
                );
                set("carries", said.into());
            }
        }
        if t.kind == TaskKind::Task {
            let mut incoming: Vec<&Task> = siblings.iter().filter(|x| x.merges_into.as_ref() == Some(&t.id) && x.kind == TaskKind::Task).collect();
            incoming.sort_by(|a, b| a.position.total_cmp(&b.position).then_with(|| a.created_at.cmp(&b.created_at)));
            if !incoming.is_empty() {
                set("merging_into_it", incoming.into_iter().map(brief).collect());
            }
        }
    }

    pub fn summarize(&self, t: &Task) -> Res<Map<String, Value>> {
        let c = self.reach.c;
        let siblings = self.siblings(t)?;
        let mut v = self.summary(t)?;
        if !t.depends_on.is_empty() {
            let deps = repo::many(c, &t.depends_on)?;
            let deps: Vec<Value> = deps.iter().filter(|d| d.project_id.is_some() && d.project_id == t.project_id).map(brief).collect();
            if !deps.is_empty() {
                v.insert("depends_on".into(), deps.into());
            }
        }
        if let Some(from) = &t.start_from {
            v.insert("start_from".into(), starts_from(from, &siblings).into());
            if t.branch.is_some() {
                v.insert("base_branch".into(), json!(t.base_branch));
            }
        }
        self.lanes(t, &siblings, &mut v);
        let mut set = |k: &str, x: Value| drop(v.insert(k.into(), x));
        if t.waiting {
            set("queued_for_dependencies", true.into());
        }
        if let Some(group) = t.group_name.as_ref().filter(|_| t.project_id.is_none()) {
            set("group_task", group.clone().into());
        }
        if t.kind == TaskKind::Task {
            let known = [(DocumentLabel::Plan, "plan.html"), (DocumentLabel::Artifact, "artifact.html"), (DocumentLabel::Diagram, "diagram.mmd")];
            let labels: Vec<_> = known.into_iter().filter(|(l, _)| t.labels.contains(l)).collect();
            if !labels.is_empty() {
                set("labels", labels.iter().map(|(l, _)| json!(l)).collect());
                if t.document_at.is_some() {
                    let dir = self.reach.app.dir.documents(&t.id);
                    let files = labels.iter().map(|(l, file)| (l.as_str().to_owned(), Value::from(dir.join(file).to_string_lossy())));
                    set("documents", files.collect::<Map<_, _>>().into());
                }
            }
            if let Some(kind) = t.task_type {
                set("type", json!(kind));
                if kind == TaskType::Pen
                    && let Some(pen) = pens::all(c)?.into_iter().find(|p| p.thread_id.as_ref() == Some(&t.id))
                {
                    set("thread_of_pen", pen.name.into());
                }
            }
        }
        if let Some(pen) = t.pen_id.as_deref().map_or(Ok(None), |id| pens::get(c, id))? {
            set("pen", pen.name.into());
        }
        if let Some(branch) = t.set_branch.as_ref().filter(|_| t.branch.is_none()) {
            set("set_branch", branch.clone().into());
        }
        if t.kind == TaskKind::Task {
            let of = repo::in_set(c, t.lead_id.as_ref().unwrap_or(&t.id))?;
            if of.len() > 1 {
                let one = |x: &Task| {
                    let mut told = brief(x);
                    told["project_id"] = json!(x.project_id);
                    told["lead"] = x.lead_id.is_none().into();
                    told
                };
                set("set", of.iter().map(one).collect());
            }
        }
        Ok(v)
    }

    pub fn details(&self, t: &Task) -> Res<Map<String, Value>> {
        let c = self.reach.c;
        let mut v = self.summarize(t)?;
        let mut set = |k: &str, x: Value| drop(v.insert(k.into(), x));
        set("description", t.description.clone().into());
        set("worktree_path", json!(t.worktree_path));
        set("last_message", json!(readers::last_assistant_text(c, &t.id)?));
        if let Some(stack) = lanes::stack_of(&self.siblings(t)?, t) {
            set("stack_title", json!(stack.bottom.stack_title));
            set("stack_description", json!(stack.bottom.stack_description));
        }
        let boards: Vec<String> = self.reach.boards()?.into_iter().map(|b| b.id).collect();
        let created = repo::wanted(c, "t.created_by = ? AND t.kind = 'task' ORDER BY t.created_at", [&t.id])?;
        let created: Vec<&Task> = created.iter().filter(|x| boards.contains(&x.profile_id)).collect();
        if !created.is_empty() {
            set("created_tasks", created.into_iter().map(|x| self.summary(x).map(Value::from)).collect::<Res<_>>()?);
        }
        let runs = workflow_runs::of_task(c, &t.id)?;
        let runs = latest_runs(&runs, false).into_iter().map(|r| {
            let step = |n: &WorkflowNode| {
                let own = r.nodes.get(n.id()).cloned().unwrap_or_default();
                json!({"name": n.name(), "state": own.state, "port": own.port, "text": own.text, "issues": own.issues.unwrap_or_default()})
            };
            let steps: Vec<Value> = r.graph.nodes.iter().filter(|n| matches!(n, WorkflowNode::Agent { .. })).map(step).collect();
            let name = workflow_runs::get(c, &r.workflow_id)?.map(|w| w.name);
            Ok(json!({"workflow": name, "state": r.state, "started_at": r.created_at, "steps": steps}))
        });
        let runs = runs.collect::<Res<Vec<_>>>()?;
        if !runs.is_empty() {
            v.insert("workflows".into(), runs.into());
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_field_is_named_and_read_in_pages() {
        let details = json!({"id": "t", "title": "é", "description": "é".repeat(2500), "tags": ["a"]});
        let details = details.as_object().unwrap();
        let told = overview(details);
        assert_eq!(told["omitted_fields"], json!(["description"]));
        assert_eq!(told["field_lengths"], json!({"id": 1, "title": 1, "description": 2500, "tags": 9}));
        let page = field(details, "description", 2000, FIELD_LIMIT).unwrap();
        assert_eq!((&page["length"], &page["total_length"], &page["next_offset"]), (&json!(500), &json!(2500), &Value::Null));
        assert_eq!(field(details, "description", 0, 10).unwrap()["next_offset"], 10);
        assert_eq!(field(details, "tags", 0, 100).unwrap()["format"], "json");
        assert!(field(details, "nope", 0, 10).unwrap_err().message.starts_with("unknown task field \"nope\"; available fields: description, id"));
        assert!(field(details, "id", 0, 5000).is_err());
    }
}
