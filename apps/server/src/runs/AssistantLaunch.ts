import { Context, Effect, Layer, Ref, Schema } from "effect"
import type { Task } from "@huntaway/contracts"

export class WorkspaceRefused extends Schema.TaggedError<WorkspaceRefused, { readonly brand: unique symbol }>()("WorkspaceRefused", {
  reason: Schema.String,
}) {}

export interface WorkspaceRun {
  readonly cwd: string
  readonly memory: string
  readonly update: string
  readonly told: Effect.Effect<void>
}

export interface WorkspaceFor {
  readonly compact: boolean
  readonly message?: string | undefined
}

export interface ReportsRun {
  readonly preface: string
  readonly started: Effect.Effect<void>
}

export interface AssistantLauncher {
  readonly workspace: (task: Task, run?: WorkspaceFor) => Effect.Effect<WorkspaceRun | null, WorkspaceRefused>
  readonly reports: (task: Task) => Effect.Effect<ReportsRun | null>
}

const NONE: AssistantLauncher = { workspace: () => Effect.succeed(null), reports: () => Effect.succeed(null) }

export class AssistantLaunch extends Context.Service<AssistantLaunch>()("huntaway-server/runs/AssistantLaunch", {
  make: Effect.gen(function* () {
    const launcher = yield* Ref.make<AssistantLauncher>(NONE)
    return {
      register: (l: AssistantLauncher) => Ref.set(launcher, l),
      workspace: (task: Task, run?: WorkspaceFor) => Effect.flatMap(Ref.get(launcher), (l) => l.workspace(task, run)),
      reports: (task: Task) => Effect.flatMap(Ref.get(launcher), (l) => l.reports(task)),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
