//! What an assistant keeps track of for the user: its list of work, each item perhaps following a task.

use crate::app::App;
use crate::contract::types::{Status, Task, TaskKind, TaskType, TrackedItem, TrackedItemStatus as Is};
use crate::error::{Res, invalid};
use crate::platform::changes::Actor;
use crate::platform::text::some;
use crate::tasks;
use crate::tasks::repo::{Edit, put};

const MAX_ITEMS: usize = 100;
const MAX_TITLE: usize = 200;
const MAX_NOTE: usize = 2000;
const MAX_URL: usize = 2000;

/// The task an item follows.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub task_id: String,
    pub task_key: String,
}
/// A change to an item: what isn't given stays, and a blank clears.
#[derive(Clone, Debug, Default)]
pub struct Change {
    pub id: Option<String>,
    pub title: Option<String>,
    pub note: Option<String>,
    pub status: Option<Is>,
    pub url: Option<String>,
    pub link: Option<Option<Link>>,
}

/// An item's status, by how the task it follows is.
pub fn effective(own: Is, linked: Option<Status>) -> Is {
    match (own, linked) {
        (Is::Failed | Is::Done, _) | (_, None) => own,
        (_, Some(Status::Done)) => Is::Done,
        (Is::Working | Is::WaitingTask, Some(Status::NeedsAttention | Status::InReview)) => Is::WaitingUser,
        _ => own,
    }
}

fn text(given: Option<&String>, name: &str, max: usize) -> Result<Option<Option<String>>, String> {
    let Some(given) = given else { return Ok(None) };
    let text = some(given);
    if text.as_ref().is_some_and(|t| t.encode_utf16().count() > max) {
        return Err(format!("{name} is too long (at most {max} characters)"));
    }
    Ok(Some(text))
}

/// Adds an item, or changes the one it names: the item as it is then.
pub fn track(list: &mut Vec<TrackedItem>, change: &Change, new_id: &str, now: &str) -> Result<TrackedItem, String> {
    let (title, note) = (text(change.title.as_ref(), "title", MAX_TITLE)?, text(change.note.as_ref(), "note", MAX_NOTE)?);
    let url = text(change.url.as_ref(), "url", MAX_URL)?;
    if url.iter().flatten().map(|u| u.to_lowercase()).any(|u| !u.starts_with("http://") && !u.starts_with("https://")) {
        return Err("url must be an http(s) URL".into());
    }
    let at = match change.id.as_ref().filter(|id| !id.is_empty()) {
        Some(id) => list.iter().position(|x| x.id == *id).ok_or_else(|| format!("no tracked item {id} (list_tracked_work lists them)"))?,
        None => {
            let title = title.clone().flatten().ok_or("title is required for a new item (pass id to change one)")?;
            if list.len() >= MAX_ITEMS {
                return Err(format!("The list has {MAX_ITEMS} items, the most it keeps: remove some with untrack_work first."));
            }
            list.push(TrackedItem { id: new_id.into(), title, created_at: now.into(), status: Is::Working, ..TrackedItem::default() });
            list.len() - 1
        }
    };
    let title = title.map(|t| t.ok_or("title can't be empty")).transpose()?;
    let item = &mut list[at];
    if let Some(title) = title {
        item.title = title;
    }
    if let Some(note) = note {
        item.note = note;
    }
    if let Some(url) = url {
        item.url = url;
    }
    if let Some(link) = &change.link {
        item.task_id = link.as_ref().map(|l| l.task_id.clone());
        item.task_key = link.as_ref().map(|l| l.task_key.clone());
    }
    item.status = change.status.unwrap_or(item.status);
    item.updated_at = now.into();
    Ok(item.clone())
}

/// Takes items off a list for the user.
pub async fn remove(app: &App, assistant: &str, ids: &[String]) -> Res<Task> {
    let task = tasks::get(app, assistant)?;
    if task.kind != TaskKind::Task || task.task_type != Some(TaskType::Assistant) {
        return Err(invalid("id", "only an assistant has tracked work"));
    }
    let cut = |t: &Task| {
        let mut edit = Edit::of(t);
        let left: Vec<TrackedItem> = t.tracked.iter().filter(|i| !ids.contains(&i.id)).cloned().collect();
        if left.len() < t.tracked.len() {
            put!(edit.tracked = left);
        }
        Some(edit).filter(|e| !e.is_empty())
    };
    tasks::change(app, assistant, Actor::User, cut).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_is_added_and_changed() {
        let mut list = vec![];
        let new = Change { title: Some(" Look it up ".into()), url: Some("https://a.b".into()), ..Change::default() };
        let item = track(&mut list, &new, "one", "t1").unwrap();
        assert_eq!((item.title.as_str(), item.status, item.updated_at.as_str()), ("Look it up", Is::Working, "t1"));
        let link = Some(Some(Link { task_id: "x".into(), task_key: "HE-1".into() }));
        let change = Change { id: Some("one".into()), url: Some(String::new()), link, status: Some(Is::WaitingTask), ..Change::default() };
        let item = track(&mut list, &change, "two", "t2").unwrap();
        assert_eq!((item.url, item.task_key.as_deref(), item.title.as_str(), list.len()), (None, Some("HE-1"), "Look it up", 1));
        let fails = |c: Change| track(&mut list.clone(), &c, "x", "t").unwrap_err();
        assert!(fails(Change::default()).starts_with("title is required"));
        assert_eq!(fails(Change { id: Some("one".into()), title: Some(" ".into()), ..Change::default() }), "title can't be empty");
        assert!(fails(Change { url: Some("ftp://x".into()), ..Change::default() }).contains("http(s)"));
        assert!(fails(Change { id: Some("no".into()), ..Change::default() }).starts_with("no tracked item no"));
    }

    #[test]
    fn a_task_says_how_its_item_is() {
        assert_eq!(effective(Is::WaitingTask, Some(Status::InReview)), Is::WaitingUser);
        assert_eq!(effective(Is::Working, Some(Status::Done)), Is::Done);
        assert_eq!(effective(Is::Failed, Some(Status::Done)), Is::Failed);
        assert_eq!(effective(Is::WaitingTask, None), Is::WaitingTask);
    }
}
