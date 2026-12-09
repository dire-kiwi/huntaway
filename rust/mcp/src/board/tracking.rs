//! The assistant's tracked work tools (mcp/tools/tracking.ts, with assistant/trackedList.ts' rules;
//! docs/plan/inventory/03-mcp.md 2.5): `track_work`, `untrack_work` and `list_tracked_work`, on the assistant task's
//! `tracked` list, each change one read and write in `Tasks.change`. A task that isn't here is looked for on the other
//! hosts (`get_task` there, through the dispatcher's [`crate::across::Across`], R8.2), and shown as that host gives it.

use std::sync::Arc;

use huntaway_board::tasks::checks::merged;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_protocol::contracts::{
    Status, Task, TaskKind, TaskType, TrackedItem, TrackedItemStatus,
};
use serde_json::{Map, Value, json};

use super::common::{bool_arg, str_arg, strings_arg, told};
use super::{Board, tool};
use crate::servers::RegisteredTool;
use crate::tool::ToolError;

/// The most items a list keeps; the longest title and note.
pub const MAX_ITEMS: usize = 100;
pub const MAX_TITLE: usize = 200;
pub const MAX_NOTE: usize = 2000;

pub const NOT_THE_ASSISTANT: &str = "Tracked work is the profile's assistant's: only it and its routines' threads can use track_work, untrack_work and list_tracked_work.";

/// The assistant whose list `task`'s calls change (`owner`): the assistant itself, and a routine thread's assistant.
pub fn owner(task: &Task, parent: Option<&Task>) -> Option<String> {
    if task.kind == TaskKind::Task && task.task_type == Some(TaskType::Assistant) {
        return Some(task.id.clone());
    }
    if task.task_type != Some(TaskType::Routine) {
        return None;
    }
    parent
        .filter(|p| {
            p.kind == TaskKind::Task
                && p.task_type == Some(TaskType::Assistant)
                && p.work_dir == task.work_dir
        })
        .map(|p| p.id.clone())
}

/// The board task an item follows.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub task_id: String,
    pub task_key: String,
}

/// A task's state as the list shows it with an item that follows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Linked {
    pub key: String,
    pub title: String,
    pub status: Status,
    pub resolution: Value,
    pub merged: Option<bool>,
    pub pr_url: Value,
}

/// A task on another host as its `get_task` gives it (`OtherTask`).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct OtherTask {
    pub id: String,
    pub key: String,
    pub title: String,
    pub status: Status,
    #[serde(default)]
    pub resolution: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
}

/// What an item shows: done once the task it follows is done, unless it failed; waiting on the user once that task
/// needs their attention or is in review.
pub fn effective_status(item: TrackedItemStatus, linked: Option<Status>) -> TrackedItemStatus {
    use TrackedItemStatus as S;
    let Some(linked) = linked else { return item };
    if matches!(item, S::Failed | S::Done) {
        return item;
    }
    if linked == Status::Done {
        return S::Done;
    }
    if matches!(item, S::Working | S::WaitingTask)
        && matches!(linked, Status::NeedsAttention | Status::InReview)
    {
        return S::WaitingUser;
    }
    item
}

/// What `track_work` gives for an item.
#[derive(Debug, Clone, Default)]
pub struct TrackArgs {
    pub id: Option<String>,
    pub title: Option<String>,
    pub note: Option<String>,
    pub status: Option<TrackedItemStatus>,
    pub url: Option<String>,
}

/// Left out (None), cleared (Some(None)) or the trimmed text.
type Text = Option<Option<String>>;

fn text(v: Option<&str>, name: &str, max: usize) -> Result<Text, String> {
    let Some(v) = v else { return Ok(None) };
    let t = huntaway_prompts::js::trim(v);
    if t.encode_utf16().count() > max {
        return Err(format!("{name} is too long (at most {max} characters)"));
    }
    Ok(Some((!t.is_empty()).then(|| t.to_owned())))
}

