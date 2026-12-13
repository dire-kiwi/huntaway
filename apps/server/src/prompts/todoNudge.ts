export const TODO_NUDGE = "Your todo list still has unfinished items"

export const todoList = (items: ReadonlyArray<{ readonly text: string; readonly status: string }>): string =>
  items.map((x) => `- [${x.status === "in_progress" ? "in progress" : x.status}] ${x.text}`).join("\n")

export const todoNudge = (items: ReadonlyArray<{ readonly text: string; readonly status: string }>): string =>
  `${TODO_NUDGE}, so the task stays in In progress until the list is complete:\n\n${todoList(items)}\n\n` +
  "Finish them. If some no longer apply, mark them completed or take them off the list (with TodoWrite, or by updating your plan)."
