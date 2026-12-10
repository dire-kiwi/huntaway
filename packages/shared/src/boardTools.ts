// The board's own MCP server's tools (apps/server/src/mcp/tools/board.ts registers them, in this order): shared so that
// what can't import the server's MCP area (the ACP adapter, which tells the board's tools by name when an agent doesn't
// say which server a call is on) knows them too. An area that adds a tool adds its name here.

/** HE-164: the dedicated MCP server for managing Huntaway's global and per-project settings (assistant only). */
export const SETTINGS_SERVER = "settings"

/** HE-164: every tool of the `settings` MCP server, in `tools/list`'s order. */
export const SETTINGS_TOOLS: ReadonlyArray<string> = [
  "get_host_settings",
  "update_host_settings",
  "list_profiles",
  "update_profile",
  "get_approval_rules",
  "set_approval_rules",
  "list_projects",
  "get_project",
  "update_project",
  "create_project",
  "get_agent_tools",
  "update_project_agent_tools",
  "set_agent_tool_switch",
  "add_skill",
  "update_skill",
  "remove_skill",
  "add_mcp_server",
  "update_mcp_server",
  "remove_mcp_server",
]

/** Every tool of the board's server, in `tools/list`'s order. */
export const BOARD_TOOLS: ReadonlyArray<string> = [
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
]

/**
 * Which of the board's tools a run is offered (HE-128, HE-164):
 * - `review`: a review thread's — the reviewers' tools only;
 * - `assistant`: the profile's assistant (and its routines) — includes the assistant's own tools, automations and workflows;
 * - `learning`: a learning thread's — the regular thread tools plus the learning ones;
 * - `thread`: any other regular task thread — board read/task/pen/wait/question tools, without assistant-only or config tools.
 */
export type ToolAudience = "review" | "learning" | "assistant" | "thread"

/** A task's runs' audience. */
export const audienceOf = (task: { readonly kind: string; readonly task_type: string | null }): ToolAudience =>
  task.kind === "review"
    ? "review"
    : task.task_type === "learning"
      ? "learning"
      : task.task_type === "assistant" || task.task_type === "routine"
        ? "assistant"
        : "thread"

/** A run's audience as its launch recorded it (`mcp-run.json`'s `review`, `learning`, and `assistant`). */
export const recordedAudience = (settings: {
  readonly review: boolean
  readonly learning?: boolean | undefined
  readonly assistant?: boolean | undefined
}): ToolAudience => (settings.review ? "review" : settings.learning === true ? "learning" : settings.assistant === true ? "assistant" : "thread")
