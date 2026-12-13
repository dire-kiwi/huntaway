import { Context, Effect, Layer, Option, Ref, Result, Schema } from "effect"
import type { AgentConfigId, AgentModel, UsageLimit } from "@huntaway/contracts"
import { commandLine, DEFAULT_ACP_PROGRAM } from "@huntaway/shared"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { AgentConfigNotFound } from "../profiles/AgentConfigs.ts"
import { Usage } from "../profiles/Usage.ts"
import { field, strField } from "./codex/items.ts"
import type { TitleAnswer } from "./TitleModel.ts"
import { spentFromAcp } from "./tokens/calls.ts"
import type { Spent } from "./tokens/calls.ts"

// What an ACP agent's config offers (HE-69; docs/plan/07-agents.md, ACP agents): its models and efforts, which
// `huntaway acp-run --list-models <spec.json>` asks the agent for (a session in a fresh temp folder) and prints as one
// JSON line; its plan limits for Antigravity, from `agy usage --json` (HE-150); and a task's title, from a one-off
// `huntaway acp-run` turn on its cheapest model (HE-168). Replaceable, so tests never start an agent (`AcpQueries.layerTest`).
// The live layer is `agents/acp/AcpQueriesLive.ts`.

/** The agent couldn't be asked: it isn't installed, isn't signed in, didn't start, or didn't answer in time. */
export class AcpUnavailable extends Schema.TaggedError<AcpUnavailable, { readonly brand: unique symbol }>()("AcpUnavailable", {
  reason: Schema.String,
}) {}

/** What `acp-run --list-models` prints: the agent's models, the one it runs now, and the efforts it offers. */
export const ModelListing = Schema.Struct({
  models: Schema.Array(Schema.Struct({ id: Schema.String, name: Schema.String, description: Schema.NullOr(Schema.String) })),
  current: Schema.NullOr(Schema.String),
  efforts: Schema.Array(Schema.String),
  default_effort: Schema.NullOr(Schema.String),
})
export type ModelListing = typeof ModelListing.Type

const decodeListing = Schema.decodeUnknownOption(Schema.fromJsonString(ModelListing))
const decodeUnknown = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))

/** What a one-off `acp-run` title turn printed: its reply (or why it failed), and what it used if it said. */
export interface AcpTitleTurn {
  readonly title: string
  readonly completed: boolean
  readonly error: string | null
  readonly spent: Spent | null
}

/** Reads `acp-run`'s Codex-shaped output lines for a one-off title turn. */
export const titleFromTurn = (stdout: string): AcpTitleTurn => {
  let model = "acp"
  let title = ""
  let completed = false
  let error: string | null = null
  let usage: unknown = null
  for (const text of stdout.split("\n")) {
    if (text.trim() === "") continue
    const line = Option.getOrNull(decodeUnknown(text))
    if (line === null) continue
    const method = strField(line, "method")
    const params = field(line, "params")
    if (method === "huntaway/model") {
      const m = strField(params, "model")
      if (m !== null && m !== "") model = m
    } else if (method === "thread/tokenUsage/updated") {
      usage = field(params, "tokenUsage")
    } else if (method === "item/completed") {
      const item = field(params, "item")
      if (strField(item, "type") === "agentMessage") {
        const said = strField(item, "text")
        if (said !== null && said.trim() !== "") title = said
      }
    } else if (method === "turn/completed") {
      completed = true
      const turn = field(params, "turn")
      if (strField(turn, "status") !== "completed") error = strField(field(turn, "error"), "message") ?? "acp title turn failed"
    }
  }
  return { title, completed, error, spent: usage === null ? null : spentFromAcp(model, usage) }
}

