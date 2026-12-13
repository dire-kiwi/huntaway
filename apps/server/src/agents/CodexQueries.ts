import { Context, Effect, Layer, Option, Ref, Result, Schema } from "effect"
import type { AgentConfigId, UsageLimit } from "@huntaway/contracts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { AgentConfigNotFound } from "../profiles/AgentConfigs.ts"
import { Usage } from "../profiles/Usage.ts"
import type { CodexModel, CodexSkill } from "./codex/queries.ts"
import type { TitleAnswer } from "./TitleModel.ts"

export class CodexUnavailable extends Schema.TaggedError<CodexUnavailable, { readonly brand: unique symbol }>()("CodexUnavailable", {
  reason: Schema.String,
}) {}

export interface CodexRateLimits {
  readonly plan: string | null
  readonly limits: ReadonlyArray<UsageLimit>
}

type ModelsFn = (config: AgentConfigRow) => Effect.Effect<ReadonlyArray<CodexModel>, CodexUnavailable>

export const configModelsWith =
  (repo: AgentConfigRepo["Service"], models: ModelsFn) =>
  (id: AgentConfigId): Effect.Effect<ReadonlyArray<CodexModel>, AgentConfigNotFound | CodexUnavailable> =>
    Effect.gen(function* () {
      const row = yield* repo.get(id)
      if (Option.isNone(row)) return yield* new AgentConfigNotFound({ id })
      return row.value.agent === "codex" ? yield* models(row.value) : []
    })

export class CodexModelsScript extends Context.Service<
  CodexModelsScript,
  {
    readonly get: Effect.Effect<ReadonlyArray<CodexModel>>
    readonly set: (models: ReadonlyArray<CodexModel>) => Effect.Effect<void>
  }
>()("huntaway-server/agents/CodexQueries/CodexModelsScript") {}

export class CodexQueries extends Context.Service<
  CodexQueries,
  {
    readonly models: ModelsFn
    readonly configModels: (id: AgentConfigId) => Effect.Effect<ReadonlyArray<CodexModel>, AgentConfigNotFound | CodexUnavailable>
    readonly skills: (config: AgentConfigRow, cwd: string | null) => Effect.Effect<ReadonlyArray<CodexSkill>, CodexUnavailable>
    readonly rateLimits: (config: AgentConfigRow) => Effect.Effect<CodexRateLimits, CodexUnavailable>
    readonly title: (config: AgentConfigRow, cwd: string, instructions: string, input: string) => Effect.Effect<TitleAnswer>
  }
>()("huntaway-server/agents/CodexQueries") {
  static readonly registered = Layer.effectDiscard(
    Effect.gen(function* () {
      const queries = yield* CodexQueries
      const usage = yield* Usage
      yield* usage.provideLimits("codex", queries.rateLimits)
    }),
  )

  static readonly layerTest = Layer.effect(
    CodexQueries,
    Effect.gen(function* () {
      const script = yield* CodexModelsScript
      const repo = yield* AgentConfigRepo
      return CodexQueries.of({
        models: () => script.get,
        configModels: configModelsWith(repo, () => script.get),
        skills: () => Effect.succeed([]),
        rateLimits: () => Effect.fail(new CodexUnavailable({ reason: "no Codex in tests" })),
        title: () => Effect.succeed({ reply: Result.fail("no Codex titles in tests"), spent: null } satisfies TitleAnswer),
      })
    }),
  ).pipe(
    Layer.provideMerge(
      Layer.effect(
        CodexModelsScript,
        Effect.map(Ref.make<ReadonlyArray<CodexModel>>([]), (models) => CodexModelsScript.of({ get: Ref.get(models), set: (list) => Ref.set(models, list) })),
      ),
    ),
  )
}
