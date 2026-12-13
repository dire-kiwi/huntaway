import { Context, Effect, Layer, Queue, Stream, SubscriptionRef } from "effect"
import type { Project, RunId, Task, TaskId } from "@huntaway/contracts"

export type Actor =
  | { readonly _tag: "User" }
  | { readonly _tag: "Device"; readonly device_id: string }
  | { readonly _tag: "Agent"; readonly task_id: TaskId | null }
  | { readonly _tag: "Automation"; readonly automation_id: string }
  | { readonly _tag: "Board" }
  | { readonly _tag: "Workflow"; readonly run: string; readonly chain: number }

export const Actor = { user: { _tag: "User" } as Actor, board: { _tag: "Board" } as Actor }

export interface RunExitStatus {
  readonly code: number | null
  readonly signal: number | null
  readonly error?: string | undefined
}

export interface ChangeNote {
  readonly level: "info" | "warning"
  readonly text: string
}

export type Change =
  | {
      readonly _tag: "TaskChanged"
      readonly before: Task | null
      readonly after: Task | null
      readonly cause: Actor
      readonly notes?: ReadonlyArray<ChangeNote> | undefined
    }
  | { readonly _tag: "RunExited"; readonly run: RunId; readonly task: TaskId; readonly exit: RunExitStatus; readonly errorTail: string }
  | {
      readonly _tag: "ReviewFinished"
      readonly thread: TaskId
      readonly run: RunId
      readonly outcome: { readonly _tag: "Ok" } | { readonly _tag: "Cancelled" } | { readonly _tag: "Failed"; readonly reason: string }
      readonly attention: string | null
    }
  | { readonly _tag: "ReviewDue"; readonly task: TaskId }
  | { readonly _tag: "PromptStarted"; readonly task: TaskId; readonly run: RunId }
  | { readonly _tag: "RestackAsk"; readonly task: TaskId; readonly text: string; readonly reason: string }
  | {
      readonly _tag: "WorkflowWorkDone"
      readonly task: TaskId
      readonly due: { readonly workflow_id: string; readonly node: string; readonly run_id: string | null } | null
      readonly mergeFinished: boolean
    }
  | { readonly _tag: "WorkflowRunSettled"; readonly run: string; readonly task: TaskId; readonly why: string | null }
  | { readonly _tag: "ProjectChanged"; readonly before: Project; readonly after: Project }

export class Changes extends Context.Service<Changes>()("huntaway-server/platform/Changes", {
  make: Effect.gen(function* () {
    const queue = yield* Queue.unbounded<Change>()
    const outstanding = yield* SubscriptionRef.make(0)
    return {
      offer: (change: Change) => SubscriptionRef.update(outstanding, (n) => n + 1).pipe(Effect.andThen(Queue.offer(queue, change)), Effect.asVoid),
      take: Queue.take(queue),
      done: SubscriptionRef.update(outstanding, (n) => Math.max(0, n - 1)),
      idle: SubscriptionRef.changes(outstanding).pipe(
        Stream.filter((n) => n === 0),
        Stream.take(1),
        Stream.runDrain,
      ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type ChangesShape = (typeof Changes)["Service"]
