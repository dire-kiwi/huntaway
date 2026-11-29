//! One of the board's own approvals waiting for the user (packages/contracts/src/approval.ts, `Approval`): a project
//! change or creation, a task's deletion, an automation's or a workflow's change. The types are generated.

pub use crate::contracts::approval::*;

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

impl crate::contracts::Approval {
    /// The request id every kind of approval has.
    pub fn request_id(&self) -> &str {
        use crate::contracts::Approval as A;
        match self {
            A::Tool(a) => &a.request_id,
            A::UpdateProject(a) => &a.request_id,
            A::CreateProject(a) => &a.request_id,
            A::DeleteTask(a) => &a.request_id,
            A::Automation(a) => &a.request_id,
            A::Workflow(a) => &a.request_id,
        }
    }
}