/// Adds an item (no `args.id`, with `new_id`), or changes the one with that id. The list after, and the item now.
pub fn track(
    list: &[TrackedItem],
    args: &TrackArgs,
    link: Option<Option<Link>>,
    new_id: &str,
    at: &str,
) -> Result<(Vec<TrackedItem>, TrackedItem), String> {
    let id = args.id.as_deref().filter(|s| !s.is_empty());
    let title = text(args.title.as_deref(), "title", MAX_TITLE)?;
    let note = text(args.note.as_deref(), "note", MAX_NOTE)?;
    let url = text(args.url.as_deref(), "url", 2000)?;
    if let Some(Some(u)) = &url {
        let lower = u.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Err("url must be an http(s) URL".into());
        }
    }
    let Some(id) = id else {
        let Some(Some(title)) = title else {
            return Err("title is required for a new item (pass id to change one)".into());
        };
        if list.len() >= MAX_ITEMS {
            return Err(format!(
                "The list has {MAX_ITEMS} items, the most it keeps: remove some with untrack_work first."
            ));
        }
        let link = link.flatten();
        let item = TrackedItem {
            id: new_id.to_owned(),
            title,
            note: note.flatten(),
            status: args.status.unwrap_or(TrackedItemStatus::Working),
            task_id: link.as_ref().map(|l| l.task_id.clone()),
            task_key: link.as_ref().map(|l| l.task_key.clone()),
            url: url.flatten(),
            created_at: at.to_owned(),
            updated_at: at.to_owned(),
        };
        let mut out = list.to_vec();
        out.push(item.clone());
        return Ok((out, item));
    };
    let Some(old) = list.iter().find(|x| x.id == id) else {
        return Err(format!(
            "no tracked item {id} (list_tracked_work lists them)"
        ));
    };
    if title == Some(None) {
        return Err("title can't be empty".into());
    }
    let item = TrackedItem {
        id: old.id.clone(),
        title: title.flatten().unwrap_or_else(|| old.title.clone()),
        note: note.unwrap_or_else(|| old.note.clone()),
        status: args.status.unwrap_or(old.status),
        task_id: match &link {
            None => old.task_id.clone(),
            Some(l) => l.as_ref().map(|l| l.task_id.clone()),
        },
        task_key: match &link {
            None => old.task_key.clone(),
            Some(l) => l.as_ref().map(|l| l.task_key.clone()),
        },
        url: url.unwrap_or_else(|| old.url.clone()),
        created_at: old.created_at.clone(),
        updated_at: at.to_owned(),
    };
    let out = list
        .iter()
        .map(|x| if x.id == id { item.clone() } else { x.clone() })
        .collect();
    Ok((out, item))
}

/// `list` without the items with these ids, and how many went.
pub fn untrack(list: &[TrackedItem], ids: &[String]) -> (Vec<TrackedItem>, usize) {
    let kept: Vec<TrackedItem> = list
        .iter()
        .filter(|x| !ids.contains(&x.id))
        .cloned()
        .collect();
    let removed = list.len() - kept.len();
    (kept, removed)
}

fn status_of(s: &str) -> Option<TrackedItemStatus> {
    serde_json::from_value(json!(s)).ok()
}

impl Board {
    /// The assistant whose list the caller's calls change.
    fn tracked_owner(&self, task: &Task) -> Result<String, ToolError> {
        let parent = match &task.parent_id {
            Some(p) => self
                .db
                .read(|c| huntaway_board::tasks::repo::get(c, p))
                .map_err(told)?,
            None => None,
        };
        owner(task, parent.as_ref()).ok_or_else(|| ToolError::other(NOT_THE_ASSISTANT))
    }

    fn task_now(&self, id: &str) -> Result<Option<Task>, ToolError> {
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .map_err(told)
    }

    fn list_of(&self, id: &str) -> Result<Vec<TrackedItem>, ToolError> {
        Ok(self.task_now(id)?.map(|t| t.tracked).unwrap_or_default())
    }

    /// `get_task` of `r` on the other hosts (what isn't on this one): the task as that host gives it.
    async fn elsewhere(
        &self,
        caller: &crate::tool::Caller,
        r: &str,
        here: ToolError,
    ) -> Result<OtherTask, ToolError> {
        let Some(across) = self.across.get() else {
            return Err(ToolError::not_found(format!("not found: {}", here.message)));
        };
        let mut args = Map::new();
        args.insert("task_id".into(), json!(r));
        let up_id = uuid::Uuid::new_v4().to_string();
        let v = across
            .run(
                caller,
                "get_task",
                args,
                |_| {
                    let here = here.clone();
                    async move { Err(here) }
                },
                None,
                &up_id,
            )
            .await?;
        serde_json::from_value(v).map_err(|_| ToolError::other(format!("task {r}: not a task")))
    }