/** The models in `acp-run --list-models`' output (its first line that reads), each with the agent's efforts; null if none reads. */
export const modelsFromListing = (stdout: string): ReadonlyArray<AgentModel> | null => {
  for (const line of stdout.split("\n")) {
    if (line.trim() === "") continue
    const listing = Option.getOrNull(decodeListing(line))
    if (listing === null) continue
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

/** What to say when `acp-run --list-models` exits 3: the agent needs a sign-in, which is the agent's own. */
export const signInReason = (command: string | null): string => {
  const { program } = commandLine(command)
  return program === DEFAULT_ACP_PROGRAM
    ? `Antigravity isn't signed in: sign in by running \`${DEFAULT_ACP_PROGRAM}\` once`
    : `${program} isn't signed in: sign in by running it once by itself`
}

export interface AcpQueriesShape {
  /** The models an ACP config `config` offers (cached 10 minutes per config). */
  readonly models: (config: AgentConfigRow) => Effect.Effect<ReadonlyArray<AgentModel>, AcpUnavailable>
  /** `configs.models` for config `id` if it is an ACP agent's; null for another agent's (whose models are Codex's to list, or none). */
  readonly configModels: (id: AgentConfigId) => Effect.Effect<ReadonlyArray<AgentModel> | null, AgentConfigNotFound | AcpUnavailable>
  /** HE-150: the plan limits of the account an Antigravity config's agents use. Another ACP agent's can't be read. */
  readonly limits: (config: AgentConfigRow) => Effect.Effect<ReadonlyArray<UsageLimit>, AcpUnavailable>
  /** HE-168: a reply to `input` under `instructions` from the config's cheapest model, in a one-off session with no MCP servers. */
  readonly title: (config: AgentConfigRow, instructions: string, input: string) => Effect.Effect<TitleAnswer>
}

/** `configModels` over a layer's `models`. */
export const acpConfigModelsWith =
  (repo: AgentConfigRepo["Service"], models: AcpQueriesShape["models"]) =>
  (id: AgentConfigId): Effect.Effect<ReadonlyArray<AgentModel> | null, AgentConfigNotFound | AcpUnavailable> =>
    Effect.gen(function* () {
      const row = yield* repo.get(id)
      if (Option.isNone(row)) return yield* new AgentConfigNotFound({ id })
      if (row.value.agent !== "acp") return null
      return yield* models(row.value)
    })

/** What tests list as an ACP config's models, or why they can't be listed. */
export class AcpModelsScript extends Context.Service<
  AcpModelsScript,
  {
    readonly get: Effect.Effect<ReadonlyArray<AgentModel>, AcpUnavailable>
    /** The models to list, or why they can't be. */
    readonly set: (models: Result.Result<ReadonlyArray<AgentModel>, AcpUnavailable>) => Effect.Effect<void>
  }
>()("huntaway-server/agents/AcpQueries/AcpModelsScript") {}

/** A read-only server's answer: it starts no agent. */
const noAgent = () => Effect.fail(new AcpUnavailable({ reason: "a read-only server starts no agent" }))

export class AcpQueries extends Context.Service<AcpQueries, AcpQueriesShape>()("huntaway-server/agents/AcpQueries") {
  /** `Usage` (in `profiles/`, above this area) reads an Antigravity config's limits through these. */
  static readonly registered = Layer.effectDiscard(
    Effect.gen(function* () {
      const queries = yield* AcpQueries
      const usage = yield* Usage
      yield* usage.provideLimits("acp", (config) => Effect.map(queries.limits(config), (limits) => ({ plan: null, limits })))
    }),
  )

  /** A read-only server's: no agent is started, so an ACP config's models are unavailable. */
  static readonly readOnly = Layer.effect(
    AcpQueries,
    Effect.gen(function* () {
      const repo = yield* AgentConfigRepo
      return AcpQueries.of({
        models: noAgent,
        configModels: acpConfigModelsWith(repo, noAgent),
        limits: noAgent,
        title: () => Effect.succeed({ reply: Result.fail("a read-only server asks no model"), spent: null } satisfies TitleAnswer),
      })
    }),
  )

  /** For tests: the models `AcpModelsScript` sets (none at first), no limits. */
  static readonly layerTest = Layer.effect(
    AcpQueries,
    Effect.gen(function* () {
      const script = yield* AcpModelsScript
      const repo = yield* AgentConfigRepo
      return AcpQueries.of({
        models: () => script.get,
        configModels: acpConfigModelsWith(repo, () => script.get),
        limits: () => Effect.fail(new AcpUnavailable({ reason: "no ACP agent in tests" })),
        title: () => Effect.succeed({ reply: Result.fail("no ACP titles in tests"), spent: null } satisfies TitleAnswer),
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
