import { Context, Effect, Layer } from "effect"
import { SecureRandom } from "effect/crypto"
import { Invalid, TaskId } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { sameStart } from "./decide.ts"
import { stackedOn, stackOf, stackState } from "./lanes.ts"
import type { Rows } from "./lanes.ts"
import { TaskRepo } from "./TaskRepo.ts"
import { TaskNotFound, Tasks } from "./Tasks.ts"

export const stackThreadTitle = (bottom: Pick<Task, "title" | "stack_title">): string => `Stack: ${bottom.stack_title?.trim() || bottom.title}`
export const isStackThread = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "stack"

export const stackThreadOf = (rows: Rows, levels: ReadonlyArray<Pick<Task, "id">>): Task | null => {
  const at = (t: Task) => levels.findIndex((l) => l.id === t.parent_id)
  return rows.filter((t) => isStackThread(t) && at(t) >= 0).toSorted((a, b) => at(a) - at(b))[0] ?? null
}

const oldestFirst = (a: Task, b: Task) => a.created_at.localeCompare(b.created_at) || a.id.localeCompare(b.id)
export interface Settled {
  readonly moves: ReadonlyArray<{ readonly id: TaskId; readonly to: TaskId }>
  readonly drops: ReadonlyArray<TaskId>
}

export const heldLevel = (rows: Rows, t: Task): boolean => {
  if (t.status === "done") return false
  const st = stackState(rows, t)
  return st === "deleted" || st === "closed"
}

const groupOf = (rows: Rows, t: Task): ReadonlyArray<Task> | null => stackOf(rows, t)?.levels ?? (heldLevel(rows, t) ? [t] : null)
const threadsUnder = (rows: Rows, levels: ReadonlyArray<Pick<Task, "id">>): Array<Task> =>
  rows.filter((t) => isStackThread(t) && levels.some((l) => l.id === t.parent_id)).toSorted(oldestFirst)

export const homeIn = (rows: Rows, id: string): TaskId | null => {
  const level = rows.find((r) => r.id === id && !isStackThread(r))
  return level === undefined ? null : (stackOf(rows, level)?.bottom.id ?? (heldLevel(rows, level) ? level.id : null))
}

const allDone = (rows: Rows, home: TaskId): boolean => {
  const level = rows.find((r) => r.id === home)
  return (level === undefined ? null : groupOf(rows, level))?.every((t) => t.status === "done") ?? true
}

export const settleThreads = (rows: Rows, before: Task | null, after: Task | null): Settled => {
  const changed = after ?? before
  if (changed === null || isStackThread(changed)) return { moves: [], drops: [] }
  const homeOf = (id: string) => homeIn(rows, id)
  const parent = new Map<TaskId, TaskId | null>(rows.filter(isStackThread).map((t) => [t.id, t.parent_id]))
  const moves: Array<{ readonly id: TaskId; readonly to: TaskId }> = []
  const drops: Array<TaskId> = []
  const move = (t: TaskId, to: TaskId) => {
    if (parent.get(t) !== to) moves.push({ id: t, to })
    parent.set(t, to)
  }
  const threadsAt = (home: TaskId) => [...parent].filter(([t, p]) => !drops.includes(t) && p !== null && homeOf(p) === home).map(([t]) => t)
  const touched = new Set<TaskId>()

  const then = [...rows.filter((r) => r.id !== changed.id), ...(before === null ? [] : [before])]
  const old = before === null ? null : groupOf(then, before)
  if (old !== null) {
    const homes = [...new Set(old.map((l) => homeOf(l.id)).filter((h): h is TaskId => h !== null))]
    const ranked = [...homes.filter((h) => !allDone(rows, h)), ...homes.filter((h) => allDone(rows, h))]
    const claimed = new Set<TaskId>()
    for (const t of threadsUnder(rows, old)) {
      const own = t.parent_id === null ? null : homeOf(t.parent_id)
      const keep = own !== null && !claimed.has(own) && !(allDone(rows, own) && ranked.some((h) => h !== own && !allDone(rows, h)))
      const home = keep ? own : ranked.find((h) => !claimed.has(h))
      if (home == null) drops.push(t.id)
      else {
        claimed.add(home)
        touched.add(home)
        move(t.id, home)
      }
    }
  }
  const now = after === null ? null : homeOf(after.id)
  if (now !== null) touched.add(now)
  for (const home of touched) {
    const threads = threadsAt(home)
      .map((id) => rows.find((r) => r.id === id))
      .filter((t): t is Task => t !== undefined)
      .toSorted(oldestFirst)
    for (const t of threads.slice(1)) drops.push(t.id)
    if (threads[0] !== undefined) move(threads[0].id, home)
  }
  return { moves: moves.filter((m) => !drops.includes(m.id)), drops }
}

const movesStacks = (before: Task | null, after: Task | null): boolean =>
  before === null ||
  after === null ||
  !sameStart(before.start_from, after.start_from) ||
  before.merges_into !== after.merges_into ||
  before.kind !== after.kind ||
  before.project_id !== after.project_id ||
  before.profile_id !== after.profile_id ||
  (before.status === "done") !== (after.status === "done")

export interface DeleteFacts {
  readonly thread: TaskId | null
  readonly on: ReadonlyArray<TaskId>
}

