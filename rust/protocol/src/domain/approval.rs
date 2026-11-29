//! One of the board's own approvals waiting for the user (packages/contracts/src/approval.ts, `Approval`): a project
//! change or creation, a task's deletion, an automation's or a workflow's change.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The common fields, then `kind`, `tool_name` and `input`. `input` is the stored JSON as it is: the contract's
/// shapes for it (`ProjectChange`, `TaskDeletion`, …) are not checked or reordered here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub request_id: String,
    /// `pending`, `allowed`, `denied`, `expired` or `skipped`.
    pub status: String,
    pub note: Option<String>,
    pub task_id: String,
    pub created_at: String,
    /// `tool`, `project`, `delete_task`, `automation` or `workflow`.
    pub kind: String,
    pub tool_name: String,
    pub input: Value,
}

/// Whether `tool_name` is one an approval of `kind` may have (the contract's union).
pub fn fits(kind: &str, tool_name: &str) -> bool {
    match kind {
        "tool" => true,
        "project" => tool_name == "update_project" || tool_name == "create_project",
        "delete_task" => tool_name == "delete_task",
        "automation" => [
            "create_automation",
            "update_automation",
            "delete_automation",
        ]
        .contains(&tool_name),
        "workflow" => {
            ["create_workflow", "update_workflow", "delete_workflow"].contains(&tool_name)
        }
        _ => false,
    }
}
