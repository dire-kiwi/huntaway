import { Context, Effect, Layer, Schema } from "effect"
import type { RunId, TaskId } from "@huntaway/contracts"
import { BOARD_SERVER_NAMES } from "@huntaway/shared"
import { ToolUseBlock } from "../agents/claude/lines.ts"
import type { ClaudeLine, TaskLine } from "../agents/claude/lines.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import type { Run } from "./Run.ts"

export const isWaitTool = (tool: string): boolean => BOARD_SERVER_NAMES.some((name) => tool === `mcp__${name}__wait`)

const isToolUse = Schema.is(ToolUseBlock)

export const isActivity = (line: ClaudeLine): boolean =>
  line.type === "assistant" && (line.parent_tool_use_id ?? null) === null && line.message.content.some((block) => isToolUse(block) && !isWaitTool(block.name))

interface SubagentNews {
  readonly tool_use_id?: string | null | undefined
  readonly task_id?: string | null | undefined
  readonly summary?: string | null | undefined
}

export type SubagentEnd = "completed" | "failed" | "stopped"

export const subagentEnd = (line: TaskLine): SubagentEnd | null => {
  const raw = line.subtype === "task_notification" ? line.status : line.subtype === "task_updated" ? line.patch?.status : null
  if (raw === "completed" || raw === "success") return "completed"
  if (raw === "failed" || raw === "error") return "failed"
  if (raw === "killed" || raw === "stopped" || raw === "cancelled" || raw === "interrupted") return "stopped"
  return null
}

export class RunWaits extends Context.Service<RunWaits>()("huntaway-server/runs/RunWaits", {
  make: Effect.gen(function* () {
    const { tx } = yield* Db
    const tasks = yield* TaskRepo
    const events = yield* Events
    const readers = yield* ThreadReaders

    const publish = Effect.fnUntraced(function* (task: TaskId) {
      const now = yield* tasks.get(task)
      if (now !== null) yield* events.emit({ type: "task", task: now })
    })

    const over = Effect.fn("RunWaits.over")(function* (task: TaskId, run: RunId) {
      yield* tx(
        Effect.gen(function* () {
          const now = yield* tasks.get(task)
          if (now?.agent_wait?.run_id !== run) return
          yield* tasks.write(task, { agent_wait: null }, yield* nowTimestamp)
          yield* publish(task)
        }),
      )
    })

    const subagentFinished = Effect.fnUntraced(function* (run: Run, line: SubagentNews, status: SubagentEnd) {
      yield* tx(
        Effect.gen(function* () {
          const wait = (yield* tasks.get(run.task_id))?.agent_wait
          if (wait === null || wait === undefined || wait.run_id !== run.id || wait.subagent_finished !== undefined) return
          const call = yield* readers.subagentCall(run.task_id, {
            tool_use_id: line.tool_use_id ?? undefined,
            task_id: line.task_id ?? undefined,
          })
          if (call === null) return
          const finished = { status, summary: line.summary ?? null, task_id: line.task_id ?? null, tool_use_id: call }
          yield* tasks.write(run.task_id, { agent_wait: { ...wait, subagent_finished: finished } }, yield* nowTimestamp)
          yield* publish(run.task_id)
        }),
      )
    })

    const line = Effect.fnUntraced(function* (run: Run, l: ClaudeLine) {
      if (l.type === "result" || isActivity(l)) yield* over(run.task_id, run.id)
      else if (l.type === "system" && (l.subtype === "task_notification" || l.subtype === "task_updated")) {
        const status = subagentEnd(l)
        if (status !== null) yield* subagentFinished(run, l, status)
      }
    })

    return {
      line,
      over,
      subagentEnded: (run: Run, toolUseId: string, status: SubagentEnd, summary: string | null) =>
        subagentFinished(run, { tool_use_id: toolUseId, task_id: null, summary }, status).pipe(Effect.withSpan("RunWaits.subagentEnded")),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
