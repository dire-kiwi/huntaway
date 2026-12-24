//! What a lead's run means for the other tasks of its set, whose worktrees it works in.

use super::finish::Decision;
use crate::contract::types::{Status, Task, TaskKind};

/// A follower whose lead does its work: it has no agent of its own at work.
pub fn awaits_lead(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.lead_id.is_some() && t.status == Status::Todo && !t.running
}
pub fn lead_finished(d: &Decision) -> bool {
    (d.edit.has("status") && d.edit.task.status == Status::InReview) || d.review || d.work_done
}
