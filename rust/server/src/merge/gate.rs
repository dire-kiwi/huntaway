//! Merges that wait for the user's approval, in profiles and projects that ask for it. The task's agent first
//! summarises what it would merge, out of the queue; when that run ends, a card in the thread asks the user.
//! Approved, the task joins the queue again; denied, it goes back to In review.

use rusqlite::Connection;
use serde_json::json;

use super::say;
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, conflict};
use crate::git::base::project_of;
use crate::git::stacks::base;
use crate::permissions::questions::{APPROVE, DENY, QUESTION_ID, REPLACED};
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::prompts::merge_approval::{MERGE_AWAITS_APPROVAL, MERGE_NEEDS_APPROVAL, merge_summary_request, merge_what};
use crate::runs::queue::Outgoing;
use crate::tasks::repo::{self, Edit, put};
use crate::threads::{self, readers};
use crate::{profiles, projects, runs, tasks};

const QUESTION: &str = "Merge this task? Its agent summarized what will be merged above.";

/// Whether a task's merges wait for the user's approval: as its project says, or else its profile.
pub fn required(c: &Connection, task: &Task) -> Res<bool> {
    let project = task.project_id.as_deref().map_or(Ok(None), |p| projects::repo::get(c, p))?;
    if let Some(own) = project.and_then(|p| p.merge_approval) {
        return Ok(own);
    }
    Ok(profiles::get(c, &task.profile_id)?.is_some_and(|p| p.merge_approval))
}

/// Why a task's agent, or its reviewers', may not merge now.
pub fn blocked(c: &Connection, id: &str) -> Res<Option<&'static str>> {
    let mut task = repo::get(c, id)?;
    if let Some(parent) = task.as_ref().filter(|t| t.kind == TaskKind::Review).and_then(|t| t.parent_id.clone()) {
        task = repo::get(c, &parent)?;
    }
    let Some(task) = task else { return Ok(None) };
    Ok(match task.merge_approval {
        Some(AssistantTaskMergeApproval::Approved) => None,
        Some(_) => Some(MERGE_AWAITS_APPROVAL),
        None if !task.merging && required(c, &task)? => Some(MERGE_NEEDS_APPROVAL),
        None => None,
    })
}

pub async fn request_summary(app: &App, task: &Task) -> Res<Task> {
    let into = app.read(|t| base(t, task, project_of(t, task)?.as_ref()))?;
    runs::send(app, &task.id, Outgoing::board(merge_summary_request(&merge_what(&task.branch, &into)))).await
}

/// Closes the approval cards still open in a thread.
pub fn settle(t: &Tx<'_>, task: &str) -> Res<()> {
    for (_, open) in readers::open_questions(t, task)? {
        if open["metadata"]["merge_approval"] == true {
            threads::resolve_request(t, task, open["id"].as_str().unwrap_or_default(), &json!({"outcome": "cancel", "message": REPLACED}))?;
        }
    }
    Ok(())
}

/// Asks the user to approve the merge.
pub fn ask(t: &Tx<'_>, task: &str) -> Res<()> {
    settle(t, task)?;
    let options = json!([
        {"label": APPROVE, "description": "Its agent merges it, once no other task in the project is merging"},
        {"label": DENY, "description": "It isn't merged, and goes back to In review"},
    ]);
    let asked = json!({"id": QUESTION_ID, "question": QUESTION, "options": options, "multi_select": false, "allow_other": false});
    let metadata =
        json!({"question": QUESTION, "options": options, "multi_select": false, "allow_other": false, "merge_approval": true, "call_id": "merge-approval"});
    threads::open_request(t, task, json!({"type": "question", "questions": [asked], "metadata": metadata})).map(drop)
}

/// The user's answer.
pub async fn decide(app: &App, id: &str, approve: bool) -> Res<Task> {
    let mut refused = None;
    let answer = |t: &Task| {
        if t.merge_approval != Some(AssistantTaskMergeApproval::Pending) || !t.merging {
            refused = Some((ConflictReason::NotPending, "the task isn't waiting for its merge to be approved any more"));
        } else if t.running {
            refused = Some((ConflictReason::AgentRunning, "its agent is still running; approve the merge once it's done"));
        }
        if refused.is_some() {
            return None;
        }
        let mut edit = Edit::of(t);
        put!(edit.attention_reason = None);
        if approve {
            put!(edit.merge_approval = Some(AssistantTaskMergeApproval::Approved));
            put!(edit.status = Status::ReadyForMerge);
        } else {
            put!(edit.merging = false);
            put!(edit.status = Status::InReview);
        }
        Some(edit)
    };
    let after = tasks::change(app, id, Actor::User, answer).await?;
    if let Some((reason, detail)) = refused {
        return Err(conflict(reason, detail));
    }
    let said = if approve { "Merge approved: it merges once no other task in the project is merging" } else { "Merge denied: back in review" };
    say(app, id, "info", said, None);
    Ok(after)
}