    /// A tracked item's task as it is now, if the caller can still read it: on a board it can use here, else on a
    /// linked host (or a hub) that has it.
    async fn linked_task(
        &self,
        caller: &crate::tool::Caller,
        id: &str,
    ) -> Result<Option<Linked>, ToolError> {
        let Some(t) = self.task_now(id)? else {
            let there = self
                .elsewhere(caller, id, ToolError::not_found(format!("task {id}")))
                .await;
            return Ok(there.ok().map(|v| Linked {
                key: v.key,
                title: v.title,
                status: v.status,
                resolution: v.resolution.map(Value::String).unwrap_or(Value::Null),
                merged: None,
                pr_url: v.pr_url.map(Value::String).unwrap_or(Value::Null),
            }));
        };
        if !self
            .reach
            .boards(caller)?
            .iter()
            .any(|b| b.id == t.profile_id)
        {
            return Ok(None);
        }
        Ok(Some(Linked {
            key: t.key.clone(),
            title: t.title.clone(),
            status: t.status,
            resolution: serde_json::to_value(t.resolution).unwrap_or(Value::Null),
            merged: Some(merged(&t)),
            pr_url: serde_json::to_value(&t.pr_url).unwrap_or(Value::Null),
        }))
    }

    /// Tracked items as the tools give them.
    async fn tracked_json(
        &self,
        caller: &crate::tool::Caller,
        items: &[TrackedItem],
    ) -> Result<Vec<Value>, ToolError> {
        let mut out = vec![];
        for i in items {
            let linked = match &i.task_id {
                None => None,
                Some(id) => self.linked_task(caller, id).await?,
            };
            let status = effective_status(i.status, linked.as_ref().map(|l| l.status));
            let mut o = match serde_json::to_value(i) {
                Ok(Value::Object(o)) => o,
                _ => Map::new(),
            };
            o.insert("status".into(), json!(status));
            if status != i.status {
                o.insert("own_status".into(), json!(i.status));
            }
            if i.task_id.is_some() {
                o.insert(
                    "task".into(),
                    match linked {
                        None => Value::Null,
                        Some(l) => {
                            let mut t = Map::new();
                            t.insert("key".into(), json!(l.key));
                            t.insert("title".into(), json!(l.title));
                            t.insert("status".into(), json!(l.status));
                            t.insert("resolution".into(), l.resolution);
                            if let Some(m) = l.merged {
                                t.insert("merged".into(), json!(m));
                            }
                            t.insert("pr_url".into(), l.pr_url);
                            Value::Object(t)
                        }
                    },
                );
            }
            out.push(Value::Object(o));
        }
        Ok(out)
    }

    /// Changes the owner's list with `f` in one read and write; what `f` gave, or why it refused.
    async fn change_list<A>(
        &self,
        caller: &crate::tool::Caller,
        id: &str,
        f: impl FnOnce(&[TrackedItem]) -> Result<(Option<Vec<TrackedItem>>, A), String>,
    ) -> Result<A, ToolError> {
        let mut outcome: Result<A, String> = Err("the assistant is gone".into());
        let by = super::common::agent(caller);
        let done = self
            .areas
            .tasks_change(
                id,
                |t| match f(&t.tracked) {
                    Ok((list, out)) => {
                        outcome = Ok(out);
                        list.map(|l| TaskColumns {
                            tracked: Some(l),
                            ..TaskColumns::default()
                        })
                    }
                    Err(e) => {
                        outcome = Err(e);
                        None
                    }
                },
                &by,
            )
            .await;
        match done {
            Ok(_) => {}
            Err(huntaway_board::Fail::Error(huntaway_protocol::errors::RpcError::NotFound {
                what,
                ..
            })) if what == "task" => {}
            Err(e) => return Err(told(e)),
        }
        outcome.map_err(ToolError::other)
    }
}

