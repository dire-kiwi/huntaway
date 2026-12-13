import { Result } from "effect"
import { Invalid } from "@huntaway/contracts"
import type { NewTask, Task, TaskId } from "@huntaway/contracts"
import { slugify } from "../platform/slug.ts"
import { isMerged } from "./checks.ts"
import { PEN_NAME_MAX } from "./penChecks.ts"

export const SET_OTHERS_MAX = 7
export const BRANCH_SUFFIX_MAX = 50
const refuse = (field: string, reason: string) => Result.fail(new Invalid({ field, reason }))
const given = (v: string | null | undefined) => typeof v === "string" && v.trim() !== ""

export const checkSet = (input: NewTask, also: ReadonlyArray<string>): Result.Result<void, Invalid> => {
  const why = "a set of tasks across repositories"
  if (input.task_type === "scratch") return refuse("also_in", `a scratch task can't be ${why}: it has no worktree or branch`)
  if (input.group !== undefined) return refuse("also_in", `a group task can't be ${why}: it plans across the group's projects, with no worktree`)
  if (input.project_id === undefined) return refuse("also_in", `${why} starts in a project: give project_id`)
  if (input.use_worktree === false) return refuse("also_in", `${why} works in a worktree in each repository: leave use_worktree on`)
  if (given(input.merges_into)) return refuse("also_in", `${why} can't merge into another task: each of its tasks merges into its own project's base branch`)
  const from = input.start_from
  if (from != null && (typeof from !== "string" || from.trim() !== ""))
    return refuse("also_in", `${why} can't start from elsewhere: each of its worktrees starts from its own project's base branch`)
  if ((input.title ?? "").trim() === "") return refuse("title", `${why} needs a title: its tasks and its pen are named after it`)
  return also.length > SET_OTHERS_MAX ? refuse("also_in", `${why} takes ${SET_OTHERS_MAX} other projects at most`) : Result.succeed(undefined)
}

export const setBranchBase = (leadKey: string, title: string): string => {
  const slug = slugify(title, 40)
  return `ia/${leadKey.toLowerCase()}${slug === "" ? "" : `-${slug}`}`
}

const clashes = (name: string, other: string) => name === other || other.startsWith(`${name}/`) || name.startsWith(`${other}/`)

export const freeBranchName = (base: string, taken: ReadonlyArray<string>): string | null => {
  for (let n = 1; n <= BRANCH_SUFFIX_MAX; n++) {
    const name = n === 1 ? base : `${base}-${n}`
    if (!taken.some((t) => clashes(name, t))) return name
  }
  return null
}

export const setPenName = (title: string): string => title.trim().replace(/\s+/g, " ").slice(0, PEN_NAME_MAX).trim()
export const leadOf = (t: Pick<Task, "id" | "lead_id">): TaskId => t.lead_id ?? t.id

export const setOf = (rows: ReadonlyArray<Task>, t: Task): Array<Task> => {
  const lead = leadOf(t)
  const set = rows.filter((x) => x.kind === "task" && leadOf(x) === lead)
  return set.some((x) => x.id === t.id) ? set : [...set, t]
}

export const readyToLand = (t: Task): boolean => t.status === "ready_for_merge" && t.merge_approval !== "pending"
export const setWaitsFor = (set: ReadonlyArray<Task>, t: Task): Array<Task> =>
  set.filter((x) => x.id !== t.id && x.kind === "task" && x.status !== "done" && !readyToLand(x))
export const closedUnmerged = (t: Pick<Task, "status" | "resolution">): boolean => t.status === "done" && !isMerged(t)

export const handOnSet = (set: ReadonlyArray<Task>, gone: Task, how: "deleted" | "closed"): Array<{ readonly id: TaskId; readonly lead_id: TaskId | null }> => {
  if (gone.lead_id != null) return []
  const rest = set.filter((x) => x.id !== gone.id && leadOf(x) === gone.id)
  const heir = rest.find((x) => x.status !== "done") ?? (how === "deleted" ? rest[0] : undefined)
  if (heir === undefined) return []
  return (how === "deleted" ? rest : [...rest, gone]).flatMap((x) => {
    const lead_id = x.id === heir.id ? null : heir.id
    return (x.lead_id ?? null) === lead_id ? [] : [{ id: x.id, lead_id }]
  })
}
