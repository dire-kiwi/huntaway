import { Context, Effect, Layer, Option, Ref, Result, Schema } from "effect"
import type { AgentConfigId, AgentModel, UsageLimit } from "@huntaway/contracts"
import { commandLine, DEFAULT_ACP_PROGRAM } from "@huntaway/shared"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { AgentConfigNotFound } from "../profiles/AgentConfigs.ts"
import { Usage } from "../profiles/Usage.ts"

export class AcpUnavailable extends Schema.TaggedError<AcpUnavailable, { readonly brand: unique symbol }>()("AcpUnavailable", {
  reason: Schema.String,
}) {}

export const ModelListing = Schema.Struct({
  models: Schema.Array(Schema.Struct({ id: Schema.String, name: Schema.String, description: Schema.NullOr(Schema.String) })),
  current: Schema.NullOr(Schema.String),
  efforts: Schema.Array(Schema.String),
  default_effort: Schema.NullOr(Schema.String),
})
export type ModelListing = typeof ModelListing.Type

const decodeListing = Schema.decodeUnknownOption(Schema.fromJsonString(ModelListing))

export const modelsFromListing = (stdout: string): ReadonlyArray<AgentModel> | null => {
  for (const line of stdout.split("\n")) {
    if (line.trim() === "") continue
    const listing = Option.getOrNull(decodeListing(line))
    if (listing !== null)
      return listing.models.map((m) => ({
        id: m.id,
        name: m.name,
        description: m.description,
        is_default: m.id === listing.current,
        efforts: listing.efforts,
        default_effort: listing.default_effort,
      }))
  }
  return null
}

export const signInReason = (command: string | null): string => {
  const { program } = commandLine(command)
  return program === DEFAULT_ACP_PROGRAM
    ? `Antigravity isn't signed in: sign in by running \`${DEFAULT_ACP_PROGRAM}\` once`
    : `${program} isn't signed in: sign in by running it once by itself`
}

type ModelsFn = (config: AgentConfigRow) => Effect.Effect<ReadonlyArray<AgentModel>, AcpUnavailable>

export const acpConfigModelsWith =
  (repo: AgentConfigRepo["Service"], models: ModelsFn) =>
  (id: AgentConfigId): Effect.Effect<ReadonlyArray<AgentModel> | null, AgentConfigNotFound | AcpUnavailable> =>
    Effect.gen(function* () {
      const row = yield* repo.get(id)
      if (Option.isNone(row)) return yield* new AgentConfigNotFound({ id })
      return row.value.agent === "acp" ? yield* models(row.value) : null
    })

export class AcpModelsScript extends Context.Service<
  AcpModelsScript,
  {
    readonly get: Effect.Effect<ReadonlyArray<AgentModel>, AcpUnavailable>
    readonly set: (models: Result.Result<ReadonlyArray<AgentModel>, AcpUnavailable>) => Effect.Effect<void>
  }
>()("huntaway-server/agents/AcpQueries/AcpModelsScript") {}

export class AcpQueries extends Context.Service<
  AcpQueries,
  {
    readonly models: ModelsFn
    readonly configModels: (id: AgentConfigId) => Effect.Effect<ReadonlyArray<AgentModel> | null, AgentConfigNotFound | AcpUnavailable>
    readonly limits: (config: AgentConfigRow) => Effect.Effect<ReadonlyArray<UsageLimit>, AcpUnavailable>
  }
>()("huntaway-server/agents/AcpQueries") {
  static readonly registered = Layer.effectDiscard(
    Effect.gen(function* () {
      const queries = yield* AcpQueries
      const usage = yield* Usage
      yield* usage.provideLimits("acp", (config) => Effect.map(queries.limits(config), (limits) => ({ plan: null, limits })))
    }),
  )

  static readonly layerTest = Layer.effect(
    AcpQueries,
    Effect.gen(function* () {
      const script = yield* AcpModelsScript
      const repo = yield* AgentConfigRepo
      return AcpQueries.of({
        models: () => script.get,
        configModels: acpConfigModelsWith(repo, () => script.get),
        limits: () => Effect.fail(new AcpUnavailable({ reason: "no ACP agent in tests" })),
      })
    }),
  ).pipe(
    Layer.provideMerge(
      Layer.effect(
        AcpModelsScript,
        Effect.map(Ref.make<Result.Result<ReadonlyArray<AgentModel>, AcpUnavailable>>(Result.succeed([])), (ref) =>
          AcpModelsScript.of({ get: Effect.flatMap(Ref.get(ref), Effect.fromResult), set: (v) => Ref.set(ref, v) }),
        ),
      ),
    ),
  )
}
