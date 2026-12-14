import { Effect, Layer, Result } from "effect"
import type { Task, TaskId } from "@huntaway/contracts"
import { RoutineHost, RoutineHostError } from "../automations/RoutineHost.ts"
import { Routines } from "../automations/Routines.ts"
import { Events } from "../platform/Events.ts"
import { AssistantLaunch, WorkspaceRefused } from "../runs/AssistantLaunch.ts"
import type { WorkspaceFor } from "../runs/AssistantLaunch.ts"
import { TurnHooks } from "../runs/TurnHooks.ts"
import type { TurnEnd } from "../runs/TurnHooks.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Assistant } from "./Assistant.ts"
import { Brief } from "./Brief.ts"
import { Google } from "./Google.ts"
import { Memory } from "./Memory.ts"

export const AssistantHooks = Layer.effectDiscard(
  Effect.gen(function* () {
    const assistant = yield* Assistant
    const memory = yield* Memory
    const brief = yield* Brief
    const google = yield* Google
    const routines = yield* Routines
    const tasks = yield* TaskRepo
    const events = yield* Events

    yield* (yield* RoutineHost).register({
      assistant: (profile) =>
        assistant.get(profile).pipe(Effect.mapError((e) => new RoutineHostError({ reason: e._tag === "NotFound" ? `no ${e.what} ${e.id}` : e.reason }))),
      workspace: (t) => memory.checked(t).pipe(Effect.mapError((e) => new RoutineHostError({ reason: `the assistant's workspace: ${e.reason}` }))),
      google: (profile) => google.line(profile),
    })

    const whose = (t: Task) => Effect.map(Effect.result(assistant.whoseWorkspace(t)), (r) => (Result.isSuccess(r) ? r.success : null))

    yield* (yield* AssistantLaunch).register({
      workspace: Effect.fnUntraced(function* (t: Task, run?: WorkspaceFor) {
        const owner = yield* assistant
          .whoseWorkspace(t)
          .pipe(Effect.mapError((e) => new WorkspaceRefused({ reason: `the assistant's workspace: ${e.reason}` })))
        if (owner === null) return null
        const dir = yield* memory.checked(owner).pipe(Effect.mapError((e) => new WorkspaceRefused({ reason: `the assistant's workspace: ${e.reason}` })))
        const told = yield* memory.forRun(owner, run === undefined ? null : { thread: t, compact: run.compact, message: run.message })
        return { cwd: dir, memory: told.system, update: told.update, told: told.told }
      }),
      reports: Effect.fnUntraced(function* (t: Task) {
        if (t.kind !== "task" || t.task_type !== "assistant") return null
        const unread = yield* routines.unreadReports(t.id)
        return unread === null ? null : { preface: unread.text, started: routines.markRead(t.id, unread.reports) }
      }),
    })

    yield* (yield* TurnHooks).register({
      toolDone: (id) => brief.keep(id, false),
      turnEnded: Effect.fnUntraced(function* (id: TaskId, end?: TurnEnd) {
        const t = yield* tasks.get(id)
        const owner = t === null ? null : yield* whose(t)
        if (t === null || owner === null) return
        yield* brief.keep(id, true)
        yield* memory.turnEnded(owner)
        if (end !== undefined && !end.compact && t.task_type === "assistant")
          yield* events.emit({ type: "assistant_reply", task_id: t.id, profile_id: t.profile_id })
      }),
    })
  }),
)
