import type { Status } from "@huntaway/contracts"

export interface SetMember {
  readonly key: string
  readonly title: string
  readonly project: string
  readonly repository: string
  readonly worktree: string | null
  readonly branch: string | null
  readonly base: string | null
  readonly status: Status
  readonly closed: boolean
  readonly lead: boolean
  readonly self: boolean
  readonly granted: boolean
}

export interface SetBrief {
  readonly members: ReadonlyArray<SetMember>
  readonly noDirs: boolean
}

const COLUMN: { readonly [S in Status]: string } = {
  backlog: "Backlog",
  todo: "To do",
  in_progress: "In progress",
  needs_attention: "Needs attention",
  in_review: "In review",
  ready_for_merge: "Ready for merge",
  done: "Done",
}

const line = (m: SetMember): string => {
  const who = [m.lead ? "the lead" : null, m.self ? "this task" : null].filter((x) => x !== null).join(", ")
  const where = m.worktree !== null ? `worktree ${m.worktree}` : "worktree not set up yet"
  const branch = m.branch === null ? "" : ` on branch \`${m.branch}\`${m.base !== null ? ` (from \`${m.base}\`)` : ""}`
  const column = m.closed ? "closed" : COLUMN[m.status]
  const given = m.granted ? "; given to you for this run" : ""
  return `- ${m.key}${who === "" ? "" : ` (${who})`}: project ${m.project}, repository ${m.repository}, ${where}${branch}; ${column}${given}`
}

export const setNote = (set: SetBrief): string => {
  const lead = set.members.find((m) => m.lead)
  const self = set.members.find((m) => m.self)
  if (lead === undefined || self === undefined || set.members.length < 2) return ""
  const list = set.members.map(line).join("\n")
  if (!self.lead) {
    return (
      `\n\nThis task is one of a set of tasks across repositories: one piece of work that changes several repositories, one task ` +
      `in each, all on one branch name. Its lead, ${lead.key} ("${lead.title}"), does the set's work across them and hands each ` +
      `task the work in its own repository. The set, as it was when this run started:\n${list}\n\n` +
      "Work only in this task's own repository, in this worktree. Refer anything outside it to the lead with `send_to_task` " +
      `(task ${lead.key}): changes the other repositories need, their pull requests, or what the set's tasks have to agree on.`
    )
  }
  const given = set.members.filter((m) => m.granted)
  const handed = set.members.filter((m) => !m.lead && !m.granted && !m.closed && m.status !== "done")
  let s =
    `\n\nThis task leads a set of tasks across repositories: one piece of work that changes several repositories, one task in ` +
    `each, all on one branch name. The set's work is yours to plan and do across them. The set, as it was when this run started:\n${list}`
  if (given.length > 0) {
    s +=
      `\n\nThis run was given the worktrees of ${given.map((m) => m.key).join(", ")} besides your own: work and commit in them as in ` +
      "yours, each repository's changes in its own worktree, on its branch. Open each of those repositories' pull requests on " +
      "that repository, from its own worktree and branch, as you open your own. When this run ends with your work finished, the " +
      "board moves each of them that has changes, committed or not, to In review, where it's reviewed and merged as its own " +
      "task, and closes the ones with none as not done."
  } else if (set.noDirs && handed.length > 0) {
    s += "\n\nYour agent can't be given other folders yet, so this run was given none of the set's other worktrees."
  }
  if (handed.length > 0) {
    s +=
      `\n\nDon't work in the worktrees of ${handed.map((m) => m.key).join(", ")}: each is its own agent's. Hand each the work ` +
      "in its repository with `send_to_task` (its key), saying what to change and why, and carry on with your own meanwhile."
  }
  return s
}
