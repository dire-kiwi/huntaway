//! A task as the board's tools give it to agents (mcp/tools/taskJson.ts; docs/plan/inventory/03-mcp.md, section 3):
//! never the stored row. `summary` is what every list has, `summarize` adds how it stands with the tasks around it,
//! `details` what `get_task` reads, which it bounds (`overview`) and `get_task_field` pages (`field`).

use std::collections::HashMap;

use huntaway_board::tasks::checks::merged;
use huntaway_board::tasks::repo as task_repo;
use huntaway_board::wire;
use huntaway_protocol::contracts::{
    DocumentLabel, StartFrom, Status, Task, TaskKind, TaskRestack, TaskType,
};
use huntaway_store::rows::{pen, task as task_rows};
use serde_json::{Map, Value, json};

use super::Board;
use super::common::{quoted, told};
use crate::js;
use crate::tool::{Caller, ToolError};

/// How many characters `get_task_field` gives by default, and at most.
pub const TASK_FIELD_DEFAULT_LIMIT: i64 = 2000;
pub const TASK_FIELD_MAX_LIMIT: i64 = 4000;

pub type JsonObject = Map<String, Value>;

/// JavaScript's default sort of strings: by UTF-16 code units.
fn js_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// A value with its object keys sorted at every level (`sorted`).
fn sorted(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort_by(|a, b| js_cmp(a, b));
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), sorted(&o[k])))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// Pretty JSON with sorted keys, two-space indents.
fn pretty(v: &Value) -> String {
    js::pretty(&sorted(v))
}

/// A field as it is read: strings as plain text, anything else (null too) as pretty JSON.
fn field_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => pretty(other),
    }
}

fn sorted_keys(details: &JsonObject) -> Vec<&String> {
    let mut names: Vec<&String> = details.keys().collect();
    names.sort_by(|a, b| js_cmp(a, b));
    names
}

/// `get_task`'s bounded overview of `details`: each field inline if its pretty JSON is at most 1000 bytes and fits what
/// is left of 6000 for them all, with every field's length and the ones left out.
pub fn overview(details: &JsonObject) -> JsonObject {
    let mut out = Map::new();
    let mut lengths = Map::new();
    let mut omitted = vec![];
    let mut budget: usize = 6000;
    for name in sorted_keys(details) {
        let value = &details[name];
        lengths.insert(name.clone(), json!(field_text(value).chars().count()));
        let size = pretty(value).len();
        if size <= 1000 && size <= budget {
            budget -= size;
            out.insert(name.clone(), value.clone());
        } else {
            omitted.push(Value::String(name.clone()));
        }
    }
    out.insert("field_lengths".into(), Value::Object(lengths));
    out.insert("omitted_fields".into(), Value::Array(omitted));
    out
}

