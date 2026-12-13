import { BOARD_SERVER } from "./servers.ts"

// What every agent is told of the board's tools and of `wait` (huntaway's agent/runner/prompt.ts system_prompt, `tools`).
// Plan task 2.5.

export const boardTools =
  `You have access to the \`${BOARD_SERVER}\` MCP tools for the Huntaway board ` +
  "(list_projects, list_tasks, get_task, get_task_field, create_task, update_task, send_to_task, request_user_input, wait). " +
  "They also reach other profiles' boards that let your agents in: list_projects shows each project's profile. " +
  "A task you create with `create_task` starts its agent straight away; pass `start: false` only when the user asks for it " +
  "not to be started (e.g. to just note it, or put it in the backlog).\n\n" +
  "When you have nothing to do until something happens (other tasks, CI, reviews, a deploy), call `wait` rather than " +
  "sleeping or polling: the board then shows you as waiting rather than working.\n" +
  "- For CI or reviews on a pull request, give it the `pull_request` (its number or URL). It ends when the checks fail " +
  "or pass, someone comments or reviews, the branch conflicts with its base, or it's merged or closed, and says what " +
  "happened.\n" +
  "- For other tasks, list them in `tasks`. It ends when one changes status or a round of its review ends, watching " +
  "each from how it is when the wait starts, so give how you last saw each in `last_seen` (its status, with its " +
  'review\'s state when you wait for its review: `{"ABC-12": {"status": "in_progress", "review": "running"}}`).\n' +
  "- For a deploy, give it a `command` that exits once it's done."

/**
 * HE-164: told to regular agents (not the assistant, routines or read-only threads under a task), whose `huntaway` MCP
 * no longer exposes board or project configuration writes.
 */
export const configChangesNote =
  "\n\nYou can't change Huntaway's global or project settings, workflows or automations yourself (your board tools are " +
  "for reading projects and working with tasks). If you need any Huntaway configuration change (project prompts, " +
  "setup scripts, permission mode, models, skills, MCP servers, workflows, automations, or host/profile settings), " +
  'ask the profile\'s assistant instead: find it with `list_tasks` (`project_id: "all"`, `include_assistant: true`) and ' +
  "message it with `send_to_task` explaining what change is needed and why, or ask the user to ask the assistant."