export class StackThreads extends Context.Service<StackThreads>()("huntaway-server/tasks/StackThreads", {
  make: Effect.gen(function* () {
    const repo = yield* TaskRepo
    const db = yield* Db
    const events = yield* Events
    const random = yield* SecureRandom.SecureRandom
    const tasks = yield* Tasks

    const projectRows = (t: Pick<Task, "project_id" | "profile_id">) =>
      t.project_id === null
        ? Effect.succeed([])
        : Effect.map(repo.projectTasks(t.project_id), (all) => all.filter((x) => x.kind === "task" && x.profile_id === t.profile_id))

    const moveUnder = Effect.fn("StackThreads.moveUnder")(function* (id: TaskId, to: TaskId) {
      yield* tasks.change(id, (t) => (t.parent_id === to ? null : { parent_id: to }), Actor.board).pipe(Effect.ignore)
    })

    const stackIn = Effect.fnUntraced(function* (t: Task) {
      if (t.project_id === null || t.kind !== "task") return null
      const rows = (yield* repo.projectTasks(t.project_id)).filter((x) => x.kind === "task" && x.profile_id === t.profile_id)
      const stack = stackOf(rows, t)
      return stack === null ? null : { rows, stack }
    })

    return {
      beforeDelete: Effect.fn("StackThreads.beforeDelete")(function* (task: Task): Effect.fn.Return<DeleteFacts> {
        const rows = yield* projectRows(task)
        const group = isStackThread(task) ? null : groupOf(rows, task)
        const thread = rows.find((t) => isStackThread(t) && t.parent_id === task.id) ?? (group === null ? null : threadsUnder(rows, group)[0]) ?? null
        const on = stackedOn(rows, task.id)
          .filter((t) => t.kind === "task" && t.merges_into === null && !isStackThread(t))
          .map((t) => t.id)
        return { thread: thread?.id ?? null, on }
      }),
      rehome: Effect.fn("StackThreads.rehome")(function* (task: Task, facts: DeleteFacts) {
        if (facts.thread === null) return null
        const rows = (yield* projectRows(task)).filter((t) => t.id !== task.id)
        const thread = rows.find((t) => t.id === facts.thread)
        if (thread === undefined) return null
        const own = thread.parent_id === null ? null : homeIn(rows, thread.parent_id)
        const homes = facts.on.map((id) => homeIn(rows, id)).filter((h): h is TaskId => h !== null)
        const open = homes.find((h) => !allDone(rows, h))
        const home = own !== null && (open === undefined || !allDone(rows, own)) ? own : (open ?? homes[0] ?? null)
        if (home === null) return thread.parent_id === task.id ? thread.id : null
        if (home !== thread.parent_id) yield* moveUnder(thread.id, home)
        return null
      }),
      moveUnder,
      settle: Effect.fn("StackThreads.settle")(function* (before: Task | null, after: Task | null) {
        const task = after ?? before
        if (task === null || (task.kind !== "task" && before?.kind !== "task") || !movesStacks(before, after)) return []
        const places = [after, before].filter((t): t is Task => t !== null && t.project_id !== null)
        const drops: Array<TaskId> = []
        for (const place of places.filter((p, i) => places.findIndex((q) => q.project_id === p.project_id && q.profile_id === p.profile_id) === i)) {
          const rows = yield* projectRows(place)
          if (!rows.some(isStackThread)) continue
          const here = (t: Task | null) => (t !== null && t.project_id === place.project_id && t.profile_id === place.profile_id ? t : null)
          const plan = settleThreads(rows, here(before), here(after))
          for (const m of plan.moves) yield* moveUnder(m.id, m.to)
          drops.push(...plan.drops)
        }
        return drops
      }),
      find: Effect.fn("StackThreads.find")(function* (task: Task) {
        const found = yield* stackIn(task)
        return found === null ? null : stackThreadOf(found.rows, found.stack.levels)
      }),
      thread: Effect.fn("StackThreads.thread")(function* (id: TaskId) {
        const asked = yield* repo.get(id)
        if (asked === null) return yield* new TaskNotFound({ id })
        if (isStackThread(asked)) return asked
        const made = yield* db.tx(
          Effect.gen(function* () {
            const found = yield* stackIn(asked)
            if (found === null) return yield* new Invalid({ field: "id", reason: "the task isn't in a stack" })
            const had = stackThreadOf(found.rows, found.stack.levels)
            if (had !== null) return { task: had, made: false }
            const { bottom } = found.stack
            const project = bottom.project_id === null ? null : yield* repo.project(bottom.project_id)
            if (project === null) return yield* new Invalid({ field: "id", reason: "the stack isn't in a project" })
            const configs = yield* repo.configs(bottom.profile_id, project)
            const threadId = TaskId.make(yield* random.uuidV4())
            yield* repo.insert(
              threadId,
              {
                family: "project",
                profile_id: bottom.profile_id,
                project_id: bottom.project_id,
                generateTitle: false,
                columns: {
                  title: stackThreadTitle(bottom),
                  title_pinned: true,
                  description: "",
                  status: "todo",
                  task_type: "stack",
                  parent_id: bottom.id,
                  use_worktree: false,
                  claude_config_id: configs[0] ?? null,
                },
              },
              yield* nowTimestamp,
            )
            const task = yield* repo.get(threadId)
            if (task === null) return yield* Effect.die(new Error("the stack thread's row is gone"))
            return { task, made: true }
          }),
        )
        if (made.made) yield* events.emit({ type: "task", task: made.task })
        return made.task
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