/// `get_task_field`'s page of one field of `details`, counted in Unicode characters.
pub fn field(
    details: &JsonObject,
    name: &str,
    offset: i64,
    limit: i64,
) -> Result<JsonObject, ToolError> {
    let Some(value) = details.get(name) else {
        return Err(ToolError::other(format!(
            "unknown task field {}; available fields: {} (see get_task's field_lengths)",
            quoted(name),
            sorted_keys(details)
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    };
    if limit == 0 || limit > TASK_FIELD_MAX_LIMIT {
        return Err(ToolError::other(format!(
            "limit must be between 1 and {TASK_FIELD_MAX_LIMIT}"
        )));
    }
    let text: Vec<char> = field_text(value).chars().collect();
    let total = text.len() as i64;
    // `slice(offset, offset + limit)`, as JavaScript reads negative bounds: from the end.
    let at = |i: i64| -> usize {
        if i < 0 {
            (total + i).max(0) as usize
        } else {
            i.min(total) as usize
        }
    };
    let content: String = if offset >= total {
        String::new()
    } else {
        let (from, to) = (at(offset), at(offset + limit));
        if from < to {
            text[from..to].iter().collect()
        } else {
            String::new()
        }
    };
    let length = content.chars().count() as i64;
    let next = offset + length;
    let mut page = Map::new();
    page.insert(
        "task_id".into(),
        details.get("id").cloned().unwrap_or(Value::Null),
    );
    page.insert("field".into(), json!(name));
    page.insert(
        "format".into(),
        json!(if value.is_string() { "text" } else { "json" }),
    );
    page.insert("offset".into(), json!(offset));
    page.insert("limit".into(), json!(limit));
    page.insert("length".into(), json!(length));
    page.insert("total_length".into(), json!(total));
    page.insert(
        "next_offset".into(),
        if next < total {
            json!(next)
        } else {
            Value::Null
        },
    );
    page.insert("content".into(), json!(content));
    Ok(page)
}

fn document_file(l: DocumentLabel) -> &'static str {
    match l {
        DocumentLabel::Plan => "plan.html",
        DocumentLabel::Artifact => "artifact.html",
        DocumentLabel::Diagram => "diagram.mmd",
    }
}

fn v<T: serde::Serialize>(x: &T) -> Value {
    serde_json::to_value(x).unwrap_or(Value::Null)
}

fn brief(t: &Task) -> JsonObject {
    let mut o = Map::new();
    o.insert("key".into(), json!(t.key));
    o.insert("title".into(), json!(t.title));
    o.insert("status".into(), v(&t.status));
    o.insert("merged".into(), json!(merged(t)));
    o
}

type ById<'a> = HashMap<&'a str, &'a Task>;

/// The task stack level `t` lands after (its `start_from` task, when it merges into none): (its id, it if it's there).
fn stacked_below<'a>(t: &Task, all: &ById<'a>) -> Option<(String, Option<&'a Task>)> {
    if t.kind != TaskKind::Task || t.merges_into.is_some() {
        return None;
    }
    match &t.start_from {
        Some(StartFrom::Task { task_id }) => {
            Some((task_id.clone(), all.get(task_id.as_str()).copied()))
        }
        _ => None,
    }
}

/// Where what `t` merges into stands, past its targets that are merged.
fn target_state(t: &Task, all: &ById<'_>) -> &'static str {
    if t.merges_into.is_none() {
        return "none";
    }
    let mut at = t;
    for _ in 0..16 {
        let Some(into) = &at.merges_into else { break };
        let Some(target) = all.get(into.as_str()) else {
            return "deleted";
        };
        if !merged(target) {
            return if target.status == Status::Done {
                "closed"
            } else {
                "open"
            };
        }
        at = target;
    }
    "merged"
}

/// Where stack level `t` stands.
fn stack_state(t: &Task, all: &ById<'_>) -> &'static str {
    if t.status != Status::Done && t.restack == Some(TaskRestack::Due) {
        return "restack";
    }
    if t.status != Status::Done && t.restack == Some(TaskRestack::Conflict) {
        return "conflict";
    }
    let Some((_, below)) = stacked_below(t, all) else {
        return "none";
    };
    let Some(below) = below else {
        return "deleted";
    };
    if merged(below) {
        "merged"
    } else if below.status == Status::Done {
        "closed"
    } else {
        "open"
    }
}

fn stack_said(state: &str) -> Option<&'static str> {
    match state {
        "open" => Some("waits for the task it lands after to be merged before it merges"),
        "conflict" => Some(
            "it couldn't be restacked onto where the task it lands after went: its agent rebases it",
        ),
        "closed" => Some(
            "the task it lands after was closed without being merged: ask the user where it merges now",
        ),
        "deleted" => Some("the task it landed after was deleted: ask the user where it merges now"),
        _ => None,
    }
}

/// What a task starts from, as people and agents read it.
fn describe(sf: &StartFrom, all: &ById<'_>) -> String {
    match sf {
        StartFrom::Branch { branch } => format!("branch {branch}"),
        StartFrom::Task { task_id } => match all.get(task_id.as_str()) {
            None => "a deleted task".into(),
            Some(t) => format!("task {}", t.key),
        },
        StartFrom::PullRequest { number, repo } => {
            format!("pull request {}#{number}", repo.as_deref().unwrap_or(""))
        }
        StartFrom::Commit { commit } => {
            format!("commit {}", commit.chars().take(12).collect::<String>())
        }
    }
}

/// The bottom of the stack `t` is in, or None for a task in none.
fn stack_bottom<'a>(t: &'a Task, siblings: &'a [Task]) -> Option<&'a Task> {
    let all: ById<'a> = siblings.iter().map(|x| (x.id.as_str(), x)).collect();
    let below_of = |x: &Task| -> Option<&'a Task> {
        let b = stacked_below(x, &all)?.1?;
        (b.kind == TaskKind::Task && b.project_id == x.project_id && b.profile_id == x.profile_id)
            .then_some(b)
    };
    let mut bottom = t;
    let mut down = vec![t.id.as_str()];
    let mut b = below_of(t);
    while let Some(x) = b {
        if down.contains(&x.id.as_str()) {
            break;
        }
        down.push(x.id.as_str());
        bottom = x;
        b = below_of(x);
    }
    if bottom.kind != TaskKind::Task {
        return None;
    }
    (bottom.id != t.id
        || siblings
            .iter()
            .any(|x| below_of(x).is_some_and(|b| b.id == bottom.id)))
    .then_some(bottom)
}

impl Board {
    fn project_tasks(&self, project: Option<&str>) -> Result<Vec<Task>, ToolError> {
        match project {
            None => Ok(vec![]),
            Some(p) => self
                .db
                .read(|c| task_repo::project_tasks(c, p).map_err(told)),
        }
    }

    /// What every list has of a task.
    pub fn summary(&self, t: &Task) -> Result<JsonObject, ToolError> {
        let profile = self.reach.profile(&t.profile_id)?;
        let mut o = Map::new();
        o.insert("id".into(), json!(t.id));
        o.insert("key".into(), json!(t.key));
        o.insert("title".into(), json!(t.title));
        o.insert("status".into(), v(&t.status));
        o.insert("resolution".into(), v(&t.resolution));
        o.insert("running".into(), json!(t.running));
        o.insert("attention_reason".into(), v(&t.attention_reason));
        o.insert("branch".into(), v(&t.branch));
        o.insert("preview_url".into(), v(&t.preview_url));
        o.insert("pr_url".into(), v(&t.pr_url));
        let review = match &t.review {
            None => Value::Null,
            Some(r) => {
                let full = v(r);
                json!({ "state": full["state"], "summary": full["summary"], "issues": full["issues"] })
            }
        };
        o.insert("review".into(), review);
        o.insert("project_id".into(), v(&t.project_id));
        o.insert(
            "profile".into(),
            profile.map(|p| json!(p.name)).unwrap_or(Value::Null),
        );
        o.insert("host".into(), json!(self.reach.host_name));
        if !t.external_links.is_empty() {
            o.insert("external_links".into(), v(&t.external_links));
        }
        if t.starred {
            o.insert("starred".into(), json!(true));
        }
        if let Some(m) = t.model.as_deref().filter(|m| !m.is_empty()) {
            o.insert("model".into(), json!(m));
        }
        if t.effort.is_some() {
            o.insert("effort".into(), v(&t.effort));
        }
        if t.remind_at.is_some() {
            o.insert("remind_at".into(), v(&t.remind_at));
            o.insert("reminder".into(), v(&t.reminder));
        }
        Ok(o)
    }

    fn summarize_in(&self, t: &Task, siblings: &[Task]) -> Result<JsonObject, ToolError> {
        let mut o = self.summary(t)?;
        let all: ById<'_> = siblings.iter().map(|x| (x.id.as_str(), x)).collect();
        if !t.depends_on.is_empty() {
            let deps: Vec<Value> = self
                .db
                .read(|c| task_repo::get_many(c, &t.depends_on).map_err(told))?
                .iter()
                .filter(|d| d.project_id.is_some() && d.project_id == t.project_id)
                .map(|d| Value::Object(brief(d)))
                .collect();
            if !deps.is_empty() {
                o.insert("depends_on".into(), Value::Array(deps));
            }
        }
        if let Some(sf) = &t.start_from {
            o.insert("start_from".into(), json!(describe(sf, &all)));
            if t.branch.is_some() {
                o.insert("base_branch".into(), v(&t.base_branch));
            }
        }
        if let Some(into) = &t.merges_into {
            let target = match all.get(into.as_str()) {
                None => json!({ "key": null, "title": null, "status": "deleted", "merged": false }),
                Some(x) => Value::Object(brief(x)),
            };
            o.insert("merges_into".into(), target);
            let st = target_state(t, &all);
            if st == "closed" || st == "deleted" {
                o.insert(
                    "merge_held".into(),
                    json!("the task it merges into was closed without being merged, or deleted: ask the user where it merges now"),
                );
            }
        }
        let stack = stack_state(t, &all);
        if stack != "none" && t.status != Status::Done {
            let said: Option<String> = if stack == "restack" {
                Some(format!(
                    "{} restacking it onto where the task it lands after went",
                    if t.github_stack.is_some() {
                        "GitHub is"
                    } else {
                        "the board is"
                    }
                ))
            } else {
                stack_said(stack).map(str::to_owned)
            };
            if let Some(said) = &said {
                o.insert("stack".into(), json!(said));
                if stack != "closed" && stack != "deleted" {
                    o.insert(
                        "github_stack".into(),
                        match t.github_stack {
                            Some(n) => json!(format!(
                                "its pull request is in stack #{n} on GitHub, with the one below's"
                            )),
                            None => Value::Null,
                        },
                    );
                }
                if stack == "closed" || stack == "deleted" {
                    o.insert("merge_held".into(), json!(said));
                }
            }
        }
        if t.stack_run.is_some() && t.status != Status::Done {
            o.insert(
                "stack_merge".into(),
                json!("merging with its stack as one run: its levels merge bottom first, and nothing else merges between them"),
            );
        }
        if let Some(carries) = &t.carries
            && t.status != Status::Done
        {
            o.insert(
                "carries".into(),
                json!(format!(
                    "its branch may still have the commits of {}, which was closed without being merged: its merge asks the user whether to keep them",
                    carries.key.as_deref().unwrap_or("a deleted task")
                )),
            );
        }
        if t.kind == TaskKind::Task {
            let mut incoming: Vec<&Task> = siblings
                .iter()
                .filter(|x| {
                    x.merges_into.as_deref() == Some(t.id.as_str()) && x.kind == TaskKind::Task
                })
                .collect();
            incoming.sort_by(|a, b| {
                a.position
                    .partial_cmp(&b.position)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            if !incoming.is_empty() {
                o.insert(
                    "merging_into_it".into(),
                    Value::Array(incoming.iter().map(|x| Value::Object(brief(x))).collect()),
                );
            }
        }
        if t.waiting {
            o.insert("queued_for_dependencies".into(), json!(true));
        }
        if t.project_id.is_none()
            && let Some(g) = &t.group_name
        {
            o.insert("group_task".into(), json!(g));
        }
        let labels: Vec<DocumentLabel> = if t.kind == TaskKind::Task {
            [
                DocumentLabel::Plan,
                DocumentLabel::Artifact,
                DocumentLabel::Diagram,
            ]
            .into_iter()
            .filter(|l| t.labels.contains(l))
            .collect()
        } else {
            vec![]
        };
        if !labels.is_empty() {
            o.insert("labels".into(), v(&labels));
            if t.document_at.is_some() {
                let dir = self.data.documents(&t.id);
                let docs: Map<String, Value> = labels
                    .iter()
                    .map(|l| {
                        (
                            v(l).as_str().unwrap_or("").to_owned(),
                            json!(format!("{}/{}", dir.display(), document_file(*l))),
                        )
                    })
                    .collect();
                o.insert("documents".into(), Value::Object(docs));
            }
        }
        if t.kind == TaskKind::Task && t.task_type.is_some() {
            o.insert("type".into(), v(&t.task_type));
        }
        if t.kind == TaskKind::Task && t.task_type == Some(TaskType::Pen) {
            let found = self
                .db
                .read(pen::all)
                .map_err(super::common::store_told)?
                .into_iter()
                .find(|p| p.thread_id.as_deref() == Some(t.id.as_str()));
            if let Some(p) = found {
                o.insert("thread_of_pen".into(), json!(p.name));
            }
        }
        if let Some(pen_id) = &t.pen_id
            && let Some(p) = self
                .db
                .read(|c| pen::get(c, pen_id))
                .map_err(super::common::store_told)?
        {
            o.insert("pen".into(), json!(p.name));
        }
        let set = if t.kind == TaskKind::Task {
            let lead = t.lead_id.clone().flatten().unwrap_or_else(|| t.id.clone());
            self.db
                .read(|c| task_repo::in_set(c, &lead).map_err(told))?
        } else {
            vec![]
        };
        if t.branch.is_none()
            && let Some(Some(b)) = &t.set_branch
        {
            o.insert("set_branch".into(), json!(b));
        }
        if set.len() > 1 {
            o.insert(
                "set".into(),
                Value::Array(
                    set.iter()
                        .map(|x| {
                            let mut b = brief(x);
                            b.insert("project_id".into(), v(&x.project_id));
                            b.insert("lead".into(), json!(matches!(x.lead_id, None | Some(None))));
                            Value::Object(b)
                        })
                        .collect(),
                ),
            );
        }
        Ok(o)
    }

    /// The summary with how the task stands with the tasks around it.
    pub fn summarize(&self, t: &Task) -> Result<JsonObject, ToolError> {
        let siblings = self.project_tasks(t.project_id.as_deref())?;
        self.summarize_in(t, &siblings)
    }

    /// Everything `get_task` reads, for `caller`.
    pub fn details(&self, caller: &Caller, t: &Task) -> Result<JsonObject, ToolError> {
        let siblings = self.project_tasks(t.project_id.as_deref())?;
        let mut out = self.summarize_in(t, &siblings)?;
        out.insert("description".into(), json!(t.description));
        out.insert("worktree_path".into(), v(&t.worktree_path));
        let last = self
            .readers
            .last_assistant_text(&t.id)
            .map_err(super::common::store_told)?;
        out.insert("last_message".into(), v(&last));
        if let Some(bottom) = stack_bottom(t, &siblings) {
            out.insert("stack_title".into(), v(&bottom.stack_title));
            out.insert("stack_description".into(), v(&bottom.stack_description));
        }
        let readable: Vec<String> = self
            .reach
            .boards(caller)?
            .into_iter()
            .map(|b| b.id)
            .collect();
        let mut created = self.db.read(|c| -> Result<Vec<Task>, ToolError> {
            let rows: Vec<_> = task_rows::on_board(c)
                .map_err(super::common::store_told)?
                .into_iter()
                .filter(|r| {
                    r.created_by.as_deref() == Some(t.id.as_str())
                        && r.kind == huntaway_store::rows::json::TaskKind::Task
                        && readable.contains(&r.profile_id)
                })
                .collect();
            wire::tasks(c, rows).map_err(told)
        })?;
        created.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        if !created.is_empty() {
            let list = created
                .iter()
                .map(|c| self.summary(c).map(Value::Object))
                .collect::<Result<Vec<_>, _>>()?;
            out.insert("created_tasks".into(), Value::Array(list));
        }
        let workflows = self.links.workflow_runs(&t.id);
        if !workflows.is_empty() {
            out.insert("workflows".into(), Value::Array(workflows));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_pages_by_characters() {
        let details: JsonObject =
            json!({"id": "t", "description": "héllo wörld", "n": {"b": 1, "a": [1, 2]}})
                .as_object()
                .unwrap()
                .clone();
        let p = field(&details, "description", 2, 3).unwrap();
        assert_eq!(p["content"], json!("llo"));
        assert_eq!(p["next_offset"], json!(5));
        assert_eq!(p["total_length"], json!(11));
        let j = field(&details, "n", 0, 2000).unwrap();
        assert_eq!(j["format"], json!("json"));
        assert_eq!(
            j["content"],
            json!("{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": 1\n}")
        );
        assert_eq!(
            field(&details, "nope", 0, 10).unwrap_err().message,
            "unknown task field \"nope\"; available fields: description, id, n (see get_task's field_lengths)"
        );
        assert_eq!(
            field(&details, "id", 0, 4001).unwrap_err().message,
            "limit must be between 1 and 4000"
        );
        let past = field(&details, "description", 50, 10).unwrap();
        assert_eq!(past["content"], json!(""));
        assert_eq!(past["next_offset"], Value::Null);
    }

    #[test]
    fn the_overview_leaves_out_what_is_too_long() {
        let long = "x".repeat(1200);
        let details: JsonObject = json!({"b": long, "a": 1}).as_object().unwrap().clone();
        let o = overview(&details);
        assert_eq!(
            Value::Object(o),
            json!({"a": 1, "field_lengths": {"a": 1, "b": 1200}, "omitted_fields": ["b"]})
        );
    }
}
