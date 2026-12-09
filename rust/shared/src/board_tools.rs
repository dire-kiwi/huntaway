//! The board's own MCP server's tools (apps/server/src/mcp/tools/board.ts registers them, in this order): shared so
//! that what can't import the server's MCP area (the ACP adapter, which tells the board's tools by name when an agent
//! doesn't say which server a call is on) knows them too. An area that adds a tool adds its name here.

use serde::{Deserialize, Serialize};

/// Every tool of the board's server, in `tools/list`'s order.
pub const BOARD_TOOLS: &[&str] = &[
    "request_user_input",
    "finish_work",
    "request_connection",
    "track_work",
    "untrack_work",
    "list_tracked_work",
    "wait",
    "background_wait",
    "list_projects",
    "list_tasks",
    "get_task",
    "get_task_field",
    "create_task",
    "update_task",
    "delete_task",
    "list_pens",
    "create_pen",
    "update_pen",
    "delete_pen",
    "send_to_task",
    "suggest_task_actions",
    // HE-77: interactive replies.
    "a2ui_rules",
    "a2ui_check",
    "get_project",
    "update_project",
    "create_project",
    "list_automations",
    "create_automation",
    "update_automation",
    "delete_automation",
    "run_automation",
    "list_workflows",
    "create_workflow",
    "update_workflow",
    "delete_workflow",
    "run_workflow",
    "submit_review",
    // HE-128: learning subjects' (all but learning_set for their threads only).
    "learning_get",
    "learning_set",
    "quiz_ask",
    "quiz_prepare",
    "quiz_hint",
    "quiz_mark",
    "learning_finish",
    // HE-137: the subject's guide on the board, its thread's only too.
    "guide_publish",
    "guide_answer",
    // HE-78: registered with the browser area (apps/server/src/browser/HtmlRender.ts), whose Chrome takes the previews.
    "html_preview",
    "html_render",
];

/// Which of the board's tools a run is offered (HE-128): a review thread's the reviewers' only; a learning thread's the
/// learning ones (`learning_get`, `quiz_ask`, `quiz_prepare`, `quiz_hint`, `quiz_mark`, `learning_finish`, and HE-137's
/// `guide_publish` and `guide_answer`) besides all the rest; any other thread's all but those two groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolAudience {
    Review,
    Learning,
    Thread,
}

/// A task's runs' audience, from its `kind` and `task_type`.
pub fn audience_of(kind: &str, task_type: Option<&str>) -> ToolAudience {
    if kind == "review" {
        ToolAudience::Review
    } else if task_type == Some("learning") {
        ToolAudience::Learning
    } else {
        ToolAudience::Thread
    }
}

/// A run's audience as its launch recorded it (`mcp-run.json`'s `review` and `learning`).
pub fn recorded_audience(review: bool, learning: Option<bool>) -> ToolAudience {
    if review {
        ToolAudience::Review
    } else if learning == Some(true) {
        ToolAudience::Learning
    } else {
        ToolAudience::Thread
    }
}

// packages/shared has no tests of these (the server's MCP tests cover them): a check of the cases.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audiences() {
        assert_eq!(
            audience_of("review", Some("learning")),
            ToolAudience::Review
        );
        assert_eq!(
            audience_of("task", Some("learning")),
            ToolAudience::Learning
        );
        assert_eq!(audience_of("task", None), ToolAudience::Thread);
        assert_eq!(recorded_audience(false, Some(true)), ToolAudience::Learning);
        assert_eq!(recorded_audience(false, None), ToolAudience::Thread);
        assert_eq!(BOARD_TOOLS.len(), 48);
    }
}