/// The tracked work tools' handlers.
pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![
        tool(board, "track_work", false, |b, args, caller| async move {
            let (_, task) = b.own_thread(&caller, "track_work")?;
            let assistant = b.tracked_owner(&task)?;
            let link: Option<Option<Link>> = match str_arg(&args, "task").map(str::trim) {
                None => None,
                Some("") => Some(None),
                Some(r) => match b.reach.task(&caller, r, None) {
                    Ok(t) => {
                        let board = b.reach.profile(&t.profile_id)?;
                        let key = match board {
                            Some(p) if caller.profile.id.as_deref() != Some(p.id.as_str()) => {
                                format!("{}:{}", p.name, t.key)
                            }
                            _ => t.key.clone(),
                        };
                        Some(Some(Link {
                            task_id: t.id,
                            task_key: key,
                        }))
                    }
                    // Not here: a linked host's (or a hub's) task, as get_task finds it there.
                    Err(e) if e.not_found => {
                        let t = b
                            .elsewhere(&caller, r, e)
                            .await
                            .map_err(|e| ToolError::other(format!("task {r}: {}", e.message)))?;
                        let key = match &t.profile {
                            Some(p) if *p != caller.profile.name => format!("{p}:{}", t.key),
                            _ => t.key.clone(),
                        };
                        Some(Some(Link {
                            task_id: t.id,
                            task_key: key,
                        }))
                    }
                    Err(e) => return Err(ToolError::other(format!("task {r}: {}", e.message))),
                },
            };
            let targs = TrackArgs {
                id: str_arg(&args, "id").map(str::to_owned),
                title: str_arg(&args, "title").map(str::to_owned),
                note: str_arg(&args, "note").map(str::to_owned),
                status: str_arg(&args, "status").and_then(status_of),
                url: str_arg(&args, "url").map(str::to_owned),
            };
            let new_id: String = uuid::Uuid::new_v4().to_string().chars().take(8).collect();
            let at = huntaway_board::now();
            let item = b
                .change_list(&caller, &assistant, |list| {
                    track(list, &targs, link, &new_id, &at).map(|(l, i)| (Some(l), i))
                })
                .await?;
            let shown = b.tracked_json(&caller, &[item]).await?.remove(0);
            Ok(json!({
                "item": shown,
                "note": "The board shows it in the assistant's details. Keep it up to date with track_work and its id.",
            }))
        }),
        tool(board, "untrack_work", false, |b, args, caller| async move {
            let (_, task) = b.own_thread(&caller, "untrack_work")?;
            let assistant = b.tracked_owner(&task)?;
            let mut ids = strings_arg(&args, "ids").unwrap_or_default();
            let done = bool_arg(&args, "done") == Some(true);
            if ids.is_empty() && !done {
                return Err(ToolError::other(
                    "give the ids of the items to remove, or done: true for the done ones",
                ));
            }
            if done {
                for i in b.tracked_json(&caller, &b.list_of(&assistant)?).await? {
                    if i.get("status") == Some(&json!("done")) {
                        ids.push(i.get("id").and_then(Value::as_str).unwrap_or("").to_owned());
                    }
                }
            }
            let removed = b
                .change_list(&caller, &assistant, |list| {
                    let (kept, removed) = untrack(list, &ids);
                    Ok(((removed > 0).then_some(kept), removed))
                })
                .await?;
            Ok(json!({ "removed": removed, "left": b.list_of(&assistant)?.len() }))
        }),
        tool(
            board,
            "list_tracked_work",
            false,
            |b, _args, caller| async move {
                let (_, task) = b.own_thread(&caller, "list_tracked_work")?;
                let assistant = b.tracked_owner(&task)?;
                Ok(json!({ "items": b.tracked_json(&caller, &b.list_of(&assistant)?).await? }))
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, status: TrackedItemStatus) -> TrackedItem {
        TrackedItem {
            id: id.into(),
            title: "t".into(),
            note: None,
            status,
            task_id: None,
            task_key: None,
            url: None,
            created_at: "a".into(),
            updated_at: "a".into(),
        }
    }

    #[test]
    fn the_list_s_rules() {
        let args = TrackArgs {
            title: Some("  Write it  ".into()),
            ..Default::default()
        };
        let (list, made) = track(&[], &args, None, "abcd1234", "now").unwrap();
        assert_eq!(made.title, "Write it");
        assert_eq!(made.status, TrackedItemStatus::Working);
        assert_eq!(list.len(), 1);
        assert_eq!(
            track(&[], &TrackArgs::default(), None, "x", "now").unwrap_err(),
            "title is required for a new item (pass id to change one)"
        );
        let change = TrackArgs {
            id: Some("abcd1234".into()),
            title: Some(" ".into()),
            ..Default::default()
        };
        assert_eq!(
            track(&list, &change, None, "x", "now").unwrap_err(),
            "title can't be empty"
        );
        let bad = TrackArgs {
            title: Some("t".into()),
            url: Some("ftp://x".into()),
            ..Default::default()
        };
        assert_eq!(
            track(&[], &bad, None, "x", "now").unwrap_err(),
            "url must be an http(s) URL"
        );
        let missing = TrackArgs {
            id: Some("nope".into()),
            ..Default::default()
        };
        assert_eq!(
            track(&list, &missing, None, "x", "now").unwrap_err(),
            "no tracked item nope (list_tracked_work lists them)"
        );
        let (kept, removed) = untrack(
            &[
                item("a", TrackedItemStatus::Done),
                item("b", TrackedItemStatus::Done),
            ],
            &["a".into()],
        );
        assert_eq!((kept.len(), removed), (1, 1));
    }

    #[test]
    fn what_an_item_shows() {
        use TrackedItemStatus as S;
        assert_eq!(effective_status(S::Working, Some(Status::Done)), S::Done);
        assert_eq!(effective_status(S::Failed, Some(Status::Done)), S::Failed);
        assert_eq!(
            effective_status(S::WaitingTask, Some(Status::InReview)),
            S::WaitingUser
        );
        assert_eq!(effective_status(S::Working, None), S::Working);
    }
}
