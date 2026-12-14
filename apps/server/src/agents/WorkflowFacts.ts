import { Context, Effect, Layer, Ref } from "effect"
import type { Project, Task, ThreadKindFields } from "@huntaway/contracts"

export interface FinishDue {
  readonly workflow_id: string
  readonly node: string
  readonly status: Task["status"]
  readonly run_id: string | null
  readonly asksFinish: boolean
  readonly note: string
}

export type WorkflowTask = ThreadKindFields & { readonly merging?: boolean; readonly remerge?: boolean }

export interface WorkflowFactsReader {
  readonly startInstructions: (task: WorkflowTask, project: Pick<Project, "start_prompt"> | null) => Effect.Effect<string | null>
  readonly boardOpensPr: (task: WorkflowTask) => Effect.Effect<boolean>
  readonly mergeInstructions: (task: Task) => Effect.Effect<string | null>
  readonly mergeFinish: (task: Task) => Effect.Effect<string | null>
  readonly finishDue: (task: Task) => Effect.Effect<FinishDue | null>
  readonly withFinish: (task: Task, text: string) => Effect.Effect<string>
}

export const NO_WORKFLOWS: WorkflowFactsReader = {
  startInstructions: () => Effect.succeed(null),
  boardOpensPr: () => Effect.succeed(false),
  mergeInstructions: () => Effect.succeed(null),
  mergeFinish: () => Effect.succeed(null),
  finishDue: () => Effect.succeed(null),
  withFinish: (_task, text) => Effect.succeed(text),
}

export class WorkflowFacts extends Context.Service<WorkflowFacts>()("huntaway-server/agents/WorkflowFacts", {
  make: Effect.gen(function* () {
    const reader = yield* Ref.make<WorkflowFactsReader>(NO_WORKFLOWS)
    const withFinish = (task: Task, text: string) => Effect.flatMap(Ref.get(reader), (r) => r.withFinish(task, text))
    return {
      register: (r: WorkflowFactsReader) => Ref.set(reader, r),
      startInstructions: (task: WorkflowTask, project: Pick<Project, "start_prompt"> | null) =>
        Effect.flatMap(Ref.get(reader), (r) => r.startInstructions(task, project)),
      boardOpensPr: (task: WorkflowTask) => Effect.flatMap(Ref.get(reader), (r) => r.boardOpensPr(task)),
      mergeInstructions: (task: Task) => Effect.flatMap(Ref.get(reader), (r) => r.mergeInstructions(task)),
      mergeFinish: (task: Task) => Effect.flatMap(Ref.get(reader), (r) => r.mergeFinish(task)),
      finishDue: (task: Task) => Effect.flatMap(Ref.get(reader), (r) => r.finishDue(task)),
      withFinish,
      withDueFinish: (task: Task, due: FinishDue | null, text: string) =>
        due !== null && due.asksFinish ? Effect.succeed(due.note !== "" && !text.includes(due.note) ? `${text}\n\n${due.note}` : text) : withFinish(task, text),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
