export interface StackBriefLevel {
  readonly key: string
  readonly id: string
  readonly title: string
  readonly status: string
  readonly done: "merged" | "closed" | null
  readonly running: boolean
  readonly branch: string | null
  readonly base_branch: string | null
  readonly worktree: string | null
  readonly pr_url: string | null
  readonly github_stack: number | null
  readonly restack: "due" | "conflict" | null
  readonly after: string | null
}

export const stackBrief = (
  stack: { readonly title: string; readonly description: string | null; readonly levels: ReadonlyArray<StackBriefLevel> } | null,
): string => {
  if (stack === null) return "\n\nYour stack is gone (its tasks are no longer a stack, or were deleted): tell the user if they ask you to manage it."
  let out = `\n\nYour stack, as it was when this run started: "${stack.title}"${stack.description !== null ? `: ${stack.description}` : ""}\n`
  out += "Its levels, bottom first:\n"
  stack.levels.forEach((l, i) => {
    const state = l.done ?? `${l.status}${l.running ? ", its agent is running" : ""}`
    out += `${i + 1}. ${l.key} [${state}] ${l.title} (id ${l.id})`
    if (l.after !== null) out += `, lands after ${l.after}`
    if (l.branch !== null)
      out += `\n   branch \`${l.branch}\`${l.base_branch !== null ? ` on \`${l.base_branch}\`` : ""}, start ref \`refs/huntaway/start/${l.id}\``
    if (l.worktree !== null) out += `\n   worktree ${l.worktree}`
    if (l.pr_url !== null) out += `\n   pull request ${l.pr_url}${l.github_stack !== null ? ` (in GitHub stack #${l.github_stack})` : ""}`
    if (l.restack !== null) out += `\n   restack ${l.restack === "due" ? "due: the board is restacking it" : "conflict: the board couldn't restack it"}`
    out += "\n"
  })
  return out.trimEnd()
}

export const heldBrief = (level: { readonly key: string; readonly title: string; readonly id: string }): string =>
  `\n\nYour stack, as it was when this run started: the level below ${level.key} ("${level.title}", id ${level.id}) was ` +
  "deleted, or closed without being merged, so it's all that's left of the stack for now and its merge is held until " +
  "the user says where it goes (on its task: where the level below was going, or another task to land after). Read " +
  `it with \`get_task\`. Once the user has chosen, or asks you to restack ${level.key} somewhere, it's your stack again.`
